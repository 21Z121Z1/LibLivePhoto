use crate::sha256;
use crate::support::{
    argv, claim_directory, command, ensure, exit_status, git, git_text, logged_status, write_json,
    Result, Temp,
};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::path::Path;

const BASELINE: &str = "b1c556314b0939a6370f68fcd8be63089f7b3883";
const INTERFACE: &str = "crates/liblivephoto-interface/src/lib.rs";
const COUNTERS: &str = "pub static REPLAY_LIMIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(8192);
pub static REPLAY_COPIED_BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn replay_limit() -> usize { REPLAY_LIMIT.load(std::sync::atomic::Ordering::SeqCst) }
";
const RECORD_COPY: &str =
    "\nREPLAY_COPIED_BYTES.fetch_add(bytes.len(), std::sync::atomic::Ordering::SeqCst);";

pub fn ensure_commit(source: &Path, commit: &str) -> Result<()> {
    let exists = command(
        source,
        "git",
        &["cat-file", "-e", &format!("{commit}^{{commit}}")],
    )
    .output()?;
    if !exists.status.success() {
        git(source, &["fetch", "--no-tags", "origin", commit])?;
    }
    Ok(())
}

pub fn clone(source: &Path, parent: &Path, name: &str) -> Result<std::path::PathBuf> {
    let repo = parent.join(name);
    let output = command(
        parent,
        "git",
        &[
            "-c",
            "advice.detachedHead=false",
            "clone",
            "-c",
            "core.autocrlf=false",
            "--local",
            "--no-hardlinks",
            "--quiet",
        ],
    )
    .arg(source)
    .arg(&repo)
    .output()?;
    ensure(
        output.status.success(),
        format!(
            "git clone exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ),
    )?;
    Ok(repo)
}

pub fn checkout(repo: &Path, revision: &str) -> Result<()> {
    git(
        repo,
        &[
            "-c",
            "advice.detachedHead=false",
            "checkout",
            "--quiet",
            "--detach",
            revision,
        ],
    )?;
    Ok(())
}

fn instrument(source: &str, baseline: bool) -> Result<String> {
    let (limit, extract) = if baseline {
        (
            "320 * 1024 * 1024",
            "    photo.extract(resource, &mut bytes)?;",
        )
    } else {
        (
            "const MAX_RESPONSE: usize = 320 * 1024 * 1024;",
            "                    self.photo\n                        .extract(resource, &mut bytes)\n                        .map_err(|e| e.to_string())?;",
        )
    };
    let input_anchor = "pub const MAX_INPUT:";
    let budget_test = "total <= MAX_RESPONSE";
    ensure(
        [limit, extract, input_anchor]
            .iter()
            .all(|anchor| source.matches(anchor).count() == 1)
            && (baseline || source.matches(budget_test).count() == 1),
        "extraction replay seam changed; inspect the real materializer",
    )?;
    let mut source = source.replace(limit, if baseline { "replay_limit()" } else { "" });
    if !baseline {
        source = source.replace(budget_test, "total <= replay_limit()");
    }
    Ok(source
        .replacen(input_anchor, &format!("{COUNTERS}{input_anchor}"), 1)
        .replace(extract, &format!("{extract}{RECORD_COPY}")))
}

fn proof(source: &Path, evidence: &Path, probe: &[u8], runs: &mut Vec<Value>) -> Result<String> {
    let scratch = Temp::new("llp-extraction-replay-")?;
    let baseline = git(source, &["show", &format!("{BASELINE}:{INTERFACE}")])?;
    let candidate = fs::read_to_string(source.join(INTERFACE))?.replace("\r\n", "\n");
    for (variant, original) in [
        ("baseline", std::str::from_utf8(&baseline)?),
        ("candidate", &candidate),
    ] {
        let repo = clone(source, scratch.path(), variant)?;
        let is_baseline = variant == "baseline";
        if is_baseline {
            checkout(&repo, BASELINE)?;
        }
        let modified = instrument(original, is_baseline)?;
        fs::write(repo.join(INTERFACE), &modified)?;
        let examples = repo.join("crates/liblivephoto-interface/examples");
        fs::create_dir_all(&examples)?;
        fs::write(examples.join("extraction_budget.rs"), probe)?;
        let record = json!({
            "variant": variant,
            "source_sha256": sha256::bytes(original.as_bytes()),
            "instrumented_sha256": sha256::bytes(modified.as_bytes()),
            "runs": [],
        });
        fs::write(evidence.join(format!("{variant}-source.rs")), modified)?;
        let output = evidence.join(format!("{variant}-output.json"));
        runs.push(record);
        let run_records = runs.last_mut().expect("inserted variant")["runs"]
            .as_array_mut()
            .expect("runs array");
        for mode in ["compatibility", "proof"] {
            let log = evidence.join(format!("{variant}-{mode}.log"));
            let mut cargo = command(
                &repo,
                "cargo",
                &[
                    "run",
                    "--locked",
                    "--quiet",
                    "-p",
                    "liblivephoto-interface",
                    "--example",
                    "extraction_budget",
                    "--",
                    mode,
                ],
            );
            cargo
                .arg(&output)
                .env("CARGO_TARGET_DIR", scratch.path().join("target"));
            let code = {
                let file = File::create(&log)?;
                exit_status(logged_status(&mut cargo, &file, 300)?)?
            };
            let text = fs::read_to_string(&log)?;
            let assertion = text.contains("panicked at")
                && text.contains("assertion")
                && !text.contains("error[E");
            let expected = if is_baseline && mode == "proof" {
                101
            } else {
                0
            };
            let accepted = code == expected && (expected == 0 || assertion);
            run_records.push(json!({
                "command": argv(&cargo), "exit_code": code, "log": log,
                "log_sha256": sha256::file(&log)?, "assertion": assertion, "accepted": accepted,
            }));
            ensure(
                accepted,
                format!(
                    "{variant} {mode} failed its exit/assertion contract; see {}",
                    log.display()
                ),
            )?;
        }
    }
    let baseline = fs::read(evidence.join("baseline-output.json"))?;
    let candidate = fs::read(evidence.join("candidate-output.json"))?;
    ensure(
        baseline == candidate,
        "supported output differs from the baseline",
    )?;
    Ok(sha256::bytes(&candidate))
}

pub fn scaled(root: &Path, source: &Path, evidence: &Path) -> Result<()> {
    let evidence = claim_directory(evidence).map_err(|error| error.to_string())?;
    ensure_commit(source, BASELINE)?;
    let probe = fs::read(root.join("scripts/probes/extraction_budget.rs"))?;
    let mut runs = Vec::new();
    let mut receipt = json!({
        "baseline": BASELINE,
        "head": git_text(source, &["rev-parse", "HEAD"])?,
        "driver_sha256": sha256::bytes(include_bytes!("replay.rs")),
        "probe_sha256": sha256::bytes(&probe),
        "seam": "Only the response cap and a counter after actual Vec extraction are changed in scratch interface sources. Planning sink writes are excluded. Production limits and APIs remain unchanged.",
    });
    let result = proof(source, &evidence, &probe, &mut runs);
    receipt["runs"] = json!(runs);
    match &result {
        Ok(hash) => {
            receipt["supported_output_sha256"] = json!(hash);
            receipt["verdict"] = json!("PASS");
        }
        Err(error) => {
            receipt["verdict"] = json!("FAIL");
            receipt["error"] = json!(error.to_string());
        }
    }
    let receipt_path = evidence.join("receipt.json");
    write_json(&receipt_path, &receipt)?;
    println!("{}", receipt_path.display());
    result.map(|_| ())
}
