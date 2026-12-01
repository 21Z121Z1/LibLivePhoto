use crate::replay::{checkout, clone, ensure_commit};
use crate::sha256;
use crate::support::{
    argv, claim_directory, command, ensure, exit_status, git, git_text, logged_status, output,
    write_json, Result, Temp,
};
use serde_json::{json, Map, Value};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

type Test = (
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static str,
);

struct Case {
    id: &'static str,
    parent: &'static str,
    fix: &'static str,
    prerequisite: Option<&'static str>,
    test_paths: &'static [&'static str],
    production_paths: &'static [&'static str],
    tests: &'static [Test],
    fixture_review: &'static str,
}

const CASES: &[Case] = &[
    Case {
        id: "E1",
        parent: "5396a1be5cace7cf179721c6f91f1226ed1bbf64",
        fix: "82abd717963f8c6e78ddce3babf22f49427c8048",
        prerequisite: None,
        test_paths: &["crates/liblivephoto/tests/video_metadata.rs"],
        production_paths: &[
            "crates/liblivephoto/src/metadata_samples.rs",
            "crates/liblivephoto/src/video_metadata.rs",
        ],
        tests: &[
            ("scoring", "liblivephoto", Some("video_metadata"), "scoring_extraction_bounds_total_samples_records_and_copied_payload"),
            ("nodes", "liblivephoto", Some("video_metadata"), "tiny_unknown_descriptors_have_a_count_budget_as_well_as_a_byte_budget"),
        ],
        fixture_review: "4097 two-byte samples; 7 samples with 10000 two-byte descriptors; 17 one-MiB samples. Largest movie payload is 17 MiB. Dense descriptor input is below 40000 bytes.",
    },
    Case {
        id: "E2",
        parent: "82abd717963f8c6e78ddce3babf22f49427c8048",
        fix: "0651b8020a6f4a41a353e9937932b902f1687966",
        prerequisite: None,
        test_paths: &[
            "crates/liblivephoto/tests/agtm_complete.rs",
            "crates/liblivephoto/tests/common/mod.rs",
        ],
        production_paths: &["crates/liblivephoto/src/agtm.rs"],
        tests: &[("agtm", "liblivephoto", Some("agtm_complete"), "overlapping_agtm_samples_have_aggregate_count_payload_and_curve_budgets")],
        fixture_review: "4096 allowed and 4097 rejected two-byte samples; 257 samples of 65536 bytes; 497 maximum-curve samples. Largest movie payload is 16842752 bytes.",
    },
    Case {
        id: "E3",
        parent: "0651b8020a6f4a41a353e9937932b902f1687966",
        fix: "71818fbc4d724dea4e326ac642142a5d60e4fd57",
        prerequisite: Some("cd2159d375d22498c9437b7df87c2546700a9288"),
        test_paths: &["crates/liblivephoto/tests/common/mod.rs"],
        production_paths: &["crates/liblivephoto-bridge/src/lib.rs"],
        tests: &[("bridge", "liblivephoto-bridge", None, "tests::frame_manifest_budget_is_shared_across_video_tracks")],
        fixture_review: "Two tracks reference one 60000-byte mdat. The red path constructs 120000 frame records. The green path constructs 60000 and reports the second track unavailable. No large media file or OOM input is generated.",
    },
];

const MARKER: &[u8] = b"#[cfg(test)]\n";

fn blob(source: &Path, commit: &str, path: &str) -> Result<Vec<u8>> {
    git(source, &["show", &format!("{commit}:{path}")])
}

fn apply_diff(source: &Path, repo: &Path, start: &str, end: &str, paths: &[&str]) -> Result<()> {
    let args = [&["diff", start, end, "--"][..], paths].concat();
    let patch = git(source, &args)?;
    let scratch = Temp::new("llp-history-patch-")?;
    let file = scratch.path().join("transplant.diff");
    fs::write(&file, patch)?;
    output(command(repo, "git", &["apply", "--"]).arg(file))?;
    Ok(())
}

fn split_test(data: &[u8]) -> Result<(&[u8], &[u8])> {
    let at = data
        .windows(MARKER.len())
        .position(|bytes| bytes == MARKER)
        .ok_or("E3 test marker is missing")?;
    Ok(data.split_at(at))
}

