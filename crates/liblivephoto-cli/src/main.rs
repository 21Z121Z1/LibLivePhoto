#![forbid(unsafe_code)]
use liblivephoto_interface::{process, OperationResult, MAX_INPUT};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
const HELP:&str="LibLivePhoto CLI\n\nllp version\nllp parse|check|extract|metadata|extract-metadata|classify-metadata|agtm|xmp|probe INPUT [options]
llp demux|strip INPUT [options]\nllp build STILL --movie MOVIE --target google-jpeg|google-heif|google-avif|oplus-jpeg|vivo-jpeg|vivo-pair|xiaomi-jpeg|samsung-jpeg-sef|apple|apple-pvt [options]\nllp conformance INPUT --options-json {PROFILE_JSON} [--tracks PRIMARY[,SECONDARY]]\nllp optimize|remove-tracks|track-summary MOVIE [options]\nllp import-tracks DEST --movie SOURCE --tracks IDS [options]\n\nOptions:\n  --out NEW_DIRECTORY   publish files and report without overwriting\n  --movie PATH          paired movie / import source\n  --parts               explicitly associate ordinary still and movie\n  --time VALUE/SCALE    exact integer photo/extraction time\n  --range OFFSET:LENGTH / --movie-range OFFSET:LENGTH\n  --strict              strict source parsing\n  --disable-3p / --enable-provider NAME (repeatable)\n  --target PROFILE / --pair-id ID\n  --sidecars / --allow-drop (explicit unmapped-resource policy)\n  --still / --video / --xmp (extract selected outputs; default all)\n  --resources IDS       extract explicit resource IDs\n  --blocks IDS          extract explicit metadata block indices\n  --tracks IDS          selected movie track IDs\n  --video-input         standalone-video AGTM input\n  --compact             explicitly discard unreferenced movie bytes\n  --dry-run             inspect build plan without generating files\n  --relabel-video-brand mp42\n                        in-place ftyp major brand for Android targets; does not remux\n  --options-json JSON   structured protocol options (flags override)\n\napple-pvt writes a new directory whose name ends in .pvt. Members are\n{stem}.heic or {stem}.jpg, {stem}.mov, and metadata.plist. An existing Apple\npair is copied unchanged. A Motion Photo or --parts input needs --pair-id; the\nApple writer injects that identifier into the still MakerNote and the movie\ncontent identifier. The package omits report.json; JSON stays on stdout.\nparse and check accept a .pvt directory. The package is not Photos import.\n\nUse - as INPUT for bounded stdin. All source extents refer to the selected\nsnapshot; inputRanges in the report disclose enclosing file ranges. No operation\nuploads data, transcodes pixels, silently removes tracks or overwrites originals.\n";
fn main() {
    let code = match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!(
                "{}",
                json!({"success":false,"error":{"code":"cliError","message":e.to_string()}})
            );
            2
        }
    };
    std::process::exit(code);
}
fn next(
    args: &mut impl Iterator<Item = String>,
    flag: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    args.next()
        .ok_or_else(|| format!("{flag} requires a value").into())
}
fn range(s: &str) -> Result<(u64, u64), Box<dyn std::error::Error>> {
    let (offset, len) = s.split_once(':').ok_or("range requires OFFSET:LENGTH")?;
    let offset = offset.parse::<u64>()?;
    let len = len.parse::<u64>()?;
    if len == 0 || offset.checked_add(len).is_none() {
        return Err("empty or overflowing range".into());
    }
    Ok((offset, len))
}
fn read(
    path: &str,
    range: Option<(u64, u64)>,
    budget: usize,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    if path == "-" {
        if range.is_some() {
            return Err("stdin ranges are not supported".into());
        }
        let mut data = Vec::new();
        io::stdin()
            .lock()
            .take(budget as u64 + 1)
            .read_to_end(&mut data)?;
        if data.len() > budget {
            return Err("input byte budget exceeded".into());
        }
        return Ok(data);
    }
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    if !file.metadata()?.is_file() {
        return Err("regular input file required".into());
    }
    let (offset, len) = range.unwrap_or((0, length));
    if len > budget as u64 || offset.checked_add(len).is_none_or(|n| n > length) {
        return Err("input range/budget exceeded".into());
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut data = Vec::new();
    file.take(len).read_to_end(&mut data)?;
    if data.len() as u64 != len {
        return Err("input changed during snapshot".into());
    }
    Ok(data)
}
fn run() -> Result<i32, Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let Some(action) = args.next() else {
        print!("{HELP}");
        return Ok(0);
    };
    if matches!(action.as_str(), "--help" | "-h" | "help") {
        print!("{HELP}");
        return Ok(0);
    }
    let action = if action == "--version" {
        "version".into()
    } else {
        action
    };
    let mut request = json!({"action":action});
    let mut input = None;
    let mut movie = None;
    let mut out = None;
    let mut source_range = None;
    let mut movie_range = None;
    let mut selected = Vec::new();
    let mut providers = Vec::new();
    let mut flags = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => out = Some(PathBuf::from(next(&mut args, &arg)?)),
            "--movie" => movie = Some(next(&mut args, &arg)?),
            "--range" => source_range = Some(range(&next(&mut args, &arg)?)?),
            "--movie-range" => movie_range = Some(range(&next(&mut args, &arg)?)?),
            "--parts" => flags.push(("inputKind", json!("parts"))),
            "--strict" => flags.push(("strict", json!(true))),
            "--disable-3p" => flags.push(("disableThirdParty", json!(true))),
            "--enable-provider" => providers.push(next(&mut args, &arg)?),
            "--target" => flags.push(("target", json!(next(&mut args, &arg)?))),
            "--pair-id" => flags.push(("pairId", json!(next(&mut args, &arg)?))),
            "--sidecars" => flags.push(("unmapped", json!("sidecars"))),
            "--allow-drop" => flags.push(("unmapped", json!("drop"))),
            "--video-input" => flags.push(("videoInput", json!(true))),
            "--compact" => flags.push(("compact", json!(true))),
            "--dry-run" => flags.push(("dryRun", json!(true))),
            "--relabel-video-brand" => {
                flags.push(("relabelVideoMajorBrand", json!(next(&mut args, &arg)?)))
            }
            "--still" => selected.push("still"),
            "--video" => selected.push("video"),
            "--xmp" => selected.push("xmp"),
            "--tracks" | "--resources" | "--blocks" => {
                let list = next(&mut args, &arg)?
                    .split(',')
                    .map(str::parse::<u32>)
                    .collect::<Result<Vec<_>, _>>()?;
                flags.push((
                    if arg == "--tracks" {
                        "trackIds"
                    } else if arg == "--blocks" {
                        "blockIds"
                    } else {
                        "resourceIds"
                    },
                    json!(list),
                ));
            }
            "--time" => {
                let value = next(&mut args, &arg)?;
                let (value, scale) = value.split_once('/').ok_or("time requires VALUE/SCALE")?;
                let n = value.parse::<i64>()?;
                let scale = scale.parse::<u32>()?;
                if scale == 0 {
                    return Err("zero timescale".into());
                }
                flags.push(("time", json!({"value":n.to_string(),"timescale":scale})));
            }
            "--options-json" => {
                let v: Value = serde_json::from_str(&next(&mut args, &arg)?)?;
                let object = v.as_object().ok_or("options JSON must be an object")?;
                for (k, v) in object {
                    if k == "action" && v != &request["action"] {
                        return Err("options cannot change action".into());
                    }
                    request[k] = v.clone();
                }
            }
            "-" => {
                if input.replace(arg).is_some() {
                    return Err("only one primary input is accepted".into());
                }
            }
            value if value.starts_with('-') => return Err(format!("unknown option {value}").into()),
            _ => {
                if input.replace(arg).is_some() {
                    return Err("only one primary input is accepted; use --movie".into());
                }
            }
        }
    }
    if flags.iter().filter(|(k, _)| *k == "unmapped").count() > 1 {
        return Err("choose either --sidecars or --allow-drop".into());
    }
    for (k, v) in flags {
        request[k] = v;
    }
    if !providers.is_empty() {
        request["enabledProviders"] = json!(providers);
    }
    if !selected.is_empty() {
        for key in ["still", "video", "xmp"] {
            request[key] = json!(selected.contains(&key));
        }
    }
    let pvt_target = request.get("target").and_then(|value| value.as_str()) == Some("apple-pvt");
    if action == "build" && request.get("inputKind").is_none() && !(pvt_target && movie.is_none()) {
        request["inputKind"] = json!(if pvt_target { "apple" } else { "parts" });
    }
    if pvt_target {
        if request.get("unmapped").and_then(|value| value.as_str()) == Some("sidecars") {
            return Err(
                "PVT packages cannot include sidecars; use --allow-drop or target apple".into(),
            );
        }
        if let Some(dir) = &out {
            request["pvtStem"] = json!(pvt_stem(dir)?);
        }
    }
    let mut loaded_package = None;
    let mut packaged_movie = None;
    if action == "probe" {
        let path = input.as_deref().ok_or("input required for probe")?;
        if path == "-" {
            return Err("probe streams local files; stdin probe is not supported".into());
        }
        if is_pvt_input(path)? {
            return Err("probe accepts one single-file input".into());
        }
        if movie.is_some() || source_range.is_some() || movie_range.is_some() {
            return Err("probe accepts one whole single-file input".into());
        }
        let result =
            liblivephoto_interface::process_probe_path(&request.to_string(), Path::new(path))?;
        let report = json!({"success": result.success, "metadata": result.metadata, "files": [], "inputRanges": [{"offset":"0","length": fs::metadata(path)?.len().to_string()}]});
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(if result.success { 0 } else { 1 });
    }
    if let Some(path) = input.as_deref() {
        if path != "-"
            && !is_pvt_input(path)?
            && movie.is_none()
            && source_range.is_none()
            && movie_range.is_none()
        {
            let size = fs::metadata(path)?.len();
            if size > STREAMING_FILE_THRESHOLD
                && matches!(
                    action.as_str(),
                    "parse" | "check" | "extract" | "demux" | "strip"
                )
            {
                return stream_local(&action, Path::new(path), &request, out.as_deref());
            }
        }
    }
    let primary = if action == "version" {
        Vec::new()
    } else {
        let path = input.as_deref().ok_or("input required")?;
        if is_pvt_input(path)? {
            if movie.is_some() || source_range.is_some() || movie_range.is_some() {
                return Err("a PVT package is one directory input".into());
            }
            if request
                .get("inputKind")
                .and_then(|value| value.as_str())
                .is_some_and(|kind| kind != "apple")
            {
                return Err("a PVT package is read as an Apple pair".into());
            }
            let loaded = liblivephoto::pvt::read_directory(Path::new(path), MAX_INPUT as u64)?;
            request["inputKind"] = json!("apple");
            loaded_package = Some((loaded.still_name, loaded.movie_name));
            packaged_movie = Some(loaded.movie);
            loaded.still
        } else {
            read(path, source_range, MAX_INPUT)?
        }
    };
    let movie = if let Some(bytes) = packaged_movie {
        bytes
    } else {
        movie
            .map(|p| read(&p, movie_range, MAX_INPUT - primary.len()))
            .transpose()?
            .unwrap_or_default()
    };
    let result = process(&request.to_string(), &primary, &movie);
    let failed = !result.success || (action == "check" && result.metadata["valid"] != true);
    let mut report = json!({"success":result.success,"metadata":result.metadata,"files":result.files.iter().map(|f|json!({"name":f.name,"mime":f.mime,"bytes":f.bytes.len().to_string(),"resourceId":f.resource_id})).collect::<Vec<_>>(),"inputRanges":[{"offset":source_range.map_or(0,|v|v.0).to_string(),"length":primary.len().to_string()},{"offset":movie_range.map_or(0,|v|v.0).to_string(),"length":movie.len().to_string()}]});
    if let Some((still_name, movie_name)) = loaded_package {
        report["pvt"] = json!({
            "still": still_name,
            "movie": movie_name,
            "metadata": "metadata.plist",
        });
    }
    if !failed {
        if let Some(dir) = &out {
            if pvt_target {
                if !result.files.is_empty() {
                    publish_with(dir, &result, &report, false, |file, bytes| {
                        file.write_all(bytes)
                    })?;
                }
            } else {
                publish(dir, &result, &report)?;
            }
        } else if !result.files.is_empty() {
            return Err(if pvt_target {
                "--out must be a new directory ending in .pvt".into()
            } else {
                "--out NEW_DIRECTORY is required to publish generated/extracted files".into()
            });
        }
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(if failed { 1 } else { 0 })
}
/// Local files above this size use the bounded streaming path for parse,
/// check, extract, demux and strip instead of snapshotting the whole file.
const STREAMING_FILE_THRESHOLD: u64 = 32 * 1024 * 1024;
const STREAMING_FILE_BUDGET: u64 = 2 * 1024 * 1024 * 1024;

