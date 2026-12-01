use crate::bytes::*;
use crate::{common, Oracle, BYTE};
use liblivephoto::{
    oplus_gallery_jpeg_probe, Input, MediaTime, MotionPhoto, ParseOptions, ResourceRole,
    TimeSource, VendorDialect,
};
use serde_json::Value;

pub(super) const STANDARD: &[Oracle] = &[
    ("OPLUS-REC-001", BYTE, gallery_jpeg_probe),
    ("OPLUS-REC-004", BYTE, sef_collision),
    ("OPLUS-READ-001", BYTE, cover_and_primary_movie),
    ("OPLUS-READ-002", BYTE, dual_stream_boundaries),
    ("OPLUS-READ-003", BYTE, camera_xmp),
];

const OP: &str = "http://ns.oplus.com/photos/1.0/camera/";

fn sef_collision(clause: &Value) {
    for (expected, data) in fixtures(clause) {
        let photo = read(&data);
        let start = expected["movie_start"].as_u64().unwrap() as usize;
        let end = expected["movie_end"].as_u64().unwrap() as usize;
        assert_eq!(photo.asset().dialect, VendorDialect::SamsungSef);
        assert!(photo.motion_video_bytes().unwrap() == &data[start..end]);
    }
}

const LPEX: &[u8] = br#"lpexLivePhotoExtension {"version":0,"coverFramePts":390000}"#;

fn android_directory(movie_len: usize) -> String {
    format!(
        concat!(
            "<co:Directory><rdf:Seq>",
            "<rdf:li rdf:parseType=\"Resource\"><co:Item i:Mime=\"image/jpeg\" ",
            "i:Semantic=\"Primary\" i:Length=\"0\" i:Padding=\"0\"/></rdf:li>",
            "<rdf:li rdf:parseType=\"Resource\"><co:Item i:Mime=\"video/mp4\" ",
            "i:Semantic=\"MotionPhoto\" i:Length=\"{}\" i:Padding=\"0\"/></rdf:li>",
            "</rdf:Seq></co:Directory>",
        ),
        movie_len
    )
}

// Build the JPEG and movie bytes by hand. The writer is not used, so the
// recognition path is driven with foreign input.
fn op_media(attrs: &str, movie: &[u8], lpex: bool) -> Vec<u8> {
    let mut still = common::jpeg(&packet_with_description(
        attrs,
        &android_directory(movie.len()),
    ));
    if lpex {
        still.extend_from_slice(LPEX);
    }
    [still, movie.to_vec()].concat()
}

fn base_attrs() -> String {
    concat!(
        "c:MotionPhoto=\"1\" c:MotionPhotoVersion=\"1\" ",
        "c:MotionPhotoPresentationTimestampUs=\"390000\""
    )
    .to_owned()
}

