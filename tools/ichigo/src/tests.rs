//! The upload is tested against a small stand-in for the site that speaks
//! the same protocol over loopback; requests go through the real `curl`.

use super::*;
use std::io::BufRead;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

// Dummy tokens: header.claims.signature, claims = type and a far (or past) expiry.
const ACCESS: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJ0IiwidHlwZSI6ImFjY2VzcyIsImV4cCI6NDEwMjQ0NDgwMH0.c2ln";
const REFRESH: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJ0eXBlIjoicmVmcmVzaCIsImV4cCI6NDEwMjQ0NDgwMH0.c2ln";
const EXPIRED: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJ0eXBlIjoiYWNjZXNzIiwiZXhwIjoxMDAwfQ.c2ln";

#[test]
fn takes_the_cookie_however_it_was_copied() {
    for raw in [
        ACCESS.to_string(),
        format!("  {ACCESS}\n"),
        format!("access_cookie={ACCESS}"),
        format!("Cookie: _0d8a7=5ab1; access_cookie={ACCESS}; refresh_token_cookie={REFRESH}"),
        format!("'{ACCESS}'"),
    ] {
        assert_eq!(parse_cookie(&raw).unwrap(), ACCESS, "{raw}");
    }
}

#[test]
fn refuses_what_is_not_a_usable_access_cookie() {
    let why = |raw: &str| format!("{:#}", parse_cookie(raw).unwrap_err());
    assert!(why("").contains("empty"));
    assert!(why("hello").contains("does not look like"));
    assert!(why("a.b.c\"\nheader = \"X: 1").contains("does not look like"), "nothing may leak into the curl config");
    assert!(why(REFRESH).contains("refresh_token_cookie"));
    assert!(why(&format!("refresh_token_cookie={REFRESH}")).contains("does not look like"));
    assert!(why(EXPIRED).contains("expired"));
}

#[test]
fn language_defaults_to_vietnamese_and_must_be_a_code() {
    assert_eq!(UploadOpts::new(ACCESS, "", Duration::ZERO).unwrap().lang, "vi");
    assert_eq!(UploadOpts::new(ACCESS, " zh-CN ", Duration::ZERO).unwrap().lang, "zh-CN");
    assert!(UploadOpts::new(ACCESS, "vi\",\"x\":\"", Duration::ZERO).is_err());
}

#[test]
fn hashes_like_the_upload_page() {
    // Reference values from the page's own function, run in node.
    assert_eq!(hash40("sec-tools-linux-x86_64-eyJzdWIiOiJ0ZXN0In0"), "7768713e26c44dd703ad3ae994df2c71ab6f9434");
    assert_eq!(hash40("abc"), "0b8732850002b5c40002b5c70002b5c600001505");
    assert_eq!(hash40(""), "0000150500001505000015050000150500001505");
    assert_eq!(fingerprint(ACCESS), fingerprint(ACCESS), "the same from run to run");
}

#[test]
fn reads_the_final_answer_after_interim_ones() {
    let raw = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 429 Too Many\r\nContent-Type: application/json\r\nSet-Cookie: a=b; Path=/\r\n\r\n{\"x\":1}";
    let (status, head, body) = split_response(raw).unwrap();
    assert_eq!(status, 429);
    assert!(head.contains(&("set-cookie".to_string(), "a=b; Path=/".to_string())));
    assert_eq!(body, "{\"x\":1}");
    assert_eq!(split_response("HTTP/2 200 \r\ncontent-length: 0\r\n\r\n").unwrap().0, 200);
    assert!(split_response("garbage").is_none());
}

#[test]
fn quotes_values_for_the_curl_config() {
    assert_eq!(quote(r#"{"a":"C:\x"}"#).unwrap(), r#""{\"a\":\"C:\\x\"}""#);
    assert!(quote("a\nb").is_err());
}

struct Req {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Req {
    fn header(&self, name: &str) -> &str {
        self.headers.iter().find(|(k, _)| k == name).map_or("", |(_, v)| v.as_str())
    }
}

struct Resp {
    status: u16,
    body: String,
    cookie: Option<&'static str>,
}

fn answer(status: u16, body: Value) -> Resp {
    Resp { status, body: body.to_string(), cookie: None }
}

/// Serve every request with `handler`; returns the address to talk to.
fn serve(mut handler: impl FnMut(&Req) -> Resp + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut first = line.split_whitespace();
            let (method, path) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
            let mut headers = Vec::new();
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                match line.trim_end().split_once(':') {
                    Some((k, v)) => headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string())),
                    None => break,
                }
            }
            let mut req = Req { method, path, headers, body: Vec::new() };
            req.body = vec![0; req.header("content-length").parse().unwrap_or(0)];
            reader.read_exact(&mut req.body).unwrap();

            let resp = handler(&req);
            let kind = if resp.body.starts_with('{') { "application/json" } else { "text/plain" };
            let cookie = resp.cookie.map(|c| format!("Set-Cookie: {c}\r\n")).unwrap_or_default();
            let _ = write!(
                stream,
                "HTTP/1.1 {} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n{cookie}\r\n{}",
                resp.status,
                resp.body.len(),
                resp.body
            );
        }
    });
    base
}

