//! Byte-level layout invariants of Android Motion Photo single-file writes.
//!
//! These tests assert the canonical output layout host apps depend on: the
//! embedded movie ends exactly at end of file, the XMP directory length equals
//! the movie length, auxiliary images and the JPEG MPF segment stay before the
//! movie, and legacy MicroVideo fields never survive a Motion Photo 1.0 write.
mod common;

use liblivephoto::*;
use liblivephoto_format::isobmff::{
    make_full_box, make_iinf_box, make_iloc_box, make_infe_box, make_ipma_box, make_iref_box,
    make_ispe_box, make_pitm_box, IlocEntry, IlocExtent, IpmaAssociation, IpmaEntry, IrefEntry,
};
use liblivephoto_format::FourCC;

fn write_target(photo: &MotionPhoto<'_>, target: TargetProfile) -> Vec<u8> {
    let plan = photo.plan(target, WritePolicy::default());
    assert!(
        plan.can_execute(),
        "target {target:?} is blocked: {:?}",
        plan.compatibility().blockers
    );
    plan.execute()
        .unwrap_or_else(|error| panic!("target {target:?} failed: {error}"))
        .files[0]
        .bytes
        .clone()
}

fn xmp_string(photo: &MotionPhoto<'_>) -> String {
    let packet = photo
        .xmp_bytes()
        .unwrap()
        .expect("expected a primary XMP packet");
    String::from_utf8(packet.into_owned()).expect("XMP packet is UTF-8")
}

fn directory(photo: &MotionPhoto<'_>) -> Vec<XmpDirectoryItem> {
    let packet = photo
        .xmp_bytes()
        .unwrap()
        .expect("expected a primary XMP packet");
    XmpDocument::parse(packet.as_ref())
        .expect("XMP packet parses")
        .fields()
        .directory
        .clone()
}

fn assert_canonical(report: &LayoutInvariantReport, label: &str) {
    assert!(report.single_file, "{label}: single_file false: {report:?}");
    assert!(
        report.video_at_end_of_file,
        "{label}: movie does not end at file end: {report:?}"
    );
    assert_eq!(
        report.trailing_undeclared_bytes, 0,
        "{label}: undeclared trailing bytes: {report:?}"
    );
    assert!(
        report.auxiliary_before_video,
        "{label}: auxiliary image after the movie: {report:?}"
    );
    assert!(
        report.mpf_before_video,
        "{label}: MPF segment after the movie: {report:?}"
    );
    assert!(
        !report.mixed_motion_generations,
        "{label}: mixed motion generations: {report:?}"
    );
    assert_eq!(
        report.motion_item_length_matches,
        Some(true),
        "{label}: XMP MotionPhoto item length differs from the movie: {report:?}"
    );
    assert!(
        report.is_canonical_single_file(),
        "{label}: not a canonical single-file layout: {report:?}"
    );
}

