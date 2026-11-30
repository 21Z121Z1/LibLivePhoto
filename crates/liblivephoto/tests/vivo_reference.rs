#![cfg(feature = "experimental-vendors")]

mod common;

use liblivephoto::{
    apple,
    experimental_vivo::{
        parse_vivo_pair, write_vivo_pair, write_vivo_single_file, VivoExtendStream,
        VivoExtendStreamEntry, VivoFooter, VivoPairProfile, VivoSingleFileOptions,
        SINGLE_FILE_CAMERA_ID,
    },
    Input, MediaTime, MotionPhoto, ParseOptions, UnmappedPolicy,
};
use serde_json::json;

fn pair(tag: u32, with_stream: bool) -> (Vec<u8>, Vec<u8>) {
    let identifier = "1234567890123456789012345678";
    let metadata = json!({
        "com.android.camera.livephoto": identifier,
        "version": 2203,
        "opaque": tag,
        "opaque_nested": {"depth": [tag, 2, 3], "unicode": "保留"},
    });
    let footer = |prefix: &[u8]| VivoFooter {
        fields: metadata.as_object().unwrap().clone(),
        identifier: identifier.into(),
        prefix: prefix.to_vec(),
        refocus_algo_source: Some(2),
        legacy_tail_only: false,
        start: 0,
    };
    let still = [
        b"\xff\xd8\xff\xd9".as_slice(),
        &footer(b"vivo").encode().unwrap(),
    ]
    .concat();
    let mut movie = common::movie(1000, 1);
    if with_stream {
        movie.extend_from_slice(
            &VivoExtendStream::encode_box(&[VivoExtendStreamEntry {
                key: 65537,
                stream_type: 1,
                data: b"opaque reference data".to_vec(),
            }])
            .unwrap(),
        );
    }
    movie.extend_from_slice(&common::boxed(
        b"uuid",
        &footer(b"vivoMediaExtInfovivo").encode().unwrap(),
    ));
    (still, movie)
}

#[test]
fn reference_writer_overlays_source_footer_fields_and_optional_stream() {
    let (reference_still, reference_movie) = pair(7, true);
    let mut profile =
        VivoPairProfile::from_reference("synthetic".into(), &reference_still, &reference_movie)
            .unwrap();
    let stream = profile.stream_box.clone().unwrap();
    let (still, movie) = pair(17, false);
    let photo = MotionPhoto::parse(
        Input::Parts {
            still: &still,
            movie: &movie,
            presentation: MediaTime::new(1, 3),
        },
        ParseOptions::compatible(),
    )
    .unwrap();
    let identifier = "8765432109876543210987654321";
    let write = |profile: &VivoPairProfile| {
        write_vivo_pair(&photo, profile, identifier, 29, UnmappedPolicy::Reject).unwrap()
    };
    let with_stream = write(&profile);
    let still = &with_stream.files[0].bytes;
    let rewritten = &with_stream.files[1].bytes;
    let parsed = parse_vivo_pair(still, rewritten, Some(30)).unwrap();
    assert_eq!(parsed.identifier, identifier);
    for footer in [parsed.still_footer, parsed.movie_footer] {
        assert_eq!(footer.fields["opaque"], 17);
        assert_eq!(
            footer.fields["opaque_nested"],
            json!({"depth": [17, 2, 3], "unicode": "保留"})
        );
        assert_eq!(footer.fields["com.android.camera.imageTime"], 29);
        assert_eq!(footer.refocus_algo_source, Some(2));
    }
    assert_eq!(
        apple::media_payloads(rewritten).unwrap(),
        apple::media_payloads(&movie).unwrap()
    );
    let round_trip =
        VivoPairProfile::from_reference("round-trip".into(), still, rewritten).unwrap();
    assert_eq!(round_trip.stream_box.as_deref(), Some(stream.as_slice()));

    profile.stream_box = None;
    let without_stream = write(&profile);
    assert!(parse_vivo_pair(
        &without_stream.files[0].bytes,
        &without_stream.files[1].bytes,
        None
    )
    .unwrap()
    .movie_streams
    .is_empty());
    profile.stream_box = Some(common::boxed(b"uuid", b"vivoMediaEStream"));
    assert!(write_vivo_pair(&photo, &profile, identifier, 29, UnmappedPolicy::Reject).is_err());
    profile.stream_box = None;
    assert!(write_vivo_pair(&photo, &profile, "short", 29, UnmappedPolicy::Reject).is_err());
}

#[test]
fn typed_vivo_xmp_reads_the_single_file_writer_output() {
    let movie = common::movie(1000, 1);
    let photo = MotionPhoto::parse(
        Input::Parts {
            still: b"\xff\xd8\xff\xd9",
            movie: &movie,
            presentation: MediaTime::new(1, 4),
        },
        ParseOptions::compatible(),
    )
    .unwrap();
    assert!(photo.vivo_xmp().unwrap().is_none());

    let written = write_vivo_single_file(
        &photo,
        &VivoSingleFileOptions::default(),
        UnmappedPolicy::Reject,
    )
    .unwrap();
    let reparsed = MotionPhoto::parse(
        Input::SingleFile(&written.files[0].bytes),
        ParseOptions::strict(),
    )
    .unwrap();
    let xmp = reparsed.vivo_xmp().unwrap().unwrap();
    assert_eq!(xmp.motion_photo_version, Some(1));
    assert_eq!(xmp.motion_photo_source, Some(1));
    assert_eq!(xmp.media_kit_version.as_deref(), Some("1.0.0.9"));

    let camera_options = VivoSingleFileOptions {
        motion_photo_source: Some(2),
        livephoto_flag: SINGLE_FILE_CAMERA_ID.into(),
        ..Default::default()
    };
    let written =
        write_vivo_single_file(&reparsed, &camera_options, UnmappedPolicy::Reject).unwrap();
    let camera = MotionPhoto::parse(
        Input::SingleFile(&written.files[0].bytes),
        ParseOptions::strict(),
    )
    .unwrap();
    assert_eq!(
        camera.vivo_xmp().unwrap().unwrap().motion_photo_source,
        Some(2)
    );
    let movie_footer = VivoFooter::parse(camera.motion_video_bytes().unwrap()).unwrap();
    assert_eq!(movie_footer.identifier, SINGLE_FILE_CAMERA_ID);
}