fn streaming_layout(info: &liblivephoto::ProbeResult) -> Value {
    let video_at_end = info
        .video_range
        .is_some_and(|range| range.upper_bound == info.file_size);
    json!({
        "streamed": true,
        "videoAtEndOfFile": video_at_end,
        "fileBytes": info.file_size.to_string(),
        "singleFile": true,
        "videoStart": info.video_range.map(|range| range.lower_bound.to_string()),
        "videoEnd": info.video_range.map(|range| range.upper_bound.to_string()),
    })
}

fn streaming_error(error: &liblivephoto::MotionPhotoReadError) -> Value {
    json!({"code": match error {
        liblivephoto::MotionPhotoReadError::Unrecognized => "invalidInput",
        liblivephoto::MotionPhotoReadError::InputLimit => "inputLimit",
        _ => "invalidInput",
    }, "message": error.to_string()})
}

struct StreamingOutput {
    name: String,
    mime: String,
    bytes: Option<Vec<u8>>,
    range: Option<liblivephoto::ByteRange>,
}

impl StreamingOutput {
    fn bytes(name: impl Into<String>, mime: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            mime: mime.into(),
            bytes: Some(bytes),
            range: None,
        }
    }
    fn range(
        name: impl Into<String>,
        mime: impl Into<String>,
        range: liblivephoto::ByteRange,
    ) -> Self {
        Self {
            name: name.into(),
            mime: mime.into(),
            bytes: None,
            range: Some(range),
        }
    }
    fn length(&self) -> u64 {
        self.bytes
            .as_ref()
            .map_or_else(|| self.range.map_or(0, |r| r.length()), |b| b.len() as u64)
    }
}

