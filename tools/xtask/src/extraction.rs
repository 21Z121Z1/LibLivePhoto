use crate::cli::{Args, Usage};
use crate::sha256;
use crate::support::{
    argv, canonical, claim_directory, claim_with, command, copy_self, ensure, executable,
    exit_status, git_text, json_array, json_str, logged_status, read_json, timed_output,
    write_json, Result, Temp,
};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const OWNER: &str = ".llp-verification-owner";
const SCRATCH_PREFIX: &str = "llp-verify-";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Launch,
    Doctor,
    Drive,
    Cleanup,
    Run,
}

impl Mode {
    fn claims(self) -> bool {
        matches!(self, Self::Launch | Self::Run)
    }
}

pub fn run(root: &Path, args: &Args) -> Result<()> {
    let evidence = || {
        args.path("--evidence")
            .ok_or_else(|| Usage("--evidence is required".into()))
    };
    let source = || -> Result<PathBuf> {
        Ok(canonical(
            args.path("--source").unwrap_or_else(|| root.to_owned()),
        )?)
    };
    let mode = args.positionals[0].as_str();
    let allowed: &[&str] = match mode {
        "launch" | "doctor" | "drive" | "cleanup" | "run" => &["--evidence"],
        "replay-budget" => &["--evidence", "--source"],
        "replay-history" => &["--evidence", "--source", "--case"],
        "test-ownership" => &[],
        "registry" => &["--version", "--manifest", "--receipt"],
        _ => return Err(Usage(format!("unknown verify-extraction mode {mode:?}")).into()),
    };
    args.only(allowed)?;
    let mode = match mode {
        "launch" => Mode::Launch,
        "doctor" => Mode::Doctor,
        "drive" => Mode::Drive,
        "cleanup" => Mode::Cleanup,
        "run" => Mode::Run,
        "replay-budget" => return crate::replay::scaled(root, &source()?, &evidence()?),
        "replay-history" => {
            return crate::history::run(&source()?, &evidence()?, args.many("--case"))
        }
        "test-ownership" => return ownership(root),
        "registry" => {
            return crate::registry::run(
                root,
                args.required("--version")?,
                Path::new(args.required("--manifest")?),
                Path::new(args.required("--receipt")?),
            )
        }
        _ => unreachable!("validated extraction mode"),
    };
    session(root, &evidence()?, mode, claim_directory)
}

fn head(root: &Path) -> Result<String> {
    git_text(root, &["rev-parse", "HEAD"])
}

fn receipt(evidence: &Path) -> PathBuf {
    evidence.join("receipt.json")
}

fn save(evidence: &Path, state: &Value) -> Result<()> {
    write_json(&receipt(evidence), state)
}

fn command_record(
    evidence: &Path,
    state: &mut Value,
    name: &str,
    command: &mut Command,
) -> Result<String> {
    let log = evidence.join(format!("{name}.log"));
    command.env(
        "CARGO_TARGET_DIR",
        Path::new(json_str(state, "scratch")?).join("target"),
    );
    let args = argv(command);
    let code = {
        let mut stream = File::options().write(true).create_new(true).open(&log)?;
        serde_json::to_writer(&mut stream, &args)?;
        stream.write_all(b"\n")?;
        exit_status(logged_status(command, &stream, 900)?)?
    };
    state["commands"]
        .as_array_mut()
        .ok_or("expected commands array in driver receipt")?
        .push(json!({
            "name": name, "args": args, "exit_code": code, "log": log,
            "sha256": sha256::file(&log)?,
        }));
    save(evidence, state)?;
    ensure(
        code == 0,
        format!("{name} exited {code}; see {}", log.display()),
    )?;
    Ok(fs::read_to_string(log)?)
}

fn start(root: &Path, evidence: &Path) -> Result<Value> {
    let head = head(root)?;
    let scratch = Temp::new(SCRATCH_PREFIX)?;
    fs::write(
        scratch.path().join(OWNER),
        evidence.to_string_lossy().as_bytes(),
    )?;
    let state = json!({
        "head": head, "scratch": scratch.path(), "commands": [],
        "driver_sha256": sha256::bytes(include_bytes!("extraction.rs")), "verdict": "STARTED",
    });
    save(evidence, &state)?;
    scratch.keep();
    Ok(state)
}

fn launch(root: &Path, evidence: &Path, state: &mut Value) -> Result<()> {
    command_record(
        evidence,
        state,
        "launch",
        &mut command(
            root,
            "cargo",
            &[
                "build",
                "--locked",
                "-p",
                "liblivephoto-cli",
                "--bin",
                "llp",
            ],
        ),
    )?;
    let binary = Path::new(json_str(state, "scratch")?)
        .join("target/debug")
        .join(executable("llp"));
    state["binary"] = json!(binary);
    state["binary_sha256"] = json!(sha256::file(&binary)?);
    state["launched"] = json!(true);
    save(evidence, state)
}

