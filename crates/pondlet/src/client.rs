//! The client side of the protocol: connect, say hello, make requests, and
//! turn a connection into an event, log or terminal stream.

use std::io::{self, BufRead, BufReader, Write};

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::endpoint::{self, Conn, Endpoint};
use crate::protocol::{
    ClientFrame, ErrorBody, MAX_LINE, PROTOCOL, Request, ScopeInfo, ServerFrame, code,
};

/// Why a call failed.
#[derive(Debug)]
pub enum ClientError {
    /// No daemon listens on the endpoint.
    NotRunning,
    /// The daemon answered with an error (or refused the connection).
    Daemon(ErrorBody),
    /// The connection itself failed, or a frame did not parse.
    Io(io::Error),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRunning => f.write_str("the daemon is not running"),
            Self::Daemon(error) => write!(f, "{}: {}", error.code, error.message),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<io::Error> for ClientError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// The longest [`Client::connect`] waits for a daemon that is stopping to
/// be gone. Stopping ends every agent (each within the backend's grace), so
/// this can take a while; past it the `going` error is returned as it is.
pub const GOING_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// A successful reply.
#[derive(Debug, Clone)]
pub struct Reply {
    pub data: Value,
    /// The daemon's own time on the request, in microseconds.
    pub took_us: u64,
}

/// One connection, after the hello.
pub struct Client {
    conn: Conn,
    reader: BufReader<Conn>,
    next_id: u64,
    pub server_pid: u32,
    pub server_version: String,
    pub scope: ScopeInfo,
}

/// Reads one frame. `None` at end of stream.
pub fn read_frame<T: DeserializeOwned, R: BufRead>(reader: &mut R) -> io::Result<Option<T>> {
    let mut line = Vec::new();
    let read = io::Read::take(&mut *reader, MAX_LINE as u64 + 1).read_until(b'\n', &mut line)?;
    if read == 0 {
        return Ok(None);
    }
    if line.len() > MAX_LINE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a frame is longer than the protocol allows",
        ));
    }
    serde_json::from_slice(&line)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Whether a hello failed because the other end closed: what an ending
/// daemon's endpoint does in its last moment.
fn closed_in_hello(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
    )
}

/// Writes one frame as one write.
pub fn write_frame<T: serde::Serialize>(mut writer: impl Write, frame: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(frame).map_err(io::Error::other)?;
    line.push(b'\n');
    writer.write_all(&line)?;
    writer.flush()
}

impl Client {
    /// Connects and says hello. `token` is an agent's credential.
    ///
    /// A daemon that is ending - stopped, killed, crashed - can still take
    /// a connection for a moment and then close it before its hello: its
    /// endpoint goes only when its last handle does. That is no daemon, not
    /// an error: such a connection is tried again (for at most a second and
    /// a half) until the endpoint answers or is gone.
    ///
    /// A daemon that has begun to stop refuses the hello as `going`
    /// ([`code::GOING`]): that too is waited out - for at most
    /// [`GOING_WAIT`] - until the endpoint is gone (`NotRunning`, and a
    /// user's command then starts a new daemon, once) or answers again.
    pub fn connect(endpoint: &Endpoint, token: Option<&str>) -> Result<Self, ClientError> {
        let started = std::time::Instant::now();
        let closing_until = started + std::time::Duration::from_millis(1500);
        loop {
            match Self::connect_once(endpoint, token) {
                Err(ClientError::Io(error))
                    if closed_in_hello(&error) && std::time::Instant::now() < closing_until =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(ClientError::Daemon(error))
                    if error.code == code::GOING && started.elapsed() < GOING_WAIT =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                other => return other,
            }
        }
    }

