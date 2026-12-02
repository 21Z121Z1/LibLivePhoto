use crate::support::{canonical, checked, command, ensure, json_str, output, Result, Temp};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Stdio;

pub const SOURCE: &str = include_str!("../probes/external_consumer.rs");

pub fn manifest(dir: &Path) -> Result<Value> {
    let bytes = output(&mut command(dir, "cargo", &["read-manifest"]))?.stdout;
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn run(root: &Path, archives: Option<&Path>) -> Result<()> {
    let mut packages = BTreeMap::new();
    if let Some(directory) = archives {
        // Python's glob returned an empty collection when the directory did not exist.
        if directory.is_dir() {
            for entry in fs::read_dir(directory)? {
                let path = entry?.path();
                if path.join("Cargo.toml").is_file() {
                    let package = manifest(&path)?;
                    let name = json_str(&package, "name")?.to_owned();
                    let version = json_str(&package, "version")?.to_owned();
                    packages.insert(name, (canonical(path)?, version));
                }
            }
        }
    }
    let (core, dependency) = if packages.is_empty() {
        let path = root.join("crates/liblivephoto");
        let dependency = format!("{{path={}}}", toml_path(&path)?);
        (path, dependency)
    } else {
        let (path, version) = packages
            .get("liblivephoto")
            .ok_or("extracted packages are missing liblivephoto")?;
        (path.clone(), format!("\"={version}\""))
    };
    let mut cargo_toml = format!(
        "[package]\nname=\"external-consumer\"\nversion=\"0.0.0\"\nedition=\"2021\"\n[workspace]\n[dependencies]\nliblivephoto={dependency}\n"
    );
    if !packages.is_empty() {
        cargo_toml.push_str("\n[patch.crates-io]\n");
        for (name, (path, _)) in &packages {
            cargo_toml.push_str(&format!("{name}={{path={}}}\n", toml_path(path)?));
        }
    }
    let work = Temp::new("liblivephoto-consumer-")?;
    let base = work.path();
    let consumer = base.join("consumer");
    fs::create_dir_all(consumer.join("src/bin"))?;
    fs::write(consumer.join("Cargo.toml"), cargo_toml)?;
    fs::write(consumer.join("src/main.rs"), SOURCE)?;
    fs::copy(
        core.join("examples/convert.rs"),
        consumer.join("src/bin/convert.rs"),
    )?;
    let seeds = base.join("seeds");
    checked(
        command(
            &core,
            "cargo",
            &["run", "--locked", "--quiet", "--manifest-path"],
        )
        .arg(core.join("Cargo.toml"))
        .args(["--example", "fuzz_seeds", "--"])
        .arg(&seeds),
    )?;
    let asset = seeds.join("asset_input/single-track");
    let fixtures = if packages.is_empty() {
        root.join("fixtures/syntax")
    } else {
        core.join("tests/data/fixtures/syntax")
    };
    checked(
        consumer_command(&consumer, "external-consumer")
            .arg(&asset)
            .arg(fixtures.join("aac-direct.mp4"))
            .arg(fixtures.join("aac-pce-wave.mov")),
    )?;

    let (apple, android, returned) = (
        base.join("apple"),
        base.join("android"),
        base.join("returned"),
    );
    let convert = || {
        let mut command = consumer_command(&consumer, "convert");
        command.stdout(Stdio::null());
        command
    };
    checked(convert().arg("apple").arg(&apple).arg(&asset).args([
        "--pair-id",
        "EXTERNAL-CONSUMER",
        "--sidecars",
    ]))?;
    checked(
        convert()
            .arg("google-jpeg")
            .arg(&android)
            .arg(apple.join("resource-0.jpg"))
            .arg(apple.join("resource-1.mov"))
            .arg("--sidecars"),
    )?;
    checked(
        convert()
            .arg("apple")
            .arg(&returned)
            .arg(android.join("resource-0.jpg"))
            .args(["--pair-id", "EXTERNAL-RETURN", "--sidecars"]),
    )?;
    ensure(
        returned.join("resource-0.jpg").is_file() && returned.join("resource-1.mov").is_file(),
        "external consumer conversion outputs are missing",
    )?;
    println!("external consumer: Android -> Apple -> Android -> Apple conversion passed");
    ensure(
        !fs::read_to_string(consumer.join("Cargo.lock"))?.contains("name = \"xdremux\""),
        "external consumer depends on XDRemux",
    )?;
    println!("external workspace dependency graph contains no XDRemux package");
    Ok(())
}

fn consumer_command(dir: &Path, binary: &str) -> std::process::Command {
    let mut command = command(dir, "cargo", &["run", "--quiet", "--manifest-path"]);
    command
        .arg(dir.join("Cargo.toml"))
        .args(["--bin", binary, "--"]);
    command
}

fn toml_path(path: &Path) -> Result<String> {
    let path = path
        .to_str()
        .ok_or_else(|| format!("path is not Unicode: {}", path.display()))?;
    Ok(serde_json::to_string(&path)?)
}