fn stream_local(
    action: &str,
    path: &Path,
    request: &Value,
    out: Option<&Path>,
) -> Result<i32, Box<dyn std::error::Error>> {
    let mut file = File::open(path)?;
    let strict = request["strict"].as_bool() == Some(true);
    let options = if strict {
        liblivephoto::ProbeOptions {
            max_input_bytes: STREAMING_FILE_BUDGET,
            ..liblivephoto::ProbeOptions::strict()
        }
    } else {
        liblivephoto::ProbeOptions {
            max_input_bytes: STREAMING_FILE_BUDGET,
            ..liblivephoto::ProbeOptions::compatible()
        }
    };
    let info = liblivephoto::probe_reader(&mut file, options)?;
    let file_size = info.file_size;
    let mut stream = liblivephoto::MotionPhotoStream::new(
        &mut file,
        info.clone(),
        liblivephoto::StreamingLimits::default(),
    );
    let input_ranges = json!([{"offset": "0", "length": file_size.to_string()}]);
    if !info.is_motion_photo {
        let report = json!({
            "success": false,
            "metadata": {"error": {"code": "invalidInput", "message": "input is not a supported motion asset"}, "probe": info.json()},
            "files": [],
            "inputRanges": input_ranges,
        });
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(1);
    }
    let mut outputs: Vec<StreamingOutput> = Vec::new();
    let mut report_success = true;
    let mut check_metadata = Value::Null;
    match action {
        "parse" | "check" => {
            let summary = stream.embedded_video_summary();
            let (video_summary, error) = match &summary {
                Ok(summary) => (summary.json(), Value::Null),
                Err(error) => (Value::Null, streaming_error(error)),
            };
            report_success = action != "check" || summary.is_ok();
            check_metadata = json!({
                "streamed": true,
                "probe": info.json(),
                "videoSummary": video_summary,
                "layoutInvariants": streaming_layout(&info),
                "structuralChecks": if action == "check" { json!(["StreamingProbe", "VideoSummary"]) } else { Value::Null },
                "valid": if action == "check" { json!(summary.is_ok()) } else { Value::Null },
                "error": error,
            });
        }
        "strip" => {
            let mut still = Vec::new();
            if let Err(error) = stream.strip_to_still_to(&mut still) {
                let report = json!({"success": false, "metadata": {"error": streaming_error(&error), "probe": info.json()}, "files": [], "inputRanges": input_ranges});
                println!("{}", serde_json::to_string_pretty(&report)?);
                return Ok(1);
            }
            let mime = info
                .still_mime
                .clone()
                .unwrap_or_else(|| "application/octet-stream".into());
            outputs.push(StreamingOutput::bytes(
                format!("still.{}", interface_ext(&mime)),
                mime,
                still,
            ));
        }
        "demux" => {
            let mut still = Vec::new();
            if let Err(error) = stream.strip_to_still_to(&mut still) {
                let report = json!({"success": false, "metadata": {"error": streaming_error(&error), "probe": info.json()}, "files": [], "inputRanges": input_ranges});
                println!("{}", serde_json::to_string_pretty(&report)?);
                return Ok(1);
            }
            let still_mime = info
                .still_mime
                .clone()
                .unwrap_or_else(|| "application/octet-stream".into());
            let video_mime = info
                .movie_mime
                .clone()
                .unwrap_or_else(|| "video/mp4".into());
            let video = info.video_range.ok_or("probe result has no movie range")?;
            outputs.push(StreamingOutput::bytes(
                format!("still.{}", interface_ext(&still_mime)),
                still_mime,
                still,
            ));
            outputs.push(StreamingOutput::range(
                format!("video.{}", interface_ext(&video_mime)),
                video_mime,
                video,
            ));
        }
        "extract" => {
            if request.get("resourceIds").is_some() || request.get("blockIds").is_some() {
                return Err("streaming extract supports still/video/xmp only".into());
            }
            let still_selected = request["still"].as_bool().unwrap_or(true);
            let video_selected = request["video"].as_bool().unwrap_or(true);
            let xmp_selected = request["xmp"].as_bool().unwrap_or(true);
            if still_selected {
                if let Some(range) = info.still_range {
                    let mut bytes = Vec::new();
                    stream.extract_range_to(range, &mut bytes)?;
                    let mime = info
                        .still_mime
                        .clone()
                        .unwrap_or_else(|| "application/octet-stream".into());
                    outputs.push(StreamingOutput::bytes(
                        format!("resource-0.{}", interface_ext(&mime)),
                        mime,
                        bytes,
                    ));
                }
            }
            if video_selected {
                if let (Some(range), Some(mime)) = (info.video_range, info.movie_mime.clone()) {
                    outputs.push(StreamingOutput::range(
                        format!("resource-1.{}", interface_ext(&mime)),
                        mime,
                        range,
                    ));
                }
            }
            if xmp_selected {
                if let Some(xmp) = info.xmp.clone() {
                    outputs.push(StreamingOutput::bytes(
                        "resource-2.xmp",
                        "application/rdf+xml",
                        xmp,
                    ));
                }
            }
        }
        _ => return Err("unsupported streaming action".into()),
    }
    let metadata = if action == "parse" || action == "check" {
        check_metadata
    } else {
        json!({"streamed": true, "probe": info.json(), "presentationTime": info.presentation_time.map(|time| json!({"value": time.value.to_string(), "timescale": time.timescale}))})
    };
    let report = json!({
        "success": report_success,
        "metadata": metadata,
        "files": outputs.iter().map(|file| json!({"name": file.name, "mime": file.mime, "bytes": file.length().to_string()})).collect::<Vec<_>>(),
        "inputRanges": input_ranges,
    });
    if !outputs.is_empty() {
        let dir =
            out.ok_or("--out NEW_DIRECTORY is required to publish generated/extracted files")?;
        publish_streaming(dir, &mut stream, &mut outputs, &report)?;
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(if report_success { 0 } else { 1 })
}

fn interface_ext(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "jpg",
        "image/heic" => "heic",
        "image/avif" => "avif",
        "video/quicktime" => "mov",
        "video/mp4" => "mp4",
        _ => "bin",
    }
}

