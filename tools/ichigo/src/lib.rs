//! Upload zip files to ichigo.moe for translation.
//!
//! This follows what the site's own upload page does: start an upload, send
//! the file in chunks, finish it, then wait for the translation job before
//! and download the result before the next file starts. Requests go through `curl`, like the rest of
//! sec-tools. The access cookie reaches curl through a config on stdin, so it
//! never shows up in the process list. It is kept for the next run in a file
//! only the owner can read, until it expires or the site refuses it. The
//! refresh token alone is enough: it gets the access cookie, and a new one
//! when that has expired.
//! The first failure ends the run.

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
/// Minutes from the start of one batch folder to the start of the next.
pub const DEFAULT_WAIT_MINUTES: u64 = 62;

/// Written next to uploaded zips, so a second run does not upload them again.
const MARKER: &str = ".ichigo-uploaded";
const ACCESS: &str = "access_cookie";
const REFRESH: &str = "refresh_token_cookie";
const REFRESH_PATH: &str = "/auth/refresh";
/// Renew an access cookie this many seconds before it expires.
const MARGIN: u64 = 60;
/// Folder next to the batch folders that the translated zips are downloaded into.
const TRANSLATED: &str = "translated";
const AGENT: &str = "sec-tools";
const API: &str = "/translate/as-reader-format";
/// Smallest piece a failing upload is cut down to.
const MIN_CHUNK: u64 = 256 * 1024;

/// The login: an access cookie (empty or expired only when it can be renewed)
/// and the refresh token that gets a new one.
#[derive(Clone, Debug, PartialEq)]
struct Tokens {
    access: String,
    refresh: Option<String>,
}

impl Tokens {
    /// As kept in the file; `parse_cookie` reads it back.
    fn text(&self) -> String {
        match &self.refresh {
            Some(refresh) => format!("{ACCESS}={}; {REFRESH}={refresh}", self.access),
            None => self.access.clone(),
        }
    }
}

/// A checked login, the target language, and the pause between batches.
#[derive(Clone)]
pub struct UploadOpts {
    tokens: Tokens,
    lang: String,
    gap: Duration,
    /// Folder the downloaded zips are moved to, if any.
    dest: Option<PathBuf>,
    /// Where the login is kept, also after it was renewed.
    file: Option<PathBuf>,
}

impl UploadOpts {
    /// `cookie` may be the bare refresh token or access cookie, either one
    /// with its name in front, or the whole `Cookie:` header copied from the
    /// browser. Without the refresh token nothing can be renewed. `gap` is the time
    /// from the first upload of one folder to the first of the next.
    pub fn new(cookie: &str, lang: &str, gap: Duration) -> Result<Self> {
        let lang = lang.trim();
        let lang = if lang.is_empty() { DEFAULT_LANG } else { lang };
        if lang.len() > 12 || !lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            bail!("Language must be a code like vi or en, not {lang:?}");
        }
        Ok(UploadOpts { tokens: parse_cookie(cookie)?, lang: lang.to_string(), gap, dest: None, file: store::path().ok() })
    }

    /// Move every downloaded zip into `dest`, a folder that must exist.
    pub fn move_to(mut self, dest: Option<PathBuf>) -> Result<Self> {
        if let Some(dir) = dest.as_ref().filter(|d| !d.is_dir()) {
            bail!("the folder to move the translated zips to does not exist: {}", dir.display());
        }
        self.dest = dest;
        Ok(self)
    }

    /// Keep the login for the next run.
    pub fn save(&self) -> Result<()> {
        store::save_to(&store::path()?, &self.tokens.text())
    }

    /// These options with a fresh access cookie, if theirs has expired.
    /// Fails when the site gives no new one.
    pub fn renewed(&self, out: &mut dyn Write) -> Result<UploadOpts> {
        drop_if_refused(self.renewed_at(&site()?, out))
    }

    fn renewed_at(&self, base: &str, out: &mut dyn Write) -> Result<UploadOpts> {
        let mut client = Client::new(base, self, Duration::from_secs(1));
        client.renew_if_expired(out)?;
        Ok(UploadOpts { tokens: client.tokens(), ..self.clone() })
    }
}

