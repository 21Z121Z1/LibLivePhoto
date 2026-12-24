use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};
static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "llp-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_llp"))
        .args(args)
        .output()
        .unwrap()
}
fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}
fn demo(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/web/public/demo")
        .join(name)
}
#[test]
fn conformance_cli_is_opt_in_and_uses_explicit_profile_and_track_associations() {
    let scratch = Scratch::new();
    let source = scratch.0.join("source.mp4");
    let original = std::fs::read(demo("motion.mp4")).unwrap();
    std::fs::write(&source, &original).unwrap();
    let result = run(&[
        "conformance",
        s(&source),
        "--tracks",
        "1",
        "--options-json",
        r#"{"profile":"google-video-container-1.0"}"#,
    ]);
    let value: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(value["metadata"]["checkedRules"].is_array(), "{value}");
    assert!(value["metadata"]["scope"]
        .as_str()
        .unwrap()
        .contains("no codec decoding"));
    assert_eq!(std::fs::read(&source).unwrap(), original);
    let result = run(&[
        "conformance",
        s(&source),
        "--options-json",
        r#"{"profile":"unknown"}"#,
    ]);
    assert_eq!(result.status.code(), Some(1));
}
#[test]
fn real_cli_build_check_extract_round_trip_and_refuse_overwrite() {
    let scratch = Scratch::new();
    let out = scratch.0.join("built");
    let still = demo("cover.jpg");
    let movie = demo("motion.mp4");
    let built = run(&[
        "build",
        s(&still),
        "--movie",
        s(&movie),
        "--time",
        "13/16",
        "--target",
        "google-jpeg",
        "--out",
        s(&out),
    ]);
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let photo = out.join("assetMP.jpg");
    assert!(photo.exists());
    let checked = run(&["check", s(&photo)]);
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stdout)
    );
    let extraction = scratch.0.join("extracted");
    assert!(
        run(&["extract", s(&photo), "--video", "--out", s(&extraction)])
            .status
            .success()
    );
    assert_eq!(
        std::fs::read(extraction.join("resource-1.mp4")).unwrap(),
        std::fs::read(&movie).unwrap()
    );
    let unchanged = std::fs::read(out.join("report.json")).unwrap();
    assert_eq!(
        run(&["extract", s(&photo), "--out", s(&out)]).status.code(),
        Some(2)
    );
    assert_eq!(std::fs::read(out.join("report.json")).unwrap(), unchanged);
    let error = run(&[
        "build",
        s(&still),
        "--movie",
        s(&movie),
        "--time",
        "1/3",
        "--target",
        "google-jpeg",
        "--out",
        s(&scratch.0.join("rounded")),
    ]);
    assert_eq!(error.status.code(), Some(1));
    assert!(!scratch.0.join("rounded").exists());
}
#[test]
fn apple_pvt_build_round_trip_preserves_report_outside_the_package() {
    let scratch = Scratch::new();
    let source = demo("motion-photo.jpg");
    let package = scratch.0.join("motion.pvt");
    let built = run(&[
        "build",
        s(&source),
        "--target",
        "apple-pvt",
        "--pair-id",
        "motion-pvt-1",
        "--out",
        s(&package),
    ]);
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&built.stdout).unwrap();
    assert_eq!(report["metadata"]["container"], "apple-pvt");
    assert_eq!(
        report["metadata"]["pvt"]["contentIdentifier"],
        "MOTION-PVT-1"
    );
    let still_name = report["metadata"]["pvt"]["still"].as_str().unwrap();
    let movie_name = report["metadata"]["pvt"]["movie"].as_str().unwrap();
    assert_eq!(still_name, "motion.jpg");
    assert_eq!(movie_name, "motion.mov");
    assert_eq!(
        std::fs::read_dir(&package)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<std::collections::BTreeSet<_>>(),
        [
            "metadata.plist".to_string(),
            still_name.into(),
            movie_name.into()
        ]
        .into_iter()
        .collect()
    );
    assert!(!package.join("report.json").exists());
    let metadata = std::fs::read(package.join("metadata.plist")).unwrap();
    let metadata = String::from_utf8(metadata).unwrap();
    assert!(metadata.contains("<key>PFVideoComplementMetadataVersionKey</key><string>1</string>"));
    let parsed = run(&["parse", s(&package)]);
    assert!(
        parsed.status.success(),
        "{}",
        String::from_utf8_lossy(&parsed.stdout)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&parsed.stdout).unwrap();
    assert_eq!(parsed["metadata"]["pairIdentifier"], "MOTION-PVT-1");
    assert_eq!(parsed["pvt"]["metadata"], "metadata.plist");
    assert!(run(&["check", s(&package)]).status.success());
    let again = run(&[
        "build",
        s(&source),
        "--target",
        "apple-pvt",
        "--pair-id",
        "motion-pvt-1",
        "--out",
        s(&package),
    ]);
    assert_eq!(again.status.code(), Some(2));
    assert!(package.join("metadata.plist").is_file());
    let unknown = run(&[
        "build",
        s(&demo("cover.jpg")),
        "--movie",
        s(&demo("motion.mp4")),
        "--time",
        "13/16",
        "--target",
        "not-a-target",
        "--out",
        s(&scratch.0.join("unused")),
    ]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&unknown.stdout).contains("unknown target"));
    assert!(!scratch.0.join("unused").exists());
    let sidecars = scratch.0.join("sidecars.pvt");
    let rejected = run(&[
        "build",
        s(&source),
        "--target",
        "apple-pvt",
        "--pair-id",
        "motion-pvt-1",
        "--sidecars",
        "--out",
        s(&sidecars),
    ]);
    assert_eq!(rejected.status.code(), Some(2));
    assert!(!sidecars.exists());
}