/// What the stand-in site remembers and how it should misbehave.
#[derive(Default)]
struct Site {
    chunk: u64,
    /// Uploads started, and the bytes of the one in progress.
    uploads: u32,
    name: String,
    data: Vec<u8>,
    /// Finished uploads: file name and content.
    files: Vec<(String, Vec<u8>)>,
    polls: u32,
    /// The next chunks to answer with a server error.
    fail_chunks: u32,
    /// The next upload requests to answer with "busy".
    busy: u32,
    /// Answer every upload request with this.
    limit: Option<Value>,
    /// How jobs end; "complete" when empty.
    job_ends: &'static str,
}

fn site(state: Site) -> (String, Arc<Mutex<Site>>) {
    let state = Arc::new(Mutex::new(state));
    let shared = Arc::clone(&state);
    let base = serve(move |req| {
        let mut s = shared.lock().unwrap();
        let cookies = req.header("cookie");
        if !cookies.split("; ").any(|c| c == format!("access_cookie={ACCESS}")) {
            return answer(401, json!({"detail": "Missing or bad cookie"}));
        }
        let upload = format!("{API}/upload/up-{}", s.uploads);
        let pinned = cookies.split("; ").any(|c| c == "_pin=m1");
        match (req.method.as_str(), req.path.as_str()) {
            ("POST", p) if p == format!("{API}/upload/init") => {
                let asked: Value = serde_json::from_slice(&req.body).unwrap();
                if let Some(limit) = &s.limit {
                    return answer(429, limit.clone());
                }
                if s.busy > 0 {
                    s.busy -= 1;
                    return answer(400, json!({"detail": {"kind": "concurrentProcessingLimitReached"}}));
                }
                s.name = asked["fileName"].as_str().unwrap().to_string();
                if s.name.starts_with("bad") {
                    return answer(400, json!({"detail": {"kind": "noImages"}}));
                }
                assert_eq!(asked["contentType"], "application/zip");
                assert_eq!(asked["targetLangCode"], "vi");
                assert!(asked["fileSize"].as_u64().unwrap() > 0 && asked["lastModified"].as_u64().unwrap() > 0);
                s.uploads += 1;
                s.data.clear();
                let body = json!({"uploadId": format!("up-{}", s.uploads), "chunkSize": s.chunk, "bytesReceived": 0});
                Resp { cookie: Some("_pin=m1; Path=/"), ..answer(200, body) }
            }
            // Like the real site, an upload lives on one machine: without
            // the cookie that pins the session, it is unknown.
            (_, p) if p.starts_with(&upload) && !pinned => answer(404, json!({"detail": "Not found"})),
            ("POST", p) if p == upload => {
                if s.fail_chunks > 0 {
                    s.fail_chunks -= 1;
                    return Resp { status: 500, body: "Internal Server Error".to_string(), cookie: None };
                }
                if req.header("upload-offset") != s.data.len().to_string() {
                    return answer(409, json!({"detail": "Wrong offset"}));
                }
                assert_eq!(req.header("content-type"), "application/octet-stream");
                assert!(req.body.len() as u64 <= s.chunk);
                s.data.extend_from_slice(&req.body);
                answer(200, json!({"bytesReceived": s.data.len()}))
            }
            ("GET", p) if p == upload => answer(200, json!({"bytesReceived": s.data.len()})),
            ("POST", p) if p == format!("{upload}/complete") => {
                let asked: Value = serde_json::from_slice(&req.body).unwrap();
                let print = asked["fingerprint"].as_str().unwrap();
                assert!(print.len() == 40 && print.bytes().all(|b| b.is_ascii_hexdigit()));
                let done = (s.name.clone(), s.data.clone());
                s.files.push(done);
                s.polls = 0;
                answer(200, json!({"jobId": format!("job-{}", s.uploads), "status": "processing"}))
            }
            ("GET", p) if p == format!("{API}/get?jobId=job-{}", s.uploads) => {
                s.polls += 1;
                let (status, done) = match (s.polls, s.job_ends) {
                    (1, _) => ("translating", 2),
                    (_, "") => ("complete", 4),
                    (_, end) => (end, 3),
                };
                let id = format!("job-{}", s.uploads);
                answer(200, json!({"jobId": id, "status": status, "translatedImageCount": done, "totalImageCount": 4}))
            }
            (m, p) => panic!("unexpected request {m} {p}"),
        }
    });
    (base, state)
}

