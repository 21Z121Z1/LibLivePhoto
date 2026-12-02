#![forbid(unsafe_code)]

#[path = "vendor_conformance/apple.rs"]
mod apple;
#[path = "vendor_conformance/bytes.rs"]
mod bytes;
mod common;
#[path = "vendor_conformance/digest.rs"]
mod digest;
#[path = "vendor_conformance/legacy.rs"]
mod legacy;
#[path = "vendor_conformance/oplus.rs"]
mod oplus;
#[path = "vendor_conformance/vivo.rs"]
mod vivo;
#[path = "vendor_conformance/xiaomi.rs"]
mod xiaomi;

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const VENDORS: [&str; 8] = [
    "oplus", "vivo", "xiaomi", "honor", "huawei", "meizu", "zte", "apple",
];
const DOMAINS: [(&str, &str); 4] = [
    ("recognize", "REC"),
    ("read", "READ"),
    ("edit", "EDIT"),
    ("save", "SAVE"),
];
const BYTE: &str = "EXECUTABLE_BYTE_PREDICATE";
const ALGEBRA: &str = "ALGEBRAIC_INVARIANT";
const RUNTIME: &str = "RUNTIME_OR_BLACKBOX";
const UNKNOWN: &str = "UNKNOWN";

type Oracle = (&'static str, &'static str, fn(&Value));

