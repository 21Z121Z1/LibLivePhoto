//! Streaming probe contract tests: bounded reads, semantic consistency with
//! MotionPhoto::parse, vendor trailers and large-file read budgets.
mod common;
use liblivephoto::*;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const MIB: u64 = 1024 * 1024;

// ---------------------------------------------------------------------------
// Counting reader: exact read accounting plus logical position validation.
// ---------------------------------------------------------------------------

struct CountingReader<R> {
    inner: R,
    bytes_read: u64,
    reads: u64,
    max_read: usize,
    position: u64,
    size: u64,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buf)?;
        self.bytes_read += count as u64;
        self.reads += 1;
        self.max_read = self.max_read.max(count);
        self.position += count as u64;
        assert!(self.position <= self.size, "read past declared file size");
        Ok(count)
    }
}

impl<R: Seek> Seek for CountingReader<R> {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let position = self.inner.seek(target)?;
        assert!(position <= self.size, "seek past declared file size");
        self.position = position;
        Ok(position)
    }
}

struct Outcome {
    result: std::result::Result<ProbeResult, MotionPhotoReadError>,
    bytes_read: u64,
    reads: u64,
    max_read: usize,
}

fn probe_bytes(bytes: &[u8], options: ProbeOptions) -> Outcome {
    let size = bytes.len() as u64;
    let mut reader = CountingReader {
        inner: Cursor::new(bytes.to_vec()),
        bytes_read: 0,
        reads: 0,
        max_read: 0,
        position: 0,
        size,
    };
    let result = probe_reader(&mut reader, options);
    Outcome {
        result,
        bytes_read: reader.bytes_read,
        reads: reader.reads,
        max_read: reader.max_read,
    }
}

fn probe_file(path: &Path, options: ProbeOptions) -> Outcome {
    let file = std::fs::File::open(path).expect("probe file opens");
    let size = file.metadata().expect("probe file metadata").len();
    let mut reader = CountingReader {
        inner: file,
        bytes_read: 0,
        reads: 0,
        max_read: 0,
        position: 0,
        size,
    };
    let result = probe_reader(&mut reader, options);
    Outcome {
        result,
        bytes_read: reader.bytes_read,
        reads: reader.reads,
        max_read: reader.max_read,
    }
}

fn probe_options(mode: ParseMode) -> ProbeOptions {
    ProbeOptions {
        mode,
        ..ProbeOptions::compatible()
    }
}

fn parse_options(mode: ParseMode) -> ParseOptions {
    ParseOptions {
        mode,
        ..ParseOptions::compatible()
    }
}

/// Compare recognition and resource geometry with the reference parser. Both
/// rejections and reported errors are accepted as long as the probe never
/// reports a motion photo the parser rejects.
fn assert_consistent(label: &str, bytes: &[u8], mode: ParseMode) -> Outcome {
    let parsed = MotionPhoto::parse(Input::SingleFile(bytes), parse_options(mode));
    let outcome = probe_bytes(bytes, probe_options(mode));
    match (&parsed, &outcome.result) {
        (Ok(photo), Ok(result)) => {
            assert!(
                result.is_motion_photo,
                "{label}/{mode:?}: probe missed a parsed motion photo"
            );
            assert_eq!(
                result.format,
                Some(photo.format()),
                "{label}/{mode:?}: format"
            );
            assert_eq!(
                result.dialect,
                Some(photo.asset().dialect),
                "{label}/{mode:?}: dialect"
            );
            assert_eq!(
                result.layout,
                Some(photo.asset().layout),
                "{label}/{mode:?}: layout"
            );
            assert_eq!(
                result.still_range,
                Some(photo.still().extents[0]),
                "{label}/{mode:?}: still range"
            );
            assert_eq!(
                result.video_range,
                Some(photo.motion_video().extents[0]),
                "{label}/{mode:?}: video range"
            );
            assert_eq!(
                result.still_mime.as_deref(),
                Some(photo.still().mime.as_str()),
                "{label}/{mode:?}: still mime"
            );
            assert_eq!(
                result.movie_mime.as_deref(),
                Some(photo.motion_video().mime.as_str()),
                "{label}/{mode:?}: movie mime"
            );
            assert_eq!(
                result.presentation_time,
                photo.presentation_time(),
                "{label}/{mode:?}: presentation time"
            );
            assert_eq!(result.file_size, bytes.len() as u64, "{label}: file size");
            assert!(result.bytes_read <= result.file_size, "{label}: bytes_read");
            assert_eq!(
                result.bytes_read,
                outcome.result.as_ref().unwrap().bytes_read,
                "{label}: reported bytes_read"
            );
            if let Ok(Some(packet)) = photo.xmp_bytes() {
                assert_eq!(
                    result.xmp.as_deref(),
                    Some(packet.as_ref()),
                    "{label}/{mode:?}: original XMP packet"
                );
            }
        }
        (Ok(photo), Err(error)) => panic!(
            "{label}/{mode:?}: parse succeeded with dialect {:?} but probe failed: {error:?}",
            photo.asset().dialect
        ),
        (Err(_), Ok(result)) => assert!(
            !result.is_motion_photo,
            "{label}/{mode:?}: parse rejected the input but the probe reported a motion photo"
        ),
        (Err(_), Err(_)) => {}
    }
    assert!(
        outcome.max_read <= ProbeOptions::compatible().max_metadata_bytes,
        "{label}: single read exceeded max_metadata_bytes"
    );
    outcome
}