/// Minimal CIPA DC-007 MPF TIFF payload (82 bytes) with two entries.
/// Entry 0 is the primary JPEG; entry 1 points at the appended GainMap.
fn mpf_tiff(offset: u32, size: u32) -> Vec<u8> {
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"MM\0*");
    tiff.extend_from_slice(&8u32.to_be_bytes());
    tiff.extend_from_slice(&3u16.to_be_bytes());
    // 0xB000 MPFVersion = "0100"
    tiff.extend_from_slice(&0xb000u16.to_be_bytes());
    tiff.extend_from_slice(&7u16.to_be_bytes());
    tiff.extend_from_slice(&4u32.to_be_bytes());
    tiff.extend_from_slice(b"0100");
    // 0xB001 NumberOfImages = 2
    tiff.extend_from_slice(&0xb001u16.to_be_bytes());
    tiff.extend_from_slice(&4u16.to_be_bytes());
    tiff.extend_from_slice(&1u32.to_be_bytes());
    tiff.extend_from_slice(&2u32.to_be_bytes());
    // 0xB002 MPEntry: 2 * 16 bytes at TIFF offset 50.
    tiff.extend_from_slice(&0xb002u16.to_be_bytes());
    tiff.extend_from_slice(&7u16.to_be_bytes());
    tiff.extend_from_slice(&32u32.to_be_bytes());
    tiff.extend_from_slice(&50u32.to_be_bytes());
    // Next IFD offset.
    tiff.extend_from_slice(&0u32.to_be_bytes());
    assert_eq!(tiff.len(), 50);
    // Entry 0: baseline primary image, size/offset left at zero.
    // MPEntry = flags(4) + size(4) + offset(4) + dependent1(2) + dependent2(2).
    tiff.extend_from_slice(&0x0003_0000u32.to_be_bytes());
    tiff.extend_from_slice(&0u32.to_be_bytes());
    tiff.extend_from_slice(&0u32.to_be_bytes());
    tiff.extend_from_slice(&[0u8; 4]);
    // Entry 1: dependent image pointing at the appended GainMap.
    tiff.extend_from_slice(&0x0002_0000u32.to_be_bytes());
    tiff.extend_from_slice(&size.to_be_bytes());
    tiff.extend_from_slice(&offset.to_be_bytes());
    tiff.extend_from_slice(&[0u8; 4]);
    assert_eq!(tiff.len(), 82);
    tiff
}

fn jpeg_segments(data: &[u8]) -> Vec<(u8, std::ops::Range<usize>, std::ops::Range<usize>)> {
    assert_eq!(&data[..2], &[0xff, 0xd8], "not a JPEG: missing SOI");
    let mut out = Vec::new();
    let mut pos = 2usize;
    while pos < data.len() {
        let start = pos;
        assert_eq!(data[pos], 0xff, "expected a JPEG marker at offset {pos}");
        while data.get(pos) == Some(&0xff) {
            pos += 1;
        }
        let marker = data[pos];
        pos += 1;
        if marker == 0xda || marker == 0xd9 {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let length = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        let end = pos + length;
        out.push((marker, start..end, pos + 2..end));
        pos = end;
    }
    out
}

fn mpf_payloads(data: &[u8]) -> Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    jpeg_segments(data)
        .into_iter()
        .filter(|(marker, _, payload)| {
            *marker == 0xe2 && data[payload.clone()].starts_with(b"MPF\0")
        })
        .map(|(_, segment, payload)| (segment, payload))
        .collect()
}

fn be_u16(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn be_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn gainmap_bytes() -> Vec<u8> {
    // A bounded JPEG structure, not arbitrary bytes labelled image/jpeg.
    // Include a metadata segment to make offset shifts and payload identity visible.
    let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe2, 0x00, 0x42];
    jpeg.extend((0..64u16).map(|i| (i as u8).wrapping_mul(37).wrapping_add(11)));
    jpeg.extend_from_slice(&[0xff, 0xd9]);
    jpeg
}

fn gainmap_xmp(video_len: usize, gainmap_len: usize, time: i64) -> String {
    let extra = format!(
        r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="GainMap" Item:Length="{gainmap_len}" Item:Padding="0"/></rdf:li>"#
    );
    common::xmp(video_len, time, &extra)
}

/// XMP declaring both Motion Photo 1.0 and the legacy MicroVideo generation.
fn mixed_generation_xmp(video_len: usize, time: i64) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" xmlns:Container="http://ns.google.com/photos/1.0/container/" xmlns:Item="http://ns.google.com/photos/1.0/container/item/" GCamera:MotionPhoto="1" GCamera:MotionPhotoVersion="1" GCamera:MotionPhotoPresentationTimestampUs="{time}" GCamera:MicroVideo="1" GCamera:MicroVideoVersion="1" GCamera:MicroVideoOffset="{video_len}" GCamera:MicroVideoPresentationTimestampUs="{time}"><Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="Primary" Item:Length="0" Item:Padding="0"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="{video_len}"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#
    )
}