#[test]
fn metadata_version_ranges_and_invalid_input_have_explicit_exit_results() {
    let version = run(&["--version"]);
    assert!(version.status.success());
    assert!(String::from_utf8_lossy(&version.stdout).contains("LLP1"));
    let input = demo("motion-photo.jpg");
    let report = run(&["metadata", s(&input), "--disable-3p"]);
    assert!(report.status.success());
    let v: serde_json::Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(v["metadata"]["verifiedMotion"], true);
    let scratch = Scratch::new();
    let wrapped = scratch.0.join("wrapped.bin");
    let original = std::fs::read(input).unwrap();
    std::fs::write(
        &wrapped,
        [b"prefix-prefix".as_slice(), original.as_slice(), b"suffix"].concat(),
    )
    .unwrap();
    let range = format!("13:{}", original.len());
    let parsed = run(&["parse", s(&wrapped), "--range", &range]);
    assert!(parsed.status.success());
    let v: serde_json::Value = serde_json::from_slice(&parsed.stdout).unwrap();
    assert_eq!(v["metadata"]["photoTime"]["value"], "812500");
    assert_eq!(
        run(&["parse", s(&wrapped), "--range", "18446744073709551615:2"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(run(&["check", s(&wrapped)]).status.code(), Some(1));
}

#[test]
fn xmp_cli_reads_container_embedded_packets() {
    let result = run(&["xmp", s(&demo("motion-photo.jpg"))]);
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    let value: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(value["metadata"]["camera"]["MotionPhoto"], "1");
    assert_eq!(value["metadata"]["directory"][1]["semantic"], "MotionPhoto");
}

#[test]
fn built_android_output_uses_gcamera_prefix_and_check_reports_layout() {
    let scratch = Scratch::new();
    let out = scratch.0.join("built");
    let built = run(&[
        "build",
        s(&demo("cover.jpg")),
        "--movie",
        s(&demo("motion.mp4")),
        "--time",
        "13/16",
        "--target",
        "google-jpeg",
        "--out",
        s(&out),
    ]);
    assert_eq!(
        built.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&built.stdout)
    );
    let bytes = std::fs::read(out.join("assetMP.jpg")).unwrap();
    let text = String::from_utf8_lossy(&bytes[..1024.min(bytes.len())]);
    assert!(
        text.contains("xmlns:GCamera=\"http://ns.google.com/photos/1.0/camera/\""),
        "{text}"
    );
    assert!(text.contains("GCamera:MotionPhoto=\"1\""), "{text}");
    assert!(!text.contains("xmlns:Camera="), "{text}");
    let checked = run(&["check", s(&out.join("assetMP.jpg"))]);
    assert_eq!(
        checked.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&checked.stdout)
    );
    let value: serde_json::Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(
        value["metadata"]["layoutInvariants"]["canonicalSingleFile"], true,
        "{value}"
    );
    assert_eq!(
        value["metadata"]["layoutInvariants"]["videoAtEndOfFile"], true,
        "{value}"
    );
    assert!(value["metadata"]["structuralChecks"]
        .as_str()
        .unwrap()
        .contains("LayoutInvariants"));
    assert_eq!(value["metadata"]["videoSummary"]["durationMs"], 3000);
    assert_eq!(value["metadata"]["videoSummary"]["videoCodec"], "avc1");
}

#[test]
fn demux_and_strip_publish_clean_stills_that_are_not_motion_photos() {
    let scratch = Scratch::new();
    let demuxed = scratch.0.join("demuxed");
    let result = run(&["demux", s(&demo("motion-photo.jpg")), "--out", s(&demuxed)]);
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    assert!(demuxed.join("still.jpg").exists());
    assert!(demuxed.join("video.mp4").exists());
    let stripped = scratch.0.join("stripped");
    let result = run(&["strip", s(&demo("motion-photo.jpg")), "--out", s(&stripped)]);
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    let still = stripped.join("still.jpg");
    assert!(still.exists());
    let parsed = run(&["parse", s(&still)]);
    assert_eq!(
        parsed.status.code(),
        Some(1),
        "stripped still parsed as motion"
    );
}

#[test]
fn probe_cli_streams_local_files_and_reports_bounded_reads() {
    let result = run(&["probe", s(&demo("motion-photo.jpg"))]);
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    let value: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    let probe = &value["metadata"]["probe"];
    assert_eq!(probe["isMotionPhoto"], true, "{value}");
    let size: u64 = probe["fileSize"].as_str().unwrap().parse().unwrap();
    let read: u64 = probe["bytesRead"].as_str().unwrap().parse().unwrap();
    assert!(read > 0 && read < size * 4, "{value}");
    let result = run(&["probe", s(&demo("cover.jpg"))]);
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    let value: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        value["metadata"]["probe"]["isMotionPhoto"], false,
        "{value}"
    );
}