fn expect_motion<'a>(outcome: &'a Outcome, label: &str) -> &'a ProbeResult {
    match &outcome.result {
        Ok(result) => {
            assert!(result.is_motion_photo, "{label}: expected a motion photo");
            result
        }
        Err(error) => panic!("{label}: expected a motion photo, got {error:?}"),
    }
}

fn expect_not_motion(outcome: &Outcome, label: &str) {
    match &outcome.result {
        Ok(result) => assert!(
            !result.is_motion_photo,
            "{label}: expected not a motion photo"
        ),
        Err(error) => panic!("{label}: expected a clean negative result, got {error:?}"),
    }
}

fn tag20(tag: &str) -> Vec<u8> {
    let mut bytes = tag.as_bytes().to_vec();
    bytes.resize(20, 0);
    bytes
}

fn compose(still: &[u8], movie: &[u8], target: TargetProfile) -> Vec<u8> {
    let photo = MotionPhoto::parse(
        Input::Parts {
            still,
            movie,
            presentation: MediaTime::new(13, 16),
        },
        ParseOptions::strict(),
    )
    .expect("composed source parses");
    let plan = photo.plan(target, WritePolicy::default());
    assert!(plan.can_execute(), "composition plan is executable");
    plan.execute().expect("composition executes").files[0]
        .bytes
        .clone()
}

// ---------------------------------------------------------------------------
// Standard Android directory fixtures
// ---------------------------------------------------------------------------

fn standard_input(timestamp: i64) -> Vec<u8> {
    let movie = common::movie(1000, 1);
    let still = common::jpeg(&common::xmp(movie.len(), timestamp, ""));
    [still, movie].concat()
}

#[test]
fn demo_motion_photo_matches_parse_and_reads_less_than_the_file() {
    let bytes = include_bytes!("data/web/public/demo/motion-photo.jpg");
    for mode in [ParseMode::Strict, ParseMode::Compatible] {
        let outcome = assert_consistent("demo", bytes, mode);
        let result = expect_motion(&outcome, "demo");
        assert_eq!(result.format, Some(AssetFormat::AndroidMotionPhoto));
        assert_eq!(result.dialect, Some(VendorDialect::AndroidStandard));
        assert_eq!(result.layout, Some(PhysicalLayout::AppendedResources));
        assert!(outcome.bytes_read < 2 * MIB);
        assert!(outcome.reads < 10_000);
        assert!(result.bytes_read <= result.file_size);
        eprintln!(
            "measure demo mode={mode:?} file_size={} bytes_read={} reads={}",
            result.file_size, result.bytes_read, outcome.reads
        );
    }
}

