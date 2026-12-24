use crate::abi::{aac, check_pce, corrupt_esds};
use crate::acceptance::{run_cases, Response, SUITES};
use crate::media::{self, boxes, decoded_media, make_box, packet_facts, stz2, Packet};
use crate::sha256;
use crate::support::{
    argv, cargo_target_dir, check_output, checked, command, ensure, executable, git, git_text,
    json_array, json_str, list_files, output, timed_output, write_json, Result, Temp,
};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

const ICC: &str = r#"{"profile":"icc-structure-v4.4"}"#;
const GOOGLE: &str = r#"{"profile":"google-video-container-1.0"}"#;

struct Cli<'a> {
    root: &'a Path,
    binary: PathBuf,
    calls: Vec<Value>,
}

impl Cli<'_> {
    fn run(&mut self, args: &[&str], success: bool) -> Result<Value> {
        let mut call = command(self.root, &self.binary, args);
        let output = timed_output(&mut call, 40)?;
        let actual: Value = serde_json::from_slice(&output.stdout)?;
        ensure(
            actual["success"] == success && output.status.success() == success,
            format!(
                "unexpected CLI result for {args:?}: {}, {actual}, {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            ),
        )?;
        self.calls
            .push(json!({"args": args, "exit_code": output.status.code(), "success": success}));
        Ok(actual)
    }

    fn request(&self, request: &Value, primary: &[u8], movie: &[u8]) -> Result<Response> {
        let temp = Temp::new("llp-cli-syntax-")?;
        let directory = temp.path();
        let main = directory.join("primary");
        let side = directory.join("movie");
        let out = directory.join("out");
        fs::write(&main, primary)?;
        fs::write(&side, movie)?;
        let mut call = command(self.root, &self.binary, &[json_str(request, "action")?]);
        call.arg(main)
            .arg("--options-json")
            .arg(serde_json::to_string(request)?)
            .arg("--out")
            .arg(&out);
        if !movie.is_empty() {
            call.arg("--movie").arg(side);
        }
        let result = timed_output(&mut call, 40)?;
        let header: Value = serde_json::from_slice(&result.stdout)?;
        ensure(
            header["success"] == result.status.success(),
            format!(
                "unexpected CLI result for {:?}: {}",
                argv(&call),
                result.status
            ),
        )?;
        let files = json_array(&header, "files")?
            .iter()
            .map(|file| Ok(fs::read(out.join(json_str(file, "name")?))?))
            .collect::<Result<_>>()?;
        Ok(Response { header, files })
    }
}

fn path(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| format!("path is not Unicode: {}", path.display()).into())
}

fn check_profiles(cli: &mut Cli<'_>, evidence: &Path, fixtures: &Path) -> Result<Vec<u8>> {
    let valid = fixtures.join("icc-structure-v4.4.icc");
    let unknown = fixtures.join("icc-unsupported-v4.3.icc");
    let r = cli.run(&["conformance", path(&valid)?, "--options-json", ICC], true)?;
    ensure(
        r["metadata"]["profile"] == "icc.1-2022-v4.4-structure",
        "ICC 4.4 profile",
    )?;
    let r = cli.run(
        &["conformance", path(&unknown)?, "--options-json", ICC],
        false,
    )?;
    ensure(
        r["metadata"]["issues"][0]["kind"] == "Unsupported",
        "ICC 4.3 is unsupported",
    )?;
    let bytes = fs::read(&valid)?;
    let wrapped = evidence.join("icc-range.bin");
    fs::write(&wrapped, [&[0; 13], bytes.as_slice(), &[0; 4]].concat())?;
    cli.run(
        &[
            "conformance",
            path(&wrapped)?,
            "--range",
            "13:168",
            "--options-json",
            ICC,
        ],
        true,
    )?;
    let truncated = evidence.join("truncated.icc");
    fs::write(&truncated, &bytes[..bytes.len().saturating_sub(1)])?;
    cli.run(
        &["conformance", path(&truncated)?, "--options-json", ICC],
        false,
    )?;

    let movie = fixtures.join("aac-pce-wave.mov");
    let cover = cli.root.join("web/public/demo/cover.jpg");
    let r = cli.run(
        &["parse", path(&cover)?, "--parts", "--movie", path(&movie)?],
        true,
    )?;
    let audio = aac(&r)?;
    check_pce(audio)?;
    ensure(
        audio["programConfig"]["renderingVerified"] == false,
        "AAC rendering must be unverified",
    )?;
    let source = fs::read(movie)?;
    let mut malformed = source.clone();
    corrupt_esds(&mut malformed)?;
    let bad = evidence.join("unsupported-esds.mov");
    fs::write(&bad, malformed)?;
    let failed = cli.run(
        &[
            "conformance",
            path(&bad)?,
            "--tracks",
            "1",
            "--options-json",
            GOOGLE,
        ],
        false,
    )?;
    ensure(
        failed.to_string().contains("esds version/flags"),
        "malformed esds rejection detail",
    )?;
    Ok(source)
}

