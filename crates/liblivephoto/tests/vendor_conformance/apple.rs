use crate::bytes::*;
use crate::{common, Oracle, ALGEBRA, BYTE};
use liblivephoto::apple;
use liblivephoto::{
    Input, MediaTime, MotionPhoto, PairingPolicy, ParseOptions, TargetProfile, UnmappedPolicy,
    WritePolicy,
};
use liblivephoto_format::isobmff::{
    make_box, make_full_box, make_iinf_box, make_iloc_box, parse_boxes, IlocEntry, IlocExtent,
};
use liblivephoto_format::FourCC;
use serde_json::Value;

pub(super) const ORACLES: &[Oracle] = &[
    ("APPLE-REC-001", BYTE, pairing_identifier_recognition),
    ("APPLE-REC-002", BYTE, mebx_still_time_track_required),
    ("APPLE-READ-001", BYTE, exact_elst_media_time_read),
    ("APPLE-READ-002", BYTE, makernote_inline_and_out_of_line_ids),
    ("APPLE-READ-003", BYTE, reject_invalid_or_missing_elst),
    ("APPLE-EDIT-001", BYTE, remux_replaces_stale_still_time_track),
    ("APPLE-EDIT-002", ALGEBRA, cross_format_roundtrip_preserves_time_and_media),
    ("APPLE-SAVE-001", BYTE, apple_pair_write_contract),
    ("APPLE-SAVE-002", ALGEBRA, repeated_remux_preserves_media_and_single_track),
];

fn count_still_time_tracks(movie: &[u8]) -> usize {
    let top = parse_boxes(movie, 0..movie.len()).unwrap();
    let moov = top.iter().find(|b| b.kind.as_bytes() == b"moov").unwrap();
    parse_boxes(movie, moov.data_start..moov.data_end)
        .unwrap()
        .into_iter()
        .filter(|b| {
            b.kind.as_bytes() == b"trak"
                && movie[b.box_range()]
                    .windows(b"com.apple.quicktime.still-image-time".len())
                    .any(|w| w == b"com.apple.quicktime.still-image-time")
        })
        .count()
}

fn build_apple_pair(still: &[u8], movie: &[u8], id: &str, time: MediaTime) -> (Vec<u8>, Vec<u8>) {
    let source = MotionPhoto::parse(
        Input::Parts {
            still,
            movie,
            presentation: Some(time),
        },
        ParseOptions::strict(),
    )
    .unwrap();
    let out = source
        .plan(
            TargetProfile::ApplePair,
            WritePolicy {
                pairing: PairingPolicy::Set(id.into()),
                unmapped: UnmappedPolicy::PreserveSidecars,
            },
        )
        .execute()
        .unwrap();
    (out.files[0].bytes.clone(), out.files[1].bytes.clone())
}

fn minimal_heif_still() -> Vec<u8> {
    let ftyp = make_box(FourCC::new(*b"ftyp"), b"heic\0\0\0\0mif1heic").unwrap();
    let hdlr = make_full_box(
        FourCC::new(*b"hdlr"),
        0,
        0,
        &[vec![0; 4], b"pict".to_vec(), vec![0; 13]].concat(),
    )
    .unwrap();
    let pitm = make_full_box(FourCC::new(*b"pitm"), 0, 0, &1_u16.to_be_bytes()).unwrap();
    let infe = make_full_box(FourCC::new(*b"infe"), 2, 0, b"\0\x01\0\0hvc1\0").unwrap();
    let iinf = make_iinf_box(0, &[infe]).unwrap();
    let ipco = make_box(FourCC::new(*b"ipco"), &[]).unwrap();
    let ipma = make_full_box(FourCC::new(*b"ipma"), 0, 0, &0_u32.to_be_bytes()).unwrap();
    let iprp = make_box(FourCC::new(*b"iprp"), &[ipco, ipma].concat()).unwrap();
    let image_payload = b"synthetic-hevc-primary";
    let build_meta = |offset: u64| {
        let iloc = make_iloc_box(
            0,
            4,
            4,
            0,
            0,
            &[IlocEntry {
                item_id: 1,
                construction_method: 0,
                data_reference_index: 0,
                base_offset: 0,
                extents: vec![IlocExtent {
                    index: None,
                    offset,
                    length: image_payload.len() as u64,
                }],
            }],
        )
        .unwrap();
        make_full_box(
            FourCC::new(*b"meta"),
            0,
            0,
            &[hdlr.clone(), pitm.clone(), iinf.clone(), iprp.clone(), iloc].concat(),
        )
        .unwrap()
    };
    let provisional = build_meta(0);
    let mdat_payload_offset = (ftyp.len() + provisional.len() + 8) as u64;
    let meta = build_meta(mdat_payload_offset);
    let mdat = make_box(FourCC::new(*b"mdat"), image_payload).unwrap();
    [ftyp, meta, mdat].concat()
}

