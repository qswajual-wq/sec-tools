//! Log in to api-services and keep the bearer token on this machine.
//!
//! `login` listens on a loopback port and opens the web login page with
//! `?redirect_uri=http://127.0.0.1:<port>/callback&state=<random>`. After the
//! PIN is accepted the page form-POSTs the token to that address. The PIN is
//! never typed into this program.
//!
//! API calls go through `curl`, like the update check, so the binary carries
//! no HTTP client or TLS code.

mod callback;
mod store;

use anyhow::{bail, Context, Result};
use std::io::Write;
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub use store::Credentials;

pub const DEFAULT_API_URL: &str = "https://api-services.hostless.app";
/// The web login page (the adz-tool `/login` route). `--url` and
/// `LOGIN_URL_ENV` override it.
pub const DEFAULT_LOGIN_URL: &str = "https://adz-tool.vercel.app/login";
pub const LOGIN_URL_ENV: &str = "SEC_TOOLS_LOGIN_URL";
pub const API_URL_ENV: &str = "SEC_TOOLS_API_URL";

pub struct LoginOpts {
    /// Web login page; `None` falls back to the environment, then the default.
    pub login_url: Option<String>,
    pub timeout: Duration,
    pub open_browser: bool,
    /// Fail at once when no browser can be started, instead of waiting for
    /// the user to open the printed link (used where the link is not visible).
    pub require_browser: bool,
}

pub fn api_url() -> String {
    env(API_URL_ENV).unwrap_or_else(|| DEFAULT_API_URL.to_string()).trim_end_matches('/').to_string()
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn login_url(explicit: Option<&str>) -> Result<String> {
    let url = explicit
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .or_else(|| env(LOGIN_URL_ENV))
        .unwrap_or_else(|| DEFAULT_LOGIN_URL.to_string());
    if url.is_empty() {
        bail!("no login page configured: pass --url https://<web app>/login or set {LOGIN_URL_ENV}");
    }
    // The PIN is typed on that page, so it must not travel in clear text.
    let local = ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|p| url.strip_prefix(p).is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/'])));
    if !url.starts_with("https://") && !local {
        bail!("login page must be an https:// address: {url}");
    }
    Ok(url)
}

/// Browser login: wait for the web page to hand the token over, then save it.
pub fn run_login(opts: &LoginOpts, out: &mut dyn Write, err: &mut dyn Write) -> Result<()> {
    let page = login_url(opts.login_url.as_deref())?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).context("cannot listen on 127.0.0.1")?;
    let port = listener.local_addr()?.port();
    let state = random_hex(32)?;
    let redirect = format!("http://127.0.0.1:{port}{}", callback::PATH);
    let sep = if page.contains('?') { '&' } else { '?' };
    let url = format!("{page}{sep}redirect_uri={}&state={state}", callback::percent_encode(&redirect));

    writeln!(out, "Open this link to log in:\n  {url}")?;
    if opts.open_browser {
        if let Err(e) = open_browser(&url) {
            if opts.require_browser {
                bail!("could not open a browser ({e}); run `sec-tools auth login` in a shell instead");
            }
            writeln!(err, "Could not open a browser ({e}); open the link by hand.")?;
        }
    }
    writeln!(out, "Waiting for the login on 127.0.0.1:{port} (up to {}s)...", opts.timeout.as_secs())?;
    out.flush()?;

    let creds = callback::wait(&listener, &state, Instant::now() + opts.timeout)?;
    let path = store::save(&creds)?;
    writeln!(out, "Logged in as {}. Token saved to {}", creds.username, path.display())?;
    if !creds.expires_at.is_empty() {
        writeln!(out, "Token expires at {}", creds.expires_at)?;
    }
    Ok(())
}

/// Manual login: the token was copied from the web page. It is checked
/// against the server before it is saved.
pub fn run_paste(token: &str, out: &mut dyn Write, _err: &mut dyn Write) -> Result<()> {
    let token = token.trim();
    if !store::valid_token(token) {
        bail!("that does not look like a token");
    }
    let (status, body) = api("GET", "/auth/me", token)?;
    match status {
        200 => {}
        401 => bail!("the server rejected this token (wrong or expired)"),
        _ => bail!("server answered HTTP {status}: {}", body.trim()),
    }
    let creds = Credentials {
        token: token.to_string(),
        username: json_string(&body, "username").unwrap_or_else(|| "unknown".to_string()),
        expires_at: String::new(),
    };
    let path = store::save(&creds)?;
    writeln!(out, "Logged in as {}. Token saved to {}", creds.username, path.display())?;
    Ok(())
}

/// Report who is logged in, asking the server whether the token still works.
pub fn run_status(out: &mut dyn Write, _err: &mut dyn Write) -> Result<()> {
    let Some(creds) = store::load()? else {
        bail!("not logged in; run `sec-tools auth login`");
    };
    let (status, body) = api("GET", "/auth/me", &creds.token)?;
    match status {
        200 => {
            let user = json_string(&body, "username").unwrap_or(creds.username);
            writeln!(out, "Logged in as {user}")?;
            if !creds.expires_at.is_empty() {
                writeln!(out, "Token expires at {}", creds.expires_at)?;
            }
            Ok(())
        }
        401 => bail!("the saved token is no longer valid; run `sec-tools auth login`"),
        _ => bail!("server answered HTTP {status}: {}", body.trim()),
    }
}