#[test]
fn build_single_motion_photo_without_movie_defaults_to_single_input_kind() {
    let scratch = Scratch::new();
    let source = demo("motion-photo.jpg");

    let google_out = scratch.0.join("google-single");
    let google = run(&[
        "build",
        s(&source),
        "--target",
        "google-jpeg",
        "--out",
        s(&google_out),
    ]);
    assert!(
        google.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&google.stdout),
        String::from_utf8_lossy(&google.stderr)
    );
    assert!(google_out.join("assetMP.jpg").exists());
    let report: serde_json::Value = serde_json::from_slice(&google.stdout).unwrap();
    let disk_report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(google_out.join("report.json")).unwrap()).unwrap();
    assert_eq!(
        report["metadata"]["resourceReport"],
        disk_report["metadata"]["resourceReport"]
    );
    assert!(run(&["check", s(&google_out.join("assetMP.jpg"))])
        .status
        .success());

    let apple_out = scratch.0.join("apple-single");
    let apple = run(&[
        "build",
        s(&source),
        "--target",
        "apple",
        "--pair-id",
        "TESTPAIR1234",
        "--out",
        s(&apple_out),
    ]);
    assert!(
        apple.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&apple.stdout),
        String::from_utf8_lossy(&apple.stderr)
    );
    assert!(apple_out.join("asset-0.jpg").exists());
    assert!(apple_out.join("asset-1.mov").exists());

    // Explicit --parts without a movie is still invalid and must not be relaxed.
    let parts_out = scratch.0.join("explicit-parts-no-movie");
    let parts = run(&[
        "build",
        s(&source),
        "--target",
        "google-jpeg",
        "--parts",
        "--out",
        s(&parts_out),
    ]);
    assert_eq!(parts.status.code(), Some(1));
    assert!(!parts_out.exists());
    let parts_json: serde_json::Value = serde_json::from_slice(&parts.stdout).unwrap();
    assert_eq!(
        parts_json["metadata"]["error"]["code"], "invalidRequest",
        "{parts_json}"
    );

    // dry-run of a single file also resolves the same default inputKind.
    let dry = run(&["build", s(&source), "--target", "google-jpeg", "--dry-run"]);
    assert!(
        dry.status.success(),
        "{}",
        String::from_utf8_lossy(&dry.stdout)
    );
    let dry_json: serde_json::Value = serde_json::from_slice(&dry.stdout).unwrap();
    assert_eq!(dry_json["metadata"]["canExecute"], true, "{dry_json}");
}
