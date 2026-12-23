//! The one-request HTTP server that receives the token from the login page.
//!
//! The page sends a top-level form POST (`application/x-www-form-urlencoded`)
//! with `token`, `token_type`, `username`, `expires_at` and `state`. Only a
//! request carrying the `state` generated for this login is accepted.

use crate::store::{self, Credentials};
use anyhow::{bail, Result};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

pub const PATH: &str = "/callback";
const MAX_REQUEST: usize = 16 * 1024;

/// Serve requests until the login page delivers the token or `deadline` passes.
pub fn wait(listener: &TcpListener, state: &str, deadline: Instant) -> Result<Credentials> {
    listener.set_nonblocking(true)?;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                // A broken or unrelated request must not end the wait.
                if let Ok(Some(creds)) = handle(stream, state) {
                    return Ok(creds);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    bail!("timed out waiting for the login; run the command again");
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn handle(mut stream: TcpStream, state: &str) -> Result<Option<Credentials>> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let Some((head, body)) = read_request(&mut stream)? else {
        respond(&mut stream, "400 Bad Request", "Yêu cầu không hợp lệ", "")?;
        return Ok(None);
    };
    let mut request_line = head.lines().next().unwrap_or("").split(' ');
    let (method, target) = (request_line.next().unwrap_or(""), request_line.next().unwrap_or(""));
    if target.split('?').next() != Some(PATH) {
        respond(&mut stream, "404 Not Found", "Không tìm thấy", "")?;
        return Ok(None);
    }
    if method != "POST" {
        respond(&mut stream, "405 Method Not Allowed", "Yêu cầu không hợp lệ", "")?;
        return Ok(None);
    }

    let form = parse_form(&body);
    let get = |key: &str| form.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str()).unwrap_or("");
    if !same(get("state"), state) {
        respond(
            &mut stream,
            "400 Bad Request",
            "Phiên đăng nhập không khớp",
            "Yêu cầu này không đến từ lần đăng nhập đang chờ. Chạy lại <code>sec-tools auth login</code>.",
        )?;
        return Ok(None);
    }
    if !store::valid_token(get("token")) {
        respond(&mut stream, "400 Bad Request", "Token không hợp lệ", "Chạy lại <code>sec-tools auth login</code>.")?;
        return Ok(None);
    }
    let creds = Credentials {
        token: get("token").to_string(),
        username: store::clean(get("username")),
        expires_at: store::clean(get("expires_at")),
    };
    respond(
        &mut stream,
        "200 OK",
        "Đăng nhập thành công",
        "sec-tools đã nhận token. Bạn có thể đóng tab này và quay lại terminal.",
    )?;
    Ok(Some(creds))
}

/// Read the head and the body (`Content-Length` bytes). `None` when the
/// request is malformed or larger than `MAX_REQUEST`.
fn read_request(stream: &mut TcpStream) -> Result<Option<(String, String)>> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 || buf.len() + n > MAX_REQUEST {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let length = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let body_start = head_end + 4;
    if body_start + length > MAX_REQUEST {
        return Ok(None);
    }
    while buf.len() < body_start + length {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    Ok(Some((head, String::from_utf8_lossy(&buf[body_start..body_start + length]).into_owned())))
}

fn respond(stream: &mut TcpStream, status: &str, title: &str, text: &str) -> Result<()> {
    let ok = status.starts_with("200");
    let html = format!(
        "<!doctype html><html lang=\"vi\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>sec-tools</title>\
         <style>body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
         background:#09090b;color:#f8fafc;font:16px/1.5 system-ui,sans-serif}}\
         main{{max-width:24rem;margin:1rem;padding:2rem 1.75rem;background:#18181b;\
         border:1px solid rgba(255,255,255,.08);border-radius:1rem}}\
         h1{{margin:0 0 .5rem;font-size:1.3rem;color:{color}}}p{{margin:0;color:#94a3b8}}\
         code{{color:#f8fafc}}</style></head><body><main><h1>{title}</h1><p>{text}</p></main></body></html>",
        color = if ok { "#86efac" } else { "#fca5a5" },
    );
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{html}",
        html.len()
    )?;
    stream.flush()?;
    Ok(())
}

/// Compare without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn parse_form(body: &str) -> Vec<(String, String)> {
    body.split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (percent_decode(k), percent_decode(v)))
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() && hex(bytes[i + 1]).is_some() && hex(bytes[i + 2]).is_some() => {
                out.push(hex(bytes[i + 1]).unwrap() << 4 | hex(bytes[i + 2]).unwrap());
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "mF_9B5f-41JqM-abcdefghij";

    /// Send one raw request to a waiting server, return (response, result).
    fn exchange(requests: &[String], state: &str, timeout: Duration) -> (Vec<String>, Result<Credentials>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = requests.to_vec();
        let client = thread::spawn(move || {
            requests
                .iter()
                .map(|req| {
                    let mut s = TcpStream::connect(addr).unwrap();
                    s.write_all(req.as_bytes()).unwrap();
                    let mut res = String::new();
                    s.read_to_string(&mut res).unwrap();
                    res
                })
                .collect()
        });
        let result = wait(&listener, state, Instant::now() + timeout);
        (client.join().unwrap(), result)
    }

    fn post(body: &str) -> String {
        format!(
            "POST /callback HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/x-www-form-urlencoded\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn accepts_the_token_with_the_right_state() {
        let body = format!("token={TOKEN}&token_type=Bearer&username=Qu%C3%A2ng+N&expires_at=2026-12-30T09%3A00%3A00%2B00%3A00&state=s3cret");
        let (responses, result) = exchange(&[post(&body)], "s3cret", Duration::from_secs(5));
        let creds = result.unwrap();
        assert_eq!(creds.token, TOKEN);
        assert_eq!(creds.username, "Quâng N");
        assert_eq!(creds.expires_at, "2026-12-30T09:00:00+00:00");
        assert!(responses[0].starts_with("HTTP/1.1 200 OK"));
    }

    #[test]
    fn ignores_wrong_state_and_other_requests_then_takes_the_real_one() {
        let requests = [
            "GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n".to_string(),
            post(&format!("token={TOKEN}&state=guess")),
            post(&format!("token={TOKEN}")),
            "GET /callback?token=x&state=s3cret HTTP/1.1\r\n\r\n".to_string(),
            post("token=bad token&state=s3cret"),
            post(&format!("token={TOKEN}&username=real&state=s3cret")),
        ];
        let (responses, result) = exchange(&requests, "s3cret", Duration::from_secs(5));
        assert_eq!(result.unwrap().username, "real");
        let codes: Vec<&str> = responses.iter().map(|r| &r[9..12]).collect();
        assert_eq!(codes, ["404", "400", "400", "405", "400", "200"]);
    }

    #[test]
    fn times_out_when_nothing_arrives() {
        let (_, result) = exchange(&[], "s3cret", Duration::from_millis(150));
        assert!(result.unwrap_err().to_string().contains("timed out"));
    }

    #[test]
    fn decodes_and_encodes_percent_escapes() {
        assert_eq!(percent_decode("a+b%20c%2B%zz%4"), "a b c+%zz%4");
        assert_eq!(percent_encode("http://127.0.0.1:5000/callback"), "http%3A%2F%2F127.0.0.1%3A5000%2Fcallback");
    }
}
