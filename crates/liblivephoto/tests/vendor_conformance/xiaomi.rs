use crate::bytes::*;
use crate::{common, Oracle, ALGEBRA, BYTE};
use liblivephoto::{Input, MediaTime, MotionPhoto, ParseOptions};
use serde_json::Value;

pub(super) const ORACLES: &[Oracle] = &[
    ("XIAOMI-REC-001", BYTE, old_probe),
    ("XIAOMI-REC-002", BYTE, native_jpeg_gate),
    ("XIAOMI-READ-001", BYTE, movie_offset),
    ("XIAOMI-READ-002", BYTE, fixtures_are_standard),
    ("XIAOMI-EDIT-001", BYTE, migrate_legacy),
    ("XIAOMI-EDIT-002", ALGEBRA, preserve_gain_map),
    ("XIAOMI-SAVE-001", ALGEBRA, stable_save),
];

fn old_probe(clause: &Value) {
    // The old Gallery probe and its movie extractor have separate predicates.
    let timestamp_max = number(clause, "max_timestamp_us") as i64;
    assert_eq!(timestamp_max, i64::from(i32::MAX));
    let accepts = |meta: &Xmp| {
        let positive = |key| {
            meta.property(CAMERA, key)
                .and_then(|value| value.parse::<i32>().ok())
                .is_some_and(|v| v > 0)
        };
        positive("MotionPhoto")
            && positive("MotionPhotoVersion")
            && meta
                .property(CAMERA, "MotionPhotoPresentationTimestampUs")
                .and_then(|v| v.parse::<i32>().ok())
                .is_some_and(|v| v >= 0)
    };

    for (timestamp, pass) in [
        (-1, false),
        (0, true),
        (1, true),
        (timestamp_max, true),
        (timestamp_max + 1, false),
    ] {
        let input = common::input(timestamp, 1);
        let produced = write_android(&strict(&input));
        assert_eq!(accepts(&xmp(&produced)), pass, "{timestamp}");
    }
}

fn native_jpeg_gate(clause: &Value) {
    let flag = string(clause, "enabled");
    let version = string(clause, "version");
    let accepts = |data: &[u8]| {
        if !data.starts_with(&JPEG[..2]) {
            return false;
        }
        let meta = xmp(data);
        meta.property(CAMERA, "MotionPhoto") == Some(flag)
            && meta.property(CAMERA, "MotionPhotoVersion") == Some(version)
            && meta.motion_item().is_some_and(|item| {
                attr(item, ITEM, "Mime").is_some_and(|mime| !mime.is_empty())
                    && attr(item, ITEM, "Length")
                        .and_then(|length| length.parse::<usize>().ok())
                        .is_some_and(|length| length > 0 && length < data.len())
            })
    };
    let movie = common::movie(1500, 1);
    let packed = write_android(&parts(JPEG, &movie, 435_000));
    assert!(accepts(&packed));
    assert!(!accepts(b"\x00\x00\x00\x10ftypheic\x00\x00\x00\x00"));

    let canonical = common::xmp(movie.len(), 435_000, "");
    let negatives = [
        ("Camera:MotionPhoto=\"1\"", "Camera:MotionPhoto=\"0\""),
        (
            "Camera:MotionPhotoVersion=\"1\"",
            "Camera:MotionPhotoVersion=\"2\"",
        ),
        ("Item:Mime=\"video/mp4\"", "Item:Mime=\"\""),
    ];
    for (old, new) in negatives {
        let invalid = [common::jpeg(&canonical.replace(old, new)), movie.clone()].concat();
        assert!(!accepts(&invalid), "{new}");
    }
    let invalid = [
        common::jpeg(&common::xmp(movie.len() + packed.len(), 435_000, "")),
        movie,
    ]
    .concat();
    assert!(!accepts(&invalid));
}

