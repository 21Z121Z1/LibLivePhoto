use crate::bytes::*;
use crate::{common, Oracle, ALGEBRA, BYTE};
use liblivephoto::{Input, MediaTime, MotionPhoto, ParseOptions, VendorDialect};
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

fn directory(mime: &str, length: usize) -> String {
    format!(
        concat!(
            "<co:Directory><rdf:Seq>",
            "<rdf:li rdf:parseType=\"Resource\"><co:Item i:Mime=\"image/jpeg\" ",
            "i:Semantic=\"Primary\" i:Length=\"0\" i:Padding=\"0\"/></rdf:li>",
            "<rdf:li rdf:parseType=\"Resource\"><co:Item i:Mime=\"",
            "{}",
            "\" i:Semantic=\"MotionPhoto\" i:Length=\"",
            "{}",
            "\" i:Padding=\"0\"/></rdf:li>",
            "</rdf:Seq></co:Directory>",
        ),
        mime, length
    )
}

// Build the XMP bytes directly. The writer is not used, so the read path is
// exercised on input that a foreign producer could emit.
fn media_record(attrs: &str, movie: &[u8], mime: &str, length: usize) -> Vec<u8> {
    [
        common::jpeg(&packet_with_description(attrs, &directory(mime, length))),
        movie.to_vec(),
    ]
    .concat()
}

fn media(attrs: &str, movie: &[u8]) -> Vec<u8> {
    media_record(attrs, movie, "video/mp4", movie.len())
}

fn timestamp_attrs(timestamp: i64) -> String {
    format!("c:MotionPhoto=\"1\" c:MotionPhotoVersion=\"1\" c:MotionPhotoPresentationTimestampUs=\"{timestamp}\"")
}

fn old_probe(clause: &Value) {
    // The old Gallery probe and its movie extractor have separate predicates.
    let timestamp_max = number(clause, "max_timestamp_us") as i64;
    assert_eq!(timestamp_max, i64::from(i32::MAX));
    let movie = common::movie(1000, 1);
    for (timestamp, accepted) in [
        (-1, true),
        (0, true),
        (1, true),
        (timestamp_max, true),
        (timestamp_max + 1, false),
        (-2, false),
    ] {
        let data = media(&timestamp_attrs(timestamp), &movie);
        let parsed = MotionPhoto::parse(Input::SingleFile(&data), ParseOptions::compatible());
        match parsed {
            Ok(photo) => {
                assert!(accepted, "timestamp {timestamp} must be rejected");
                let expected =
                    (timestamp >= 0).then(|| MediaTime::new(timestamp, 1_000_000).unwrap());
                assert_eq!(photo.presentation_time(), expected, "timestamp {timestamp}");
                assert_eq!(photo.motion_video_bytes().unwrap(), movie);
            }
            Err(error) => {
                assert!(
                    !accepted,
                    "timestamp {timestamp} must be accepted: {error:?}"
                );
            }
        }
    }
}

fn native_jpeg_gate(clause: &Value) {
    let flag = string(clause, "enabled");
    let version = string(clause, "version");
    let movie = common::movie(1500, 1);
    let attrs = format!(
        "c:MotionPhoto=\"{flag}\" c:MotionPhotoVersion=\"{version}\" c:MotionPhotoPresentationTimestampUs=\"435000\""
    );
    let accepts = |data: &[u8]| {
        MotionPhoto::parse(Input::SingleFile(data), ParseOptions::compatible()).is_ok()
    };

    // Positive: JPEG, MotionPhoto==1, MotionPhotoVersion==1, nonempty Mime,
    // positive declared length. This drives the library, not a test-local probe.
    let packed = media(&attrs, &movie);
    let photo = strict(&packed);
    assert_eq!(photo.asset().dialect, VendorDialect::AndroidStandard);
    assert_eq!(photo.motion_video_bytes().unwrap(), movie);
    assert_eq!(
        photo.presentation_time(),
        MediaTime::new(435_000, 1_000_000)
    );

    // Negative: non-JPEG input.
    assert!(!accepts(b"\x00\x00\x00\x10ftypheic\x00\x00\x00\x00"));
    // Negative: the flag is present but not 1.
    let zero = attrs.replace("c:MotionPhoto=\"1\"", "c:MotionPhoto=\"0\"");
    assert!(!accepts(&media(&zero, &movie)), "MotionPhoto=0");
    // Negative: the version gate is not 1.
    let later = attrs.replace("c:MotionPhotoVersion=\"1\"", "c:MotionPhotoVersion=\"2\"");
    assert!(!accepts(&media(&later, &movie)), "MotionPhotoVersion=2");
    // Negative: the motion directory record needs a nonempty MIME.
    assert!(
        !accepts(&media_record(&attrs, &movie, "", movie.len())),
        "empty Mime"
    );
    // Negative: the motion directory length must be positive and bounded.
    assert!(
        !accepts(&media_record(&attrs, &movie, "video/mp4", 0)),
        "zero Length"
    );
    assert!(
        !accepts(&media_record(&attrs, &movie, "video/mp4", packed.len())),
        "unbounded Length"
    );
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
    let times = param(clause, "times_us").as_array().unwrap();
    let movie = common::movie(1000, 1);
    for time in times {
        let timestamp = time.as_i64().unwrap();
        let input = [
            common::jpeg(&common::xmp(movie.len(), timestamp, "")),
            movie.clone(),
        ]
        .concat();
        let one = write_android(&strict(&input));
        let expected = timestamp.to_string();
        let meta = xmp(&one);
        assert_eq!(meta.property(CAMERA, "MotionPhoto"), Some("1"));
        assert_eq!(meta.property(CAMERA, "MotionPhotoVersion"), Some("1"));
        // Absolute value: the writer must not shift known or sentinel times.
        assert_eq!(
            meta.property(CAMERA, "MotionPhotoPresentationTimestampUs"),
            Some(expected.as_str()),
            "{timestamp}"
        );
        let parsed = strict(&one);
        assert_eq!(parsed.motion_video_bytes().unwrap(), movie);
        assert_eq!(
            parsed.presentation_time(),
            (timestamp >= 0).then(|| MediaTime::new(timestamp, 1_000_000).unwrap()),
            "{timestamp}"
        );
        assert_eq!(write_android(&strict(&one)), one);
        // A second write must keep the same absolute microseconds and sentinel.
        let twice = xmp(&write_android(&strict(&one)));
        assert_eq!(
            twice.property(CAMERA, "MotionPhotoPresentationTimestampUs"),
            Some(expected.as_str()),
            "{timestamp} after a second write"
        );
    }
}
