//! Startup check for a newer release on GitHub.
//!
//! Asks `curl` where `releases/latest` redirects to and reads the tag from
//! that URL. This needs no HTTP or TLS code in the binary and no API quota.
//! Any failure (offline, no curl, no releases) simply means "no news".

use anyhow::{bail, Context, Result};
use std::fs;
use std::io::{self, Read, Write};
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

/// What `install` does with the new binary before and after it is in place.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// Run the new binary to check its version, then put it in place.
    Real,
    /// Dev check (`--dry-run-update`): every step but running the new binary,
    /// whose path and hash are reported instead. The replaced binary is kept
    /// as `<name>.old`.
    Dry,
}

/// What an install did.
#[derive(Debug)]
pub struct Installed {
    /// The binary that was replaced, now holding the new version.
    pub exe: PathBuf,
    /// SHA-256 of the new binary, as hex.
    pub sha256: String,
    /// Where the replaced binary went, when it was kept.
    pub old: Option<PathBuf>,
}

/// Replace the running binary with release `version`, start the new one in
/// this terminal and end with its exit code. Runs outside the terminal UI:
/// progress and errors go to the terminal.
pub fn install_and_restart(version: &str) -> Result<()> {
    let mut out = io::stdout();
    writeln!(out, "Updating sec-tools {CURRENT} -> {version} ...")?;
    let done = install(version, Mode::Real, &mut out)
        .with_context(|| format!("update failed, nothing was changed. Update by hand with:\n  {}", install_command()))?;
    writeln!(out, "Updated to {version}. Starting it ...")?;
    let code = launch(&done.exe, &[])
        .with_context(|| format!("the new version is installed but did not start; run {} again", done.exe.display()))?;
    std::process::exit(code)
}

/// `--dry-run-update [VERSION]`: install release `version` (default: the
/// latest) over the running binary without ever running the new one.
pub fn dry_run_update(version: Option<String>, out: &mut dyn Write) -> Result<()> {
    let version = match version {
        Some(v) => v.trim().trim_start_matches('v').to_string(),
        None => latest_version().context("cannot find the latest release (offline, or curl missing?)")?,
    };
    if parse(&version).is_none() {
        bail!("not a version: {version:?}");
    }
    writeln!(out, "Dry run: install sec-tools {version} over {CURRENT}, without running the new binary.")?;
    let done = install(&version, Mode::Dry, out)?;
    writeln!(out, "New binary: {}", done.exe.display())?;
    writeln!(out, "SHA-256:    {}", done.sha256)?;
    if let Some(old) = &done.old {
        writeln!(out, "Old binary: {} (move it back to undo)", old.display())?;
    }
    Ok(())
}

/// Start `exe` in this terminal and wait for it to end: the new version
/// taking over from the old one. Returns its exit code, for the old version
/// to end with.
pub fn launch(exe: &Path, args: &[&str]) -> Result<i32> {
    let status = Command::new(exe).args(args).status().with_context(|| format!("start {}", exe.display()))?;
    Ok(status.code().unwrap_or(1))
}

fn install(version: &str, mode: Mode, log: &mut dyn Write) -> Result<Installed> {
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
    let res = download_and_swap(version, &exe, &tmp, mode, log);
    let _ = fs::remove_dir_all(&tmp);
    res
}

fn download_and_swap(version: &str, exe: &Path, tmp: &Path, mode: Mode, log: &mut dyn Write) -> Result<Installed> {
    let asset = asset_name()?;
    let base = format!("https://github.com/{REPO}/releases/download/v{version}");
    let url = format!("{base}/{asset}");
    let pkg = tmp.join(&asset);
    writeln!(log, "Downloading {url}")?;
    run(Command::new("curl").args(["-fL", "--progress-bar", "--max-time", "300", "-o"]).arg(&pkg).arg(&url))
        .with_context(|| format!("download {url}"))?;

    match expected_sha256(&format!("{url}.sha256"), tmp)? {
        Some(want) => {
            let got = sha256_file(&pkg)?;
            if got != want {
                bail!("{asset} is damaged: SHA-256 {got}, the release says {want}");
            }
            writeln!(log, "Checksum OK: {got}")?;
        }
        // Releases made before checksums were added publish none.
        None => writeln!(log, "No checksum published for v{version}: not checked")?,
    }

    // bsdtar on Windows also unpacks .zip.
    run(Command::new("tar").arg("-xf").arg(&pkg).arg("-C").arg(tmp)).context("unpack the download")?;
    let new = tmp.join(exe.file_name().context("sec-tools binary has no file name")?);
    let new = if new.exists() { new } else { tmp.join(format!("sec-tools{}", std::env::consts::EXE_SUFFIX)) };
    if !new.is_file() {
        bail!("the download holds no sec-tools binary");
    }
    let sha256 = sha256_file(&new)?;

    match mode {
        // Make sure the download runs on this machine and is the promised version.
        Mode::Real => check_version(&new, version)?,
        Mode::Dry => writeln!(log, "Unpacked {} (not run: dry run)", new.display())?,
    }
    let old = swap(&new, exe, mode == Mode::Dry)?;
    writeln!(log, "Replaced {}", exe.display())?;
    Ok(Installed { exe: exe.to_path_buf(), sha256, old })
}

fn check_version(new: &Path, version: &str) -> Result<()> {
    let out = Command::new(new).arg("--version").output().context("run the downloaded binary")?;
    let reported = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() || !reports_version(&reported, version) {
        bail!("downloaded binary reports {:?}, expected version {version}", reported.trim());
    }
    Ok(())
}

