//! M4 HDR / Gain Map / MPF / ISO 21496-1 / HEIF `tmap` cross-regression tests.

use std::io::Cursor;

use liblivephoto::{
    inspect_still_hdr_summary, parse_jpeg_mpf, probe_reader, Input, MotionPhoto, MotionPhotoStream,
    ParseOptions, ProbeOptions, StreamingLimits, TargetProfile, WritePolicy,
    APPLE_HEIF_GAINMAP_URN, ISO_21496_1_URN_TS, RED_HEIF_GAINMAP_URN,
};
use liblivephoto_format::isobmff::{
    make_box, make_full_box, make_iinf_box, make_iloc_box, make_iref_box, IlocEntry, IlocExtent,
    IrefEntry,
};
use liblivephoto_format::FourCC;

const DEMO_JPEG: &[u8] = include_bytes!("data/web/public/demo/motion-photo.jpg");

fn app1_xmp(xml: &str) -> Vec<u8> {
    let mut payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
    payload.extend_from_slice(xml.as_bytes());
    let len = u16::try_from(payload.len() + 2).unwrap();
    let mut seg = vec![0xff, 0xe1];
    seg.extend_from_slice(&len.to_be_bytes());
    seg.extend_from_slice(&payload);
    seg
}

fn app2_iso_21496_1(min_ver: u16, writer_ver: u16, extra: &[u8]) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(ISO_21496_1_URN_TS.as_bytes());
    payload.push(0);
    payload.extend_from_slice(&min_ver.to_be_bytes());
    payload.extend_from_slice(&writer_ver.to_be_bytes());
    payload.extend_from_slice(extra);
    let len = u16::try_from(payload.len() + 2).unwrap();
    let mut seg = vec![0xff, 0xe2];
    seg.extend_from_slice(&len.to_be_bytes());
    seg.extend_from_slice(&payload);
    seg
}

/// Build a synthetic secondary GainMap JPEG carrying both `hdrgm:Version="1.0"` XMP
/// and an ISO 21496-1 APP2 metadata segment.
fn build_gainmap_jpeg() -> Vec<u8> {
    let gain_xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0" hdrgm:GainMapMax="2.5" hdrgm:HDRCapacityMax="2.5"/></rdf:RDF></x:xmpmeta>"#;
    let mut out = vec![0xff, 0xd8];
    out.extend_from_slice(&app1_xmp(gain_xmp));
    out.extend_from_slice(&app2_iso_21496_1(0, 1, b"GAINMAP-ISO-PAYLOAD"));
    // Minimal SOS + dummy entropy byte + EOI.
    out.extend_from_slice(&[0xff, 0xda, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3f, 0x00]);
    out.extend_from_slice(&[0x12, 0x34, 0xff, 0xd9]);
    out
}

/// Build a 2-entry Big-Endian MPF v0100 APP2 segment (90 bytes total) with placeholder
/// sizes/offsets that are patched once exact segment positions are known.
fn build_two_entry_mpf(primary_size: u32, gain_size: u32, gain_rel_offset: u32) -> Vec<u8> {
    const MPF_LEN: usize = 90;
    let mut mpf = Vec::with_capacity(MPF_LEN);
    mpf.extend_from_slice(&[0xff, 0xe2]);
    mpf.extend_from_slice(&((MPF_LEN - 2) as u16).to_be_bytes());
    mpf.extend_from_slice(b"MPF\0");
    // TIFF BE header (8) + IFD (2 + 3*12 + 4 = 42) => MP entries start at TIFF offset 50.
    mpf.extend_from_slice(b"MM\0*");
    mpf.extend_from_slice(&8u32.to_be_bytes());
    mpf.extend_from_slice(&3u16.to_be_bytes());
    // 0xB000 MPFVersion = "0100"
    mpf.extend_from_slice(&0xb000u16.to_be_bytes());
    mpf.extend_from_slice(&7u16.to_be_bytes());
    mpf.extend_from_slice(&4u32.to_be_bytes());
    mpf.extend_from_slice(b"0100");
    // 0xB001 NumberOfImages = 2
    mpf.extend_from_slice(&0xb001u16.to_be_bytes());
    mpf.extend_from_slice(&4u16.to_be_bytes());
    mpf.extend_from_slice(&1u32.to_be_bytes());
    mpf.extend_from_slice(&2u32.to_be_bytes());
    // 0xB002 MPEntry (32 bytes at TIFF offset 50)
    mpf.extend_from_slice(&0xb002u16.to_be_bytes());
    mpf.extend_from_slice(&7u16.to_be_bytes());
    mpf.extend_from_slice(&32u32.to_be_bytes());
    mpf.extend_from_slice(&50u32.to_be_bytes());
    // Next IFD = 0
    mpf.extend_from_slice(&0u32.to_be_bytes());
    // Entry 0: Primary JPEG
    mpf.extend_from_slice(&0x0003_0000u32.to_be_bytes());
    mpf.extend_from_slice(&primary_size.to_be_bytes());
    mpf.extend_from_slice(&0u32.to_be_bytes());
    mpf.extend_from_slice(&0u32.to_be_bytes());
    // Entry 1: GainMap JPEG
    mpf.extend_from_slice(&0x0000_0000u32.to_be_bytes());
    mpf.extend_from_slice(&gain_size.to_be_bytes());
    mpf.extend_from_slice(&gain_rel_offset.to_be_bytes());
    mpf.extend_from_slice(&0u32.to_be_bytes());
    assert_eq!(mpf.len(), MPF_LEN);
    mpf
}

