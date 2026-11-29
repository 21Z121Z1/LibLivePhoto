use liblivephoto::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Value>;
const HELP: &str = "liblivephoto COMMAND INPUT [OPTIONS]\n\
Commands: inspect, validate, extract, plan, convert, index, extract-range,\n\
          bundle-pack, bundle-inspect, bundle-restore, bundle-convert, case-check\n\
Input: --movie PATH (Apple pair); --parts --movie PATH --time VALUE/SCALE\n\
Parsing: --strict | --forensic; --max-input-bytes N (default 268435456)\n\
Conversion: --target preserve|android-jpeg|android-heif|samsung-sef|apple\n\
            --unmapped reject|sidecars|drop --pair-id ID\n\
            --max-time-error-ns N --media-policy report|reject|require\n\
Output: --output NEW_DIRECTORY (never overwrite); --json is accepted, JSON is default\n\
index/extract-range use bounded Read+Seek, standard JPEG/HEIF only.\n\
case-check verifies output/evidence hashes and reports record completeness.\n\
Source hashes are registered, not reverified by case-check. No device is contacted.";

fn error(code: &str, message: impl ToString) -> Value {
    json!({"schema_version": REPORT_SCHEMA_VERSION, "error":{"code":code,"message":message.to_string()}})
}
fn liberr(e: MotionPhotoReadError) -> Value {
    e.to_json()
}
fn ioerr(e: std::io::Error) -> Value {
    error("io_error", e)
}
fn argerr(e: impl ToString) -> Value {
    error("invalid_arguments", e)
}
struct Args {
    command: String,
    input: PathBuf,
    values: BTreeMap<String, String>,
}
impl Args {
    fn parse() -> Result<Self> {
        let mut args = std::env::args().skip(1);
        let command = args.next().ok_or_else(|| argerr(HELP))?;
        let mut values = BTreeMap::new();
        let mut input = None;
        while let Some(arg) = args.next() {
            if arg.starts_with("--") {
                let flag = matches!(
                    arg.as_str(),
                    "--parts" | "--strict" | "--forensic" | "--json"
                );
                if !flag
                    && !matches!(
                        arg.as_str(),
                        "--movie"
                            | "--time"
                            | "--output"
                            | "--target"
                            | "--unmapped"
                            | "--pair-id"
                            | "--max-time-error-ns"
                            | "--media-policy"
                            | "--max-input-bytes"
                    )
                {
                    return Err(argerr(format!("unknown option {arg}")));
                }
                let value = if flag {
                    "true".into()
                } else {
                    args.next()
                        .ok_or_else(|| argerr(format!("missing value for {arg}")))?
                };
                if values.insert(arg.clone(), value).is_some() {
                    return Err(argerr(format!("duplicate option {arg}")));
                }
            } else if input.replace(PathBuf::from(arg)).is_some() {
                return Err(argerr("only one INPUT is accepted; use --movie for a pair"));
            }
        }
        if values.contains_key("--strict") && values.contains_key("--forensic") {
            return Err(argerr("choose one parse mode"));
        }
        if values.contains_key("--time") && !values.contains_key("--parts") {
            return Err(argerr("--time requires --parts"));
        }
        if values.contains_key("--parts") && !values.contains_key("--movie") {
            return Err(argerr("--parts requires --movie"));
        }
        Ok(Self {
            command,
            input: input.ok_or_else(|| argerr("INPUT is required"))?,
            values,
        })
    }
    fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }
    fn required(&self, key: &str) -> Result<&str> {
        self.get(key)
            .ok_or_else(|| argerr(format!("{key} is required")))
    }
    fn parse_options(&self) -> Result<ParseOptions> {
        let mut p = if self.get("--strict").is_some() {
            ParseOptions::strict()
        } else if self.get("--forensic").is_some() {
            ParseOptions::forensic()
        } else {
            ParseOptions::compatible()
        };
        if let Some(n) = self.get("--max-input-bytes") {
            p.max_input_bytes = n.parse().map_err(|_| argerr("invalid byte budget"))?;
        }
        Ok(p)
    }
    fn conversion(&self) -> Result<(TargetProfile, ConversionOptions)> {
        let target = match self.required("--target")? {
            "preserve" => TargetProfile::PreserveSource,
            "android-jpeg" => TargetProfile::AndroidJpeg,
            "android-heif" => TargetProfile::AndroidHeif,
            "samsung-sef" => TargetProfile::SamsungJpegSef,
            "apple" => TargetProfile::ApplePair,
            _ => return Err(argerr("unknown target")),
        };
        let mut p = ConversionOptions::default();
        p.write.unmapped = match self.get("--unmapped").unwrap_or("reject") {
            "reject" => UnmappedPolicy::Reject,
            "sidecars" => UnmappedPolicy::PreserveSidecars,
            "drop" => UnmappedPolicy::DropExplicitly,
            _ => return Err(argerr("unknown unmapped policy")),
        };
        if let Some(id) = self.get("--pair-id") {
            p.write.pairing = PairingPolicy::Set(id.into());
        }
        if let Some(n) = self.get("--max-time-error-ns") {
            p.time = TimePolicy::NearestMicrosecond {
                max_error_nanoseconds: n.parse().map_err(|_| argerr("invalid time error bound"))?,
            };
        }
        p.media = match self.get("--media-policy").unwrap_or("report") {
            "report" => MediaPolicy::ReportOnly,
            "reject" => MediaPolicy::RejectUnsupported,
            "require" => MediaPolicy::RequireKnownCompatible,
            _ => return Err(argerr("unknown media policy")),
        };
        Ok((target, p))
    }
    fn output(&self) -> Result<PathBuf> {
        Ok(PathBuf::from(self.required("--output")?))
    }
}
fn read_bounded(path: &Path, budget: u64) -> Result<Vec<u8>> {
    let file = File::open(path).map_err(ioerr)?;
    let meta = file.metadata().map_err(ioerr)?;
    if !meta.is_file() || meta.len() > budget {
        return Err(error(
            "input_limit",
            "file exceeds budget or is not regular",
        ));
    }
    let mut bytes = Vec::new();
    file.take(budget.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(ioerr)?;
    if bytes.len() as u64 > budget {
        return Err(error("input_limit", "file grew beyond budget"));
    }
    Ok(bytes)
}
fn new_file(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}
fn write_json(path: &Path, value: &Value) -> Result<()> {
    let mut f = new_file(path).map_err(ioerr)?;
    serde_json::to_writer_pretty(&mut f, value).map_err(|e| error("json", e))?;
    f.write_all(b"\n").map_err(ioerr)
}
fn digest_file(path: &Path, name: String, budget: u64) -> Result<ArtifactDigest> {
    let mut file = File::open(path).map_err(ioerr)?;
    if !file.metadata().map_err(ioerr)?.is_file() {
        return Err(error("invalid_resource", "not a regular file"));
    }
    let mut hash = Sha256::new();
    let mut length = 0u64;
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer).map_err(ioerr)?;
        if n == 0 {
            break;
        }
        length = length
            .checked_add(n as u64)
            .filter(|n| *n <= budget)
            .ok_or_else(|| error("input_limit", "hash budget exceeded"))?;
        hash.update(&buffer[..n]);
    }
    Ok(ArtifactDigest {
        name,
        length,
        sha256: hash.finalize().iter().map(|b| format!("{b:02x}")).collect(),
    })
}
fn load_bundle(path: &Path) -> Result<ResourceBundle> {
    let limits = BundleLimits::default();
    let bytes = read_bounded(path, limits.max_manifest_bytes as u64)?;
    let root = path.parent().unwrap_or(Path::new("."));
    ResourceBundle::load(&bytes, limits, |name, max| {
        let file_path = root.join(name);
        if fs::symlink_metadata(&file_path)?.file_type().is_symlink() {
            return Err(MotionPhotoReadError::InvalidContract(
                "bundle symlink is not accepted".into(),
            ));
        }
        read_bounded(&file_path, max)
            .map_err(|e| MotionPhotoReadError::InvalidContract(e.to_string()))
    })
    .map_err(liberr)
}
fn convert(args: &Args, photo: &MotionPhoto<'_>) -> Result<Value> {
    let (target, options) = args.conversion()?;
    let plan = photo.plan_with_options(target, options.clone());
    let preflight = plan.to_json();
    if args.command == "plan" {
        return Ok(preflight);
    }
    if !plan.can_execute() {
        let mut e = error("conversion_blocked", "see preflight.blocker_details");
        e["preflight"] = preflight;
        return Err(e);
    }
    let dir = args.output()?;
    fs::create_dir(&dir).map_err(ioerr)?;
    let mut infos = Vec::new();
    let report = plan
        .execute_to(|info| {
            let name = format!("resource-{}.{}", info.index, media_extension(&info.mime));
            infos.push((name.clone(), info.clone()));
            new_file(&dir.join(name))
        })
        .map_err(liberr)?;
    let mut artifacts = Vec::new();
    let mut files = Vec::new();
    for (name, info) in infos {
        let artifact = digest_file(&dir.join(&name), name, info.length)?;
        files.push(json!({"artifact":artifact,"resource":info}));
        artifacts.push(artifact);
    }
    let case = ConsumerCase::new(photo, target, options, artifacts);
    write_json(&dir.join("consumer-case.json"), &json!(case))?;
    let value = json!({"schema_version":REPORT_SCHEMA_VERSION,"files":files,"conversion":report,"preflight":preflight,
        "consumer_case":"consumer-case.json","target_consumer":"unverified"});
    write_json(&dir.join("report.json"), &value)?;
    Ok(value)
}
fn use_photo(args: &Args, photo: &MotionPhoto<'_>) -> Result<Value> {
    match args.command.as_str() {
        "inspect" => Ok(photo.inspect_json()),
        "validate" => Ok(
            json!({"schema_version":REPORT_SCHEMA_VERSION,"validation":photo.validate().map_err(liberr)?,"media":photo.android_capabilities(),"target_consumer":"unverified"}),
        ),
        "plan" | "convert" | "bundle-convert" => convert(args, photo),
        "extract" => {
            photo.validate().map_err(liberr)?;
            let dir = args.output()?;
            fs::create_dir(&dir).map_err(ioerr)?;
            let mut files = Vec::new();
            for r in photo.resources() {
                let name = format!("resource-{}.{}", r.id.0, media_extension(&r.mime));
                let count = photo
                    .extract(r, new_file(&dir.join(&name)).map_err(ioerr)?)
                    .map_err(liberr)?;
                files.push(
                    json!({"resource":r,"artifact":digest_file(&dir.join(&name),name,count)?}),
                );
            }
            let value = json!({"schema_version":REPORT_SCHEMA_VERSION,"files":files});
            write_json(&dir.join("resources.json"), &value)?;
            Ok(value)
        }
        "bundle-pack" => {
            let bundle = ResourceBundle::capture(photo, None).map_err(liberr)?;
            let dir = args.output()?;
            fs::create_dir(&dir).map_err(ioerr)?;
            for (name, bytes) in bundle.files() {
                new_file(&dir.join(name))
                    .map_err(ioerr)?
                    .write_all(bytes)
                    .map_err(ioerr)?;
            }
            write_json(&dir.join("manifest.json"), &json!(bundle.manifest()))?;
            Ok(
                json!({"schema_version":REPORT_SCHEMA_VERSION,"manifest":"manifest.json","sources":bundle.manifest().sources}),
            )
        }
        _ => Err(argerr(format!("unknown command {}", args.command))),
    }
}
fn run(args: Args) -> Result<Value> {
    if matches!(args.command.as_str(), "index" | "extract-range") {
        if args.get("--movie").is_some() {
            return Err(argerr("range index accepts one standard Motion Photo file"));
        }
        let mut reader =
            RangeReader::new(File::open(&args.input).map_err(ioerr)?).map_err(liberr)?;
        let mut limits = IndexOptions::default();
        if let Some(value) = args.get("--max-input-bytes") {
            limits.max_file_bytes = value.parse().map_err(|_| argerr("invalid byte budget"))?;
        }
        let index = MotionPhotoIndex::read(&mut reader, limits).map_err(liberr)?;
        if args.command == "extract-range" {
            let dir = args.output()?;
            fs::create_dir(&dir).map_err(ioerr)?;
            let name = format!("motion.{}", media_extension(&index.movie_mime));
            index
                .extract_movie(&mut reader, new_file(&dir.join(name)).map_err(ioerr)?)
                .map_err(liberr)?;
        }
        return Ok(json!({"schema_version":REPORT_SCHEMA_VERSION,"index":index}));
    }
    if args.command == "case-check" {
        let bytes = read_bounded(&args.input, 4 * 1024 * 1024)?;
        let case: ConsumerCase =
            serde_json::from_slice(&bytes).map_err(|e| error("invalid_contract", e))?;
        let review = case.review().map_err(liberr)?;
        let root = args.input.parent().unwrap_or(Path::new("."));
        for expected in case.outputs.iter().chain(&case.evidence) {
            let path = root.join(&expected.name);
            if fs::symlink_metadata(&path)
                .map_err(ioerr)?
                .file_type()
                .is_symlink()
            {
                return Err(error(
                    "invalid_contract",
                    "case artifact symlink is not accepted",
                ));
            }
            let observed = digest_file(&path, expected.name.clone(), expected.length)?;
            if observed != *expected {
                return Err(error("artifact_mismatch", &expected.name));
            }
        }
        return Ok(
            json!({"schema_version":REPORT_SCHEMA_VERSION,"review":review,
            "output_and_evidence_hashes_match":true,"source_hashes_reverified":false,"target_consumer":"unverified"}),
        );
    }
    let options = args.parse_options()?;
    if args.command.starts_with("bundle-") && args.command != "bundle-pack" {
        let bundle = load_bundle(&args.input)?;
        if args.command == "bundle-inspect" {
            return Ok(json!(bundle.manifest()));
        }
        if args.command == "bundle-restore" {
            let dir = args.output()?;
            fs::create_dir(&dir).map_err(ioerr)?;
            for source in &bundle.manifest().sources {
                let bytes = bundle
                    .files()
                    .find(|(name, _)| *name == source.name)
                    .ok_or_else(|| error("invalid_resource", "missing source"))?
                    .1;
                new_file(&dir.join(&source.name))
                    .map_err(ioerr)?
                    .write_all(bytes)
                    .map_err(ioerr)?;
            }
            return Ok(
                json!({"schema_version":REPORT_SCHEMA_VERSION,"restored":bundle.manifest().sources}),
            );
        }
        return use_photo(
            &args,
            &bundle
                .parse(ParseOptions {
                    mode: ParseMode::Forensic,
                    ..options
                })
                .map_err(liberr)?,
        );
    }
    let still = read_bounded(&args.input, options.max_input_bytes as u64)?;
    let movie = args
        .get("--movie")
        .map(|p| read_bounded(Path::new(p), (options.max_input_bytes - still.len()) as u64))
        .transpose()?;
    let input = if let Some(movie) = &movie {
        if args.get("--parts").is_some() {
            let time = args
                .get("--time")
                .map(|s| {
                    let (v, t) = s
                        .split_once('/')
                        .ok_or_else(|| argerr("time must be VALUE/SCALE"))?;
                    MediaTime::new(
                        v.parse().map_err(|_| argerr("invalid time value"))?,
                        t.parse().map_err(|_| argerr("invalid timescale"))?,
                    )
                    .ok_or_else(|| argerr("invalid timestamp"))
                })
                .transpose()?;
            Input::Parts {
                still: &still,
                movie,
                presentation: time,
            }
        } else {
            Input::ApplePair {
                still: &still,
                movie,
            }
        }
    } else {
        Input::SingleFile(&still)
    };
    use_photo(&args, &MotionPhoto::parse(input, options).map_err(liberr)?)
}
fn main() {
    if std::env::args()
        .nth(1)
        .is_some_and(|a| a == "--help" || a == "-h")
    {
        println!("{HELP}");
        return;
    }
    if std::env::args().nth(1).is_some_and(|a| a == "--version") {
        println!("liblivephoto {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    match Args::parse().and_then(run) {
        Ok(value) => println!("{}", serde_json::to_string_pretty(&value).unwrap()),
        Err(value) => {
            eprintln!("{}", serde_json::to_string_pretty(&value).unwrap());
            std::process::exit(2);
        }
    }
}