#[test]
fn standard_directory_variants_match_parse() {
    let movie = common::movie(1000, 1);
    let timestamp = 1_417_000i64;

    // The shared fixture uses Camera: + Container: namespaces and rdf:Seq.
    let container_form = standard_input(timestamp);

    // GCamera: + GContainer: namespace prefix variant (same canonical URIs).
    let gcontainer_xmp = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" xmlns:GContainer="http://ns.google.com/photos/1.0/container/" xmlns:GContainerItem="http://ns.google.com/photos/1.0/container/item/" GCamera:MotionPhoto="1" GCamera:MotionPhotoVersion="1" GCamera:MotionPhotoPresentationTimestampUs="{timestamp}"><GContainer:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><GContainer:Item GContainerItem:Mime="image/jpeg" GContainerItem:Semantic="Primary" GContainerItem:Length="0" GContainerItem:Padding="0"/></rdf:li><rdf:li rdf:parseType="Resource"><GContainer:Item GContainerItem:Mime="video/mp4" GContainerItem:Semantic="MotionPhoto" GContainerItem:Length="{}" GContainerItem:Padding="0"/></rdf:li></rdf:Seq></GContainer:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#,
        movie.len()
    );
    let gcontainer_form = [common::jpeg(&gcontainer_xmp), movie.clone()].concat();

    // Vendor attributes and a custom prefix must not change recognition.
    let vendor_xmp = common::xmp(movie.len(), timestamp, "").replace(
        "<rdf:Description ",
        "<rdf:Description xmlns:Vendor2=\"urn:independent:test2\" Vendor2:opaque=\"retain\" ",
    );
    let vendor_form = [common::jpeg(&vendor_xmp), movie.clone()].concat();

    for (label, bytes) in [
        ("container", container_form),
        ("gcontainer", gcontainer_form),
        ("vendorAttributes", vendor_form),
    ] {
        for mode in [ParseMode::Strict, ParseMode::Compatible] {
            let outcome = assert_consistent(label, &bytes, mode);
            let result = expect_motion(&outcome, label);
            assert_eq!(result.format, Some(AssetFormat::AndroidMotionPhoto));
            assert_eq!(result.dialect, Some(VendorDialect::AndroidStandard));
            assert_eq!(
                result.presentation_time,
                MediaTime::new(timestamp, 1_000_000)
            );
        }
    }
}

#[test]
fn legacy_micro_video_matches_parse() {
    let movie = common::movie(1000, 1);
    let xmp = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" GCamera:MicroVideo="1" GCamera:MicroVideoVersion="1" GCamera:MicroVideoOffset="{}" GCamera:MicroVideoPresentationTimestampUs="900000"/></rdf:RDF></x:xmpmeta>"#,
        movie.len()
    );
    let bytes = [common::jpeg(&xmp), movie].concat();
    for mode in [ParseMode::Strict, ParseMode::Compatible] {
        let outcome = assert_consistent("legacy", &bytes, mode);
        let result = expect_motion(&outcome, "legacy");
        assert_eq!(result.format, Some(AssetFormat::LegacyMicroVideo));
        assert_eq!(result.dialect, Some(VendorDialect::LegacyMicroVideo));
        assert_eq!(result.presentation_time, MediaTime::new(900_000, 1_000_000));
    }
}

#[test]
fn heif_and_avif_motion_photos_match_parse() {
    let movie = common::movie(1000, 1);
    for (brand, target, mime) in [
        (*b"heic", TargetProfile::AndroidHeif, "image/heic"),
        (*b"avif", TargetProfile::AndroidAvif, "image/avif"),
        (*b"mif1", TargetProfile::AndroidHeif, "image/heic"),
    ] {
        let still = common::heif(&brand);
        let bytes = compose(&still, &movie, target);
        let label = format!("heif/{mime}");
        for mode in [ParseMode::Strict, ParseMode::Compatible] {
            let outcome = assert_consistent(&label, &bytes, mode);
            let result = expect_motion(&outcome, &label);
            assert_eq!(result.format, Some(AssetFormat::AndroidMotionPhoto));
            assert_eq!(result.dialect, Some(VendorDialect::AndroidStandard));
            assert_eq!(result.layout, Some(PhysicalLayout::BmffVideoBox));
            assert_eq!(result.still_mime.as_deref(), Some(mime));
            assert_eq!(result.movie_mime.as_deref(), Some("video/mp4"));
            let video = result.video_range.expect("video range");
            assert_eq!(video.upper_bound, bytes.len() as u64);
            let still_range = result.still_range.expect("still range");
            assert!(still_range.lower_bound == 0 && still_range.upper_bound <= video.lower_bound);
            assert!(outcome.bytes_read < 2 * MIB, "{label}: bounded HEIF reads");
        }
    }
}