/// Construct a complete UltraHDR + ISO 21496-1 + MPF + `hdrgm` + `OpCamera:hdrVersion`
/// Motion Photo JPEG using the real demo movie payload.
fn build_ultrahdr_motion_jpeg() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    build_ultrahdr_with_trailing_padding(0)
}

fn build_ultrahdr_with_trailing_padding(padding: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let demo =
        MotionPhoto::parse(Input::SingleFile(DEMO_JPEG), ParseOptions::compatible()).unwrap();
    let movie = demo.motion_video_bytes().unwrap().to_vec();
    let demo_still = demo.still_bytes().unwrap();
    let gainmap = build_gainmap_jpeg();

    // Extract raw scan body (from first non-APP1 segment to EOI) from demo still.
    let demo_eoi = liblivephoto_format::jpeg_image_end(demo_still, 0).unwrap();
    // Find SOS in demo_still so we keep valid JPEG tables/SOF/SOS..EOI.
    let segs = liblivephoto_format::jpeg_segments::jpeg_metadata_segments(demo_still).unwrap();
    let scan_start = segs.last().map_or(2, |s| s.range.end);
    let mut non_xmp_headers = Vec::new();
    for seg in &segs {
        if seg.marker == 0xe1
            && demo_still[seg.payload.clone()].starts_with(b"http://ns.adobe.com/xap/1.0/\0")
        {
            continue;
        }
        non_xmp_headers.extend_from_slice(&demo_still[seg.range.clone()]);
    }
    let scan_bytes = &demo_still[scan_start..demo_eoi];

    let xmp_xml = format!(
        concat!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
            r#"<rdf:Description xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" "#,
            r#"xmlns:Container="http://ns.google.com/photos/1.0/container/" "#,
            r#"xmlns:Item="http://ns.google.com/photos/1.0/container/item/" "#,
            r#"xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" "#,
            r#"xmlns:OpCamera="http://ns.oplus.com/photos/1.0/camera/" "#,
            r#"GCamera:MotionPhoto="1" GCamera:MotionPhotoVersion="1" GCamera:MotionPhotoPresentationTimestampUs="812500" "#,
            r#"hdrgm:Version="1.0" OpCamera:hdrVersion="2">"#,
            r#"<Container:Directory><rdf:Seq>"#,
            r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="Primary" Item:Length="0" Item:Padding="{}"/></rdf:li>"#,
            r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="GainMap" Item:Length="{}" Item:Padding="0"/></rdf:li>"#,
            r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="{}" Item:Padding="0"/></rdf:li>"#,
            r#"</rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#
        ),
        padding,
        gainmap.len(),
        movie.len()
    );
    let xmp_seg = app1_xmp(&xmp_xml);
    let iso_seg = app2_iso_21496_1(0, 0, b"PRIMARY-ISO-VERSION");
    let mpf_offset_in_file = 2 + xmp_seg.len() + iso_seg.len();
    let mpf_tiff_base = mpf_offset_in_file + 8; // 2 marker + 2 len + 4 "MPF\0"
    let primary_size = mpf_offset_in_file + 90 + non_xmp_headers.len() + scan_bytes.len();
    let gain_rel_offset = primary_size - mpf_tiff_base;
    let mpf_seg = build_two_entry_mpf(
        primary_size as u32,
        gainmap.len() as u32,
        gain_rel_offset as u32,
    );

    let mut combined = Vec::new();
    combined.extend_from_slice(&[0xff, 0xd8]);
    combined.extend_from_slice(&xmp_seg);
    combined.extend_from_slice(&iso_seg);
    combined.extend_from_slice(&mpf_seg);
    combined.extend_from_slice(&non_xmp_headers);
    combined.extend_from_slice(scan_bytes);
    combined.extend_from_slice(&gainmap);
    combined.resize(combined.len() + padding, 0);
    combined.extend_from_slice(&movie);
    (combined, gainmap, movie)
}