fn doctor(root: &Path, evidence: &Path, state: &mut Value) -> Result<()> {
    let binary = PathBuf::from(json_str(state, "binary")?);
    ensure(
        state["head"] == head(root)? && state["binary_sha256"] == sha256::file(&binary)?,
        "build identity changed; launch a new verification directory",
    )?;
    let output = command_record(
        evidence,
        state,
        "doctor",
        &mut command(root, binary, &["--version"]),
    )?;
    ensure(
        output.contains("LLP1"),
        "CLI did not report the LLP1 protocol",
    )?;
    state["doctor"] = json!(true);
    save(evidence, state)
}

fn replay_logs(evidence: &Path, name: &str) -> Result<()> {
    let state = read_json(&receipt(evidence))?;
    ensure(
        state["verdict"] == "PASS",
        format!("{name} replay did not pass"),
    )?;
    let records = if name == "history" { "cases" } else { "runs" };
    for record in json_array(&state, records)? {
        for run in json_array(record, "runs")? {
            let log = Path::new(json_str(run, "log")?);
            ensure(
                sha256::file(log)? == json_str(run, "log_sha256")?,
                format!("{name} replay log hash differs"),
            )?;
        }
    }
    Ok(())
}

fn drive(root: &Path, evidence: &Path, state: &mut Value) -> Result<()> {
    ensure(
        state["doctor"] == true && state["head"] == head(root)?,
        "run doctor on the current committed head before drive",
    )?;
    let launcher = Temp::new("llp-verify-launcher-")?;
    let xtask = copy_self(launcher.path())?;
    command_record(
        evidence,
        state,
        "session-ownership",
        &mut command(root, &xtask, &["verify-extraction", "test-ownership"]),
    )?;
    for (name, args) in [
        (
            "library",
            &[
                "test",
                "--locked",
                "-p",
                "liblivephoto",
                "--test",
                "core_contract",
                "--test",
                "video_metadata",
                "--test",
                "agtm_complete",
            ][..],
        ),
        (
            "bridge",
            &["test", "--locked", "-p", "liblivephoto-bridge", "--lib"],
        ),
        (
            "interface-cli",
            &[
                "test",
                "--locked",
                "-p",
                "liblivephoto-interface",
                "-p",
                "liblivephoto-cli",
                "--all-targets",
            ],
        ),
    ] {
        command_record(evidence, state, name, &mut command(root, "cargo", args))?;
    }
    for (name, mode) in [
        ("extraction", "replay-budget"),
        ("history", "replay-history"),
    ] {
        let output = evidence.join(name);
        command_record(
            evidence,
            state,
            name,
            command(root, &xtask, &["verify-extraction", mode, "--evidence"]).arg(&output),
        )?;
        replay_logs(&output, name)?;
    }
    state["driven"] = json!(true);
    state["verdict"] = json!("PASS");
    save(evidence, state)
}

