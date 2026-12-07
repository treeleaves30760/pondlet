//! *(step 7)* The page (design 6.6), over real sockets on an ephemeral
//! loopback port: a small HTTP/1.1 and WebSocket client written here, and
//! the daemon started by `pondlet page --no-open` in a throwaway config
//! directory, with stub agents.
//!
//! - the attack table: no cookie, a stolen key used again, a foreign
//!   `Origin`, a rebinding `Host`, a cross-site form POST, a WebSocket from
//!   another origin, a forged cookie - each refused, and logged;
//! - assets: every one served with its validator, a reload is 304s, the
//!   documents are well-formed and load nothing from elsewhere;
//! - limits: a head too large (431), a body too large (413), a malformed
//!   request (400), a client that never finishes its head (let go);
//! - one protocol: a WebSocket answer is the pipe's answer; `attach` is not
//!   for the page; a push arrives as the TUI's would (latency measured);
//! - a slow reader is let go without delaying another page (measured);
//! - a terminal's screen arrives as rows, typing reaches the program, and
//!   `resize` (the page's "fit") changes the terminal;
//! - an open page with nothing happening costs nothing: no frame, no wake,
//!   ≈ 0 CPU over 5 s;
//! - `page stop` closes every page and frees the port; `stop` from the page
//!   stops the daemon; no process is left;
//! - *(review)* the cookie alone (what a server on another loopback port
//!   can hold) is refused at the WebSocket's hello, the secret is needed;
//!   sockets without a session never keep a signed-in browser out; a flood
//!   of refusals is counted, not logged; an open stream's id is not reused.
//!
//! The test executable is also the demo agent the scratch demo uses:
//! `<test exe> demo <pondlet exe> <role>` (see [`demo`]).

mod support;

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use pondlet::client::Client;
use pondlet::page::ws as wsproto;
use pondlet::protocol::Request;
use pondlet_core::board::BoardMode;
use serde_json::{Value, json};
use support::{Env, QUICK, SLOW, assert_gone, stub_argv, toml_argv};

fn main() {
    // *(merge, mods)* A mod panel's command in these tests: prints a file.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("panelcmd") {
        print!("{}", std::fs::read_to_string(&args[2]).unwrap_or_default());
        std::process::exit(0);
    }
    // *(step 12)* An `ansi` panel that says, in colour, the width it ran at.
    if args.get(1).map(String::as_str) == Some("sizecmd") {
        println!(
            "\x1b[1;32mCOLS={}\x1b[0m plain",
            std::env::var("COLUMNS").unwrap_or_default()
        );
        std::process::exit(0);
    }
    // *(step 12)* A mod action: waits `args[2]` ms, then prints `args[3]`.
    if args.get(1).map(String::as_str) == Some("actioncmd") {
        let ms: u64 = args[2].parse().unwrap_or(0);
        std::thread::sleep(Duration::from_millis(ms));
        println!("{}", args[3]);
        std::process::exit(0);
    }
    demo::maybe_run();
    support::stub::maybe_run();
    support::run_tests(&[
        ("the_attack_table", the_attack_table),
        (
            "assets_validators_and_documents",
            assets_validators_and_documents,
        ),
        ("limits_and_slow_clients", limits_and_slow_clients),
        (
            "one_protocol_and_push_latency",
            one_protocol_and_push_latency,
        ),
        (
            "a_slow_reader_is_let_go_without_delaying_another",
            a_slow_reader_is_let_go_without_delaying_another,
        ),
        ("terminal_rows_typing_and_fit", terminal_rows_typing_and_fit),
        (
            "an_idle_open_page_costs_nothing",
            an_idle_open_page_costs_nothing,
        ),
        (
            "page_stop_closes_pages_and_frees_the_port",
            page_stop_closes_pages_and_frees_the_port,
        ),
        (
            "the_cookie_alone_is_not_enough",
            the_cookie_alone_is_not_enough,
        ),
        (
            "a_key_signs_in_over_a_live_cookie",
            a_key_signs_in_over_a_live_cookie,
        ),
        (
            "unproven_sockets_never_keep_a_signed_in_browser_out",
            unproven_sockets_never_keep_a_signed_in_browser_out,
        ),
        (
            "dribbling_sockets_never_keep_a_signed_in_browser_out",
            dribbling_sockets_never_keep_a_signed_in_browser_out,
        ),
        (
            "a_flood_of_refusals_is_counted_not_logged",
            a_flood_of_refusals_is_counted_not_logged,
        ),
        ("a_request_id_is_one_streams", a_request_id_is_one_streams),
        (
            "a_run_resumed_by_the_user_is_pushed",
            a_run_resumed_by_the_user_is_pushed,
        ),
        (
            "a_mod_panel_reaches_the_page_and_is_pushed",
            a_mod_panel_reaches_the_page_and_is_pushed,
        ),
        (
            "a_mod_installed_while_the_page_is_open_reaches_it",
            a_mod_installed_while_the_page_is_open_reaches_it,
        ),
        (
            "a_layout_added_while_the_page_is_open_reaches_it",
            a_layout_added_while_the_page_is_open_reaches_it,
        ),
        (
            "mod_actions_ansi_panels_sizes_and_templates_on_the_page",
            mod_actions_ansi_panels_sizes_and_templates_on_the_page,
        ),
    ]);
}

// ------------------------------------------------------------ the client

/// An HTTP response.
#[derive(Debug)]
struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// One HTTP connection (keep-alive), reading responses as they come.
struct Http {
    stream: TcpStream,
    buffer: Vec<u8>,
    port: u16,
}

impl Http {
    fn connect(port: u16) -> Self {
        let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to the page");
        stream.set_read_timeout(Some(QUICK)).unwrap();
        stream.set_nodelay(true).unwrap();
        Self {
            stream,
            buffer: Vec::new(),
            port,
        }
    }

    /// Sends a request: `Host` is `127.0.0.1:<port>` unless `headers`
    /// names one; a body gets its `Content-Length`.
    fn send(&mut self, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) {
        let mut head = format!("{method} {path} HTTP/1.1\r\n");
        if !headers
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("host"))
        {
            head.push_str(&format!("Host: 127.0.0.1:{}\r\n", self.port));
        }
        for (key, value) in headers {
            head.push_str(&format!("{key}: {value}\r\n"));
        }
        if !body.is_empty() {
            head.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(body);
        self.stream.write_all(&bytes).unwrap();
    }

    fn fill(&mut self) -> bool {
        let mut chunk = [0_u8; 64 * 1024];
        match self.stream.read(&mut chunk) {
            Ok(0) | Err(_) => false,
            Ok(read) => {
                self.buffer.extend_from_slice(&chunk[..read]);
                true
            }
        }
    }

    /// The next response; `None` when the server closed first. `head_only`
    /// for a HEAD (its `Content-Length` has no body behind it).
    fn read(&mut self, head_only: bool) -> Option<Resp> {
        let end = loop {
            if let Some(at) = self.buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                break at;
            }
            if !self.fill() {
                return None;
            }
        };
        let head = String::from_utf8(self.buffer[..end].to_vec()).unwrap();
        self.buffer.drain(..end + 4);
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap();
        let status: u16 = status_line.split(' ').nth(1).unwrap().parse().unwrap();
        let headers: Vec<(String, String)> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
            .collect();
        let length: usize = headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
            .map_or(0, |(_, value)| value.parse().unwrap());
        let length = if head_only || status == 304 || status == 204 || status == 101 {
            0
        } else {
            length
        };
        while self.buffer.len() < length {
            assert!(self.fill(), "the body was cut short");
        }
        let body = self.buffer.drain(..length).collect();
        Some(Resp {
            status,
            headers,
            body,
        })
    }

    fn request(&mut self, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Resp {
        self.send(method, path, headers, body);
        self.read(method == "HEAD")
            .unwrap_or_else(|| panic!("no response to {method} {path}"))
    }

    /// True when the server has closed this connection (within `wait`).
    fn closed_within(&mut self, wait: Duration) -> bool {
        self.stream.set_read_timeout(Some(wait)).unwrap();
        let mut byte = [0_u8; 1];
        let closed = matches!(self.stream.read(&mut byte), Ok(0))
            || matches!(self.stream.read(&mut byte), Err(ref e) if e.kind() != std::io::ErrorKind::WouldBlock && e.kind() != std::io::ErrorKind::TimedOut);
        self.stream.set_read_timeout(Some(QUICK)).unwrap();
        closed
    }
}

