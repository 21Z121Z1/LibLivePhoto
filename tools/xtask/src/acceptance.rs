use crate::sha256;
use crate::support::{ensure, json_array, json_str, read_json, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;

pub struct Response {
    pub header: Value,
    pub files: Vec<Vec<u8>>,
}

pub fn decode_llp(data: &[u8]) -> Result<Response> {
    fn integer<const N: usize>(cursor: &mut Cursor<&[u8]>) -> Result<[u8; N]> {
        let mut field = [0; N];
        cursor.read_exact(&mut field)?;
        Ok(field)
    }

    fn field<'a>(cursor: &mut Cursor<&'a [u8]>) -> Result<&'a [u8]> {
        let length = u32::from_be_bytes(integer(cursor)?) as usize;
        let start = cursor.position() as usize;
        let end = start.checked_add(length).ok_or("LLP1 offset overflow")?;
        let field = cursor
            .get_ref()
            .get(start..end)
            .ok_or("truncated LLP1 field")?;
        cursor.set_position(end as u64);
        Ok(field)
    }

    let mut cursor = Cursor::new(data);
    ensure(integer(&mut cursor)? == *b"LLP1", "invalid LLP1 magic")?;
    let mut header: Value = serde_json::from_slice(field(&mut cursor)?)?;
    let count = u32::from_be_bytes(integer(&mut cursor)?);
    let mut descriptors = Vec::new();
    let mut files = Vec::new();
    for _ in 0..count {
        let mime = std::str::from_utf8(field(&mut cursor)?)?;
        let name = std::str::from_utf8(field(&mut cursor)?)?;
        let resource = u64::from_be_bytes(integer(&mut cursor)?);
        files.push(field(&mut cursor)?.to_vec());
        descriptors.push(json!({"mime": mime, "name": name, "resourceId": resource}));
    }
    ensure(
        cursor.position() == data.len() as u64,
        "trailing bytes after LLP1 files",
    )?;
    header["files"] = json!(descriptors);
    Ok(Response { header, files })
}

pub const SUITES: [(&str, usize); 3] = [("syntax", 42), ("vendor", 13), ("vendor-selection", 20)];

fn at_path<'a>(mut value: &'a Value, path: &[Value]) -> Option<&'a Value> {
    for component in path {
        value = if let Some(index) = component.as_u64() {
            value.get(usize::try_from(index).ok()?)?
        } else {
            value.get(component.as_str()?)?
        };
    }
    Some(value)
}

fn data(
    directory: &Path,
    previous: &BTreeMap<String, Response>,
    source: &Value,
) -> Result<Vec<u8>> {
    if source.is_null() {
        return Ok(Vec::new());
    }
    if let Some(name) = source.as_str() {
        return Ok(fs::read(directory.join(name))?);
    }
    let id = json_str(source, "case")?;
    let file = match source.get("file") {
        Some(file) => usize::try_from(file.as_u64().ok_or("invalid fixture file index")?)?,
        None => 0,
    };
    previous
        .get(id)
        .and_then(|response| response.files.get(file))
        .cloned()
        .ok_or_else(|| format!("missing fixture output {id}[{file}]").into())
}

pub fn run_cases(
    root: &Path,
    suite: (&str, usize),
    label: &str,
    execute: impl Fn(&Value, &[u8], &[u8]) -> Result<Response>,
) -> Result<Value> {
    let (name, count) = suite;
    let directory = root.join("fixtures").join(name);
    let manifest_bytes = fs::read(directory.join("cases.json"))?;
    let manifest: Value = serde_json::from_slice(&manifest_bytes)?;
    let locks = read_json(&root.join("fixtures/contract-suites.json"))?;
    let lock = &locks[name];
    let digest = sha256::bytes(&manifest_bytes);
    let cases = json_array(&manifest, "cases")?;
    ensure(
        lock["count"] == count && cases.len() == count,
        "complete suite count",
    )?;
    ensure(lock["manifest_sha256"] == digest, "suite manifest digest")?;
    let ids: Vec<&Value> = cases.iter().map(|case| &case["id"]).collect();
    ensure(
        ids == json_array(lock, "case_ids")?.iter().collect::<Vec<_>>(),
        "complete ordered suite IDs",
    )?;
    for (name, expected) in manifest["sha256"]
        .as_object()
        .ok_or("missing fixture hashes")?
    {
        ensure(*expected == sha256::file(&directory.join(name))?, name)?;
    }

    let mut previous = BTreeMap::new();
    let mut checks = Vec::new();
    for case in cases {
        let id = json_str(case, "id")?;
        let actual = execute(
            &case["request"],
            &data(&directory, &previous, &case["primary"])?,
            &data(&directory, &previous, &case["movie"])?,
        )?;
        let expect = case
            .get("expect")
            .map_or(Ok(&[][..]), |_| json_array(case, "expect"))?;
        let files = case
            .get("files")
            .map_or(Ok(&[][..]), |_| json_array(case, "files"))?;
        ensure(
            actual.header["success"] == case["success"],
            format!(
                "{id}: unexpected success, metadata={}",
                actual.header["metadata"]
            ),
        )?;
        for fact in expect {
            ensure(
                at_path(&actual.header, json_array(fact, "path")?) == Some(&fact["value"]),
                format!(
                    "{id}: expected {fact}, metadata={}",
                    actual.header["metadata"]
                ),
            )?;
        }
        ensure(
            actual.files.len() == files.len(),
            format!("{id}: file count"),
        )?;
        for (index, file) in files.iter().enumerate() {
            ensure(
                actual.header["files"][index]["mime"] == file["mime"],
                format!("{id}: mime"),
            )?;
            ensure(
                actual.files[index] == data(&directory, &previous, &file["fixture"])?,
                format!("{id}: media bytes"),
            )?;
        }
        previous.insert(id.to_owned(), actual);
        checks.push(json!({"id": id, "fields": expect.len(), "files": files.len()}));
        println!(
            "SYNTAX_CONTRACT_CASE {label} {id} fields={} files={}",
            expect.len(),
            files.len()
        );
    }
    let result =
        json!({"entry": label, "cases": checks.len(), "checks": checks, "manifest_sha256": digest});
    println!("SYNTAX_CONTRACTS_PASSED {result}");
    Ok(result)
}