fn mime_xmp_infe(item_id: u16) -> Vec<u8> {
    let mut payload = item_id.to_be_bytes().to_vec();
    payload.extend_from_slice(&[0, 0]);
    payload.extend_from_slice(b"mime\0application/rdf+xml\0\0");
    make_full_box(FourCC::new(*b"infe"), 2, 0, &payload).unwrap()
}

/// Synthetic HEIF/AVIF still carrying one primary XMP item linked to the image.
fn heif_with_xmp(brand: &[u8; 4], xmp: &[u8]) -> Vec<u8> {
    let ftyp = common::boxed(b"ftyp", &[brand.as_slice(), &[0; 4], b"mif1"].concat());
    let image = b"synthetic-encoded-item";
    let info = make_iinf_box(
        1,
        &[
            make_infe_box(
                1,
                FourCC::new(if brand == b"avif" { *b"av01" } else { *b"hvc1" }),
                0,
            )
            .unwrap(),
            mime_xmp_infe(2),
        ],
    )
    .unwrap();
    let locations = [
        IlocEntry {
            item_id: 1,
            construction_method: 1,
            data_reference_index: 0,
            base_offset: 0,
            extents: vec![IlocExtent {
                index: None,
                offset: 0,
                length: image.len() as u64,
            }],
        },
        IlocEntry {
            item_id: 2,
            construction_method: 1,
            data_reference_index: 0,
            base_offset: 0,
            extents: vec![IlocExtent {
                index: None,
                offset: image.len() as u64,
                length: xmp.len() as u64,
            }],
        },
    ];
    let iloc = make_iloc_box(1, 4, 4, 0, 0, &locations).unwrap();
    let iref = make_iref_box(
        1,
        &[IrefEntry {
            kind: FourCC::new(*b"cdsc"),
            from_item_id: 2,
            to_item_ids: vec![1],
        }],
    )
    .unwrap();
    let iprp = common::boxed(
        b"iprp",
        &[
            common::boxed(b"ipco", &make_ispe_box(2, 3).unwrap()),
            make_ipma_box(
                0,
                0,
                &[IpmaEntry {
                    item_id: 1,
                    associations: vec![IpmaAssociation {
                        property_index: 1,
                        essential: true,
                    }],
                }],
            )
            .unwrap(),
        ]
        .concat(),
    );
    let idat = common::boxed(b"idat", &[image.as_slice(), xmp].concat());
    let meta = common::full(
        b"meta",
        &[make_pitm_box(0, 1).unwrap(), info, iloc, iref, iprp, idat].concat(),
    );
    [ftyp, meta].concat()
}