/// `sec-tools 0.1.12` reports version `0.1.12`.
fn reports_version(stdout: &str, version: &str) -> bool {
    stdout.split_whitespace().last() == Some(version)
}

/// The checksum the release publishes next to the asset, or `None` when it
/// publishes none (HTTP 404).
fn expected_sha256(url: &str, tmp: &Path) -> Result<Option<String>> {
    let file = tmp.join("checksum.sha256");
    let out = Command::new("curl")
        .args(["-sSL", "--max-time", "60", "-w", "%{http_code}", "-o"])
        .arg(&file)
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .context("curl is not installed")?;
    let code = String::from_utf8_lossy(&out.stdout);
    match code.trim() {
        "404" => Ok(None),
        "200" => {
            let text = fs::read_to_string(&file).with_context(|| format!("read {}", file.display()))?;
            parse_checksum(&text).map(Some).with_context(|| format!("{url} holds no SHA-256"))
        }
        other => bail!("download {url}: HTTP {other} {}", String::from_utf8_lossy(&out.stderr).trim()),
    }
}

/// The hash out of a `sha256sum` line: `<64 hex digits>  <file name>`.
fn parse_checksum(text: &str) -> Option<String> {
    let hex = text.split_whitespace().next()?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hex.to_ascii_lowercase())
}

fn sha256_file(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut file = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0; 64 * 1024];
    loop {
        let n = file.read(&mut buf).with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Put `new` in place of `exe`. The replaced binary is kept as `<name>.old`
/// when `keep` is set, and always on Windows, where a running .exe cannot be
/// overwritten but can be moved aside. Returns where it went, if kept.
fn swap(new: &Path, exe: &Path, keep: bool) -> Result<Option<PathBuf>> {
    let keep = keep || cfg!(windows);
    let old = exe.with_extension("old");
    if keep {
        let _ = fs::remove_file(&old);
        fs::rename(exe, &old).with_context(|| format!("move {} aside", exe.display()))?;
    }
    if let Err(e) = fs::rename(new, exe) {
        if keep {
            // Put the old binary back so a failed update leaves a working install.
            let _ = fs::rename(&old, exe);
        }
        return Err(e).with_context(|| format!("replace {}", exe.display()));
    }
    Ok(keep.then_some(old))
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

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sec-tools-update-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A program found on every machine, standing in for the new version. On
    /// Windows it is Microsoft's own signed cmd.exe, so Smart App Control lets
    /// it run. Called with these arguments it ends with exit code 7.
    fn signed_stand_in() -> (PathBuf, [&'static str; 2]) {
        if cfg!(windows) {
            let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
            (PathBuf::from(root).join("System32").join("cmd.exe"), ["/C", "exit 7"])
        } else {
            (PathBuf::from("/bin/sh"), ["-c", "exit 7"])
        }
    }

    #[test]
    fn launch_runs_the_new_binary_and_hands_back_its_exit_code() {
        let (exe, args) = signed_stand_in();
        assert_eq!(launch(&exe, &args).unwrap(), 7);
        let err = launch(Path::new("/no/such/sec-tools"), &[]).unwrap_err();
        assert!(format!("{err:#}").contains("start /no/such/sec-tools"), "{err:#}");
    }

    #[test]
    fn the_swapped_in_binary_is_the_one_that_starts() {
        let dir = temp("swap-run");
        let exe = dir.join(format!("sec-tools{}", std::env::consts::EXE_SUFFIX));
        fs::write(&exe, b"old version").unwrap();
        let (stand_in, args) = signed_stand_in();
        let new = dir.join("unpacked").join(exe.file_name().unwrap());
        fs::create_dir_all(new.parent().unwrap()).unwrap();
        fs::copy(&stand_in, &new).unwrap();

        let old = swap(&new, &exe, true).unwrap().expect("kept when asked");
        assert_eq!(fs::read(&old).unwrap(), b"old version");
        assert!(!new.exists());
        assert_eq!(sha256_file(&exe).unwrap(), sha256_file(&stand_in).unwrap());
        assert_eq!(launch(&exe, &args).unwrap(), 7, "the old path now starts the new binary");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn swap_keeps_the_old_binary_only_when_asked_or_on_windows() {
        let dir = temp("swap");
        let (exe, new) = (dir.join("sec-tools"), dir.join("new"));
        fs::write(&exe, b"old").unwrap();
        fs::write(&new, b"new").unwrap();
        let old = swap(&new, &exe, false).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(old.is_some(), cfg!(windows));

        let err = swap(&dir.join("missing"), &exe, true).unwrap_err();
        assert!(format!("{err:#}").contains("replace"), "{err:#}");
        assert_eq!(fs::read(&exe).unwrap(), b"new", "a failed swap leaves the binary in place");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hashes_and_checksum_lines() {
        let dir = temp("hash");
        let file = dir.join("abc");
        fs::write(&file, b"abc").unwrap();
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_file(&file).unwrap(), abc);
        assert_eq!(parse_checksum(&format!("{}  sec-tools.zip\r\n", abc.to_uppercase())).as_deref(), Some(abc));
        assert_eq!(parse_checksum("not a hash  sec-tools.zip"), None);
        assert_eq!(parse_checksum(""), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_the_version_a_binary_reports() {
        assert!(reports_version("sec-tools 0.1.12\n", "0.1.12"));
        assert!(!reports_version("sec-tools 0.1.11\n", "0.1.12"));
        assert!(!reports_version("", "0.1.12"));
    }
}