fn optimize(
    cli: &mut Cli<'_>,
    evidence: &Path,
    fixtures: &Path,
    source: &[u8],
) -> Result<(Vec<Packet>, Vec<Value>, usize)> {
    let top = boxes(source)?;
    let moov = top
        .iter()
        .find(|item| item.kind == b"moov")
        .ok_or("missing moov")?
        .start;
    ensure(
        top.iter()
            .filter(|item| item.kind == b"mdat")
            .all(|item| item.end <= moov),
        "authored conversion requires mdat before moov",
    )?;
    let (indexed, tables) = stz2(source)?;
    ensure(
        tables == 2 && indexed == fs::read(fixtures.join("aac-pce-stz2.mov"))?,
        "authored stz2 conversion differs",
    )?;
    let input = evidence.join("stz2.mov");
    fs::write(&input, &indexed)?;
    let (before, probe) = packet_facts(&input)?;
    let legacy_path = fixtures.join("aac-pce-wave.mov");
    let (legacy, _) = packet_facts(&legacy_path)?;
    ensure(before == legacy, "stz2 and legacy packet facts differ")?;
    let audio = json_array(&probe, "streams")?
        .iter()
        .find(|s| s["codec_type"] == "audio")
        .ok_or("ffprobe did not find audio")?;
    ensure(
        audio["channels"] == 2 && audio["sample_rate"] == "48000",
        "ffprobe AAC declarations",
    )?;
    let mut outputs = Vec::new();
    for compact in [false, true] {
        let directory = evidence.join(if compact { "compact" } else { "preserve" });
        let mut args = vec!["optimize", path(&input)?, "--out", path(&directory)?];
        if compact {
            args.push("--compact");
        }
        cli.run(&args, true)?;
        let files = list_files(&directory)?
            .into_iter()
            .filter(|file| {
                file.parent() == Some(&directory)
                    && file
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("movie."))
            })
            .collect::<Vec<_>>();
        ensure(files.len() == 1, "expected one optimized movie")?;
        let (after, _) = packet_facts(&files[0])?;
        ensure(after == before, "optimized movie packet facts differ")?;
        outputs.push(json!({
            "compact": compact,
            "samples": after.len(),
            "file_sha256": sha256::file(&files[0])?,
            "each_sample_hash_dts_pts_duration_and_index_target_verified": true
        }));
    }
    for kind in [b"sidx", b"moof", b"mfra", b"uuid"] {
        let unsupported = evidence.join(format!("{}.mov", std::str::from_utf8(kind)?));
        fs::write(
            &unsupported,
            [&indexed, make_box(kind, b"")?.as_slice()].concat(),
        )?;
        cli.run(&["optimize", path(&unsupported)?], false)?;
    }
    ensure(
        sha256::file(&legacy_path)? == sha256::bytes(source),
        "source movie changed during verification",
    )?;
    Ok((legacy, outputs, tables))
}

fn same_stream(a: &[Packet], b: &[Packet], index: u64) -> bool {
    a.iter()
        .filter(|packet| packet.0 == index)
        .eq(b.iter().filter(|packet| packet.0 == index))
}

fn packet_checks(fixtures: &Path) -> Result<(Vec<Value>, usize, usize)> {
    let (primary, _) = packet_facts(&fixtures.join("motion.mp4"))?;
    let mut checks = Vec::new();
    let mut count = 0;
    for (kind, source) in [
        ("stz2", "aac-pce-stz2-unused.mov"),
        ("legacy", "aac-direct.mp4"),
    ] {
        let (before, _) = packet_facts(&fixtures.join(source))?;
        for action in ["preserve", "compact", "remove-audio", "import-audio"] {
            let file = fixtures.join(format!("golden-{kind}-{action}-0.bin"));
            let (after, _) = packet_facts(&file)?;
            let video = if action == "import-audio" {
                &primary
            } else {
                &before
            };
            let audio = if action == "remove-audio" {
                &[][..]
            } else {
                &before
            };
            ensure(
                same_stream(&after, video, 0),
                format!("{kind}/{action}: video packet contract"),
            )?;
            ensure(
                same_stream(&after, audio, 1),
                format!("{kind}/{action}: audio packet contract"),
            )?;
            count += after.len();
            checks.push(json!({
                "kind": kind, "operation": action, "samples": after.len(),
                "sha256": sha256::file(&file)?, "packets": after
            }));
        }
    }
    let unused = [
        b"LLP round4 unreferenced media ".as_slice(),
        &(0..73).collect::<Vec<u8>>(),
    ]
    .concat();
    let preserved = fs::read(fixtures.join("golden-stz2-preserve-0.bin"))?;
    let compacted = fs::read(fixtures.join("golden-stz2-compact-0.bin"))?;
    ensure(
        preserved
            .windows(unused.len())
            .any(|window| window == unused)
            && !compacted
                .windows(unused.len())
                .any(|window| window == unused)
            && preserved.len().checked_sub(compacted.len()) == Some(unused.len())
            && unused.len() == 103,
        "compact output did not discard the exact unused media",
    )?;
    Ok((checks, count, unused.len()))
}

