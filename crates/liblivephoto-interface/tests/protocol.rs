use liblivephoto_interface::*;
use serde_json::json;
#[path = "common/mod.rs"]
mod common;

#[test]
fn explicit_samsung_selection_does_not_parse_or_rewrite_an_ambiguous_asset() {
    let source = include_bytes!("data/fixtures/vendor-selection/distinct-ambiguous.jpg");
    let a = include_bytes!("data/fixtures/vendor-selection/movie-a.mp4");
    let b = include_bytes!("data/fixtures/vendor-selection/movie-b.mp4");
    assert!(!process(r#"{"action":"extract"}"#, source, &[]).success);
    for (index, expected) in [
        ("0", a.as_slice()),
        ("2", b.as_slice()),
        ("3", a.as_slice()),
    ] {
        let result = process(
            &json!({"action":"extract","samsungRecordIndex":index}).to_string(),
            source,
            &[],
        );
        assert!(result.success, "{:?}", result.metadata);
        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].bytes, expected);
        assert_eq!(result.metadata["role"], "uninterpreted");
        assert_eq!(result.files[0].resource_id, None);
    }
    for request in [
        json!({"action":"extract","samsungRecordIndex":0}),
        json!({"action":"metadata","samsungRecordIndex":"0"}),
        json!({"action":"extract","samsungRecordIndex":"0","resourceIds":[0]}),
        json!({"action":"extract","samsungRecordIndex":"0","time":{"value":"1","timescale":1}}),
    ] {
        let result = process(&request.to_string(), source, &[]);
        assert!(!result.success);
        assert!(result.files.is_empty());
        assert_eq!(result.metadata["error"]["code"], "invalidRequest");
    }
    assert!(
        !process(
            r#"{"action":"extract","samsungRecordIndex":"0"}"#,
            source,
            a
        )
        .success
    );
}

#[test]
fn conformance_profiles_report_rule_kinds_and_reject_ambiguous_associations() {
    let image = common::heif_with_properties(&[
        common::boxed(b"colr", b"profraw-icc"),
        common::boxed(b"colr", b"nclx\0\x02\0\x02\0\x09\x80"),
    ]);
    let result = process(
        r#"{"action":"conformance","profile":"heif-color-2025"}"#,
        &image,
        &[],
    );
    assert!(result.success);
    assert_eq!(result.metadata["checkedRequiredRulesSatisfied"], true);
    assert!(result.files.is_empty());
    let bad = common::heif_with_properties(&[
        common::boxed(b"colr", b"profraw-icc"),
        common::boxed(b"colr", b"nclx\0\x09\0\x12\0\x09\x80"),
    ]);
    let result = process(
        r#"{"action":"conformance","profile":"heif-color-2025"}"#,
        &bad,
        &[],
    );
    assert!(!result.success);
    assert_eq!(result.metadata["issues"][0]["kind"], "Violation");
    let movie = common::many_frame_movie(3, 2);
    let result = process(
        r#"{"action":"conformance","profile":"google-video-container-1.0","trackIds":[1,2]}"#,
        &movie,
        &[],
    );
    assert!(result.success, "{:?}", result.metadata);
    let result = process(
        r#"{"action":"conformance","profile":"google-video-container-1.0","trackIds":[1]}"#,
        &movie,
        &[],
    );
    assert!(!result.success);
    assert_eq!(result.metadata["issues"][0]["kind"], "Unsupported");
    for request in [
        r#"{"action":"conformance","profile":[]}"#,
        r#"{"action":"conformance","profile":"invented"}"#,
        r#"{"action":"conformance","profile":"google-video-container-1.0","trackIds":[1,1]}"#,
        r#"{"action":"conformance","profile":"google-video-container-1.0","trackIds":[1,2,3]}"#,
    ] {
        let result = process(request, &movie, &[]);
        assert!(!result.success);
        assert_eq!(result.metadata["error"]["code"], "invalidRequest");
    }
    assert!(
        !process(
            r#"{"action":"conformance","profile":"heif-color-2025"}"#,
            &image,
            b"unused"
        )
        .success
    );
}
#[test]
fn protocol_returns_exact_bytes_and_explicit_plan_failures() {
    let still = include_bytes!("data/web/public/demo/cover.jpg");
    let movie = include_bytes!("data/web/public/demo/motion.mp4");
    let built=process(&json!({"action":"build","inputKind":"parts","time":{"value":"13","timescale":16},"target":"google-jpeg"}).to_string(),still,movie);
    assert!(built.success);
    let bytes = &built.files[0].bytes;
    let extract = process(
        r#"{"action":"extract","still":false,"video":true,"xmp":false}"#,
        bytes,
        &[],
    );
    assert!(extract.success);
    assert_eq!(extract.files[0].bytes, movie);
    let envelope = extract.into_envelope().unwrap();
    assert_eq!(&envelope[..4], b"LLP1");
    assert!(envelope.ends_with(movie));
    let blocked = process(
        r#"{"action":"build","inputKind":"parts","time":{"value":"1","timescale":3},"target":"google-jpeg"}"#,
        still,
        movie,
    );
    assert!(!blocked.success);
    assert!(blocked.files.is_empty());
    assert!(blocked.metadata["blockers"].is_array());
}
#[test]
fn vendor_build_targets_are_exposed_through_the_protocol() {
    let still = include_bytes!("data/web/public/demo/cover.jpg");
    let movie = include_bytes!("data/web/public/demo/motion.mp4");
    for (target, expected_files) in [
        ("oplus-jpeg", 1),
        ("vivo-jpeg", 1),
        ("xiaomi-jpeg", 1),
        ("google-jpeg", 1),
    ] {
        let built = process(
            &json!({"action":"build","inputKind":"parts","time":{"value":"13","timescale":16},"target":target})
                .to_string(),
            still,
            movie,
        );
        assert!(built.success, "{target}: {:?}", built.metadata);
        assert_eq!(built.files.len(), expected_files, "{target}");
        assert_eq!(
            built.metadata["target"],
            format!("{:?}", target_profile(target))
        );
        assert_eq!(
            built.metadata["consumerAcceptance"].as_str(),
            Some("Unverified"),
            "{target}"
        );
    }
    let pair = process(
        &json!({"action":"build","inputKind":"parts","time":{"value":"13","timescale":16},"target":"vivo-pair","pairId":"motionphoto00010001000000000"})
            .to_string(),
        still,
        movie,
    );
    assert!(pair.success, "{:?}", pair.metadata);
    assert_eq!(pair.files.len(), 2);
    let no_pair = process(
        &json!({"action":"build","inputKind":"parts","time":{"value":"13","timescale":16},"target":"vivo-pair"})
            .to_string(),
        still,
        movie,
    );
    assert!(!no_pair.success);
}

