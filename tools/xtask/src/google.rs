use crate::support::{canonical, checked, command, ensure, git, git_text, output, Result, Temp};
use serde_json::Value;
use std::fs;
use std::path::Path;

const REFERENCE: &str = "12fb3cb8d1649a5621c55dcf99e416d32e4c4ab3";
const REJECTIONS: [(&str, &str); 3] = [
    (
        "449750b550710e3a2311549154dbd28118dc72a95cb1c82306249f5d7e44f558",
        "honor-footer20.jpg",
    ),
    (
        "c20dae73b1d2a1dfe1643418d993d43757fc5a1dfed8dee317ad8c52795a226b",
        "honor-footer40.jpg",
    ),
    (
        "ef7910aee7a9c17da0961fb2ccf286b5db56676b0984fdbd72b83b1d904bb93e",
        "honor-tlv.jpg",
    ),
];
const PHOTO_TIME_DETAIL: &str = "metadata sample 0 conflicts with the source photo time or score contract: [PhotoTimeMismatch]; remove that track explicitly before composition";

fn rejection_policy(
    name: &str,
    hash: &str,
    error: Option<&str>,
    rebuilt: Option<&str>,
) -> Result<bool> {
    let detail =
        format!("conversion is blocked: track 4 {PHOTO_TIME_DETAIL}; track 5 {PHOTO_TIME_DETAIL}");
    let pinned = REJECTIONS.contains(&(hash, name));
    ensure(
        if pinned {
            error == Some(detail.as_str()) && rebuilt.is_none()
        } else {
            error.is_none() && rebuilt.is_some()
        },
        format!("unexpected rebuild result for {name} ({hash}): {error:?}, {rebuilt:?}"),
    )?;
    Ok(pinned)
}

fn check_reference_policy(root: &Path) -> Result<()> {
    // The independent Python harness still evaluates this policy. Bind the
    // Rust cases to its exact declarations so a drift there fails this gate.
    let source =
        fs::read_to_string(root.join("scripts/google_differential.py"))?.replace("\r\n", "\n");
    let declaration = format!(
        "PHOTO_TIME_REJECTION = \"conversion is blocked: \" + \"; \".join(\n    f\"track {{track}} {PHOTO_TIME_DETAIL}\"\n    for track in [4, 5])"
    );
    let mut inputs = String::from("EXPECTED_REJECTIONS = {\n");
    for (hash, filename) in REJECTIONS {
        inputs.push_str(&format!("    \"{hash}\": \"{filename}\",\n"));
    }
    inputs.push('}');
    let predicate = r#"def expected_build_rejection(name, sha256, error, rebuilt):
    if EXPECTED_REJECTIONS.get(sha256) == name:
        assert error == PHOTO_TIME_REJECTION and rebuilt is None, (name, sha256, error, rebuilt)
        return True
    assert error is None and rebuilt is not None, (name, sha256, error, rebuilt)
    return False"#;
    for block in [&declaration, &inputs, predicate] {
        let start = format!("\n{block}\n");
        ensure(
            source.matches(&start).count() == 1,
            format!(
                "independent Google rejection policy changed: {}",
                block.lines().next().unwrap_or_default()
            ),
        )?;
    }
    Ok(())
}

pub fn test(root: &Path, source: Option<&Path>, build: Option<&Path>) -> Result<()> {
    match (source, build) {
        (Some(source), Some(build)) => reference_probe(root, source, build)?,
        (None, None) => {}
        _ => {
            return Err(crate::cli::Usage(
                "--reference-source and --reference-build are required together".into(),
            )
            .into())
        }
    }
    check_reference_policy(root)?;
    let detail =
        format!("conversion is blocked: track 4 {PHOTO_TIME_DETAIL}; track 5 {PHOTO_TIME_DETAIL}");
    let extended = format!("{detail}; another issue");
    let zero = "0".repeat(64);
    for (hash, name) in REJECTIONS {
        ensure(
            rejection_policy(name, hash, Some(&detail), None)?,
            "pinned input must reject",
        )?;
        for (name, hash, error, rebuilt) in [
            ("another-honor.jpg", hash, Some(detail.as_str()), None),
            (name, zero.as_str(), Some(detail.as_str()), None),
            (name, hash, Some(extended.as_str()), None),
            (name, hash, Some("other error"), None),
            (name, hash, None, Some("unexpectedly-rebuilt.jpg")),
            (
                name,
                hash,
                Some(detail.as_str()),
                Some("unexpected-output.jpg"),
            ),
        ] {
            ensure(
                rejection_policy(name, hash, error, rebuilt).is_err(),
                "incorrect Google rejection was accepted",
            )?;
        }
    }
    let positive = "f".repeat(64);
    ensure(
        !rejection_policy("honor-positive.jpg", &positive, None, Some("built.jpg"))?,
        "other inputs must build",
    )?;
    ensure(
        rejection_policy("honor-positive.jpg", &positive, Some(&detail), None).is_err(),
        "positive input rejection was accepted",
    )?;
    println!("GOOGLE_DIFFERENTIAL_CONTRACT passed: 3 exact refusals, 18 changed refusal cases, and required positive rebuild");
    Ok(())
}