fn decode_comparison(cli: &mut Cli<'_>, evidence: &Path, fixtures: &Path) -> Result<Value> {
    let source = evidence.join("decoder-source.mp4");
    let mut ffmpeg = media::ffmpeg(&cli.root.join("web/public/demo/motion.mp4"))?;
    ffmpeg
        .args([
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-c:v",
            "copy",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-shortest",
            "-movflags",
            "+faststart",
        ])
        .arg(&source);
    let result = timed_output(&mut ffmpeg, 40)?;
    check_output(&ffmpeg, &result)?;

    let (apple, android, extracted) = (
        evidence.join("decoder-apple"),
        evidence.join("decoder-android"),
        evidence.join("decoder-extracted"),
    );
    let cover = fixtures.join("cover.jpg");
    cli.run(
        &[
            "build",
            path(&cover)?,
            "--movie",
            path(&source)?,
            "--time",
            "1/8",
            "--target",
            "apple",
            "--pair-id",
            "DECODE-CONVERGENCE",
            "--out",
            path(&apple)?,
            "--sidecars",
        ],
        true,
    )?;
    let paired = apple.join("asset-1.mov");
    let apple_still = apple.join("asset-0.jpg");
    cli.run(
        &[
            "build",
            path(&apple_still)?,
            "--movie",
            path(&paired)?,
            "--target",
            "google-jpeg",
            "--out",
            path(&android)?,
            "--sidecars",
        ],
        true,
    )?;
    let asset = android.join("assetMP.jpg");
    cli.run(
        &[
            "extract",
            path(&asset)?,
            "--video",
            "--out",
            path(&extracted)?,
        ],
        true,
    )?;
    let mut baseline = decoded_media(&source)?;
    for candidate in [paired, extracted.join("resource-1.mov")] {
        ensure(
            decoded_media(&candidate)? == baseline,
            format!("decoded media changed: {}", candidate.display()),
        )?;
    }
    baseline["matched"] = json!(["apple_mate", "android_extraction"]);
    baseline["ffmpeg_version"] = json!(version(cli.root, "ffmpeg")?);
    Ok(baseline)
}

fn version(root: &Path, program: &str) -> Result<String> {
    let info = String::from_utf8(output(&mut command(root, program, &["-version"]))?.stdout)?;
    Ok(info.lines().next().ok_or("missing tool version")?.into())
}

pub fn run(root: &Path) -> Result<()> {
    checked(&mut command(
        root,
        "cargo",
        &["build", "--locked", "-p", "liblivephoto-cli"],
    ))?;
    let mut cli = Cli {
        root,
        binary: cargo_target_dir(root)?
            .join("debug")
            .join(executable("llp")),
        calls: Vec::new(),
    };
    let local = root.join("evidence/local");
    fs::create_dir_all(&local)?;
    let evidence = Temp::in_dir(&local, "syntax-contracts-")?.keep();
    println!("evidence: {}", evidence.display());
    let fixtures = root.join("fixtures/syntax");
    let source = check_profiles(&mut cli, &evidence, &fixtures)?;
    let (packets, outputs, tables) = optimize(&mut cli, &evidence, &fixtures, &source)?;
    let run_cases = |index, label| {
        run_cases(root, SUITES[index], label, |request, primary, movie| {
            cli.request(request, primary, movie)
        })
    };
    let syntax = run_cases(0, "cli-syntax")?;
    let vendor = run_cases(1, "vendor-cli")?;
    let selection = run_cases(2, "vendor-selection-cli")?;
    let (checks, count, discarded) = packet_checks(&fixtures)?;
    let decoded = decode_comparison(&mut cli, &evidence, &fixtures)?;
    let receipt = json!({
        "implementation_sha": git_text(root, &["rev-parse", "HEAD"])?,
        "tracked_diff_sha256": sha256::bytes(&git(root, &["diff", "HEAD"])?),
        "scope": "CLI ICC envelope and AAC-LC/PCE/wave; two-track real owned MOV converted to stz2. ffprobe demux DTS/PTS include its edit handling; raw stts/ctts preservation is also checked by Rust tests. No colour/audio rendering or device acceptance.",
        "source_sha256": sha256::bytes(&source),
        "stz2_tables": tables,
        "packets": packets,
        "outputs": outputs,
        "calls": cli.calls,
        "acceptance": syntax,
        "vendor_acceptance": vendor,
        "selection_acceptance": selection,
        "independent_packet_checks": checks,
        "actual_discarded_unreferenced_media_bytes": discarded,
        "decoded_media": decoded,
        "ffprobe_version": version(root, "ffprobe")?
    });
    let path = evidence.join("receipt.json");
    write_json(&path, &receipt)?;
    println!(
        "INDEPENDENT_PACKET_CONTRACTS_PASSED {}",
        json!({
            "implementation_sha": receipt["implementation_sha"],
            "outputs": checks.len(), "packets": count,
            "actual_discarded_media_bytes": discarded,
            "ffprobe_version": receipt["ffprobe_version"],
        })
    );
    println!("passed; receipt: {}", path.display());
    Ok(())
}
