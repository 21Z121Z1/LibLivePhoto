#![forbid(unsafe_code)]

#[path = "vendor_conformance/apple.rs"]
mod apple;
#[path = "vendor_conformance/bytes.rs"]
mod bytes;
mod common;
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

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn contract(vendor: &str) -> Value {
    let file = repository().join(format!("evidence/contracts/vendors/{vendor}.json"));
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
    let dir = repository().join("evidence/contracts");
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

// The repository schema uses only these JSON Schema 2020-12 keywords.
// Fail if the schema begins to use a keyword this test cannot enforce.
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
