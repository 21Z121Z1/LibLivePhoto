use crate::bytes::*;
use crate::{common, Oracle, BYTE};
use liblivephoto::{MediaTime, ResourceRole, VendorDialect};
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

fn gallery_jpeg_probe(clause: &Value) {
    // This predicate covers the JPEG reader, before device and database gates.
    let flag = number(clause, "motion_flag") as i32;
    let forbidden = string(clause, "reject_if_present");
    let accepts = |jpeg: &[u8]| {
        let first = segments(jpeg).into_iter().find_map(|(marker, _, bytes)| {
            if marker == 0xe1 {
                bytes.strip_prefix(ADOBE)
            } else {
                None
            }
        });
        first.is_some_and(|xml| {
            let xmp = parse_packet(xml);
            xmp.property(CAMERA, forbidden).is_none()
                && xmp
                    .property(CAMERA, "MotionPhoto")
                    .and_then(|v| v.parse::<i32>().ok())
                    == Some(flag)
        })
    };
    let movie = common::movie(1000, 1);
    let canonical = write_android(&parts(JPEG, &movie, 390_000));
    assert!(accepts(&canonical));
    assert!(!accepts(JPEG));
    for (attr, accepted) in [
        ("c:MotionPhoto=\"1\"", true),
        ("c:MotionPhoto=\"0\"", false),
        ("c:MotionPhoto=\"2\"", false),
        ("", false),
        ("c:MotionPhoto=\"1\" c:MicroVideoVersion=\"1\"", false),
        ("c:MotionPhoto=\"1\" c:MicroVideoVersion=\"0\"", false),
    ] {
        let bytes = common::jpeg(&packet_with_description(attr, ""));
        assert_eq!(accepts(&bytes), accepted, "{attr}");
    }
    let first = packet_with_description("c:MotionPhoto=\"0\"", "");
    let multiple = [
        &JPEG[..2],
        app(0xe1, &[ADOBE, first.as_bytes()].concat()).as_slice(),
        &canonical[2..],
    ]
    .concat();
    assert!(!accepts(&multiple));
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
        let layout = photo.motion_video().extents[0];
        assert_eq!((layout.lower_bound, layout.upper_bound), (start, end));
        assert!(photo
            .resources()
            .all(|r| r.role != ResourceRole::VendorAuxiliaryVideo));
    }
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
        let xmp = xmp(&edited);
        for (name, value) in [
            ("MotionPhotoVideoStart", "37000"),
            ("MotionPhotoVideoEnd", "1049000"),
            ("MotionPhotoEnable", "true"),
            ("MotionPhotoSoundEnable", "false"),
            ("MotionPhotoEditorFlag", "17"),
            ("MotionPhotoFeatureFlag", &feature),
        ] {
            assert_eq!(xmp.property(OP, name), Some(value), "{name}");
        }
        assert_eq!(
            strict(&edited).presentation_time(),
            MediaTime::new(pts, 1_000_000)
        );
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
            let output = write(&read(&data), &Default::default());
            let photo =
                MotionPhoto::parse(Input::SingleFile(&output), ParseOptions::strict()).unwrap();
            assert_eq!(write(&photo, &Default::default()), output);
        }
    }
}

#[cfg(feature = "experimental-vendors")]
pub(super) const EXPERIMENTAL: &[Oracle] = experimental::CASES;