fn synthetic_ultrahdr_android_jpeg(movie: &[u8], time_us: i64) -> Vec<u8> {
    let gainmap_jpeg = b"\xff\xd8\xff\xfe\x00\x0aGAINMAP!\xff\xd9";
    let gainmap_item = format!(
        r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="GainMap" Item:Length="{}" Item:Padding="0"/></rdf:li>"#,
        gainmap_jpeg.len()
    );
    let xmp_xml = common::xmp(movie.len(), time_us, &gainmap_item).replace(
        "Camera:MotionPhoto=\"1\"",
        "xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\" hdrgm:Version=\"1.0\" Camera:MotionPhoto=\"1\"",
    );
    let xmp_seg = app(0xe1, &[ADOBE, xmp_xml.as_bytes()].concat());
    let build_mpf = |primary_len: u32, gainmap_rel_offset: u32| {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"MM\0*\0\0\0\x08");
        tiff.extend_from_slice(&3_u16.to_be_bytes());
        tiff.extend_from_slice(&[0xb0, 0x00, 0, 7, 0, 0, 0, 4]);
        tiff.extend_from_slice(b"0100");
        tiff.extend_from_slice(&[0xb0, 0x01, 0, 4, 0, 0, 0, 1, 0, 0, 0, 2]);
        tiff.extend_from_slice(&[0xb0, 0x02, 0, 7, 0, 0, 0, 32, 0, 0, 0, 50]);
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        // Entry 0: Primary
        tiff.extend_from_slice(&0x0003_0000_u32.to_be_bytes());
        tiff.extend_from_slice(&primary_len.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        // Entry 1: GainMap
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        tiff.extend_from_slice(&(gainmap_jpeg.len() as u32).to_be_bytes());
        tiff.extend_from_slice(&gainmap_rel_offset.to_be_bytes());
        tiff.extend_from_slice(&0_u32.to_be_bytes());
        app(0xe2, &[b"MPF\0".as_slice(), &tiff].concat())
    };
    let provisional_mpf = build_mpf(0, 0);
    let mpf_tiff_base = 2 + xmp_seg.len() + 4 + 4;
    let primary_len = 2 + xmp_seg.len() + provisional_mpf.len() + 2;
    let gainmap_rel_offset = (primary_len - mpf_tiff_base) as u32;
    let mpf_seg = build_mpf(primary_len as u32, gainmap_rel_offset);
    let still = [
        b"\xff\xd8".as_slice(),
        &xmp_seg,
        &mpf_seg,
        b"\xff\xd9",
        gainmap_jpeg,
    ]
    .concat();
    [still.as_slice(), movie].concat()
}

