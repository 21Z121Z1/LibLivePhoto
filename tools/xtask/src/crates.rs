use crate::consumer;
use crate::sha256;
use crate::support::{
    argv, cargo_target_dir, checked, command, copy_self, ensure, executable, git, git_text,
    json_array, json_str, list_files, output, read_json, write_json, Result, Temp,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn source_identity(root: &Path) -> Result<Value> {
    Ok(json!({
        "implementation_sha": git_text(root, &["rev-parse", "HEAD"])?,
        "version": consumer::manifest(&root.join("crates/liblivephoto"))?["version"],
        "working_tree_clean": git_text(root, &["status", "--porcelain", "--untracked-files=normal"])?.is_empty(),
        "tracked_diff_sha256": sha256::bytes(&git(root, &["diff", "HEAD", "--binary"])?)
    }))
}

fn check_fixtures(root: &Path) -> Result<()> {
    let core = fs::read(root.join("crates/liblivephoto/tests/common/mod.rs"))?;
    for name in ["liblivephoto-interface", "liblivephoto-bridge"] {
        ensure(
            fs::read(root.join("crates").join(name).join("tests/common/mod.rs"))? == core,
            format!("packaged test helper differs from core test helper: {name}"),
        )?;
    }
    let mut count = 0;
    for package in fs::read_dir(root.join("crates"))? {
        let data = package?.path().join("tests/data");
        for path in list_files(&data)? {
            // Top-level inputs, such as public-samples.json, belong to this crate.
            if path.parent() == Some(&data) {
                continue;
            }
            let source = root.join(path.strip_prefix(&data)?);
            ensure(
                source.is_file() && fs::read(source)? == fs::read(&path)?,
                format!(
                    "package fixture differs from its source: {}",
                    path.display()
                ),
            )?;
            count += 1;
        }
    }
    println!("package fixtures: {count} byte-identical files");
    Ok(())
}

fn packages(root: &Path) -> Result<Vec<Value>> {
    let metadata: Value = serde_json::from_slice(
        &output(&mut command(
            root,
            "cargo",
            &["metadata", "--locked", "--no-deps", "--format-version", "1"],
        ))?
        .stdout,
    )?;
    let packages = json_array(&metadata, "packages")?;
    json_array(&metadata, "workspace_members")?
        .iter()
        .map(|id| {
            packages
                .iter()
                .find(|package| &package["id"] == id)
                .cloned()
                .ok_or_else(|| format!("missing workspace member {id}").into())
        })
        .collect()
}

fn package_list(root: &Path, name: &str, allow_dirty: bool) -> Result<BTreeSet<String>> {
    let mut list = command(
        root,
        "cargo",
        &["package", "--list", "--locked", "-p", name],
    );
    if allow_dirty {
        list.arg("--allow-dirty");
    }
    let text = String::from_utf8(output(&mut list)?.stdout)?;
    Ok(text.lines().map(str::to_owned).collect())
}

fn tar(archive: &Path, destination: &Path, option: &str) -> Command {
    let mut tar = command(destination, "tar", &[option]);
    tar.arg(archive)
        .env_remove("TAR_OPTIONS")
        .env("LC_ALL", "C");
    tar
}

fn members(archive: &Path, destination: &Path, member: &str) -> Result<BTreeSet<String>> {
    // Cargo's crates.io limit is 10 MiB per compressed archive.
    let length = fs::metadata(archive)?.len();
    ensure(
        (1..=10 * 1024 * 1024).contains(&length),
        format!(
            "crate archive outside the 10 MiB size limit: {}",
            archive.display()
        ),
    )?;
    let names = String::from_utf8(output(&mut tar(archive, destination, "-tf"))?.stdout)?;
    let listing = String::from_utf8(output(&mut tar(archive, destination, "-tvf"))?.stdout)?;
    ensure(
        names.lines().count() == listing.lines().count(),
        "ambiguous crate tar listing",
    )?;
    let top = format!("{member}/");
    let mut result = BTreeSet::new();
    for (name, info) in names.lines().zip(listing.lines()) {
        let kind = info.as_bytes().first().copied();
        // Reject links and special files before any extraction. Backslash escapes
        // in GNU and BSD tar output are ambiguous and unsafe on Windows.
        ensure(
            matches!(kind, Some(b'-' | b'd'))
                && (name == member || name.starts_with(&top))
                && !name.contains(['\\', ':'])
                && !name.chars().any(char::is_control)
                && !name.split('/').any(|part| matches!(part, "." | "..")),
            format!("unsafe crate archive member: {name}"),
        )?;
        if kind == Some(b'-') {
            let relative = name
                .strip_prefix(&top)
                .ok_or("crate file outside its package directory")?;
            ensure(
                !relative.is_empty() && result.insert(relative.to_owned()),
                format!("invalid duplicate crate member: {name}"),
            )?;
        }
    }
    Ok(result)
}

fn logged(command: &mut Command) -> Result<()> {
    println!("+ {}", argv(command).join(" "));
    checked(command)
}

pub fn verify(root: &Path, allow_dirty: bool, archives: Option<PathBuf>) -> Result<()> {
    let identity = source_identity(root)?;
    ensure(
        allow_dirty || identity["working_tree_clean"] == true,
        "crate verification requires a clean checkout; use --allow-dirty only for local development",
    )?;
    check_fixtures(root)?;
    let packages = packages(root)?;
    let mut lists = Vec::new();
    if archives.is_none() {
        for package in &packages {
            let name = json_str(package, "name")?;
            lists.push(package_list(root, name, allow_dirty)?);
        }
        let mut publish = command(
            root,
            "cargo",
            &["publish", "--workspace", "--dry-run", "--locked"],
        );
        if allow_dirty {
            publish.arg("--allow-dirty");
        }
        logged(&mut publish)?;
    }
    let archives = match archives {
        Some(path) => std::env::current_dir()?.join(path),
        None => cargo_target_dir(root)?.join("package"),
    };
    let scratch = Temp::new("liblivephoto-crates-")?;
    let directory = scratch.path();
    let mut names = Vec::new();
    let mut patches = String::new();
    let mut hashes = Map::new();
    let mut vcs = Map::new();
    let mut cli = None;
    for (index, package) in packages.iter().enumerate() {
        let name = json_str(package, "name")?;
        let version = json_str(package, "version")?;
        let member = format!("{name}-{version}");
        let filename = format!("{member}.crate");
        let archive = archives.join(&filename);
        // Take a private snapshot so validation, extraction, and receipt hashing
        // all observe the same bytes, even when the input is an existing archive.
        let snapshot = directory.join(&filename);
        fs::copy(&archive, &snapshot)?;
        let contents = members(&snapshot, directory, &member)?;
        if let Some(expected) = lists.get(index) {
            ensure(
                &contents == expected,
                format!("{filename} differs from cargo package --list"),
            )?;
        }
        checked(&mut tar(&snapshot, directory, "-xf"))?;
        let extracted = directory.join(&member);
        let embedded_git = read_json(&extracted.join(".cargo_vcs_info.json"))?["git"].clone();
        ensure(
            allow_dirty
                || (embedded_git["sha1"] == identity["implementation_sha"]
                    && embedded_git["dirty"] != true),
            format!("archive VCS identity differs from the clean candidate: {member}"),
        )?;
        // Read archive manifests once the isolated workspace manifest exists.
        for readme in ["README.md", "README.zh-CN.md"] {
            ensure(
                fs::read(extracted.join(readme))?
                    == fs::read(root.join("crates").join(name).join(readme))?,
                format!("missing or changed package README: {member}/{readme}"),
            )?;
        }
        ensure(
            fs::read(extracted.join("LICENSE"))? == fs::read(root.join("LICENSE"))?,
            format!("missing or changed package license in {member}"),
        )?;
        if name == "liblivephoto-cli" {
            cli = Some((extracted, version));
        }
        patches.push_str(&format!("{name} = {{ path = \"{member}\" }}\n"));
        names.push(member);
        hashes.insert(filename.clone(), json!(sha256::file(&snapshot)?));
        vcs.insert(filename, embedded_git);
        fs::remove_file(snapshot)?;
    }
    fs::write(
        directory.join("Cargo.toml"),
        format!(
            "[workspace]\nresolver = \"2\"\nmembers = {}\n\n[patch.crates-io]\n{patches}",
            serde_json::to_string(&names)?
        ),
    )?;
    fs::copy(root.join("Cargo.lock"), directory.join("Cargo.lock"))?;
    for member in &names {
        let package = consumer::manifest(&directory.join(member))?;
        ensure(
            package["rust_version"] == "1.88",
            format!("missing supported Rust version in {member}"),
        )?;
        ensure(
            package["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            format!("missing package description in {member}"),
        )?;
    }
    for args in [
        &[
            "test",
            "--locked",
            "--workspace",
            "--all-targets",
            "--all-features",
        ][..],
        &["test", "--locked", "--workspace", "--doc", "--all-features"],
    ] {
        logged(&mut command(directory, "cargo", args))?;
    }
    logged(
        command(
            directory,
            "cargo",
            &[
                "doc",
                "--locked",
                "--workspace",
                "--all-features",
                "--no-deps",
            ],
        )
        .env("RUSTDOCFLAGS", "-D warnings"),
    )?;
    logged(
        command(
            directory,
            copy_self(directory)?,
            &["external-consumer", "--packages"],
        )
        .arg(directory),
    )?;
    let (cli, version) = cli.ok_or("missing liblivephoto-cli archive")?;
    let installed = directory.join("installed");
    logged(
        command(directory, "cargo", &["install", "--locked", "--path"])
            .arg(cli)
            .arg("--root")
            .arg(&installed)
            .arg("--offline"),
    )?;
    let result: Value = serde_json::from_slice(
        &output(&mut command(
            directory,
            installed.join("bin").join(executable("llp")),
            &["version"],
        ))?
        .stdout,
    )?;
    ensure(
        result["success"] == true
            && result["metadata"]["version"] == version
            && result["metadata"]["protocol"] == "LLP1",
        "installed CLI returned the wrong version",
    )?;
    ensure(
        source_identity(root)? == identity,
        "source identity changed while verifying crate archives",
    )?;
    let mut receipt = identity;
    for (key, value) in [
        ("archives", json!(hashes)),
        ("archive_vcs", json!(vcs)),
        ("tests", json!("passed")),
        ("rustdoc", json!("passed")),
        ("external_consumer", json!("passed")),
        ("installed_cli", json!("passed")),
        (
            "dependency_resolution",
            json!("patches to extracted .crate files; registry upload/download not exercised"),
        ),
    ] {
        receipt[key] = value;
    }
    let evidence = root.join("evidence/local/crate-packages");
    fs::create_dir_all(&evidence)?;
    write_json(&evidence.join("receipt.json"), &receipt)?;
    println!("{}", serde_json::to_string_pretty(&receipt)?);
    Ok(())
}
