//! Upload zip files to ichigo.moe for translation.
//!
//! This follows what the site's own upload page does: start an upload, send
//! the file in chunks, finish it, then wait for the translation job before
//! the next file starts. Requests go through `curl`, like the rest of
//! sec-tools. The access cookie reaches curl through a config on stdin, so it
//! never shows up in the process list. It is kept for the next run in a file
//! only the owner can read, until it expires or the site refuses it.

mod store;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_URL: &str = "https://ichigo.moe";
/// Another server to talk to, for testing.
pub const URL_ENV: &str = "SEC_TOOLS_ICHIGO_URL";
/// Where the command line looks for the access cookie before asking for it.
pub const COOKIE_ENV: &str = "ICHIGO_ACCESS_COOKIE";
pub const DEFAULT_LANG: &str = "vi";
/// Minutes between the end of one batch folder and the start of the next.
pub const DEFAULT_WAIT_MINUTES: u64 = 65;

/// Written next to uploaded zips, so a second run does not upload them again.
const MARKER: &str = ".ichigo-uploaded";
const AGENT: &str = "sec-tools";
const API: &str = "/translate/as-reader-format";
/// Smallest piece a failing upload is cut down to.
const MIN_CHUNK: u64 = 256 * 1024;

/// A checked access cookie, the target language, and the pause between batches.
pub struct UploadOpts {
    cookie: String,
    lang: String,
    gap: Duration,
}

impl UploadOpts {
    /// `cookie` may be the bare value, `access_cookie=...`, or the whole
    /// `Cookie:` header copied from the browser. `gap` is how long to wait
    /// after the zips of one folder before uploading those of the next.
    pub fn new(cookie: &str, lang: &str, gap: Duration) -> Result<Self> {
        let lang = lang.trim();
        let lang = if lang.is_empty() { DEFAULT_LANG } else { lang };
        if lang.len() > 12 || !lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            bail!("Language must be a code like vi or en, not {lang:?}");
        }
        Ok(UploadOpts { cookie: parse_cookie(cookie)?, lang: lang.to_string(), gap })
    }

    /// Keep the access cookie for the next run.
    pub fn save(&self) -> Result<()> {
        store::save_to(&store::path()?, &self.cookie)
    }
}

/// The access cookie kept from an earlier run, while it is still valid. One
/// that has expired (or is damaged) is removed and nothing is returned.
pub fn saved_cookie() -> Option<String> {
    saved_in(&store::path().ok()?)
}

fn saved_in(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let cookie = parse_cookie(&raw).ok();
    if cookie.is_none() {
        let _ = store::remove(path);
    }
    cookie
}

/// Remove the saved access cookie from this machine.
pub fn forget_cookie() -> Result<()> {
    store::remove(&store::path()?)
}

/// The site did not accept the access cookie.
#[derive(Debug)]
struct Refused(u16);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "the site refused the access cookie (HTTP {}): it is wrong or has expired; copy a fresh one from the browser",
            self.0
        )
    }
}

impl std::error::Error for Refused {}

fn parse_cookie(raw: &str) -> Result<String> {
    let raw = raw.trim().trim_matches(['"', '\'']);
    let value = match raw.find("access_cookie=") {
        Some(at) => raw[at + "access_cookie=".len()..].split(';').next().unwrap_or("").trim(),
        None => raw,
    };
    if value.is_empty() {
        bail!("the access cookie is empty");
    }
    let parts: Vec<&str> = value.split('.').collect();
    let shaped = parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    if !shaped {
        bail!("this does not look like the access_cookie value (three parts separated by dots: eyJ... . eyJ... . ...)");
    }
    // The middle part says what the token is for and until when it is valid.
    if let Some(claims) = b64url(parts[1]).and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
        if claims["type"] == "refresh" {
            bail!("this is the refresh_token_cookie; paste the value of access_cookie instead");
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if claims["exp"].as_u64().is_some_and(|exp| exp <= now) {
            bail!("this access cookie has expired; log in to ichigo.moe again and copy the new one");
        }
    }
    Ok(value.to_string())
}