/// A one-off request on a connection of its own.
fn http(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Resp {
    Http::connect(port).request(method, path, headers, body)
}

/// A frame from the server: (opcode, payload); `None` when it closed.
type WsFrame = Option<(u8, Vec<u8>)>;

/// A page's WebSocket: frames read on a thread of their own.
struct Ws {
    writer: TcpStream,
    frames: Receiver<WsFrame>,
    /// Frames that arrived while waiting for something else.
    kept: VecDeque<Value>,
    next_id: u64,
    closed: Option<u16>,
    /// The session's secret its hello said (`open_page`).
    secret: String,
}

fn read_server_frame(reader: &mut impl Read) -> WsFrame {
    let mut head = [0_u8; 2];
    reader.read_exact(&mut head).ok()?;
    assert_eq!(head[1] & 0x80, 0, "a server frame is never masked");
    let length = match head[1] & 0x7f {
        126 => {
            let mut bytes = [0_u8; 2];
            reader.read_exact(&mut bytes).ok()?;
            u64::from(u16::from_be_bytes(bytes))
        }
        127 => {
            let mut bytes = [0_u8; 8];
            reader.read_exact(&mut bytes).ok()?;
            u64::from_be_bytes(bytes)
        }
        short => u64::from(short),
    };
    let mut payload = vec![0_u8; usize::try_from(length).unwrap()];
    reader.read_exact(&mut payload).ok()?;
    assert_ne!(head[0] & 0x80, 0, "the server sends whole messages");
    Some((head[0] & 0x0f, payload))
}

impl Ws {
    /// Upgrades a connection: `cookie` and `origin` as given.
    fn open(port: u16, cookie: Option<&str>, origin: Option<&str>) -> Result<Self, Resp> {
        let mut conn = Http::connect(port);
        let cookie = cookie.map(|value| format!("pondlet_session={value}"));
        let mut headers = vec![
            ("Upgrade", "websocket"),
            ("Connection", "Upgrade"),
            ("Sec-WebSocket-Version", "13"),
            ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
        ];
        if let Some(cookie) = cookie.as_deref() {
            headers.push(("Cookie", cookie));
        }
        if let Some(origin) = origin {
            headers.push(("Origin", origin));
        }
        let response = conn.request("GET", "/ws", &headers, b"");
        if response.status != 101 {
            return Err(response);
        }
        assert_eq!(
            response.header("Sec-WebSocket-Accept"),
            Some("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")
        );
        assert!(conn.buffer.is_empty());
        conn.stream.set_read_timeout(None).unwrap();
        let mut reader = conn.stream.try_clone().unwrap();
        let (sender, frames) = channel();
        std::thread::spawn(move || {
            loop {
                let frame = read_server_frame(&mut reader);
                let end = frame.is_none();
                if sender.send(frame).is_err() || end {
                    return;
                }
            }
        });
        Ok(Self {
            writer: conn.stream,
            frames,
            kept: VecDeque::new(),
            next_id: 1,
            closed: None,
            secret: String::new(),
        })
    }

    fn send_text(&mut self, text: &str) {
        let frame = wsproto::encode_masked(wsproto::OP_TEXT, text.as_bytes(), true, [7, 1, 9, 3]);
        self.writer.write_all(&frame).unwrap();
    }

    /// The next text message, as JSON; `None` on a timeout or close.
    fn next_json(&mut self, wait: Duration) -> Option<Value> {
        if let Some(kept) = self.kept.pop_front() {
            return Some(kept);
        }
        self.next_new(wait)
    }

    /// The next message off the wire (not one kept).
    fn next_new(&mut self, wait: Duration) -> Option<Value> {
        let deadline = Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.frames.recv_timeout(left) {
                Ok(Some((wsproto::OP_TEXT, payload))) => {
                    return Some(serde_json::from_slice(&payload).expect("a JSON frame"));
                }
                Ok(Some((wsproto::OP_CLOSE, payload))) => {
                    self.closed = Some(if payload.len() >= 2 {
                        u16::from_be_bytes([payload[0], payload[1]])
                    } else {
                        1005
                    });
                    return None;
                }
                Ok(Some((wsproto::OP_PING, payload))) => {
                    let pong =
                        wsproto::encode_masked(wsproto::OP_PONG, &payload, true, [1, 2, 3, 4]);
                    let _ = self.writer.write_all(&pong);
                }
                Ok(Some(_)) => {}
                Ok(None) => {
                    self.closed.get_or_insert(1006);
                    return None;
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    /// The page's hello, with the session's secret (as the page says it).
    fn hello(&mut self, secret: &str) -> Value {
        self.send_text(
            &json!({ "t": "hello", "protocol": 1, "client": "page-test", "secret": secret })
                .to_string(),
        );
        let hello = self.next_json(QUICK).expect("a hello back");
        assert_eq!(hello["t"], "hello", "{hello}");
        hello
    }

    /// A hello the daemon refuses: the refusal's error; the socket closes.
    fn refused_hello(&mut self, hello: &Value) -> Value {
        self.send_text(&hello.to_string());
        let refused = self.next_json(QUICK).expect("a refusal");
        assert_eq!(refused["t"], "refused", "{refused}");
        while self.next_json(QUICK).is_some() {}
        assert_eq!(self.closed, Some(1008), "closed as policy");
        refused["error"].clone()
    }

    /// Sends a request; returns its id.
    fn send_req(&mut self, op: &str, args: Option<Value>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let mut request = json!({ "op": op });
        if let Some(args) = args {
            request["args"] = args;
        }
        self.send_text(&json!({ "t": "req", "id": id, "request": request }).to_string());
        id
    }

    /// The reply to request `id`; other frames are kept for later.
    fn reply(&mut self, id: u64) -> Value {
        let mut held = VecDeque::new();
        while let Some(kept) = self.kept.pop_front() {
            if kept["t"] == "reply" && kept["id"] == id {
                self.kept = held;
                return kept;
            }
            held.push_back(kept);
        }
        self.kept = held;
        loop {
            let frame = self
                .next_new(QUICK)
                .unwrap_or_else(|| panic!("no reply to request {id} (closed: {:?})", self.closed));
            if frame["t"] == "reply" && frame["id"] == id {
                return frame;
            }
            self.kept.push_back(frame);
        }
    }

    fn call(&mut self, op: &str, args: Option<Value>) -> Value {
        let id = self.send_req(op, args);
        self.reply(id)
    }

    fn ok(&mut self, op: &str, args: Option<Value>) -> Value {
        let reply = self.call(op, args);
        assert_eq!(reply["ok"], true, "{op}: {reply}");
        reply["data"].clone()
    }
}

// ------------------------------------------------------------- the setup

struct Page {
    port: u16,
    key: String,
    daemon: u32,
}

/// `pondlet page --no-open --json`: the port and the one-time key.
fn start_page(env: &Env) -> Page {
    let started = env.json(&["page", "--no-open"]);
    let page = &started["page"];
    let port = page["port"].as_u64().unwrap() as u16;
    let sign_in = page["sign_in"].as_str().unwrap();
    let key = sign_in.split("#k=").nth(1).unwrap().to_owned();
    assert_eq!(sign_in, format!("http://127.0.0.1:{port}/#k={key}"));
    Page {
        port,
        key,
        daemon: env.daemon_pid().unwrap(),
    }
}

fn origin(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// Signs in with `key` as the page does: POST /session, the key as text.
fn sign_in(port: u16, key: &str) -> Resp {
    http(
        port,
        "POST",
        "/session",
        &[("Origin", &origin(port)), ("Content-Type", "text/plain")],
        key.as_bytes(),
    )
}

fn cookie_of(response: &Resp) -> String {
    let set = response.header("Set-Cookie").expect("a cookie");
    set.split(';')
        .next()
        .unwrap()
        .strip_prefix("pondlet_session=")
        .unwrap()
        .to_owned()
}

/// *(review)* The session's secret: the sign-in answer's body.
fn secret_of(response: &Resp) -> String {
    let secret = response.text();
    assert_eq!(secret.len(), 64, "{response:?}");
    secret
}

/// A fresh key from `pondlet page`.
fn fresh_key(env: &Env) -> String {
    let fresh = env.json(&["page", "--no-open"]);
    fresh["page"]["sign_in"]
        .as_str()
        .unwrap()
        .split("#k=")
        .nth(1)
        .unwrap()
        .to_owned()
}

/// Signs in with a fresh key: (cookie, secret).
fn signed_in(env: &Env, port: u16) -> (String, String) {
    let signed = sign_in(port, &fresh_key(env));
    assert_eq!(signed.status, 200, "{signed:?}");
    (cookie_of(&signed), secret_of(&signed))
}

/// A signed-in page with its WebSocket open and said hello. The secret is
/// kept in [`Ws::secret`].
fn open_page(env: &Env, port: u16) -> (String, Ws) {
    let (cookie, secret) = signed_in(env, port);
    let mut ws = Ws::open(port, Some(&cookie), Some(&origin(port)))
        .unwrap_or_else(|response| panic!("upgrade refused: {response:?}"));
    ws.hello(&secret);
    ws.secret = secret;
    (cookie, ws)
}

fn team(env: &Env, agents: &[(&str, &str)]) {
    let mut text = String::new();
    for (name, mode) in agents {
        text.push_str(&format!(
            "[[agent]]\nname = \"{name}\"\nrun = {}\n\n",
            toml_argv(&stub_argv(mode))
        ));
    }
    env.write_team(&text);
}

fn ws_dir(env: &Env) -> String {
    support::path_str(&env.ws)
}

/// Every pid of the team's agents, from `ls`.
fn agent_pids(env: &Env) -> Vec<u32> {
    let ran = env.run(&["ls", "--all", "--json"]);
    if ran.code != 0 {
        return Vec::new();
    }
    ran.json()["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|ws| ws["agents"].as_array().unwrap().clone())
        .filter_map(|agent| agent["pid"].as_u64().map(|pid| pid as u32))
        .collect()
}

fn finish(env: &Env, daemon: u32) {
    let pids = agent_pids(env);
    env.stop_daemon();
    assert_gone(daemon);
    for pid in pids {
        assert_gone(pid);
    }
}

fn log_text(env: &Env) -> String {
    env.run(&["serve", "logs", "-n", "400"]).stdout
}

// -------------------------------------------------------------- the tests

fn the_attack_table() {
    let env = Env::new();
    team(&env, &[("lead", "osc")]);
    env.json(&["up"]);
    let page = start_page(&env);
    let port = page.port;
    let mine = origin(port);
    let row = |attack: &str, outcome: String| println!("  {attack:<60} {outcome}");

    // No cookie: the sign-in page and its own assets, nothing else.
    let front = http(port, "GET", "/", &[], b"");
    assert_eq!(front.status, 200);
    assert!(front.text().contains("/signin.js"), "{}", front.text());
    assert!(!front.text().contains("/app.js"));
    for path in ["/app.js", "/model.js", "/nope"] {
        assert_eq!(http(port, "GET", path, &[], b"").status, 401, "{path}");
    }
    assert_eq!(http(port, "GET", "/session", &[], b"").status, 401);
    let no_cookie_ws = Ws::open(port, None, Some(&mine)).err().unwrap();
    assert_eq!(no_cookie_ws.status, 401);
    row(
        "no cookie: GET /app.js, /ws",
        "401, 401 (/ is the sign-in page only)".into(),
    );

    // A forged cookie.
    let forged = "0".repeat(64);
    let forged_cookie = format!("pondlet_session={forged}");
    assert_eq!(
        http(port, "GET", "/app.js", &[("Cookie", &forged_cookie)], b"").status,
        401
    );
    assert_eq!(
        Ws::open(port, Some(&forged), Some(&mine))
            .err()
            .unwrap()
            .status,
        401
    );
    row("a forged session cookie", "401".into());

    // A rebinding Host: nothing at all, not even the sign-in page.
    for host in [
        format!("evil.example:{port}"),
        format!("127.0.0.1.nip.io:{port}"),
        "127.0.0.1".to_owned(),
        format!("127.0.0.1:{}", port.wrapping_add(1)),
    ] {
        let response = http(port, "GET", "/", &[("Host", &host)], b"");
        assert_eq!(response.status, 403, "{host}");
        assert!(response.body.is_empty());
    }
    row(
        "DNS rebinding: Host evil.example / x.nip.io / no port",
        "403, empty".into(),
    );

    // A cross-site form POST carrying the real key: refused by Origin,
    // and the key is not spent by it.
    let form = format!("k={}", page.key);
    let cross = http(
        port,
        "POST",
        "/session",
        &[
            ("Origin", "http://evil.example"),
            ("Content-Type", "application/x-www-form-urlencoded"),
        ],
        form.as_bytes(),
    );
    assert_eq!(cross.status, 403);
    assert!(cross.header("Set-Cookie").is_none());
    let no_origin = http(
        port,
        "POST",
        "/session",
        &[("Content-Type", "application/x-www-form-urlencoded")],
        form.as_bytes(),
    );
    assert_eq!(no_origin.status, 403);
    let null_origin = http(
        port,
        "POST",
        "/session",
        &[("Origin", "null")],
        form.as_bytes(),
    );
    assert_eq!(null_origin.status, 403);
    row(
        "cross-site form POST /session (foreign, absent, null Origin)",
        "403, no cookie".into(),
    );

    // The real sign-in: once.
    let signed = sign_in(port, &page.key);
    assert_eq!(signed.status, 200);
    let set = signed.header("Set-Cookie").unwrap();
    for part in ["HttpOnly", "SameSite=Strict", "Path=/"] {
        assert!(set.contains(part), "{set}");
    }
    assert!(!set.contains("Domain"), "{set}");
    let cookie = cookie_of(&signed);
    assert_eq!(cookie.len(), 64);
    assert_ne!(cookie, page.key, "the session is not the key");
    let secret = secret_of(&signed);
    assert!(secret != cookie && secret != page.key);
    assert!(!set.contains(&secret), "the secret is not in a cookie");
    assert_eq!(signed.header("Connection"), Some("close"));
    row(
        "the key, once, same origin",
        "200 + HttpOnly; SameSite=Strict cookie + the secret in the body".into(),
    );

    // The same key again (stolen from a history, say).
    let again = sign_in(port, &page.key);
    assert_eq!(again.status, 401);
    assert!(again.header("Set-Cookie").is_none());
    assert_eq!(sign_in(port, &"f".repeat(64)).status, 401);
    assert_eq!(sign_in(port, "").status, 401);
    row("the key used again; an unknown key", "401, 401".into());

    let cookie_header = format!("pondlet_session={cookie}");
    let index = http(port, "GET", "/", &[("Cookie", &cookie_header)], b"");
    assert_eq!(index.status, 200);
    assert!(index.text().contains("/app.js"));
    assert_eq!(
        http(port, "GET", "/session", &[("Cookie", &cookie_header)], b"").status,
        204
    );

    // A WebSocket from another origin, with the cookie (a browser sends
    // it with SameSite=Strict only from the same site; the Origin check is
    // the second lock), and with none.
    for foreign in [Some("http://evil.example"), Some("null"), None] {
        let refused = Ws::open(port, Some(&cookie), foreign).err().unwrap();
        assert_eq!(refused.status, 403, "{foreign:?}");
    }
    row(
        "WebSocket with the cookie from another / null / no Origin",
        "403".into(),
    );

    // *(merge, mods)* A credential on the page's socket (an agent's or a
    // mod's token): refused, so no token can make the page anyone else -
    // and no token makes it more than the signed-in user either.
    let mut with_token = Ws::open(port, Some(&cookie), Some(&mine)).unwrap();
    with_token.send_text(r#"{"t":"hello","protocol":1,"client":"x","token":"a-mod-token"}"#);
    let refused = with_token.next_json(QUICK).expect("a refusal");
    assert_eq!(refused["t"], "refused", "{refused}");
    assert_eq!(refused["error"]["code"], "unknown-credential", "{refused}");
    while with_token.next_json(QUICK).is_some() {}
    assert_eq!(with_token.closed, Some(1008));
    row(
        "a credential (agent's or mod's token) in the page's hello",
        "refused, closed 1008".into(),
    );

    // *(wp22a)* A page speaking another protocol: refused, and the
    // message names the daemon's version as the daemon's and the page's
    // as the page's (it had them the other way round).
    let ours = pondlet::protocol::PROTOCOL;
    let mut other = Ws::open(port, Some(&cookie), Some(&mine)).unwrap();
    let error = other.refused_hello(&json!({ "t": "hello", "protocol": ours + 1, "client": "x" }));
    assert_eq!(error["code"], "protocol", "{error}");
    assert_eq!(
        error["message"],
        format!(
            "the daemon speaks protocol {ours} and this pondlet speaks {}",
            ours + 1
        ),
        "{error}"
    );

    // A same-origin POST to something that takes none; another method.
    assert_eq!(
        http(
            port,
            "POST",
            "/",
            &[("Cookie", &cookie_header), ("Origin", &mine)],
            b"x"
        )
        .status,
        405
    );
    assert_eq!(
        http(port, "DELETE", "/session", &[("Origin", &mine)], b"").status,
        405
    );

    // Every response carries the strict headers; nothing allows CORS.
    let headers = http(port, "GET", "/style.css", &[], b"");
    let csp = headers.header("Content-Security-Policy").unwrap();
    for part in [
        "default-src 'self'",
        "script-src 'self'",
        "style-src 'self'",
        "frame-ancestors 'none'",
        "form-action 'none'",
        &format!("connect-src 'self' ws://127.0.0.1:{port}"),
    ] {
        assert!(csp.contains(part), "{part} in {csp}");
    }
    assert!(!csp.contains("unsafe-inline") && !csp.contains("unsafe-eval"));
    assert_eq!(headers.header("X-Content-Type-Options"), Some("nosniff"));
    assert_eq!(headers.header("X-Frame-Options"), Some("DENY"));
    assert_eq!(headers.header("Referrer-Policy"), Some("no-referrer"));
    assert!(
        headers
            .headers
            .iter()
            .all(|(key, _)| !key.to_ascii_lowercase().starts_with("access-control"))
    );
    let preflight = http(
        port,
        "OPTIONS",
        "/session",
        &[
            ("Origin", "http://evil.example"),
            ("Access-Control-Request-Method", "POST"),
        ],
        b"",
    );
    assert_eq!(preflight.status, 403);
    row(
        "CORS preflight from another origin",
        "403, no Access-Control-* anywhere".into(),
    );

    // The refusals are in the daemon's log.
    let log = log_text(&env);
    for line in [
        "page: refused a request for host 'evil.example",
        "page: refused a POST /session from origin 'http://evil.example'",
        "page: refused a sign-in",
        "page: refused a WebSocket from origin 'http://evil.example'",
        "page: a browser signed in",
    ] {
        assert!(log.contains(line), "{line} not in the log:\n{log}");
    }
    println!("  (each refusal above is logged by the daemon)");
    finish(&env, page.daemon);
}

/// Checks a document's tags nest (void elements aside) and its scripts
/// and styles are files, not inline.
fn well_formed(html: &str) {
    const VOID: [&str; 6] = ["meta", "link", "img", "br", "input", "hr"];
    let mut open: Vec<String> = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        let end = rest.find('>').expect("an unclosed tag");
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        if tag.starts_with('!') {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            let top = open
                .pop()
                .unwrap_or_else(|| panic!("</{name}> closes nothing"));
            assert_eq!(top, name.trim(), "</{name}> closes <{top}>");
            continue;
        }
        let name = tag
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap()
            .to_ascii_lowercase();
        assert!(
            !tag.contains(" style=") && !tag.contains(" on"),
            "inline style or handler: <{tag}>"
        );
        if name == "script" {
            assert!(tag.contains("src=\"/"), "an inline script: <{tag}>");
        }
        assert_ne!(name, "style", "an inline stylesheet");
        if !VOID.contains(&name.as_str()) && !tag.ends_with('/') {
            open.push(name);
        }
    }
    assert!(open.is_empty(), "left open: {open:?}");
}

fn assets_validators_and_documents() {
    let env = Env::new();
    let page = start_page(&env);
    let port = page.port;
    let signed = sign_in(port, &page.key);
    let cookie = format!("pondlet_session={}", cookie_of(&signed));

    // First load, as a browser does it: one keep-alive connection, `/`,
    // then every asset.
    let mut paths = vec!["/"];
    paths.extend(pondlet::page::assets::FILES.iter().map(|asset| asset.path));
    let started = Instant::now();
    let mut conn = Http::connect(port);
    let mut bytes = 0;
    let mut tags = Vec::new();
    for path in &paths {
        let response = conn.request("GET", path, &[("Cookie", &cookie)], b"");
        assert_eq!(response.status, 200, "{path}");
        let etag = response.header("ETag").unwrap().to_owned();
        assert!(etag.starts_with('"') && etag.ends_with('"'), "{etag}");
        assert_eq!(response.header("Cache-Control"), Some("no-cache"));
        assert!(response.header("Content-Type").is_some());
        bytes += response.body.len();
        tags.push(etag);
    }
    let first_load = started.elapsed();
    println!(
        "  first load: {} files, {bytes} bytes, {:.1} ms on one connection",
        paths.len(),
        first_load.as_secs_f64() * 1000.0
    );
    assert!(bytes < 200 * 1024, "{bytes} bytes");

    // A reload: conditional requests, every one 304 with no body.
    let started = Instant::now();
    for (path, etag) in paths.iter().zip(&tags) {
        let response = conn.request(
            "GET",
            path,
            &[("Cookie", &cookie), ("If-None-Match", etag)],
            b"",
        );
        assert_eq!(response.status, 304, "{path}");
        assert!(response.body.is_empty());
        assert_eq!(response.header("ETag"), Some(etag.as_str()));
    }
    println!(
        "  reload: {} × 304, {:.1} ms",
        paths.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    // HEAD: the headers, no body.
    let head = conn.request("HEAD", "/app.js", &[("Cookie", &cookie)], b"");
    assert_eq!(head.status, 200);
    assert!(head.body.is_empty());

    // Content types, and the documents are well-formed.
    let types = [
        ("/", "text/html; charset=utf-8"),
        ("/app.js", "text/javascript; charset=utf-8"),
        ("/style.css", "text/css; charset=utf-8"),
        ("/favicon.svg", "image/svg+xml"),
    ];
    for (path, wanted) in types {
        let response = conn.request("GET", path, &[("Cookie", &cookie)], b"");
        assert_eq!(response.header("Content-Type"), Some(wanted), "{path}");
        if path == "/" {
            well_formed(&response.text());
        }
    }
    well_formed(&http(port, "GET", "/", &[], b"").text());
    finish(&env, page.daemon);
}

fn limits_and_slow_clients() {
    let env = Env::new();
    let page = start_page(&env);
    let port = page.port;

    // A head over 16 KiB.
    let big = "x".repeat(17 * 1024);
    let response = http(port, "GET", "/", &[("X-Big", &big)], b"");
    assert_eq!(response.status, 431);
    // Too many headers.
    let mut many = Http::connect(port);
    let mut raw = String::from("GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n");
    for index in 0..80 {
        raw.push_str(&format!("X-{index}: y\r\n"));
    }
    raw.push_str("\r\n");
    many.stream.write_all(raw.as_bytes()).unwrap();
    assert_eq!(many.read(false).unwrap().status, 431);
    // A body over 4 KiB.
    let body = vec![b'k'; 5 * 1024];
    let response = http(
        port,
        "POST",
        "/session",
        &[("Origin", &origin(port))],
        &body,
    );
    assert_eq!(response.status, 413);
    // Malformed: not HTTP; an absolute-form target; chunked bodies.
    let mut junk = Http::connect(port);
    junk.stream.write_all(b"HELLO\r\n\r\n").unwrap();
    assert_eq!(junk.read(false).unwrap().status, 400);
    assert_eq!(http(port, "GET", "http://127.0.0.1/", &[], b"").status, 400);
    assert_eq!(
        http(
            port,
            "POST",
            "/session",
            &[("Transfer-Encoding", "chunked"), ("Origin", &origin(port))],
            b"0\r\n\r\n"
        )
        .status,
        400
    );
    println!("  head > 16 KiB: 431; > 64 headers: 431; body > 4 KiB: 413; malformed: 400");

    // Keep-alive: several requests on one connection - a signed-in
    // browser's. *(review)* Without a session, every answer closes.
    let signed = sign_in(port, &page.key);
    let cookie = format!("pondlet_session={}", cookie_of(&signed));
    let mut keep = Http::connect(port);
    for _ in 0..3 {
        let response = keep.request("GET", "/style.css", &[("Cookie", &cookie)], b"");
        assert_eq!(response.status, 200);
        assert_eq!(response.header("Connection"), Some("keep-alive"));
    }
    let mut anonymous = Http::connect(port);
    let response = anonymous.request("GET", "/style.css", &[], b"");
    assert_eq!(response.status, 200);
    assert_eq!(response.header("Connection"), Some("close"));
    assert!(anonymous.closed_within(QUICK));
    // `Connection: close` is honoured.
    let mut closing = Http::connect(port);
    let response = closing.request(
        "GET",
        "/style.css",
        &[("Connection", "close"), ("Cookie", &cookie)],
        b"",
    );
    assert_eq!(response.status, 200);
    assert!(closing.closed_within(QUICK));

    // A client that never finishes its head is let go (10 s), and does not
    // hold up anyone else meanwhile.
    let mut slow = Http::connect(port);
    slow.stream
        .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n")
        .unwrap();
    let started = Instant::now();
    assert_eq!(http(port, "GET", "/", &[], b"").status, 200);
    let other = started.elapsed();
    assert!(
        slow.closed_within(Duration::from_secs(30)),
        "slowloris kept"
    );
    let let_go = started.elapsed();
    println!(
        "  an unfinished head is let go after {:.1} s; another request meanwhile took {:.1} ms",
        let_go.as_secs_f64(),
        other.as_secs_f64() * 1000.0
    );
    assert!(let_go >= Duration::from_secs(8), "{let_go:?}");
    finish(&env, page.daemon);
}

/// Spawns a process that exits at once, five times: the machine's baseline.
fn spawn_baseline() -> f64 {
    let mut spawns: Vec<Duration> = (0..5)
        .map(|_| {
            let started = Instant::now();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["stub", "exit"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
            started.elapsed()
        })
        .collect();
    support::median_ms(&mut spawns)
}

/// `data` of the pipe's answer to `request`.
fn pipe(client: &mut Client, request: &Request) -> Value {
    client.request(request).expect("the pipe's answer").data
}

fn one_protocol_and_push_latency() {
    let env = Env::new();
    team(&env, &[("lead", "osc"), ("worker", "plain")]);
    env.json(&["up"]);
    let page = start_page(&env);
    let (_, mut ws) = open_page(&env, page.port);
    let mut user = Client::connect(&env.endpoint(), None).unwrap();
    let dir = ws_dir(&env);

    // The same question, both ways: the same answer.
    let questions: Vec<(Request, &str, Value)> = vec![
        (
            Request::Ls {
                dir: None,
                all: true,
            },
            "ls",
            json!({ "all": true }),
        ),
        (
            Request::Status {
                dir: Some(dir.clone()),
                agent: Some("lead".into()),
                seen: false,
            },
            "status",
            json!({ "dir": dir, "agent": "lead" }),
        ),
        (
            Request::BoardShow {
                dir: Some(dir.clone()),
            },
            "board-show",
            json!({ "dir": dir }),
        ),
        (
            Request::Reports {
                dir: Some(dir.clone()),
                agent: None,
            },
            "reports",
            json!({ "dir": dir }),
        ),
    ];
    for (request, op, args) in &questions {
        let mut same = false;
        for _ in 0..5 {
            let before = pipe(&mut user, request);
            let page_answer = ws.ok(op, Some(args.clone()));
            let after = pipe(&mut user, request);
            if page_answer == before || page_answer == after {
                same = true;
                break;
            }
        }
        assert!(same, "{op}: the page's answer is not the pipe's");
    }
    // Errors are the pipe's errors too.
    let unknown = ws.call("status", Some(json!({ "dir": dir, "agent": "ghost" })));
    assert_eq!(unknown["ok"], false);
    let piped = user
        .request(&Request::Status {
            dir: Some(dir.clone()),
            agent: Some("ghost".into()),
            seen: false,
        })
        .err()
        .unwrap()
        .to_string();
    assert!(
        piped.contains(unknown["error"]["message"].as_str().unwrap()),
        "{piped} / {unknown}"
    );
    // Not for the page: a terminal is watched with `screen`.
    for (op, args) in [
        (
            "attach",
            json!({ "dir": dir, "agent": "lead", "cols": 80, "rows": 24 }),
        ),
        ("preview", json!({ "dir": dir, "agent": "lead" })),
    ] {
        let refused = ws.call(op, Some(args));
        assert_eq!(refused["error"]["code"], "unsupported", "{refused}");
    }
    println!("  ls, status, board-show, reports, an error: the WebSocket's answer is the pipe's");

    // The log: its last lines first (the page cannot read the file), then
    // each new one.
    let follow = ws.send_req("follow-log", None);
    let answer = ws.reply(follow);
    assert!(answer["data"]["tail"].as_u64().unwrap() > 0, "{answer}");
    let mut seen = Vec::new();
    while let Some(frame) = ws.next_json(Duration::from_millis(500)) {
        if frame["t"] == "log" && frame["s"] == follow {
            seen.push(frame["line"].as_str().unwrap().to_owned());
        }
    }
    assert!(
        seen.iter()
            .any(|line| line.contains("page: a browser signed in")),
        "{seen:#?}"
    );
    ws.send_text(&json!({ "t": "cancel", "s": follow }).to_string());

    // A push: the page's subscription gets the event the TUI's would.
    let sub = ws.send_req("subscribe", Some(json!({ "topics": ["board"] })));
    assert_eq!(ws.reply(sub)["ok"], true);
    // The push is timed less the daemon's own time making the change (the
    // write and its sync to disk, the reply's `took_us`), as in the bench: a
    // CI runner's disk can take longer than the budget on its own.
    let mut latencies = Vec::new();
    let mut whole = Vec::new();
    let mut writes = Vec::new();
    for round in 0..40 {
        let started = Instant::now();
        let reply = user
            .request(&Request::BoardWrite {
                dir: Some(dir.clone()),
                mode: BoardMode::Append,
                markdown: format!("- line {round}"),
            })
            .expect("the pipe's answer");
        let write = Duration::from_micros(reply.took_us);
        loop {
            let frame = ws.next_json(QUICK).expect("the board event");
            if frame["t"] == "event" && frame["topic"] == "board" {
                assert_eq!(frame["s"], sub, "{frame}");
                break;
            }
        }
        let elapsed = started.elapsed();
        whole.push(elapsed);
        writes.push(write);
        latencies.push(elapsed.saturating_sub(write));
    }
    let median = support::median_ms(&mut latencies);
    let p95 = support::percentile_ms(&mut latencies, 95);
    let whole_p95 = support::percentile_ms(&mut whole, 95);
    let write_p95 = support::percentile_ms(&mut writes, 95);
    let spawn = spawn_baseline();
    println!(
        "  change (board-write on the pipe) → event frame on the page, less the write itself: median {median:.2} ms, p95 {p95:.2} ms (40 rounds; the whole path p95 {whole_p95:.2} ms, the write and its sync p95 {write_p95:.2} ms; spawn baseline {spawn:.0} ms)"
    );
    assert!(
        p95 <= 50.0,
        "push latency p95 {p95} ms over the 50 ms budget"
    );
    assert!(
        write_p95 <= support::WRITE_P95_MS,
        "the board write's p95 {write_p95:.1} ms is over {} ms",
        support::WRITE_P95_MS
    );

    // A cancelled stream sends nothing more.
    ws.send_text(&json!({ "t": "cancel", "s": sub }).to_string());
    std::thread::sleep(Duration::from_millis(200));
    pipe(
        &mut user,
        &Request::BoardWrite {
            dir: Some(dir.clone()),
            mode: BoardMode::Append,
            markdown: "- after cancel".into(),
        },
    );
    assert!(
        ws.next_json(Duration::from_millis(500)).is_none(),
        "a cancelled subscription still pushed"
    );
    drop(ws);
    finish(&env, page.daemon);
}

fn a_slow_reader_is_let_go_without_delaying_another() {
    let env = Env::new();
    // A long agent list makes every `ls` answer large.
    let names: Vec<String> = (0..12).map(|index| format!("w{index:02}")).collect();
    let agents: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "plain")).collect();
    team(&env, &agents);
    env.json(&["up"]);
    let page = start_page(&env);
    let port = page.port;
    let (_, mut good) = open_page(&env, port);
    let (cookie, second) = open_page(&env, port);
    // The slow one: a raw socket that asks and never reads.
    let mut slow = Http::connect(port);
    let header = format!("pondlet_session={cookie}");
    let mine = origin(port);
    let response = slow.request(
        "GET",
        "/ws",
        &[
            ("Upgrade", "websocket"),
            ("Connection", "Upgrade"),
            ("Sec-WebSocket-Version", "13"),
            ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ("Cookie", &header),
            ("Origin", &mine),
        ],
        b"",
    );
    assert_eq!(response.status, 101);
    let hello = json!({ "t": "hello", "protocol": 1, "client": "slow", "secret": second.secret })
        .to_string();
    let hello = wsproto::encode_masked(wsproto::OP_TEXT, hello.as_bytes(), true, [9, 9, 9, 9]);
    slow.stream.write_all(&hello).unwrap();

    // The good page's round trip before.
    let mut before = Vec::new();
    for _ in 0..20 {
        let started = Instant::now();
        good.ok("ping", None);
        before.push(started.elapsed());
    }
    let clients = |env: &Env| -> u64 { env.json(&["page", "status"])["clients"].as_u64().unwrap() };
    let at_first = clients(&env);
    assert_eq!(at_first, 3, "three pages open");

    // The flood: thousands of `ls` it never reads the answers to.
    let mut writer = slow.stream.try_clone().unwrap();
    writer
        .set_write_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    let flooding = std::thread::spawn(move || {
        let request = r#"{"t":"req","id":1,"request":{"op":"ls","args":{"all":true}}}"#;
        let frame =
            wsproto::encode_masked(wsproto::OP_TEXT, request.as_bytes(), true, [5, 6, 7, 8]);
        let mut sent = 0;
        for _ in 0..20_000 {
            if writer.write_all(&frame).is_err() {
                break;
            }
            sent += 1;
        }
        sent
    });
    let started = Instant::now();
    let mut during = Vec::new();
    let let_go = loop {
        let asked = Instant::now();
        good.ok("ping", None);
        during.push(asked.elapsed());
        if clients(&env) < at_first {
            break started.elapsed();
        }
        assert!(started.elapsed() < SLOW, "the slow reader was never let go");
        std::thread::sleep(Duration::from_millis(20));
    };
    let sent = flooding.join().unwrap();
    let before_median = support::median_ms(&mut before);
    let during_median = support::median_ms(&mut during);
    let during_p95 = support::percentile_ms(&mut during, 95);
    println!(
        "  a page that never reads ({sent} requests sent) let go after {:.2} s; another page's round trip: {before_median:.2} ms before, {during_median:.2} ms median / {during_p95:.2} ms p95 meanwhile ({} samples)",
        let_go.as_secs_f64(),
        during.len()
    );
    assert!(during_p95 < 250.0, "the other page waited {during_p95} ms");
    let log = log_text(&env);
    assert!(
        log.contains("page: let a page go"),
        "not logged:
{log}"
    );
    // The good page still works.
    good.ok("ls", Some(json!({ "all": true })));
    drop(good);
    finish(&env, page.daemon);
}

/// Text of a screen row (runs as the wire carries them).
fn row_text(runs: &Value) -> String {
    runs.as_array()
        .unwrap()
        .iter()
        .map(|run| run[0].as_str().unwrap().to_owned())
        .collect()
}

/// Reads screen frames of stream `s` until a row contains `needle`.
fn wait_screen(ws: &mut Ws, stream: u64, needle: &str, rows: &mut Vec<String>) -> Value {
    let deadline = Instant::now() + SLOW;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let frame = ws
            .next_json(left)
            .unwrap_or_else(|| panic!("no screen with {needle:?}; rows: {rows:#?}"));
        if frame["t"] != "screen" || frame["s"] != stream {
            continue;
        }
        let height = frame["rows"].as_u64().unwrap() as usize;
        if frame["full"] == true || rows.len() != height {
            *rows = vec![String::new(); height];
        }
        for line in frame["lines"].as_array().unwrap() {
            rows[line[0].as_u64().unwrap() as usize] = row_text(&line[1]);
        }
        if rows.iter().any(|row| row.contains(needle)) {
            return frame;
        }
    }
}

fn terminal_rows_typing_and_fit() {
    let env = Env::new();
    team(&env, &[("lead", "osc")]);
    env.json(&["up"]);
    env.wait_file("lead.token");
    let page = start_page(&env);
    let (_, mut ws) = open_page(&env, page.port);
    let dir = ws_dir(&env);

    let id = ws.send_req("screen", Some(json!({ "dir": dir, "agent": "lead" })));
    let reply = ws.reply(id);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["data"]["agent"], "lead");
    let first = loop {
        let frame = ws.next_json(SLOW).expect("a first screen frame");
        if frame["t"] == "screen" && frame["s"] == id {
            break frame;
        }
    };
    assert_eq!(first["full"], true, "the first frame is the whole screen");
    let cols = first["cols"].as_u64().unwrap();
    let mut rows = vec![String::new(); first["rows"].as_u64().unwrap() as usize];
    for line in first["lines"].as_array().unwrap() {
        rows[line[0].as_u64().unwrap() as usize] = row_text(&line[1]);
    }
    if !rows.iter().any(|row| row.contains("READY lead")) {
        wait_screen(&mut ws, id, "READY lead", &mut rows);
    }

    // Typing, as the page types: send-raw.
    let data = base64(b"hello page\r");
    let typed = Instant::now();
    ws.ok(
        "send-raw",
        Some(json!({ "dir": dir, "agent": "lead", "data": data })),
    );
    let after = wait_screen(&mut ws, id, "GOT:hello page", &mut rows);
    println!(
        "  typed → its answer on the page's screen: {:.1} ms",
        typed.elapsed().as_secs_f64() * 1000.0
    );
    assert_eq!(
        after["full"], false,
        "a change is sent as the rows that changed"
    );
    assert!(
        after["lines"].as_array().unwrap().len() < rows.len(),
        "{after}"
    );

    // "fit": resize, then a new screen stream at the new size. The frame
    // comes from the resize itself, whether or not the program redraws (this
    // stub does not; ConPTY does on Windows), and keeps what was on the screen.
    assert_ne!(cols, 100);
    ws.ok(
        "resize",
        Some(json!({ "dir": dir, "agent": "lead", "cols": 100, "rows": 30 })),
    );
    let resized = loop {
        let frame = ws.next_json(SLOW).expect("a frame after resize");
        if frame["t"] == "screen" && frame["s"] == id && frame["cols"] == 100 {
            break frame;
        }
    };
    assert_eq!(resized["rows"], 30);
    assert_eq!(resized["full"], true);
    rows = vec![String::new(); 30];
    for line in resized["lines"].as_array().unwrap() {
        rows[line[0].as_u64().unwrap() as usize] = row_text(&line[1]);
    }
    assert!(
        rows.iter().any(|row| row.contains("GOT:hello page")),
        "the resized screen kept its text: {rows:#?}"
    );
    // Whatever follows for a second (ConPTY's own redraw on Windows) never
    // shows the screen without its text.
    let watch_until = Instant::now() + Duration::from_secs(1);
    let mut after_resize = 0;
    while let Some(frame) = ws.next_json(watch_until.saturating_duration_since(Instant::now())) {
        if frame["t"] != "screen" || frame["s"] != id {
            continue;
        }
        after_resize += 1;
        let height = frame["rows"].as_u64().unwrap() as usize;
        if frame["full"] == true || rows.len() != height {
            rows = vec![String::new(); height];
        }
        for line in frame["lines"].as_array().unwrap() {
            rows[line[0].as_u64().unwrap() as usize] = row_text(&line[1]);
        }
        assert!(
            rows.iter().any(|row| row.contains("GOT:hello page")),
            "a frame after the resize lost the text: {frame}"
        );
    }
    let bad = ws.call(
        "resize",
        Some(json!({ "dir": dir, "agent": "lead", "cols": 5000, "rows": 30 })),
    );
    assert_eq!(bad["ok"], false);
    println!(
        "  screen: full first, then changed rows; resize 100×30 arrives as a full frame with \
         its text, then {after_resize} frame(s) in a second, none without it"
    );

    // Its end: the agent stops, the stream says so.
    ws.ok("agent-stop", Some(json!({ "dir": dir, "name": "lead" })));
    loop {
        let frame = ws.next_json(SLOW).expect("the end of the screen stream");
        if (frame["t"] == "exit" || frame["t"] == "end") && frame["s"] == id {
            break;
        }
    }
    drop(ws);
    finish(&env, page.daemon);
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(TABLE[((n >> (18 - 6 * index)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn an_idle_open_page_costs_nothing() {
    let env = Env::new();
    team(&env, &[("lead", "osc"), ("worker", "osc")]);
    env.json(&["up"]);
    env.wait_file("lead.token");
    env.wait_file("worker.token");
    let page = start_page(&env);
    let (_, mut ws) = open_page(&env, page.port);
    let dir = ws_dir(&env);
    // What the page opens: the subscription, the log, two screens.
    ws.ok(
        "subscribe",
        Some(json!({ "topics": ["agents", "workspaces", "board", "reports", "runs"] })),
    );
    ws.ok("follow-log", None);
    ws.ok("screen", Some(json!({ "dir": dir, "agent": "lead" })));
    ws.ok("screen", Some(json!({ "dir": dir, "agent": "worker" })));
    // Let what was already true arrive, and the agents' start-up output
    // go quiet (the activity window, 3 s, is the daemon's own clock wake).
    while ws.next_json(Duration::from_secs(4)).is_some() {}

    let mut user = Client::connect(&env.endpoint(), None).unwrap();
    let info =
        |user: &mut Client| -> pondlet::protocol::ServeInfo { user.call(&Request::Info).unwrap() };
    let wakes_before = info(&mut user).wakes;
    #[cfg(windows)]
    let cpu_before = support::jobs::cpu_ms(page.daemon);
    let mut frames = Vec::new();
    let quiet = Instant::now();
    while quiet.elapsed() < Duration::from_secs(5) {
        if let Some(frame) = ws.next_json(Duration::from_secs(5).saturating_sub(quiet.elapsed())) {
            frames.push(frame);
        }
    }
    #[cfg(windows)]
    let cpu = support::jobs::cpu_ms(page.daemon) - cpu_before;
    #[cfg(not(windows))]
    let cpu = 0.0;
    let wakes_after = info(&mut user).wakes;
    println!(
        "  an open page, 2 terminals shown, nothing happening, 5 s: {} frames, {} clock wakes, daemon CPU {cpu:.1} ms",
        frames.len(),
        wakes_after.clock - wakes_before.clock
    );
    assert!(
        frames.is_empty(),
        "an idle page was sent frames: {frames:#?}"
    );
    assert_eq!(wakes_after.clock, wakes_before.clock);
    assert!(cpu <= 100.0, "{cpu} ms of CPU for an idle page");
    drop(ws);
    finish(&env, page.daemon);
}

fn page_stop_closes_pages_and_frees_the_port() {
    let env = Env::new();
    team(&env, &[("lead", "osc")]);
    env.json(&["up"]);
    // Status before: not served (and it starts no daemon of its own).
    let page = start_page(&env);
    let port = page.port;
    let status = env.run(&["page", "status"]);
    assert_eq!(status.code, 0, "{status:#?}");
    assert!(status.stdout.contains(&format!("127.0.0.1:{port}")));
    // Idempotent: a second `page` keeps the port and gives a new key.
    let again = env.json(&["page", "--no-open"]);
    assert_eq!(again["status"], "already-serving");
    assert_eq!(again["page"]["port"], port);
    assert_ne!(
        again["page"]["sign_in"].as_str().unwrap(),
        format!("http://127.0.0.1:{port}/#k={}", page.key)
    );
    // Another port while served: said, not done.
    let other = env.run(&["page", "--no-open", "--port", "1"]);
    assert_ne!(other.code, 0);
    assert!(other.stderr.contains("not 1"), "{other:#?}");

    let (cookie, mut first) = open_page(&env, port);
    let (_, mut second) = open_page(&env, port);
    first.ok("subscribe", Some(json!({ "topics": ["agents"] })));
    let stopped = env.json(&["page", "stop"]);
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["clients"], 2);
    for ws in [&mut first, &mut second] {
        while ws.next_json(QUICK).is_some() {}
        assert_eq!(ws.closed, Some(1001), "closed as going away");
    }
    // The port is free: this test can listen on it.
    let freed = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port)));
    assert!(freed.is_ok(), "port {port} is still taken: {freed:?}");
    drop(freed);
    assert_eq!(env.run(&["page", "status"]).code, 3);

    // Served again: the old sign-in is over.
    let page2 = start_page(&env);
    let old = Ws::open(page2.port, Some(&cookie), Some(&origin(page2.port)));
    assert_eq!(
        old.err().unwrap().status,
        401,
        "a sign-in outlived page stop"
    );
    // `stop` from the page: answered, then the daemon goes.
    let (_, mut ws) = open_page(&env, page2.port);
    let pids = agent_pids(&env);
    let reply = ws.call("stop", None);
    assert_eq!(reply["ok"], true, "{reply}");
    while ws.next_json(QUICK).is_some() {}
    assert_gone(page2.daemon);
    for pid in pids {
        assert_gone(pid);
    }
    assert!(!env.config.join("serve.json").exists());
    assert!(
        TcpStream::connect(("127.0.0.1", page2.port)).is_err(),
        "the page outlived its daemon"
    );
    println!(
        "  page stop: both pages closed 1001, port free, sign-ins ended; `stop` from the page ends the daemon and its agents"
    );
}

/// *(review, WP21)* A browser that holds a live cookie but lost its secret
/// signs in with a new address: the page trades the key itself (`proto.js`,
/// which the sign-in page imports, is served without a session), over the
/// live cookie, and the new session's secret opens the page. A refused key
/// changes nothing for the session already there.
fn a_key_signs_in_over_a_live_cookie() {
    let env = Env::new();
    let page = start_page(&env);
    let port = page.port;
    let mine = origin(port);
    // The sign-in page's module, without a session; the app's are not.
    let proto = http(port, "GET", "/proto.js", &[], b"");
    assert_eq!(proto.status, 200, "{proto:?}");
    assert!(proto.text().contains("export async function signIn"));
    assert_eq!(http(port, "GET", "/app.js", &[], b"").status, 401);
    let (old_cookie, old_secret) = signed_in(&env, port);
    let old_header = format!("pondlet_session={old_cookie}");
    // The secret lost: the cookie alone is refused at the hello.
    let mut lost = Ws::open(port, Some(&old_cookie), Some(&mine)).unwrap();
    let error = lost.refused_hello(&json!({ "t": "hello", "protocol": 1, "client": "x" }));
    assert_eq!(error["code"], "unknown-credential");
    // A new address, traded as the page trades it: over the live cookie.
    let key = fresh_key(&env);
    let signed = http(
        port,
        "POST",
        "/session",
        &[("Origin", &mine), ("Cookie", &old_header)],
        key.as_bytes(),
    );
    assert_eq!(signed.status, 200, "{signed:?}");
    let (cookie, secret) = (cookie_of(&signed), secret_of(&signed));
    assert_ne!(cookie, old_cookie);
    let mut ws = Ws::open(port, Some(&cookie), Some(&mine)).unwrap();
    ws.hello(&secret);
    ws.ok("ping", None);
    // The same key again, from a working page: refused; the page goes on,
    // and so does the older session.
    let again = http(
        port,
        "POST",
        "/session",
        &[
            ("Origin", &mine),
            ("Cookie", &format!("pondlet_session={cookie}")),
        ],
        key.as_bytes(),
    );
    assert_eq!(again.status, 401);
    assert!(again.header("Set-Cookie").is_none());
    ws.ok("ping", None);
    let mut older = Ws::open(port, Some(&old_cookie), Some(&mine)).unwrap();
    older.hello(&old_secret);
    println!(
        "  a live cookie without its secret: a new key traded over it signs in; the key again is refused and the open page goes on"
    );
    drop((ws, older));
    finish(&env, page.daemon);
}

/// *(review)* A browser sends the session cookie to every port of
/// `127.0.0.1`, so a server on another port can hold it. A raw client with
/// the right `Host`, `Origin` and cookie but not the secret is refused at
/// the hello; with the secret it is the page. Also: a cookie set from
/// another port in front of the real one does not sign the browser out,
/// and the sign-in removes the browser-opening file that holds its key.
fn the_cookie_alone_is_not_enough() {
    let env = Env::new();
    let page = start_page(&env);
    let port = page.port;
    let mine = origin(port);
    // The file `pondlet page` opens the browser with, holding the key.
    let open_file = pondlet::page::open_file(&env.config);
    std::fs::create_dir_all(open_file.parent().unwrap()).unwrap();
    std::fs::write(&open_file, format!("{mine}/#k={}", page.key)).unwrap();
    let signed = sign_in(port, &page.key);
    assert_eq!(signed.status, 200, "{signed:?}");
    assert!(!open_file.exists(), "the key's file outlived the sign-in");
    let (cookie, secret) = (cookie_of(&signed), secret_of(&signed));

    // What the cookie alone gets: the files and the probe ...
    let header = format!("pondlet_session={cookie}");
    assert_eq!(
        http(port, "GET", "/app.js", &[("Cookie", &header)], b"").status,
        200
    );
    assert_eq!(
        http(port, "GET", "/session", &[("Cookie", &header)], b"").status,
        204
    );
    // ... and a socket that is refused at its hello: no secret, a made-up
    // one, the key, the cookie itself.
    let hellos = [
        json!({ "t": "hello", "protocol": 1, "client": "x" }),
        json!({ "t": "hello", "protocol": 1, "client": "x", "secret": "0".repeat(64) }),
        json!({ "t": "hello", "protocol": 1, "client": "x", "secret": page.key }),
        json!({ "t": "hello", "protocol": 1, "client": "x", "secret": cookie }),
    ];
    for hello in &hellos {
        let mut raw = Ws::open(port, Some(&cookie), Some(&mine)).expect("the upgrade");
        let error = raw.refused_hello(hello);
        assert_eq!(error["code"], "unknown-credential", "{error}");
    }
    // A request before any hello gets nothing either.
    let mut early = Ws::open(port, Some(&cookie), Some(&mine)).unwrap();
    early.send_text(r#"{"t":"req","id":1,"request":{"op":"ls","args":{"all":true}}}"#);
    assert!(early.next_json(QUICK).is_none());
    assert_eq!(early.closed, Some(1002), "closed as a protocol error");
    assert_eq!(
        env.json(&["page", "status"])["clients"],
        0,
        "a refused socket counted as a page"
    );
    println!(
        "  the cookie alone, right Host and Origin: the files and /session; its socket refused at the hello (no, a made-up, the key's, the cookie's secret)"
    );

    // With the secret: the page.
    let mut ws = Ws::open(port, Some(&cookie), Some(&mine)).unwrap();
    ws.hello(&secret);
    ws.ok("ls", Some(json!({ "all": true })));
    // Another session's secret does not go with this cookie.
    let (other_cookie, other_secret) = signed_in(&env, port);
    let mut crossed = Ws::open(port, Some(&cookie), Some(&mine)).unwrap();
    let error = crossed.refused_hello(
        &json!({ "t": "hello", "protocol": 1, "client": "x", "secret": other_secret }),
    );
    assert_eq!(error["code"], "unknown-credential");
    // A junk cookie of the name in front of the real one (as another port
    // can set): still signed in, and the page still opens.
    let junk = format!("{}; pondlet_session={other_cookie}", "0".repeat(64));
    assert_eq!(
        http(
            port,
            "GET",
            "/session",
            &[("Cookie", &format!("pondlet_session={junk}"))],
            b""
        )
        .status,
        204
    );
    let mut behind = Ws::open(port, Some(&junk), Some(&mine)).unwrap();
    behind.hello(&other_secret);
    behind.ok("ping", None);
    assert_eq!(env.json(&["page", "status"])["clients"], 2);
    let log = log_text(&env);
    let line = "page: refused a page's socket: its hello said no secret";
    assert!(log.contains(line), "{line} not in the log:\n{log}");
    println!(
        "  with the secret: the page; another session's secret: refused; a junk cookie in front: still signed in"
    );
    drop((ws, behind));
    finish(&env, page.daemon);
}

/// *(review)* However many sockets a client without a session holds,
/// half-writes or keeps reopening, a signed-in browser loads the page,
/// probes `/session` and opens its WebSocket.
/// The page's budget for connections without a session, held by clients
/// that each dribble a request a byte at a time and never finish it: past
/// their grace they are let go oldest first, however much they sent, and a
/// signed-in browser is answered.
fn dribbling_sockets_never_keep_a_signed_in_browser_out() {
    let env = Env::new();
    let page = start_page(&env);
    let port = page.port;
    let (cookie, _secret) = signed_in(&env, port);
    let header = format!("pondlet_session={cookie}");
    let count = pondlet::page::MAX_UNPROVEN + 4;
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let dribblers: Vec<_> = (0..count)
        .map(|_| {
            let stop = std::sync::Arc::clone(&stop);
            std::thread::spawn(move || {
                let mut socket = TcpStream::connect(("127.0.0.1", port)).expect("connect");
                let request = b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Slow: ";
                let mut sent = 0;
                // A byte every 20 ms, never the end of the head: the bytes
                // after the request line go on for ever.
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    let byte = request.get(sent).copied().unwrap_or(b'a');
                    if socket.write_all(&[byte]).is_err() {
                        return (sent, true);
                    }
                    sent += 1;
                    std::thread::sleep(Duration::from_millis(20));
                }
                (sent, false)
            })
        })
        .collect();
    // Past the grace, every place is held by a dribbler.
    std::thread::sleep(pondlet::page::UNPROVEN_GRACE * 2);
    let started = Instant::now();
    let mut browser = Http::connect(port);
    let index = browser.request("GET", "/", &[("Cookie", &header)], b"");
    let took = started.elapsed();
    assert_eq!(index.status, 200, "{index:?}");
    let _ = browser.stream.shutdown(std::net::Shutdown::Both);
    // Let the dribblers find out, then stop the rest.
    std::thread::sleep(Duration::from_millis(500));
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let ended: Vec<(usize, bool)> = dribblers
        .into_iter()
        .map(|dribbler| dribbler.join().unwrap())
        .collect();
    let closed = ended.iter().filter(|(_, closed)| *closed).count();
    let most = ended.iter().map(|(sent, _)| *sent).max().unwrap_or(0);
    println!(
        "  {count} sockets dribbling a request (up to {most} bytes each): {closed} let go, a \
         signed-in browser answered in {:.0} ms",
        took.as_secs_f64() * 1000.0
    );
    assert!(
        closed >= count - pondlet::page::MAX_UNPROVEN,
        "only {closed} of {count} dribblers let go"
    );
    finish(&env, page.daemon);
}

fn unproven_sockets_never_keep_a_signed_in_browser_out() {
    let env = Env::new();
    let page = start_page(&env);
    let port = page.port;
    let (cookie, secret) = signed_in(&env, port);
    let header = format!("pondlet_session={cookie}");
    // 200 sockets that send nothing, 20 that send half a request.
    let mut held: Vec<TcpStream> = (0..200)
        .map(|_| TcpStream::connect(("127.0.0.1", port)).expect("connect"))
        .collect();
    for _ in 0..20 {
        let mut half = TcpStream::connect(("127.0.0.1", port)).unwrap();
        half.write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n")
            .unwrap();
        held.push(half);
    }
    // And one that keeps opening more, meanwhile.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let churn = {
        let stop = std::sync::Arc::clone(&stop);
        std::thread::spawn(move || {
            let mut opened = 0;
            let mut kept = VecDeque::new();
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                if let Ok(socket) = TcpStream::connect(("127.0.0.1", port)) {
                    kept.push_back(socket);
                    opened += 1;
                }
                if kept.len() > 50 {
                    kept.pop_front();
                }
            }
            opened
        })
    };
    let started = Instant::now();
    // Fewer rounds than the 16 open pages the daemon takes; each round's
    // sockets are closed (the reader thread holds a clone of the socket).
    for round in 0..12 {
        let mut browser = Http::connect(port);
        let index = browser.request("GET", "/", &[("Cookie", &header)], b"");
        assert_eq!(index.status, 200, "round {round}: {index:?}");
        assert!(index.text().contains("/app.js"));
        let probe = browser.request("GET", "/session", &[("Cookie", &header)], b"");
        assert_eq!(probe.status, 204, "round {round}");
        let mut ws = Ws::open(port, Some(&cookie), Some(&origin(port)))
            .unwrap_or_else(|response| panic!("round {round}: upgrade refused: {response:?}"));
        ws.hello(&secret);
        ws.ok("ping", None);
        let _ = ws.writer.shutdown(std::net::Shutdown::Both);
        let _ = browser.stream.shutdown(std::net::Shutdown::Both);
    }
    let took = started.elapsed();
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let opened = churn.join().unwrap();
    // Most of the idle ones were let go to make room.
    let mut closed = 0;
    for socket in &mut held {
        socket
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let mut byte = [0_u8; 1];
        let open = match socket.read(&mut byte) {
            Err(error) => matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
            Ok(read) => read > 0,
        };
        if !open {
            closed += 1;
        }
    }
    println!(
        "  220 sockets held without a session ({closed} let go) and {opened} more opened meanwhile: a signed-in browser loaded /, /session and its WebSocket 12 times in {:.0} ms",
        took.as_secs_f64() * 1000.0
    );
    assert!(closed >= 200, "only {closed} of 220 idle sockets let go");
    drop(held);
    finish(&env, page.daemon);
}

/// *(review)* A flood of refused requests is logged a few lines a minute,
/// then counted: the real record is not rotated out of the log.
fn a_flood_of_refusals_is_counted_not_logged() {
    let env = Env::new();
    let page = start_page(&env);
    let port = page.port;
    for _ in 0..300 {
        let refused = http(
            port,
            "POST",
            "/session",
            &[("Origin", "http://evil.example")],
            b"k=00",
        );
        assert_eq!(refused.status, 403);
    }
    env.json(&["page", "stop"]);
    let log = log_text(&env);
    let lines = log
        .lines()
        .filter(|line| line.contains("page: refused a POST /session"))
        .count();
    println!("  300 refused POSTs: {lines} logged, the rest counted");
    assert!(lines <= 20, "{lines} refusal lines logged");
    assert!(
        log.contains("more refusal(s) were not logged"),
        "no count:\n{log}"
    );
    finish(&env, page.daemon);
}

/// *(review)* An open stream's id again is refused: the stream is not
/// replaced, so a `cancel` ends it and nothing more arrives on it.
fn a_request_id_is_one_streams() {
    let env = Env::new();
    let page = start_page(&env);
    let (_, mut ws) = open_page(&env, page.port);
    let follow = r#"{"t":"req","id":50,"request":{"op":"follow-log"}}"#;
    ws.send_text(follow);
    assert_eq!(ws.reply(50)["ok"], true);
    ws.send_text(follow);
    let again = ws.reply(50);
    assert_eq!(again["ok"], false, "{again}");
    assert_eq!(again["error"]["code"], "invalid", "{again}");
    ws.send_text(r#"{"t":"cancel","s":50}"#);
    std::thread::sleep(Duration::from_millis(200));
    while ws.next_json(Duration::from_millis(300)).is_some() {}
    // Something for the log: a request for a rebinding name.
    http(page.port, "GET", "/", &[("Host", "evil.example:1")], b"");
    ws.ok("ping", None);
    let mut after = Vec::new();
    while let Some(frame) = ws.next_json(Duration::from_millis(1000)) {
        after.push(frame);
    }
    assert!(
        after.iter().all(|frame| frame["s"] != 50),
        "a stream ran on after its cancel: {after:#?}"
    );
    println!("  an open stream's id again: refused (invalid); its cancel ends it");
    drop(ws);
    finish(&env, page.daemon);
}

/// The user's message to a run's top agent while the run waits on them
/// resumes it, and says so on `runs` - so a TUI or a page stops showing
/// "a run waits on you" at once, not at the next unrelated change.
fn a_run_resumed_by_the_user_is_pushed() {
    let env = Env::new();
    env.write_team(&format!(
        "[workspace]
root = \"lead\"

[[channel]]
name = \"tasks\"

         [[channel]]
name = \"approved\"

         [[workflow]]
name = \"review\"
enter = \"#tasks\"
finish = \"#approved\"

         [[agent]]
name = \"lead\"
run = {}
privileged = true
listen = [\"tasks\"]
can_send = [\"approved\"]
",
        toml_argv(&stub_argv("rec"))
    ));
    env.json(&["up"]);
    env.wait_file("lead.token");
    let dir = ws_dir(&env);
    let mut user = Client::connect(&env.endpoint(), None).unwrap();
    let run_status = |user: &mut Client| -> Value {
        pipe(
            user,
            &Request::RunStatus {
                dir: Some(dir.clone()),
                run: None,
            },
        )
    };
    support::wait_until(
        "lead idle",
        || serde_json::to_value(support::agent(&env.json(&["ls"]), "lead")).unwrap(),
        |lead| lead["state"] == "idle",
    );
    env.json(&["run", "review", "pick a database"]);
    support::wait_until(
        "the task typed into lead",
        || Value::from(support::received(&env, "lead")),
        |text| text.as_str().unwrap().contains("pick a database"),
    );
    // lead hands the question up; no wire routes it: the run waits on you.
    support::ctl(&env, "lead", "report postgres or sqlite?");
    support::wait_until(
        "the run waiting on the user",
        || run_status(&mut user),
        |run| run["waiting_on_you"] == true,
    );

    let frames = support::Frames::new(
        Client::connect(&env.endpoint(), None)
            .unwrap()
            .subscribe(&["runs"])
            .unwrap(),
    );
    pipe(
        &mut user,
        &Request::Send {
            dir: Some(dir.clone()),
            agent: "lead".into(),
            text: "sqlite".into(),
        },
    );
    let sent_at = Instant::now();
    let frame = frames.next(
        Instant::now() + QUICK,
        "a runs event after the user's answer",
        || run_status(&mut Client::connect(&env.endpoint(), None).unwrap()).to_string(),
    );
    assert!(
        matches!(&frame, pondlet::protocol::ServerFrame::Event { topic, .. } if topic == "runs"),
        "{frame:?}"
    );
    let after = run_status(&mut user);
    assert_eq!(after["waiting_on_you"], false, "{after}");
    println!(
        "  the user's answer → a runs event: {:.1} ms; run status no longer waits on the user",
        sent_at.elapsed().as_secs_f64() * 1000.0
    );
    drop(frames);
    finish(&env, env.daemon_pid().unwrap());
}

// ------------------------------------------------------------ mods

/// A mod whose one panel prints `source` (a file the test rewrites).
fn panel_mod(env: &Env, id: &str, source: &std::path::Path) -> std::path::PathBuf {
    let dir = env.root.as_path().join("mod-sources").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let argv = vec![
        support::path_str(&std::env::current_exe().unwrap()),
        "panelcmd".to_owned(),
        support::path_str(source),
    ];
    std::fs::write(
        dir.join("pondlet-mod.toml"),
        format!(
            "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\npermissions = []\n\n\
             [[panels]]\nid = \"out\"\ntitle = \"Out\"\ncommand = {}\nrefresh = \"manual\"\nrender = \"text\"\n",
            toml_argv(&argv)
        ),
    )
    .unwrap();
    std::fs::write(dir.join("README.md"), "a test mod\n").unwrap();
    dir
}

/// Waits on the page's socket for a `panel` frame of stream `s` that
/// `check` accepts. Returns it and every other frame it went past.
fn wait_panel(
    ws: &mut Ws,
    stream: u64,
    what: &str,
    check: impl Fn(&Value) -> bool,
) -> (Value, Vec<Value>) {
    let deadline = Instant::now() + SLOW;
    let mut last = Value::Null;
    let mut passed = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Some(frame) = ws.next_json(left) else {
            panic!("no panel frame with {what}; last: {last}");
        };
        if frame["t"] == "panel" && frame["s"] == stream {
            if check(&frame["panel"]) {
                return (frame["panel"].clone(), passed);
            }
            last = frame["panel"].clone();
        } else {
            passed.push(frame);
        }
    }
}

/// A mod panel on the page: the page watches it as the TUI does (a
/// `mod-panel` stream with `watch`), gets its output when it first runs,
/// and gets the next output pushed when the panel is refreshed elsewhere -
/// the page asks nothing in between.
fn a_mod_panel_reaches_the_page_and_is_pushed() {
    let env = Env::new();
    team(&env, &[("lead", "osc")]);
    env.json(&["up"]);
    let source = env.root.as_path().join("panel-output.txt");
    std::fs::write(&source, "first output\n<script>alert(1)</script>\n").unwrap();
    let installed = env.json(&[
        "mod",
        "install",
        &support::path_str(&panel_mod(&env, "shows", &source)),
        "--yes",
    ]);
    assert!(installed.to_string().contains("shows"), "{installed}");
    let page = start_page(&env);
    let (_, mut ws) = open_page(&env, page.port);
    let dir = ws_dir(&env);

    let id = ws.send_req(
        "mod-panel",
        Some(json!({ "dir": dir, "mod": "shows", "panel": "out", "watch": true })),
    );
    let reply = ws.reply(id);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["data"]["title"], "Out", "{reply}");
    assert!(reply["data"].get("problem").is_none(), "{reply}");
    // Watched, it runs (a panel nobody looks at does not).
    let (first, _) = wait_panel(&mut ws, id, "its first output", |view| {
        view["last"]["output"]
            .as_str()
            .is_some_and(|out| out.contains("first output"))
    });
    assert_eq!(first["last"]["result"], "ok", "{first}");
    // The output is the mod's text, as it printed it: the page draws it as
    // text (`web/modpanel.test.js` holds that), the wire carries it as is.
    assert!(
        first["last"]["output"]
            .as_str()
            .unwrap()
            .contains("<script>")
    );

    // Refreshed by someone else (the pipe, as the TUI's `r`): pushed.
    std::fs::write(&source, "second output\n").unwrap();
    let mut user = Client::connect(&env.endpoint(), None).unwrap();
    let asked = Instant::now();
    pipe(
        &mut user,
        &Request::ModRefresh {
            dir: Some(dir.clone()),
            mod_id: "shows".into(),
            panel: "out".into(),
        },
    );
    wait_panel(&mut ws, id, "the refreshed output", |view| {
        view["last"]["output"]
            .as_str()
            .is_some_and(|out| out.contains("second output"))
    });
    println!(
        "  a mod panel on the page: first output pushed; a refresh elsewhere → the new output on the page in {:.0} ms (spawn baseline {:.0} ms)",
        asked.elapsed().as_secs_f64() * 1000.0,
        spawn_baseline()
    );
    // `mod-refresh` from the page itself works too.
    std::fs::write(&source, "third output\n").unwrap();
    ws.ok(
        "mod-refresh",
        Some(json!({ "dir": dir, "mod": "shows", "panel": "out" })),
    );
    wait_panel(&mut ws, id, "the output the page asked for", |view| {
        view["last"]["output"]
            .as_str()
            .is_some_and(|out| out.contains("third output"))
    });
    // Cancelled, the stream sends nothing more.
    ws.send_text(&json!({ "t": "cancel", "s": id }).to_string());
    std::thread::sleep(Duration::from_millis(300));
    std::fs::write(&source, "fourth output\n").unwrap();
    pipe(
        &mut user,
        &Request::ModRefresh {
            dir: Some(dir.clone()),
            mod_id: "shows".into(),
            panel: "out".into(),
        },
    );
    let quiet = Instant::now() + Duration::from_secs(3);
    while let Some(frame) = ws.next_json(quiet.saturating_duration_since(Instant::now())) {
        assert!(
            !(frame["t"] == "panel" && frame["s"] == id),
            "a cancelled panel stream pushed: {frame}"
        );
    }
    drop(ws);
    finish(&env, page.daemon);
}

/// A layout may name a panel whose mod is not installed: the page is told
/// so (not an error that breaks it), and when the mod is installed while
/// the page is open, the open panel gets its output - pushed by the
/// daemon's `mod-reload`, as the TUI's panel does.
fn a_mod_installed_while_the_page_is_open_reaches_it() {
    let env = Env::new();
    team(&env, &[("lead", "osc")]);
    env.json(&["up"]);
    let page = start_page(&env);
    let (_, mut ws) = open_page(&env, page.port);
    let dir = ws_dir(&env);
    let sub = ws.send_req("subscribe", Some(json!({ "topics": ["workspaces"] })));
    assert_eq!(ws.reply(sub)["ok"], true);

    let id = ws.send_req(
        "mod-panel",
        Some(json!({ "dir": dir, "mod": "late", "panel": "out", "watch": true })),
    );
    let reply = ws.reply(id);
    assert_eq!(reply["ok"], true, "{reply}");
    let problem = reply["data"]["problem"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(problem.contains("late"), "a missing mod says so: {reply}");

    let source = env.root.as_path().join("late-output.txt");
    std::fs::write(&source, "installed while you looked\n").unwrap();
    env.json(&[
        "mod",
        "install",
        &support::path_str(&panel_mod(&env, "late", &source)),
        "--yes",
    ]);
    let (view, passed) = wait_panel(&mut ws, id, "the installed mod's output", |view| {
        view["last"]["output"]
            .as_str()
            .is_some_and(|out| out.contains("installed while you looked"))
    });
    assert!(view.get("problem").is_none(), "{view}");
    assert_eq!(view["title"], "Out");
    // The mod lists follow too: a `workspaces` event reached the page.
    assert!(
        passed.iter().any(|frame| frame["t"] == "event"
            && frame["topic"] == "workspaces"
            && frame["s"] == sub),
        "no workspaces event after the install: {passed:?}"
    );
    println!(
        "  a mod installed while the page was open: its panel's problem cleared and its output pushed; a workspaces event too"
    );
    drop(ws);
    finish(&env, page.daemon);
}

/// A layout added or removed while the page is open (`layout apply` of a
/// template, `layout import`, `layout rm`, in a terminal) is announced: the
/// page gets a `workspaces` event, on which it reads its layout list again
/// (`web/layout.test.js` holds what it then shows).
fn a_layout_added_while_the_page_is_open_reaches_it() {
    let env = Env::new();
    team(&env, &[("lead", "osc")]);
    env.json(&["up"]);
    let page = start_page(&env);
    let (_, mut ws) = open_page(&env, page.port);
    let dir = ws_dir(&env);
    let sub = ws.send_req("subscribe", Some(json!({ "topics": ["workspaces"] })));
    assert_eq!(ws.reply(sub)["ok"], true);
    let ids = |ws: &mut Ws| -> Vec<String> {
        let id = ws.send_req("layouts", Some(json!({ "dir": dir })));
        let reply = ws.reply(id);
        reply["data"]["layouts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|layout| layout["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let announced = |ws: &mut Ws, what: &str| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let frame = ws
                .next_json(left)
                .unwrap_or_else(|| panic!("no workspaces event after {what}"));
            if frame["t"] == "event" && frame["topic"] == "workspaces" && frame["s"] == sub {
                return;
            }
        }
    };
    assert!(!ids(&mut ws).contains(&"dashboard".to_owned()));
    env.json(&["layout", "apply", "dashboard"]);
    announced(&mut ws, "layout apply of a template");
    assert!(ids(&mut ws).contains(&"dashboard".to_owned()));
    env.json(&["layout", "rm", "dashboard"]);
    announced(&mut ws, "layout rm");
    assert!(!ids(&mut ws).contains(&"dashboard".to_owned()));
    let file = env.root.as_path().join("mine.json");
    let exported = env.run(&["layout", "export", "wall"]);
    std::fs::write(
        &file,
        exported
            .stdout
            .replace("\"id\": \"wall\"", "\"id\": \"mine\""),
    )
    .unwrap();
    env.json(&["layout", "import", &support::path_str(&file)]);
    announced(&mut ws, "layout import");
    assert!(ids(&mut ws).contains(&"mine".to_owned()));
    println!("  layouts added and removed in a terminal: each announced to the open page");
    drop(ws);
    finish(&env, page.daemon);
}

/// *(step 12)* What the page gained, through its socket as the user:
/// - an `ansi` panel comes with styled rows, run at the size the page says
///   it shows it at, and again for a new size the page says (`resize`);
/// - `mod-list` carries the user's key bindings; `mod-run` runs an action
///   (as the TUI's `M` does) without holding the page's other requests
///   behind it;
/// - `layouts` lists the templates apart, and `layout-apply` adds one to the
///   user's layouts, announced with `workspaces`.
fn mod_actions_ansi_panels_sizes_and_templates_on_the_page() {
    let env = Env::new();
    team(&env, &[("lead", "osc")]);
    env.json(&["up"]);
    let exe = support::path_str(&std::env::current_exe().unwrap());
    let source = env.root.as_path().join("mod-sources").join("acts");
    std::fs::create_dir_all(&source).unwrap();
    let argv = |args: &[&str]| {
        let mut all = vec![exe.clone()];
        all.extend(args.iter().map(|arg| (*arg).to_owned()));
        toml_argv(&all)
    };
    std::fs::write(
        source.join("pondlet-mod.toml"),
        format!(
            "id = \"acts\"\nname = \"acts\"\nversion = \"1.0.0\"\npermissions = []\n\n\
             [[actions]]\nid = \"slow\"\ntitle = \"Slow\"\ncontexts = [\"workspace\"]\ncommand = {}\n\n\
             [[actions]]\nid = \"hi\"\ntitle = \"Say hi\"\ncontexts = [\"agent\"]\ncommand = {}\n\n\
             [[panels]]\nid = \"colour\"\ntitle = \"Colour\"\ncommand = {}\nrender = \"ansi\"\n",
            argv(&["actioncmd", "2000", "slow done"]),
            argv(&["actioncmd", "0", "hello agent"]),
            argv(&["sizecmd"]),
        ),
    )
    .unwrap();
    env.json(&["mod", "install", &support::path_str(&source), "--yes"]);
    std::fs::create_dir_all(env.config.join("mods")).unwrap();
    std::fs::write(
        env.config.join("mods").join("keys.toml"),
        "[keys]\nP = \"acts/hi\"\n",
    )
    .unwrap();
    let page = start_page(&env);
    let (_, mut ws) = open_page(&env, page.port);
    let dir = ws_dir(&env);
    let sub = ws.send_req("subscribe", Some(json!({ "topics": ["workspaces"] })));
    assert_eq!(ws.reply(sub)["ok"], true);

    // The mods and the user's key bindings.
    let listed = ws.ok("mod-list", Some(json!({ "dir": dir })));
    assert_eq!(listed["keys"], json!({ "P": "acts/hi" }), "{listed}");
    assert_eq!(listed["mods"][0]["actions"].as_array().unwrap().len(), 2);

    // An `ansi` panel: styled rows, at the page's size.
    let id = ws.send_req(
        "mod-panel",
        Some(json!({ "dir": dir, "mod": "acts", "panel": "colour", "watch": true, "cols": 120, "rows": 30 })),
    );
    assert_eq!(ws.reply(id)["ok"], true);
    let ran_at = |ws: &mut Ws, cols: u64| {
        wait_panel(ws, id, &format!("a run at {cols} columns"), |view| {
            view["running"] == false && view["cols"] == cols
        })
        .0
    };
    let view = ran_at(&mut ws, 120);
    let runs = &view["runs"][0];
    assert_eq!(runs[0][0], "COLS=120", "{view}");
    assert_eq!(runs[0][1], 2, "green, as the screen model read it: {view}");
    assert_eq!(runs[0][3], 1, "bold: {view}");
    assert_eq!(runs[1][0], " plain", "{view}");
    // The page says a new size: one run at it, once it holds.
    ws.send_text(&json!({ "t": "resize", "s": id, "cols": 90, "rows": 30 }).to_string());
    let view = ran_at(&mut ws, 90);
    assert_eq!(view["runs"][0][0][0], "COLS=90", "{view}");

    // An action that takes 2 s does not hold the page's next request.
    let slow = ws.send_req(
        "mod-run",
        Some(json!({ "dir": dir, "mod": "acts", "action": "slow" })),
    );
    let ping = ws.send_req("ping", None);
    let first = loop {
        let frame = ws.next_json(QUICK).expect("a reply");
        if frame["t"] == "reply" {
            break frame;
        }
    };
    assert_eq!(first["id"], ping, "the ping waited for the action: {first}");
    let done = ws.reply(slow);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["data"]["outcome"]["result"], "ok", "{done}");
    assert_eq!(
        done["data"]["outcome"]["output"].as_str().unwrap().trim(),
        "slow done"
    );
    assert_eq!(done["data"]["context"], "workspace");
    // An agent's action, as `M` on an agent (or its bound key) runs it.
    let hi = ws.ok(
        "mod-run",
        Some(json!({ "dir": dir, "mod": "acts", "action": "hi", "agent": "lead" })),
    );
    assert_eq!(hi["context"], "agent", "{hi}");
    assert_eq!(
        hi["outcome"]["output"].as_str().unwrap().trim(),
        "hello agent"
    );

    // Templates, apart; "add to my layouts" copies one and announces it.
    let layouts = ws.ok("layouts", Some(json!({ "dir": dir })));
    let templates: Vec<(String, bool)> = layouts["templates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["id"].as_str().unwrap().to_owned(),
                t["copied"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        templates,
        [
            ("focus".to_owned(), false),
            ("pair".to_owned(), false),
            ("review".to_owned(), false),
            ("dashboard".to_owned(), false)
        ]
    );
    assert!(
        layouts["templates"][0]["tabs"]
            .as_array()
            .is_some_and(|tabs| !tabs.is_empty())
    );
    let applied = ws.ok("layout-apply", Some(json!({ "id": "focus", "dir": dir })));
    assert_eq!(applied["active"], "focus", "{applied}");
    assert!(applied["copied_template"].is_string(), "{applied}");
    let deadline = Instant::now() + QUICK;
    loop {
        let frame = ws
            .next_json(deadline.saturating_duration_since(Instant::now()))
            .expect("a workspaces event after layout-apply");
        if frame["t"] == "event" && frame["topic"] == "workspaces" && frame["s"] == sub {
            break;
        }
    }
    let layouts = ws.ok("layouts", Some(json!({ "dir": dir })));
    assert_eq!(layouts["active"], "focus");
    assert!(
        layouts["layouts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["id"] == "focus" && l["from"] == "user")
    );
    assert_eq!(layouts["templates"][0]["copied"], true);
    assert!(env.config.join("layouts").join("focus.json").is_file());
    // Again: nothing more is copied; still made active.
    let again = ws.ok("layout-apply", Some(json!({ "id": "focus", "dir": dir })));
    assert!(again["copied_template"].is_null(), "{again}");
    let missing = ws.call("layout-apply", Some(json!({ "id": "nope" })));
    assert_eq!(missing["error"]["code"], "not-found", "{missing}");
    println!(
        "  the page: ansi rows at its size and again at a new one; an action that does not hold the page; templates tried apart and added"
    );
    drop(ws);
    finish(&env, page.daemon);
}

// ------------------------------------------------------------ the demo

/// The demo agent: a colourful stand-in for a coding agent, for looking at
/// the page by hand. `<test exe> demo <pondlet exe> <role>`, role one of
/// `working`, `done`, `blocked`, `idle`, `unknown`, `asker`.
///
/// It draws a banner in 16, 256 and true colours with every attribute and
/// some wide characters, announces its state with OSC 7501 (`unknown` says
/// nothing), and answers each line typed with a coloured echo. Lines
/// `work`, `done`, `idle`, `blocked` change its state; a line with `ASK:`
/// in it reports the rest to its parent (the user, for the top agent - a
/// run then waits on you). `working` prints a build log line every 2 s.
mod demo {
    use std::io::Write;
    use std::process::Command;

    pub fn maybe_run() {
        let args: Vec<String> = std::env::args().collect();
        if args.get(1).map(String::as_str) == Some("demo") {
            let pondlet = args.get(2).cloned().unwrap_or_default();
            let role = args.get(3).cloned().unwrap_or_default();
            run(&pondlet, &role);
        }
    }

    fn out(text: &str) {
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(text.as_bytes());
        let _ = stdout.flush();
    }

    fn osc(state: &str) {
        out(&format!("\x1b]7501;state={state}:app=demo\x07"));
    }

    fn report(pondlet: &str, args: &[&str]) {
        let _ = Command::new(pondlet)
            .arg("report")
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }

    fn banner(name: &str, role: &str) {
        out("\x1b[2J\x1b[H");
        out(&format!(
            "\x1b[1;38;2;95;215;175m◆ {name}\x1b[0m \x1b[2m· demo agent · {role}\x1b[0m\r\n\r\n"
        ));
        let mut named = String::from(" ");
        for index in 0..8 {
            named.push_str(&format!("\x1b[3{index}m■\x1b[0m"));
        }
        named.push(' ');
        for index in 0..8 {
            named.push_str(&format!("\x1b[9{index}m■\x1b[0m"));
        }
        named.push_str("  ");
        for index in 0..8 {
            named.push_str(&format!("\x1b[4{index}m  \x1b[0m"));
        }
        out(&format!("{named}\r\n "));
        for index in (16..232).step_by(9) {
            out(&format!("\x1b[48;5;{index}m \x1b[0m"));
        }
        out("\r\n ");
        for step in 0..48 {
            let red = 255 - step * 5;
            let blue = step * 5;
            out(&format!("\x1b[48;2;{red};90;{blue}m \x1b[0m"));
        }
        out("\r\n\r\n");
        out(
            " \x1b[1mbold\x1b[0m \x1b[2mdim\x1b[0m \x1b[3mitalic\x1b[0m \x1b[4munderline\x1b[0m \x1b[7minverse\x1b[0m \x1b[9mstrike\x1b[0m  完成 ✓ 測試\r\n\r\n",
        );
    }

    fn run(pondlet: &str, role: &str) -> ! {
        let name = std::env::var("PONDLET_AGENT").unwrap_or_else(|_| "demo".to_owned());
        banner(&name, role);
        if role != "unknown" {
            out("\x1b[?2004h");
        }
        // The state it rests in between turns.
        let mut rest = match role {
            "working" => "working",
            "done" => "done",
            "blocked" => "blocked",
            "unknown" => "",
            _ => "idle",
        }
        .to_owned();
        match role {
            "working" => osc("working"),
            "done" => {
                osc("working");
                out(" \x1b[32mrunning 14 tests … ok\x1b[0m\r\n");
                report(pondlet, &["14 passed, 0 failed; the parser change is safe"]);
                osc("done");
            }
            "blocked" => {
                out(" \x1b[33mwhich database should the cache use?\x1b[0m\r\n");
                report(
                    pondlet,
                    &["--blocked", "which database should the cache use?"],
                );
                osc("blocked");
            }
            "unknown" => out(" \x1b[2m(says nothing about its state)\x1b[0m\r\n"),
            _ => osc("idle"),
        }
        if role == "working" {
            std::thread::spawn(|| {
                let crates = [
                    "pondlet-core",
                    "pondlet-term",
                    "pondlet",
                    "serde_json",
                    "toml",
                ];
                let mut count = 0_usize;
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    count += 1;
                    let krate = crates[count % crates.len()];
                    out(&format!(
                        " \x1b[1;32m   Compiling\x1b[0m {krate} v0.{count}.0 \x1b[2m({count} of ∞)\x1b[0m\r\n"
                    ));
                }
            });
        }
        out(&format!(
            " \x1b[2mtype a line; `work`, `done`, `idle`, `blocked` change my state\x1b[0m\r\n\x1b[36m{name}›\x1b[0m "
        ));
        let stdin = std::io::stdin();
        let mut line = String::new();
        loop {
            match crate::support::read_typed_line(&stdin, &mut line) {
                Ok(0) | Err(_) => std::process::exit(0),
                Ok(_) => {}
            }
            let text = line
                .trim()
                .replace("\x1b[200~", "")
                .replace("\x1b[201~", "");
            // A turn: working while it answers, then back to rest (a
            // delivery waits for this, as it would for a real agent).
            if !rest.is_empty() {
                osc("working");
            }
            match text.as_str() {
                "work" => "working".clone_into(&mut rest),
                "done" | "idle" | "blocked" => text.clone_into(&mut rest),
                _ => {}
            }
            out(&format!(
                "\x1b[35m‹ got\x1b[0m \x1b[1m{}\x1b[0m\r\n",
                text.chars().take(200).collect::<String>()
            ));
            if let Some((_, question)) = text.split_once("ASK:") {
                out(" \x1b[33masking the user…\x1b[0m\r\n");
                report(pondlet, &[question.trim()]);
            }
            std::thread::sleep(std::time::Duration::from_millis(600));
            if !rest.is_empty() {
                osc(&rest);
            }
            out(&format!("\x1b[36m{name}›\x1b[0m "));
        }
    }
}
