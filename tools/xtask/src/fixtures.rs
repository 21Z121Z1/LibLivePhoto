use crate::sha256;
use crate::support::{command, ensure, json_array, json_str, read_json, Result};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

const BYTE_BUDGET: u64 = 128 * 1024 * 1024;

fn url_path(relative: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for byte in relative.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            write!(&mut encoded, "%{byte:02X}").expect("formatting into String");
        }
    }
    encoded
}

pub fn download(root: &Path, url: &str, max: u64, user_agent: Option<&str>) -> Result<Vec<u8>> {
    let mut curl = command(
        root,
        "curl",
        &[
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "60",
        ],
    );
    if let Some(agent) = user_agent {
        curl.args(["--user-agent", agent]);
    }
    let mut child = curl
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().ok_or("curl stdout missing")?;
    let mut bytes = Vec::new();
    let read = stdout.take(max + 1).read_to_end(&mut bytes);
    if read.is_err() || bytes.len() as u64 > max {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    ensure(bytes.len() as u64 <= max, "fixture exceeds byte budget")?;
    ensure(status.success(), format!("curl exited {status}: {url}"))?;
    Ok(bytes)
}

pub fn run(
    root: &Path,
    cache: Option<PathBuf>,
    manifest: Option<PathBuf>,
    fetch: bool,
) -> Result<()> {
    let cache = cache.unwrap_or_else(|| root.join("fixtures/cache"));
    let manifest = manifest.unwrap_or_else(|| root.join("fixtures/manifest.json"));
    let manifest = read_json(&manifest)?;
    let fixtures = json_array(&manifest, "fixtures")?;
    for fixture in fixtures {
        let relative = json_str(fixture, "path")?;
        ensure(
            !relative.contains(['\\', ':'])
                && Path::new(relative)
                    .components()
                    .all(|part| matches!(part, Component::Normal(_))),
            format!("fixture path must be relative to the cache: {relative}"),
        )?;
        let path = cache.join(relative);
        let expected = json_str(fixture, "sha256")?;
        let mismatch = || format!("fixture identity mismatch: {relative}");
        if !path.try_exists()? && fetch {
            let repository = json_str(&manifest, "repository")?;
            let revision = json_str(&manifest, "revision")?;
            let prefix = if repository == "21Z121Z1/XDRemux" {
                "fixtures/"
            } else {
                ""
            };
            let url = format!(
                "https://raw.githubusercontent.com/{repository}/{revision}/{}",
                url_path(&format!("{prefix}{relative}"))
            );
            let data = download(root, &url, BYTE_BUDGET, Some("Python-urllib/3"))?;
            ensure(sha256::bytes(&data) == expected, mismatch())?;
            fs::create_dir_all(path.parent().ok_or("fixture has no parent directory")?)?;
            fs::write(&path, data)?;
        }
        ensure(sha256::file(&path)? == expected, mismatch())?;
    }
    println!("verified {} public fixture identities", fixtures.len());
    Ok(())
}