fn b64url(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The site's upload page sends a 40-digit hash describing the browser. This
/// client is not a browser, so it sends the same kind of hash of what it is:
/// its name, the system, and the non-secret middle part of the access cookie.
/// The value stays the same from run to run.
fn fingerprint(cookie: &str) -> String {
    let claims = cookie.split('.').nth(1).unwrap_or("");
    hash40(&format!("sec-tools-{}-{}-{claims}", std::env::consts::OS, std::env::consts::ARCH))
}

fn hash40(text: &str) -> String {
    let djb = |s: &[u8]| s.iter().fold(5381u32, |h, b| h.wrapping_mul(33) ^ u32::from(*b));
    let bytes = text.as_bytes();
    let mut out = format!("{:08x}", djb(bytes));
    let part = bytes.len().div_ceil(4);
    for i in 0..4 {
        let slice = bytes.get((i * part).min(bytes.len())..((i + 1) * part).min(bytes.len())).unwrap_or(&[]);
        out.push_str(&format!("{:08x}", djb(slice)));
    }
    out
}

/// Zip files named by `inputs`: a zip itself, the zips inside a folder, and
/// the zips one level further down (the batch folders `zipsort pack` makes).
pub fn collect(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for p in inputs {
        if p.is_file() {
            out.push(p.clone());
        } else if p.is_dir() {
            let (mut zips, mut dirs) = (Vec::new(), Vec::new());
            for entry in fs::read_dir(p).with_context(|| format!("read dir {}", p.display()))? {
                let path = entry?.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if is_zip(&path) {
                    zips.push(path);
                }
            }
            zips.sort();
            dirs.sort();
            out.extend(zips);
            for dir in dirs {
                let mut inner: Vec<PathBuf> = fs::read_dir(&dir)
                    .with_context(|| format!("read dir {}", dir.display()))?
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|f| f.is_file() && is_zip(f))
                    .collect();
                inner.sort();
                out.extend(inner);
            }
        } else {
            bail!("not found: {}", p.display());
        }
    }
    Ok(out)
}

