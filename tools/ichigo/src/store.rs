//! The saved login (access cookie and refresh token): `<config dir>/sec-tools/ichigo-cookie`, readable
//! only by the owner, next to the login that `auth` keeps.

use anyhow::{Context, Result};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Overrides the directory the file lives in (shared with `auth`).
pub const CONFIG_DIR_ENV: &str = "SEC_TOOLS_CONFIG_DIR";

pub fn path() -> Result<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = match var(CONFIG_DIR_ENV) {
        Some(dir) => dir,
        None => {
            let base = if cfg!(windows) {
                var("APPDATA")
            } else {
                var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))
            };
            base.context("cannot find a config directory (HOME is not set)")?.join("sec-tools")
        }
    };
    Ok(dir.join("ichigo-cookie"))
}

/// Write the cookie so that a reader sees the old file or the new one,
/// never a half-written one. Nothing is written when it is already there.
pub fn save_to(path: &Path, cookie: &str) -> Result<()> {
    let text = format!("{cookie}\n");
    if fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    let parent = path.parent().context("bad cookie path")?;
    fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let written = opts
        .open(&temp)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&temp, path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written.with_context(|| format!("cannot write {}", path.display()))
}

pub fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("cannot remove {}", path.display()))
        }
        _ => Ok(()),
    }
}