#[test]
fn three_write_targets_produce_canonical_gcamera_single_file_layout() {
    let movie = common::movie(1000, 1);
    let stills = [
        (
            TargetProfile::AndroidJpeg,
            include_bytes!("data/web/public/demo/cover.jpg").to_vec(),
            "jpeg",
        ),
        (TargetProfile::AndroidHeif, common::heif(b"heic"), "heic"),
        (TargetProfile::AndroidAvif, common::heif(b"avif"), "avif"),
    ];
    for (target, still, label) in stills {
        let source = MotionPhoto::parse(
            Input::Parts {
                still: &still,
                movie: &movie,
                presentation: MediaTime::new(13, 16),
            },
            ParseOptions::strict(),
        )
        .unwrap();
        let bytes = write_target(&source, target);
        let parsed = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::compatible())
            .unwrap_or_else(|error| panic!("{label}: output does not parse: {error}"));
        let last = parsed
            .motion_video()
            .extents
            .last()
            .unwrap_or_else(|| panic!("{label}: output declares no movie extent"));
        assert_eq!(
            last.upper_bound,
            bytes.len() as u64,
            "{label}: movie extent {last:?} must end at file end {}",
            bytes.len()
        );
        let start = last.lower_bound as usize;
        assert_eq!(
            &bytes[start + 4..start + 8],
            b"ftyp",
            "{label}: movie must start with an ftyp box at {start}"
        );
        assert_eq!(
            parsed.motion_video_bytes().unwrap(),
            movie,
            "{label}: movie bytes changed"
        );
        let items = directory(&parsed);
        let motion_item = items
            .iter()
            .find(|item| item.semantic.eq_ignore_ascii_case("MotionPhoto"))
            .unwrap_or_else(|| panic!("{label}: no MotionPhoto directory item: {items:?}"));
        assert_eq!(
            motion_item.length,
            movie.len() as u64,
            "{label}: XMP MotionPhoto length {} != movie length {}",
            motion_item.length,
            movie.len()
        );
        let xmp = xmp_string(&parsed);
        assert!(
            xmp.contains(r#"xmlns:GCamera="http://ns.google.com/photos/1.0/camera/""#),
            "{label}: missing GCamera namespace: {xmp}"
        );
        assert!(
            xmp.contains(r#" GCamera:MotionPhoto="1""#),
            "{label}: missing GCamera:MotionPhoto property: {xmp}"
        );
        assert!(
            !xmp.contains("xmlns:Camera="),
            "{label}: legacy Camera namespace retained: {xmp}"
        );
        assert!(
            !xmp.contains(r#" Camera:MotionPhoto=""#),
            "{label}: legacy Camera property retained: {xmp}"
        );
        assert!(
            !xmp.contains("MicroVideo"),
            "{label}: legacy MicroVideo retained: {xmp}"
        );
        let report = parsed.layout_invariants().unwrap();
        assert_eq!(
            report.file_bytes,
            bytes.len() as u64,
            "{label}: reported file bytes: {report:?}"
        );
        assert_eq!(
            report.video_start, last.lower_bound,
            "{label}: reported movie start: {report:?}"
        );
        assert_eq!(
            report.video_end, last.upper_bound,
            "{label}: reported movie end: {report:?}"
        );
        assert_canonical(&report, label);
    }
}

#[test]
fn android_jpeg_keeps_declared_gainmap_between_still_and_video() {
    let movie = common::movie(1000, 1);
    let gainmap = gainmap_bytes();
    let xmp = gainmap_xmp(movie.len(), gainmap.len(), 250_000);
    let data = [common::jpeg(&xmp), gainmap.clone(), movie.clone()].concat();
    let source = MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::strict())
        .expect("single-file source with a declared GainMap parses strictly");
    let gainmap_resource = source
        .resources()
        .find(|resource| {
            resource.role == ResourceRole::AuxiliaryImage
                && resource.vendor_role.as_deref() == Some("GainMap")
        })
        .expect("GainMap directory item becomes an AuxiliaryImage resource");
    let mut extracted = Vec::new();
    source.extract(gainmap_resource, &mut extracted).unwrap();
    assert_eq!(extracted, gainmap, "source GainMap bytes");

    let bytes = write_target(&source, TargetProfile::AndroidJpeg);
    let parsed = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::strict())
        .expect("AndroidJpeg output with a preserved GainMap parses strictly");
    let video_start = parsed.motion_video().extents[0].lower_bound;
    let gainmap_start = video_start
        .checked_sub(gainmap.len() as u64)
        .expect("movie follows the GainMap");
    assert_eq!(
        &bytes[gainmap_start as usize..video_start as usize],
        gainmap.as_slice(),
        "bytes between the still EOI and the movie must stay the original GainMap"
    );
    let items = directory(&parsed);
    let gain_item = items
        .iter()
        .find(|item| item.semantic.eq_ignore_ascii_case("GainMap"))
        .unwrap_or_else(|| panic!("output lost the GainMap directory item: {items:?}"));
    assert_eq!(
        gain_item.length,
        gainmap.len() as u64,
        "output GainMap directory length"
    );
    assert!(
        parsed
            .resources()
            .any(|resource| resource.role == ResourceRole::AuxiliaryImage
                && resource.vendor_role.as_deref() == Some("GainMap")),
        "output GainMap is not an AuxiliaryImage resource"
    );
    let report = parsed.layout_invariants().unwrap();
    assert_canonical(&report, "gainmap");
}