fn is_zip(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

/// Upload the zips one after the other, waiting for each translation to
/// finish before the next upload, as the site's upload page does. Zips that
/// an earlier run already uploaded are skipped. The zips of one folder form a
/// batch; between two batches the upload pauses for the time set in `opts`.
pub fn run_upload(zips: &[PathBuf], opts: &UploadOpts, out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    let base = match std::env::var(URL_ENV) {
        Ok(url) if !url.trim().is_empty() => url.trim().trim_end_matches('/').to_string(),
        _ => DEFAULT_URL.to_string(),
    };
    let local = ["http://127.0.0.1", "http://localhost"].iter().any(|p| base.starts_with(p));
    if !base.starts_with("https://") && !local {
        bail!("{URL_ENV} must be an https:// address");
    }
    let res = upload_all(&base, Duration::from_secs(1), zips, opts, out, stop);
    if res.as_ref().is_err_and(|e| e.downcast_ref::<Refused>().is_some()) {
        // Do not offer a cookie again that the site no longer takes.
        let _ = forget_cookie();
    }
    res
}

/// `tick` is the unit all waits are counted in: one second, less in tests.
fn upload_all(
    base: &str,
    tick: Duration,
    zips: &[PathBuf],
    opts: &UploadOpts,
    out: &mut dyn Write,
    stop: &AtomicBool,
) -> Result<()> {
    if zips.is_empty() {
        bail!("no .zip files to upload");
    }
    let mut client = Client::new(base, &opts.cookie, tick);
    let host = base.split("://").nth(1).unwrap_or(base);
    writeln!(out, "Uploading {} zips to {host}, translating to {}. One at a time.", zips.len(), opts.lang)?;

    let (mut uploaded, mut before, mut failed) = (0, 0, 0);
    let mut fatal = None;
    // The folder being worked on, when the last upload in it ended, and the
    // same for the folders before it: the pause counts from there.
    let mut folder = None;
    let (mut ended, mut earlier): (Option<SystemTime>, Option<SystemTime>) = (None, None);
    for (i, zip) in zips.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if folder != zip.parent() {
            folder = zip.parent();
            earlier = earlier.max(ended.take());
        }
        let label = label(zip);
        if let Some(job) = uploaded_before(zip) {
            writeln!(out, "[{}/{}] {label}: already uploaded (job {job}), skipped", i + 1, zips.len())?;
            before += 1;
            // An earlier run did it; the list of uploads was last written then.
            ended = ended.max(fs::metadata(marker(zip)).and_then(|m| m.modified()).ok());
            continue;
        }
        let since = earlier.take().and_then(|t| t.elapsed().ok()).unwrap_or(Duration::MAX);
        if since < opts.gap && !pause_between(opts.gap - since, &batch_name(zip), out, stop)? {
            break;
        }
        let size = fs::metadata(zip).map(|m| m.len()).unwrap_or(0);
        writeln!(out, "[{}/{}] {label}  ({})", i + 1, zips.len(), human(size))?;
        match client.upload_and_wait(zip, &opts.lang, out, stop) {
            Ok(job) if job.status == "error" => {
                // Not kept as uploaded: a later run may try this zip again.
                forget(zip);
                failed += 1;
                writeln!(out, "    the site could not translate this file (job {})", job.id)?;
            }
            Ok(job) => {
                uploaded += 1;
                ended = Some(SystemTime::now());
                let part = if job.status == "complete" { "" } else { "only " };
                writeln!(out, "    done: {part}{} of {} images translated (job {})", job.done, job.total, job.id)?;
            }
            Err(Fail::Skip(why)) => {
                failed += 1;
                writeln!(out, "    not uploaded: {why}")?;
            }
            Err(Fail::Stop(e)) => {
                fatal = Some(e);
                break;
            }
            // Busy is waited out inside `upload_and_wait`.
            Err(Fail::Stopped | Fail::Busy) => break,
        }
    }

    let left = zips.len() - uploaded - before - failed;
    writeln!(out)?;
    writeln!(out, "{uploaded} translated, {before} uploaded earlier, {failed} failed, {left} left")?;
    if let Some(e) = fatal {
        writeln!(out, "To continue later, run `ichigo upload` on the same folder: zips already uploaded are skipped.")?;
        return Err(e);
    }
    if stop.load(Ordering::Relaxed) {
        writeln!(out, "Stopped.")?;
        return Ok(());
    }
    if failed > 0 {
        bail!("{failed} of {} zips were not translated", zips.len());
    }
    Ok(())
}

/// Wait out the pause between two batches, saying now and then how much is
/// left. False when the user asked to stop meanwhile.
fn pause_between(wait: Duration, next: &str, out: &mut dyn Write, stop: &AtomicBool) -> Result<bool> {
    writeln!(out, "Waiting {} before {next}: the pause between two batches.", span(wait))?;
    const NOTE: u64 = 600;
    let end = Instant::now() + wait;
    let mut noted = wait.as_secs().saturating_sub(1) / NOTE;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(true);
        }
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let step = left.as_secs() / NOTE;
        if step < noted {
            noted = step;
            writeln!(out, "    {} left", span(Duration::from_secs((step + 1) * NOTE)))?;
        }
        std::thread::sleep(left.min(Duration::from_millis(200)));
    }
}

/// "1 h 05 min", "40 min", "30 s".
fn span(d: Duration) -> String {
    let minutes = d.as_secs().div_ceil(60);
    match d.as_secs() {
        s if s < 60 => format!("{} s", s.max(1)),
        _ if minutes < 60 => format!("{minutes} min"),
        _ => format!("{} h {:02} min", minutes / 60, minutes % 60),
    }
}

