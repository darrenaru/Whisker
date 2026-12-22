//! A small blocking HTTP(S) client on WinHTTP, the one built into Windows: TLS,
//! proxies and certificates are the system's, and no TLS library has to build
//! on this toolchain. Every answer is read with a ceiling, so a misbehaving
//! server (a local model address can point anywhere) cannot make the app hold
//! an unbounded amount of memory. Call it from a worker thread, never the UI.

use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts, WinHttpWriteData, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

/// Ceiling for a JSON answer: a chat reply or a model list.
pub const MAX_BODY: usize = 8 * 1024 * 1024;

pub struct Response {
    pub status: u32,
    pub body: Vec<u8>,
}

#[derive(Debug, PartialEq)]
pub struct Target {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    /// Path and query, starting with `/`.
    pub path: String,
}

/// `http(s)://host[:port][/path]`. Anything else (user:password@, other
/// schemes) is refused.
pub fn parse_url(url: &str) -> Result<Target, String> {
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(format!("Not an http(s) address: {url}"));
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(format!("Not a valid address: {url}"));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || authority.starts_with('[') => {
            (h.trim_matches(|c| c == '[' || c == ']').to_string(), p.parse::<u16>().map_err(|_| format!("Not a valid port in {url}"))?)
        }
        _ => (authority.to_string(), if secure { 443 } else { 80 }),
    };
    Ok(Target { secure, host, port, path: path.to_string() })
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Closes a WinHTTP handle when it goes out of scope.
struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// An open request: the handles are closed in reverse order on drop.
struct Open {
    req: Handle,
    _conn: Handle,
    _session: Handle,
}

fn open(method: &str, url: &str, timeout: Duration) -> Result<Open, String> {
    let t = parse_url(url)?;
    let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
    unsafe {
        let agent = wide("Whisker");
        let session = Handle(WinHttpOpen(PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if session.0.is_null() {
            return Err("Network error: WinHttpOpen failed".into());
        }
        let _ = WinHttpSetTimeouts(session.0, ms, ms, ms, ms);
        let host = wide(&t.host);
        let conn = Handle(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), t.port, 0));
        if conn.0.is_null() {
            return Err(format!("Network error: cannot reach {}", t.host));
        }
        let verb = wide(method);
        let path = wide(&t.path);
        let flags = if t.secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let req = Handle(WinHttpOpenRequest(conn.0, PCWSTR(verb.as_ptr()), PCWSTR(path.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags));
        if req.0.is_null() {
            return Err("Network error: WinHttpOpenRequest failed".into());
        }
        Ok(Open { req, _conn: conn, _session: session })
    }
}

fn net(e: windows::core::Error) -> String {
    // WinHTTP's own codes (12xxx) have no system message: show the code then.
    let msg = e.message();
    if msg.trim().is_empty() {
        format!("Network error: WinHTTP {}", e.code().0 & 0xFFFF)
    } else {
        format!("Network error: {msg}")
    }
}

fn status_of(req: &Handle) -> Result<u32, String> {
    let mut status: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(net)?;
    }
    Ok(status)
}

/// Reads the answer's body in pieces, handing each to `sink`.
fn read_body(req: &Handle, mut sink: impl FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let mut avail = 0u32;
        unsafe { WinHttpQueryDataAvailable(req.0, &mut avail).map_err(net)? };
        if avail == 0 {
            return Ok(());
        }
        let want = (avail as usize).min(buf.len());
        let mut read = 0u32;
        unsafe { WinHttpReadData(req.0, buf.as_mut_ptr() as *mut _, want as u32, &mut read).map_err(net)? };
        if read == 0 {
            return Ok(());
        }
        sink(&buf[..read as usize])?;
    }
}