#[test]
fn minimal_mpf_offsets_are_remapped_to_the_preserved_gainmap() {
    let movie = common::movie(1000, 1);
    let gainmap = gainmap_bytes();
    let xmp = gainmap_xmp(movie.len(), gainmap.len(), 250_000);
    let base = common::jpeg(&xmp);
    // Insert the MPF segment before EOI; its TIFF header sits 8 bytes into it.
    let insert_pos = base.len() - 2;
    let tiff_len = 82usize;
    let segment_len = 8 + tiff_len;
    let jpeg_len = base.len() + segment_len;
    let tiff_start = insert_pos + 8;
    let offset = (jpeg_len - tiff_start) as u32;
    assert_eq!(
        offset as usize,
        tiff_len + 2,
        "the GainMap starts after the MPF segment and the EOI"
    );
    let tiff = mpf_tiff(offset, gainmap.len() as u32);
    let mut segment = vec![0xff, 0xe2];
    segment.extend_from_slice(&((tiff.len() + 6) as u16).to_be_bytes());
    segment.extend_from_slice(b"MPF\0");
    segment.extend_from_slice(&tiff);
    assert_eq!(segment.len(), segment_len);
    let mut still = base[..insert_pos].to_vec();
    still.extend_from_slice(&segment);
    still.extend_from_slice(&base[insert_pos..]);
    assert_eq!(still.len(), jpeg_len);
    let data = [still, gainmap.clone(), movie.clone()].concat();
    let source = MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::strict())
        .expect("single-file source with a minimal MPF parses strictly");
    assert_eq!(
        mpf_payloads(&data).len(),
        1,
        "source must declare exactly one MPF segment"
    );

    let bytes = write_target(&source, TargetProfile::AndroidJpeg);
    let parsed = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::strict())
        .expect("AndroidJpeg output with a remapped MPF parses strictly");
    let video_start = parsed.motion_video().extents[0].lower_bound;
    let gainmap_start = video_start
        .checked_sub(gainmap.len() as u64)
        .expect("movie follows the GainMap");
    assert_eq!(
        &bytes[gainmap_start as usize..video_start as usize],
        gainmap.as_slice(),
        "GainMap bytes must be preserved immediately before the movie"
    );

    let segments = mpf_payloads(&bytes);
    assert_eq!(
        segments.len(),
        1,
        "output must contain exactly one MPF segment: {:?}",
        segments
            .iter()
            .map(|(segment, _)| segment.clone())
            .collect::<Vec<_>>()
    );
    let (segment_range, payload_range) = &segments[0];
    assert!(
        segment_range.end as u64 <= video_start,
        "MPF segment {segment_range:?} must end before the movie at {video_start}"
    );
    let payload = &bytes[payload_range.clone()];
    assert!(payload.starts_with(b"MPF\0"));
    let tiff_bytes = &payload[4..];
    assert_eq!(&tiff_bytes[..4], b"MM\0*", "MPF TIFF must be big-endian");
    let tiff_start = payload_range.start + 4;
    let ifd = be_u32(tiff_bytes, 4) as usize;
    let count = be_u16(tiff_bytes, ifd) as usize;
    let mut checked = false;
    for entry in 0..count {
        let at = ifd + 2 + entry * 12;
        if be_u16(tiff_bytes, at) != 0xb002 {
            continue;
        }
        checked = true;
        let length = be_u32(tiff_bytes, at + 4) as usize;
        let start = be_u32(tiff_bytes, at + 8) as usize;
        assert_eq!(length, 32, "MPEntry must hold two 16-byte entries");
        let second = start + 16;
        let size = be_u32(tiff_bytes, second + 4);
        let offset = be_u32(tiff_bytes, second + 8);
        assert_eq!(
            size,
            gainmap.len() as u32,
            "second MPF entry must describe the GainMap length"
        );
        let target = tiff_start as u64 + u64::from(offset);
        assert_eq!(
            target, gainmap_start,
            "MPF TIFF header at {tiff_start} + offset {offset} must point at the GainMap at {gainmap_start}"
        );
        assert_eq!(
            &bytes[target as usize..target as usize + gainmap.len()],
            gainmap.as_slice(),
            "remapped MPF offset must address the original GainMap bytes"
        );
    }
    assert!(checked, "0xB002 MPEntry tag is missing");
    let report = parsed.layout_invariants().unwrap();
    assert!(
        report.mpf_before_video,
        "MPF must stay before the movie: {report:?}"
    );
    assert_canonical(&report, "mpf");
}