/// Name of the folder a zip is in: its batch.
fn batch_name(zip: &Path) -> String {
    match zip.parent().and_then(Path::file_name) {
        Some(dir) => dir.to_string_lossy().into_owned(),
        None => "the next folder".to_string(),
    }
}

/// `batch_001/name.zip`: the folder tells batches apart.
fn label(zip: &Path) -> String {
    let name = zip.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match zip.parent().and_then(Path::file_name) {
        Some(dir) => format!("{}/{name}", dir.to_string_lossy()),
        None => name,
    }
}

fn human(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / f64::from(1 << 20)),
        b if b >= 1 << 10 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

fn marker(zip: &Path) -> PathBuf {
    zip.parent().unwrap_or(Path::new("")).join(MARKER)
}

/// One line per uploaded zip: job id, size, file name.
fn marker_line(zip: &Path, job: &str) -> Option<String> {
    let name = zip.file_name()?.to_str()?;
    Some(format!("{job}\t{}\t{name}", fs::metadata(zip).ok()?.len()))
}

/// Job id of an earlier upload of this very file (same name and size).
fn uploaded_before(zip: &Path) -> Option<String> {
    let want = marker_line(zip, "")?;
    let text = fs::read_to_string(marker(zip)).ok()?;
    text.lines().find_map(|l| l.split_once('\t').filter(|(_, rest)| *rest == &want[1..]).map(|(job, _)| job.to_string()))
}

fn remember(zip: &Path, job: &str) -> Result<()> {
    let line = marker_line(zip, job).context("file name is not valid text")?;
    let mut file = fs::File::options().create(true).append(true).open(marker(zip))?;
    writeln!(file, "{line}")?;
    Ok(())
}

fn forget(zip: &Path) {
    let Some(want) = marker_line(zip, "") else { return };
    let Ok(text) = fs::read_to_string(marker(zip)) else { return };
    let kept: String = text
        .lines()
        .filter(|l| l.split_once('\t').is_none_or(|(_, rest)| want[1..] != *rest))
        .map(|l| format!("{l}\n"))
        .collect();
    let _ = if kept.is_empty() { fs::remove_file(marker(zip)) } else { fs::write(marker(zip), kept) };
}

/// Why an upload did not go through.
enum Fail {
    /// Nothing more can be uploaded in this run.
    Stop(anyhow::Error),
    /// This zip cannot be uploaded; the next one may still work.
    Skip(String),
    /// The account is still processing other uploads.
    Busy,
    /// The user asked to stop.
    Stopped,
}

impl From<anyhow::Error> for Fail {
    fn from(e: anyhow::Error) -> Self {
        Fail::Stop(e)
    }
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        Fail::Stop(e.into())
    }
}

struct Reply {
    status: u16,
    /// The body, when the server said it is JSON and it parsed.
    json: Option<Value>,
    retry_after: Option<u64>,
    text: String,
}

impl Reply {
    fn num(&self, key: &str) -> Option<u64> {
        self.json.as_ref()?.get(key)?.as_u64()
    }
}

#[derive(Clone, Copy)]
enum Body<'a> {
    None,
    Json(&'a Value),
    File(&'a Path),
}

struct Session {
    id: String,
    chunk: u64,
    received: u64,
}

#[derive(Debug)]
struct Job {
    id: String,
    status: String,
    done: u64,
    total: u64,
}

impl Job {
    fn from(v: &Value) -> Option<Job> {
        let id = v.get("jobId")?.as_str()?;
        Some(Job {
            id: safe_id(id)?.to_string(),
            status: v.get("status").and_then(Value::as_str).unwrap_or("processing").to_string(),
            done: v.get("translatedImageCount").and_then(Value::as_u64).unwrap_or(0),
            total: v.get("totalImageCount").and_then(Value::as_u64).unwrap_or(0),
        })
    }

    fn finished(&self) -> bool {
        matches!(self.status.as_str(), "complete" | "partial-complete" | "error")
    }
}

/// Ids from the server go into URLs: accept only what cannot change the path.
fn safe_id(id: &str) -> Option<&str> {
    let ok = !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then_some(id)
}

struct Client {
    base: String,
    /// The access cookie, plus whatever the server sets along the way (it
    /// pins a session to one of its machines with a cookie of its own).
    cookies: Vec<(String, String)>,
    fingerprint: String,
    /// Holds the chunk being sent; curl reads the request body from it.
    chunk_file: PathBuf,
    tick: Duration,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.chunk_file);
    }
}