/// The whole answer: its status, and its body up to `max` bytes.
fn read_answer(req: &Handle, max: usize) -> Result<Response, String> {
    let status = status_of(req)?;
    let mut body = Vec::new();
    read_body(req, |chunk| {
        if body.len() + chunk.len() > max {
            return Err("The server's answer is too large.".into());
        }
        body.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(Response { status, body })
}

/// Adds the headers to an open request (before it is sent).
fn add_headers(req: &Handle, headers: &[(&str, &str)]) -> Result<(), String> {
    if headers.is_empty() {
        return Ok(());
    }
    let block: Vec<u16> = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect::<String>().encode_utf16().collect();
    unsafe { WinHttpAddRequestHeaders(req.0, &block, WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE).map_err(net) }
}

/// Streams a file as the request body (no whole-file copy in memory);
/// `progress(sent, total)` after every piece. Returns the answer, read with `max`.
pub fn upload_file(
    url: &str,
    headers: &[(&str, &str)],
    file: &std::path::Path,
    timeout: Duration,
    max: usize,
    mut progress: impl FnMut(u64, u64),
) -> Result<Response, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(file).map_err(|e| format!("Cannot read {}: {e}", file.display()))?;
    let total = f.metadata().map_err(|e| e.to_string())?.len();
    if total > u32::MAX as u64 {
        return Err("The file is too large.".into());
    }
    let o = open("POST", url, timeout)?;
    let mut all = headers.to_vec();
    all.push(("Content-Type", "application/octet-stream"));
    add_headers(&o.req, &all)?;
    unsafe {
        WinHttpSendRequest(o.req.0, None, None, 0, total as u32, 0).map_err(net)?;
    }
    let mut buf = vec![0u8; 64 * 1024];
    let mut sent = 0u64;
    while sent < total {
        let n = f.read(&mut buf).map_err(|e| format!("Cannot read {}: {e}", file.display()))?;
        if n == 0 {
            return Err("The file got shorter while it was being sent.".into());
        }
        let mut off = 0;
        while off < n {
            let mut wrote = 0u32;
            unsafe { WinHttpWriteData(o.req.0, Some(buf[off..n].as_ptr() as *const _), (n - off) as u32, &mut wrote).map_err(net)? };
            off += wrote as usize;
        }
        sent += n as u64;
        progress(sent, total);
    }
    unsafe { WinHttpReceiveResponse(o.req.0, std::ptr::null_mut()).map_err(net)? };
    read_answer(&o.req, max)
}

/// GETs `url` into `dest` (written to `dest.part`, renamed when whole).
/// `progress(received)` after every piece. A non-2xx answer is an error and
/// leaves nothing behind. Returns the byte count.
pub fn download_file(
    url: &str,
    headers: &[(&str, &str)],
    dest: &std::path::Path,
    timeout: Duration,
    mut progress: impl FnMut(u64),
) -> Result<u64, String> {
    use std::io::Write;
    let o = open("GET", url, timeout)?;
    add_headers(&o.req, headers)?;
    unsafe {
        WinHttpSendRequest(o.req.0, None, None, 0, 0, 0).map_err(net)?;
        WinHttpReceiveResponse(o.req.0, std::ptr::null_mut()).map_err(net)?;
    }
    let status = status_of(&o.req)?;
    if !(200..300).contains(&status) {
        let mut body = Vec::new();
        let _ = read_body(&o.req, |c| {
            if body.len() < 4096 {
                body.extend_from_slice(c);
            }
            Ok(())
        });
        return Err(format!("HTTP {status}: {}", error_detail(&body)));
    }
    let part = dest.with_extension(match dest.extension() {
        Some(e) => format!("{}.part", e.to_string_lossy()),
        None => "part".into(),
    });
    let mut f = std::fs::File::create(&part).map_err(|e| format!("Cannot write {}: {e}", part.display()))?;
    let mut got = 0u64;
    let result = read_body(&o.req, |chunk| {
        f.write_all(chunk).map_err(|e| format!("Cannot write {}: {e}", part.display()))?;
        got += chunk.len() as u64;
        progress(got);
        Ok(())
    })
    .and_then(|_| f.flush().map_err(|e| e.to_string()));
    drop(f);
    if let Err(e) = result {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, dest).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("Cannot write {}: {e}", dest.display())
    })?;
    Ok(got)
}

/// One request. `headers` are `(name, value)`; the body is sent as is.
pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout: Duration,
    max: usize,
) -> Result<Response, String> {
    let o = open(method, url, timeout)?;
    add_headers(&o.req, headers)?;
    let (ptr, len) = match body {
        Some(b) => (Some(b.as_ptr() as *const core::ffi::c_void), b.len() as u32),
        None => (None, 0),
    };
    unsafe {
        WinHttpSendRequest(o.req.0, None, ptr, len, len, 0).map_err(net)?;
        WinHttpReceiveResponse(o.req.0, std::ptr::null_mut()).map_err(net)?;
    }
    read_answer(&o.req, max)
}

