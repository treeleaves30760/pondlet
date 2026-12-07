//! *(step 7)* The daemon's side of the page: the page's [`Host`] (its
//! requests are this daemon's own, with the user's scope), and the requests
//! step 7 added - `page-start`, `page-status`, `page-stop`, `layouts`,
//! `layout-save`, `team`, `init`, `resize`, *(step 12)* `layout-apply` - and
//! the `screen` stream on the IPC endpoint. Each is decided by the same
//! scope rule as every request.

use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use pondlet_core::bus::Subscription;
use pondlet_core::{APP, Action, Backend, ByteStream, Size, Team, TerminalId};
use serde_json::{Value, json};

use super::{Caller, Conn, Daemon, ErrorBody, invalid, lock, spawn};
use crate::client::write_frame;
use crate::page::screen::{Ended, ScreenModel};
use crate::protocol::{PageHere, Request, ServerFrame, code};

/// The page's view of the daemon. The daemon lives until its process ends,
/// so holding it is holding it for good.
pub(super) struct PageHost(pub(super) Arc<Daemon>);

impl crate::page::Host for PageHost {
    fn request(&self, request: Request) -> Result<Value, ErrorBody> {
        self.0.handle(&Caller::User, request)
    }

    fn subscribe(&self) -> Subscription {
        self.0.bus.subscribe()
    }

    fn follow_log(&self, lines: std::sync::mpsc::Sender<String>) -> u64 {
        let id = self.0.next_stream.fetch_add(1, Ordering::Relaxed);
        self.0.logger.follow(id, lines);
        id
    }

    fn unfollow_log(&self, id: u64) {
        self.0.logger.unfollow(id);
    }

    fn screen(&self, dir: Option<&str>, agent: &str) -> Result<crate::page::Terminal, ErrorBody> {
        self.0.screen_target(&Caller::User, dir, agent)
    }

    fn resubscribe(&self, terminal: &TerminalId) -> Result<ByteStream, String> {
        Backend::subscribe_resizes(&*self.0.backend, terminal).map_err(|error| error.to_string())
    }

    fn stop_daemon(&self) {
        self.0.begin_shutdown("the user stopped it from the page");
    }

    fn mod_panel(
        &self,
        dir: Option<&str>,
        mod_id: &str,
        panel: &str,
        watch: bool,
        size: (Option<u16>, Option<u16>),
    ) -> Result<(Value, Option<crate::page::PanelWatch>), ErrorBody> {
        // The page is the user: the same open as the pipe's `mod-panel`.
        let (view, watcher) =
            self.0
                .mod_panel_open(&Caller::User, dir, mod_id, panel, watch, size)?;
        let view = serde_json::to_value(view)
            .map_err(|error| ErrorBody::new(code::FAILED, error.to_string()))?;
        let watch = watcher.map(|(key, id, receiver)| {
            let daemon = Arc::clone(&self.0);
            let resizing = Arc::clone(&self.0);
            let resize_key = key.clone();
            crate::page::PanelWatch {
                next: Box::new(move || {
                    receiver
                        .recv()
                        .ok()
                        .and_then(|view| serde_json::to_value(view).ok())
                }),
                close: Box::new(move || daemon.panel_unwatch(&key, id)),
                resize: Box::new(move |cols, rows| {
                    resizing.panel_resize(&resize_key, id, cols, rows);
                }),
            }
        });
        Ok((view, watch))
    }

    fn log(&self, line: &str) {
        self.0.log(line);
    }

    fn stopping(&self) -> bool {
        self.0.stopping.load(Ordering::SeqCst)
    }

    fn config_dir(&self) -> PathBuf {
        self.0.config_dir.clone()
    }
}

fn user_only(what: &str) -> Action {
    Action::Operate {
        what: what.to_owned(),
    }
}

fn failed(error: impl std::fmt::Display) -> ErrorBody {
    ErrorBody::new(code::FAILED, error.to_string())
}

