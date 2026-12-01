//! Promoted vivo writer contract tests.
//!
//! The writer used to live behind the experimental-vendors feature. These
//! tests pin the stable output contract for the single-file Android Motion
//! Photo profile and the dual-file pair: canonical byte layout, GCamera/VCamera
//! XMP, vivoMediaExtInfo/vivoMediaEStream migration, probe parity and explicit
//! error paths.

#![forbid(unsafe_code)]

mod common;

use std::io::Cursor;

use liblivephoto::vivo_writer::{
    extract_hdr_gain_map, extract_original_cover, ms_to_frame_index, parse_vivo_pair,
    write_vivo_pair_minimal, write_vivo_single_file, VivoCoverTimeSource, VivoExtendStream,
    VivoExtendStreamEntry, VivoFooter, VivoSingleFileOptions, VivoWriteOptions,
    SINGLE_FILE_GALLERY_ID, STREAM_KEY_HDR_GAINMAP,
};
use liblivephoto::{
    apple::media_payloads, probe_reader, Input, MediaTime, MotionPhoto, MotionPhotoReadError,
    ParseMode, ParseOptions, ProbeOptions, ResourceRole, UnmappedPolicy,
};
use serde_json::{json, Map, Value};

const CAMERA: &str = "http://ns.google.com/photos/1.0/camera/";
const VIVO: &str = "http://ns.vivo.com/photos/1.0/camera/";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const ITEM_KEY: &str = "com.android.camera.livephoto";
const ID: &str = "1234567890123456789012345678";
const MOVIE_STREAM_KEY: u32 = 33;
const GAIN_MAP: &[u8] = b"vivo-196609-hdr-gain-map-payload";
const MOVIE_STREAM: &[u8] = b"vivo-movie-opaque-stream";

fn media_time(value: i64) -> MediaTime {
    MediaTime::new(value, 1_000_000).unwrap()
}

fn footer(identifier: &str, boxed: bool, extra: &[(&str, Value)]) -> VivoFooter {
    let mut fields = Map::new();
    fields.insert(ITEM_KEY.into(), json!(identifier));
    fields.insert("version".into(), json!(2203));
    for (key, value) in extra {
        fields.insert((*key).into(), value.clone());
    }
    VivoFooter {
        fields,
        identifier: identifier.into(),
        prefix: if boxed {
            b"vivoMediaExtInfovivo".to_vec()
        } else {
            b"vivo".to_vec()
        },
        refocus_algo_source: None,
        legacy_tail_only: false,
        start: 0,
    }
}

/// A JPEG carrying legacy MicroVideo declarations plus stale vivo properties.
/// The writer must strip both from a Motion Photo 1.0 output.
fn stale_xmp_jpeg() -> Vec<u8> {
    let packet = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}"><rdf:Description xmlns:GCamera="{CAMERA}" xmlns:VCamera="{VIVO}" GCamera:MicroVideo="1" GCamera:MicroVideoVersion="1" GCamera:MicroVideoOffset="1234" VCamera:VMotionPhotoVersion="0"/></rdf:RDF></x:xmpmeta>"#
    );
    common::jpeg(&packet)
}

/// Source sample: JPEG with a 196609 HDR Gain Map MediaExtendStream and a
/// vivo footer, paired with an MP4 carrying its own stream box and a
/// vivoMediaExtInfo footer.
fn source_single_file() -> (Vec<u8>, Vec<u8>) {
    let mut still = stale_xmp_jpeg();
    still.extend_from_slice(
        &VivoExtendStream::encode_raw(&[VivoExtendStreamEntry {
            key: STREAM_KEY_HDR_GAINMAP,
            stream_type: 0,
            data: GAIN_MAP.to_vec(),
        }])
        .unwrap(),
    );
    still.extend_from_slice(
        &footer(
            ID,
            false,
            &[
                ("com.android.camera.hdr", json!(1)),
                ("com.android.camera.imageTime", json!(19)),
                ("com.vivo.gallery.livePhoto.iosVersion", json!(1)),
                ("com.vivo.gallery.livePhoto.rotationCheck", json!(1)),
                ("com.vivo.xdr.maxGain", json!(3.5)),
            ],
        )
        .encode()
        .unwrap(),
    );

    let mut movie = common::movie(1000, 1);
    movie.extend_from_slice(
        &VivoExtendStream::encode_box(&[VivoExtendStreamEntry {
            key: MOVIE_STREAM_KEY,
            stream_type: 0,
            data: MOVIE_STREAM.to_vec(),
        }])
        .unwrap(),
    );
    movie.extend_from_slice(&common::boxed(
        b"uuid",
        &footer(
            ID,
            true,
            &[
                ("com.android.camera.imageTime", json!(21)),
                ("com.vivo.gallery.livePhoto.newCoverTime", json!(640)),
                (
                    "com.vivo.gallery.livePhoto.otherPhone.MotionRotationOffset",
                    json!(90),
                ),
                ("com.vivo.movie.extra", json!("keep")),
            ],
        )
        .encode()
        .unwrap(),
    ));
    (still, movie)
}

