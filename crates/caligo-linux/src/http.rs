//! Bounded single-request HTTP/1.1 parsing shared by the loopback management
//! listener and the audited container reverse proxy.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const MAX_HEADER: usize = 16 * 1024;
pub const MAX_BODY: usize = 256 * 1024;
pub const MAX_RESPONSE: usize = 512 * 1024;
pub const READ_DEADLINE: Duration = Duration::from_secs(5);
pub const IO_SLICE: Duration = Duration::from_millis(100);
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

pub type HttpResult<T> = Result<T, (u16, &'static str)>;

pub struct Head {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub length: usize,
}

pub fn parse_head(bytes: &[u8]) -> HttpResult<Head> {
    let text = std::str::from_utf8(bytes).map_err(|_| (400, "invalid HTTP headers"))?;
    let mut lines = text.split("\r\n");
    let line = lines.next().ok_or((400, "missing request line"))?;
    let parts: Vec<_> = line.split(' ').collect();
    if parts.len() != 3
        || parts[2] != "HTTP/1.1"
        || !parts[1].starts_with('/')
        || parts[1].bytes().any(|b| b <= 32 || b >= 127)
        || parts[1].contains(['?', '#', '%', '\\'])
        || !parts[0].bytes().all(|b| b.is_ascii_uppercase())
    {
        return Err((400, "expected an unencoded HTTP/1.1 path without query"));
    }
    let mut headers = BTreeMap::new();
    for line in lines.take_while(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').ok_or((400, "invalid header"))?;
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || value.bytes().any(|b| b < 32 && b != b'\t' || b == 127)
            || headers
                .insert(name.to_ascii_lowercase(), value.trim().to_string())
                .is_some()
        {
            return Err((400, "invalid or duplicate header"));
        }
    }
    if headers.contains_key("transfer-encoding") || headers.contains_key("expect") {
        return Err((400, "transfer encoding and expect are unsupported"));
    }
    let length = match headers.get("content-length") {
        None => 0,
        Some(value) => {
            if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err((400, "invalid content length"));
            }
            value
                .parse::<usize>()
                .map_err(|_| (413, "body too large"))?
        }
    };
    if length > MAX_BODY {
        return Err((413, "body too large"));
    }
    Ok(Head {
        method: parts[0].to_string(),
        path: parts[1].to_string(),
        headers,
        length,
    })
}

pub fn read_more(
    stream: &mut TcpStream,
    bytes: &mut Vec<u8>,
    max: usize,
    stop: &AtomicBool,
    deadline: Instant,
) -> HttpResult<()> {
    loop {
        if stop.load(Ordering::Acquire) {
            return Err((503, "service stopping"));
        }
        if Instant::now() >= deadline {
            return Err((408, "request deadline exceeded"));
        }
        let mut block = [0u8; 4096];
        let remaining = max.saturating_sub(bytes.len()).min(block.len());
        if remaining == 0 {
            return Err((413, "request too large"));
        }
        match stream.read(&mut block[..remaining]) {
            Ok(0) => return Err((400, "incomplete request")),
            Ok(count) => {
                bytes.extend_from_slice(&block[..count]);
                return Ok(());
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return Err((400, "request read failed")),
        }
    }
}

pub fn read_request(
    stream: &mut TcpStream,
    stop: &AtomicBool,
) -> HttpResult<(Head, Vec<u8>)> {
    stream
        .set_read_timeout(Some(IO_SLICE))
        .map_err(|_| (500, "request setup failed"))?;
    let deadline = Instant::now() + READ_DEADLINE;
    let mut bytes = Vec::new();
    let head_end = loop {
        if let Some(index) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
        if bytes.len() >= MAX_HEADER {
            return Err((431, "headers too large"));
        }
        read_more(stream, &mut bytes, MAX_HEADER, stop, deadline)?;
    };
    let head = parse_head(&bytes[..head_end])?;
    let expected = head_end + head.length;
    if bytes.len() > expected {
        return Err((400, "pipelining and excess body bytes are unsupported"));
    }
    while bytes.len() < expected {
        read_more(stream, &mut bytes, expected, stop, deadline)?;
    }
    Ok((head, bytes[head_end..].to_vec()))
}

pub fn equal_token(actual: &str, expected: &str) -> bool {
    let mut mismatch = actual.len() ^ expected.len();
    for (index, byte) in expected.bytes().enumerate() {
        mismatch |= usize::from(byte ^ actual.as_bytes().get(index).copied().unwrap_or(0));
    }
    mismatch == 0
}

pub fn is_json_content_type(head: &Head) -> bool {
    head.headers
        .get("content-type")
        .is_some_and(|value| {
            value.eq_ignore_ascii_case("application/json")
                || value.eq_ignore_ascii_case("application/json; charset=utf-8")
        })
}

pub fn reason_phrase(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Content",
        431 => "Request Header Fields Too Large",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

pub fn write_response(
    stream: &mut TcpStream,
    code: u16,
    mime: &str,
    body: &str,
    extra_headers: &str,
) -> io::Result<()> {
    let bytes = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Resource-Policy: same-origin\r\nContent-Security-Policy: {}\r\n{}\r\n{}",
        code,
        reason_phrase(code),
        mime,
        body.len(),
        CSP,
        extra_headers,
        body
    );
    write_all_deadline(stream, bytes.as_bytes(), Duration::from_secs(2))
}

pub fn write_all_deadline(stream: &mut TcpStream, mut remaining: &[u8], limit: Duration) -> io::Result<()> {
    let deadline = Instant::now() + limit;
    while !remaining.is_empty() {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "response deadline exceeded",
            ));
        }
        match stream.write(remaining) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "response closed")),
            Ok(count) => remaining = &remaining[count..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub fn failure_body(message: &str) -> String {
    serde_json::json!({"error": message}).to_string()
}
