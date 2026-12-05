//! The page's HTTP/1.1: reading one request with limits, writing one
//! response. Small on purpose - the page needs GET and HEAD for its assets,
//! one POST to sign in, and the WebSocket upgrade - and strict, since a
//! browser tab on another site can aim requests at a loopback port.
//!
//! Limits (design 6.6 *(step 7)*): the request line and headers at most
//! [`MAX_HEAD`] bytes and [`MAX_HEADERS`] lines (else 431); a body only
//! with `Content-Length`, at most [`MAX_BODY`] (else 413; `Transfer-
//! Encoding` is refused with 400); the head must arrive whole within
//! [`HEAD_TIMEOUT`] of its first byte, so a client trickling it (slowloris)
//! is let go; an idle keep-alive connection is closed after
//! [`KEEP_ALIVE`].

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// The request line and headers, in bytes.
pub const MAX_HEAD: usize = 16 * 1024;
/// Header lines.
pub const MAX_HEADERS: usize = 64;
/// A request body (only signing in has one).
pub const MAX_BODY: usize = 4 * 1024;
/// From a request's first byte to the end of its headers.
pub const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a connection may wait for its first request.
pub const FIRST_REQUEST: Duration = Duration::from_secs(10);
/// How long an idle keep-alive connection is kept.
pub const KEEP_ALIVE: Duration = Duration::from_secs(30);
/// How long writing a response may block.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// The path, without the query.
    pub path: String,
    pub query: String,
    /// `HTTP/1.1` or `HTTP/1.0`.
    pub version: String,
    /// Names in lower case, in order.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// The first header of that (lower-case) name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Whether a comma-separated header holds `token` (case-insensitive).
    pub fn has_token(&self, name: &str, token: &str) -> bool {
        self.headers
            .iter()
            .filter(|(key, _)| key == name)
            .flat_map(|(_, value)| value.split(','))
            .any(|part| part.trim().eq_ignore_ascii_case(token))
    }

    /// The connection stays open after the response.
    pub fn keep_alive(&self) -> bool {
        if self.has_token("connection", "close") {
            return false;
        }
        self.version == "HTTP/1.1" || self.has_token("connection", "keep-alive")
    }

    /// Every value of a cookie, in order. *(review)* A browser sends every
    /// cookie of the name that matches (a more specific path first), and a
    /// server on another port of the same host can have set one: a reader
    /// that took the first would be signed out by it.
    pub fn cookies(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(key, _)| key == "cookie")
            .flat_map(|(_, value)| value.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .filter(|(key, _)| *key == name)
            .map(|(_, value)| value.trim())
            .collect()
    }
}

