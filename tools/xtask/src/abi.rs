use crate::acceptance::{decode_llp, run_cases, Response, SUITES};
use crate::support::{
    cargo_target_dir, checked, command, ensure, executable, json_array, list_files, timed_output,
    which, Result, Temp,
};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

fn build_native(root: &Path) -> Result<PathBuf> {
    checked(&mut command(
        root,
        "cargo",
        &["build", "--locked", "-p", "liblivephoto-native"],
    ))?;
    let name = format!(
        "{}livephoto_native{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    Ok(cargo_target_dir(root)?.join("debug").join(name))
}

struct CConsumer<'a> {
    scratch: &'a Path,
    library: &'a Path,
    executable: PathBuf,
}

impl<'a> CConsumer<'a> {
    fn compile(root: &Path, scratch: &'a Path, library: &'a Path) -> Result<Self> {
        let compiler = which(&["clang", "cc", "gcc"])
            .ok_or("real C compiler required for host ABI acceptance (clang, cc, or gcc)")?;
        let executable = scratch.join(executable("c-consumer"));
        let mut compile = command(
            root,
            compiler,
            &["-std=c11", "-Wall", "-Wextra", "-Werror", "-I"],
        );
        compile
            .arg(root.join("native/include"))
            .arg(root.join("native/acceptance/consumer.c"))
            .arg("-o")
            .arg(&executable);
        if cfg!(target_os = "linux") {
            compile.arg("-ldl");
        }
        checked(&mut compile)?;
        Ok(Self {
            scratch,
            library,
            executable,
        })
    }

    fn execute(&self, request: &Value, primary: &[u8], movie: &[u8]) -> Result<Response> {
        let temp = Temp::in_dir(self.scratch, "llp-c-input-")?;
        let dir = temp.path();
        let request_path = dir.join("request");
        let primary_path = dir.join("primary");
        let movie_path = dir.join("movie");
        let response_path = dir.join("response");
        fs::write(&request_path, serde_json::to_vec(request)?)?;
        fs::write(&primary_path, primary)?;
        fs::write(&movie_path, movie)?;
        let output = timed_output(
            command(dir, &self.executable, &[])
                .arg(self.library)
                .arg(request_path)
                .arg(primary_path)
                .arg(movie_path)
                .arg(&response_path),
            40,
        )?;
        ensure(
            output.status.success(),
            format!(
                "C ABI consumer exited {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            ),
        )?;
        decode_llp(&fs::read(response_path)?)
    }
}

fn success(value: &Value) -> bool {
    value["success"] == true
}

fn provider<'a>(value: &'a Value, name: &str) -> Result<&'a Value> {
    json_array(&value["metadata"], "decoded")?
        .iter()
        .find(|item| item["provider"] == name)
        .map(|item| &item["value"])
        .ok_or_else(|| format!("missing decoded provider {name}").into())
}

pub fn aac(value: &Value) -> Result<&Value> {
    json_array(&value["metadata"], "sampleDescriptions")?
        .iter()
        .find_map(|item| {
            item.get("audio")
                .filter(|audio| !audio.is_null())?
                .get("aac")
        })
        .ok_or_else(|| "missing AAC sample description".into())
}

pub fn check_pce(audio: &Value) -> Result<()> {
    ensure(
        audio["channelConfiguration"] == 0
            && audio["channels"] == 2
            && audio["sampleRate"] == 48000
            && audio["programConfig"]["front"] == json!([{"isPair": true, "tag": 0}])
            && audio["programConfig"]["speakerPositionsInferred"] == false,
        "expected bit-exact AAC-LC PCE/wave declarations",
    )
}

pub fn corrupt_esds(movie: &mut [u8]) -> Result<()> {
    let mut markers = movie
        .windows(4)
        .enumerate()
        .filter(|(_, bytes)| *bytes == b"esds");
    let (index, _) = markers.next().ok_or("esds not found")?;
    ensure(markers.next().is_none(), "expected one esds box")?;
    *movie.get_mut(index + 4).ok_or("missing esds version")? = 1;
    Ok(())
}