fn gallery_jpeg_probe(clause: &Value) {
    // This predicate covers the JPEG reader, before device and database gates.
    let flag = number(clause, "motion_flag") as i64;
    assert_eq!(flag, 1);
    let forbidden = string(clause, "reject_if_present");
    assert_eq!(forbidden, "MicroVideoVersion");
    let movie = common::movie(1000, 1);

    // A standard directory plus an OPlus LPEX marker is the OPlus dialect.
    let accepted = op_media(&base_attrs(), &movie, true);
    assert!(oplus_gallery_jpeg_probe(&accepted).unwrap());
    let photo = MotionPhoto::parse(Input::SingleFile(&accepted), ParseOptions::compatible())
        .unwrap_or_else(|error| panic!("OPlus JPEG probe rejected: {error:?}"));
    assert_eq!(photo.asset().dialect, VendorDialect::Oplus);
    assert_eq!(photo.motion_video_bytes().unwrap(), movie);
    assert_eq!(
        photo.presentation_time(),
        MediaTime::new(390_000, 1_000_000)
    );
    let accepted_xmp = xmp(photo.still_bytes().unwrap());
    assert_eq!(accepted_xmp.property(CAMERA, "MotionPhoto"), Some("1"));
    assert_eq!(accepted_xmp.property(CAMERA, forbidden), None);

    // The probe rejects every non-1 MotionPhoto value, an absent value and a
    // zero or one MicroVideoVersion even when the directory is otherwise valid.
    let rejected = [
        ("c:MotionPhoto=\"0\"", "MotionPhoto=0"),
        ("c:MotionPhoto=\"2\"", "MotionPhoto=2"),
        ("", "MotionPhoto absent"),
        (
            "c:MotionPhoto=\"1\" c:MicroVideoVersion=\"1\"",
            "MicroVideoVersion=1",
        ),
        (
            "c:MotionPhoto=\"1\" c:MicroVideoVersion=\"0\"",
            "MicroVideoVersion=0",
        ),
    ];
    for (attrs, label) in rejected {
        let mut parts = String::new();
        if !attrs.is_empty() {
            parts.push_str(attrs);
        }
        parts.push_str(
            " c:MotionPhotoVersion=\"1\" c:MotionPhotoPresentationTimestampUs=\"390000\"",
        );
        let data = op_media(parts.trim_start(), &movie, false);
        assert!(!oplus_gallery_jpeg_probe(&data).unwrap(), "{label}");
    }

    // Only the first Adobe XMP APP1 packet is probed.
    let plain = op_media(&base_attrs(), &movie, false);
    let first = packet_with_description("c:MotionPhoto=\"0\"", "");
    let multiple = [
        &JPEG[..2],
        app(0xe1, &[ADOBE, first.as_bytes()].concat()).as_slice(),
        &plain[2..],
    ]
    .concat();
    assert!(!oplus_gallery_jpeg_probe(&multiple).unwrap());
    assert!(oplus_gallery_jpeg_probe(&plain).unwrap());
    let standard = op_media(
        &format!(r#"{} c:MicroVideoVersion="1""#, base_attrs()),
        &movie,
        false,
    );
    assert_eq!(strict(&standard).motion_video_bytes().unwrap(), movie);
    assert!(!oplus_gallery_jpeg_probe(&standard).unwrap());
}

fn cover_and_primary_movie(clause: &Value) {
    for (expected, data) in fixtures(clause) {
        let photo = read(&data);
        let start = expected["primary_start"].as_u64().unwrap();
        let end = expected["primary_end"].as_u64().unwrap();
        let pts = expected["cover_us"].as_i64().unwrap();
        assert_eq!(photo.still_bytes().unwrap(), &data[..start as usize]);
        assert_eq!(
            photo.motion_video_bytes().unwrap(),
            &data[start as usize..end as usize]
        );
        assert_eq!(photo.presentation_time(), MediaTime::new(pts, 1_000_000));
        // The signed microsecond cover value comes from the Google XMP. A
        // vendor LPEX cover must not replace it.
        let presentation = photo.asset().presentation.as_ref().unwrap();
        assert_eq!(presentation.source, TimeSource::Xmp);
        assert_eq!(presentation.time.value, pts);
        let layout = photo.motion_video().extents[0];
        assert_eq!((layout.lower_bound, layout.upper_bound), (start, end));
        assert!(photo
            .resources()
            .all(|r| r.role != ResourceRole::VendorAuxiliaryVideo));
    }

    // Unknown XMP cover time (-1 sentinel) with an LPEX cover frame.
    let movie = common::movie(1000, 1);
    let body = format!(
        concat!(
            "<co:Directory><rdf:Seq>",
            "<rdf:li rdf:parseType=\"Resource\"><co:Item i:Mime=\"image/jpeg\" ",
            "i:Semantic=\"Primary\" i:Length=\"0\" i:Padding=\"0\"/></rdf:li>",
            "<rdf:li rdf:parseType=\"Resource\"><co:Item i:Mime=\"video/mp4\" ",
            "i:Semantic=\"MotionPhoto\" i:Length=\"{}\" i:Padding=\"0\"/></rdf:li>",
            "</rdf:Seq></co:Directory>",
        ),
        movie.len()
    );
    let attrs = concat!(
        "c:MotionPhoto=\"1\" c:MotionPhotoVersion=\"1\" ",
        "c:MotionPhotoPresentationTimestampUs=\"-1\""
    );
    let mut still = common::jpeg(&packet_with_description(attrs, &body));
    still.extend_from_slice(br#"lpexLivePhotoExtension {"version":0,"coverFramePts":777777}"#);
    let data = [still, movie].concat();
    let unknown = read(&data);
    assert_eq!(unknown.asset().dialect, VendorDialect::Oplus);
    assert_eq!(
        unknown.presentation_time(),
        MediaTime::new(777_777, 1_000_000)
    );
    assert_eq!(
        unknown.asset().presentation.as_ref().unwrap().source,
        TimeSource::VendorMetadata
    );
}

fn dual_stream_boundaries(clause: &Value) {
    for (expected, data) in fixtures(clause) {
        let photo = read(&data);
        let ranges = expected["streams"].as_array().unwrap();
        assert_eq!(ranges.len(), 2);
        let pairs = |i: usize| {
            (
                ranges[i][0].as_u64().unwrap(),
                ranges[i][1].as_u64().unwrap(),
            )
        };
        let primary = photo.motion_video().extents[0];
        assert_eq!((primary.lower_bound, primary.upper_bound), pairs(0));
        let aux = photo
            .resources()
            .find(|r| r.role == ResourceRole::VendorAuxiliaryVideo)
            .unwrap();
        assert_eq!(aux.extents[0].lower_bound, pairs(1).0);
        assert!(aux.extents[0].upper_bound >= pairs(1).1);
        assert!(primary.upper_bound <= aux.extents[0].lower_bound);
        let mut bytes = Vec::new();
        photo.extract(aux, &mut bytes).unwrap();
        assert_eq!(
            &bytes[..(pairs(1).1 - pairs(1).0) as usize],
            &data[pairs(1).0 as usize..pairs(1).1 as usize]
        );
        assert_eq!(
            photo.still_bytes().unwrap().len() as u64,
            expected["motion_offset"].as_u64().unwrap()
        );
        let stable = write_android(&photo);
        assert_eq!(
            strict(&stable).motion_video_bytes().unwrap(),
            photo.motion_video_bytes().unwrap()
        );
    }
}

fn camera_xmp(clause: &Value) {
    let version = string(clause, "olive_version");
    for (expected, data) in fixtures(clause) {
        let image = read(&data);
        let meta = xmp(image.still_bytes().unwrap());
        assert_eq!(meta.property(OP, "OLivePhotoVersion"), Some(version));
        let primary = meta
            .property(CAMERA, "MotionPhotoPresentationTimestampUs")
            .unwrap();
        assert_eq!(
            primary.parse::<i64>().unwrap(),
            expected["cover_us"].as_i64().unwrap()
        );
        let item = meta.motion_item().unwrap();
        assert_eq!(
            attr(item, ITEM, "Length").unwrap().parse::<u64>().unwrap(),
            expected["directory_video_length"].as_u64().unwrap()
        );
        assert!(
            meta.property(OP, "VideoLength")
                .unwrap()
                .parse::<u64>()
                .unwrap()
                > 0
        );
    }
}

#[cfg(feature = "experimental-vendors")]
mod experimental {
    use super::*;
    use crate::ALGEBRA;
    use liblivephoto::experimental_oplus::{write_oplus_jpeg, OplusJpegOptions};
    use liblivephoto::{Input, MotionPhoto, ParseOptions, UnmappedPolicy};

    pub(super) const CASES: &[Oracle] = &[
        ("OPLUS-EDIT-001", BYTE, trim_and_flags),
        ("OPLUS-EDIT-002", ALGEBRA, gain_map_order_and_offsets),
        ("OPLUS-EDIT-003", BYTE, metadata_for_replacement),
        ("OPLUS-SAVE-001", BYTE, gallery_metadata_shape),
        ("OPLUS-SAVE-002", BYTE, comment_mask),
        ("OPLUS-SAVE-003", ALGEBRA, idempotence),
    ];

    fn write(photo: &MotionPhoto<'_>, options: &OplusJpegOptions) -> Vec<u8> {
        write_oplus_jpeg(photo, options, UnmappedPolicy::PreserveSidecars)
            .unwrap()
            .files
            .remove(0)
            .bytes
    }

    fn trim_and_flags(clause: &Value) {
        let movie = common::movie(1400, 1);
        let pts = number(clause, "cover_us") as i64;
        let opts = OplusJpegOptions {
            video_start_us: Some(37_000),
            video_end_us: Some(1_049_000),
            motion_photo_enable: Some(true),
            motion_photo_sound_enable: Some(false),
            motion_photo_editor_flag: Some(17),
            ..Default::default()
        };
        let feature = number(clause, "feature_flag").to_string();
        let input = motion_file(
            &format!(r#"xmlns:op="{OP}" op:MotionPhotoFeatureFlag="{feature}""#),
            &[],
            "",
        );
        let first = write(&parts(&input, &movie, pts), &opts);
        let edited = write(&strict(&first), &OplusJpegOptions::default());
        let edited_xmp = xmp(&edited);
        for (name, value) in [
            ("MotionPhotoVideoStart", "37000"),
            ("MotionPhotoVideoEnd", "1049000"),
            ("MotionPhotoEnable", "true"),
            ("MotionPhotoSoundEnable", "false"),
            ("MotionPhotoEditorFlag", "17"),
            ("MotionPhotoFeatureFlag", &feature),
        ] {
            assert_eq!(edited_xmp.property(OP, name), Some(value), "{name}");
        }
        assert_eq!(
            strict(&edited).presentation_time(),
            MediaTime::new(pts, 1_000_000)
        );

        // Signed trim values must survive a write and a same-movie rewrite.
        let negative = OplusJpegOptions {
            video_start_us: Some(-5_000),
            video_end_us: Some(-1_000),
            ..Default::default()
        };
        let signed = write(&parts(JPEG, &movie, pts), &negative);
        let signed_xmp = xmp(&signed);
        assert_eq!(
            signed_xmp.property(OP, "MotionPhotoVideoStart"),
            Some("-5000")
        );
        assert_eq!(
            signed_xmp.property(OP, "MotionPhotoVideoEnd"),
            Some("-1000")
        );
        let retained = write(&strict(&signed), &OplusJpegOptions::default());
        let retained_xmp = xmp(&retained);
        assert_eq!(
            retained_xmp.property(OP, "MotionPhotoVideoStart"),
            Some("-5000")
        );
        assert_eq!(
            retained_xmp.property(OP, "MotionPhotoVideoEnd"),
            Some("-1000")
        );
    }

    type MpfEntry = (u32, u32, u32);

    // (tiff base absolute, little-endian, MP Entry table offset in tiff, entries)
    fn mpf_table(jpeg: &[u8]) -> Option<(usize, bool, usize, Vec<MpfEntry>)> {
        let (_, payload, _) = segments(jpeg)
            .into_iter()
            .find(|(marker, _, data)| *marker == 0xe2 && data.starts_with(b"MPF\0"))?;
        let base = payload + 4;
        let tiff = &jpeg[base..];
        let le = match &tiff[..4] {
            b"II*\0" => true,
            b"MM\0*" => false,
            marker => panic!("Invalid MPF TIFF identifier {marker:?}"),
        };
        let short = |at: usize| {
            let bytes = tiff[at..at + 2].try_into().unwrap();
            if le {
                u16::from_le_bytes(bytes)
            } else {
                u16::from_be_bytes(bytes)
            }
        };
        let long = |at: usize| {
            let bytes = tiff[at..at + 4].try_into().unwrap();
            if le {
                u32::from_le_bytes(bytes)
            } else {
                u32::from_be_bytes(bytes)
            }
        };
        let ifd = long(4) as usize;
        let table = (0..usize::from(short(ifd)))
            .map(|i| ifd + 2 + i * 12)
            .find(|&at| short(at) == 0xb002)?;
        let length = long(table + 4) as usize;
        let start = long(table + 8) as usize;
        assert!(length.is_multiple_of(16));
        let entries = (start..start + length)
            .step_by(16)
            .map(|at| (long(at), long(at + 4), long(at + 8)))
            .collect();
        Some((base, le, start, entries))
    }

    fn set_mpf_entry_offset(
        jpeg: &mut [u8],
        base: usize,
        le: bool,
        entries_start: usize,
        index: usize,
        offset: u32,
    ) {
        let at = base + entries_start + index * 16 + 8;
        let bytes = if le {
            offset.to_le_bytes()
        } else {
            offset.to_be_bytes()
        };
        jpeg[at..at + 4].copy_from_slice(&bytes);
    }

    // Move the MPF APP2 segment before the XMP APP1 segment and patch its
    // relative references, so the writer must perform a real reorder remap.
    fn mpf_before_xmp(clause: &Value) {
        let Some((_, data)) = fixtures(clause).next() else {
            return;
        };
        let source = read(&data);
        let still = source.still_bytes().unwrap();
        let raw_movie = &data[still.len()..];
        assert!(still.starts_with(&JPEG[..2]));
        let segs = segments(still);
        let xmp_segment = segs
            .iter()
            .find(|(marker, _, payload)| *marker == 0xe1 && payload.starts_with(ADOBE))
            .expect("fixture XMP APP1");
        let mpf_segment = segs
            .iter()
            .find(|(marker, _, payload)| *marker == 0xe2 && payload.starts_with(b"MPF\0"))
            .expect("fixture MPF APP2");
        let xmp_start = xmp_segment.1 - 4;
        let xmp_end = xmp_segment.1 + xmp_segment.2.len();
        let mpf_start = mpf_segment.1 - 4;
        let mpf_end = mpf_segment.1 + mpf_segment.2.len();
        assert_eq!(xmp_end, mpf_start, "fixture XMP/MPF adjacency");

        let mut reordered = [
            still[..xmp_start].to_vec(),
            still[mpf_start..mpf_end].to_vec(),
            still[xmp_start..xmp_end].to_vec(),
            still[mpf_end..].to_vec(),
        ]
        .concat();
        let (old_base, le, _, old_entries) = mpf_table(still).unwrap();
        let (new_base, _, new_table, _) = mpf_table(&reordered).unwrap();
        let delta = old_base as i64 - new_base as i64;
        let gain = {
            let entry = old_entries[1];
            let abs = old_base + entry.2 as usize;
            still[abs..abs + entry.1 as usize].to_vec()
        };
        for (index, entry) in old_entries.iter().enumerate() {
            if entry.2 != 0 {
                let shifted = (i64::from(entry.2) + delta) as u32;
                set_mpf_entry_offset(&mut reordered, new_base, le, new_table, index, shifted);
            }
        }
        // Input invariant: the MPF segment now precedes the XMP segment.
        let input_segs = segments(&reordered);
        let input_mpf = input_segs
            .iter()
            .find(|(marker, _, payload)| *marker == 0xe2 && payload.starts_with(b"MPF\0"))
            .unwrap()
            .1;
        let input_xmp = input_segs
            .iter()
            .find(|(marker, _, payload)| *marker == 0xe1 && payload.starts_with(ADOBE))
            .unwrap()
            .1;
        assert!(input_mpf < input_xmp, "input has MPF before XMP");

        let mut combined = reordered;
        combined.extend_from_slice(raw_movie);
        let photo =
            MotionPhoto::parse(Input::SingleFile(&combined), ParseOptions::compatible()).unwrap();
        assert_eq!(
            photo.motion_video_bytes().unwrap(),
            source.motion_video_bytes().unwrap()
        );

        let output = write(&photo, &Default::default());
        let result = strict(&output);
        assert_eq!(
            result.motion_video_bytes().unwrap(),
            source.motion_video_bytes().unwrap()
        );
        let out_still = result.still_bytes().unwrap();
        let known: Vec<_> = segments(out_still)
            .into_iter()
            .filter_map(|(marker, _, payload)| match marker {
                0xe1 if payload.starts_with(b"Exif\0\0") => Some("EXIF"),
                0xe1 if payload.starts_with(ADOBE) => Some("XMP"),
                0xe2 if payload.starts_with(b"MPF\0") => Some("MPF"),
                _ => None,
            })
            .collect();
        assert_eq!(known, vec!["EXIF", "XMP", "MPF"]);
        let (base, _, _, entries) = mpf_table(out_still).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].2, 0, "MPF entry 0 offset");
        let gain_abs = base + entries[1].2 as usize;
        assert_eq!(entries[0].1 as usize, gain_abs, "MPF entry 0 size");
        assert_eq!(
            entries[0].1 as usize + entries[1].1 as usize,
            out_still.len(),
            "MPF entry sizes cover the still image"
        );
        assert_eq!(
            &out_still[gain_abs..gain_abs + entries[1].1 as usize],
            gain.as_slice()
        );
        assert_eq!(write(&result, &Default::default()), output);
    }

    fn gain_map_order_and_offsets(clause: &Value) {
        for (_, data) in fixtures(clause) {
            let input = read(&data);
            let output = write(&input, &Default::default());
            let result = strict(&output);
            let still = result.still_bytes().unwrap();
            verify_gain_map_edit(input.still_bytes().unwrap(), still);
            let known: Vec<_> = segments(still)
                .into_iter()
                .filter_map(|(marker, _, data)| match marker {
                    0xe1 if data.starts_with(b"Exif\0\0") => Some("EXIF"),
                    0xe1 if data.starts_with(ADOBE) => Some("XMP"),
                    0xe2 if data.starts_with(b"MPF\0") => Some("MPF"),
                    _ => None,
                })
                .collect();
            let expected: Vec<_> = param(clause, "marker_order")
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_str().unwrap())
                .collect();
            assert_eq!(known, expected);
            assert_eq!(
                result.motion_video_bytes().unwrap(),
                input.motion_video_bytes().unwrap()
            );
        }
        mpf_before_xmp(clause);
    }

    fn metadata_for_replacement(clause: &Value) {
        let first = common::movie(1300, 1);
        let other = common::movie(2100, 1);
        let opts = OplusJpegOptions {
            video_start_us: Some(77_000),
            video_end_us: Some(1_610_000),
            motion_photo_editor_flag: Some(16),
            ..Default::default()
        };
        let old = write(&parts(JPEG, &first, 120_000), &opts);
        let result = write(&parts(&old, &other, 173_000), &Default::default());
        let parsed = strict(&result);
        assert_eq!(parsed.motion_video_bytes().unwrap(), other);
        let xmp = xmp(parsed.still_bytes().unwrap());
        for key in param(clause, "clear").as_array().unwrap() {
            assert_eq!(xmp.property(OP, key.as_str().unwrap()), None);
        }
        assert_eq!(
            parsed.presentation_time(),
            MediaTime::new(173_000, 1_000_000)
        );
        assert!(parsed.still_bytes().unwrap().ends_with(&JPEG[2..]));
    }

    fn gallery_metadata_shape(clause: &Value) {
        for owner in ["", "camera", "A & B"] {
            let video = common::movie(1000, 1);
            let photo = parts(JPEG, &video, 503_000);
            let options = OplusJpegOptions {
                motion_photo_owner: Some(owner.into()),
                ..Default::default()
            };
            let bytes = write(&photo, &options);
            let meta = xmp(&bytes);
            assert_eq!(meta.property(CAMERA, "MotionPhoto"), Some("1"));
            assert_eq!(meta.property(CAMERA, "MicroVideoVersion"), None);
            assert_eq!(meta.property(OP, "MotionPhotoOwner"), Some(owner));
            assert_eq!(
                meta.property(OP, "OLivePhotoVersion"),
                Some(string(clause, "olive_version"))
            );
            assert_eq!(
                meta.property(OP, "VideoLength")
                    .unwrap()
                    .parse::<usize>()
                    .unwrap(),
                video.len()
            );
            assert_eq!(
                meta.property(OP, "MotionPhotoPrimaryPresentationTimestampUs"),
                Some("503000")
            );
            assert_eq!(
                mpf_images(&bytes),
                [(0, strict(&bytes).still_bytes().unwrap().len())]
            );
        }
    }

    fn comment_mask(clause: &Value) {
        use liblivephoto::experimental_oplus::{merge_olive_tagflag, parse_oplus_tagflags};
        let bit = number(clause, "mask");
        for value in [0, 1, bit, 1 << 21, 1 << 29, (1 << 39) + 999] {
            let input = format!("ASCII\0\0\0oplus_{value:016}suffix\0");
            let merged = merge_olive_tagflag(Some(input.as_bytes()));
            let tag = parse_oplus_tagflags(&merged).unwrap();
            assert_eq!(tag.flags, value | bit);
            assert!(merged.ends_with(b"suffix\0"));
            assert_eq!(tag.digit_count, 16);
            assert_eq!(merge_olive_tagflag(Some(&merged)), merged);
        }
    }

    fn idempotence(clause: &Value) {
        for (_, data) in fixtures(clause) {
            let source = read(&data);
            let output = write(&source, &Default::default());
            let photo =
                MotionPhoto::parse(Input::SingleFile(&output), ParseOptions::strict()).unwrap();
            let still = photo.still_bytes().unwrap();

            // Absolute layout: EXIF, XMP and MPF in that order with real offsets.
            let segs = segments(still);
            let range = |prefix: &[u8]| {
                segs.iter()
                    .find(|(_, _, payload)| payload.starts_with(prefix))
                    .map(|(_, payload, data)| (payload - 4, payload + data.len()))
                    .unwrap()
            };
            let (exif_start, exif_end) = range(b"Exif\0\0");
            let (xmp_start, xmp_end) = range(ADOBE);
            let (mpf_start, mpf_end) = range(b"MPF\0");
            assert!(exif_start < exif_end);
            assert!(exif_end <= xmp_start);
            assert!(xmp_start < xmp_end);
            assert!(xmp_end <= mpf_start);
            assert!(mpf_start < mpf_end);

            // Absolute MPF relations against the source layout. ColorOS 16
            // can record a stale primary size; the rewritten entry must
            // describe the actual JPEG through EOI, not perpetuate that value.
            // Absolute offsets after XMP move by the still-length delta.
            let source_still = source.still_bytes().unwrap();
            let (source_base, _, _, source_entries) = mpf_table(source_still).unwrap();
            let delta = still.len() as i64 - source_still.len() as i64;
            let (base, _, _, entries) = mpf_table(still).unwrap();
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[0].0, 0x0003_0000);
            assert_eq!(entries[0].2, 0, "MPF entry 0 offset");
            assert_eq!(entries[1].0, 0);
            assert_eq!(base as i64, source_base as i64 + delta, "MPF TIFF base");
            let source_eoi = liblivephoto_format::jpeg_image_end(source_still, 0).unwrap();
            let eoi = liblivephoto_format::jpeg_image_end(still, 0).unwrap();
            assert!(
                source_entries[0].1 as usize <= source_eoi,
                "source MPF entry 0 must not extend beyond the primary JPEG"
            );
            assert_eq!(eoi as i64, source_eoi as i64 + delta, "primary JPEG end");
            assert_eq!(entries[0].1 as usize, eoi, "MPF entry 0 size");
            let gain_abs = base + entries[1].2 as usize;
            let source_gain = source_base + source_entries[1].2 as usize;
            assert_eq!(gain_abs as i64, source_gain as i64 + delta, "GainMap start");
            assert_eq!(entries[1].1, source_entries[1].1, "GainMap size");
            assert_eq!(
                &still[gain_abs..gain_abs + entries[1].1 as usize],
                &source_still[source_gain..source_gain + source_entries[1].1 as usize]
            );
            assert_eq!(write(&photo, &Default::default()), output);
        }
    }
}

#[cfg(feature = "experimental-vendors")]
pub(super) const EXPERIMENTAL: &[Oracle] = experimental::CASES;