fn cleanup(evidence: &Path, state: &mut Value) -> Result<()> {
    let scratch = Path::new(json_str(state, "scratch")?);
    match fs::symlink_metadata(scratch) {
        Ok(metadata) => {
            ensure(
                metadata.is_dir()
                    && scratch.parent() == Some(canonical(std::env::temp_dir())?.as_path())
                    && scratch
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with(SCRATCH_PREFIX))
                    && fs::read(scratch.join(OWNER))? == evidence.to_string_lossy().as_bytes(),
                "cleanup refused an unowned scratch directory",
            )?;
            fs::remove_dir_all(scratch)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    state["scratch_removed"] = json!(true);
    save(evidence, state)
}

fn session(
    root: &Path,
    evidence: &Path,
    mode: Mode,
    claim: impl FnOnce(&Path) -> Result<PathBuf>,
) -> Result<()> {
    // Refusal exits before reading, saving or cleaning another session's receipt.
    let (evidence, mut state) = if mode.claims() {
        let evidence = claim(evidence)?;
        let state = start(root, &evidence)?;
        (evidence, state)
    } else {
        let evidence = canonical(evidence)?;
        let state = read_json(&receipt(&evidence))?;
        (evidence, state)
    };
    let result: Result<()> = (|| {
        if mode.claims() {
            launch(root, &evidence, &mut state)?;
        }
        if matches!(mode, Mode::Doctor | Mode::Run) {
            doctor(root, &evidence, &mut state)?;
        }
        if matches!(mode, Mode::Drive | Mode::Run) {
            drive(root, &evidence, &mut state)?;
        }
        if mode == Mode::Cleanup {
            cleanup(&evidence, &mut state)?;
        }
        Ok(())
    })();
    if let Err(error) = &result {
        state["verdict"] = json!("FAIL");
        state["error"] = json!(error.to_string());
        // Attempt cleanup even when the diagnostic receipt cannot be updated.
        let recorded = save(&evidence, &state);
        cleanup(&evidence, &mut state)?;
        recorded?;
    } else if mode == Mode::Run {
        cleanup(&evidence, &mut state)?;
    }
    result?;
    println!("{}", receipt(&evidence).display());
    Ok(())
}

fn check_refusal(root: &Path, mode: Mode, interleaved: bool) -> Result<()> {
    let scratch = Temp::new(SCRATCH_PREFIX)?;
    let parent = Temp::new("llp-ownership-")?;
    let evidence = parent.path().join("existing");
    let marker = scratch.path().join(OWNER);
    let sentinel = scratch.path().join("active-session");
    let marker_text = evidence.to_string_lossy();
    let sentinel_bytes = b"preserve this active verification session\n";
    fs::write(&marker, marker_text.as_bytes())?;
    fs::write(&sentinel, sentinel_bytes)?;
    let original = json!({"scratch": scratch.path(), "commands": [], "verdict": "STARTED"});
    let receipt_path = receipt(&evidence);
    let receipt_bytes = format!("{original}\n");
    let populate = |path: &Path| -> std::io::Result<()> {
        fs::create_dir(path)?;
        fs::write(&receipt_path, &receipt_bytes)
    };
    let name = if mode == Mode::Launch {
        "launch"
    } else {
        "run"
    };
    let code = if interleaved {
        let result = session(root, &evidence, mode, |path| {
            claim_with(path, |leaf| {
                populate(leaf)?;
                fs::create_dir(leaf)
            })
        });
        match result {
            Err(error) if error.downcast_ref::<Usage>().is_some() => 2,
            Err(error) => return Err(error),
            Ok(()) => 0,
        }
    } else {
        populate(&evidence)?;
        exit_status(
            timed_output(
                command(
                    root,
                    copy_self(parent.path())?,
                    &["verify-extraction", name, "--evidence"],
                )
                .arg(&evidence),
                30,
            )?
            .status,
        )?
    };
    let unchanged = fs::read(&marker)? == marker_text.as_bytes()
        && fs::read(&sentinel)? == sentinel_bytes
        && fs::read(&receipt_path)? == receipt_bytes.as_bytes();
    println!(
        "{}",
        json!({
            "mode": name, "claim_before_mkdir": interleaved, "exit_code": code,
            "existing_session_unchanged": unchanged, "receipt_sha256": sha256::file(&receipt_path)?,
        })
    );
    ensure(
        code == 2 && unchanged,
        "refusing an existing evidence directory must preserve its session",
    )
}

fn ownership(root: &Path) -> Result<()> {
    for interleaved in [false, true] {
        for mode in [Mode::Launch, Mode::Run] {
            check_refusal(root, mode, interleaved)?;
        }
    }
    let scratch = Temp::new("llp-build-failure-")?;
    let evidence = scratch.path().join("new-evidence");
    let output = timed_output(
        command(
            root,
            copy_self(scratch.path())?,
            &["verify-extraction", "launch", "--evidence"],
        )
        .arg(&evidence)
        .env("RUSTC", scratch.path().join("missing-rustc")),
        30,
    )?;
    let state = read_json(&receipt(&evidence))?;
    ensure(
        !output.status.success()
            && state["verdict"] == "FAIL"
            && state["commands"][0]["name"] == "launch"
            && state["commands"][0]["exit_code"] != 0
            && state["scratch_removed"] == true
            && !Path::new(json_str(&state, "scratch")?).exists(),
        "forced build failure did not clean up its own scratch",
    )?;
    println!(
        "{}",
        json!({"mode":"launch","forced_build_failure":true,"own_scratch_removed":true})
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_schema_and_owned_cleanup() -> Result<()> {
        let evidence = Temp::new("llp-schema-")?;
        let mut state = start(&crate::support::root()?, evidence.path())?;
        let scratch = PathBuf::from(json_str(&state, "scratch")?);
        let mut keys: Vec<_> = state
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["commands", "driver_sha256", "head", "scratch", "verdict"]
        );
        assert_eq!(read_json(&receipt(evidence.path()))?, state);
        fs::write(scratch.join(OWNER), "another evidence path")?;
        assert!(cleanup(evidence.path(), &mut state).is_err());
        assert!(scratch.is_dir());
        fs::write(
            scratch.join(OWNER),
            evidence.path().to_string_lossy().as_bytes(),
        )?;
        cleanup(evidence.path(), &mut state)?;
        assert_eq!(state["scratch_removed"], true);
        assert!(!scratch.exists());
        Ok(())
    }

    #[test]
    fn refuses_a_session_claimed_immediately_before_mkdir() -> Result<()> {
        let root = crate::support::root()?;
        for mode in [Mode::Launch, Mode::Run] {
            check_refusal(&root, mode, true)?;
        }
        Ok(())
    }
}