fn target_profile(name: &str) -> liblivephoto::TargetProfile {
    match name {
        "oplus-jpeg" => liblivephoto::TargetProfile::OplusJpeg,
        "vivo-jpeg" => liblivephoto::TargetProfile::VivoJpeg,
        "xiaomi-jpeg" => liblivephoto::TargetProfile::XiaomiJpeg,
        "google-jpeg" => liblivephoto::TargetProfile::AndroidJpeg,
        _ => unreachable!(),
    }
}
#[test]
fn request_type_errors_and_metadata_only_inputs_are_clear() {
    let still = include_bytes!("data/web/public/demo/cover.jpg");
    let bad = process(
        r#"{"action":"parse","disableThirdParty":"true"}"#,
        still,
        &[],
    );
    assert!(!bad.success);
    assert_eq!(bad.metadata["error"]["code"], "invalidRequest");
    let metadata = process(r#"{"action":"metadata"}"#, still, &[]);
    assert!(metadata.success);
    assert_eq!(metadata.metadata["verifiedMotion"], false);
    assert!(!process(r#"{"action":"metadata"}"#, still, b"unused movie").success);
}
#[test]
fn physical_movie_brand_and_absent_optional_xmp_are_reported() {
    let movie = include_bytes!("data/web/public/demo/apple-paired.mov");
    let still = include_bytes!("data/web/public/demo/cover.jpg");
    let optimized = process(r#"{"action":"optimize"}"#, movie, &[]);
    assert!(optimized.success);
    assert_eq!(optimized.files[0].mime, "video/quicktime");
    assert_eq!(optimized.files[0].name, "movie.mov");
    let extracted = process(
        r#"{"action":"extract","inputKind":"parts","still":false,"video":false,"xmp":true}"#,
        still,
        movie,
    );
    assert!(extracted.success);
    assert!(extracted.files.is_empty());
    assert_eq!(extracted.metadata["unavailable"], json!(["xmp"]));
}
#[test]
fn agtm_binding_returns_complete_raw_metadata_and_source_classification_stays_unverified() {
    let movie = include_bytes!("data/fixtures/bindings/agtm-video.mp4");
    let image = include_bytes!("data/fixtures/bindings/agtm-motion.jpg");
    let raw = include_bytes!("data/fixtures/bindings/agtm-raw.bin");
    let video_result = process(
        r#"{"action":"agtm","videoInput":true,"time":{"value":"1","timescale":1}}"#,
        movie,
        &[],
    );
    let image_result = process(r#"{"action":"agtm"}"#, image, &[]);
    for result in [video_result, image_result] {
        assert!(result.success);
        assert_eq!(result.files[0].bytes, raw);
        assert_eq!(
            result.metadata["samples"][0]["metadata"]["rules"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(result.metadata["renderedPixels"], false);
    }
    let classification = process(
        r#"{"action":"classify-metadata"}"#,
        include_bytes!("data/fixtures/bindings/collection.json"),
        &[],
    );
    assert!(classification.success);
    assert_eq!(classification.metadata["declaresMotion"], true);
    assert_eq!(classification.metadata["verifiedMotion"], false);
}
#[test]
fn raw_metadata_blocks_are_exact_source_bytes_including_complete_large_trailers() {
    let mut large = include_bytes!("data/web/public/demo/cover.jpg").to_vec();
    large.extend(vec![0x55; 1024 * 1024]);
    let complete = process(r#"{"action":"extract-metadata"}"#, &large, &[]);
    assert!(complete.success);
    assert_eq!(
        complete.files.last().unwrap().bytes,
        vec![0x55; 1024 * 1024]
    );
    assert_eq!(
        complete.metadata["collection"]["blocks"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["rawComplete"],
        false
    );
    let image = include_bytes!("data/fixtures/bindings/agtm-motion.jpg");
    let result = process(r#"{"action":"extract-metadata"}"#, image, &[]);
    assert!(result.success);
    let collection = liblivephoto::MetadataEngine::new()
        .parse(image, &liblivephoto::HandlerOptions::default())
        .unwrap();
    assert_eq!(result.files.len(), collection.blocks.len());
    for (file, block) in result.files.iter().zip(&collection.blocks) {
        let expected = block
            .extents
            .iter()
            .flat_map(|e| &image[e.lower_bound as usize..e.upper_bound as usize])
            .copied()
            .collect::<Vec<_>>();
        assert_eq!(file.bytes, expected);
        assert_eq!(file.resource_id, None);
    }
    assert!(
        !process(
            r#"{"action":"extract-metadata","blockIds":[0,0]}"#,
            image,
            &[]
        )
        .success
    );
}

#[test]
fn xmp_action_reads_raw_xml_and_container_packets() {
    let xml = common::xmp(64, 123_000, "");
    let result = process(r#"{"action":"xmp"}"#, xml.as_bytes(), &[]);
    assert!(result.success, "{:?}", result.metadata);
    assert_eq!(result.metadata["camera"]["MotionPhoto"], "1");
    assert_eq!(result.metadata["directory"][1]["semantic"], "MotionPhoto");
    assert!(result.files.is_empty());

    let movie = common::movie(1000, 1);
    let jpeg = [
        common::jpeg(&common::xmp(movie.len(), 123_000, "")),
        movie.clone(),
    ]
    .concat();
    let result = process(r#"{"action":"xmp"}"#, &jpeg, &[]);
    assert!(result.success, "{:?}", result.metadata);
    assert_eq!(result.metadata["camera"]["MotionPhoto"], "1");
    assert_eq!(result.metadata["camera"]["MotionPhotoVersion"], "1");

    let still = common::heif(b"heic");
    let photo = liblivephoto::MotionPhoto::parse(
        liblivephoto::Input::Parts {
            still: &still,
            movie: &movie,
            presentation: liblivephoto::MediaTime::new(123, 1000),
        },
        liblivephoto::ParseOptions::strict(),
    )
    .unwrap();
    let output = photo
        .plan(
            liblivephoto::TargetProfile::AndroidHeif,
            liblivephoto::WritePolicy::default(),
        )
        .execute()
        .unwrap();
    let result = process(r#"{"action":"xmp"}"#, &output.files[0].bytes, &[]);
    assert!(result.success, "{:?}", result.metadata);
    assert_eq!(result.metadata["camera"]["MotionPhoto"], "1");
    assert_eq!(result.metadata["directory"][1]["semantic"], "MotionPhoto");
}

#[test]
fn check_reports_layout_invariants_for_canonical_single_file() {
    let movie = common::movie(1000, 1);
    let jpeg = [
        common::jpeg(&common::xmp(movie.len(), 123_000, "")),
        movie.clone(),
    ]
    .concat();
    let result = process(r#"{"action":"check"}"#, &jpeg, &[]);
    assert!(result.success, "{:?}", result.metadata);
    let layout = &result.metadata["layoutInvariants"];
    assert_eq!(layout["videoAtEndOfFile"], true, "{layout}");
    assert_eq!(layout["trailingUndeclaredBytes"], "0", "{layout}");
    assert_eq!(layout["motionItemLengthMatches"], true, "{layout}");
    assert_eq!(layout["canonicalSingleFile"], true, "{layout}");
    let checks = result.metadata["structuralChecks"].as_str().unwrap();
    assert!(checks.contains("LayoutInvariants"), "{checks}");
    let summary = &result.metadata["videoSummary"];
    assert_eq!(summary["durationMs"], 2000, "{summary}");
    assert_eq!(summary["videoCodec"], "avc1", "{summary}");
    assert_eq!(summary["moovBeforeMdat"], true, "{summary}");
    assert_eq!(summary["schemaVersion"], 1, "{summary}");
}

#[test]
fn demux_and_strip_actions_return_clean_resources() {
    let movie = common::movie(1000, 1);
    let input = [
        common::jpeg(&common::xmp(movie.len(), 123_000, "")),
        movie.clone(),
    ]
    .concat();
    let demuxed = process(r#"{"action":"demux"}"#, &input, &[]);
    assert!(demuxed.success, "{:?}", demuxed.metadata);
    assert_eq!(demuxed.files.len(), 2);
    assert_eq!(demuxed.files[0].mime, "image/jpeg");
    assert_eq!(demuxed.files[1].mime, "video/mp4");
    assert_eq!(demuxed.files[1].bytes, movie);
    assert!(demuxed.metadata["presentationTime"]["value"].is_string());
    assert_eq!(
        demuxed.metadata["layoutInvariants"]["videoAtEndOfFile"],
        true
    );
    assert_eq!(demuxed.metadata["videoSummary"]["durationMs"], 2000);
    assert_eq!(demuxed.metadata["videoSummary"]["videoCodec"], "avc1");

    let stripped = process(r#"{"action":"strip"}"#, &input, &[]);
    assert!(stripped.success, "{:?}", stripped.metadata);
    assert_eq!(stripped.files.len(), 1);
    assert_eq!(stripped.files[0].mime, "image/jpeg");
    let reparsed = process(r#"{"action":"parse"}"#, &stripped.files[0].bytes, &[]);
    assert!(
        !reparsed.success,
        "stripped still is still recognized as a motion asset"
    );
}

#[test]
fn probe_action_reports_bounded_recognition_and_ranges() {
    let input = common::input(123_000, 1);
    let result = process(r#"{"action":"probe"}"#, &input, &[]);
    assert!(result.success, "{:?}", result.metadata);
    let probe = &result.metadata["probe"];
    assert_eq!(probe["isMotionPhoto"], true, "{probe}");
    assert_eq!(probe["format"], "AndroidMotionPhoto", "{probe}");
    assert_eq!(probe["layout"], "AppendedResources", "{probe}");
    let start: u64 = probe["videoRange"]["start"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let end: u64 = probe["videoRange"]["end"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(start < end, "{probe}");
    assert_eq!(end, input.len() as u64, "{probe}");
    assert_eq!(probe["fileSize"], input.len().to_string(), "{probe}");
    let read: u64 = probe["bytesRead"].as_str().unwrap().parse().unwrap();
    assert!(read > 0 && read < input.len() as u64 * 4, "{probe}");

    let still = include_bytes!("data/web/public/demo/cover.jpg");
    let result = process(r#"{"action":"probe"}"#, still, &[]);
    assert!(result.success, "{:?}", result.metadata);
    assert_eq!(result.metadata["probe"]["isMotionPhoto"], false);
}

type StreamingFile = (String, String, Vec<u8>);

fn read_streaming_envelope(bytes: &[u8]) -> (serde_json::Value, Vec<StreamingFile>) {
    assert!(bytes.starts_with(b"LLP1"), "envelope magic");
    let mut position = 4usize;
    let field = |position: &mut usize| -> Vec<u8> {
        let length =
            u32::from_be_bytes(bytes[*position..*position + 4].try_into().unwrap()) as usize;
        *position += 4;
        let value = bytes[*position..*position + length].to_vec();
        *position += length;
        value
    };
    let header = field(&mut position);
    let header: serde_json::Value = serde_json::from_slice(&header).unwrap();
    let count = u32::from_be_bytes(bytes[position..position + 4].try_into().unwrap()) as usize;
    position += 4;
    let mut files = Vec::new();
    for _ in 0..count {
        let mime = String::from_utf8(field(&mut position)).unwrap();
        let name = String::from_utf8(field(&mut position)).unwrap();
        let _id = i64::from_be_bytes(bytes[position..position + 8].try_into().unwrap());
        position += 8;
        let length = u32::from_be_bytes(bytes[position..position + 4].try_into().unwrap()) as usize;
        position += 4;
        let data = bytes[position..position + length].to_vec();
        position += length;
        files.push((mime, name, data));
    }
    assert_eq!(position, bytes.len(), "trailing envelope bytes");
    (header, files)
}

#[test]
fn streaming_reader_demux_and_strip_envelopes_are_bounded() {
    use liblivephoto::{Input, MotionPhoto, ParseOptions};
    let input = common::input(123_000, 1);
    let photo = MotionPhoto::parse(Input::SingleFile(&input), ParseOptions::strict()).unwrap();
    let movie = photo.motion_video_bytes().unwrap().to_vec();

    let mut demuxed = Vec::new();
    process_streaming_reader(
        r#"{"action":"demux"}"#,
        &mut std::io::Cursor::new(&input),
        &mut demuxed,
    )
    .unwrap();
    let (header, files) = read_streaming_envelope(&demuxed);
    assert_eq!(header["success"], true, "{header}");
    assert_eq!(files.len(), 2, "{files:?}");
    assert_eq!(files[0].0, "image/jpeg");
    assert_eq!(files[1].0, "video/mp4");
    assert_eq!(files[1].2, movie);
    assert!(files[0].2.starts_with(&[0xff, 0xd8]));
    let reparsed = MotionPhoto::parse(Input::SingleFile(&files[0].2), ParseOptions::compatible());
    assert!(reparsed.is_err(), "demuxed still must not parse as motion");

    let mut stripped = Vec::new();
    process_streaming_reader(
        r#"{"action":"strip"}"#,
        &mut std::io::Cursor::new(&input),
        &mut stripped,
    )
    .unwrap();
    let (header, files) = read_streaming_envelope(&stripped);
    assert_eq!(header["success"], true, "{header}");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].0, "image/jpeg");
    assert!(
        MotionPhoto::parse(Input::SingleFile(&files[0].2), ParseOptions::compatible()).is_err()
    );
}

#[test]
fn streaming_reader_probe_parse_and_extract_envelopes() {
    let input = common::input(123_000, 1);
    let mut probed = Vec::new();
    process_streaming_reader(
        r#"{"action":"probe"}"#,
        &mut std::io::Cursor::new(&input),
        &mut probed,
    )
    .unwrap();
    let (header, files) = read_streaming_envelope(&probed);
    assert_eq!(header["success"], true);
    assert!(files.is_empty());
    assert_eq!(header["metadata"]["probe"]["isMotionPhoto"], true);
    assert!(header["metadata"]["streamed"].as_bool().unwrap());

    let mut parsed = Vec::new();
    process_streaming_reader(
        r#"{"action":"parse"}"#,
        &mut std::io::Cursor::new(&input),
        &mut parsed,
    )
    .unwrap();
    let (header, _) = read_streaming_envelope(&parsed);
    assert_eq!(header["success"], true);
    assert_eq!(header["metadata"]["videoSummary"]["videoCodec"], "avc1");
    assert_eq!(header["metadata"]["videoSummary"]["durationMs"], 2000);

    let mut extracted = Vec::new();
    process_streaming_reader(
        r#"{"action":"extract","still":false,"video":true,"xmp":true}"#,
        &mut std::io::Cursor::new(&input),
        &mut extracted,
    )
    .unwrap();
    let (header, files) = read_streaming_envelope(&extracted);
    assert_eq!(header["success"], true);
    assert_eq!(
        files.len(),
        2,
        "{:?}",
        files.iter().map(|f| (&f.0, &f.1)).collect::<Vec<_>>()
    );
    assert_eq!(files[0].0, "video/mp4");
    assert_eq!(files[1].1, "resource-2.xmp");
}
