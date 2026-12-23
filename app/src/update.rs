//! Startup check for a newer release on GitHub.
//!
//! Asks `curl` where `releases/latest` redirects to and reads the tag from
//! that URL. This needs no HTTP or TLS code in the binary and no API quota.
//! Any failure (offline, no curl, no releases) simply means "no news".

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