// ---------------------------------------------------------------------------
// Vendor trailers
// ---------------------------------------------------------------------------

#[test]
fn samsung_sef_matches_compatible_and_strict_rejects_it() {
    let bytes = common::sef(&[
        (0x0A33, "MotionPhoto_AutoPlay", common::movie(1000, 1)),
        (0x1234, "Unspecified", b"opaque".to_vec()),
        (0x0A30, "MotionPhoto_Data", common::movie(1000, 1)),
    ]);
    let outcome = assert_consistent("sef", &bytes, ParseMode::Compatible);
    let result = expect_motion(&outcome, "sef");
    assert_eq!(result.dialect, Some(VendorDialect::SamsungSef));
    assert_eq!(result.layout, Some(PhysicalLayout::AppendedResources));
    assert_eq!(result.format, Some(AssetFormat::Unspecified));
    assert_eq!(result.still_mime.as_deref(), Some("image/jpeg"));
    let video = result.video_range.expect("sef video range");
    assert!(video.upper_bound <= bytes.len() as u64);
    assert!(video.length() > 0);
    assert!(video.lower_bound > result.still_range.expect("sef still range").upper_bound);

    // Strict mode rejects SEF recovery in the facade; the probe reports a
    // clean negative, not a false positive.
    let strict_parse =
        MotionPhoto::parse(Input::SingleFile(&bytes), parse_options(ParseMode::Strict));
    assert!(strict_parse.is_err());
    let strict = probe_bytes(&bytes, probe_options(ParseMode::Strict));
    expect_not_motion(&strict, "sef-strict");
}

#[test]
fn honor_live_footer_matches_compatible_and_strict_rejects_it() {
    let movie = common::movie(1000, 1);
    for cover in [None, Some("450")] {
        let bytes = [
            vec![255, 216, 255, 217],
            movie.clone(),
            cover.map_or_else(Vec::new, tag20),
            tag20(&format!("LIVE_{}", movie.len())),
        ]
        .concat();
        let outcome = assert_consistent("honor", &bytes, ParseMode::Compatible);
        let result = expect_motion(&outcome, "honor");
        assert_eq!(result.dialect, Some(VendorDialect::Honor));
        assert_eq!(result.layout, Some(PhysicalLayout::AppendedResources));
        assert_eq!(
            result.presentation_time,
            cover.and_then(|_| MediaTime::new(450_000, 1_000_000))
        );
        assert_eq!(
            result.still_range.expect("honor still range").upper_bound,
            4
        );
        let video = result.video_range.expect("honor video range");
        assert_eq!(video.lower_bound, 4);
        assert!(video.upper_bound <= bytes.len() as u64 - 20);
        if cover.is_none() {
            assert_eq!(video.upper_bound, bytes.len() as u64 - 20);
        }

        let strict_parse =
            MotionPhoto::parse(Input::SingleFile(&bytes), parse_options(ParseMode::Strict));
        assert!(strict_parse.is_err());
        expect_not_motion(
            &probe_bytes(&bytes, probe_options(ParseMode::Strict)),
            "honor-strict",
        );
    }

    // Metadata-only backward TLV chains are not motion photos.
    let metadata_only = [
        vec![255, 216, 255, 217],
        b"CIID".to_vec(),
        (b"CIID".len() as u32).to_le_bytes().to_vec(),
        tag20("HiHonor_CIID"),
    ]
    .concat();
    let outcome = assert_consistent("honor-tlv", &metadata_only, ParseMode::Compatible);
    expect_not_motion(&outcome, "honor-tlv");
}

#[test]
fn meizu_legacy_matches_compatible_and_strict_rejects_it() {
    let movie = common::movie(1000, 1);
    let xmp = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:Meizu="http://com.meizu.media/camera/2.0" Meizu:LivePhoto="5_{}"/></rdf:RDF></x:xmpmeta>"#,
        movie.len()
    );
    let bytes = [common::jpeg(&xmp), movie].concat();
    let outcome = assert_consistent("meizu", &bytes, ParseMode::Compatible);
    let result = expect_motion(&outcome, "meizu");
    assert_eq!(result.dialect, Some(VendorDialect::MeizuLegacy));
    assert_eq!(result.format, Some(AssetFormat::Unspecified));
    assert_eq!(result.layout, Some(PhysicalLayout::AppendedResources));
    assert_eq!(
        result.presentation_time,
        Some(MediaTime {
            value: 5,
            timescale: 1000
        })
    );
    assert_eq!(
        result.video_range.expect("meizu video range").upper_bound,
        bytes.len() as u64
    );

    let strict_parse =
        MotionPhoto::parse(Input::SingleFile(&bytes), parse_options(ParseMode::Strict));
    assert!(strict_parse.is_err());
    expect_not_motion(
        &probe_bytes(&bytes, probe_options(ParseMode::Strict)),
        "meizu-strict",
    );
}

