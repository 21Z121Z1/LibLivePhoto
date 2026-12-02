use crate::consumer::SOURCE;
use crate::fixtures::download;
use crate::support::{
    check_output, command, ensure, executable, json_array, json_str, read_json, timed_output,
    timed_status, write_json, Result, Temp,
};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::Path;
use std::process::Command;

fn cargo(dir: &Path, home: &Path, args: &[&str]) -> Command {
    let mut command = command(dir, "cargo", args);
    command
        .env("CARGO_HOME", home)
        .env_remove("CARGO_REGISTRY_TOKEN");
    command
}

fn checked(command: &mut Command) -> Result<Vec<u8>> {
    let output = timed_output(command, 1200)?;
    check_output(command, &output)?;
    Ok(output.stdout)
}

fn run_visible(command: &mut Command) -> Result<()> {
    let status = timed_status(command, 1200)?;
    ensure(
        status.success(),
        format!(
            "{} exited {status}",
            crate::support::argv(command).join(" ")
        ),
    )
}

pub fn run(root: &Path, version: &str, manifest: &Path, receipt: &Path) -> Result<()> {
    ensure(
        version.split('.').count() == 3
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())),
        "ordinary semantic version required",
    )?;
    let release = read_json(manifest)?;
    ensure(
        release["version"] == version,
        "release manifest version mismatch",
    )?;
    let mut checksums = Map::new();
    for (name, expected) in release["assets"]
        .as_object()
        .ok_or("missing release assets")?
    {
        if !name.ends_with(".crate") {
            continue;
        }
        let suffix = format!("-{version}.crate");
        let name = name.strip_suffix(&suffix).unwrap_or(name);
        let endpoint = format!("https://crates.io/api/v1/crates/{name}/{version}");
        let response: Value = serde_json::from_slice(&download(
            root,
            &endpoint,
            128 * 1024 * 1024,
            Some("LibLivePhoto-release-verification/0.1.0"),
        )?)?;
        let uploaded = &response["version"];
        ensure(
            uploaded["num"] == version
                && uploaded["yanked"] == false
                && uploaded["checksum"] == *expected,
            format!("registry version/checksum does not match tested archive: {name}"),
        )?;
        checksums.insert(name.into(), uploaded["checksum"].clone());
    }
    ensure(
        checksums.len() == 6,
        "expected all six published workspace crates",
    )?;

    let scratch = Temp::new("liblivephoto-registry-")?;
    let consumer = scratch.path().join("consumer");
    let home = scratch.path().join("cargo");
    fs::create_dir_all(consumer.join("src"))?;
    fs::write(consumer.join("Cargo.toml"), format!(
        "[package]\nname=\"registry-consumer\"\nversion=\"0.0.0\"\nedition=\"2021\"\n[workspace]\n[dependencies]\nliblivephoto=\"={version}\"\n"
    ))?;
    fs::write(consumer.join("src/main.rs"), SOURCE)?;
    let sample = root.join("web/public/demo/motion-photo.jpg");
    run_visible(
        cargo(&consumer, &home, &["run", "--quiet", "--"])
            .arg(&sample)
            .arg(root.join("fixtures/syntax/aac-direct.mp4"))
            .arg(root.join("fixtures/syntax/aac-pce-wave.mov")),
    )?;
    let metadata: Value = serde_json::from_slice(&checked(&mut cargo(
        &consumer,
        &home,
        &["metadata", "--format-version", "1"],
    ))?)?;
    for package in json_array(&metadata, "packages")? {
        if json_str(package, "name")?.starts_with("liblivephoto") {
            ensure(
                package["version"] == version
                    && package["source"]
                        .as_str()
                        .is_some_and(|src| src.starts_with("registry+")),
                "consumer resolved a non-registry LibLivePhoto dependency",
            )?;
        }
    }
    let installed = scratch.path().join("installed");
    run_visible(
        cargo(
            &consumer,
            &home,
            &["install", "--locked", "--version", version, "--root"],
        )
        .arg(&installed)
        .arg("liblivephoto-cli"),
    )?;
    let cli = installed.join("bin").join(executable("llp"));
    let result: Value =
        serde_json::from_slice(&checked(&mut command(&consumer, &cli, &["version"]))?)?;
    ensure(
        result["success"] == true
            && result["metadata"]["version"] == version
            && result["metadata"]["protocol"] == "LLP1",
        "installed registry CLI returned an unexpected version",
    )?;
    for operation in ["parse", "check"] {
        let result: Value = serde_json::from_slice(&checked(
            command(&consumer, &cli, &[operation]).arg(&sample),
        )?)?;
        ensure(
            result["success"] == true,
            format!("installed registry CLI failed: {operation}"),
        )?;
    }
    let output = scratch.path().join("extracted");
    run_visible(
        command(&consumer, cli, &["extract"])
            .arg(&sample)
            .arg("--video")
            .arg("--out")
            .arg(&output),
    )?;
    ensure(
        fs::read(output.join("resource-1.mp4"))?
            == fs::read(root.join("web/public/demo/motion.mp4"))?,
        "registry CLI extraction changed the video bytes",
    )?;
    let result = json!({
        "version": version, "implementation_sha": json_str(&release, "implementation_sha")?,
        "status": "published_and_verified", "registry_checksums": checksums,
        "external_rust_consumer": "passed", "installed_cli": "passed",
        "dependency_resolution": "crates.io only, empty Cargo home, no path/patch dependencies",
    });
    if let Some(parent) = receipt
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    write_json(receipt, &result)?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