fn verify_production(source: &Path, repo: &Path, case: &Case, commit: &str) -> Result<Value> {
    let mut hashes = Map::new();
    for path in case.production_paths {
        let actual = fs::read(repo.join(path))?;
        let expected = blob(source, commit, path)?;
        let (actual, expected) = if case.prerequisite.is_some() {
            (split_test(&actual)?.0, split_test(&expected)?.0)
        } else {
            (actual.as_slice(), expected.as_slice())
        };
        ensure(
            actual == expected,
            format!("{} production differs from {commit} at {path}", case.id),
        )?;
        hashes.insert((*path).into(), json!(sha256::bytes(actual)));
    }
    Ok(json!(hashes))
}

fn assertions(name: &str, stage: &str, code: i32, output: &str) -> bool {
    if stage == "red" {
        code == 101
            && output.contains("running 1 test")
            && output.contains(&format!("test {name} ... FAILED"))
            && output.contains("panicked at")
            && output.contains("assertion")
            && output.contains("test result: FAILED. 0 passed; 1 failed;")
            && !output.contains("error[E")
    } else {
        code == 0
            && output.contains(&format!("test {name} ... ok"))
            && output.contains("test result: ok. 1 passed; 0 failed;")
    }
}

fn run_test(
    repo: &Path,
    target_dir: &Path,
    evidence: &Path,
    case: &Case,
    test: &Test,
    stage: &str,
) -> Result<Value> {
    let (label, package, target, name) = *test;
    let mut cargo = command(repo, "cargo", &["test", "--locked", "-p", package]);
    match target {
        Some(target) => cargo.args(["--test", target]),
        None => cargo.arg("--lib"),
    };
    cargo
        .args([name, "--", "--exact"])
        .env("CARGO_TARGET_DIR", target_dir);
    let path = evidence.join(format!("history-{}-{label}-{stage}.log", case.id));
    let args = argv(&cargo);
    let code = {
        let mut file = File::create(&path)?;
        writeln!(
            file,
            "parent={}\nfix={}\ncwd={}\ncommand={}",
            case.parent,
            case.fix,
            repo.display(),
            args.join(" ")
        )?;
        let code = exit_status(logged_status(&mut cargo, &file, 180)?)?;
        writeln!(file, "\nexit_code={code}")?;
        code
    };
    let log = fs::read_to_string(&path)?;
    let panics = log
        .lines()
        .filter(|line| {
            line.contains("panicked at")
                || line.contains("assertion")
                || line.trim().starts_with("left:")
                || line.trim().starts_with("right:")
        })
        .collect::<Vec<_>>();
    let accepted = assertions(name, stage, code, &log);
    println!(
        "{} {label} {stage}: exit {code}, evidence {}, {}",
        case.id,
        if accepted { "accepted" } else { "rejected" },
        path.display()
    );
    Ok(json!({
        "stage": stage, "name": name, "command": args, "cwd": repo,
        "exit_code": code, "accepted": accepted, "assertion_lines": panics,
        "log": path, "log_sha256": sha256::file(&path)?,
    }))
}

fn replay(source: &Path, scratch: &Path, evidence: &Path, case: &Case) -> Result<Value> {
    let repo = clone(source, scratch, case.id)?;
    checkout(&repo, case.parent)?;
    apply_diff(source, &repo, case.parent, case.fix, case.test_paths)?;
    let mut record = json!({
        "id": case.id, "parent": case.parent, "fix": case.fix,
        "test_paths": case.test_paths, "production_paths": case.production_paths,
        "tests": case.tests, "fixture_review": case.fixture_review, "repo": repo,
    });
    let mut e3_suffix = None;
    if let Some(prerequisite) = case.prerequisite {
        record["prerequisite"] = json!(prerequisite);
        apply_diff(
            source,
            &repo,
            case.fix,
            prerequisite,
            &["Cargo.lock", "crates/liblivephoto-bridge/Cargo.toml"],
        )?;
        let path = case.production_paths[0];
        let parent = blob(source, case.parent, path)?;
        let fixed = blob(source, case.fix, path)?;
        let suffix = split_test(&fixed)?.1;
        fs::write(repo.join(path), [split_test(&parent)?.0, suffix].concat())?;
        let hash = sha256::bytes(suffix);
        record["test_suffix_sha256"] = json!(hash);
        e3_suffix = Some(hash);
    }
    record["red_production_sha256"] = verify_production(source, &repo, case, case.parent)?;
    let mut tests = Map::new();
    for path in case.test_paths {
        tests.insert((*path).into(), json!(sha256::file(&repo.join(path))?));
    }
    let target = scratch
        .parent()
        .ok_or("missing replay scratch parent")?
        .join("target");
    let mut runs = Vec::new();
    for test in case.tests {
        runs.push(run_test(&repo, &target, evidence, case, test, "red")?);
    }
    if runs.iter().any(|run| run["accepted"] != true) {
        record["test_sha256"] = json!(tests);
        record["runs"] = json!(runs);
        record["verdict"] = json!("INVALID_RED");
        return Ok(record);
    }
    if let Some(expected) = e3_suffix {
        let path = case.production_paths[0];
        let actual = fs::read(repo.join(path))?;
        let suffix = split_test(&actual)?.1;
        let fixed = blob(source, case.fix, path)?;
        fs::write(repo.join(path), [split_test(&fixed)?.0, suffix].concat())?;
        ensure(
            sha256::bytes(split_test(&fs::read(repo.join(path))?)?.1) == expected,
            "E3 test suffix changed between red and green",
        )?;
    } else {
        apply_diff(source, &repo, case.parent, case.fix, case.production_paths)?;
    }
    record["green_production_sha256"] = verify_production(source, &repo, case, case.fix)?;
    for (path, expected) in &tests {
        ensure(
            *expected == sha256::file(&repo.join(path))?,
            format!("{} test changed between red and green", case.id),
        )?;
    }
    record["test_sha256"] = json!(tests);
    for test in case.tests {
        runs.push(run_test(&repo, &target, evidence, case, test, "green")?);
    }
    record["final_diff_stat"] = json!(String::from_utf8(git(&repo, &["diff", "--stat"])?)?);
    record["verdict"] = json!(if runs.iter().all(|run| run["accepted"] == true) {
        "PASS"
    } else {
        "FAIL"
    });
    record["runs"] = json!(runs);
    Ok(record)
}