#[test]
fn oppo_lpex_trailers_match_compatible_and_strict_rejects_them() {
    // Single stream: LPEX text only, no XMP motion directory.
    let movie = common::movie(1000, 1);
    let single = [
        vec![255, 216, 255, 217],
        b"lpexLivePhotoExtension {\"version\":0,\"coverFramePts\":777777}".to_vec(),
        movie,
    ]
    .concat();
    let outcome = assert_consistent("oppo-lpex-single", &single, ParseMode::Compatible);
    let result = expect_motion(&outcome, "oppo-lpex-single");
    assert_eq!(result.dialect, Some(VendorDialect::Oplus));
    assert_eq!(result.format, Some(AssetFormat::AndroidMotionPhoto));
    assert_eq!(result.layout, Some(PhysicalLayout::AppendedResources));
    assert_eq!(
        result.presentation_time,
        Some(MediaTime::new(777_777, 1_000_000).unwrap())
    );
    assert_eq!(
        result
            .video_range
            .expect("oppo single video range")
            .upper_bound,
        single.len() as u64
    );
    let strict_parse =
        MotionPhoto::parse(Input::SingleFile(&single), parse_options(ParseMode::Strict));
    assert!(strict_parse.is_err());
    expect_not_motion(
        &probe_bytes(&single, probe_options(ParseMode::Strict)),
        "oppo-lpex-single-strict",
    );

    // Dual stream: LPEX version 1 selects the penultimate ftyp box.
    let stream1 = common::movie(1000, 1);
    let stream2 = common::movie(2000, 1);
    let xmp = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:OpCamera="http://ns.oplus.com/photos/1.0/camera/" xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" OpCamera:VideoLength="{}" GCamera:MotionPhotoPresentationTimestampUs="1634640"/></rdf:RDF></x:xmpmeta>"#,
        stream2.len()
    );
    let dual = [
        common::jpeg(&xmp),
        b"lpexLivePhotoExtension {\"version\":1,\"coverFramePts\":1666666}".to_vec(),
        stream1.clone(),
        stream2.clone(),
    ]
    .concat();
    let mode = ParseMode::Compatible;
    {
        let outcome = assert_consistent("oppo-lpex-dual", &dual, mode);
        let result = expect_motion(&outcome, "oppo-lpex-dual");
        assert_eq!(result.dialect, Some(VendorDialect::Oplus));
        assert_eq!(
            result.video_range,
            Some(
                ByteRange::new(
                    (dual.len() - stream2.len() - stream1.len()) as u64,
                    (dual.len() - stream2.len()) as u64,
                )
                .unwrap()
            )
        );
        assert_eq!(
            result.presentation_time,
            Some(MediaTime::new(1_634_640, 1_000_000).unwrap())
        );
    }
    let strict_parse =
        MotionPhoto::parse(Input::SingleFile(&dual), parse_options(ParseMode::Strict));
    assert!(strict_parse.is_err());
    expect_not_motion(
        &probe_bytes(&dual, probe_options(ParseMode::Strict)),
        "oppo-lpex-dual-strict",
    );
}

#[test]
fn oppo_opcamera_declared_length_trailer_matches_compatible() {
    let movie = common::movie(1000, 1);
    let xmp = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:OpCamera="http://ns.oplus.com/photo/1.0/camera/" OpCamera:OLivePhotoVersion="2" OpCamera:VideoLength="{}" OpCamera:PrimaryPresentationTimestampUs="500000"/></rdf:RDF></x:xmpmeta>"#,
        movie.len()
    );
    let bytes = [common::jpeg(&xmp), movie].concat();
    let outcome = assert_consistent("oppo-olive", &bytes, ParseMode::Compatible);
    let result = expect_motion(&outcome, "oppo-olive");
    assert_eq!(result.dialect, Some(VendorDialect::Oplus));
    assert_eq!(result.format, Some(AssetFormat::Unspecified));
    assert_eq!(
        result.presentation_time,
        Some(MediaTime::new(500_000, 1_000_000).unwrap())
    );
    assert_eq!(
        result.video_range.expect("olive video range").upper_bound,
        bytes.len() as u64
    );
}