fn upgrade_mebx_to_elst_v1_and_co64(movie: &[u8]) -> Vec<u8> {
    let top = parse_boxes(movie, 0..movie.len()).unwrap();
    let moov = top.iter().find(|b| b.kind.as_bytes() == b"moov").unwrap();
    let mut new_moov_body = Vec::new();
    for child in parse_boxes(movie, moov.data_start..moov.data_end).unwrap() {
        let raw = &movie[child.box_range()];
        if child.kind.as_bytes() != b"trak"
            || !raw
                .windows(b"com.apple.quicktime.still-image-time".len())
                .any(|w| w == b"com.apple.quicktime.still-image-time")
        {
            new_moov_body.extend_from_slice(raw);
            continue;
        }
        let mut trak_body = Vec::new();
        for tchild in parse_boxes(movie, child.data_start..child.data_end).unwrap() {
            if tchild.kind.as_bytes() == b"edts" {
                let elst = parse_boxes(movie, tchild.data_start..tchild.data_end)
                    .unwrap()
                    .remove(0);
                let count = u32::from_be_bytes(
                    movie[elst.data_start + 4..elst.data_start + 8]
                        .try_into()
                        .unwrap(),
                );
                let mut v1_payload = count.to_be_bytes().to_vec();
                for i in 0..count as usize {
                    let e = elst.data_start + 8 + i * 12;
                    let dur = u64::from(u32::from_be_bytes(movie[e..e + 4].try_into().unwrap()));
                    let mtime =
                        i64::from(i32::from_be_bytes(movie[e + 4..e + 8].try_into().unwrap()));
                    v1_payload.extend_from_slice(&dur.to_be_bytes());
                    v1_payload.extend_from_slice(&mtime.to_be_bytes());
                    v1_payload.extend_from_slice(&movie[e + 8..e + 12]);
                }
                let elst_v1 = make_full_box(FourCC::new(*b"elst"), 1, 0, &v1_payload).unwrap();
                trak_body.extend_from_slice(&make_box(FourCC::new(*b"edts"), &elst_v1).unwrap());
            } else if tchild.kind.as_bytes() == b"mdia" {
                let mut mdia_body = Vec::new();
                for mchild in parse_boxes(movie, tchild.data_start..tchild.data_end).unwrap() {
                    if mchild.kind.as_bytes() != b"minf" {
                        mdia_body.extend_from_slice(&movie[mchild.box_range()]);
                        continue;
                    }
                    let mut minf_body = Vec::new();
                    for ichild in parse_boxes(movie, mchild.data_start..mchild.data_end).unwrap() {
                        if ichild.kind.as_bytes() != b"stbl" {
                            minf_body.extend_from_slice(&movie[ichild.box_range()]);
                            continue;
                        }
                        let mut stbl_body = Vec::new();
                        for schild in
                            parse_boxes(movie, ichild.data_start..ichild.data_end).unwrap()
                        {
                            if schild.kind.as_bytes() == b"stco" {
                                let off = u64::from(u32::from_be_bytes(
                                    movie[schild.data_start + 8..schild.data_start + 12]
                                        .try_into()
                                        .unwrap(),
                                ));
                                let mut co64_payload = 1_u32.to_be_bytes().to_vec();
                                co64_payload.extend_from_slice(&off.to_be_bytes());
                                stbl_body.extend_from_slice(
                                    &make_full_box(FourCC::new(*b"co64"), 0, 0, &co64_payload)
                                        .unwrap(),
                                );
                            } else {
                                stbl_body.extend_from_slice(&movie[schild.box_range()]);
                            }
                        }
                        minf_body
                            .extend_from_slice(&make_box(FourCC::new(*b"stbl"), &stbl_body).unwrap());
                    }
                    mdia_body
                        .extend_from_slice(&make_box(FourCC::new(*b"minf"), &minf_body).unwrap());
                }
                trak_body.extend_from_slice(&make_box(FourCC::new(*b"mdia"), &mdia_body).unwrap());
            } else {
                trak_body.extend_from_slice(&movie[tchild.box_range()]);
            }
        }
        new_moov_body.extend_from_slice(&make_box(FourCC::new(*b"trak"), &trak_body).unwrap());
    }
    let new_moov = make_box(FourCC::new(*b"moov"), &new_moov_body).unwrap();
    let mut out = Vec::new();
    for b in &top {
        if b.kind.as_bytes() == b"moov" {
            out.extend_from_slice(&new_moov);
        } else {
            out.extend_from_slice(&movie[b.box_range()]);
        }
    }
    out
}

fn pairing_identifier_recognition(_clause: &Value) {
    let movie = common::movie(1000, 1);
    let time = MediaTime::new(250, 1000).unwrap();
    let (still, mov) = build_apple_pair(JPEG, &movie, "APPLE-PAIR-001", time);
    let parsed = MotionPhoto::parse(
        Input::ApplePair {
            still: &still,
            movie: &mov,
        },
        ParseOptions::strict(),
    )
    .unwrap();
    assert_eq!(parsed.presentation_time(), Some(time));

    let (_, other_mov) = build_apple_pair(JPEG, &movie, "DIFFERENT-PAIR", time);
    assert!(MotionPhoto::parse(
        Input::ApplePair {
            still: &still,
            movie: &other_mov,
        },
        ParseOptions::strict(),
    )
    .is_err());
}

fn mebx_still_time_track_required(_clause: &Value) {
    let movie = common::movie(1000, 1);
    let time = MediaTime::new(300, 1000).unwrap();
    let valid = apple::remux_movie(&movie, "PAIR-CASE", time).unwrap();
    assert_eq!(apple::read_presentation(&valid).unwrap(), Some(time));

    // Mutate the metadata track's handler from "meta" to "text" (mirrors wrong-handler probe).
    let mut wrong_handler = valid.clone();
    let pos = wrong_handler
        .windows(b"mhlrmetaappl".len())
        .position(|w| w == b"mhlrmetaappl")
        .unwrap();
    wrong_handler[pos + 4..pos + 8].copy_from_slice(b"text");
    assert_eq!(apple::read_presentation(&wrong_handler).unwrap(), None);

    // Base movie without any mebx marker track yields None.
    assert_eq!(apple::read_presentation(&movie).unwrap(), None);
}