#[test]
fn ultrahdr_jpeg_hdr_mpf_iso21496_preserved_across_full_pipeline() {
    let (source, expected_gainmap, expected_movie) = build_ultrahdr_motion_jpeg();

    // 1. Parse + HDR summary + Layout invariants
    let photo = MotionPhoto::parse(Input::SingleFile(&source), ParseOptions::strict()).unwrap();
    let layout = photo.layout_invariants().unwrap();
    assert!(layout.is_canonical_single_file(), "{layout:?}");
    let hdr = photo.hdr_summary().unwrap();
    assert!(hdr.has_gain_map);
    let xmp = hdr.xmp.as_ref().expect("hdr xmp summary");
    assert_eq!(xmp.hdrgm_version.as_deref(), Some("1.0"));
    assert_eq!(xmp.oplus_hdr_version.as_deref(), Some("2"));
    assert_eq!(
        xmp.directory_gainmap_length,
        Some(expected_gainmap.len() as u64)
    );
    let mpf = hdr.jpeg_mpf.as_ref().expect("mpf info");
    assert_eq!(mpf.version.as_deref(), Some("0100"));
    assert_eq!(mpf.number_of_images, Some(2));
    assert_eq!(mpf.entries.len(), 2);
    assert!(mpf.integrity.entries_in_bounds);
    assert_eq!(mpf.integrity.complete_nonoverlapping_images, Some(true));
    assert!(mpf.integrity.secondary_images_start_with_soi);
    assert_eq!(mpf.integrity.gainmap_directory_length_matches, Some(true));
    let iso = hdr.iso_21496_1.as_ref().expect("iso 21496-1 info");
    assert_eq!(iso.urn, ISO_21496_1_URN_TS);
    assert!(iso.in_primary);
    assert!(iso.in_secondary_image);
    assert_eq!(iso.minimum_version, Some(0));

    // 2. Streaming probe reports HDR summary & ISO 21496-1 without reading full file
    let probed = probe_reader(&mut Cursor::new(&source), ProbeOptions::strict()).unwrap();
    assert!(probed.is_motion_photo);
    let probe_hdr = probed.hdr_summary.as_ref().expect("probe hdr summary");
    assert!(probe_hdr.has_gain_map);
    assert_eq!(
        probe_hdr
            .xmp
            .as_ref()
            .and_then(|x| x.hdrgm_version.as_deref()),
        Some("1.0")
    );
    assert_eq!(
        probe_hdr
            .xmp
            .as_ref()
            .and_then(|x| x.oplus_hdr_version.as_deref()),
        Some("2")
    );
    assert_eq!(
        probe_hdr.iso_21496_1.as_ref().map(|i| i.urn.as_str()),
        Some(ISO_21496_1_URN_TS)
    );

    let probe_mpf = probe_hdr.jpeg_mpf.as_ref().unwrap();
    assert_eq!(probe_mpf.integrity.complete_nonoverlapping_images, None);
    assert!(probe_mpf.integrity.secondary_images_start_with_soi);
    assert!(probe_hdr.iso_21496_1.as_ref().unwrap().in_secondary_image);

    // 3. Rebuild with google-jpeg target: HDR XMP, GainMap bytes, MPF offsets, and EOF video all hold
    let rebuilt = photo
        .plan(TargetProfile::AndroidJpeg, WritePolicy::default())
        .execute()
        .unwrap();
    let rebuilt_bytes = &rebuilt.files[0].bytes;
    let rebuilt_photo =
        MotionPhoto::parse(Input::SingleFile(rebuilt_bytes), ParseOptions::strict()).unwrap();
    assert!(rebuilt_photo
        .layout_invariants()
        .unwrap()
        .is_canonical_single_file());
    assert_eq!(rebuilt_photo.motion_video_bytes().unwrap(), expected_movie);
    let rebuilt_hdr = rebuilt_photo.hdr_summary().unwrap();
    assert!(rebuilt_hdr.has_gain_map);
    assert_eq!(
        rebuilt_hdr
            .xmp
            .as_ref()
            .and_then(|x| x.hdrgm_version.as_deref()),
        Some("1.0")
    );
    assert_eq!(
        rebuilt_hdr
            .xmp
            .as_ref()
            .and_then(|x| x.oplus_hdr_version.as_deref()),
        Some("2")
    );
    let rebuilt_mpf = rebuilt_hdr.jpeg_mpf.as_ref().unwrap();
    assert!(rebuilt_mpf.integrity.entries_in_bounds);
    assert!(rebuilt_mpf.integrity.secondary_images_start_with_soi);
    assert_eq!(
        rebuilt_mpf.integrity.gainmap_directory_length_matches,
        Some(true)
    );
    let gm_range = rebuilt_mpf.entries[1].absolute_range.unwrap();
    let rebuilt_still = rebuilt_photo.still_bytes().unwrap();
    assert_eq!(
        &rebuilt_still[gm_range.lower_bound as usize..gm_range.upper_bound as usize],
        expected_gainmap.as_slice()
    );
    assert!(rebuilt_hdr
        .iso_21496_1
        .as_ref()
        .is_some_and(|i| i.in_primary && i.in_secondary_image));

    // 4. Demux / strip_to_still: still is no longer motion, yet keeps GainMap + MPF + hdrgm + ISO 21496-1 intact
    let demuxed = photo.demux().unwrap();
    assert_eq!(demuxed.video.as_deref(), Some(expected_movie.as_slice()));
    let stripped_hdr = inspect_still_hdr_summary(&demuxed.still, "image/jpeg", None);
    assert!(stripped_hdr.has_gain_map);
    assert_eq!(
        stripped_hdr
            .xmp
            .as_ref()
            .and_then(|x| x.hdrgm_version.as_deref()),
        Some("1.0")
    );
    assert_eq!(
        stripped_hdr
            .xmp
            .as_ref()
            .and_then(|x| x.oplus_hdr_version.as_deref()),
        Some("2")
    );
    let stripped_mpf = stripped_hdr.jpeg_mpf.as_ref().unwrap();
    assert!(stripped_mpf.integrity.entries_in_bounds);
    assert!(stripped_mpf.integrity.secondary_images_start_with_soi);
    assert_eq!(
        stripped_mpf.integrity.gainmap_directory_length_matches,
        Some(true)
    );
    let stripped_gm_range = stripped_mpf.entries[1].absolute_range.unwrap();
    assert_eq!(
        &demuxed.still
            [stripped_gm_range.lower_bound as usize..stripped_gm_range.upper_bound as usize],
        expected_gainmap.as_slice()
    );
    assert!(stripped_hdr
        .iso_21496_1
        .as_ref()
        .is_some_and(|i| i.in_primary && i.in_secondary_image));

    // 5. Streaming demux_to matches in-memory demux byte-for-byte
    let mut stream =
        MotionPhotoStream::new(Cursor::new(&source), probed, StreamingLimits::default());
    let mut streamed_still = Vec::new();
    let mut streamed_video = Vec::new();
    stream
        .demux_to(&mut streamed_still, &mut streamed_video)
        .unwrap();
    assert_eq!(streamed_still, demuxed.still);
    assert_eq!(streamed_video, expected_movie);
}

