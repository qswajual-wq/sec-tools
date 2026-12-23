//! Startup check for a newer release on GitHub.
//!
//! Asks `curl` where `releases/latest` redirects to and reads the tag from
//! that URL. This needs no HTTP or TLS code in the binary and no API quota.
//! Any failure (offline, no curl, no releases) simply means "no news".

use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;

pub const REPO: &str = "qswajual-wq/sec-tools";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Set this variable to any value to skip the check.
pub const OPT_OUT_ENV: &str = "SEC_TOOLS_NO_UPDATE_CHECK";

pub fn install_command() -> String {
    format!("curl -fsSL https://raw.githubusercontent.com/{REPO}/main/scripts/install.sh | sh")
}

/// Look up the latest release in the background. The receiver yields its
/// version once, and only when it is newer than the running binary.
pub fn spawn_check() -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    if std::env::var_os(OPT_OUT_ENV).is_none() {
        thread::spawn(move || {
            if let Some(latest) = latest_version().filter(|v| is_newer(v, CURRENT)) {
                let _ = tx.send(latest);
            }
        });
    }
    rx
}

/// Replace the running binary with release `version`, then start it again.
/// Runs outside the terminal UI: progress and errors go to the terminal.
pub fn install_and_restart(version: &str) -> Result<()> {
    println!("Updating sec-tools {CURRENT} -> {version} ...");
    let exe = install(version)
        .with_context(|| format!("update failed, nothing was changed. Update by hand with:\n  {}", install_command()))?;
    println!("Updated to {version}.");
    restart(&exe)
}

#[cfg(unix)]
fn restart(exe: &Path) -> Result<()> {
    use std::os::unix::process::CommandExt;
    // exec only returns when it failed.
    Err(Command::new(exe).exec()).with_context(|| format!("start {}", exe.display()))
}

#[cfg(not(unix))]
fn restart(_exe: &Path) -> Result<()> {
    println!("Run sec-tools again to use the new version.");
    Ok(())
}

fn install(version: &str) -> Result<PathBuf> {
    let mut exe = std::env::current_exe().context("find the running sec-tools binary")?;
    if cfg!(unix) {
        // Replace the real file when sec-tools was started through a symlink.
        exe = exe.canonicalize()?;
    }
    let dir = exe.parent().context("sec-tools binary has no parent directory")?;
    // Work next to the binary: the final rename then stays on one filesystem,
    // and a read-only install location fails here, before any download.
    let tmp = dir.join(format!(".sec-tools-update-{}", std::process::id()));
    fs::create_dir(&tmp).with_context(|| format!("no write access to {}", dir.display()))?;
    let res = download_and_swap(version, &exe, &tmp);
    let _ = fs::remove_dir_all(&tmp);
    res.map(|()| exe)
}

fn download_and_swap(version: &str, exe: &Path, tmp: &Path) -> Result<()> {
    let asset = asset_name()?;
    let url = format!("https://github.com/{REPO}/releases/download/v{version}/{asset}");
    let pkg = tmp.join(&asset);
    run(Command::new("curl").args(["-fL", "--progress-bar", "--max-time", "300", "-o"]).arg(&pkg).arg(&url))
        .with_context(|| format!("download {url}"))?;
    // bsdtar on Windows also unpacks .zip.
    run(Command::new("tar").arg("-xf").arg(&pkg).arg("-C").arg(tmp)).context("unpack the download")?;

    let new = tmp.join(exe.file_name().context("sec-tools binary has no file name")?);
    let new = if new.exists() { new } else { tmp.join(format!("sec-tools{}", std::env::consts::EXE_SUFFIX)) };
    // Make sure the download runs on this machine and is the promised version.
    let out = Command::new(&new).arg("--version").output().context("run the downloaded binary")?;
    let reported = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() || reported.split_whitespace().last() != Some(version) {
        bail!("downloaded binary reports {:?}, expected version {version}", reported.trim());
    }
    swap(&new, exe)
}

fn swap(new: &Path, exe: &Path) -> Result<()> {
    if cfg!(windows) {
        // A running .exe cannot be overwritten, but it can be moved aside.
        let old = exe.with_extension("old");
        let _ = fs::remove_file(&old);
        fs::rename(exe, &old).with_context(|| format!("move {} aside", exe.display()))?;
    }
    let res = fs::rename(new, exe).with_context(|| format!("replace {}", exe.display()));
    if res.is_err() && cfg!(windows) {
        // Put the old binary back so a failed update leaves a working install.
        let _ = fs::rename(exe.with_extension("old"), exe);
    }
    res
}

fn run(cmd: &mut Command) -> Result<()> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let status = cmd.stdin(Stdio::null()).status().with_context(|| format!("{name} is not installed"))?;
    if !status.success() {
        bail!("{name} failed ({status})");
    }
    Ok(())
}

/// Name of the release file built for this platform by the release workflow.
fn asset_name() -> Result<String> {
    use std::env::consts::{ARCH, OS};
    let (os, ext) = match OS {
        "linux" => ("unknown-linux-musl", "tar.gz"),
        "macos" => ("apple-darwin", "tar.gz"),
        "windows" => ("pc-windows-msvc", "zip"),
        other => bail!("no prebuilt sec-tools for {other}"),
    };
    if !matches!(ARCH, "x86_64" | "aarch64") {
        bail!("no prebuilt sec-tools for {ARCH}");
    }
    Ok(format!("sec-tools-{ARCH}-{os}.{ext}"))
}

fn latest_version() -> Option<String> {
    let url = format!("https://github.com/{REPO}/releases/latest");
    let sink = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = Command::new("curl")
        .args(["-fsSLI", "--max-time", "5", "-o", sink, "-w", "%{url_effective}", &url])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    version_from_url(&String::from_utf8_lossy(&out.stdout)).map(str::to_string)
}

/// `.../releases/tag/v0.1.2` -> `0.1.2`. A repo without releases redirects
/// to `.../releases`, which has no tag and yields `None`.
fn version_from_url(url: &str) -> Option<&str> {
    let (_, tag) = url.trim().rsplit_once("/releases/tag/")?;
    let version = tag.strip_prefix('v').unwrap_or(tag);
    parse(version).map(|_| version)
}

fn parse(version: &str) -> Option<Vec<u64>> {
    version.split('.').map(|part| part.parse().ok()).collect()
}

fn is_newer(latest: &str, current: &str) -> bool {
    match (parse(latest), parse(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_version_from_redirect_url() {
        let url = "https://github.com/o/r/releases/tag/v0.1.2\n";
        assert_eq!(version_from_url(url), Some("0.1.2"));
        assert_eq!(version_from_url("https://github.com/o/r/releases"), None);
        assert_eq!(version_from_url("https://github.com/o/r/releases/tag/nightly"), None);
    }

    #[test]
    fn compares_versions_numerically() {
        assert!(is_newer("0.1.2", "0.1.1"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.1", "0.1.1"));
        assert!(!is_newer("0.1.0", "0.1.1"), "a local build ahead of the release must not nag");
    }
}