fn exact_elst_media_time_read(clause: &Value) {
    let ticks = number(clause, "ticks") as i64;
    let timescale = number(clause, "timescale") as u32;
    let time = MediaTime::new(ticks, timescale).unwrap();
    let movie = common::movie(1000, 1);
    // elst v0 + stco
    let remuxed = apple::remux_movie(&movie, "PAIR-CASE", time).unwrap();
    assert_eq!(apple::read_presentation(&remuxed).unwrap(), Some(time));
    // elst v1 + co64
    let v1_co64 = upgrade_mebx_to_elst_v1_and_co64(&remuxed);
    assert!(v1_co64.windows(4).any(|w| w == b"co64"));
    assert_eq!(apple::read_presentation(&v1_co64).unwrap(), Some(time));
}

fn makernote_inline_and_out_of_line_ids(clause: &Value) {
    let movie = common::movie(1000, 1);
    let time = MediaTime::new(100, 1000).unwrap();
    for id in param(clause, "short_ids").as_array().unwrap() {
        let id = id.as_str().unwrap();
        let (still, _) = build_apple_pair(JPEG, &movie, id, time);
        assert_eq!(
            apple::read_still_identifier(&still).unwrap().as_deref(),
            Some(id),
            "short inline MakerApple ID {id}"
        );
    }
    let long_id = string(clause, "long_id");
    let (still, _) = build_apple_pair(JPEG, &movie, long_id, time);
    assert_eq!(
        apple::read_still_identifier(&still).unwrap().as_deref(),
        Some(long_id)
    );
    let source = MotionPhoto::parse(
        Input::Parts {
            still: JPEG,
            movie: &movie,
            presentation: Some(time),
        },
        ParseOptions::strict(),
    )
    .unwrap();
    for bad in ["", "é中"] {
        assert!(source
            .plan(
                TargetProfile::ApplePair,
                WritePolicy {
                    pairing: PairingPolicy::Set(bad.into()),
                    unmapped: UnmappedPolicy::PreserveSidecars,
                },
            )
            .execute()
            .is_err());
    }
}

fn reject_invalid_or_missing_elst(_clause: &Value) {
    let movie = common::movie(1000, 1);
    let time = MediaTime::new(125, 1000).unwrap();
    let valid = apple::remux_movie(&movie, "PAIR-CASE", time).unwrap();

    // Missing edts box must fail exact presentation read (must not fabricate 0).
    let mut no_edts = valid.clone();
    let edts_pos = no_edts.windows(4).position(|w| w == b"edts").unwrap();
    no_edts[edts_pos..edts_pos + 4].copy_from_slice(b"free");
    assert!(apple::read_presentation(&no_edts).is_err());

    // Zero media_rate in elst entry 0 must fail exact presentation read.
    let mut zero_rate = valid.clone();
    let elst_pos = zero_rate.windows(4).position(|w| w == b"elst").unwrap();
    zero_rate[elst_pos + 20..elst_pos + 24].copy_from_slice(&[0, 0, 0, 0]);
    assert!(apple::read_presentation(&zero_rate).is_err());

    // Non-zero media_time on elst entry 1 (unsupported media-start) must fail exact read.
    let mut nonzero_media_start = valid;
    let elst_pos = nonzero_media_start
        .windows(4)
        .position(|w| w == b"elst")
        .unwrap();
    // Entry 0 is at elst_pos + 12..24; Entry 1 is at elst_pos + 24..36 (media_time at +28..32).
    nonzero_media_start[elst_pos + 28..elst_pos + 32].copy_from_slice(&1_i32.to_be_bytes());
    assert!(apple::read_presentation(&nonzero_media_start).is_err());
}