impl Client {
    fn new(base: &str, cookie: &str, tick: Duration) -> Client {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        Client {
            base: base.to_string(),
            cookies: vec![("access_cookie".to_string(), cookie.to_string())],
            fingerprint: fingerprint(cookie),
            chunk_file: std::env::temp_dir().join(format!("sec-tools-chunk-{}-{nanos}", std::process::id())),
            tick,
        }
    }

    /// Wait `ticks`; false when the user asked to stop meanwhile.
    fn wait(&self, ticks: u32, stop: &AtomicBool) -> bool {
        let mut left = self.tick * ticks;
        while !left.is_zero() && !stop.load(Ordering::Relaxed) {
            let step = left.min(Duration::from_millis(100));
            std::thread::sleep(step);
            left -= step;
        }
        !stop.load(Ordering::Relaxed)
    }

    fn pause(&self, ticks: u32, stop: &AtomicBool) -> Result<(), Fail> {
        if self.wait(ticks, stop) {
            Ok(())
        } else {
            Err(Fail::Stopped)
        }
    }

    fn call(&mut self, method: &str, path: &str, headers: &[(&str, String)], body: Body, secs: u64) -> Result<Reply> {
        let reply = self.call_once(method, path, headers, body, secs)?;
        // A 429 without JSON comes from the rate limiter in front of the
        // site, not from the upload rules: the same request works a moment later.
        if reply.status == 429 && reply.json.is_none() {
            std::thread::sleep(self.tick * 2);
            return self.call_once(method, path, headers, body, secs);
        }
        Ok(reply)
    }