fn parts<'a>(still: &'a [u8], movie: &'a [u8], us: i64) -> MotionPhoto<'a> {
    MotionPhoto::parse(
        Input::Parts {
            still,
            movie,
            presentation: Some(media_time(us)),
        },
        ParseOptions::compatible(),
    )
    .expect("source parts")
}

fn write_single(bytes: &[u8]) -> Vec<u8> {
    let photo = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict())
        .expect("strict parse of vivo single-file output");
    let written = write_vivo_single_file(
        &photo,
        &VivoSingleFileOptions::default(),
        UnmappedPolicy::Reject,
    )
    .expect("single-file rewrite");
    assert_eq!(written.files.len(), 1);
    assert_eq!(written.files[0].role, ResourceRole::PrimaryStill);
    assert_eq!(written.files[0].mime, "image/jpeg");
    written.files[0].bytes.clone()
}

#[test]
fn single_file_writer_emits_a_canonical_vivo_profile() {
    let (still, movie) = source_single_file();
    let source = parts(&still, &movie, 620_000);
    let written = write_vivo_single_file(
        &source,
        &VivoSingleFileOptions::default(),
        UnmappedPolicy::Reject,
    )
    .unwrap();
    assert_eq!(written.files.len(), 1);
    assert_eq!(written.files[0].role, ResourceRole::PrimaryStill);
    assert_eq!(written.files[0].mime, "image/jpeg");
    let bytes = &written.files[0].bytes;
    assert!(bytes.starts_with(&[0xff, 0xd8]), "output must be a JPEG");

    let parsed = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict())
        .expect("strict round-trip");
    assert_eq!(parsed.presentation_time(), Some(media_time(620_000)));

    // The movie must end the file with no trailing vendor bytes.
    let invariants = parsed.layout_invariants().unwrap();
    assert!(invariants.is_canonical_single_file(), "{invariants:?}");
    assert!(invariants.video_at_end_of_file);
    assert_eq!(invariants.video_end, bytes.len() as u64);
    assert_eq!(invariants.trailing_undeclared_bytes, 0);
    assert_eq!(invariants.motion_item_length_matches, Some(true));
    assert!(!invariants.legacy_micro_video_fields);
    assert!(!invariants.mixed_motion_generations);
    assert!(!invariants.json()["legacyMicroVideoFields"]
        .as_bool()
        .unwrap());

    let still_len = parsed.still_bytes().unwrap().len();
    assert_eq!(parsed.motion_video_bytes().unwrap(), &bytes[still_len..]);
    assert_eq!(
        parsed.motion_video().extents[0].upper_bound,
        bytes.len() as u64
    );

    // Media payloads (mdat content) are byte-identical to the source movie.
    assert_eq!(
        media_payloads(&movie).unwrap(),
        media_payloads(parsed.motion_video_bytes().unwrap()).unwrap()
    );
    assert_eq!(written.report["encoded_movie_payloads_equal"], json!(true));

    let packet = parsed.xmp_bytes().unwrap().expect("rewritten XMP");
    let text = std::str::from_utf8(&packet).unwrap();
    assert!(
        text.contains(&format!(r#"xmlns:GCamera="{CAMERA}""#)),
        "{text}"
    );
    assert!(text.contains(r#"GCamera:MotionPhoto="1""#), "{text}");
    assert!(text.contains(r#"GCamera:MotionPhotoVersion="1""#), "{text}");
    assert!(
        text.contains(r#"GCamera:MotionPhotoPresentationTimestampUs="620000""#),
        "{text}"
    );
    assert!(text.contains("<Container:Directory>"), "{text}");
    assert!(
        text.contains(r#"<Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto""#),
        "{text}"
    );
    assert!(
        text.contains(&format!(r#"xmlns:VCamera="{VIVO}""#)),
        "{text}"
    );
    assert!(
        text.contains(r#"VCamera:VMotionPhotoVersion="1""#),
        "{text}"
    );
    assert!(text.contains(r#"VCamera:VMotionPhotoSource="1""#), "{text}");
    assert!(
        text.contains(r#"VCamera:VMediaKitVersion="1.0.0.9""#),
        "{text}"
    );
    // No legacy MicroVideo declarations survive, and no stale vendor values.
    assert!(!text.contains("MicroVideo"), "{text}");
    assert!(
        !text.contains(r#"VCamera:VMotionPhotoVersion="0""#),
        "{text}"
    );
    assert!(!text.contains("OpCamera:"), "{text}");
}

#[test]
fn single_file_writer_migrates_vivo_extend_data() {
    let (still, movie) = source_single_file();
    let source = parts(&still, &movie, 620_000);
    let written = write_vivo_single_file(
        &source,
        &VivoSingleFileOptions::default(),
        UnmappedPolicy::Reject,
    )
    .unwrap();
    let bytes = &written.files[0].bytes;
    let parsed = MotionPhoto::parse(Input::SingleFile(bytes), ParseOptions::strict()).unwrap();
    let output_movie = parsed.motion_video_bytes().unwrap();

    // uuid("vivoMediaExtInfo") terminates the embedded MP4.
    let out_footer = VivoFooter::parse(output_movie).unwrap();
    assert_eq!(out_footer.identifier, SINGLE_FILE_GALLERY_ID);
    assert_eq!(out_footer.prefix, b"vivoMediaExtInfovivo");
    assert_eq!(out_footer.fields[ITEM_KEY], json!(SINGLE_FILE_GALLERY_ID));
    assert_eq!(out_footer.fields["version"], json!(2203));
    // Still and movie MediaExtendInfo fields are merged.
    assert_eq!(out_footer.fields["com.android.camera.hdr"], json!(1));
    assert_eq!(out_footer.fields["com.vivo.xdr.maxGain"], json!(3.5));
    assert_eq!(out_footer.fields["com.vivo.movie.extra"], json!("keep"));
    // The evidence-backed stale dual-file keys are stripped by the transfer;
    // other source fields (such as newCoverTime) are merged through.
    for stale in [
        "com.android.camera.imageTime",
        "com.vivo.gallery.livePhoto.iosVersion",
        "com.vivo.gallery.livePhoto.rotationCheck",
        "com.vivo.gallery.livePhoto.otherPhone.MotionRotationOffset",
    ] {
        assert!(!out_footer.fields.contains_key(stale), "{stale}");
    }
    assert_eq!(
        out_footer.fields["com.vivo.gallery.livePhoto.newCoverTime"],
        json!(640)
    );

    // uuid("vivoMediaEStream") carries the migrated 196609 Gain Map and the
    // movie-owned stream.
    let stream = VivoExtendStream::parse(output_movie, out_footer.start - 8, true)
        .unwrap()
        .expect("embedded vivoMediaEStream");
    assert!(stream.boxed);
    assert_eq!(
        stream
            .get(STREAM_KEY_HDR_GAINMAP)
            .expect("gain map stream")
            .data,
        GAIN_MAP
    );
    assert_eq!(
        stream.get(MOVIE_STREAM_KEY).expect("movie stream").data,
        MOVIE_STREAM
    );
    assert_eq!(
        extract_hdr_gain_map(output_movie).unwrap().as_deref(),
        Some(GAIN_MAP)
    );
    assert_eq!(
        written.report["transferred_still_stream_keys"],
        json!([STREAM_KEY_HDR_GAINMAP])
    );
    assert_eq!(
        written.report["merged_movie_stream_keys"],
        json!([STREAM_KEY_HDR_GAINMAP, MOVIE_STREAM_KEY])
    );

    // The still keeps no vivo trailer after the transfer.
    let still_bytes = parsed.still_bytes().unwrap();
    assert!(VivoFooter::parse(still_bytes).is_err());
    assert!(!still_bytes.ends_with(GAIN_MAP));
}

#[test]
fn single_file_output_round_trips_through_probe_reader() {
    let (still, movie) = source_single_file();
    let source = parts(&still, &movie, 620_000);
    let written = write_vivo_single_file(
        &source,
        &VivoSingleFileOptions::default(),
        UnmappedPolicy::Reject,
    )
    .unwrap();
    let bytes = &written.files[0].bytes;

    for mode in [ParseMode::Compatible, ParseMode::Strict] {
        let options = ParseOptions {
            mode,
            ..ParseOptions::compatible()
        };
        let parsed = MotionPhoto::parse(Input::SingleFile(bytes), options).unwrap();
        let mut cursor = Cursor::new(bytes.as_slice());
        let result = probe_reader(
            &mut cursor,
            ProbeOptions {
                mode,
                ..ProbeOptions::compatible()
            },
        )
        .unwrap();
        assert!(result.is_motion_photo, "{mode:?}");
        assert_eq!(result.format, Some(parsed.format()), "{mode:?}");
        assert_eq!(result.dialect, Some(parsed.asset().dialect), "{mode:?}");
        assert_eq!(result.layout, Some(parsed.asset().layout), "{mode:?}");
        assert_eq!(
            result.still_range,
            Some(parsed.still().extents[0]),
            "{mode:?}"
        );
        assert_eq!(
            result.video_range,
            Some(parsed.motion_video().extents[0]),
            "{mode:?}"
        );
        assert_eq!(
            result.still_mime.as_deref(),
            Some(parsed.still().mime.as_str()),
            "{mode:?}"
        );
        assert_eq!(
            result.movie_mime.as_deref(),
            Some(parsed.motion_video().mime.as_str()),
            "{mode:?}"
        );
        assert_eq!(
            result.presentation_time,
            parsed.presentation_time(),
            "{mode:?}"
        );
        assert_eq!(result.file_size, bytes.len() as u64, "{mode:?}");
        assert_eq!(
            result.xmp.as_deref(),
            parsed.xmp_bytes().unwrap().as_deref(),
            "{mode:?}"
        );
    }
}

#[test]
fn single_file_writer_is_idempotent() {
    let (still, movie) = source_single_file();
    let source = parts(&still, &movie, 620_000);
    let first = write_vivo_single_file(
        &source,
        &VivoSingleFileOptions::default(),
        UnmappedPolicy::Reject,
    )
    .unwrap()
    .files[0]
        .bytes
        .clone();
    let second = write_single(&first);
    assert_eq!(first, second);
}

#[test]
fn pair_writer_round_trips_identifier_and_cover_time() {
    let movie = common::movie(1000, 1);
    let still = common::jpeg(&common::xmp(movie.len(), 669_000, ""));
    let source = parts(&still, &movie, 669_000);
    let options = VivoWriteOptions {
        new_cover_time_ms: Some(600),
        embed_original_cover: true,
        ..VivoWriteOptions::default()
    };
    let written = write_vivo_pair_minimal(&source, ID, &options, UnmappedPolicy::Reject).unwrap();
    assert_eq!(written.files.len(), 2);
    assert_eq!(written.files[0].role, ResourceRole::PrimaryStill);
    assert_eq!(written.files[0].mime, "image/jpeg");
    assert_eq!(written.files[1].role, ResourceRole::PrimaryMotionVideo);
    assert_eq!(written.files[1].mime, "video/mp4");

    let pair = parse_vivo_pair(&written.files[0].bytes, &written.files[1].bytes, Some(30)).unwrap();
    assert_eq!(pair.identifier, ID);
    assert_eq!(pair.still_footer.identifier, ID);
    assert_eq!(pair.movie_footer.identifier, ID);
    assert_eq!(pair.still_footer.prefix, b"vivo");
    assert_eq!(pair.movie_footer.prefix, b"vivoMediaExtInfovivo");
    assert!(!pair.is_ios_version);
    let cover = pair.cover_time.expect("cover time");
    assert_eq!(cover.time, media_time(600_000));
    assert_eq!(cover.source, VivoCoverTimeSource::NewCoverTimeMs);

    // Both files are independently framed: JPEG still and MP4 movie.
    assert!(written.files[0].bytes.starts_with(&[0xff, 0xd8]));
    assert_eq!(&written.files[1].bytes[4..8], b"ftyp");
    // imageTime is derived from the source presentation time (669 ms), not
    // from the explicit newCoverTime override.
    let movie_footer = VivoFooter::parse(&written.files[1].bytes).unwrap();
    assert_eq!(
        movie_footer.fields["com.android.camera.imageTime"],
        json!(ms_to_frame_index(669, 30).unwrap())
    );

    // The still XMP is a dual-file (inactive) Motion Photo declaration with no
    // MicroVideo mix.
    let output = MotionPhoto::parse(
        Input::Parts {
            still: &written.files[0].bytes,
            movie: &written.files[1].bytes,
            presentation: Some(cover.time),
        },
        ParseOptions::compatible(),
    )
    .unwrap();
    assert_eq!(output.presentation_time(), Some(media_time(600_000)));
    let packet = output.xmp_bytes().unwrap().expect("pair still XMP");
    let text = std::str::from_utf8(&packet).unwrap();
    assert!(!text.contains("MicroVideo"), "{text}");
    assert!(text.contains(r#"GCamera:MotionPhoto="0""#), "{text}");
    assert!(
        !text.contains(r#"GCamera:MotionPhotoVersion="1""#),
        "dual-file still must not activate the single-file directory: {text}"
    );

    // The original cover JPEG is embedded under stream key 65537.
    let embedded = extract_original_cover(&written.files[1].bytes)
        .unwrap()
        .expect("embedded cover");
    assert_eq!(embedded, written.files[0].bytes[..pair.still_footer.start]);
    assert_eq!(
        liblivephoto_format::jpeg_image_end(&embedded, 0).unwrap(),
        embedded.len()
    );
}

#[test]
fn pair_writer_derives_cover_time_from_the_source_presentation_time() {
    let movie = common::movie(1000, 1);
    let still = common::jpeg(&common::xmp(movie.len(), 0, ""));
    let source = parts(&still, &movie, 669_000);
    let written = write_vivo_pair_minimal(
        &source,
        ID,
        &VivoWriteOptions::default(),
        UnmappedPolicy::Reject,
    )
    .unwrap();
    let pair = parse_vivo_pair(&written.files[0].bytes, &written.files[1].bytes, Some(30)).unwrap();
    let frame = ms_to_frame_index(669, 30).unwrap();
    assert_eq!(frame, 20);
    let cover = pair.cover_time.expect("derived cover time");
    assert_eq!(
        cover.source,
        VivoCoverTimeSource::ImageTimeFrameIndex {
            frame_index: 20,
            fps: 30,
        }
    );
    assert_eq!(cover.time, media_time(667_000));
    assert_eq!(
        written.report["resolved_cover_time"]["source"]["image_time_frame_index"],
        json!({ "frame_index": 20, "fps": 30 })
    );
}

#[test]
fn writers_reject_a_non_jpeg_still() {
    let movie = common::movie(1000, 1);
    let heif = common::heif(b"heic");
    let photo = MotionPhoto::parse(
        Input::Parts {
            still: &heif,
            movie: &movie,
            presentation: None,
        },
        ParseOptions::compatible(),
    )
    .unwrap();
    for error in [
        write_vivo_pair_minimal(
            &photo,
            ID,
            &VivoWriteOptions::default(),
            UnmappedPolicy::Reject,
        )
        .expect_err("pair writer must reject a HEIF still"),
        write_vivo_single_file(
            &photo,
            &VivoSingleFileOptions::default(),
            UnmappedPolicy::Reject,
        )
        .expect_err("single-file writer must reject a HEIF still"),
    ] {
        match error {
            MotionPhotoReadError::MetadataMismatch(message) => {
                assert!(message.contains("JPEG"), "{message}");
            }
            other => panic!("unexpected non-JPEG error {other:?}"),
        }
    }

    // A zero frame rate has no vivo imageTime mapping and is rejected.
    let still = common::jpeg(&common::xmp(movie.len(), 0, ""));
    let source = parts(&still, &movie, 0);
    let error = write_vivo_pair_minimal(
        &source,
        ID,
        &VivoWriteOptions {
            video_fps: 0,
            ..VivoWriteOptions::default()
        },
        UnmappedPolicy::Reject,
    )
    .expect_err("zero fps must be rejected");
    assert!(matches!(
        error,
        MotionPhotoReadError::MetadataMismatch(message) if message.contains("fps")
    ));

    // The vivo footer requires an exact 28-byte printable identifier.
    assert!(write_vivo_pair_minimal(
        &source,
        "short",
        &VivoWriteOptions::default(),
        UnmappedPolicy::Reject
    )
    .is_err());
}

#[test]
fn experimental_alias_still_names_the_promoted_writer() {
    // The pre-M3 module path keeps resolving to the promoted writer types.
    let options: liblivephoto::experimental_vivo::VivoSingleFileOptions =
        VivoSingleFileOptions::default();
    assert_eq!(options.livephoto_flag, SINGLE_FILE_GALLERY_ID);
    fn same_options(
        _promoted: VivoWriteOptions,
        _alias: liblivephoto::experimental_vivo::VivoWriteOptions,
    ) {
    }
    same_options(
        VivoWriteOptions::default(),
        liblivephoto::experimental_vivo::VivoWriteOptions::default(),
    );
}