fn remux_replaces_stale_still_time_track(clause: &Value) {
    let first_id = string(clause, "first_id");
    let second_id = string(clause, "second_id");
    let scale = number(clause, "timescale") as u32;
    let t1 = MediaTime::new(number(clause, "first_ticks") as i64, scale).unwrap();
    let t2 = MediaTime::new(number(clause, "second_ticks") as i64, scale).unwrap();

    let source = common::movie(1000, 1);
    let orig_media = apple::media_payloads(&source).unwrap();
    let first = apple::remux_movie(&source, first_id, t1).unwrap();
    let second = apple::remux_movie(&first, second_id, t2).unwrap();

    assert_eq!(count_still_time_tracks(&second), 1);
    assert_eq!(
        apple::read_movie_identifier(&second).unwrap().as_deref(),
        Some(second_id)
    );
    assert_eq!(apple::read_presentation(&second).unwrap(), Some(t2));
    assert_eq!(apple::media_payloads(&second).unwrap(), orig_media);
}

fn cross_format_roundtrip_preserves_time_and_media(clause: &Value) {
    let time_us = number(clause, "time_us") as i64;
    let expected_time = MediaTime::new(time_us, 1_000_000).unwrap();
    let movie = common::movie(1000, 1);
    let orig_media = apple::media_payloads(&movie).unwrap();

    // Test synthetic UltraHDR GainMap JPEG -> ApplePair -> AndroidJpeg round-trip.
    let uhdr_android = synthetic_ultrahdr_android_jpeg(&movie, time_us);
    let parsed_android = strict(&uhdr_android);
    let apple_out = parsed_android
        .plan(
            TargetProfile::ApplePair,
            WritePolicy {
                pairing: PairingPolicy::Set("ROUNDTRIP-PAIR".into()),
                unmapped: UnmappedPolicy::PreserveSidecars,
            },
        )
        .execute()
        .unwrap();
    let still_file = &apple_out.files[0];
    let mov_file = &apple_out.files[1];

    // GainMap MPF & XMP must survive Android -> ApplePair conversion.
    verify_gain_map_edit(parsed_android.still_bytes().unwrap(), &still_file.bytes);

    let parsed_apple = MotionPhoto::parse(
        Input::ApplePair {
            still: &still_file.bytes,
            movie: &mov_file.bytes,
        },
        ParseOptions::strict(),
    )
    .unwrap();
    assert!(parsed_apple
        .presentation_time()
        .unwrap()
        .equivalent(expected_time));
    assert_eq!(apple::media_payloads(&mov_file.bytes).unwrap(), orig_media);

    let back_android = write_android(&parsed_apple);
    let parsed_back = strict(&back_android);
    verify_gain_map_edit(
        parsed_android.still_bytes().unwrap(),
        parsed_back.still_bytes().unwrap(),
    );
    assert!(parsed_back
        .presentation_time()
        .unwrap()
        .equivalent(expected_time));
    assert_eq!(
        apple::media_payloads(parsed_back.motion_video_bytes().unwrap()).unwrap(),
        orig_media
    );
}

fn apple_pair_write_contract(clause: &Value) {
    let brand = string(clause, "brand");
    let movie = common::movie(1000, 1);
    let time = MediaTime::new(200, 1000).unwrap();
    let heif = minimal_heif_still();
    for id in param(clause, "ids").as_array().unwrap() {
        let id = id.as_str().unwrap();
        for still_input in [JPEG, heif.as_slice()] {
            let (still, mov) = build_apple_pair(still_input, &movie, id, time);
            assert_eq!(&mov[8..12], brand.as_bytes());
            assert_eq!(
                apple::read_still_identifier(&still).unwrap().as_deref(),
                Some(id)
            );
            assert_eq!(
                apple::read_movie_identifier(&mov).unwrap().as_deref(),
                Some(id)
            );
            assert_eq!(apple::read_presentation(&mov).unwrap(), Some(time));
            assert_eq!(count_still_time_tracks(&mov), 1);
        }
    }
}

fn repeated_remux_preserves_media_and_single_track(clause: &Value) {
    let ticks = number(clause, "ticks") as i64;
    let scale = number(clause, "timescale") as u32;
    let time = MediaTime::new(ticks, scale).unwrap();
    let source = common::movie(1000, 1);
    let orig_media = apple::media_payloads(&source).unwrap();

    let first = apple::remux_movie(&source, "REPEAT-PAIR", time).unwrap();
    let second = apple::remux_movie(&first, "REPEAT-PAIR", time).unwrap();

    assert_eq!(count_still_time_tracks(&first), 1);
    assert_eq!(count_still_time_tracks(&second), 1);
    assert_eq!(apple::read_presentation(&second).unwrap(), Some(time));
    assert_eq!(
        apple::read_movie_identifier(&second).unwrap().as_deref(),
        Some("REPEAT-PAIR")
    );
    assert_eq!(apple::media_payloads(&second).unwrap(), orig_media);
}