fn movie_offset(clause: &Value) {
    let mime = string(clause, "mime");
    for scale in [900, 1100, 1500] {
        let video = common::movie(scale, 1);
        let legacy_tags = format!(
            r#"c:MicroVideo="1" c:MicroVideoVersion="1" c:MicroVideoOffset="{}" c:MicroVideoPresentationTimestampUs="550000""#,
            video.len(),
        );
        let legacy = motion_file(&legacy_tags, &video, "");
        let new = [
            common::jpeg(&common::xmp(video.len(), 550_000, "")),
            video.clone(),
        ]
        .concat();
        for data in [&legacy, &new] {
            let photo = strict(data);
            let info = xmp(data);
            let bytes_from_end = if let Some(item) = info.motion_item() {
                assert_eq!(attr(item, ITEM, "Mime"), Some(mime));
                attr(item, ITEM, "Length").unwrap()
            } else {
                info.property(CAMERA, "MicroVideoOffset").unwrap()
            }
            .parse::<usize>()
            .unwrap();
            assert_eq!(
                photo.motion_video().extents[0].lower_bound,
                (data.len() - bytes_from_end) as u64
            );
            assert_eq!(photo.motion_video_bytes().unwrap(), video);
            assert_eq!(
                photo.presentation_time(),
                MediaTime::new(550_000, 1_000_000)
            );
        }
        let invalid = motion_file(
            &legacy_tags.replace(&format!("Offset=\"{}\"", video.len()), "Offset=\"1\""),
            &video,
            "",
        );
        assert!(MotionPhoto::parse(Input::SingleFile(&invalid), ParseOptions::strict()).is_err());
    }
}

fn fixtures_are_standard(clause: &Value) {
    for (expected, data) in fixtures(clause) {
        let candidate = strict(&data);
        assert!(candidate.diagnostics().is_empty());
        let offset = expected["video_start"].as_u64().unwrap() as usize;
        assert_eq!(candidate.still_bytes().unwrap(), &data[..offset]);
        assert_eq!(candidate.motion_video_bytes().unwrap(), &data[offset..]);
        assert_eq!(
            candidate.presentation_time(),
            MediaTime::new(expected["time_us"].as_i64().unwrap(), 1_000_000)
        );
        let indices = mpf_images(candidate.still_bytes().unwrap());
        assert_eq!(
            indices[1],
            (
                expected["gain_map_start"].as_u64().unwrap() as usize,
                expected["gain_map_size"].as_u64().unwrap() as usize,
            )
        );
    }
}

fn migrate_legacy(clause: &Value) {
    let video = common::movie(1600, 1);
    let legacy = motion_file(
        &format!(
            r#"c:MicroVideo="1" c:MicroVideoVersion="1" c:MicroVideoOffset="{}" c:MicroVideoPresentationTimestampUs="460000""#,
            video.len(),
        ),
        &video,
        "",
    );
    let output = write_android(&strict(&legacy));
    let meta = xmp(&output);
    for key in param(clause, "clear").as_array().unwrap() {
        assert_eq!(meta.property(CAMERA, key.as_str().unwrap()), None);
    }
    assert_eq!(
        meta.property(CAMERA, "MotionPhotoPresentationTimestampUs"),
        Some("460000")
    );
    assert_eq!(strict(&output).motion_video_bytes().unwrap(), video);
}

fn preserve_gain_map(clause: &Value) {
    for (_, data) in fixtures(clause) {
        let original = strict(&data);
        let edited = write_android(&original);
        let new = strict(&edited);
        let old_still = original.still_bytes().unwrap();
        let new_still = new.still_bytes().unwrap();
        verify_gain_map_edit(old_still, new_still);
        assert_eq!(
            new.motion_video_bytes().unwrap(),
            original.motion_video_bytes().unwrap()
        );
        assert_eq!(new.presentation_time(), original.presentation_time());
        let offset_delta = new_still.len() as i64 - old_still.len() as i64;
        let old_mpf = mpf_images(old_still);
        let new_mpf = mpf_images(new_still);
        assert_eq!(new_mpf[1].0 as i64 - old_mpf[1].0 as i64, offset_delta);
    }
}

fn stable_save(clause: &Value) {
    let widths = param(clause, "times_us").as_array().unwrap();
    for time in widths {
        let timestamp = time.as_i64().unwrap();
        let input = common::input(timestamp, 1);
        let one = write_android(&strict(&input));
        assert_eq!(write_android(&strict(&one)), one);
    }
}