/// Why no request was read.
#[derive(Debug)]
pub enum ReadError {
    /// The client closed the connection between requests, or sent nothing
    /// before the wait ran out: close quietly.
    Closed,
    /// The head is larger than [`MAX_HEAD`] or has too many lines: 431.
    HeadTooLarge,
    /// The body is larger than [`MAX_BODY`]: 413.
    BodyTooLarge,
    /// Malformed, or a form this server does not take: 400.
    Bad(&'static str),
    /// The head did not arrive whole in time (slowloris): close.
    Timeout,
}

fn timed_out(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// Reads one request. `buffer` holds bytes already read past the previous
/// request (a pipelined one) and keeps those past this one. `idle` is how
/// long to wait for the first byte.
pub fn read_request(
    stream: &mut TcpStream,
    buffer: &mut Vec<u8>,
    idle: Duration,
) -> Result<Request, ReadError> {
    let mut chunk = [0_u8; 4096];
    let mut deadline: Option<Instant> = None;
    let head_end = loop {
        if let Some(end) = find(buffer, b"\r\n\r\n") {
            break end;
        }
        if buffer.len() > MAX_HEAD {
            return Err(ReadError::HeadTooLarge);
        }
        let wait = match deadline {
            None if buffer.is_empty() => idle,
            None => {
                let at = Instant::now() + HEAD_TIMEOUT;
                deadline = Some(at);
                HEAD_TIMEOUT
            }
            Some(at) => {
                let left = at.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(ReadError::Timeout);
                }
                left
            }
        };
        let _ = stream.set_read_timeout(Some(wait.max(Duration::from_millis(1))));
        match stream.read(&mut chunk) {
            Ok(0) => {
                return Err(if buffer.is_empty() {
                    ReadError::Closed
                } else {
                    ReadError::Bad("the connection closed inside a request")
                });
            }
            Ok(read) => {
                if deadline.is_none() {
                    deadline = Some(Instant::now() + HEAD_TIMEOUT);
                }
                buffer.extend_from_slice(&chunk[..read]);
            }
            Err(error) if timed_out(&error) => {
                return Err(if buffer.is_empty() {
                    ReadError::Closed
                } else {
                    ReadError::Timeout
                });
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err(ReadError::Closed),
        }
    };
    if head_end > MAX_HEAD {
        return Err(ReadError::HeadTooLarge);
    }
    let head = std::str::from_utf8(&buffer[..head_end]).map_err(|_| ReadError::Bad("not UTF-8"))?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(ReadError::Bad("a malformed request line"));
    };
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(ReadError::Bad("only HTTP/1.1 and 1.0"));
    }
    if method.is_empty() || !method.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Err(ReadError::Bad("a malformed method"));
    }
    // Origin-form only: a path. An absolute URL (a proxy's form) is refused.
    if !target.starts_with('/') {
        return Err(ReadError::Bad("the target must be a path"));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut headers = Vec::new();
    for line in lines {
        if headers.len() >= MAX_HEADERS {
            return Err(ReadError::HeadTooLarge);
        }
        // Obsolete line folding is refused, not unfolded.
        if line.starts_with([' ', '\t']) {
            return Err(ReadError::Bad("folded header lines"));
        }
        let (name, value) = line
            .split_once(':')
            .ok_or(ReadError::Bad("a header without ':'"))?;
        if name.is_empty() || name.bytes().any(|byte| byte <= b' ' || byte >= 0x7f) {
            return Err(ReadError::Bad("a malformed header name"));
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    let mut request = Request {
        method: method.to_owned(),
        path: path.to_owned(),
        query: query.to_owned(),
        version: version.to_owned(),
        headers,
        body: Vec::new(),
    };
    if request.header("transfer-encoding").is_some() {
        return Err(ReadError::Bad(
            "Transfer-Encoding is not taken; send Content-Length",
        ));
    }
    let lengths: Vec<&str> = request
        .headers
        .iter()
        .filter(|(key, _)| key == "content-length")
        .map(|(_, value)| value.as_str())
        .collect();
    let length = match lengths.as_slice() {
        [] => 0,
        [one] => one
            .parse::<usize>()
            .map_err(|_| ReadError::Bad("a malformed Content-Length"))?,
        _ => return Err(ReadError::Bad("more than one Content-Length")),
    };
    if length > MAX_BODY {
        return Err(ReadError::BodyTooLarge);
    }
    let body_start = head_end + 4;
    let body_deadline = Instant::now() + HEAD_TIMEOUT;
    while buffer.len() < body_start + length {
        let left = body_deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ReadError::Timeout);
        }
        let _ = stream.set_read_timeout(Some(left));
        match stream.read(&mut chunk) {
            Ok(0) => return Err(ReadError::Bad("the connection closed inside a body")),
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(error) if timed_out(&error) => return Err(ReadError::Timeout),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err(ReadError::Closed),
        }
    }
    request.body = buffer[body_start..body_start + length].to_vec();
    buffer.drain(..body_start + length);
    Ok(request)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// One response.
pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    pub fn body(mut self, body: Vec<u8>) -> Self {
        self.body = body;
        self
    }
}

pub fn reason(status: u16) -> &'static str {
    match status {
        101 => "Switching Protocols",
        200 => "OK",
        204 => "No Content",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Content Too Large",
        426 => "Upgrade Required",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// Writes `response`; `head_only` for HEAD (the length is still the
/// body's). `keep_alive` says whether the connection stays open.
pub fn write_response(
    stream: &mut TcpStream,
    response: &Response,
    head_only: bool,
    keep_alive: bool,
) -> io::Result<()> {
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        response.status,
        reason(response.status)
    );
    for (name, value) in &response.headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    if response.status != 101 && response.status != 304 {
        head.push_str(&format!("Content-Length: {}\r\n", response.body.len()));
    }
    if response.status != 101 {
        head.push_str(if keep_alive {
            "Connection: keep-alive\r\n"
        } else {
            "Connection: close\r\n"
        });
    }
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    if !head_only && response.status != 304 {
        out.extend_from_slice(&response.body);
    }
    stream.write_all(&out)?;
    stream.flush()
}