/// A fresh folder with the given files, each filled with recognisable bytes.
fn folder(test: &str, files: &[(&str, usize)]) -> (PathBuf, Vec<PathBuf>) {
    let dir = std::env::temp_dir().join(format!("ichigo-{test}-{}", std::process::id())).join("batch_001");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = files
        .iter()
        .map(|(name, size)| {
            let bytes: Vec<u8> = (0..*size).map(|i| (i * 7 % 251) as u8).collect();
            fs::write(dir.join(name), bytes).unwrap();
            dir.join(name)
        })
        .collect();
    (dir, paths)
}

/// Run the upload; returns what it printed and how it ended.
fn run(base: &str, cookie: &str, zips: &[PathBuf]) -> (String, Result<()>) {
    run_with_gap(base, cookie, zips, Duration::ZERO)
}

fn run_with_gap(base: &str, cookie: &str, zips: &[PathBuf], gap: Duration) -> (String, Result<()>) {
    let mut out = Vec::new();
    let opts = UploadOpts::new(cookie, "vi", gap).unwrap();
    let res = upload_all(base, Duration::from_millis(1), zips, &opts, &mut out, &AtomicBool::new(false));
    (String::from_utf8(out).unwrap(), res)
}

#[test]
fn uploads_in_chunks_waits_for_the_job_and_skips_the_zip_next_time() {
    let (base, state) = site(Site { chunk: 1000, fail_chunks: 1, ..Site::default() });
    let (dir, zips) = folder("chunks", &[("a.zip", 2500)]);

    let (text, res) = run(&base, ACCESS, &zips);
    res.unwrap_or_else(|e| panic!("{e:#}\n{text}"));
    assert!(text.contains("[1/1] batch_001/a.zip  (2.4 KB)"), "{text}");
    assert!(text.contains("uploading 100%"), "{text}");
    assert!(text.contains("translating 2/4"), "{text}");
    assert!(text.contains("done: 4 of 4 images translated (job job-1)"), "{text}");
    assert!(text.contains("1 translated, 0 uploaded earlier, 0 failed, 0 left"), "{text}");
    {
        let s = state.lock().unwrap();
        assert_eq!(s.files.len(), 1);
        assert_eq!(s.files[0].0, "a.zip");
        assert_eq!(s.files[0].1, fs::read(&zips[0]).unwrap(), "every byte arrives once, in order, despite the failed chunk");
    }
    assert_eq!(fs::read_to_string(dir.join(MARKER)).unwrap(), "job-1\t2500\ta.zip\n");

    let (text, res) = run(&base, ACCESS, &zips);
    res.unwrap();
    assert!(text.contains("a.zip: already uploaded (job job-1), skipped"), "{text}");
    assert_eq!(state.lock().unwrap().uploads, 1, "nothing is sent twice");
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}

#[test]
fn waits_while_the_account_is_busy() {
    let (base, state) = site(Site { chunk: 4096, busy: 2, ..Site::default() });
    let (dir, zips) = folder("busy", &[("a.zip", 300)]);
    let (text, res) = run(&base, ACCESS, &zips);
    res.unwrap_or_else(|e| panic!("{e:#}\n{text}"));
    assert_eq!(text.matches("still working on other uploads").count(), 2, "{text}");
    assert_eq!(state.lock().unwrap().files.len(), 1);
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}

