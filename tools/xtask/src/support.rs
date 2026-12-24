use serde_json::Value;
use std::ffi::{OsStr, OsString};
use std::fmt::Display;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn ensure(ok: bool, message: impl Display) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(message.to_string().into())
    }
}

pub fn root() -> Result<PathBuf> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    Ok(canonical(manifest.join("../.."))?)
}

pub fn canonical(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let path = fs::canonicalize(path)?;
    // Git, Java and native C consumers expect a conventional Windows path.
    #[cfg(windows)]
    if let Some(path) = path.to_str() {
        if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            return Ok(PathBuf::from(format!(r"\\{unc}")));
        }
        if let Some(drive) = path.strip_prefix(r"\\?\") {
            return Ok(PathBuf::from(drive));
        }
    }
    Ok(path)
}

pub struct Temp(PathBuf);

impl Temp {
    pub fn new(prefix: &str) -> Result<Self> {
        Self::in_dir(&canonical(std::env::temp_dir())?, prefix)
    }

    pub fn in_dir(parent: &Path, prefix: &str) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        loop {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(
                "{prefix}{}-{time:x}-{sequence}",
                std::process::id()
            ));
            #[cfg(unix)]
            let created = {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(&path)
            };
            #[cfg(not(unix))]
            let created = fs::create_dir(&path);
            match created {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn keep(mut self) -> PathBuf {
        std::mem::take(&mut self.0)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

pub fn executable(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// Pin the executable used by child verification commands in private scratch.
/// A concurrent Cargo build can replace the target file while it is running.
pub fn copy_self(directory: &Path) -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    let source = {
        let running = Path::new("/proc/self/exe");
        if running.is_file() {
            running.to_owned()
        } else {
            std::env::current_exe()?
        }
    };
    #[cfg(not(target_os = "linux"))]
    let source = std::env::current_exe()?;
    let child = directory.join(executable("xtask"));
    fs::copy(source, &child)?;
    Ok(child)
}

pub fn command(dir: &Path, program: impl AsRef<OsStr>, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.current_dir(dir).args(args);
    command
}

pub fn argv(command: &Command) -> Vec<String> {
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|value| value.to_string_lossy().into_owned())
        .collect()
}

pub fn checked(command: &mut Command) -> Result<()> {
    let status = command.status()?;
    ensure(
        status.success(),
        format!("{} exited {status}", argv(command).join(" ")),
    )
}

/// Resolve Cargo's effective target directory (honors `CARGO_TARGET_DIR` and Cargo config).
pub fn cargo_target_dir(root: &Path) -> Result<PathBuf> {
    let output = output(&mut command(
        root,
        "cargo",
        &["metadata", "--locked", "--no-deps", "--format-version", "1"],
    ))?;
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let directory = metadata["target_directory"]
        .as_str()
        .ok_or("cargo metadata response is missing target_directory")?;
    Ok(PathBuf::from(directory))
}

pub fn output(command: &mut Command) -> Result<Output> {
    let output = command.output()?;
    check_output(command, &output)?;
    Ok(output)
}

pub fn check_output(command: &Command, output: &Output) -> Result<()> {
    ensure(
        output.status.success(),
        format!(
            "{} exited {}\n{}",
            argv(command).join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ),
    )
}

pub fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    Ok(output(&mut command(dir, "git", args))?.stdout)
}

pub fn git_text(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(git(dir, args)?)?.trim().to_owned())
}

pub fn list_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    if dir.is_dir() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                paths.extend(list_files(&entry.path())?);
            } else if entry.path().is_file() {
                paths.push(entry.path());
            }
        }
    }
    paths.sort();
    Ok(paths)
}

pub fn read_json(path: &Path) -> Result<Value> {
    serde_json::from_slice(&fs::read(path)?)
        .map_err(|error| format!("{}: {error}", path.display()).into())
}

pub fn write_json(path: &Path, value: &Value) -> Result<()> {
    let mut file = File::create(path)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.write_all(b"\n")?;
    Ok(())
}

pub fn json_str<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .ok_or_else(|| format!("expected JSON string {field}").into())
}

pub fn json_array<'a>(value: &'a Value, field: &str) -> Result<&'a [Value]> {
    value[field]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("expected JSON array {field}").into())
}

pub fn timed_status(command: &mut Command, seconds: u64) -> Result<ExitStatus> {
    let mut child = command.spawn()?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait()?;
            return Err(format!("{} timed out after {seconds}s", argv(command).join(" ")).into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn timed_output(command: &mut Command, seconds: u64) -> Result<Output> {
    let scratch = Temp::new("llp-output-")?;
    let stdout = scratch.path().join("stdout");
    let stderr = scratch.path().join("stderr");
    let status = timed_status(
        command
            .stdin(Stdio::null())
            .stdout(File::create(&stdout)?)
            .stderr(File::create(&stderr)?),
        seconds,
    );
    // Release Command's copies of the file handles before deleting scratch.
    command.stdout(Stdio::inherit()).stderr(Stdio::inherit());
    Ok(Output {
        status: status?,
        stdout: fs::read(stdout)?,
        stderr: fs::read(stderr)?,
    })
}

pub fn which(programs: &[&str]) -> Option<PathBuf> {
    let path: OsString = std::env::var_os("PATH")?;
    programs.iter().find_map(|program| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(executable(program)))
            .find(|path| path.is_file())
    })
}

pub fn claim_directory(path: &Path) -> Result<PathBuf> {
    claim_with(path, |leaf| fs::create_dir(leaf))
}

pub fn claim_with(path: &Path, create: impl FnOnce(&Path) -> io::Result<()>) -> Result<PathBuf> {
    let absolute = std::env::current_dir()?.join(path);
    let parent = absolute.parent().ok_or_else(|| exists_error(&absolute))?;
    fs::create_dir_all(parent)?;
    match create(&absolute) {
        Ok(()) => Ok(canonical(absolute)?),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            Err(exists_error(&absolute).into())
        }
        Err(error) => Err(error.into()),
    }
}

fn exists_error(path: &Path) -> crate::cli::Usage {
    crate::cli::Usage(format!(
        "evidence directory already exists; choose a new directory: {}",
        path.display()
    ))
}

pub fn logged_status(command: &mut Command, file: &File, seconds: u64) -> Result<ExitStatus> {
    let result = timed_status(
        command
            .stdin(Stdio::null())
            .stdout(file.try_clone()?)
            .stderr(file.try_clone()?),
        seconds,
    );
    command.stdout(Stdio::inherit()).stderr(Stdio::inherit());
    result
}

pub fn exit_status(status: ExitStatus) -> Result<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return Ok(-signal);
        }
    }
    status
        .code()
        .ok_or_else(|| "missing process exit status".into())
}
