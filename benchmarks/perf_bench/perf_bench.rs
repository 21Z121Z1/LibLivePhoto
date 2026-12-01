#[path = "../../crates/liblivephoto/tests/common/mod.rs"]
mod common;
#[path = "../../crates/liblivephoto/tests/vendor_conformance/digest.rs"]
mod digest;
mod synthetic;

use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Display;
use std::fs::{self, File};
use std::hint::black_box;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use liblivephoto::{
    experimental_oplus::{write_oplus_jpeg, OplusJpegOptions},
    probe_path, probe_reader,
    remux::{optimize, OptimizeOptions},
    Input, MotionPhoto, ParseOptions, ProbeOptions, ProbeResult, TargetProfile, UnmappedPolicy,
    WritePolicy,
};
use serde_json::Value;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const MIB: f64 = 1024.0 * 1024.0;
const HEADER: &str = "workload\toperation\tinput_bytes\tsample_sha256\tstatus\tmedian_ns\tp95_ns\trel_mad\trel_iqr\tmib_per_s\tallocated_bytes\talloc_count\talloc_amplification\tread\tseek\tbytes_read\toutput_sha256\tsample_ns";

struct CountingAllocator {
    active: AtomicBool,
    bytes: AtomicU64,
    count: AtomicU64,
}

impl CountingAllocator {
    fn account(&self, ptr: *mut u8, size: usize) {
        if self.active.load(Relaxed) && !ptr.is_null() {
            self.count.fetch_add(1, Relaxed);
            self.bytes.fetch_add(size as u64, Relaxed);
        }
    }

    fn measure<T>(&self, invoke: impl FnOnce() -> T) -> (T, u64, u64) {
        self.bytes.store(0, Relaxed);
        self.count.store(0, Relaxed);
        self.active.store(true, Relaxed);
        let result = invoke();
        self.active.store(false, Relaxed);
        (result, self.bytes.load(Relaxed), self.count.load(Relaxed))
    }
}

// SAFETY: Every pointer, layout and size is forwarded unchanged to System. The
// counters only inspect the returned pointer for null and never allocate.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        self.account(ptr, layout.size());
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        self.account(ptr, layout.size());
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let ptr = unsafe { System.realloc(ptr, layout, size) };
        self.account(ptr, size);
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
}

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator {
    active: AtomicBool::new(false),
    bytes: AtomicU64::new(0),
    count: AtomicU64::new(0),
};

#[derive(Default, Clone, Copy)]
struct IoCalls {
    read: u64,
    seek: u64,
}

struct CountingReader<R> {
    inner: R,
    calls: IoCalls,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.calls.read += 1;
        self.inner.read(buffer)
    }
}

impl<R: Seek> Seek for CountingReader<R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.calls.seek += 1;
        self.inner.seek(position)
    }
}

struct Options {
    case: Option<String>,
    operation: Option<String>,
    synthetic_only: bool,
    warmups: usize,
    runs: usize,
    profile: Option<usize>,
}

impl Options {
    fn parse() -> Result<Option<Self>> {
        let mut options = Self {
            case: None,
            operation: None,
            synthetic_only: false,
            warmups: 3,
            runs: 21,
            profile: None,
        };
        let mut args = std::env::args().skip(1);
        while let Some(flag) = args.next() {
            let mut value = || {
                args.next()
                    .ok_or_else(|| format!("missing value for {flag}"))
            };
            match flag.as_str() {
                "--case" => options.case = Some(value()?),
                "--operation" => options.operation = Some(value()?),
                "--synthetic-only" => options.synthetic_only = true,
                "--warmups" => options.warmups = value()?.parse()?,
                "--runs" => options.runs = value()?.parse()?,
                "--profile" => options.profile = Some(value()?.parse()?),
                "--help" | "-h" => {
                    println!("perf_bench [--case ID] [--operation NAME] [--synthetic-only] [--warmups N] [--runs N]");
                    println!("Use --case ID --operation NAME --profile N for N invocations without timing or digest work.");
                    return Ok(None);
                }
                _ => return Err(format!("unknown flag {flag}").into()),
            }
        }
        if options.warmups < 3 || options.runs < 15 {
            return Err("need at least 3 warmup runs and 15 timed samples".into());
        }
        if let Some(repetitions) = options.profile {
            if repetitions == 0 || options.case.is_none() || options.operation.is_none() {
                return Err("--profile requires a positive count, --case and --operation".into());
            }
        }
        Ok(Some(options))
    }

    fn includes_case(&self, name: &str) -> bool {
        self.case.as_deref().is_none_or(|wanted| wanted == name)
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("llp-perf-{}-{stamp}", std::process::id()));
        fs::create_dir(&root)?;
        Ok(Self(root))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Sample<'a> {
    id: &'a str,
    data: Vec<u8>,
    input_digest: String,
    path: PathBuf,
}