#[test]
fn a_refused_cookie_stops_the_run() {
    let (base, state) = site(Site { chunk: 4096, ..Site::default() });
    let (dir, zips) = folder("cookie", &[("a.zip", 300), ("b.zip", 300)]);
    let other = ACCESS.replace(".c2ln", ".b3Ro");
    let (text, res) = run(&base, &other, &zips);
    let err = res.unwrap_err();
    assert!(err.downcast_ref::<Refused>().is_some(), "marked, so the saved cookie can be dropped");
    let err = format!("{err:#}");
    assert!(err.contains("refused the access cookie (HTTP 401)"), "{err}");
    assert!(text.contains("0 translated, 0 uploaded earlier, 0 failed, 2 left"), "{text}");
    assert!(!text.contains("b.zip"), "the second zip is not even tried: {text}");
    assert_eq!(state.lock().unwrap().uploads, 0);
    assert!(!dir.join(MARKER).exists());
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}

#[test]
fn an_upload_limit_stops_the_run_and_says_for_how_long() {
    let limit = json!({"detail": {"coolOffStartEpoch": 1, "coolOffRemainingSeconds": 590}});
    let (base, _) = site(Site { chunk: 4096, limit: Some(limit), ..Site::default() });
    let (dir, zips) = folder("limit", &[("a.zip", 300)]);
    let (text, res) = run(&base, ACCESS, &zips);
    let err = format!("{:#}", res.unwrap_err());
    assert!(err.contains("takes uploads again in about 10 minutes"), "{err}");
    assert!(text.contains("zips already uploaded are skipped"), "{text}");
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}

#[test]
fn a_zip_the_site_rejects_does_not_stop_the_next_one() {
    let (base, state) = site(Site { chunk: 4096, ..Site::default() });
    let (dir, zips) = folder("reject", &[("bad.zip", 300), ("good.zip", 300)]);
    let (text, res) = run(&base, ACCESS, &zips);
    assert!(text.contains("not uploaded: the site found no images in it"), "{text}");
    assert!(text.contains("done: 4 of 4 images translated"), "{text}");
    assert!(format!("{:#}", res.unwrap_err()).contains("1 of 2 zips were not translated"));
    assert_eq!(state.lock().unwrap().files[0].0, "good.zip");
    assert_eq!(fs::read_to_string(dir.join(MARKER)).unwrap(), "job-1\t300\tgood.zip\n");
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}

#[test]
fn a_job_the_site_fails_can_be_uploaded_again_and_a_partial_one_is_reported() {
    let (base, _) = site(Site { chunk: 4096, job_ends: "error", ..Site::default() });
    let (dir, zips) = folder("failed-job", &[("a.zip", 300)]);
    let (text, res) = run(&base, ACCESS, &zips);
    assert!(text.contains("the site could not translate this file (job job-1)"), "{text}");
    assert!(res.is_err());
    assert!(!dir.join(MARKER).exists(), "not kept as uploaded");
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();

    let (base, _) = site(Site { chunk: 4096, job_ends: "partial-complete", ..Site::default() });
    let (dir, zips) = folder("partial-job", &[("a.zip", 300)]);
    let (text, res) = run(&base, ACCESS, &zips);
    res.unwrap();
    assert!(text.contains("done: only 3 of 4 images translated"), "{text}");
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}

#[test]
fn stops_between_files_when_asked() {
    let (dir, zips) = folder("stop", &[("a.zip", 300)]);
    let mut out = Vec::new();
    let opts = UploadOpts::new(ACCESS, "vi", Duration::ZERO).unwrap();
    // No server at all: a stopped run must not even try to reach one.
    let res = upload_all("http://127.0.0.1:9", Duration::from_millis(1), &zips, &opts, &mut out, &AtomicBool::new(true));
    res.unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("0 translated, 0 uploaded earlier, 0 failed, 1 left") && text.contains("Stopped."), "{text}");
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}