#[test]
fn oplus_writer_preserves_hdrgm_mpf_and_iso21496_losslessly() {
    let (source, expected_gainmap, expected_movie) = build_ultrahdr_motion_jpeg();
    let photo = MotionPhoto::parse(Input::SingleFile(&source), ParseOptions::strict()).unwrap();
    let written = liblivephoto::oplus_writer::write_oplus_jpeg(
        &photo,
        &liblivephoto::oplus_writer::OplusJpegOptions::default(),
        liblivephoto::UnmappedPolicy::Reject,
    )
    .unwrap();
    let bytes = &written.files[0].bytes;
    let reparsed = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict()).unwrap();
    assert!(reparsed
        .layout_invariants()
        .unwrap()
        .is_canonical_single_file());
    assert_eq!(reparsed.motion_video_bytes().unwrap(), expected_movie);
    let hdr = reparsed.hdr_summary().unwrap();
    assert!(hdr.has_gain_map);
    assert_eq!(
        hdr.xmp.as_ref().and_then(|x| x.hdrgm_version.as_deref()),
        Some("1.0")
    );
    assert_eq!(
        hdr.xmp
            .as_ref()
            .and_then(|x| x.oplus_hdr_version.as_deref()),
        Some("2")
    );
    let mpf = hdr.jpeg_mpf.as_ref().unwrap();
    assert!(mpf.integrity.entries_in_bounds);
    assert!(mpf.integrity.secondary_images_start_with_soi);
    assert_eq!(mpf.integrity.gainmap_directory_length_matches, Some(true));
    let gm_range = mpf.entries[1].absolute_range.unwrap();
    let still = reparsed.still_bytes().unwrap();
    assert_eq!(
        &still[gm_range.lower_bound as usize..gm_range.upper_bound as usize],
        expected_gainmap.as_slice()
    );
    assert!(hdr
        .iso_21496_1
        .as_ref()
        .is_some_and(|i| i.in_primary && i.in_secondary_image));
}