fn publish_streaming(
    dir: &Path,
    stream: &mut liblivephoto::MotionPhotoStream<&mut File>,
    outputs: &mut [StreamingOutput],
    report: &Value,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut names = std::collections::BTreeSet::new();
    names.insert("report.json");
    for output in outputs.iter() {
        let mut components = Path::new(&output.name).components();
        if !matches!(
            (components.next(), components.next()),
            (Some(std::path::Component::Normal(_)), None)
        ) || !names.insert(output.name.as_str())
        {
            return Err("unsafe or duplicate generated output name".into());
        }
    }
    fs::create_dir(dir)?;
    let mut created = Vec::new();
    let outcome = (|| -> std::io::Result<()> {
        for output in outputs.iter_mut() {
            let target = dir.join(&output.name);
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)?;
            created.push(target);
            match output.bytes.take() {
                Some(bytes) => file.write_all(&bytes)?,
                None => {
                    let range = output
                        .range
                        .ok_or_else(|| io::Error::other("streaming output has no data"))?;
                    stream
                        .extract_range_to(range, &mut file)
                        .map_err(|error| io::Error::other(error.to_string()))?;
                }
            }
            file.sync_all()?;
        }
        Ok(())
    })();
    if let Err(error) = outcome {
        for path in created.iter().rev() {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_dir(dir);
        return Err(format!("output write failed; new outputs rolled back: {error}").into());
    }
    let report_path = dir.join("report.json");
    let mut report_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&report_path)?;
    report_file.write_all(&serde_json::to_vec_pretty(report)?)?;
    report_file.sync_all()?;
    Ok(())
}