#[test]
fn writers_drop_legacy_microvideo_fields_for_every_android_target() {
    let movie = common::movie(1000, 1);
    let time = 750_000i64;
    let mixed = mixed_generation_xmp(movie.len(), time);
    let stills = [
        (TargetProfile::AndroidJpeg, common::jpeg(&mixed), "jpeg"),
        (
            TargetProfile::AndroidHeif,
            heif_with_xmp(b"heic", mixed.as_bytes()),
            "heic",
        ),
        (
            TargetProfile::AndroidAvif,
            heif_with_xmp(b"avif", mixed.as_bytes()),
            "avif",
        ),
    ];
    for (target, still, label) in stills {
        let source = MotionPhoto::parse(
            Input::Parts {
                still: &still,
                movie: &movie,
                presentation: MediaTime::new(time, 1_000_000),
            },
            ParseOptions::strict(),
        )
        .unwrap();
        let source_packet = source.xmp_bytes().unwrap().expect("source XMP");
        let source_fields = XmpDocument::parse(source_packet.as_ref()).unwrap();
        assert!(
            source_fields
                .fields()
                .camera_values
                .contains_key("MotionPhoto"),
            "{label}: source XMP lost MotionPhoto"
        );
        assert!(
            source_fields
                .fields()
                .camera_values
                .contains_key("MicroVideo"),
            "{label}: source XMP lost MicroVideo"
        );
        let source_report = source.layout_invariants().unwrap();
        assert!(
            source_report.mixed_motion_generations,
            "{label}: source must declare both generations: {source_report:?}"
        );

        let bytes = write_target(&source, target);
        let parsed = MotionPhoto::parse(Input::SingleFile(&bytes), ParseOptions::strict())
            .unwrap_or_else(|error| panic!("{label}: output does not parse: {error}"));
        let xmp = xmp_string(&parsed);
        assert!(
            !xmp.contains("MicroVideo"),
            "{label}: legacy MicroVideo survived the write: {xmp}"
        );
        assert!(
            xmp.contains(r#"GCamera:MotionPhoto="1""#),
            "{label}: output lost Motion Photo 1.0 recognition: {xmp}"
        );
        let report = parsed.layout_invariants().unwrap();
        assert!(
            report.motion_photo_fields,
            "{label}: MotionPhoto fields missing: {report:?}"
        );
        assert!(
            !report.legacy_micro_video_fields,
            "{label}: legacy MicroVideo fields remain: {report:?}"
        );
        assert!(
            !report.mixed_motion_generations,
            "{label}: mixed generations remain: {report:?}"
        );
    }
}

#[test]
fn trailing_undeclared_bytes_are_reported_as_non_canonical() {
    let movie = common::movie(1000, 1);
    let vendor = b"vendor-unknown".to_vec();
    let declared = movie.len() + vendor.len();
    let data = [
        common::jpeg(&common::xmp(declared, 125_000, "")),
        movie.clone(),
        vendor.clone(),
    ]
    .concat();
    let photo = MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::compatible())
        .expect("opaque trailer is accepted in compatible mode");
    let report = photo.layout_invariants().unwrap();
    assert!(report.single_file, "source is one file: {report:?}");
    assert!(
        !report.video_at_end_of_file,
        "opaque bytes after the movie must not count as movie bytes: {report:?}"
    );
    assert!(
        report.video_end < report.file_bytes,
        "normalized movie end {} must precede file end {}",
        report.video_end,
        report.file_bytes
    );
    assert!(
        !report.is_canonical_single_file(),
        "a movie with an opaque trailer is not canonical: {report:?}"
    );
}