#[derive(Default)]
struct Observation {
    error: Option<String>,
    digests: Vec<String>,
    io: Option<IoCalls>,
    bytes_read: Option<u64>,
}

impl Observation {
    fn result<T, E: Display>(
        result: &std::result::Result<T, E>,
        observe: impl FnOnce(&T) -> Self,
    ) -> Self {
        match result {
            Ok(value) => observe(value),
            Err(error) => Self {
                error: Some(error.to_string()),
                ..Self::default()
            },
        }
    }

    fn bytes<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> Self {
        Self {
            digests: parts.into_iter().map(digest::sha256_hex).collect(),
            ..Self::default()
        }
    }

    fn probe(probe: &ProbeResult) -> Self {
        Self {
            bytes_read: Some(probe.bytes_read),
            ..Self::default()
        }
    }
}

fn med(sorted: &[f64]) -> f64 {
    let middle = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        f64::midpoint(sorted[middle - 1], sorted[middle])
    } else {
        sorted[middle]
    }
}

fn quantile(sorted: &[f64], percent: usize) -> f64 {
    sorted[(sorted.len() * percent).div_ceil(100) - 1]
}

fn number(value: Option<u64>) -> String {
    value.map_or_else(|| "-".into(), |v| v.to_string())
}

struct Bench {
    options: Options,
    rows: usize,
}

impl Bench {
    fn measure<T>(
        &mut self,
        sample: &Sample<'_>,
        operation: &str,
        input_bytes: usize,
        batch: usize,
        mut run: impl FnMut() -> T,
        describe: impl FnOnce(&T) -> Observation,
    ) {
        if self
            .options
            .operation
            .as_deref()
            .is_some_and(|name| name != operation)
        {
            return;
        }
        self.rows += 1;
        if let Some(repetitions) = self.options.profile {
            for _ in 0..repetitions {
                drop(black_box(run()));
            }
            return;
        }

        for _ in 0..self.options.warmups {
            for _ in 0..batch {
                drop(black_box(run()));
            }
        }
        let mut timings = Vec::with_capacity(self.options.runs);
        for _ in 0..self.options.runs {
            let start = Instant::now();
            for _ in 0..batch {
                drop(black_box(run()));
            }
            timings.push(start.elapsed().as_nanos() as f64 / batch as f64);
        }
        let raw = timings
            .iter()
            .map(|ns| format!("{ns:.2}"))
            .collect::<Vec<_>>()
            .join(",");
        timings.sort_by(f64::total_cmp);
        let median = med(&timings);
        let mut deviations: Vec<_> = timings.iter().map(|ns| (ns - median).abs()).collect();
        deviations.sort_by(f64::total_cmp);
        let p95 = quantile(&timings, 95);
        let mad = med(&deviations) / median;
        let iqr = (quantile(&timings, 75) - quantile(&timings, 25)) / median;
        let (output, allocated, allocations) = ALLOC.measure(|| black_box(run()));
        let mut observation = describe(&output);
        if !operation.starts_with("probe_") {
            observation.io = Some(IoCalls::default());
        }
        let status = observation
            .error
            .as_deref()
            .unwrap_or("ok")
            .replace(['\r', '\n', '\t'], " ");
        let read = number(observation.io.map(|calls| calls.read));
        let seek = number(observation.io.map(|calls| calls.seek));
        let unique = number(observation.bytes_read);
        let digests = if observation.digests.is_empty() {
            "-".into()
        } else {
            observation.digests.join(",")
        };
        let throughput = input_bytes as f64 * 1e9 / (MIB * median);
        let ratio = allocated as f64 / input_bytes as f64;
        println!(
            "{}\t{operation}\t{input_bytes}\t{}\t{status}\t{median:.2}\t{p95:.2}\t{mad:.6}\t{iqr:.6}\t{throughput:.3}\t{allocated}\t{allocations}\t{ratio:.6}\t{read}\t{seek}\t{unique}\t{digests}\t{raw}",
            sample.id, sample.input_digest,
        );
    }