fn pvt_stem(path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    if !path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pvt"))
    {
        return Err("--out for apple-pvt must be a new directory ending in .pvt".into());
    }
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or("PVT output name must be UTF-8")?;
    liblivephoto::pvt::validate_stem(stem)?;
    Ok(stem.to_string())
}
fn is_pvt_input(path: &str) -> Result<bool, Box<dyn std::error::Error>> {
    let path = Path::new(path);
    if !path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pvt"))
    {
        return Ok(false);
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        Ok(true)
    } else {
        Err("PVT input must be a directory package".into())
    }
}
fn publish(
    dir: &Path,
    result: &OperationResult,
    report: &Value,
) -> Result<(), Box<dyn std::error::Error>> {
    publish_with(dir, result, report, true, |file, bytes| {
        file.write_all(bytes)
    })
}
fn publish_with(
    dir: &Path,
    result: &OperationResult,
    report: &Value,
    include_report: bool,
    mut write: impl FnMut(&mut File, &[u8]) -> io::Result<()>,
) -> Result<(), Box<dyn std::error::Error>> {
    let report = serde_json::to_vec_pretty(report)?;
    let mut names = std::collections::BTreeSet::new();
    if include_report {
        names.insert("report.json");
    }
    for file in &result.files {
        let mut components = Path::new(&file.name).components();
        if !matches!(
            (components.next(), components.next()),
            (Some(std::path::Component::Normal(_)), None)
        ) || !names.insert(file.name.as_str())
        {
            return Err("unsafe or duplicate generated output name".into());
        }
    }
    fs::create_dir(dir)?;
    let mut created = Vec::new();
    let outcome = (|| -> io::Result<()> {
        for (name, bytes) in result
            .files
            .iter()
            .map(|f| (f.name.as_str(), f.bytes.as_slice()))
            .chain(include_report.then_some(("report.json", report.as_slice())))
        {
            let path = dir.join(name);
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            created.push(path);
            write(&mut file, bytes)?;
            file.sync_all()?;
        }
        Ok(())
    })();
    if let Err(error) = outcome {
        let mut cleanup_errors = Vec::new();
        for path in created.iter().rev() {
            if let Err(e) = fs::remove_file(path) {
                cleanup_errors.push(format!("{}: {e}", path.display()));
            }
        }
        if let Err(e) = fs::remove_dir(dir) {
            cleanup_errors.push(format!("{}: {e}", dir.display()));
        }
        return Err(if cleanup_errors.is_empty() {
            format!("output write failed; new outputs rolled back: {error}")
        } else {
            format!(
                "output write failed: {error}; incomplete rollback: {}",
                cleanup_errors.join("; ")
            )
        }
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod publication_tests {
    use super::*;
    use liblivephoto_interface::OperationFile;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    fn path() -> PathBuf {
        std::env::temp_dir().join(format!(
            "llp-rollback-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }
    fn result() -> OperationResult {
        OperationResult {
            success: true,
            metadata: json!({}),
            files: ["first.bin", "second.bin"]
                .into_iter()
                .map(|name| OperationFile {
                    name: name.into(),
                    mime: "application/octet-stream".into(),
                    resource_id: None,
                    bytes: b"original encoded bytes".to_vec(),
                })
                .collect(),
        }
    }
    #[test]
    fn any_failed_write_removes_earlier_output_and_the_partial_file() {
        for failed_write in 1..=3 {
            let dir = path();
            let mut calls = 0;
            let error = publish_with(&dir, &result(), &json!({}), true, |file, bytes| {
                calls += 1;
                if calls == failed_write {
                    file.write_all(&bytes[..bytes.len().min(3)])?;
                    return Err(io::Error::other("injected storage failure"));
                }
                file.write_all(bytes)
            })
            .unwrap_err();
            assert!(error.to_string().contains("rolled back"));
            assert_eq!(calls, failed_write);
            assert!(!dir.exists());
        }
    }
    #[test]
    fn rollback_preserves_unrelated_files_and_reports_cleanup_failure() {
        let dir = path();
        let error = publish_with(&dir, &result(), &json!({}), true, |_, _| {
            fs::write(dir.join("unrelated.txt"), b"keep")?;
            Err(io::Error::other("injected storage failure"))
        })
        .unwrap_err();
        assert!(error.to_string().contains("incomplete rollback"));
        assert_eq!(fs::read(dir.join("unrelated.txt")).unwrap(), b"keep");
        assert!(!dir.join("first.bin").exists());
        fs::remove_file(dir.join("unrelated.txt")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
