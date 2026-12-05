//! `preview`: an agent's terminal output as a stream, for a screen that
//! shows it without attaching (the TUI's `terminal` panel, step 6).
//!
//! It differs from `attach` in what it leaves alone: it does not resize the
//! agent's terminal, takes no input, and is not "seen" (design 5.2: a
//! preview on a wall of terminals is not a person looking at each one). It
//! is decided as `peek` is: the user, or an agent for itself and agents
//! below it.
//!
//! Frames: the reply `{agent, terminal, cols, rows}`, then `out` (the first
//! one is the replay), `resized {cols, rows}` when the terminal changes
//! size (someone attached), and `exit` / `end` as for `attach`. The stream
//! waits on the terminal's output; when the client has closed, it notices at
//! the next output or within 30 s, whichever comes first - so an idle
//! preview costs the daemon one wake per 30 s, not two per second.

use std::io::{BufReader, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pondlet_core::{Action, Backend, BackendEvent, Change, RecvError, Size, TerminalId};

use super::{Caller, Conn, Daemon, ErrorBody, spawn};
use crate::client::write_frame;
use crate::protocol::ServerFrame;
use crate::util::b64_encode;

/// How long a preview waits for output before checking that its client is
/// still there.
const IDLE_CHECK: Duration = Duration::from_secs(30);

impl Daemon {
    /// The terminal to preview and its size, after the scope check.
    pub(super) fn preview_target(
        &self,
        caller: &Caller,
        dir: Option<&str>,
        agent: &str,
    ) -> Result<(TerminalId, Size), ErrorBody> {
        let workspace = self.resolve(caller, dir)?;
        let own = matches!(caller, Caller::Agent { agent: me, .. } if me == agent);
        if !own {
            self.check(
                caller,
                &Action::Peek {
                    agent: agent.to_owned(),
                },
                Some(&workspace),
            )?;
        }
        let terminal = self.running_terminal(&workspace, agent)?;
        let size = Backend::list(&*self.backend)
            .ok()
            .and_then(|list| list.into_iter().find(|info| info.id == terminal))
            .map_or_else(Size::default, |info| info.size);
        Ok((terminal, size))
    }

    pub(super) fn stream_preview(
        &self,
        conn: &Conn,
        reader: BufReader<Conn>,
        terminal: &TerminalId,
    ) {
        // Events first, so a resize between the subscription and the first
        // output is not missed.
        let events = Backend::events(&*self.backend).ok();
        let stream = match Backend::subscribe(&*self.backend, terminal) {
            Ok(stream) => stream,
            Err(error) => {
                let _ = write_frame(
                    conn,
                    &ServerFrame::End {
                        reason: error.to_string(),
                    },
                );
                return;
            }
        };
        if !stream.replay.is_empty()
            && write_frame(
                conn,
                &ServerFrame::Out {
                    data: b64_encode(&stream.replay),
                },
            )
            .is_err()
        {
            return;
        }
        let closed = Arc::new(AtomicBool::new(false));
        {
            let closed = Arc::clone(&closed);
            // The client sends nothing; its end of stream ends the preview.
            spawn("preview-eof", move || {
                let mut reader = reader;
                let mut sink = [0_u8; 256];
                while matches!(reader.read(&mut sink), Ok(read) if read > 0) {}
                closed.store(true, Ordering::SeqCst);
            });
        }
        loop {
            if closed.load(Ordering::SeqCst) || self.stopping.load(Ordering::SeqCst) {
                break;
            }
            match stream.recv_timeout(IDLE_CHECK) {
                Ok(chunk) => {
                    // A resize comes before the output that redraws for it.
                    if let Some(events) = &events {
                        let mut size = None;
                        while let Ok(event) = events.try_recv() {
                            if let BackendEvent::Changed {
                                id,
                                change: Change::Resized { size: new },
                                ..
                            } = event
                                && id == *terminal
                            {
                                size = Some(new);
                            }
                        }
                        if let Some(size) = size
                            && write_frame(
                                conn,
                                &ServerFrame::Resized {
                                    cols: size.cols,
                                    rows: size.rows,
                                },
                            )
                            .is_err()
                        {
                            break;
                        }
                    }
                    if write_frame(
                        conn,
                        &ServerFrame::Out {
                            data: b64_encode(&chunk),
                        },
                    )
                    .is_err()
                    {
                        break;
                    }
                }
                Err(RecvError::Timeout) => {}
                Err(RecvError::Closed) => {
                    let _ = write_frame(conn, &ServerFrame::Exit { exit: None });
                    break;
                }
                Err(RecvError::Lagged) => {
                    let _ = write_frame(
                        conn,
                        &ServerFrame::End {
                            reason: "this preview fell too far behind the terminal".to_owned(),
                        },
                    );
                    break;
                }
            }
        }
    }
}