/// The folder `pondlet page` was run in, as the page's "here".
fn here_of(dir: &str) -> Option<PageHere> {
    let dir = pondlet_core::paths::canonical_dir(Path::new(dir)).ok()?;
    let team = Path::new(&dir)
        .join(pondlet_core::team_file_name())
        .is_file();
    Some(PageHere {
        name: pondlet_core::store::default_name(&dir),
        dir,
        team,
    })
}

impl Daemon {
    /// The requests step 7 added (all but `screen`, which is a stream).
    pub(super) fn page_request(
        self: &Arc<Self>,
        caller: &Caller,
        request: Request,
    ) -> Result<Value, ErrorBody> {
        let value = |info: crate::protocol::PageInfo| serde_json::to_value(info).map_err(failed);
        match request {
            Request::PageStart { port, dir } => {
                self.check(caller, &user_only("serving the page"), None)?;
                let host: Arc<dyn crate::page::Host> = Arc::new(PageHost(Arc::clone(self)));
                let info = self
                    .page
                    .start(host, port, dir.as_deref().and_then(here_of))?;
                // A daemon serving the page does not idle out (design 6.6).
                self.reset_idle();
                value(info)
            }
            Request::PageStatus => {
                self.check(caller, &user_only("reading the page's status"), None)?;
                value(self.page.status())
            }
            Request::PageStop => {
                self.check(caller, &user_only("stopping the page"), None)?;
                let info = self.page.stop("`page stop`");
                self.idle_check();
                value(info)
            }
            Request::Layouts { dir } => {
                let workspace = self.layout_workspace(caller, dir.as_deref());
                let (all, errors) = crate::layout::all(&self.config_dir, workspace.as_deref());
                let active = crate::layout::active(&self.config_dir, workspace.as_deref())
                    .layout
                    .id;
                let layouts: Vec<Value> = all
                    .iter()
                    .map(|found| {
                        let mut layout = serde_json::to_value(&found.layout).unwrap_or_default();
                        layout["from"] = Value::from(found.source.word());
                        layout["shadows"] = found
                            .shadows
                            .iter()
                            .map(|source| Value::from(source.word()))
                            .collect();
                        layout
                    })
                    .collect();
                // *(step 12)* The official templates, apart (never in a
                // cycle): the page's chooser offers them to try, and to add
                // to the user's layouts (`layout-apply`).
                let templates: Vec<Value> = crate::layout::templates()
                    .iter()
                    .map(|template| {
                        let mut layout = serde_json::to_value(template).unwrap_or_default();
                        layout["from"] = Value::from("template");
                        layout["copied"] =
                            Value::from(all.iter().any(|found| found.layout.id == template.id));
                        layout
                    })
                    .collect();
                Ok(json!({
                    "active": active,
                    "layouts": layouts,
                    "templates": templates,
                    "errors": errors.iter().map(ToString::to_string).collect::<Vec<_>>(),
                }))
            }
            Request::LayoutApply { id, dir } => {
                self.check(caller, &user_only("applying a layout"), None)?;
                let workspace = self.layout_workspace(caller, dir.as_deref());
                let applied =
                    crate::layout::apply_layout(&self.config_dir, workspace.as_deref(), &id)
                        .map_err(|error| error.body)?;
                self.log(&format!(
                    "layout {id} applied{} (from the page)",
                    applied
                        .copied
                        .as_ref()
                        .map(|file| format!(", the template copied to {}", file.display()))
                        .unwrap_or_default()
                ));
                // Open pages list it, an open TUI switches to it.
                self.publish(pondlet_core::bus::Topic::Workspaces);
                Ok(applied.json())
            }
            Request::LayoutSave { layout, force } => {
                self.check(caller, &user_only("saving a layout"), None)?;
                let layout = crate::layout::from_value(&layout).map_err(|problem| {
                    invalid(problem.to_string())
                        .hint("the schema is in `pondlet layout --help`")
                        .next(format!("{APP} layout export overview"))
                })?;
                let folder = crate::layout::user_dir(&self.config_dir);
                let file = folder.join(format!("{}.json", layout.id));
                if file.exists() && !force {
                    return Err(ErrorBody::new(
                        code::EXISTS,
                        format!("you have a layout '{}' already", layout.id),
                    )
                    .hint("save it under another name, or replace yours")
                    .next(format!("{APP} layout show {}", layout.id)));
                }
                std::fs::create_dir_all(&folder).map_err(failed)?;
                std::fs::write(&file, crate::layout::to_json(&layout)).map_err(failed)?;
                self.log(&format!(
                    "layout {} saved to {} (from the page)",
                    layout.id,
                    file.display()
                ));
                // Other open pages list it too (as after `layouts-changed`).
                self.publish(pondlet_core::bus::Topic::Workspaces);
                Ok(json!({ "id": layout.id, "file": file, "from": "user" }))
            }
            Request::Team { dir } => self.team_names(caller, dir.as_deref()),
            Request::Init { dir } => {
                self.check(caller, &user_only("writing a team file"), None)?;
                init(&dir)
            }
            Request::Resize {
                dir,
                agent,
                cols,
                rows,
            } => {
                let workspace = self.resolve(caller, dir.as_deref())?;
                self.check(caller, &user_only("resizing a terminal"), Some(&workspace))?;
                if !(2..=1000).contains(&cols) || !(2..=500).contains(&rows) {
                    return Err(invalid(format!(
                        "{cols}x{rows} is not a terminal size (2-1000 columns, 2-500 rows)"
                    )));
                }
                let terminal = self.running_terminal(&workspace, &agent)?;
                self.backend
                    .resize(&terminal, Size::new(cols, rows))
                    .map_err(failed)?;
                self.log(&format!("{workspace}/{agent}: resized to {cols}x{rows}"));
                Ok(json!({ "agent": agent, "cols": cols, "rows": rows }))
            }
            _ => Err(invalid("not handled here")),
        }
    }