#[test]
fn mpf_integrity_flags_out_of_bounds_secondary_image() {
    let (mut source, _, _) = build_ultrahdr_motion_jpeg();
    let photo = MotionPhoto::parse(Input::SingleFile(&source), ParseOptions::strict()).unwrap();
    let still_len = photo.still_bytes().unwrap().len();
    // Truncate still right before the GainMap bytes so MPF entry 1 points out of bounds.
    let truncated_still = &source[..still_len - 32];
    let mpf = parse_jpeg_mpf(truncated_still, Some(100)).expect("mpf parses");
    assert!(!mpf.integrity.entries_in_bounds);
    assert!(!mpf.integrity.secondary_images_start_with_soi);
    assert_eq!(mpf.integrity.gainmap_directory_length_matches, Some(false));
    source.clear();
}

/// Build a minimal valid HEIC still containing:
/// - item 1: primary `hvc1` image
/// - item 2: `hvc1` GainMap auxiliary image with `auxC` URN (`APPLE_HEIF_GAINMAP_URN` or `RED_HEIF_GAINMAP_URN`) + `auxl -> 1`
/// - item 3: `tmap` derived item with `dimg -> [1, 2]` and 62-byte ISO 21496-1 payload
fn build_synthetic_heic_with_tmap(aux_urn: &str) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let primary_payload = b"PRIMARY-HEVC-BYTES-0123456789".to_vec();
    let gainmap_payload = b"GAINMAP-HEVC-BYTES-ABCDEFGHIJ".to_vec();
    let tmap_payload = (0u8..62u8).collect::<Vec<_>>(); // 62-byte ISO 21496-1 tmap metadata

    let ftyp = make_box(FourCC::new(*b"ftyp"), b"heic\0\0\0\0mif1heic").unwrap();

    // Build mdat first to know exact item offsets once meta size is known.
    let mut mdat_body = Vec::new();
    let primary_rel = 0u64;
    mdat_body.extend_from_slice(&primary_payload);
    let gainmap_rel = mdat_body.len() as u64;
    mdat_body.extend_from_slice(&gainmap_payload);
    let tmap_rel = mdat_body.len() as u64;
    mdat_body.extend_from_slice(&tmap_payload);
    let mdat = make_box(FourCC::new(*b"mdat"), &mdat_body).unwrap();

    let hdlr = make_full_box(
        FourCC::new(*b"hdlr"),
        0,
        0,
        b"\0\0\0\0pict\0\0\0\0\0\0\0\0\0\0\0\0\0",
    )
    .unwrap();
    let pitm = make_full_box(FourCC::new(*b"pitm"), 0, 0, &1u16.to_be_bytes()).unwrap();

    let infe1 = make_full_box(FourCC::new(*b"infe"), 2, 0, b"\x00\x01\x00\x00hvc1\0").unwrap();
    let infe2 = make_full_box(FourCC::new(*b"infe"), 2, 0, b"\x00\x02\x00\x00hvc1\0").unwrap();
    let infe3 = make_full_box(FourCC::new(*b"infe"), 2, 0, b"\x00\x03\x00\x00tmap\0").unwrap();
    let iinf = make_iinf_box(0, &[infe1, infe2, infe3]).unwrap();

    let iref = make_iref_box(
        0,
        &[
            IrefEntry {
                kind: FourCC::new(*b"auxl"),
                from_item_id: 2,
                to_item_ids: vec![1],
            },
            IrefEntry {
                kind: FourCC::new(*b"dimg"),
                from_item_id: 3,
                to_item_ids: vec![1, 2],
            },
        ],
    )
    .unwrap();

    // iprp -> ipco (prop 1: ispe, prop 2: auxC) + ipma (item 1 -> prop 1, item 2 -> prop 2)
    let mut ispe_payload = Vec::new();
    ispe_payload.extend_from_slice(&720u32.to_be_bytes());
    ispe_payload.extend_from_slice(&480u32.to_be_bytes());
    let ispe = make_full_box(FourCC::new(*b"ispe"), 0, 0, &ispe_payload).unwrap();
    let mut auxc_payload = aux_urn.as_bytes().to_vec();
    auxc_payload.push(0);
    let auxc = make_full_box(FourCC::new(*b"auxC"), 0, 0, &auxc_payload).unwrap();
    let ipco = make_box(FourCC::new(*b"ipco"), &[ispe, auxc].concat()).unwrap();

    // ipma v0: entry_count=2; item 1 -> [prop 1]; item 2 -> [prop 2]
    let mut ipma_body = Vec::new();
    ipma_body.extend_from_slice(&2u32.to_be_bytes());
    ipma_body.extend_from_slice(&1u16.to_be_bytes());
    ipma_body.push(1);
    ipma_body.push(1);
    ipma_body.extend_from_slice(&2u16.to_be_bytes());
    ipma_body.push(1);
    ipma_body.push(2);
    let ipma = make_full_box(FourCC::new(*b"ipma"), 0, 0, &ipma_body).unwrap();
    let iprp = make_box(FourCC::new(*b"iprp"), &[ipco, ipma].concat()).unwrap();

    // Two-pass iloc so offsets point accurately into mdat after ftyp + meta.
    let build_meta = |mdat_data_start: u64| -> Vec<u8> {
        let iloc = make_iloc_box(
            2,
            8,
            8,
            8,
            0,
            &[
                IlocEntry {
                    item_id: 1,
                    construction_method: 0,
                    data_reference_index: 0,
                    base_offset: 0,
                    extents: vec![IlocExtent {
                        index: None,
                        offset: mdat_data_start + primary_rel,
                        length: primary_payload.len() as u64,
                    }],
                },
                IlocEntry {
                    item_id: 2,
                    construction_method: 0,
                    data_reference_index: 0,
                    base_offset: 0,
                    extents: vec![IlocExtent {
                        index: None,
                        offset: mdat_data_start + gainmap_rel,
                        length: gainmap_payload.len() as u64,
                    }],
                },
                IlocEntry {
                    item_id: 3,
                    construction_method: 0,
                    data_reference_index: 0,
                    base_offset: 0,
                    extents: vec![IlocExtent {
                        index: None,
                        offset: mdat_data_start + tmap_rel,
                        length: tmap_payload.len() as u64,
                    }],
                },
            ],
        )
        .unwrap();
        let mut meta_body = vec![0u8; 4]; // FullBox version+flags
        meta_body.extend_from_slice(&hdlr);
        meta_body.extend_from_slice(&pitm);
        meta_body.extend_from_slice(&iinf);
        meta_body.extend_from_slice(&iref);
        meta_body.extend_from_slice(&iprp);
        meta_body.extend_from_slice(&iloc);
        make_box(FourCC::new(*b"meta"), &meta_body).unwrap()
    };

    let dummy_meta = build_meta(0);
    let mdat_data_start = (ftyp.len() + dummy_meta.len() + 8) as u64;
    let meta = build_meta(mdat_data_start);
    assert_eq!(meta.len(), dummy_meta.len());

    let mut heic = Vec::new();
    heic.extend_from_slice(&ftyp);
    heic.extend_from_slice(&meta);
    heic.extend_from_slice(&mdat);
    (heic, gainmap_payload, tmap_payload)
}