pub fn run(root: &Path) -> Result<()> {
    let library = build_native(root)?;
    let scratch = Temp::new("llp-c-abi-")?;
    let c = CConsumer::compile(root, scratch.path(), &library)?;
    let execute = |request: Value, primary: &[u8], movie: &[u8]| {
        c.execute(&request, primary, movie)
            .map(|response| response.header)
    };
    let demo = root.join("web/public/demo");
    ensure(
        success(&execute(json!({"action":"version"}), b"", b"")?),
        "C ABI version",
    )?;
    let parse = json!({"action":"parse"});
    let result = execute(
        parse.clone(),
        &fs::read(demo.join("motion-photo.jpg"))?,
        b"",
    )?;
    ensure(
        success(&result)
            && result["metadata"]["photoTime"] == json!({"value":"812500","timescale":1000000}),
        "C ABI motion parse and exact time",
    )?;
    ensure(
        !success(&execute(parse, b"invalid", b"")?),
        "C ABI invalid motion input",
    )?;
    let movie = fs::read(demo.join("motion.mp4"))?;
    let google = |tracks: &[u32]| json!({"action":"conformance","profile":"google-video-container-1.0","trackIds":tracks});
    let report = execute(google(&[1]), &movie, b"")?;
    ensure(
        report["metadata"]["profile"] == "google-video-container-1.0-declarations"
            && !json_array(&report["metadata"], "checkedRules")?.is_empty()
            && report["metadata"]["scope"]
                .as_str()
                .is_some_and(|scope| scope.contains("no codec decoding")),
        "C ABI Google video declaration report",
    )?;
    ensure(
        !success(&execute(google(&[1, 1]), &movie, b"")?),
        "C ABI accepted duplicate tracks",
    )?;

    let metadata = |name: &str| {
        execute(
            json!({"action":"metadata"}),
            &fs::read(root.join("fixtures/bindings").join(name))?,
            b"",
        )
    };
    let album = metadata("camera-album.jpg")?;
    let decoded = provider(&album, "camera_album")?;
    ensure(
        success(&album)
            && album["metadata"]["verifiedMotion"] == false
            && decoded["imageTime"] == "31"
            && decoded["pairingVerified"] == false
            && decoded["rawJson"]
                .as_str()
                .is_some_and(|raw| raw.contains("1.234567890123456789e100")),
        "C ABI Camera Album opaque metadata",
    )?;
    let vivo = metadata("vivo-stream-motion.jpg")?;
    let decoded = provider(&vivo, "vivo_media")?;
    let streams = json_array(decoded, "streams")?;
    let block_index = usize::try_from(
        decoded["streams"][0]["blockIndex"]
            .as_u64()
            .ok_or("vivo stream block index")?,
    )?;
    ensure(
        success(&vivo)
            && vivo["metadata"]["verifiedMotion"] == true
            && streams.len() == 3
            && decoded["duplicateKeys"] == true
            && decoded["streamSemanticsInterpreted"] == false
            && decoded["pairingVerified"] == false
            && vivo["metadata"]["blocks"][block_index]["rawBytesHex"] == "00ff6f7061717565",
        "C ABI vivo opaque stream metadata",
    )?;

    let syntax = root.join("fixtures/syntax");
    let icc = fs::read(syntax.join("icc-structure-v4.4.icc"))?;
    let icc_report = |data: &[u8]| {
        execute(
            json!({"action":"conformance","profile":"icc-structure-v4.4"}),
            data,
            b"",
        )
    };
    let good = icc_report(&icc)?;
    ensure(
        success(&good) && good["metadata"]["profile"] == "icc.1-2022-v4.4-structure",
        "C ABI ICC 4.4",
    )?;
    let unsupported = icc_report(&fs::read(syntax.join("icc-unsupported-v4.3.icc"))?)?;
    ensure(
        !success(&unsupported) && unsupported["metadata"]["issues"][0]["kind"] == "Unsupported",
        "C ABI ICC 4.3 unsupported",
    )?;
    ensure(
        !success(&icc_report(&icc[..icc.len().saturating_sub(1)])?),
        "C ABI truncated ICC",
    )?;
    ensure(
        !success(&icc_report(&vec![0; 16 * 1024 * 1024 + 1])?),
        "C ABI oversized ICC",
    )?;

    let mut movie = fs::read(syntax.join("aac-pce-wave.mov"))?;
    let parsed = execute(
        json!({"action":"parse","inputKind":"parts"}),
        &fs::read(demo.join("cover.jpg"))?,
        &movie,
    )?;
    ensure(success(&parsed), "C ABI AAC-LC PCE/wave parse")?;
    check_pce(aac(&parsed)?)?;
    corrupt_esds(&mut movie)?;
    ensure(
        !success(&execute(google(&[1]), &movie, b"")?),
        "C ABI malformed esds",
    )?;

    for (suite, label) in SUITES.into_iter().zip([
        "host-c-abi",
        "vendor-host-c-abi",
        "vendor-selection-host-c-abi",
    ]) {
        run_cases(root, suite, label, |request, primary, movie| {
            c.execute(request, primary, movie)
        })?;
    }
    println!("C_ABI_SMOKE passed: actual version, motion parse, exact time, error, ownership, conformance opaque vivo bytes, ICC valid/unsupported/malformed and actual AAC-LC PCE/wave (no rendering/device certification)");
    Ok(())
}

pub fn java(root: &Path, compiler_home: Option<&str>) -> Result<()> {
    let library = build_native(root)?;
    let classes = root.join("java/build/classes");
    fs::create_dir_all(&classes)?;
    let mut compile = command(root, "java", &[]);
    if let Some(home) = compiler_home {
        compile.arg(format!("-Djava.home={home}"));
    }
    compile
        .args(["com.sun.tools.javac.Main", "--release", "8", "-d"])
        .arg(&classes);
    for sources in ["java/src/main/java", "java/src/test/java"] {
        compile.args(
            list_files(&root.join(sources))?
                .into_iter()
                .filter(|path| path.extension().is_some_and(|ext| ext == "java")),
        );
    }
    checked(&mut compile)?;
    checked(
        command(root, "java", &[])
            .arg(format!("-Dliblivephoto.native.path={}", library.display()))
            .arg("-cp")
            .arg(&classes)
            .arg("org.liblivephoto.NativeSmoke")
            .arg(root.join("web/public/demo")),
    )?;
    println!(
        "{}",
        json!({"library": library, "java_release": 8, "smoke": "passed"})
    );
    Ok(())
}