    /// The workspace folder whose shared layouts count: the caller's own
    /// for an agent, else `dir` when it has a team file.
    fn layout_workspace(&self, caller: &Caller, dir: Option<&str>) -> Option<PathBuf> {
        let dir = match caller {
            Caller::Agent { workspace, .. }
            | Caller::Mod {
                workspace: Some(workspace),
                ..
            } => lock(&self.registry)
                .workspaces
                .get(workspace)
                .map(|ws| ws.team.dir.clone())?,
            // A mod may not read layouts (`action_of`); a global one has
            // no workspace of its own either way.
            Caller::Mod {
                workspace: None, ..
            } => return None,
            Caller::User => PathBuf::from(dir?),
        };
        let dir = pondlet_core::paths::canonical(&dir).ok()?;
        dir.join(pondlet_core::team_file_name())
            .is_file()
            .then_some(dir)
    }

    /// The team file's workflows and channels: the running team's when it
    /// is up, else the file's in `dir`.
    fn team_names(&self, caller: &Caller, dir: Option<&str>) -> Result<Value, ErrorBody> {
        let up = match caller {
            Caller::Agent { workspace, .. }
            | Caller::Mod {
                workspace: Some(workspace),
                ..
            } => Some(workspace.clone()),
            // The workspace rule refused it before it got here.
            Caller::Mod {
                workspace: None, ..
            } => {
                return Err(invalid("a mod with no workspace has no team file"));
            }
            Caller::User => {
                let dir = dir.ok_or_else(|| invalid("name the workspace folder"))?;
                self.store
                    .find_by_cwd(Path::new(dir))
                    .ok()
                    .flatten()
                    .map(|workspace| workspace.id)
            }
        };
        let names = |team: &Team| {
            json!({
                "team": true,
                "name": team.name,
                "root": team.root,
                "workflows": team.workflows.iter().map(|workflow| json!({
                    "name": workflow.name,
                    "enter": workflow.enter,
                    "finish": workflow.finish,
                })).collect::<Vec<_>>(),
                "channels": team.channels.iter().map(|channel| json!({
                    "name": channel.name,
                    "description": channel.description,
                })).collect::<Vec<_>>(),
            })
        };
        if let Some(id) = &up
            && let Some(ws) = lock(&self.registry).workspaces.get(id)
        {
            return Ok(names(&ws.team));
        }
        let Some(dir) = dir else {
            return Err(invalid("name the workspace folder"));
        };
        match Team::load(Path::new(dir)) {
            Ok(loaded) => Ok(names(&loaded.team)),
            Err(_) => Ok(json!({ "team": false, "workflows": [], "channels": [] })),
        }
    }

