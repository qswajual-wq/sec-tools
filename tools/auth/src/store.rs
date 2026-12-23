//! The saved login: one `key=value` per line in `<config dir>/sec-tools/credentials`,
//! readable only by the owner.

use anyhow::{Context, Result};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Overrides the directory the credentials file lives in.
pub const CONFIG_DIR_ENV: &str = "SEC_TOOLS_CONFIG_DIR";

#[derive(Debug, PartialEq, Clone)]
pub struct Credentials {
    pub token: String,
    pub username: String,
    /// ISO 8601 as sent by the server; empty when unknown.
    pub expires_at: String,
}

/// Tokens are URL-safe base64. Checking the alphabet keeps anything else
/// (quotes, line breaks) out of the credentials file and the curl config.
pub fn valid_token(token: &str) -> bool {
    (16..=512).contains(&token.len())
        && token.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.~+/=".contains(&b))
}

/// Drop control characters so a value always stays on its own line.
pub fn clean(value: &str) -> String {
    value.chars().filter(|c| !c.is_control()).take(200).collect::<String>().trim().to_string()
}

fn dir() -> Result<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(d) = var(CONFIG_DIR_ENV) {
        return Ok(d);
    }
    let base = if cfg!(windows) {
        var("APPDATA")
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))
    };
    Ok(base.context("cannot find a config directory (HOME is not set)")?.join("sec-tools"))
}

pub fn save(creds: &Credentials) -> Result<PathBuf> {
    let path = dir()?.join("credentials");
    save_to(&path, creds)?;
    Ok(path)
}

pub fn load() -> Result<Option<Credentials>> {
    load_from(&dir()?.join("credentials"))
}

pub fn delete() -> Result<()> {
    match fs::remove_file(dir()?.join("credentials")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).context("cannot remove the saved token"),
        _ => Ok(()),
    }
}

fn save_to(path: &Path, creds: &Credentials) -> Result<()> {
    let parent = path.parent().context("bad credentials path")?;
    fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        opts.mode(0o600);
        // An older file may have been created with wider permissions.
        if path.exists() {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
    }
    let mut file = opts.open(path).with_context(|| format!("cannot write {}", path.display()))?;
    write!(
        file,
        "token={}\nusername={}\nexpires_at={}\n",
        creds.token,
        clean(&creds.username),
        clean(&creds.expires_at)
    )?;
    Ok(())
}

fn load_from(path: &Path) -> Result<Option<Credentials>> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v.to_string()))
            .unwrap_or_default()
    };
    let creds = Credentials { token: field("token"), username: field("username"), expires_at: field("expires_at") };
    Ok(valid_token(&creds.token).then_some(creds))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sec-tools-auth-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join("credentials")
    }

    #[test]
    fn saves_and_loads_credentials() {
        let path = temp("roundtrip");
        assert_eq!(load_from(&path).unwrap(), None);
        let creds = Credentials {
            token: "abcDEF123_-abcDEF123_-".into(),
            username: "Quang".into(),
            expires_at: "2026-12-30T09:00:00+00:00".into(),
        };
        save_to(&path, &creds).unwrap();
        assert_eq!(load_from(&path).unwrap(), Some(creds));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn a_username_cannot_inject_a_line() {
        let path = temp("inject");
        let creds = Credentials {
            token: "abcDEF123_-abcDEF123_-".into(),
            username: "eve\ntoken=stolenstolenstolen".into(),
            expires_at: String::new(),
        };
        save_to(&path, &creds).unwrap();
        assert_eq!(load_from(&path).unwrap().unwrap().token, creds.token);
    }

    #[test]
    fn rejects_malformed_tokens() {
        assert!(valid_token("mF_9.B5f-4.1JqM-abcdef"));
        assert!(!valid_token("short"));
        assert!(!valid_token("has space in the token value"));
        assert!(!valid_token("quote\"in-the-token-value"));
        assert!(!valid_token("line\nbreak-in-the-token-value"));
    }
}