#[test]
fn collects_zips_from_a_folder_and_its_batch_folders_in_order() {
    let root = std::env::temp_dir().join(format!("ichigo-collect-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for file in ["batch_002/c.zip", "batch_001/b.ZIP", "batch_001/a.zip", "batch_001/notes.txt", "top.zip", "batch_001/deep/x.zip"] {
        fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        fs::write(root.join(file), b"x").unwrap();
    }
    fs::write(root.join("batch_001").join(MARKER), "job\t1\ta.zip\n").unwrap();
    let found = collect(std::slice::from_ref(&root)).unwrap();
    let names: Vec<String> = found.iter().map(|p| p.strip_prefix(&root).unwrap().display().to_string()).collect();
    assert_eq!(names, ["top.zip", "batch_001/a.zip", "batch_001/b.ZIP", "batch_002/c.zip"]);
    assert!(collect(&[root.join("missing")]).is_err());
    fs::remove_dir_all(&root).unwrap();
}

/// Two batch folders under one root, one zip each.
fn two_batches(test: &str) -> (PathBuf, Vec<PathBuf>) {
    let root = std::env::temp_dir().join(format!("ichigo-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let zips = ["batch_001/a.zip", "batch_001/b.zip", "batch_002/c.zip"].map(|file| root.join(file));
    for zip in &zips {
        fs::create_dir_all(zip.parent().unwrap()).unwrap();
        fs::write(zip, vec![7u8; 300]).unwrap();
    }
    (root, zips.to_vec())
}

#[test]
fn pauses_between_two_batches_but_not_inside_one() {
    let (base, state) = site(Site { chunk: 4096, ..Site::default() });
    let (root, zips) = two_batches("gap");
    let gap = Duration::from_millis(1500);
    let started = Instant::now();
    let (text, res) = run_with_gap(&base, ACCESS, &zips, gap);
    res.unwrap_or_else(|e| panic!("{e:#}\n{text}"));
    assert!(started.elapsed() >= gap, "the second batch starts only after the pause");
    assert_eq!(text.matches("Waiting").count(), 1, "{text}");
    let (wait, second, third) = (text.find("Waiting 1 s before batch_002").unwrap(), text.find("[2/3]").unwrap(), text.find("[3/3]").unwrap());
    assert!(second < wait && wait < third, "{text}");
    assert_eq!(state.lock().unwrap().files.len(), 3);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_later_run_still_waits_out_what_is_left_of_the_pause() {
    let (base, _) = site(Site { chunk: 4096, ..Site::default() });
    let (root, zips) = two_batches("gap-resume");
    // The first batch was uploaded by an earlier run, just now.
    let (text, res) = run_with_gap(&base, ACCESS, &zips[..2], Duration::from_secs(3600));
    res.unwrap_or_else(|e| panic!("{e:#}\n{text}"));
    assert!(!text.contains("Waiting"), "one batch alone never waits: {text}");

    // Asked to stop while waiting: the next batch is not touched.
    let stop = AtomicBool::new(false);
    let mut out = Vec::new();
    let opts = UploadOpts::new(ACCESS, "vi", Duration::from_secs(3600)).unwrap();
    let res = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(600));
            stop.store(true, Ordering::Relaxed);
        });
        upload_all(&base, Duration::from_millis(1), &zips, &opts, &mut out, &stop)
    });
    res.unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Waiting 1 h 00 min before batch_002"), "{text}");
    assert!(text.contains("0 translated, 2 uploaded earlier, 0 failed, 1 left") && text.contains("Stopped."), "{text}");

    // Long after the first batch, nothing is left to wait for.
    let old = SystemTime::now() - Duration::from_secs(2 * 3600);
    fs::File::options().write(true).open(root.join("batch_001").join(MARKER)).unwrap().set_modified(old).unwrap();
    let (text, res) = run_with_gap(&base, ACCESS, &zips, Duration::from_secs(3600));
    res.unwrap_or_else(|e| panic!("{e:#}\n{text}"));
    assert!(!text.contains("Waiting"), "{text}");
    assert!(text.contains("1 translated, 2 uploaded earlier, 0 failed, 0 left"), "{text}");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn says_how_long_a_wait_is() {
    assert_eq!(span(Duration::from_secs(65 * 60)), "1 h 05 min");
    assert_eq!(span(Duration::from_secs(3600)), "1 h 00 min");
    assert_eq!(span(Duration::from_secs(40 * 60)), "40 min");
    assert_eq!(span(Duration::from_secs(61)), "2 min");
    assert_eq!(span(Duration::from_secs(30)), "30 s");
}

#[test]
fn keeps_the_cookie_until_it_expires() {
    let dir = std::env::temp_dir().join(format!("ichigo-store-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let path = dir.join("sec-tools").join("ichigo-cookie");
    assert_eq!(saved_in(&path), None, "nothing saved yet");

    store::save_to(&path, ACCESS).unwrap();
    assert_eq!(saved_in(&path).as_deref(), Some(ACCESS));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600, "only the owner may read it");
    }

    store::save_to(&path, EXPIRED).unwrap();
    assert_eq!(saved_in(&path), None, "an expired cookie is not offered again");
    assert!(!path.exists(), "and it is removed");

    fs::write(&path, "garbage").unwrap();
    assert_eq!(saved_in(&path), None);
    assert!(!path.exists());
    store::remove(&path).unwrap();
    fs::remove_dir_all(&dir).unwrap();
}