/// POSTs JSON and parses the JSON answer. A non-2xx answer is an error that
/// carries the server's own message (what makes a bad key obvious).
pub fn post_json(url: &str, headers: &[(&str, &str)], body: &serde_json::Value, timeout: Duration) -> Result<serde_json::Value, String> {
    let bytes = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    let mut all = vec![("content-type", "application/json")];
    all.extend_from_slice(headers);
    let r = request("POST", url, &all, Some(&bytes), timeout, MAX_BODY)?;
    json_answer(r)
}

pub fn get_json(url: &str, headers: &[(&str, &str)], timeout: Duration) -> Result<serde_json::Value, String> {
    json_answer(request("GET", url, headers, None, timeout, MAX_BODY)?)
}

fn json_answer(r: Response) -> Result<serde_json::Value, String> {
    if !(200..300).contains(&r.status) {
        return Err(format!("HTTP {}: {}", r.status, error_detail(&r.body)));
    }
    serde_json::from_slice(&r.body).map_err(|e| format!("Bad response: {e}"))
}

/// The message out of an error body: `{"error": {"message"}}`, `{"error": "…"}`
/// or `{"message"}`, else the start of the text.
pub fn error_detail(body: &[u8]) -> String {
    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) {
        for p in ["/error/message", "/error", "/message"] {
            if let Some(s) = v.pointer(p).and_then(|x| x.as_str()) {
                return s.to_string();
            }
        }
    }
    String::from_utf8_lossy(body).chars().take(300).collect::<String>().trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_split_and_odd_ones_refused() {
        assert_eq!(
            parse_url("https://api.anthropic.com/v1/messages").unwrap(),
            Target { secure: true, host: "api.anthropic.com".into(), port: 443, path: "/v1/messages".into() }
        );
        assert_eq!(
            parse_url("http://127.0.0.1:11434").unwrap(),
            Target { secure: false, host: "127.0.0.1".into(), port: 11434, path: "/".into() }
        );
        assert_eq!(parse_url("http://[::1]:1234/v1/models").unwrap().host, "::1");
        assert!(parse_url("ftp://x").is_err());
        assert!(parse_url("https://user:pw@host/").is_err());
        assert!(parse_url("http://host:notaport/").is_err());
    }

    #[test]
    fn error_messages_come_out_of_the_body() {
        assert_eq!(error_detail(br#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#), "invalid x-api-key");
        assert_eq!(error_detail(br#"{"error":"model not found"}"#), "model not found");
        assert_eq!(error_detail(b"Bad Gateway"), "Bad Gateway");
    }

    /// A server on this PC: what is sent arrives whole, and the answer's ceiling holds.
    #[test]
    fn a_request_carries_its_headers_and_body_and_the_answer_is_capped() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x?y=1", server.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            let mut seen = vec![];
            for _ in 0..2 {
                let (mut s, _) = server.accept().unwrap();
                let (mut got, mut buf) = (vec![], [0u8; 4096]);
                while !got.ends_with(b"end") {
                    let n = s.read(&mut buf).unwrap();
                    assert!(n > 0, "closed early");
                    got.extend_from_slice(&buf[..n]);
                }
                let body = "a".repeat(100_000);
                write!(s, "HTTP/1.1 201 Created\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                seen.push(String::from_utf8(got).unwrap());
            }
            seen
        });
        let body = format!("{}end", "b".repeat(50_000));
        let send = |max| request("POST", &url, &[("X-Test", "yes"), ("content-type", "text/plain")], Some(body.as_bytes()), Duration::from_secs(10), max);
        let r = send(MAX_BODY).unwrap();
        assert_eq!((r.status, r.body.len()), (201, 100_000));
        assert!(send(1000).is_err_and(|e| e.contains("too large")));
        for seen in served.join().unwrap() {
            assert!(seen.starts_with("POST /x?y=1 ") && seen.contains("X-Test: yes\r\n") && seen.ends_with(&body));
        }
    }

    /// Live: TLS through WinHTTP. With no key the API answers 401, at no cost.
    #[test]
    #[ignore]
    fn live_tls() {
        let r = request("GET", "https://api.anthropic.com/v1/models", &[("anthropic-version", "2023-06-01")], None, std::time::Duration::from_secs(20), MAX_BODY).expect("request");
        eprintln!("status {}", r.status);
        assert_eq!(r.status, 401);
    }
}