#[test]
fn heif_tmap_and_gainmap_auxc_detected_and_preserved_losslessly() {
    let demo =
        MotionPhoto::parse(Input::SingleFile(DEMO_JPEG), ParseOptions::compatible()).unwrap();
    let movie = demo.motion_video_bytes().unwrap().to_vec();

    for urn in [APPLE_HEIF_GAINMAP_URN, RED_HEIF_GAINMAP_URN] {
        let (heic_still, expected_gainmap, expected_tmap) = build_synthetic_heic_with_tmap(urn);

        // 1. Standalone HEIC detection
        let still_hdr = inspect_still_hdr_summary(&heic_still, "image/heic", None);
        assert!(still_hdr.has_gain_map);
        let heif_info = still_hdr.heif_gain_map.as_ref().expect("heif hdr info");
        assert_eq!(heif_info.tmap_items.len(), 1);
        assert_eq!(heif_info.tmap_items[0].item_id, 3);
        assert_eq!(heif_info.tmap_items[0].referenced_item_ids, vec![1, 2]);
        assert_eq!(heif_info.gain_map_aux_items.len(), 1);
        assert_eq!(heif_info.gain_map_aux_items[0].item_id, 2);
        assert_eq!(heif_info.gain_map_aux_items[0].aux_type_urn, urn);
        assert_eq!(heif_info.gain_map_aux_items[0].aux_target_item_ids, vec![1]);

        // 2. Build google-heif Motion Photo from HEIC + movie
        let parts = MotionPhoto::parse(
            Input::Parts {
                still: &heic_still,
                movie: &movie,
                presentation: demo.presentation_time(),
            },
            ParseOptions::compatible(),
        )
        .unwrap();
        let built = parts
            .plan(TargetProfile::AndroidHeif, WritePolicy::default())
            .execute()
            .unwrap();
        let heic_mp = &built.files[0].bytes;

        // 3. Parse + streaming probe detect tmap & auxC on built HEIC Motion Photo
        let parsed =
            MotionPhoto::parse(Input::SingleFile(heic_mp), ParseOptions::strict()).unwrap();
        assert!(parsed
            .layout_invariants()
            .unwrap()
            .is_canonical_single_file());
        assert_eq!(parsed.motion_video_bytes().unwrap(), movie);
        let mp_hdr = parsed.hdr_summary().unwrap();
        assert!(mp_hdr.has_gain_map);
        let mp_heif = mp_hdr.heif_gain_map.as_ref().unwrap();
        let tmap_ext = mp_heif.tmap_items[0].extents[0];
        let gm_ext = mp_heif.gain_map_aux_items[0].extents[0];
        let still_slice = parsed.still_bytes().unwrap();
        assert_eq!(
            &still_slice[tmap_ext.lower_bound as usize..tmap_ext.upper_bound as usize],
            expected_tmap.as_slice()
        );
        assert_eq!(
            &still_slice[gm_ext.lower_bound as usize..gm_ext.upper_bound as usize],
            expected_gainmap.as_slice()
        );

        let probed = probe_reader(&mut Cursor::new(heic_mp), ProbeOptions::strict()).unwrap();
        assert!(probed.is_motion_photo);
        let p_heif = probed
            .hdr_summary
            .as_ref()
            .and_then(|h| h.heif_gain_map.as_ref())
            .expect("probe heif hdr");
        assert_eq!(p_heif.tmap_items.len(), 1);
        assert_eq!(p_heif.gain_map_aux_items[0].aux_type_urn, urn);

        // 4. Demux / strip_to_still strips mpvd yet preserves tmap & GainMap bytes byte-for-byte
        let demuxed = parsed.demux().unwrap();
        assert_eq!(demuxed.video.as_deref(), Some(movie.as_slice()));
        let stripped_hdr = inspect_still_hdr_summary(&demuxed.still, "image/heic", None);
        assert!(stripped_hdr.has_gain_map);
        let s_heif = stripped_hdr.heif_gain_map.as_ref().unwrap();
        let s_tmap_ext = s_heif.tmap_items[0].extents[0];
        let s_gm_ext = s_heif.gain_map_aux_items[0].extents[0];
        assert_eq!(
            &demuxed.still[s_tmap_ext.lower_bound as usize..s_tmap_ext.upper_bound as usize],
            expected_tmap.as_slice()
        );
        assert_eq!(
            &demuxed.still[s_gm_ext.lower_bound as usize..s_gm_ext.upper_bound as usize],
            expected_gainmap.as_slice()
        );
    }
}