    fn connect_once(endpoint: &Endpoint, token: Option<&str>) -> Result<Self, ClientError> {
        let conn = match endpoint::connect(endpoint) {
            Ok(conn) => conn,
            Err(error) if endpoint::is_not_running(&error) => return Err(ClientError::NotRunning),
            Err(error) => return Err(ClientError::Io(error)),
        };
        write_frame(
            &conn,
            &ClientFrame::Hello {
                protocol: PROTOCOL,
                client: format!("{}/{}", pondlet_core::APP, env!("CARGO_PKG_VERSION")),
                token: token.map(str::to_owned),
            },
        )?;
        let mut reader = BufReader::new(conn.clone());
        match read_frame::<ServerFrame, _>(&mut reader)? {
            Some(ServerFrame::Hello {
                protocol,
                server,
                pid,
                scope,
            }) => {
                if protocol != PROTOCOL {
                    return Err(ClientError::Daemon(protocol_mismatch(protocol, PROTOCOL)));
                }
                Ok(Self {
                    conn,
                    reader,
                    next_id: 1,
                    server_pid: pid,
                    server_version: server,
                    scope,
                })
            }
            Some(ServerFrame::Refused { error }) => Err(ClientError::Daemon(error)),
            Some(other) => Err(ClientError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("expected a hello, got {other:?}"),
            ))),
            None => Err(ClientError::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the daemon closed the connection during the hello",
            ))),
        }
    }

    /// Sends `request` and waits for its reply.
    pub fn request(&mut self, request: &Request) -> Result<Reply, ClientError> {
        let id = self.next_id;
        self.next_id += 1;
        write_frame(
            &self.conn,
            &ClientFrame::Req {
                id,
                request: request.clone(),
            },
        )?;
        loop {
            match read_frame::<ServerFrame, _>(&mut self.reader)? {
                Some(ServerFrame::Reply {
                    id: answered,
                    ok,
                    data,
                    error,
                    took_us,
                }) if answered == id => {
                    return if ok {
                        Ok(Reply { data, took_us })
                    } else {
                        Err(ClientError::Daemon(error.unwrap_or_else(|| {
                            ErrorBody::new(code::FAILED, "the daemon reported an error without one")
                        })))
                    };
                }
                Some(ServerFrame::Refused { error }) => return Err(ClientError::Daemon(error)),
                Some(_) => continue,
                None => {
                    return Err(ClientError::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the daemon closed the connection before replying",
                    )));
                }
            }
        }
    }

    /// [`request`](Self::request), with the reply's data parsed as `T`.
    pub fn call<T: DeserializeOwned>(&mut self, request: &Request) -> Result<T, ClientError> {
        let reply = self.request(request)?;
        serde_json::from_value(reply.data)
            .map_err(|error| ClientError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))
    }

    /// Turns the connection into an event stream.
    pub fn subscribe(mut self, topics: &[&str]) -> Result<Stream, ClientError> {
        self.request(&Request::Subscribe {
            topics: topics.iter().map(|topic| (*topic).to_owned()).collect(),
        })?;
        Ok(self.into_stream())
    }

    /// Turns the connection into the daemon's log, line by line.
    pub fn follow_log(mut self) -> Result<Stream, ClientError> {
        self.request(&Request::FollowLog)?;
        Ok(self.into_stream())
    }

    /// Turns the connection into an agent's terminal.
    pub fn attach(
        mut self,
        dir: Option<String>,
        agent: &str,
        cols: u16,
        rows: u16,
    ) -> Result<Stream, ClientError> {
        self.request(&Request::Attach {
            dir,
            agent: agent.to_owned(),
            cols,
            rows,
        })?;
        Ok(self.into_stream())
    }

    /// Turns the connection into an agent's terminal output, without
    /// attaching (step 6); the reply carries the terminal's size.
    pub fn preview(
        mut self,
        dir: Option<String>,
        agent: &str,
    ) -> Result<(Stream, Reply), ClientError> {
        let reply = self.request(&Request::Preview {
            dir,
            agent: agent.to_owned(),
        })?;
        Ok((self.into_stream(), reply))
    }

    /// *(step 6, mods)* A mod's panel: the reply is its latest output
    /// ([`crate::mods::wire::PanelView`]); with `watch` the connection then
    /// carries a `panel` frame per change, and the panel counts as looked at
    /// until it is closed.
    pub fn mod_panel(
        self,
        dir: Option<String>,
        mod_id: &str,
        panel: &str,
        watch: bool,
    ) -> Result<(Stream, Reply), ClientError> {
        self.mod_panel_at(dir, mod_id, panel, watch, None)
    }

    /// *(step 12)* [`Self::mod_panel`], saying the columns and rows the
    /// panel is shown at: its command runs with `COLUMNS` and `LINES` of
    /// the largest viewer. A new size is a `resize` frame on the stream
    /// ([`Stream::send`]).
    pub fn mod_panel_at(
        mut self,
        dir: Option<String>,
        mod_id: &str,
        panel: &str,
        watch: bool,
        size: Option<(u16, u16)>,
    ) -> Result<(Stream, Reply), ClientError> {
        let reply = self.request(&Request::ModPanel {
            dir,
            mod_id: mod_id.to_owned(),
            panel: panel.to_owned(),
            watch,
            cols: size.map(|size| size.0),
            rows: size.map(|size| size.1),
        })?;
        Ok((self.into_stream(), reply))
    }

    fn into_stream(self) -> Stream {
        Stream {
            conn: self.conn,
            reader: self.reader,
        }
    }

    pub fn conn(&self) -> &Conn {
        &self.conn
    }
}

/// A connection after `subscribe`, `follow-log` or `attach`: frames arrive
/// as the daemon pushes them.
pub struct Stream {
    pub conn: Conn,
    reader: BufReader<Conn>,
}

impl Stream {
    /// The next frame, waiting as long as it takes. `None` when the daemon
    /// closed the stream.
    pub fn next_frame(&mut self) -> io::Result<Option<ServerFrame>> {
        read_frame(&mut self.reader)
    }

    /// Sends a frame (attached: input, resize, detach).
    pub fn send(&self, frame: &ClientFrame) -> io::Result<()> {
        write_frame(&self.conn, frame)
    }

    /// A handle for writing from another thread.
    pub fn writer(&self) -> Conn {
        self.conn.clone()
    }
}

/// The refusal of a connection whose two ends speak different protocols:
/// `daemon` is the daemon's, `client` the one at the other end (this CLI,
/// the page). Whichever side finds the mismatch passes both, so the message
/// names each version where it belongs.
pub fn protocol_mismatch(daemon: u32, client: u32) -> ErrorBody {
    ErrorBody::new(
        code::PROTOCOL,
        format!(
            "the daemon speaks protocol {daemon} and this {} speaks {client}",
            pondlet_core::APP
        ),
    )
    .hint("a daemon from another version is running; restarting it stops every agent")
    .next(format!("{} serve restart", pondlet_core::APP))
}