#[test]
fn vivo_flavored_standard_directory_uses_android_dialect() {
    let movie = common::movie(1000, 1);
    let xmp = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:Camera="http://ns.google.com/photos/1.0/camera/" xmlns:Container="http://ns.google.com/photos/1.0/container/" xmlns:Item="http://ns.google.com/photos/1.0/container/item/" xmlns:VCamera="http://ns.vivo.com/photos/1.0/camera/" Camera:MotionPhoto="1" Camera:MotionPhotoVersion="1" Camera:MotionPhotoPresentationTimestampUs="123000" VCamera:VMotionPhotoVersion="1" VCamera:VMotionPhotoSource="2"><Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg" Item:Semantic="Primary" Item:Length="0" Item:Padding="0"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="{}" Item:Padding="0"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#,
        movie.len()
    );
    let bytes = [common::jpeg(&xmp), movie].concat();
    for mode in [ParseMode::Strict, ParseMode::Compatible] {
        let outcome = assert_consistent("vivo", &bytes, mode);
        let result = expect_motion(&outcome, "vivo");
        assert_eq!(result.dialect, Some(VendorDialect::AndroidStandard));
        assert_eq!(result.format, Some(AssetFormat::AndroidMotionPhoto));
        assert_eq!(
            result.presentation_time,
            Some(MediaTime::new(123_000, 1_000_000).unwrap())
        );
    }
}

// ---------------------------------------------------------------------------
// Negative cases and malformed input
// ---------------------------------------------------------------------------

#[test]
fn static_and_truncated_inputs_are_not_motion_photos() {
    for (label, bytes) in [
        (
            "cover",
            include_bytes!("data/web/public/demo/cover.jpg").as_slice(),
        ),
        (
            "apple-still",
            include_bytes!("data/web/public/demo/apple-still.jpg").as_slice(),
        ),
    ] {
        for mode in [ParseMode::Strict, ParseMode::Compatible] {
            let outcome = assert_consistent(label, bytes, mode);
            expect_not_motion(&outcome, label);
        }
    }

    let empty: &[u8] = &[];
    let empty_outcome = probe_bytes(empty, probe_options(ParseMode::Compatible));
    assert!(matches!(
        empty_outcome.result,
        Err(MotionPhotoReadError::Parse(MotionPhotoError::FileTooSmall))
    ));

    // Truncated so the declared video length exceeds the file.
    let standard = standard_input(0);
    let truncated = &standard[..standard.len() / 2];
    assert_consistent("truncated", truncated, ParseMode::Compatible);
    assert!(probe_bytes(truncated, probe_options(ParseMode::Compatible))
        .result
        .is_err());

    // Declared movie start does not carry an ftyp signature.
    let movie = common::movie(1000, 1);
    let mut garbage_video = common::jpeg(&common::xmp(movie.len(), 0, ""));
    garbage_video.extend_from_slice(&vec![0u8; movie.len()]);
    let parse = MotionPhoto::parse(
        Input::SingleFile(&garbage_video),
        parse_options(ParseMode::Compatible),
    );
    assert!(parse.is_err());
    let probe = probe_bytes(&garbage_video, probe_options(ParseMode::Compatible));
    assert!(matches!(
        probe.result,
        Err(MotionPhotoReadError::Parse(
            MotionPhotoError::InvalidVideoPayload
        ))
    ));
}