fn version(root: &Path, program: &str) -> Result<String> {
    Ok(
        String::from_utf8(output(&mut command(root, program, &["--version"]))?.stdout)?
            .trim()
            .to_owned(),
    )
}

pub fn run(source: &Path, evidence: &Path, selected: &[String]) -> Result<()> {
    let cases = if selected.is_empty() {
        CASES.iter().collect::<Vec<_>>()
    } else {
        selected
            .iter()
            .map(|id| {
                CASES.iter().find(|case| case.id == id).ok_or_else(|| {
                    crate::cli::Usage(format!(
                        "unknown historical case {id:?}; expected E1, E2 or E3"
                    ))
                })
            })
            .collect::<std::result::Result<Vec<_>, _>>()?
    };
    let evidence = claim_directory(evidence).map_err(|error| error.to_string())?;
    for case in &cases {
        for commit in [Some(case.parent), Some(case.fix), case.prerequisite]
            .into_iter()
            .flatten()
        {
            ensure_commit(source, commit)?;
        }
    }
    let mut receipt = json!({
        "source": source, "source_head": git_text(source, &["rev-parse", "HEAD"])?,
        "cargo": version(source, "cargo")?, "rustc": version(source, "rustc")?,
        "dependency_mode": "locked", "recipe_sha256": sha256::bytes(include_bytes!("history.rs")),
    });
    let mut results = Vec::new();
    let result = (|| -> Result<bool> {
        let scratch = Temp::new("llp-history-replay-")?;
        let repos = scratch.path().join("repos");
        fs::create_dir(&repos)?;
        for case in cases {
            results.push(replay(source, &repos, &evidence, case)?);
        }
        drop(scratch);
        Ok(!repos.try_exists()?)
    })();
    match &result {
        Ok(removed) => {
            receipt["scratch_removed"] = json!(removed);
            receipt["verdict"] = json!(if results.iter().all(|case| case["verdict"] == "PASS") {
                "PASS"
            } else {
                "FAIL"
            });
        }
        Err(error) => {
            receipt["verdict"] = json!("ERROR");
            receipt["error"] = json!(error.to_string());
        }
    }
    receipt["cases"] = json!(results);
    let path = evidence.join("receipt.json");
    write_json(&path, &receipt)?;
    println!("receipt={}", path.display());
    result?;
    ensure(receipt["verdict"] == "PASS", "historical replay failed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_and_filter_errors_cannot_count_as_historical_red() {
        let name = "original_budget_test";
        let good = "running 1 test\ntest original_budget_test ... FAILED\npanicked at source:1:\nassertion failed\ntest result: FAILED. 0 passed; 1 failed;";
        assert!(assertions(name, "red", 101, good));
        assert!(!assertions(name, "red", 0, good));
        assert!(!assertions(
            name,
            "red",
            101,
            &format!("error[E1234]\n{good}")
        ));
        assert!(!assertions(
            name,
            "red",
            101,
            "panicked at assertion\nrunning 0 tests"
        ));
    }
}