fn test_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn contract(vendor: &str) -> Value {
    let file = test_dir().join(format!("data/evidence/contracts/vendors/{vendor}.json"));
    let bytes = std::fs::read(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{}: {e}", file.display()))
}

fn clauses(document: &Value) -> impl Iterator<Item = (&str, &Value)> {
    DOMAINS.into_iter().flat_map(|(key, abbreviation)| {
        document[key]
            .as_array()
            .unwrap()
            .iter()
            .map(move |clause| (abbreviation, clause))
    })
}

fn check_id(vendor: &str, domain: &str, clause: &Value) -> String {
    let id = clause["id"].as_str().unwrap();
    let prefix = format!("{}-{domain}-", vendor.to_ascii_uppercase());
    let suffix = id
        .strip_prefix(&prefix)
        .unwrap_or_else(|| panic!("Invalid clause ID {id}"));
    assert!(
        suffix.len() == 3 && suffix.bytes().all(|b| b.is_ascii_digit()) && suffix != "000",
        "{id}"
    );
    id.to_owned()
}

fn check_evidence(id: &str, clause: &Value) {
    let form = clause["formalizability"].as_str().unwrap();
    let layers = clause["evidence_layer"].as_array().unwrap();
    let cited: BTreeSet<_> = clause["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|source| source["layer"].as_str().unwrap())
        .collect();
    let expected: BTreeSet<_> = layers
        .iter()
        .map(|layer| layer.as_str().unwrap())
        .filter(|&layer| layer != UNKNOWN)
        .collect();
    assert_eq!(cited, expected, "{id} evidence layers and sources");
    assert_eq!(
        form == UNKNOWN,
        layers.iter().any(|l| l == UNKNOWN),
        "{id} UNKNOWN label"
    );
    if cited.contains("L4-Device") {
        assert_eq!(
            form, RUNTIME,
            "{id} device observations require runtime evidence"
        );
    }
    for source in clause["sources"].as_array().unwrap() {
        if source["layer"] == "L3-Fixture" {
            let digest = source["sha256"].as_str().unwrap();
            assert!(
                digest.len() == 64
                    && digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "{id} fixture SHA-256"
            );
        }
    }
    if matches!(form, BYTE | ALGEBRA) {
        assert!(
            !cited.is_empty(),
            "{id} byte and arithmetic clauses need evidence"
        );
    }
}

fn active_oracles(vendor: &str) -> Vec<(&'static str, Oracle)> {
    let standard = match vendor {
        "oplus" => oplus::STANDARD,
        "vivo" => vivo::STANDARD,
        "xiaomi" => xiaomi::ORACLES,
        "honor" => legacy::HONOR,
        "huawei" => legacy::HUAWEI,
        "meizu" => legacy::MEIZU,
        "zte" => legacy::ZTE,
        "apple" => apple::ORACLES,
        _ => unreachable!(),
    };
    #[cfg(feature = "experimental-vendors")]
    let extra = match vendor {
        "oplus" => oplus::EXPERIMENTAL,
        "vivo" => vivo::EXPERIMENTAL,
        _ => &[],
    };
    #[cfg(not(feature = "experimental-vendors"))]
    let extra: &[Oracle] = &[];
    standard
        .iter()
        .copied()
        .map(|case| ("default", case))
        .chain(
            extra
                .iter()
                .copied()
                .map(|case| ("experimental-vendors", case)),
        )
        .collect()
}

#[test]
fn schema_and_oracle_coverage() {
    let dir = test_dir().join("data/evidence/contracts");
    let schema: Value =
        serde_json::from_slice(&std::fs::read(dir.join("schema.json")).unwrap()).unwrap();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    let actual_files: BTreeSet<_> = std::fs::read_dir(dir.join("vendors"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let expected_files = VENDORS
        .map(|vendor| format!("{vendor}.json"))
        .into_iter()
        .collect();
    assert_eq!(actual_files, expected_files);

    let mut all_ids = BTreeSet::new();
    for vendor in VENDORS {
        let document = contract(vendor);
        validate_schema(&document, &schema, &schema).unwrap_or_else(|e| panic!("{vendor}: {e}"));
        assert_eq!(document["vendor"], vendor);
        let mut expected_oracles = BTreeMap::new();
        let mut lifecycle = BTreeMap::new();
        for (domain, clause) in clauses(&document) {
            let id = check_id(vendor, domain, clause);
            assert!(all_ids.insert(id.clone()), "Duplicate clause {id}");
            check_evidence(&id, clause);
            let form = clause["formalizability"].as_str().unwrap();
            assert_eq!(
                clause.get("oracle").is_some(),
                matches!(form, BYTE | ALGEBRA),
                "{id} oracle and formalizability"
            );
            if matches!(form, BYTE | ALGEBRA) {
                let feature = clause["oracle"]["feature"].as_str().unwrap();
                assert!(
                    feature == "default" || matches!(vendor, "oplus" | "vivo"),
                    "{id} feature"
                );
                if feature == "default" || cfg!(feature = "experimental-vendors") {
                    expected_oracles.insert(id.clone(), (feature, form));
                }
            }
            lifecycle.insert(id, form);
        }

        if matches!(vendor, "honor" | "huawei" | "meizu" | "zte") {
            for domain in ["recognize", "edit", "save"] {
                let gallery: Vec<_> = document[domain]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|clause| clause["scope"] == "GALLERY")
                    .collect();
                assert!(
                    !gallery.is_empty(),
                    "{vendor} {domain} needs an explicit Gallery gap"
                );
                assert!(gallery
                    .iter()
                    .all(|clause| clause["formalizability"] == UNKNOWN));
            }
        }

        for capability in document["sdk_capabilities"].as_array().unwrap() {
            let id = check_id(vendor, "SDK", capability);
            assert!(all_ids.insert(id.clone()), "Duplicate capability {id}");
            check_evidence(&id, capability);
            let core = capability["classification"] == "CONTAINER_CORE";
            assert_eq!(core, capability["status"] != "out_of_scope", "{id} status");
            let linked: Vec<_> = capability["clauses"]
                .as_array()
                .unwrap()
                .iter()
                .map(|link| {
                    *lifecycle
                        .get(link.as_str().unwrap())
                        .unwrap_or_else(|| panic!("{id} has an unknown clause link {link}"))
                })
                .collect();
            if matches!(
                capability["formalizability"].as_str().unwrap(),
                BYTE | ALGEBRA
            ) {
                assert!(
                    core && linked.iter().any(|&form| matches!(form, BYTE | ALGEBRA)),
                    "{id} needs a linked executable clause"
                );
            }
        }

        let mut actual_oracles = BTreeMap::new();
        for (feature, (id, form, _)) in active_oracles(vendor) {
            assert!(
                actual_oracles
                    .insert(id.to_owned(), (feature, form))
                    .is_none(),
                "Duplicate oracle {id}"
            );
        }
        assert_eq!(actual_oracles, expected_oracles, "{vendor} oracle coverage");
    }
}

fn validate_schema(value: &Value, rule: &Value, schema: &Value) -> Result<(), String> {
    let fail = |name: &str| Err(format!("JSON Schema {name} failed for {value}"));
    let object = rule.as_object().ok_or("Expected a schema object")?;
    for key in object.keys() {
        if !matches!(
            key.as_str(),
            "$schema"
                | "$defs"
                | "$ref"
                | "title"
                | "type"
                | "required"
                | "properties"
                | "additionalProperties"
                | "items"
                | "oneOf"
                | "enum"
                | "const"
                | "minItems"
                | "uniqueItems"
                | "minLength"
        ) {
            return Err(format!("Unsupported JSON Schema keyword {key}"));
        }
    }
    if let Some(reference) = rule["$ref"].as_str() {
        let target = reference
            .strip_prefix('#')
            .and_then(|r| schema.pointer(r))
            .ok_or_else(|| format!("Unknown local schema reference {reference}"))?;
        validate_schema(value, target, schema)?;
    }
    if let Some(alternatives) = rule["oneOf"].as_array() {
        if alternatives
            .iter()
            .filter(|alt| validate_schema(value, alt, schema).is_ok())
            .count()
            != 1
        {
            return fail("oneOf");
        }
    }
    if let Some(values) = rule["enum"].as_array() {
        if !values.contains(value) {
            return fail("enum");
        }
    }
    if let Some(constant) = rule.get("const") {
        if value != constant {
            return fail("const");
        }
    }
    match rule["type"].as_str() {
        Some("object") => {
            let values = value.as_object().ok_or("Expected an object")?;
            if let Some(required) = rule["required"].as_array() {
                for field in required {
                    if !values.contains_key(field.as_str().unwrap()) {
                        return Err(format!("Missing required field {field} in {value}"));
                    }
                }
            }
            for (key, inner) in values {
                if let Some(property) = rule["properties"].get(key) {
                    validate_schema(inner, property, schema).map_err(|e| format!("{key}: {e}"))?;
                } else if rule["additionalProperties"] == false {
                    return Err(format!("Unexpected property {key}"));
                }
            }
        }
        Some("array") => {
            let values = value.as_array().ok_or("Expected an array")?;
            if (values.len() as u64) < rule["minItems"].as_u64().unwrap_or(0) {
                return fail("minItems");
            }
            for (i, item) in values.iter().enumerate() {
                if rule["uniqueItems"] == true && values[..i].contains(item) {
                    return fail("uniqueItems");
                }
                if let Some(item_rule) = rule.get("items") {
                    validate_schema(item, item_rule, schema).map_err(|e| format!("[{i}]: {e}"))?;
                }
            }
        }
        Some("string") => {
            let text = value.as_str().ok_or("Expected a string")?;
            if (text.chars().count() as u64) < rule["minLength"].as_u64().unwrap_or(0) {
                return fail("minLength");
            }
        }
        None => {}
        Some(kind) => return Err(format!("Unsupported schema type {kind}")),
    }
    Ok(())
}

fn exercise(vendor: &str) {
    let document = contract(vendor);
    let index: BTreeMap<_, _> = clauses(&document)
        .map(|(_, clause)| (clause["id"].as_str().unwrap(), clause))
        .collect();
    for (_, (id, _, check)) in active_oracles(vendor) {
        let clause = index
            .get(id)
            .unwrap_or_else(|| panic!("No numbered clause for {id}"));
        println!("{id}");
        check(clause);
    }
    bytes::print_coverage_summary();
}

fn exercise_regression(vendor: &str, id: &str) {
    let document = contract(vendor);
    let clause = clauses(&document)
        .map(|(_, clause)| clause)
        .find(|clause| clause["id"] == id)
        .unwrap_or_else(|| panic!("Missing regression clause {id}"));
    let (_, (_, _, check)) = active_oracles(vendor)
        .into_iter()
        .find(|(_, (key, _, _))| *key == id)
        .unwrap_or_else(|| panic!("Missing executable oracle for {id}"));
    check(clause);
}

#[test]
fn oplus_gallery_gate_rejects_legacy_versions_and_nonunit_motion_flags() {
    exercise_regression("oplus", "OPLUS-REC-001");
}

#[test]
fn xiaomi_gallery_gate_bounds_timestamp_to_nonnegative_i32() {
    exercise_regression("xiaomi", "XIAOMI-REC-001");
}

#[test]
fn xiaomi_native_jpeg_requires_motion_one_version_one_and_a_bounded_video() {
    exercise_regression("xiaomi", "XIAOMI-REC-002");
}

#[test]
fn honor_recognition_requires_the_exact_live_footer_prefix_and_width() {
    exercise_regression("honor", "HONOR-REC-002");
}

#[test]
fn zte_reader_requires_the_declared_motion_range_to_match_the_movie() {
    exercise_regression("zte", "ZTE-READ-001");
}

#[test]
fn zte_writer_keeps_one_movie_with_exact_end_and_timeline() {
    exercise_regression("zte", "ZTE-SAVE-001");
}

#[test]
fn apple_remux_releases_only_tracks_that_match_the_marker_predicate() {
    exercise_regression("apple", "APPLE-EDIT-001");
}

#[test]
fn oplus_contract() {
    exercise("oplus");
}
#[test]
fn vivo_contract() {
    exercise("vivo");
}
#[test]
fn xiaomi_contract() {
    exercise("xiaomi");
}
#[test]
fn honor_contract() {
    exercise("honor");
}
#[test]
fn huawei_contract() {
    exercise("huawei");
}
#[test]
fn meizu_contract() {
    exercise("meizu");
}
#[test]
fn zte_contract() {
    exercise("zte");
}
#[test]
fn apple_contract() {
    exercise("apple");
}

fn fixture_manifest() -> Value {
    let file = test_dir().join("data/fixtures/manifest.json");
    serde_json::from_slice(
        &std::fs::read(&file).unwrap_or_else(|error| panic!("{}: {error}", file.display())),
    )
    .unwrap_or_else(|error| panic!("{}: {error}", file.display()))
}

fn fixture_digest(section: &str, index: usize) -> String {
    fixture_manifest()[section][index]["sha256"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn fixture_probe(digest: &str, environment: &[(&str, &str)]) -> std::process::Output {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "fixture_strictness_probe", "--nocapture"]);
    for variable in [
        "CI",
        "LIBLIVEPHOTO_FIXTURE_ROOT",
        "LIBLIVEPHOTO_FIXTURE_STRICT",
    ] {
        command.env_remove(variable);
    }
    command.env("LIBLIVEPHOTO_PROBE_FIXTURE", digest);
    for (variable, value) in environment {
        command.env(variable, value);
    }
    command.output().unwrap()
}

static PROBE_DIRECTORY: AtomicU64 = AtomicU64::new(0);

fn scratch_root(label: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "liblivephoto-fixture-{}-{label}-{}",
        std::process::id(),
        PROBE_DIRECTORY.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn collect_fixture_digests(value: &Value, digests: &mut BTreeSet<String>) {
    match value {
        Value::Object(object) => {
            if object.get("layer").and_then(Value::as_str) == Some("L3-Fixture") {
                if let Some(digest) = object.get("sha256").and_then(Value::as_str) {
                    digests.insert(digest.to_owned());
                }
            }
            for inner in object.values() {
                collect_fixture_digests(inner, digests);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_fixture_digests(item, digests);
            }
        }
        _ => {}
    }
}

#[test]
fn fixture_strictness_probe() {
    let Some(digest) = std::env::var_os("LIBLIVEPHOTO_PROBE_FIXTURE") else {
        return;
    };
    let digest = digest.to_string_lossy().into_owned();
    let fixture = serde_json::json!({"sha256": &digest});
    let source = serde_json::json!({"layer": "L3-Fixture", "sha256": &digest});
    let clause = serde_json::json!({
        "id": "FIXTURE-STRICTNESS-PROBE",
        "oracle": {"parameters": {"fixtures": [fixture]}},
        "sources": [source],
    });
    let loaded = bytes::fixtures(&clause).count();
    println!("PROBE-LOADED {loaded}");
}

#[test]
fn fixture_manifest_accounts_for_every_digest() {
    let manifest = fixture_manifest();
    let public_rows = manifest["fixtures"].as_array().unwrap();
    assert_eq!(
        public_rows.len(),
        14,
        "public rows, including two duplicate path aliases"
    );
    let mut public = BTreeSet::new();
    for row in public_rows {
        let digest = row["sha256"].as_str().unwrap();
        assert_eq!(digest.len(), 64, "public digest {digest}");
        assert_eq!(
            row["public"].as_bool(),
            Some(true),
            "public flag for {digest}"
        );
        let path = row["path"].as_str().unwrap();
        assert!(!path.starts_with("extra/"), "public path {path}");
        public.insert(digest.to_owned());
    }
    assert_eq!(public.len(), 12, "unique public digests");

    let local_rows = manifest["local_only_fixtures"].as_array().unwrap();
    assert_eq!(local_rows.len(), 9, "local-only digests");
    let mut local_only = BTreeSet::new();
    for row in local_rows {
        let digest = row["sha256"].as_str().unwrap();
        assert_eq!(digest.len(), 64, "local-only digest {digest}");
        assert_eq!(
            row["public"].as_bool(),
            Some(false),
            "local-only flag for {digest}"
        );
        let path = format!("extra/{digest}.jpg");
        assert_eq!(
            row["path"].as_str(),
            Some(path.as_str()),
            "local-only path for {digest}"
        );
        assert!(!public.contains(digest), "{digest} is declared twice");
        assert!(
            local_only.insert(digest.to_owned()),
            "duplicate local-only digest {digest}"
        );
    }
    assert_eq!(
        public.len() + local_only.len(),
        21,
        "declared unique digests"
    );

    let mut cited = BTreeSet::new();
    for vendor in VENDORS {
        collect_fixture_digests(&contract(vendor), &mut cited);
    }
    for digest in &cited {
        assert!(
            public.contains(digest) || local_only.contains(digest),
            "contract fixture {digest} is not declared in fixtures/manifest.json"
        );
    }
}

#[test]
fn missing_fixture_policy_mapping() {
    use bytes::{FixtureClass, FixtureTier, MissingFixture};
    let cases = [
        (
            FixtureTier::Full,
            FixtureClass::Public,
            MissingFixture::PanicPublic,
        ),
        (
            FixtureTier::Full,
            FixtureClass::LocalOnly,
            MissingFixture::PanicLocalOnly,
        ),
        (
            FixtureTier::Full,
            FixtureClass::Undeclared,
            MissingFixture::PanicUndeclared,
        ),
        (
            FixtureTier::Public,
            FixtureClass::Public,
            MissingFixture::PanicPublic,
        ),
        (
            FixtureTier::Public,
            FixtureClass::LocalOnly,
            MissingFixture::SkipLocalOnly,
        ),
        (
            FixtureTier::Public,
            FixtureClass::Undeclared,
            MissingFixture::PanicUndeclared,
        ),
        (
            FixtureTier::Lenient,
            FixtureClass::Public,
            MissingFixture::SkipUnavailable,
        ),
        (
            FixtureTier::Lenient,
            FixtureClass::LocalOnly,
            MissingFixture::SkipUnavailable,
        ),
        (
            FixtureTier::Lenient,
            FixtureClass::Undeclared,
            MissingFixture::SkipUnavailable,
        ),
    ];
    for (tier, class, expected) in cases {
        assert_eq!(
            bytes::missing_fixture(tier, class),
            expected,
            "{tier:?} {class:?}"
        );
    }
}

#[test]
fn fixture_coverage_and_tier_policy() {
    let manifest = fixture_manifest();
    let tier = bytes::FixtureTier::detect();
    let mut declared: Vec<(String, bool)> = manifest["fixtures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row["sha256"].as_str().unwrap().to_owned(), true))
        .collect();
    declared.extend(
        manifest["local_only_fixtures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| (row["sha256"].as_str().unwrap().to_owned(), false)),
    );
    declared.sort();
    declared.dedup();
    for (digest, public) in &declared {
        let fixture = serde_json::json!({"sha256": digest});
        let source = serde_json::json!({"layer": "L3-Fixture", "sha256": digest});
        let clause = serde_json::json!({
            "id": "FIXTURE-COVERAGE",
            "oracle": {"parameters": {"fixtures": [fixture]}},
            "sources": [source],
        });
        let loaded = bytes::fixtures(&clause).count();
        let expected = if *public { 1 } else { 0 };
        match tier {
            bytes::FixtureTier::Full => {
                assert_eq!(loaded, 1, "full tier must load {digest}")
            }
            bytes::FixtureTier::Public => {
                assert_eq!(loaded, expected, "public tier fixture policy for {digest}")
            }
            bytes::FixtureTier::Lenient => {}
        }
    }
    let (public, local_only, skipped) = bytes::coverage_counts();
    match tier {
        bytes::FixtureTier::Full => {
            assert_eq!(public, 12, "public digests checked");
            assert_eq!(local_only, 9, "local-only digests checked");
            assert_eq!(skipped, 0, "skipped digests");
        }
        bytes::FixtureTier::Public => {
            assert_eq!(public, 12, "public digests checked");
            assert_eq!(local_only + skipped, 9, "local-only digests accounted for");
        }
        bytes::FixtureTier::Lenient => {}
    }
    bytes::print_coverage_summary();
}

#[test]
fn missing_public_fixture_fails_closed() {
    let manifest = fixture_manifest();
    let row = &manifest["fixtures"][0];
    let digest = row["sha256"].as_str().unwrap();
    let root = scratch_root("missing-public");
    let output = fixture_probe(
        digest,
        &[("LIBLIVEPHOTO_FIXTURE_ROOT", root.to_str().unwrap())],
    );
    assert!(
        !output.status.success(),
        "a missing public fixture must fail closed"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Public fixture"), "{stderr}");
    assert!(stderr.contains(digest), "{stderr}");
    let file = root.join(row["path"].as_str().unwrap());
    assert!(stderr.contains(&file.display().to_string()), "{stderr}");
}

#[test]
fn missing_local_only_fixture_fails_closed_in_full_tier() {
    let manifest = fixture_manifest();
    let row = &manifest["local_only_fixtures"][0];
    let digest = row["sha256"].as_str().unwrap();
    let root = scratch_root("missing-local-only");
    let output = fixture_probe(
        digest,
        &[("LIBLIVEPHOTO_FIXTURE_ROOT", root.to_str().unwrap())],
    );
    assert!(
        !output.status.success(),
        "a missing local-only fixture must fail closed in the full tier"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Local-only fixture"), "{stderr}");
    assert!(stderr.contains(digest), "{stderr}");
    assert!(stderr.contains(&format!("extra/{digest}.jpg")), "{stderr}");
}

#[test]
fn public_ci_tier_skips_local_only_fixtures() {
    let digest = fixture_digest("local_only_fixtures", 0);
    {
        let (variable, value) = ("LIBLIVEPHOTO_FIXTURE_STRICT", "1");
        let output = fixture_probe(&digest, &[(variable, value)]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{variable}: {stderr}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("Local-only fixture not supplied"),
            "{variable}: {stdout}"
        );
        assert!(
            !stdout.contains("Unavailable fixture"),
            "{variable}: {stdout}"
        );
        assert!(stdout.contains("PROBE-LOADED 0"), "{variable}: {stdout}");
    }
}

#[test]
fn lenient_developer_mode_reports_unavailable_fixture() {
    let digest = fixture_digest("local_only_fixtures", 0);
    let output = fixture_probe(&digest, &[]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Unavailable fixture"), "{stdout}");
    assert!(stdout.contains("PROBE-LOADED 0"), "{stdout}");
}

#[test]
fn corrupted_fixture_bytes_are_rejected() {
    let manifest = fixture_manifest();
    let row = &manifest["fixtures"][0];
    let digest = row["sha256"].as_str().unwrap();
    let root = scratch_root("corrupted");
    let file = root.join(row["path"].as_str().unwrap());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"corrupted fixture").unwrap();
    let output = fixture_probe(
        digest,
        &[("LIBLIVEPHOTO_FIXTURE_ROOT", root.to_str().unwrap())],
    );
    assert!(
        !output.status.success(),
        "a corrupted fixture must be rejected"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("assertion"), "{stderr}");
    assert!(stderr.contains(&file.display().to_string()), "{stderr}");
}

#[test]
fn loaded_fixture_reports_checked_digest() {
    let manifest = fixture_manifest();
    let row = &manifest["fixtures"][0];
    let digest = row["sha256"].as_str().unwrap();
    let root = std::env::var_os("LIBLIVEPHOTO_FIXTURE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(bytes::fixture_root);
    if !root.join(row["path"].as_str().unwrap()).is_file() {
        println!("fixture root is absent; skipping the checked-fixture logging probe");
        return;
    }
    let output = fixture_probe(
        digest,
        &[("LIBLIVEPHOTO_FIXTURE_ROOT", root.to_str().unwrap())],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("Checked fixture {digest}")),
        "{stdout}"
    );
    assert!(stdout.contains("PROBE-LOADED 1"), "{stdout}");
}

#[test]
fn strict_run_prints_fixture_coverage_summary() {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "fixture_coverage_and_tier_policy", "--nocapture"]);
    for variable in [
        "CI",
        "LIBLIVEPHOTO_FIXTURE_ROOT",
        "LIBLIVEPHOTO_FIXTURE_STRICT",
    ] {
        command.env_remove(variable);
    }
    let summary = if let Some(root) = std::env::var_os("LIBLIVEPHOTO_FIXTURE_ROOT") {
        command.env("LIBLIVEPHOTO_FIXTURE_ROOT", root);
        "fixtures: checked=21 public=12 local_only=9 skipped=0"
    } else {
        let cache = bytes::fixture_root();
        if !cache
            .join(fixture_manifest()["fixtures"][0]["path"].as_str().unwrap())
            .is_file()
        {
            println!("public fixture cache is absent; skipping the coverage summary probe");
            return;
        }
        command.env("LIBLIVEPHOTO_FIXTURE_STRICT", "1");
        "fixtures: checked=12 public=12 local_only=0 skipped=9"
    };
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(summary), "{stdout}");
}