/// The login kept from an earlier run, while it is valid or can be renewed.
/// Otherwise it is removed and nothing is returned.
pub fn saved_cookie() -> Option<String> {
    saved_in(&store::path().ok()?)
}

fn saved_in(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let cookie = parse_cookie(&raw).ok().map(|t| t.text());
    if cookie.is_none() {
        let _ = store::remove(path);
    }
    cookie
}

/// Remove the saved access cookie from this machine.
pub fn forget_cookie() -> Result<()> {
    store::remove(&store::path()?)
}

/// Do not offer a login again that the site no longer takes.
fn drop_if_refused<T>(res: Result<T>) -> Result<T> {
    if res.as_ref().is_err_and(|e| e.downcast_ref::<Refused>().is_some()) {
        let _ = forget_cookie();
    }
    res
}

/// The site did not accept the access cookie or the refresh token.
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// The value of one cookie in a copied `Cookie:` line (or a whole curl command).
fn cookie_value<'a>(raw: &'a str, name: &str) -> Option<&'a str> {
    let at = raw.find(&format!("{name}="))? + name.len() + 1;
    raw[at..].split(|c: char| c.is_whitespace() || matches!(c, ';' | '"' | '\'' | '^')).next()
}

fn token_shaped(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
}

/// The middle part of a token says what it is for and until when it is valid.
fn claims(token: &str) -> Value {
    token.split('.').nth(1).and_then(b64url).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

/// Whether the token expires within `margin` seconds. One that does not say is taken as valid.
fn expired(token: &str, margin: u64) -> bool {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    claims(token)["exp"].as_u64().is_some_and(|exp| exp <= now + margin)
}

fn parse_cookie(raw: &str) -> Result<Tokens> {
    let raw = raw.trim().trim_matches(['"', '\'']);
    let bare = token_shaped(raw) && claims(raw)["type"] == "refresh";
    let given = if bare { Some(raw) } else { cookie_value(raw, REFRESH) };
    let refresh = given.filter(|v| !v.is_empty());
    if refresh.is_some_and(|v| !token_shaped(v)) {
        bail!("this does not look like the refresh_token_cookie value (three parts separated by dots)");
    }
    let refresh = refresh.filter(|v| !expired(v, 0)).map(str::to_string);
    let access = match cookie_value(raw, ACCESS) {
        Some(value) => value,
        None if given.is_some() => "",
        None => raw,
    };
    if access.is_empty() {
        if refresh.is_none() {
            bail!("the refresh token is empty or has expired; log in to ichigo.moe again and paste the new refresh_token_cookie");
        }
    } else if !token_shaped(access) {
        bail!("this does not look like the refresh_token_cookie or access_cookie value (three parts separated by dots: eyJ... . eyJ... . ...)");
    } else if claims(access)["type"] == "refresh" {
        bail!("the value given as access_cookie is a refresh token; paste it alone");
    } else if expired(access, 0) && refresh.is_none() {
        bail!("this access cookie has expired, and there is no valid refresh_token_cookie to renew it with; log in to ichigo.moe again and paste the new refresh_token_cookie");
    }
    Ok(Tokens { access: access.to_string(), refresh })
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
/// its name, the system, and the account the login is for. The value stays the
/// same from run to run, also when the login was renewed.
fn fingerprint(tokens: &Tokens) -> String {
    let token = if tokens.access.is_empty() { tokens.refresh.as_deref().unwrap_or("") } else { &tokens.access };
    let account = match claims(token)["sub"].as_str() {
        Some(sub) => sub.to_string(),
        None => token.split('.').nth(1).unwrap_or("").to_string(),
    };
    hash40(&format!("sec-tools-{}-{}-{account}", std::env::consts::OS, std::env::consts::ARCH))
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

/// The address of the site, or of the one set for testing.
fn site() -> Result<String> {
    let base = match std::env::var(URL_ENV) {
        Ok(url) if !url.trim().is_empty() => url.trim().trim_end_matches('/').to_string(),
        _ => DEFAULT_URL.to_string(),
    };
    let local = ["http://127.0.0.1", "http://localhost"].iter().any(|p| base.starts_with(p));
    if !base.starts_with("https://") && !local {
        bail!("{URL_ENV} must be an https:// address");
    }
    Ok(base)
}

/// Upload the zips one after the other, waiting for each translation to
/// finish and downloading it before the next upload, as the site's upload
/// page does. The results go into `translated/<batch>` next to the batch
/// folders, named like the site names them: `vi-name.zip`, and from there
/// into the folder set in `opts`, if any. Zips that
/// an earlier run already uploaded are skipped. The zips of one folder form a
/// batch; the next batch starts no sooner than the time set in `opts` after
/// the first upload of the one before.
/// The first zip that fails ends the run. A line of progress ends in `\r`
/// instead of `\n`: the next line is meant to take its place.
pub fn run_upload(zips: &[PathBuf], opts: &UploadOpts, out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    drop_if_refused(upload_all(&site()?, Duration::from_secs(1), zips, opts, out, stop))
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
    let mut client = Client::new(base, opts, tick);
    let out = &mut Countdown { out, line: Vec::new(), until: None };
    let host = base.split("://").nth(1).unwrap_or(base);
    writeln!(out, "Uploading {} zips to {host}, translating to {}. One at a time.", zips.len(), opts.lang)?;

    let (mut uploaded, mut before, mut failed) = (0, 0, 0);
    let mut fatal = None;
    // The folder being worked on, when its first upload in this run started,
    // when an earlier run uploaded to it, and the time the pause counts from:
    // the start of the folder before.
    let mut folder = None;
    let (mut started, mut old, mut earlier): (Option<SystemTime>, Option<SystemTime>, Option<SystemTime>) = (None, None, None);
    for (i, zip) in zips.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if folder != zip.parent() {
            folder = zip.parent();
            out.until = None;
            earlier = earlier.max(started.take().or(old.take()));
            old = None;
        }
        let label = label(zip);
        if let Some(job) = uploaded_before(zip) {
            writeln!(out, "[{}/{}] {label}: already uploaded (job {job}), skipped", i + 1, zips.len())?;
            before += 1;
            // An earlier run did it; the list of uploads was last written then.
            old = old.max(fs::metadata(marker(zip)).and_then(|m| m.modified()).ok());
            continue;
        }
        let since = earlier.take().and_then(|t| t.elapsed().ok()).unwrap_or(Duration::MAX);
        if since < opts.gap && !pause_between(opts.gap - since, &batch_name(zip), out, stop)? {
            break;
        }
        let begin = *started.get_or_insert_with(SystemTime::now);
        let more = zips[i + 1..].iter().any(|z| z.parent() != folder);
        out.until = (more && !opts.gap.is_zero()).then(|| begin + opts.gap);
        let size = fs::metadata(zip).map(|m| m.len()).unwrap_or(0);
        writeln!(out, "[{}/{}] {label}  ({})", i + 1, zips.len(), human(size))?;
        let stopped_at = format!("stopped at [{}/{}] {label}", i + 1, zips.len());
        match client.upload_and_wait(zip, &opts.lang, out, stop) {
            Ok(job) if job.status == "error" => {
                // Not kept as uploaded: a later run may try this zip again.
                forget(zip);
                failed += 1;
                fatal = Some(anyhow!("the site could not translate this file (job {})", job.id).context(stopped_at));
                break;
            }
            Ok(job) => {
                uploaded += 1;
                let part = if job.status == "complete" { "" } else { "only " };
                writeln!(out, "    done: {part}{} of {} images translated (job {})", job.done, job.total, job.id)?;
                match client.download(&job.id, zip, &opts.lang, out, stop) {
                    Ok(file) => {
                        let Some(dest) = &opts.dest else { continue };
                        match move_file(&file, dest) {
                            Ok(to) => writeln!(out, "    moved to: {}", to.display())?,
                            Err(e) => {
                                let hint = format!("downloaded to {}, but not moved", file.display());
                                fatal = Some(e.context(hint).context(stopped_at));
                                break;
                            }
                        }
                    }
                    Err(Fail::Stop(e)) => {
                        let hint = "translated, but not downloaded (the upload page of the site still has it for a while)";
                        fatal = Some(e.context(hint).context(stopped_at));
                        break;
                    }
                    Err(_) => break,
                }
            }
            Err(Fail::Skip(why)) => {
                failed += 1;
                fatal = Some(anyhow!("not uploaded: {why}").context(stopped_at));
                break;
            }
            Err(Fail::Stop(e)) => {
                fatal = Some(e.context(stopped_at));
                break;
            }
            // Busy is waited out inside `upload_and_wait`.
            Err(Fail::Stopped | Fail::Busy) => break,
        }
    }

    out.until = None;
    let left = zips.len() - uploaded - before - failed;
    writeln!(out)?;
    writeln!(out, "{uploaded} translated, {before} uploaded earlier, {failed} failed, {left} left")?;
    if let Some(e) = fatal {
        writeln!(out, "Zips already uploaded are listed in {MARKER} in each batch folder.")?;
        return Err(e);
    }
    if stop.load(Ordering::Relaxed) {
        writeln!(out, "Stopped.")?;
        return Ok(());
    }
    Ok(())
}

/// What stands before the time left, at the end of a line.
pub const COUNTDOWN: &str = "  | next batch ";

/// Adds to every line how long it is until the next batch may start, while
/// there is one.
struct Countdown<'a> {
    out: &'a mut dyn Write,
    line: Vec<u8>,
    until: Option<SystemTime>,
}

impl Write for Countdown<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        for part in buf.split_inclusive(|b| matches!(b, b'\n' | b'\r')) {
            self.line.extend_from_slice(part);
            let Some(end) = self.line.pop_if(|b| matches!(b, b'\n' | b'\r')) else { continue };
            let mut line = std::mem::take(&mut self.line);
            if let Some(until) = self.until.filter(|_| !line.is_empty()) {
                let left = until.duration_since(SystemTime::now()).unwrap_or_default();
                let when = if left.is_zero() { "right after this one".to_string() } else { format!("in {}", span(left)) };
                line.extend(format!("{COUNTDOWN}{when}").bytes());
            }
            line.push(end);
            self.out.write_all(&line)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// Wait out the pause between two batches, counting down the minutes. False when the user asked to stop meanwhile.
fn pause_between(wait: Duration, next: &str, out: &mut dyn Write, stop: &AtomicBool) -> Result<bool> {
    writeln!(out, "Waiting {} before {next}, counted from the start of the batch before.", span(wait))?;
    const NOTE: u64 = 60;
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
            write!(out, "    {} left\r", span(Duration::from_secs((step + 1) * NOTE)))?;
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
    /// The site does not take this zip.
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

/// Where the translation of `zip` goes: a name that is not taken yet.
fn result_path(zip: &Path, lang: &str) -> PathBuf {
    let dir = zip.parent().unwrap_or(Path::new(""));
    let dir = match (dir.parent(), dir.file_name()) {
        (Some(root), Some(batch)) => root.join(TRANSLATED).join(batch),
        _ => dir.join(TRANSLATED),
    };
    free_name(&dir, &format!("{lang}-{}", zip.file_stem().unwrap_or_default().to_string_lossy()))
}

/// `<stem>.zip` in `dir`, or `<stem> (2).zip` and so on when that is taken.
fn free_name(dir: &Path, stem: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.zip"));
    let others = (2..).map(|n| dir.join(format!("{stem} ({n}).zip")));
    std::iter::once(first).chain(others).find(|p| !p.exists()).expect("there is always another number")
}

/// Move a downloaded zip into `dest`, never over a file that is there. The
/// folders it leaves empty are removed.
fn move_file(from: &Path, dest: &Path) -> Result<PathBuf> {
    let to = free_name(dest, &from.file_stem().unwrap_or_default().to_string_lossy());
    match fs::rename(from, &to) {
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => copy_over(from, &to)?,
        res => res.with_context(|| format!("cannot move to {}", to.display()))?,
    }
    for dir in from.ancestors().skip(1).take(2) {
        // Fails, as it should, when something is still in there.
        let _ = fs::remove_dir(dir);
    }
    Ok(to)
}

/// Move to another drive: the file gets its name only once it is complete,
/// and the original goes last.
fn copy_over(from: &Path, to: &Path) -> Result<()> {
    let part = to.with_extension("zip.part");
    let copied = fs::copy(from, &part).and_then(|_| fs::rename(&part, to));
    if copied.is_err() {
        let _ = fs::remove_file(&part);
    }
    copied.with_context(|| format!("cannot copy to {}", to.display()))?;
    fs::remove_file(from).with_context(|| format!("copied, but cannot remove {}", from.display()))
}

/// Whether the file begins like a zip and has the record every zip ends with.
fn whole_zip(path: &Path) -> std::io::Result<bool> {
    let mut file = fs::File::open(path)?;
    let mut head = [0; 2];
    if file.read_exact(&mut head).is_err() || &head != b"PK" {
        return Ok(false);
    }
    let size = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(size.saturating_sub(22 + 65536)))?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)?;
    Ok(tail.windows(4).any(|w| w == b"PK\x05\x06"))
}

struct Client {
    base: String,
    /// The login, plus whatever the server sets along the way (it
    /// pins a session to one of its machines with a cookie of its own).
    cookies: Vec<(String, String)>,
    fingerprint: String,
    /// Where a renewed login is kept.
    file: Option<PathBuf>,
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
    fn new(base: &str, opts: &UploadOpts, tick: Duration) -> Client {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let Tokens { access, refresh } = opts.tokens.clone();
        let login = [(ACCESS, Some(access)), (REFRESH, refresh)];
        Client {
            base: base.to_string(),
            cookies: login.into_iter().filter_map(|(k, v)| Some((k.to_string(), v.filter(|v| !v.is_empty())?))).collect(),
            fingerprint: fingerprint(&opts.tokens),
            file: opts.file.clone(),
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

    fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn tokens(&self) -> Tokens {
        Tokens { access: self.cookie(ACCESS).unwrap_or("").to_string(), refresh: self.cookie(REFRESH).map(str::to_string) }
    }

    /// Renew an access cookie that is missing or about to expire, when there
    /// is a refresh token. True when it was renewed.
    fn renew_if_expired(&mut self, out: &mut dyn Write) -> Result<bool> {
        let due = self.cookie(ACCESS).is_none_or(|t| expired(t, MARGIN)) && self.cookie(REFRESH).is_some();
        if due {
            let why = if self.cookie(ACCESS).is_some() { "The access cookie has expired" } else { "No access cookie yet" };
            self.renew(why, out)?;
        }
        Ok(due)
    }

    /// Get a new access cookie with the refresh token. Asked once: any failure ends the run.
    fn renew(&mut self, why: &str, out: &mut dyn Write) -> Result<()> {
        writeln!(out, "{why}: asking for one with the refresh token")?;
        let old = self.tokens().access;
        let headers = [
            ("Content-Length", "0".to_string()),
            ("Origin", self.base.clone()),
            ("Referer", format!("{}/upload", self.base)),
        ];
        let reply = self.call_once("POST", REFRESH_PATH, &headers, Body::None, 30).context("could not renew the access cookie")?;
        match reply.status {
            200..=299 => {}
            status @ (401 | 403 | 422) => {
                return Err(Refused(format!(
                    "could not renew the access cookie: the site refused the refresh token (HTTP {status}): {}; log in to ichigo.moe again and paste the new refresh_token_cookie",
                    preview(&reply.text)
                ))
                .into())
            }
            status => bail!("could not renew the access cookie: {REFRESH_PATH} answered HTTP {status}: {}", preview(&reply.text)),
        }
        let new = self.tokens();
        if new.access.is_empty() || new.access == old {
            bail!("could not renew the access cookie: {REFRESH_PATH} answered HTTP {} but sent no new access_cookie", reply.status);
        }
        if expired(&new.access, MARGIN) {
            bail!("could not renew the access cookie: the new one has expired already; check the clock of this machine");
        }
        writeln!(out, "Got a new access cookie")?;
        if let Some(Err(e)) = self.file.as_ref().map(|file| store::save_to(file, &new.text())) {
            writeln!(out, "Warning: the new access cookie could not be saved for next time ({e:#})")?;
        }
        Ok(())
    }

    /// Send a request, renewing the access cookie when it has expired or the
    /// site says so. The outer error ends the run; the inner one means the
    /// site could not be reached this time.
    fn call(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, String)],
        body: Body,
        secs: u64,
        out: &mut dyn Write,
    ) -> Result<Result<Reply>, Fail> {
        let renewed = self.renew_if_expired(out)?;
        let reply = self.call_patiently(method, path, headers, body, secs);
        if !renewed && self.cookie(REFRESH).is_some() && reply.as_ref().is_ok_and(|r| r.status == 401) {
            self.renew("The site no longer takes the access cookie (HTTP 401)", out)?;
            return Ok(self.call_patiently(method, path, headers, body, secs));
        }
        Ok(reply)
    }

    fn call_patiently(&mut self, method: &str, path: &str, headers: &[(&str, String)], body: Body, secs: u64) -> Result<Reply> {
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
        // The refresh token goes only where it is needed.
        let sent = self.cookies.iter().filter(|(k, _)| k != REFRESH || path == REFRESH_PATH);
        let cookies: Vec<String> = sent.map(|(k, v)| format!("{k}={v}")).collect();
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
                    write!(out, "    the site is still working on other uploads of this account; next try in {secs}s\r")?;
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

        let mut session = self.init(&request, out, stop)?;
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
            let sent = match self.call("POST", &path, &offset, Body::File(&chunk_file), 120, out)? {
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
                    if pct > shown {
                        shown = pct;
                        // The last one stays, so the log tells when the upload was done.
                        let end = if pct == 100 { '\n' } else { '\r' };
                        write!(out, "    uploading {pct}%{end}")?;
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
                    match self.call("GET", &path, &[], Body::None, 30, out)? {
                        Ok(r) if r.status == 200 => session.received = r.num("bytesReceived").unwrap_or(session.received),
                        Ok(r) if r.status == 404 => {
                            session = self.init(&request, out, stop)?;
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
            match self.call("POST", &path, &[], Body::Json(&body), 120, out)? {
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

    fn init(&mut self, request: &Value, out: &mut dyn Write, stop: &AtomicBool) -> Result<Session, Fail> {
        const TRIES: u32 = 5;
        for attempt in 1..=TRIES {
            let wait = match self.call("POST", &format!("{API}/upload/init"), &[], Body::Json(request), 30, out)? {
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

    /// What the Download link of the upload page does. The file gets its name
    /// only once it is complete.
    fn download(&mut self, job: &str, zip: &Path, lang: &str, out: &mut dyn Write, stop: &AtomicBool) -> Result<PathBuf, Fail> {
        const TRIES: u32 = 4;
        let to = result_path(zip, lang);
        let dir = to.parent().context("bad download path")?;
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        let part = to.with_extension("zip.part");
        write!(out, "    downloading\r")?;
        let mut attempt = 1;
        let res = loop {
            match self.download_once(job, &part, out, stop) {
                // No connection, or the server is overloaded: worth another try.
                Ok(Err(e)) if attempt < TRIES => {
                    writeln!(out, "    download failed ({e:#}); trying again")?;
                    attempt += 1;
                    if let Err(e) = self.pause(5, stop) {
                        break Err(e);
                    }
                }
                Ok(Err(e)) => break Err(Fail::Stop(e)),
                Ok(Ok(())) => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        let res = res.and_then(|()| {
            if !whole_zip(&part)? {
                return Err(Fail::Stop(anyhow!("what the site sent is not a complete zip")));
            }
            fs::rename(&part, &to).with_context(|| format!("cannot write {}", to.display()))?;
            Ok(())
        });
        if res.is_err() {
            let _ = fs::remove_file(&part);
        }
        res?;
        let size = fs::metadata(&to).map(|m| m.len()).unwrap_or(0);
        writeln!(out, "    downloaded: {}  ({})", to.display(), human(size))?;
        Ok(to)
    }

    /// The outer error ends the run; after the inner one a new try may work.
    fn download_once(&mut self, job: &str, part: &Path, out: &mut dyn Write, stop: &AtomicBool) -> Result<Result<()>, Fail> {
        let mut renewed = self.renew_if_expired(out)?;
        let mut url = format!("{}{API}/download?jobId={job}", self.base);
        for _ in 0..6 {
            let (status, head) = match self.fetch(&url, part, stop) {
                Ok(answer) => answer,
                Err(Fail::Stop(e)) => return Ok(Err(e)),
                Err(e) => return Err(e),
            };
            match status {
                200 => return Ok(Ok(())),
                301 | 302 | 303 | 307 | 308 => {
                    let to = head.iter().find(|(k, _)| k == "location").map_or("", |(_, v)| v.as_str());
                    url = if to.starts_with('/') && !to.starts_with("//") { format!("{}{to}", self.base) } else { to.to_string() };
                    if !url.starts_with("https://") && !(self.base.starts_with("http://") && url.starts_with("http://")) {
                        return Err(Fail::Stop(anyhow!("the site sent the download to an address that is not https")));
                    }
                }
                401 if !renewed && self.cookie(REFRESH).is_some() => {
                    self.renew("The site no longer takes the access cookie (HTTP 401)", out)?;
                    renewed = true;
                }
                _ => {
                    let mut start = Vec::new();
                    fs::File::open(part)?.take(1000).read_to_end(&mut start)?;
                    let e = anyhow!("the download answered HTTP {status}: {}", preview(&String::from_utf8_lossy(&start)));
                    return if status == 429 || status >= 500 { Ok(Err(e)) } else { Err(Fail::Stop(e)) };
                }
            }
        }
        Err(Fail::Stop(anyhow!("the download was redirected too many times")))
    }

    /// GET `url` into a file. The login is sent to the site itself only, not
    /// to a storage server it redirects to.
    fn fetch(&mut self, url: &str, part: &Path, stop: &AtomicBool) -> Result<(u16, Headers), Fail> {
        let own = url.strip_prefix(&self.base).is_some_and(|rest| rest.starts_with('/'));
        let mut config = format!("url = {}\nuser-agent = {}\n", quote(url)?, quote(AGENT)?);
        if own {
            let sent: Vec<String> = self.cookies.iter().filter(|(k, _)| k != REFRESH).map(|(k, v)| format!("{k}={v}")).collect();
            config.push_str(&format!("header = {}\n", quote(&format!("Cookie: {}", sent.join("; ")))?));
        }
        fs::File::create(part).with_context(|| format!("cannot write {}", part.display()))?;
        // No limit on the whole time, only on how long nothing may arrive.
        let mut child = Command::new("curl")
            .args(["-sS", "-g", "-D", "-", "--connect-timeout", "15", "--speed-limit", "1", "--speed-time", "120", "-K", "-", "-o"])
            .arg(part)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("cannot run curl")?;
        child.stdin.take().context("curl stdin")?.write_all(config.as_bytes())?;
        while child.try_wait()?.is_none() {
            if stop.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Fail::Stopped);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let res = child.wait_with_output()?;
        if !res.status.success() {
            return Err(Fail::Stop(anyhow!("{}", String::from_utf8_lossy(&res.stderr).trim())));
        }
        let (status, head, _) = split_response(&String::from_utf8_lossy(&res.stdout)).context("unexpected answer from the server")?;
        if own {
            head.iter().filter(|(k, _)| k == "set-cookie").for_each(|(_, v)| self.keep_cookie(v));
        }
        Ok((status, head))
    }

    /// Poll the job until the site has finished with it.
    fn wait_for(&mut self, mut job: Job, out: &mut dyn Write, stop: &AtomicBool) -> Result<Job, Fail> {
        let path = format!("{API}/get?jobId={}", job.id);
        let (mut gone, mut failed) = (0, 0);
        loop {
            // Again on every look, so that the time in the line stays right.
            if !job.finished() {
                match job.total {
                    0 => write!(out, "    {}\r", job.status)?,
                    total => write!(out, "    {} {}/{total}\r", job.status, job.done)?,
                }
            }
            if job.finished() {
                return Ok(job);
            }
            self.pause(2, stop)?;
            match self.call("GET", &path, &[], Body::None, 30, out)? {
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
        401 | 403 => Fail::Stop(
            Refused(format!(
                "the site refused the access cookie (HTTP {}): it is wrong or has expired; log in to ichigo.moe again and paste the new refresh_token_cookie",
                r.status
            ))
            .into(),
        ),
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