    fn call_once(&mut self, method: &str, path: &str, headers: &[(&str, String)], body: Body, secs: u64) -> Result<Reply> {
        let url = format!("{}{path}", self.base);
        let cookies: Vec<String> = self.cookies.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let mut config = String::new();
        let mut set = |key: &str, value: &str| -> Result<()> {
            config.push_str(&format!("{key} = {}\n", quote(value)?));
            Ok(())
        };
        set("url", &url)?;
        set("request", method)?;
        set("user-agent", AGENT)?;
        set("header", "Accept: application/json")?;
        // No "100 Continue" round trip before the body.
        set("header", "Expect:")?;
        set("header", &format!("Cookie: {}", cookies.join("; ")))?;
        for (name, value) in headers {
            set("header", &format!("{name}: {value}"))?;
        }
        match body {
            Body::None => {}
            Body::Json(v) => {
                set("header", "Content-Type: application/json")?;
                set("data-raw", &v.to_string())?;
            }
            Body::File(p) => {
                set("header", "Content-Type: application/octet-stream")?;
                set("data-binary", &format!("@{}", p.to_str().context("temp path is not valid text")?))?;
            }
        }

        let mut child = Command::new("curl")
            .args(["-sS", "-i", "--connect-timeout", "15", "--max-time", &secs.to_string(), "-K", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("cannot run curl")?;
        child.stdin.take().context("curl stdin")?.write_all(config.as_bytes())?;
        let res = child.wait_with_output()?;
        if !res.status.success() {
            bail!("cannot reach {}: {}", self.base, String::from_utf8_lossy(&res.stderr).trim());
        }
        let (status, head, text) = split_response(&String::from_utf8_lossy(&res.stdout)).context("unexpected answer from the server")?;

        let mut reply = Reply { status, json: None, retry_after: None, text };
        let mut is_json = false;
        for (name, value) in head {
            match name.as_str() {
                "content-type" => is_json = value.split(';').next().is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json")),
                "retry-after" => reply.retry_after = value.trim().parse().ok(),
                "set-cookie" => self.keep_cookie(&value),
                _ => {}
            }
        }
        if is_json {
            reply.json = serde_json::from_str(&reply.text).ok();
        }
        Ok(reply)
    }

    fn keep_cookie(&mut self, header: &str) {
        let Some((name, value)) = header.split(';').next().and_then(|kv| kv.split_once('=')) else { return };
        let (name, value) = (name.trim(), value.trim());
        let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\' | b';' | b','));
        if !plain(name) {
            return;
        }
        self.cookies.retain(|(k, _)| k != name);
        if plain(value) {
            self.cookies.push((name.to_string(), value.to_string()));
        }
    }

    /// Upload one zip and wait until the site has finished translating it.
    fn upload_and_wait(&mut self, zip: &Path, lang: &str, out: &mut dyn Write, stop: &AtomicBool) -> Result<Job, Fail> {
        // The site answers "busy" while other uploads of the account are in
        // work; its own page waits 5, 10, 20, then 30 seconds between tries.
        let waits = [5, 10, 20, 30];
        let mut busy = 0;
        let job = loop {
            match self.upload(zip, lang, out, stop) {
                Err(Fail::Busy) => {
                    let secs = waits[busy.min(waits.len() - 1)];
                    writeln!(out, "    the site is still working on other uploads of this account; next try in {secs}s")?;
                    busy += 1;
                    self.pause(secs, stop)?;
                }
                other => break other?,
            }
        };
        if let Err(e) = remember(zip, &job.id) {
            writeln!(out, "    warning: cannot write {MARKER} ({e:#}); a later run would upload this zip again")?;
        }
        self.wait_for(job, out, stop)
    }

    fn upload(&mut self, zip: &Path, lang: &str, out: &mut dyn Write, stop: &AtomicBool) -> Result<Job, Fail> {
        let meta = fs::metadata(zip).with_context(|| format!("read {}", zip.display()))?;
        let size = meta.len();
        if size == 0 {
            return Err(Fail::Skip("the file is empty".to_string()));
        }
        let Some(name) = zip.file_name().and_then(|n| n.to_str()) else {
            return Err(Fail::Skip("the file name is not valid text".to_string()));
        };
        let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
        let request = json!({
            "fileName": name,
            "fileSize": size,
            "lastModified": modified,
            "contentType": "application/zip",
            "targetLangCode": lang,
        });

        let mut session = self.init(&request, stop)?;
        let mut file = fs::File::open(zip).with_context(|| format!("open {}", zip.display()))?;
        // After a failure the pieces get smaller, and grow back once it works again.
        let mut step = session.chunk;
        let (mut good, mut bad) = (0, 0);
        let mut shown = 0;
        while session.received < size {
            if stop.load(Ordering::Relaxed) {
                return Err(Fail::Stopped);
            }
            let len = step.min(size - session.received);
            let mut piece = vec![0u8; len as usize];
            file.seek(SeekFrom::Start(session.received))?;
            if file.read_exact(&mut piece).is_err() {
                return Err(Fail::Skip("the file changed while it was being uploaded".to_string()));
            }
            fs::write(&self.chunk_file, &piece)?;

            let path = format!("{API}/upload/{}", session.id);
            let offset = [("Upload-Offset", session.received.to_string())];
            let chunk_file = self.chunk_file.clone();
            let sent = match self.call("POST", &path, &offset, Body::File(&chunk_file), 120) {
                Ok(r) if r.status == 200 => r.num("bytesReceived").filter(|n| *n > session.received),
                Ok(r) if matches!(r.status, 401 | 403 | 413) => return Err(classify(&r)),
                _ => None,
            };
            match sent {
                Some(n) => {
                    session.received = n;
                    bad = 0;
                    good += 1;
                    if good >= 20 && step < session.chunk {
                        step = (step * 2).min(session.chunk);
                        good = 0;
                    }
                    let pct = (n.min(size) * 100 / size) as u32;
                    if pct >= shown + 10 || pct == 100 {
                        shown = pct;
                        writeln!(out, "    uploading {pct}%")?;
                    }
                }
                None => {
                    step = (step / 2).max(MIN_CHUNK).min(session.chunk);
                    good = 0;
                    bad += 1;
                    if bad >= 10 {
                        return Err(Fail::Stop(anyhow!("the upload keeps failing; check the connection")));
                    }
                    self.pause(2, stop)?;
                    // Ask how far the server got; a forgotten upload starts over.
                    match self.call("GET", &path, &[], Body::None, 30) {
                        Ok(r) if r.status == 200 => session.received = r.num("bytesReceived").unwrap_or(session.received),
                        Ok(r) if r.status == 404 => {
                            session = self.init(&request, stop)?;
                            step = step.min(session.chunk);
                        }
                        _ => {}
                    }
                }
            }
        }

        let path = format!("{API}/upload/{}/complete", session.id);
        let body = json!({ "fingerprint": self.fingerprint });
        for attempt in 0.. {
            match self.call("POST", &path, &[], Body::Json(&body), 120) {
                Ok(r) if r.status == 200 => {
                    if let Some(job) = r.json.as_ref().and_then(Job::from) {
                        return Ok(job);
                    }
                }
                Ok(r) if r.status < 500 => return Err(classify(&r)),
                _ => {}
            }
            if attempt >= 3 {
                break;
            }
            self.pause(2, stop)?;
        }
        Err(Fail::Stop(anyhow!("the file was sent, but the site did not start a job for it")))
    }

    fn init(&mut self, request: &Value, stop: &AtomicBool) -> Result<Session, Fail> {
        const TRIES: u32 = 5;
        for attempt in 1..=TRIES {
            let wait = match self.call("POST", &format!("{API}/upload/init"), &[], Body::Json(request), 30) {
                Ok(r) if r.status == 200 => {
                    let id = r.json.as_ref().and_then(|v| v.get("uploadId")?.as_str()).and_then(safe_id);
                    return match (id, r.num("chunkSize")) {
                        (Some(id), Some(chunk)) if chunk > 0 => {
                            Ok(Session { id: id.to_string(), chunk, received: r.num("bytesReceived").unwrap_or(0) })
                        }
                        _ => Err(Fail::Stop(anyhow!("the site answered the upload request in an unknown way: {}", preview(&r.text)))),
                    };
                }
                // The server is restarting or overloaded: worth another try.
                Ok(r) if matches!(r.status, 502..=504) && attempt < TRIES => {
                    r.retry_after.filter(|s| *s > 0).map_or((2u32 << (attempt - 1)).min(15), |s| s.min(30) as u32)
                }
                Ok(r) => return Err(classify(&r)),
                Err(e) if attempt == TRIES => return Err(Fail::Stop(e)),
                Err(_) => 2,
            };
            self.pause(wait, stop)?;
        }
        Err(Fail::Stop(anyhow!("the site did not accept the upload")))
    }

    /// Poll the job until the site has finished with it.
    fn wait_for(&mut self, mut job: Job, out: &mut dyn Write, stop: &AtomicBool) -> Result<Job, Fail> {
        let path = format!("{API}/get?jobId={}", job.id);
        let (mut gone, mut failed) = (0, 0);
        let mut shown = (String::new(), 0);
        loop {
            let tenth = (job.done * 10).checked_div(job.total).unwrap_or(0);
            if shown != (job.status.clone(), tenth) {
                shown = (job.status.clone(), tenth);
                if !job.finished() {
                    match job.total {
                        0 => writeln!(out, "    {}", job.status)?,
                        total => writeln!(out, "    {} {}/{total}", job.status, job.done)?,
                    }
                }
            }
            if job.finished() {
                return Ok(job);
            }
            self.pause(2, stop)?;
            match self.call("GET", &path, &[], Body::None, 30) {
                Ok(r) if r.status == 200 => match r.json.as_ref().and_then(Job::from).filter(|j| j.id == job.id) {
                    Some(now) => {
                        job = now;
                        (gone, failed) = (0, 0);
                    }
                    None => failed += 1,
                },
                Ok(r) if matches!(r.status, 401 | 403) => return Err(classify(&r)),
                Ok(r) if r.status == 404 => {
                    gone += 1;
                    failed += 1;
                }
                _ => {
                    gone = 0;
                    failed += 1;
                }
            }
            if gone >= 10 || failed >= 150 {
                return Err(Fail::Stop(anyhow!(
                    "lost track of job {} (the file was uploaded; see the upload page for its result)",
                    job.id
                )));
            }
        }
    }
}

/// Turn a refusal from the server into what to do about it.
fn classify(r: &Reply) -> Fail {
    let detail = r.json.as_ref().map(|v| &v["detail"]);
    let kind = detail.and_then(|d| d["kind"].as_str()).unwrap_or("");
    match r.status {
        401 | 403 => Fail::Stop(Refused(r.status).into()),
        429 => {
            let left = detail.and_then(|d| {
                d["coolOffRemainingSeconds"].as_f64().or_else(|| {
                    let end = d["coolOffStartEpoch"].as_f64()? + d["coolOffDuration"].as_f64()?;
                    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs_f64();
                    Some(end - now)
                })
            });
            match left {
                Some(secs) => Fail::Stop(anyhow!(
                    "the upload limit of this account is reached; the site takes uploads again in about {} minutes",
                    (secs.max(0.0) / 60.0).ceil()
                )),
                None => Fail::Stop(anyhow!("this account is out of translations (HTTP 429)")),
            }
        }
        400 if kind == "concurrentProcessingLimitReached" => Fail::Busy,
        400 => Fail::Skip(
            match kind {
                "maxFileSizeExceeded" => "the file is larger than the site allows (about 350 MB)",
                "fileUnsupported" => "the site does not support this kind of file",
                "noImages" => "the site found no images in it",
                "zipCorrupt" => "the site could not read the zip",
                "zipPasswordProtected" => "the zip is password protected",
                "imageCorrupt" => "an image in it is damaged",
                "imageUnrecognized" => "an image in it is of an unknown kind",
                "imageTooLarge" => "an image in it is too large",
                _ => return Fail::Skip(format!("the site refused it (HTTP 400): {}", preview(&r.text))),
            }
            .to_string(),
        ),
        413 => Fail::Skip("the file is larger than the site allows (about 350 MB)".to_string()),
        status => Fail::Stop(anyhow!("the site answered HTTP {status}: {}", preview(&r.text))),
    }
}

fn preview(text: &str) -> String {
    let line: String = text.chars().filter(|c| !c.is_control()).take(160).collect();
    if line.is_empty() { "(empty answer)".to_string() } else { line }
}

/// A value for a curl config file. Line breaks cannot be expressed safely.
fn quote(value: &str) -> Result<String> {
    if value.contains(['\n', '\r', '\0']) {
        bail!("a request value contains a line break");
    }
    Ok(format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")))
}

type Headers = Vec<(String, String)>;

/// Split `curl -i` output into status, headers (names in lower case) and body.
/// Interim answers such as "100 Continue" come first and are dropped.
fn split_response(raw: &str) -> Option<(u16, Headers, String)> {
    let mut rest = raw;
    let mut last = None;
    while rest.starts_with("HTTP/") {
        let (head, body) = rest.split_once("\r\n\r\n").or_else(|| rest.split_once("\n\n")).unwrap_or((rest, ""));
        let mut lines = head.lines();
        let status: u16 = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
        let headers = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
            .collect();
        last = Some((status, headers));
        rest = body;
    }
    let (status, headers) = last?;
    Some((status, headers, rest.to_string()))
}

#[cfg(test)]
mod tests;