    fn run_sample(&mut self, sample: &Sample<'_>) -> Result<()> {
        let len = sample.data.len();
        let probe_options = ProbeOptions::compatible();
        self.measure(
            sample,
            "probe_path",
            len,
            16,
            || probe_path(black_box(&sample.path), probe_options),
            |result| Observation::result(result, Observation::probe),
        );
        let mut reader = CountingReader {
            inner: File::open(&sample.path)?,
            calls: IoCalls::default(),
        };
        self.measure(
            sample,
            "probe_reader",
            len,
            16,
            || {
                reader.calls = IoCalls::default();
                let result = probe_reader(&mut reader, probe_options);
                (result, reader.calls)
            },
            |(result, calls)| {
                let mut observed = Observation::result(result, Observation::probe);
                observed.io = Some(*calls);
                observed
            },
        );

        let parse = || {
            MotionPhoto::parse(
                Input::SingleFile(black_box(&sample.data)),
                ParseOptions::compatible(),
            )
        };
        self.measure(sample, "parse", len, 1, parse, |result| {
            Observation::result(result, |_| Observation::default())
        });
        let Ok(photo) = parse() else {
            return Ok(());
        };

        self.measure(
            sample,
            "strip_to_still",
            len,
            1,
            || photo.strip_to_still(),
            |result| Observation::result(result, |bytes| Observation::bytes([bytes.as_slice()])),
        );
        self.measure(
            sample,
            "demux",
            len,
            1,
            || photo.demux(),
            |result| {
                Observation::result(result, |parts| {
                    Observation::bytes(
                        std::iter::once(parts.still.as_slice()).chain(parts.video.as_deref()),
                    )
                })
            },
        );

        let movie = photo.motion_video_bytes()?;
        if photo.still().mime == "image/jpeg" {
            let plan = photo.plan(
                TargetProfile::AndroidJpeg,
                WritePolicy {
                    unmapped: UnmappedPolicy::PreserveSidecars,
                    ..WritePolicy::default()
                },
            );
            self.measure(
                sample,
                "build_google_jpeg",
                len,
                1,
                || plan.execute(),
                |result| {
                    Observation::result(result, |asset| {
                        Observation::bytes(asset.files.iter().map(|f| f.bytes.as_slice()))
                    })
                },
            );
            let options = OplusJpegOptions::default();
            self.measure(
                sample,
                "build_oplus_jpeg",
                len,
                1,
                || write_oplus_jpeg(&photo, &options, UnmappedPolicy::PreserveSidecars),
                |result| {
                    Observation::result(result, |asset| {
                        Observation::bytes(asset.files.iter().map(|f| f.bytes.as_slice()))
                    })
                },
            );
        }

        self.measure(
            sample,
            "remux",
            movie.len(),
            1,
            || optimize(black_box(movie), OptimizeOptions::default()),
            |result| {
                Observation::result(result, |movie| {
                    Observation::bytes(
                        std::iter::once(movie.bytes.as_slice()).chain(
                            movie
                                .sidecars
                                .iter()
                                .map(|sidecar| sidecar.bytes.as_slice()),
                        ),
                    )
                })
            },
        );
        Ok(())
    }
}

fn sample_path(root: &Path, value: &Value) -> Result<PathBuf> {
    let relative = Path::new(value.as_str().ok_or("missing relativePath")?);
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(format!("invalid fixture path {}", relative.display()).into());
    }
    Ok(root.join(relative))
}

fn main() -> Result<()> {
    let Some(options) = Options::parse()? else {
        return Ok(());
    };
    let mut bench = Bench { options, rows: 0 };
    let scratch = Scratch::new()?;
    let profiling = bench.options.profile.is_some();
    if !profiling {
        println!("{HEADER}");
    }
    for id in ["S1", "S2", "S3", "S4"] {
        if !bench.options.includes_case(id) {
            continue;
        }
        let data = synthetic::motion_sample(id);
        let path = scratch.0.join(id);
        fs::write(&path, &data)?;
        let input_digest = if profiling {
            String::new()
        } else {
            digest::sha256_hex(&data)
        };
        bench.run_sample(&Sample {
            id,
            data,
            input_digest,
            path,
        })?;
    }
    let real_requested = bench
        .options
        .case
        .as_deref()
        .is_none_or(|id| id.starts_with("R_"));
    if !bench.options.synthetic_only && real_requested {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/real-samples");
        let manifest: Value = serde_json::from_slice(&fs::read(root.join("manifest.json"))?)?;
        if manifest["schemaVersion"] != 1 {
            return Err("unsupported real sample manifest schema".into());
        }
        for fixture in manifest["samples"].as_array().ok_or("missing samples")? {
            let Some(id) = fixture["benchmark"].as_str() else {
                continue;
            };
            if !bench.options.includes_case(id) {
                continue;
            }
            let path = sample_path(&root, &fixture["relativePath"])?;
            let data = fs::read(&path).map_err(|error| {
                format!(
                    "{}: {error}. Populate the corpus using scripts/import_real_vendor_samples.py",
                    path.display()
                )
            })?;
            let input_digest = if profiling {
                String::new()
            } else {
                digest::sha256_hex(&data)
            };
            if fixture["bytes"].as_u64() != Some(data.len() as u64)
                || (!profiling && fixture["sha256"].as_str() != Some(&input_digest))
            {
                return Err(
                    format!("{} does not match the fixture manifest", path.display()).into(),
                );
            }
            bench.run_sample(&Sample {
                id,
                data,
                input_digest,
                path,
            })?;
        }
    }
    if bench.rows == 0 {
        return Err("no workload and operation match the selection".into());
    }
    Ok(())
}