// CMake Unix Makefiles record the already-built reference libraries in link.txt.
// Parse the same quoted words as the independent local harness without a shell.
fn link_words(text: &str) -> Result<Vec<String>> {
    #[derive(Clone, Copy)]
    enum Quote {
        Unquoted,
        Single,
        Double,
    }
    let mut quote = Quote::Unquoted;
    let mut word = None::<String>;
    let mut words = Vec::new();
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match (quote, character) {
            (Quote::Unquoted | Quote::Double, '\\') => {
                let escaped = characters
                    .next()
                    .ok_or("unterminated reference link argument")?;
                word.get_or_insert_with(String::new).push(escaped);
            }
            (Quote::Unquoted, '\'') => {
                quote = Quote::Single;
                word.get_or_insert_with(String::new);
            }
            (Quote::Unquoted, '"') => {
                quote = Quote::Double;
                word.get_or_insert_with(String::new);
            }
            (Quote::Single, '\'') | (Quote::Double, '"') => quote = Quote::Unquoted,
            (Quote::Unquoted, whitespace) if whitespace.is_whitespace() => {
                words.extend(word.take());
            }
            _ => word.get_or_insert_with(String::new).push(character),
        }
    }
    ensure(
        matches!(quote, Quote::Unquoted),
        "unterminated reference link argument",
    )?;
    words.extend(word);
    Ok(words)
}

fn reference_probe(root: &Path, source: &Path, build: &Path) -> Result<()> {
    let source = canonical(source)?;
    let build = canonical(build)?.join("lib/core");
    ensure(
        git_text(&source, &["rev-parse", "HEAD"])? == REFERENCE,
        "wrong Google reference revision",
    )?;
    git(&source, &["diff", "--exit-code"])?;
    let link = link_words(&fs::read_to_string(
        build.join("CMakeFiles/motion_photo_tests.dir/link.txt"),
    )?)?;
    let index = link
        .iter()
        .position(|word| word == "-o")
        .ok_or("reference link command has no -o")?;
    let libraries = link
        .get(index + 2..)
        .ok_or("reference link command has no libraries")?;
    ensure(
        !libraries.is_empty(),
        "reference link command has no libraries",
    )?;
    let scratch = Temp::new("llp-google-reference-")?;
    let probe = scratch
        .path()
        .join(crate::support::executable("reference-probe"));
    checked(
        command(&build, "c++", &["-std=c++17", "-I"])
            .arg(&source)
            .arg(root.join("scripts/google_reference_probe.cc"))
            .arg("-o")
            .arg(&probe)
            .args(libraries),
    )?;
    let fixture = source.join("lib/core/motion_photo/testdata/motion_photo.MP.jpg");
    let output = output(command(&build, probe, &[]).arg(fixture).arg(scratch.path()))?;
    let output = String::from_utf8(output.stdout)?;
    let report = output
        .lines()
        .find_map(|line| line.strip_prefix("REFERENCE_JSON\t"))
        .ok_or("Google reference returned no JSON")?;
    let report: Value = serde_json::from_str(report)?;
    for mode in ["file", "memory", "range"] {
        ensure(
            report[mode]["recognized"] == true,
            format!("Google reference failed {mode} parsing"),
        )?;
    }
    ensure(
        report["file_extracted"] == true && report["extracted"] == true,
        "Google reference failed extraction",
    )?;
    println!("GOOGLE_REFERENCE_PROBE_PASSED {report}");
    Ok(())
}