    /// The agent's terminal for a `screen` stream: decided as `peek` (the
    /// user, or an agent for itself and those below it); not seen; no
    /// resize. Events first, so a resize after this is not missed.
    pub(super) fn screen_target(
        &self,
        caller: &Caller,
        dir: Option<&str>,
        agent: &str,
    ) -> Result<crate::page::Terminal, ErrorBody> {
        let (id, size) = self.preview_target(caller, dir, agent)?;
        let events = Backend::events(&*self.backend).ok();
        // Told of resizes: the screen takes a new size at once (see
        // `page::screen::follow`).
        let stream = Backend::subscribe_resizes(&*self.backend, &id).map_err(failed)?;
        Ok(crate::page::Terminal {
            id,
            size,
            stream,
            events,
        })
    }

    /// `screen` on the IPC endpoint: frames written as the screen changes,
    /// until the client closes, the program ends or the daemon stops. A
    /// client that reads slowly holds back only its own stream; output
    /// meanwhile is folded into its next frame.
    pub(super) fn stream_screen(
        self: &Arc<Self>,
        conn: &Conn,
        reader: BufReader<Conn>,
        terminal: crate::page::Terminal,
    ) {
        let stop = Arc::new(AtomicBool::new(false));
        {
            let stop = Arc::clone(&stop);
            // The client sends nothing; its end of stream ends the stream.
            spawn("screen-eof", move || {
                let mut reader = reader;
                let mut sink = [0_u8; 256];
                while matches!(reader.read(&mut sink), Ok(read) if read > 0) {}
                stop.store(true, Ordering::SeqCst);
            });
        }
        let model = Mutex::new(ScreenModel::new(terminal.size.cols, terminal.size.rows));
        let host = PageHost(Arc::clone(self));
        let ended = crate::page::screen::follow(&host, terminal, &model, &stop, || {
            let frame = lock(&model).frame();
            match frame {
                Some(frame) => write_frame(conn, &frame).is_ok(),
                None => true,
            }
        });
        let _ = match ended {
            Ended::Exit => write_frame(conn, &ServerFrame::Exit { exit: None }),
            Ended::Failed(reason) => write_frame(conn, &ServerFrame::End { reason }),
            Ended::Stopped => Ok(()),
        };
    }
}

/// Writes a starter team file into `dir`, as `pondlet init` does; never
/// over one.
fn init(dir: &str) -> Result<Value, ErrorBody> {
    let dir_path = pondlet_core::paths::canonical(Path::new(dir))
        .map_err(|error| invalid(format!("{dir}: {error}")))?;
    let file = dir_path.join(pondlet_core::team_file_name());
    if file.exists() {
        return Err(
            ErrorBody::new(code::EXISTS, format!("{} already exists", file.display()))
                .hint("edit it, then start the team")
                .next(format!("{APP} up")),
        );
    }
    let name = pondlet_core::store::default_name(&dir_path.to_string_lossy());
    let name = name.replace(['\\', '"'], "");
    let text = crate::app::starter(&name);
    Team::parse(&text, &file, &dir_path)
        .map_err(|_| failed("the starter team file did not validate"))?;
    let mut created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
        .map_err(|error| failed(format!("{}: {error}", file.display())))?;
    std::io::Write::write_all(&mut created, text.as_bytes()).map_err(failed)?;
    Ok(json!({ "file": file, "written": true }))
}