#[test]
fn rejects_in_bounds_mpf_entry_that_truncates_the_gainmap() {
    for missing_bytes in [1, 2, 9] {
        let (mut source, _, _) = build_ultrahdr_motion_jpeg();
        let (base, still_len) = {
            let photo =
                MotionPhoto::parse(Input::SingleFile(&source), ParseOptions::strict()).unwrap();
            let summary = photo.hdr_summary().unwrap();
            (
                summary.jpeg_mpf.unwrap().tiff_base as usize,
                photo.still_bytes().unwrap().len(),
            )
        };
        // Keep the secondary entry’s SOI and range in bounds.
        let size_pos = base + 50 + 16 + 4;
        let size = u32::from_be_bytes(source[size_pos..size_pos + 4].try_into().unwrap());
        source[size_pos..size_pos + 4].copy_from_slice(&(size - missing_bytes).to_be_bytes());
        let mpf = parse_jpeg_mpf(&source[..still_len], None).unwrap();
        assert!(mpf.integrity.entries_in_bounds);
        assert!(mpf.integrity.secondary_images_start_with_soi);
        assert_eq!(mpf.integrity.complete_nonoverlapping_images, Some(false));
        let photo =
            MotionPhoto::parse(Input::SingleFile(&source), ParseOptions::compatible()).unwrap();
        assert!(photo.validate_hdr_fidelity().is_err());
        assert!(photo.strip_to_still().is_err());
        assert!(photo
            .plan(TargetProfile::AndroidJpeg, WritePolicy::default())
            .execute()
            .is_err());
    }
}