/// Revoke the token on the server and forget it locally. The local copy is
/// removed even when the server cannot be reached.
pub fn run_logout(out: &mut dyn Write, err: &mut dyn Write) -> Result<()> {
    let Some(creds) = store::load()? else {
        writeln!(out, "Not logged in.")?;
        return Ok(());
    };
    match api("POST", "/auth/logout", &creds.token) {
        Ok((200 | 401, _)) => {}
        Ok((status, _)) => writeln!(err, "Warning: server answered HTTP {status}; the token may still be valid there.")?,
        Err(e) => writeln!(err, "Warning: could not reach the server ({e:#}); the token may still be valid there.")?,
    }
    store::delete()?;
    writeln!(out, "Logged out.")?;
    Ok(())
}

/// What is known about the saved login without involving the user.
#[derive(Debug, PartialEq)]
pub enum Session {
    Valid { username: String },
    /// No usable token on this machine.
    Missing,
    /// The server no longer accepts the saved token.
    Expired,
    /// Could not find out (offline, server error): the reason.
    Unknown(String),
}

/// Check the saved token against the server, waiting at most `timeout`.
pub fn session(timeout: Duration) -> Session {
    let creds = match store::load() {
        Ok(Some(creds)) => creds,
        Ok(None) => return Session::Missing,
        Err(e) => return Session::Unknown(format!("{e:#}")),
    };
    match api_within("GET", "/auth/me", &creds.token, timeout) {
        Ok((200, body)) => Session::Valid { username: json_string(&body, "username").unwrap_or(creds.username) },
        Ok((401, _)) => Session::Expired,
        Ok((status, _)) => Session::Unknown(format!("server answered HTTP {status}")),
        Err(e) => Session::Unknown(format!("{e:#}")),
    }
}

/// Name stored with the saved token; no server call.
pub fn saved_username() -> Option<String> {
    store::load().ok().flatten().map(|c| c.username).filter(|u| !u.is_empty())
}

/// The saved token, for other tools that call the API.
pub fn saved_token() -> Result<Option<String>> {
    Ok(store::load()?.map(|c| c.token))
}

/// Call the API with the bearer token. The token goes to curl through a
/// config on stdin, so it never shows up in the process list.
fn api(method: &str, path: &str, token: &str) -> Result<(u16, String)> {
    api_within(method, path, token, Duration::from_secs(15))
}

fn api_within(method: &str, path: &str, token: &str, timeout: Duration) -> Result<(u16, String)> {
    if !store::valid_token(token) {
        bail!("the saved token is malformed; run `sec-tools auth login`");
    }
    let url = format!("{}{path}", api_url());
    let mut child = Command::new("curl")
        .args(["-sS", "--max-time", &timeout.as_secs().max(1).to_string(), "-X", method, "-K", "-", "-w", "\n%{http_code}", &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("cannot run curl")?;
    let config = format!("header = \"Authorization: Bearer {token}\"\n");
    child.stdin.take().context("curl stdin")?.write_all(config.as_bytes())?;
    let res = child.wait_with_output()?;
    if !res.status.success() {
        bail!("cannot reach {url}: {}", String::from_utf8_lossy(&res.stderr).trim());
    }
    let text = String::from_utf8_lossy(&res.stdout);
    let (body, code) = text.rsplit_once('\n').context("unexpected curl output")?;
    Ok((code.trim().parse().context("unexpected curl output")?, body.to_string()))
}

/// Value of a top-level string field in a small JSON object. Enough for
/// `{"username": "..."}`; anything unusual yields `None`.
fn json_string(body: &str, key: &str) -> Option<String> {
    let rest = &body[body.find(&format!("\"{key}\""))? + key.len() + 2..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut value = String::new();
    let mut chars = rest.chars();
    loop {
        match chars.next()? {
            '"' => break,
            '\\' => match chars.next()? {
                c @ ('"' | '\\' | '/') => value.push(c),
                _ => return None,
            },
            c => value.push(c),
        }
    }
    Some(store::clean(&value)).filter(|v| !v.is_empty())
}

fn random_hex(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| anyhow::anyhow!("no secure random source: {e}"))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

fn open_browser(url: &str) -> std::io::Result<()> {
    let mut cmd = if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(windows) {
        // Not `cmd /C start`: cmd would treat the `&` in the URL as a separator.
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        Command::new("xdg-open")
    };
    cmd.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_page_must_be_https_or_loopback() {
        assert!(login_url(Some("https://example.com/login")).is_ok());
        assert!(login_url(Some("http://localhost:5173/login")).is_ok());
        assert!(login_url(Some("http://127.0.0.1:5173/login")).is_ok());
        assert!(login_url(Some("http://example.com/login")).is_err());
        assert!(login_url(Some("http://localhost.evil.com/login")).is_err());
        assert!(login_url(Some("http://127.0.0.1.evil.com/login")).is_err());
    }

    #[test]
    fn reads_username_from_json() {
        assert_eq!(json_string(r#"{"username":"Quang"}"#, "username").as_deref(), Some("Quang"));
        assert_eq!(json_string(r#"{ "username" : "a\"b" }"#, "username").as_deref(), Some("a\"b"));
        assert_eq!(json_string(r#"{"detail":"x"}"#, "username"), None);
        assert_eq!(json_string(r#"{"username":null}"#, "username"), None);
    }

    #[test]
    fn state_is_long_and_differs_each_time() {
        let (a, b) = (random_hex(32).unwrap(), random_hex(32).unwrap());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }
}