#[test]
fn oversized_metadata_and_boxes_fail_closed() {
    // A single allocation must never exceed max_metadata_bytes.
    let standard = standard_input(0);
    let tight = ProbeOptions {
        max_metadata_bytes: 256,
        ..ProbeOptions::compatible()
    };
    let outcome = probe_bytes(&standard, tight);
    assert!(matches!(
        outcome.result,
        Err(MotionPhotoReadError::InputLimit)
    ));

    // XMP larger than the 4 MiB recognition scan fails closed without panic.
    let mut huge_xmp = vec![255, 216];
    huge_xmp.extend_from_slice(b"<x:xmpmeta ");
    huge_xmp.resize(5 * 1024 * 1024, b'A');
    huge_xmp.extend_from_slice(&[255, 217]);
    let outcome = probe_bytes(&huge_xmp, probe_options(ParseMode::Compatible));
    assert!(matches!(
        outcome.result,
        Err(MotionPhotoReadError::InputLimit)
    ));

    // HEIF meta box larger than max_metadata_bytes.
    let ftyp = common::boxed(b"ftyp", b"heic\0\0\0\0");
    let meta_payload = vec![0u8; 4096];
    let mut heif = ftyp.clone();
    heif.extend_from_slice(&common::boxed(b"meta", &meta_payload));
    let outcome = probe_bytes(
        &heif,
        ProbeOptions {
            max_metadata_bytes: 1024,
            ..ProbeOptions::compatible()
        },
    );
    assert!(matches!(
        outcome.result,
        Err(MotionPhotoReadError::InputLimit)
    ));

    // A top-level box size pointing past EOF is rejected deterministically.
    let mut overrun = ftyp;
    overrun.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xF0]);
    overrun.extend_from_slice(b"meta");
    let outcome = probe_bytes(&overrun, probe_options(ParseMode::Compatible));
    assert!(matches!(
        outcome.result,
        Err(MotionPhotoReadError::Parse(
            MotionPhotoError::InvalidVideoPayload
        ))
    ));

    // Truncated HEIF meta: the top-level box walk fails closed.
    let movie = common::movie(1000, 1);
    let avif = compose(&common::heif(b"avif"), &movie, TargetProfile::AndroidAvif);
    let truncated = &avif[..avif.len() / 2];
    assert!(probe_bytes(truncated, probe_options(ParseMode::Compatible))
        .result
        .is_err());
    // Zero-sized mpvd is forbidden for Motion Photo 1.0 even though generic
    // BMFF allows a zero-sized final box.
    let mpvd_start = {
        let boxes = liblivephoto_format::isobmff::parse_boxes(&avif, 0..avif.len())
            .expect("composed avif boxes parse");
        boxes
            .iter()
            .find(|header| header.kind.as_bytes() == b"mpvd")
            .expect("mpvd box")
            .box_start
    };
    let mut zero_mpvd = avif.clone();
    zero_mpvd[mpvd_start..mpvd_start + 4].copy_from_slice(&[0, 0, 0, 0]);
    let parse = MotionPhoto::parse(
        Input::SingleFile(&zero_mpvd),
        parse_options(ParseMode::Strict),
    );
    assert!(parse.is_err());
    assert!(probe_bytes(&zero_mpvd, probe_options(ParseMode::Strict))
        .result
        .is_err());
}

// ---------------------------------------------------------------------------
// Large synthetic assets: reads must stay far below the file size
// ---------------------------------------------------------------------------

fn temp_path(label: &str) -> PathBuf {
    let stamp = std::process::id();
    std::env::temp_dir().join(format!("llp-probe-{label}-{stamp}.bin"))
}

/// Write a synthetic standard Motion Photo JPEG whose movie is an ftyp box and
/// one multi-megabyte mdat of zero bytes. The file is streamed to disk instead
/// of being held in memory twice.
fn write_large_standard_jpeg(path: &Path, movie_size: u64) -> u64 {
    let ftyp = common::boxed(b"ftyp", b"isom\0\0\0\0isom");
    let mdat_payload = movie_size as usize - ftyp.len() - 8;
    let xmp = common::xmp(movie_size as usize, 1_000_000, "");
    let still = common::jpeg(&xmp);
    let mdat_size = u32::try_from(mdat_payload + 8).expect("mdat fits u32");
    let mut file = std::fs::File::create(path).expect("create large fixture");
    use std::io::Write;
    file.write_all(&still).expect("write still");
    file.write_all(&ftyp).expect("write ftyp");
    file.write_all(&mdat_size.to_be_bytes())
        .expect("write mdat size");
    file.write_all(b"mdat").expect("write mdat kind");
    let zeros = vec![0u8; MIB as usize];
    let mut remaining = mdat_payload;
    while remaining > 0 {
        let chunk = remaining.min(zeros.len());
        file.write_all(&zeros[..chunk]).expect("write mdat payload");
        remaining -= chunk;
    }
    file.flush().expect("flush large fixture");
    drop(file);
    let total = std::fs::metadata(path)
        .expect("large fixture metadata")
        .len();
    assert_eq!(total, still.len() as u64 + movie_size);
    total
}