#[test]
fn repairs_stale_primary_mpf_size_without_changing_gainmap() {
    for missing_bytes in [1, 2, 7, 31] {
        let (mut source, gainmap, movie) = build_ultrahdr_motion_jpeg();
        let base = {
            let photo =
                MotionPhoto::parse(Input::SingleFile(&source), ParseOptions::strict()).unwrap();
            photo.hdr_summary().unwrap().jpeg_mpf.unwrap().tiff_base as usize
        };
        let size_pos = base + 50 + 4;
        let size = u32::from_be_bytes(source[size_pos..size_pos + 4].try_into().unwrap());
        source[size_pos..size_pos + 4].copy_from_slice(&(size - missing_bytes).to_be_bytes());
        let photo = MotionPhoto::parse(Input::SingleFile(&source), ParseOptions::strict()).unwrap();
        assert!(photo.validate_hdr_fidelity().is_err());
        let built = photo
            .plan(TargetProfile::AndroidJpeg, WritePolicy::default())
            .execute()
            .unwrap();
        let output = MotionPhoto::parse(
            Input::SingleFile(&built.files[0].bytes),
            ParseOptions::strict(),
        )
        .unwrap();
        output.validate_hdr_fidelity().unwrap();
        let hdr = output.hdr_summary().unwrap();
        let mpf = hdr.jpeg_mpf.unwrap();
        let still = output.still_bytes().unwrap();
        assert_eq!(
            mpf.entries[0].size as usize,
            liblivephoto_format::jpeg_image_end(still, 0).unwrap()
        );
        let range = mpf.entries[1].absolute_range.unwrap();
        assert_eq!(
            &still[range.lower_bound as usize..range.upper_bound as usize],
            gainmap
        );
        assert_eq!(output.motion_video_bytes().unwrap(), movie);
        let stripped = photo.strip_to_still().unwrap();
        let mpf = parse_jpeg_mpf(&stripped, Some(gainmap.len() as u64)).unwrap();
        assert_eq!(mpf.integrity.complete_nonoverlapping_images, Some(true));
    }
}

#[test]
fn gainmap_before_declared_trailing_padding_matches_mpf() {
    for padding in [1, 2, 31, 64, 511] {
        let (source, gainmap, movie) = build_ultrahdr_with_trailing_padding(padding);
        let still = &source[..source.len() - movie.len()];
        let hdr = inspect_still_hdr_summary(still, "image/jpeg", None);
        let mpf = hdr.jpeg_mpf.unwrap();
        assert_eq!(mpf.integrity.gainmap_directory_length_matches, Some(true));
        let range = mpf.entries[1].absolute_range.unwrap();
        assert_eq!(
            &still[range.lower_bound as usize..range.upper_bound as usize],
            gainmap.as_slice()
        );
    }
}
