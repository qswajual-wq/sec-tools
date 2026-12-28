//! Check the login password of the current user.
//!
//! `unix_chkpwd` is the helper PAM itself uses. It may read /etc/shadow, but
//! only answers for the user who calls it, so no root and no libpam is needed.

use anyhow::{bail, Context, Result};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

const HELPERS: &[&str] = &["/usr/sbin/unix_chkpwd", "/sbin/unix_chkpwd", "/usr/bin/unix_chkpwd"];
/// PAM_AUTH_ERR: the password is wrong.
const WRONG: i32 = 7;

pub fn verify(password: &str) -> Result<bool> {
    let helper = HELPERS
        .iter()
        .find(|p| Path::new(p).exists())
        .context("cannot check the password: unix_chkpwd (part of PAM) is not on this machine")?;
    let id = Command::new("id").arg("-un").output().context("cannot run id")?;
    let user = String::from_utf8_lossy(&id.stdout).trim().to_string();
    let mut child = Command::new(helper)
        .args([user.as_str(), "nonull"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("cannot run {helper}"))?;
    // The helper reads up to a NUL byte; anything after it would be ignored.
    let clean = password.split('\0').next().unwrap_or_default();
    let mut stdin = child.stdin.take().context("no stdin")?;
    // A helper that already gave up closes the pipe; its exit code tells why.
    let _ = stdin.write_all(clean.as_bytes()).and_then(|()| stdin.write_all(b"\0"));
    drop(stdin);
    match child.wait()?.code() {
        Some(0) => Ok(true),
        Some(WRONG) => Ok(false),
        code => bail!("this machine could not check the password of {user} (unix_chkpwd exit code {code:?})"),
    }
}