#[test]
fn large_standard_jpeg_reads_stay_bounded() {
    for movie_size in [40 * MIB, 64 * MIB] {
        let path = temp_path(&format!("standard-{movie_size}"));
        let file_size = write_large_standard_jpeg(&path, movie_size);
        for mode in [ParseMode::Compatible, ParseMode::Strict] {
            let outcome = probe_file(&path, probe_options(mode));
            let result = expect_motion(&outcome, "large-standard");
            assert_eq!(result.file_size, file_size);
            assert_eq!(
                result.video_range.expect("large video range").length(),
                movie_size
            );
            assert!(
                outcome.bytes_read < 8 * MIB,
                "{mode:?}: bytes_read={} reads={}",
                outcome.bytes_read,
                outcome.reads
            );
            assert!(
                outcome.bytes_read < file_size / 8,
                "{mode:?}: relative budget"
            );
            assert!(outcome.bytes_read < 2 * MIB, "{mode:?}: target budget");
            assert!(outcome.reads < 20_000, "{mode:?}: read count");
            assert!(result.bytes_read <= result.file_size);
            eprintln!(
                "measure jpeg mode={mode:?} file_size={} bytes_read={} reads={}",
                result.file_size, result.bytes_read, outcome.reads
            );
        }
        std::fs::remove_file(&path).expect("remove large fixture");
    }
}

fn large_movie(size: u64) -> Vec<u8> {
    let base = common::movie(1000, 1);
    let boxes = liblivephoto_format::isobmff::parse_boxes(&base, 0..base.len())
        .expect("base movie boxes parse");
    let ftyp = boxes
        .iter()
        .find(|header| header.kind.as_bytes() == b"ftyp")
        .expect("ftyp");
    let moov = boxes
        .iter()
        .find(|header| header.kind.as_bytes() == b"moov")
        .expect("moov");
    let prefix = &base[..moov.data_end];
    let mdat_payload = size as usize - prefix.len() - 8;
    let mdat_size = u32::try_from(mdat_payload + 8).expect("mdat fits u32");
    let mut movie = Vec::with_capacity(size as usize);
    movie.extend_from_slice(&base[ftyp.box_start..moov.data_end]);
    movie.extend_from_slice(&mdat_size.to_be_bytes());
    movie.extend_from_slice(b"mdat");
    movie.resize(size as usize, 0);
    movie
}

#[test]
fn large_heif_reads_stay_bounded() {
    let movie = large_movie(40 * MIB);
    let still = common::heif(b"avif");
    let bytes = compose(&still, &movie, TargetProfile::AndroidAvif);
    assert!(bytes.len() > 40 * MIB as usize);
    let path = temp_path("heif-large");
    std::fs::write(&path, &bytes).expect("write large heif fixture");
    let file_size = bytes.len() as u64;
    drop(bytes);

    for mode in [ParseMode::Compatible, ParseMode::Strict] {
        let outcome = probe_file(&path, probe_options(mode));
        let result = expect_motion(&outcome, "large-heif");
        assert_eq!(result.file_size, file_size);
        assert_eq!(result.layout, Some(PhysicalLayout::BmffVideoBox));
        assert_eq!(result.still_mime.as_deref(), Some("image/avif"));
        assert_eq!(
            result
                .video_range
                .expect("large heif video range")
                .upper_bound,
            file_size
        );
        assert!(
            outcome.bytes_read < 8 * MIB,
            "{mode:?}: bytes_read={} reads={}",
            outcome.bytes_read,
            outcome.reads
        );
        assert!(
            outcome.bytes_read < file_size / 8,
            "{mode:?}: relative budget"
        );
        assert!(outcome.bytes_read < 2 * MIB, "{mode:?}: target budget");
        assert!(outcome.reads < 20_000, "{mode:?}: read count");
        eprintln!(
            "measure heif mode={mode:?} file_size={} bytes_read={} reads={}",
            result.file_size, result.bytes_read, outcome.reads
        );
    }
    std::fs::remove_file(&path).expect("remove large heif fixture");
}
