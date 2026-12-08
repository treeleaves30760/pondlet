//! *(step 6, mods)* Running mods: their actions, event hooks and panels,
//! each command a process of its own with a scoped credential.
//!
//! **Who runs them.** The daemon, so the credential never leaves it and a
//! panel's output reaches every viewer. Each command is an argument vector
//! (no shell), run in the mod's folder, in a job object (Windows) or a
//! process group (Unix) of its own: its children end with it, at its
//! timeout, when its mod is removed, and when the daemon stops (on Windows
//! even when the daemon is killed outright: the job closes with it).
//!
//! **The credential.** Minted per process, valid while it runs, carrying
//! exactly the manifest's permissions: a caller of a third kind
//! ([`pondlet_core::Scope::Mod`]), decided by the same rule as the user and
//! the agents ([`pondlet_core::may`]). Every request it makes is checked
//! against its permissions first ([`action_of`]), and every refusal is
//! written to the log like any other.
//!
//! **What it costs** (design 7). An action is one process per press. A
//! panel runs when it is first looked at and when asked, and an
//! `interval:N` one every N seconds (at least 5) while somebody looks at it
//! - never while nobody does. An event hook is one process per event, and
//! only for a mod whose events the user turned on: the dispatcher is a
//! subscriber to the event bus like any other, so the change is published
//! before it looks and never waits for it; each mod has a queue of at most
//! [`QUEUE_CAP`] events (repeats of an agent's state are coalesced, the rest
//! dropped and counted in the log) and runs them one at a time. With no mod
//! whose events are on there is no dispatcher at all: no subscription, no
//! wake, no look.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pondlet_core::bus::{Closer, Topic};
use pondlet_core::mail::MailStatus;
use pondlet_core::mods::{Context, EventKind, MAX_OUTPUT, Permission};
use pondlet_core::{APP, Action, AgentState, WorkspaceAim, env_var, now_ms, workspace_rule};
use pondlet_term::tree::ProcessTree;
use serde_json::{Value, json};

use super::{Caller, Daemon, ErrorBody, code, invalid, lock, spawn, state_key};
use crate::endpoint::Conn;
use crate::mods::store::{self, Installed};
use crate::mods::wire::{
    ActionView, ModListData, ModRunData, ModView, Outcome, PanelInfo, PanelView, RELOAD_WAIT,
    ReloadData,
};
use crate::protocol::{Request, ServerFrame};

/// The most events waiting for one mod in one workspace.
pub const QUEUE_CAP: usize = 16;

/// A panel stream's side of a watch: the panel, its watcher id, what it
/// is sent.
pub(super) type Watcher = (PanelKey, u64, Receiver<PanelView>);
/// How much of a failed command's stderr is kept for its one line.
const STDERR_TAIL: usize = 4096;

/// What one credential carries.
#[derive(Debug, Clone)]
struct Grant {
    mod_id: String,
    workspace: Option<String>,
    permissions: Vec<Permission>,
}

/// A command running now.
struct Live {
    mod_id: String,
    workspace: Option<String>,
    /// What it is (`event message.queued`), for a line that names it.
    what: String,
    tree: Mutex<Option<ProcessTree>>,
    cancelled: AtomicBool,
    pid: AtomicU32,
}

impl Live {
    fn kill(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(tree) = lock(&self.tree).as_ref() {
            let _ = tree.kill();
        }
    }
}

type PanelKey = (Option<String>, String, String);

/// *(step 12)* The size a panel runs at with nobody saying one: what a
/// program assumes with no terminal.
pub const PANEL_DEFAULT_SIZE: (u16, u16) = (80, 24);
/// *(step 12)* How long a watcher's new width must hold before the panel
/// runs again for it: a window being dragged costs one run, after it stops.
pub const PANEL_SETTLE: Duration = Duration::from_millis(800);

#[derive(Default)]
struct PanelRt {
    view: PanelView,
    watchers: HashMap<u64, Sender<PanelView>>,
    /// *(step 12)* The size each watcher shows the panel at.
    sizes: HashMap<u64, (u16, u16)>,
    ticking: bool,
    /// *(step 12)* A run for a new width waits until then (it moves while
    /// the width keeps changing); `settling`: a thread waits for it.
    settle_due: Option<Instant>,
    settling: bool,
}

impl PanelRt {
    /// The size the panel runs at: the most columns and the most rows any
    /// watcher shows it at; [`PANEL_DEFAULT_SIZE`] with none.
    fn size(&self) -> (u16, u16) {
        if self.sizes.is_empty() {
            return PANEL_DEFAULT_SIZE;
        }
        (
            self.sizes.values().map(|size| size.0).max().unwrap_or(80),
            self.sizes.values().map(|size| size.1).max().unwrap_or(24),
        )
    }

    fn unwatch(&mut self, id: u64) {
        self.watchers.remove(&id);
        self.sizes.remove(&id);
    }
}

/// A viewer's size as a panel takes it: a sane terminal's.
fn panel_size(cols: Option<u16>, rows: Option<u16>) -> (u16, u16) {
    (
        cols.unwrap_or(PANEL_DEFAULT_SIZE.0).clamp(10, 1000),
        rows.unwrap_or(PANEL_DEFAULT_SIZE.1).clamp(2, 500),
    )
}

struct Queued {
    kind: EventKind,
    /// Events with the same kind and key replace each other while they
    /// wait (an agent's state); an empty key never does.
    key: String,
    json: Value,
}

struct Queue {
    installed: Arc<Installed>,
    items: VecDeque<Queued>,
    working: bool,
    dropped: u64,
}

/// What the dispatcher last saw of a workspace.
#[derive(Default)]
struct Seen {
    states: HashMap<String, (AgentState, String)>,
    last_report: u64,
    mails: HashMap<u64, MailStatus>,
    run: Option<String>,
}

/// The daemon's mods.
#[derive(Default)]
pub(crate) struct Mods {
    /// The runnable mods of each workspace that is up.
    sets: Mutex<HashMap<String, Arc<Vec<Arc<Installed>>>>>,
    grants: Mutex<HashMap<String, Grant>>,
    /// Shared with a stop, which waits for what is in it to end.
    live: Arc<Mutex<HashMap<u64, Arc<Live>>>>,
    next: AtomicU64,
    panels: Mutex<HashMap<PanelKey, PanelRt>>,
    queues: Mutex<HashMap<(String, String), Queue>>,
    dispatcher: Mutex<Option<Closer>>,
    seen: Mutex<HashMap<String, Seen>>,
    pub processes: AtomicU64,
    pub dispatches: AtomicU64,
    pub dispatch_us: AtomicU64,
    pub events: AtomicU64,
    pub dropped: AtomicU64,
}

/// The scope rule's action for a request a mod makes. Exhaustive on
/// purpose: a request added later must be placed here before it builds.
/// `None`: anyone may (`ping`).
pub(super) fn action_of(request: &Request) -> Option<Action> {
    let read = |what: &str| {
        Some(Action::Read {
            what: what.to_owned(),
        })
    };
    let never = |what: &str| {
        Some(Action::Operate {
            what: what.to_owned(),
        })
    };
    match request {
        Request::Ping => None,
        Request::Info => read("reading the daemon's facts"),
        Request::Ls { .. } => read("listing the team"),
        Request::Status { agent: None, .. } => read("reading the workspace's status"),
        Request::Status {
            agent: Some(agent), ..
        } => Some(Action::ReadState {
            agent: agent.clone(),
        }),
        Request::Reports { agent: None, .. } | Request::Wait { .. } => read("reading reports"),
        Request::Reports {
            agent: Some(agent), ..
        } => Some(Action::ReadReports {
            agent: agent.clone(),
        }),
        Request::RunStatus { .. } | Request::RunLog { .. } => read("reading runs"),
        Request::BoardShow { .. } => read("reading the board"),
        Request::Subscribe { .. } => read("subscribing to changes"),
        Request::Peek { agent, .. } | Request::Preview { agent, .. } => Some(Action::Peek {
            agent: agent.clone(),
        }),
        Request::BoardWrite { .. } => Some(Action::WriteBoard),
        Request::Send { agent, .. } => Some(match agent.strip_prefix('#') {
            Some(channel) => Action::SendOn {
                channel: channel.to_owned(),
            },
            None => Action::Message {
                agent: agent.clone(),
            },
        }),
        Request::RunStart { .. } => Some(Action::Workflow {
            what: "starting a run".to_owned(),
        }),
        Request::RunStop { .. } => Some(Action::Workflow {
            what: "stopping a run".to_owned(),
        }),
        // *(wp23)* Needs `runs`; the handler then refuses every mod: only
        // the person and the top agent may.
        Request::RunLetThrough { .. } => Some(Action::Workflow {
            what: "letting a looped message through".to_owned(),
        }),
        Request::AgentAdd { .. } => Some(Action::Add {
            // The handler decides again against the real parent; here only
            // the permission matters, and it is checked first.
            parent: String::new(),
        }),
        Request::AgentRm { name, .. } => Some(Action::Remove {
            agent: name.clone(),
        }),
        Request::AgentStop { name, .. } => Some(Action::Stop {
            agent: name.clone(),
        }),
        Request::AgentStart { name, .. } => Some(Action::Start {
            agent: name.clone(),
        }),
        Request::Report { .. } | Request::Hook { .. } => Some(Action::Report),
        Request::Keep => never("keeping the daemon running"),
        Request::Stop => never("stopping the daemon"),
        Request::Up { .. } => never("starting the team"),
        Request::Down { .. } => never("stopping the team"),
        Request::SendRaw { .. } => never("typing raw input into a terminal"),
        Request::Attach { .. } => never("attaching to a terminal"),
        Request::FollowLog => never("following the daemon's log"),
        Request::ModList { .. } => never("listing the installed mods"),
        Request::ModRun { .. } => never("running a mod's action"),
        Request::ModPanel { .. } | Request::ModRefresh { .. } => never("running a mod's panel"),
        Request::ModReload => never("reloading the mods"),
        // *(step 7)* The page. Its server, its sign-in and its view of the
        // user's layouts are the user's: a mod may not serve it, stop it,
        // read who is signed in, or read or write layouts (design 6.6).
        Request::PageStart { .. } => never("serving the page"),
        Request::PageStatus => never("reading the page's state"),
        Request::PageStop => never("stopping the page"),
        Request::Layouts { .. } => never("reading the layouts"),
        Request::LayoutSave { .. } => never("saving a layout"),
        Request::LayoutsChanged => never("announcing a layout change"),
        // *(step 12)* The user's active layout and layouts folder.
        Request::LayoutApply { .. } => never("applying a layout"),
        Request::Init { .. } => never("writing a team file"),
        Request::Resize { .. } => never("resizing a terminal"),
        // The team file's workflows and channels: part of reading the team.
        Request::Team { .. } => read("reading the team file"),
        // A screen as rows is a screen: as `peek` and `preview`.
        Request::Screen { agent, .. } => Some(Action::Peek {
            agent: agent.clone(),
        }),
    }
}

/// A panel's description (title, kind, why it cannot run) taken into its
/// view; its output and run state are kept.
fn take_description(view: &mut PanelView, from: PanelView) {
    view.mod_id = from.mod_id;
    view.panel = from.panel;
    view.title = from.title;
    view.render = from.render;
    view.refresh = from.refresh;
    view.workspace = from.workspace;
    view.problem = from.problem;
}

/// What a request says about a workspace.
enum Aim<'a> {
    /// Not about one.
    Nothing,
    /// About one: the folder it names, if any.
    Dir(Option<&'a str>),
}

/// An exhaustive match, like [`action_of`]: a request added later must say
/// whether it is about a workspace before the daemon builds.
fn aim_of(request: &Request) -> Aim<'_> {
    match request {
        Request::Ping
        | Request::Info
        | Request::Keep
        | Request::Stop
        | Request::FollowLog
        | Request::Report { .. }
        | Request::Hook { .. }
        | Request::ModReload
        // *(step 7)* The page's server and the user's layouts folder are
        // the daemon's, not a workspace's.
        | Request::PageStart { .. }
        | Request::PageStatus
        | Request::PageStop
        | Request::LayoutSave { .. }
        | Request::LayoutsChanged => Aim::Nothing,
        // Every workspace's changes: about workspaces, naming none.
        Request::Subscribe { .. } => Aim::Dir(None),
        Request::Up { dir } | Request::Down { dir } | Request::Init { dir } => {
            Aim::Dir(Some(dir))
        }
        Request::Ls { dir, .. }
        | Request::Status { dir, .. }
        | Request::Send { dir, .. }
        | Request::SendRaw { dir, .. }
        | Request::BoardShow { dir }
        | Request::BoardWrite { dir, .. }
        | Request::Attach { dir, .. }
        | Request::Reports { dir, .. }
        | Request::Wait { dir, .. }
        | Request::Peek { dir, .. }
        | Request::AgentAdd { dir, .. }
        | Request::AgentStop { dir, .. }
        | Request::AgentStart { dir, .. }
        | Request::AgentRm { dir, .. }
        | Request::RunStart { dir, .. }
        | Request::RunStatus { dir, .. }
        | Request::RunStop { dir, .. }
        | Request::RunLetThrough { dir, .. }
        | Request::RunLog { dir, .. }
        | Request::Preview { dir, .. }
        | Request::ModList { dir }
        | Request::ModRun { dir, .. }
        | Request::ModPanel { dir, .. }
        | Request::ModRefresh { dir, .. }
        | Request::Layouts { dir }
        | Request::LayoutApply { dir, .. }
        | Request::Team { dir }
        | Request::Resize { dir, .. }
        | Request::Screen { dir, .. } => Aim::Dir(dir.as_deref()),
    }
}

/// The context's JSON, as `PONDLET_CONTEXT_JSON` carries it.
struct Ctx {
    workspace: Option<WsInfo>,
    json: Value,
}

#[derive(Clone)]
struct WsInfo {
    id: String,
    dir: PathBuf,
}

/// One command to run.
struct Job {
    installed: Arc<Installed>,
    what: String,
    argv: Vec<String>,
    timeout: Duration,
    workspace: Option<String>,
    context_json: String,
    event: Option<(String, String)>,
    /// *(step 12)* A panel's `COLUMNS` and `LINES`.
    size: Option<(u16, u16)>,
}

impl Daemon {
    // ------------------------------------------------------------ credentials

    /// The caller a mod's credential names, while its command runs.
    pub(super) fn mod_caller(&self, token: &str) -> Option<Caller> {
        lock(&self.mods.grants)
            .iter()
            .find(|(held, _)| crate::util::same_secret(held, token))
            .map(|(_, grant)| Caller::Mod {
                workspace: grant.workspace.clone(),
                mod_id: grant.mod_id.clone(),
                permissions: grant.permissions.clone(),
            })
    }

    /// Every request a mod makes: the workspace rule, then its permissions,
    /// before anything is looked up.
    pub(super) fn mod_gate(&self, caller: &Caller, request: &Request) -> Result<(), ErrorBody> {
        if !matches!(caller, Caller::Mod { .. }) {
            return Ok(());
        }
        // Which workspace first: nothing is looked up in a team the mod
        // does not run for.
        self.mod_workspace_gate(caller, request)?;
        match action_of(request) {
            None => Ok(()),
            // Adding below the default parent: the permission is all there
            // is to decide here; the handler decides the parent.
            Some(Action::Add { parent })
                if parent.is_empty()
                    && matches!(caller, Caller::Mod { permissions, .. } if permissions.contains(&Permission::Agents)) =>
            {
                Ok(())
            }
            Some(action) => self.check(caller, &action, None),
        }
    }

    /// *(step 6, mods)* The workspace rule (design 6.1): a mod's command
    /// names only the workspace it runs for; in the global context it names
    /// none. A folder that is no workspace (the mod's own folder, which the
    /// CLI sends by default) means its own.
    fn mod_workspace_gate(&self, caller: &Caller, request: &Request) -> Result<(), ErrorBody> {
        let Caller::Mod {
            workspace, mod_id, ..
        } = caller
        else {
            return Ok(());
        };
        let named = match aim_of(request) {
            Aim::Nothing => None,
            Aim::Dir(None) => Some(None),
            Aim::Dir(Some(dir)) => Some(
                self.store
                    .find_by_cwd(Path::new(dir))
                    .ok()
                    .flatten()
                    .map(|found| found.id),
            ),
        };
        let aim = match &named {
            None => WorkspaceAim::Nothing,
            Some(None) => WorkspaceAim::Own,
            Some(Some(id)) => WorkspaceAim::Named(id),
        };
        workspace_rule(mod_id, workspace.as_deref(), aim).map_err(|refusal| {
            let action = action_of(request).unwrap_or(Action::Read {
                what: "naming a workspace".to_owned(),
            });
            self.log_refusal(caller, &action, &refusal);
            super::refusal_error(&refusal)
        })
    }

    pub(super) fn mods_wakes(&self) -> (u64, u64, u64, u64, u64) {
        let mods = &self.mods;
        (
            mods.processes.load(Ordering::Relaxed),
            mods.dispatches.load(Ordering::Relaxed),
            mods.dispatch_us.load(Ordering::Relaxed),
            mods.events.load(Ordering::Relaxed),
            mods.dropped.load(Ordering::Relaxed),
        )
    }

    // --------------------------------------------------------------- the sets

    /// `up` of a workspace: its mods are read (manifests and lock, once per
    /// `up`, never per event; each command's files are checked again right
    /// before it starts, [`Self::run_job`]), and `workspace.opened` goes to
    /// those whose events are on.
    pub(super) fn mods_up(self: &Arc<Self>, workspace: &str, dir: &Path) {
        let set = self.load_set(workspace, dir);
        self.ensure_dispatcher();
        let info = WsInfo {
            id: workspace.to_owned(),
            dir: dir.to_owned(),
        };
        for installed in set.iter() {
            self.enqueue(
                &info,
                installed,
                Queued {
                    kind: EventKind::WorkspaceOpened,
                    key: String::new(),
                    json: json!({
                        "event": EventKind::WorkspaceOpened.as_str(),
                        "workspace": self.ws_json(workspace),
                        "at_ms": now_ms(),
                    }),
                },
            );
        }
    }

    fn load_set(self: &Arc<Self>, workspace: &str, dir: &Path) -> Arc<Vec<Arc<Installed>>> {
        let set: Vec<Arc<Installed>> = match store::installed(&self.config_dir, Some(dir)) {
            Ok(all) => all
                .into_iter()
                .filter(|installed| {
                    if let Some(problem) = &installed.problem {
                        self.log(&format!(
                            "{workspace}: mod {} is not run: {problem}",
                            installed.entry.id
                        ));
                        false
                    } else {
                        true
                    }
                })
                .map(Arc::new)
                .collect(),
            Err(problem) => {
                self.log(&format!("{workspace}: the mods' lock file: {problem}"));
                Vec::new()
            }
        };
        let set = Arc::new(set);
        let has_events = set.iter().any(|installed| events_on(installed));
        lock(&self.mods.sets).insert(workspace.to_owned(), Arc::clone(&set));
        if has_events {
            let seen = self.snapshot(workspace).unwrap_or_default();
            lock(&self.mods.seen).insert(workspace.to_owned(), seen);
        } else {
            lock(&self.mods.seen).remove(workspace);
        }
        set
    }

    /// `mod-reload`: the installed mods changed. Every workspace that is up
    /// reads them again; what runs of a mod that is gone or changed ends.
    pub(super) fn mod_reload(self: &Arc<Self>) -> ReloadData {
        let workspaces: Vec<(String, PathBuf)> = lock(&self.registry)
            .workspaces
            .iter()
            .map(|(id, ws)| (id.clone(), PathBuf::from(&ws.workspace.cwd)))
            .collect();
        let mut data = ReloadData::default();
        let mut keep: Vec<(Option<String>, String, String)> = Vec::new();
        // The sets are read again first; queued events of a mod that is
        // gone are dropped below, before anything of it is ended, so its
        // event worker finds nothing more to start once its command ends.
        // (A command about to start checks the lock file itself:
        // [`Self::run_job`].)
        for (id, dir) in &workspaces {
            let set = self.load_set(id, dir);
            data.mods += set.len();
            data.event_mods += set.iter().filter(|installed| events_on(installed)).count();
            for installed in set.iter() {
                keep.push((
                    Some(id.clone()),
                    installed.entry.id.clone(),
                    installed.entry.digest.clone(),
                ));
            }
        }
        let user = store::installed(&self.config_dir, None).unwrap_or_default();
        for installed in user.iter().filter(|installed| installed.problem.is_none()) {
            keep.push((
                None,
                installed.entry.id.clone(),
                installed.entry.digest.clone(),
            ));
        }
        // Queued events of a mod that is gone are dropped - first, so the
        // worker of one whose command is ended below starts no next one.
        lock(&self.mods.queues).retain(|(_, id), _| keep.iter().any(|(_, kept, _)| kept == id));
        // End what runs of a mod no longer installed (or no longer runnable).
        let ended: Vec<(u64, Arc<Live>)> = lock(&self.mods.live)
            .iter()
            .filter(|(_, live)| {
                !keep.iter().any(|(workspace, id, _)| {
                    *id == live.mod_id && (workspace.is_none() || *workspace == live.workspace)
                })
            })
            .map(|(run, live)| (*run, Arc::clone(live)))
            .collect();
        for (_, live) in &ended {
            live.kill();
            self.log(&format!(
                "mod {}: ended its command (pid {}): the mod is no longer installed or runnable",
                live.mod_id,
                live.pid.load(Ordering::SeqCst)
            ));
        }
        data.ended = ended.len();
        // Answer only once they have ended: `mod remove` deletes the mod's
        // folder next, and on Windows a process's working folder (the mod's
        // own) cannot be deleted while it lives. A run leaves the registry
        // when its command has been waited for (`run_job`).
        let deadline = Instant::now() + RELOAD_WAIT;
        while Instant::now() < deadline
            && ended
                .iter()
                .any(|(run, _)| lock(&self.mods.live).contains_key(run))
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        // What did not end within the bound is said, so `mod remove` can
        // name what holds the mod's folder.
        data.still_running = {
            let live = lock(&self.mods.live);
            ended
                .iter()
                .filter(|(run, _)| live.contains_key(run))
                .map(|(_, live)| {
                    format!(
                        "mod {}: its {} (pid {})",
                        live.mod_id,
                        live.what,
                        live.pid.load(Ordering::SeqCst)
                    )
                })
                .collect()
        };
        self.ensure_dispatcher();
        // What is on screen follows: the open panels, and (a `workspaces`
        // event) the mod lists screens show. One push per reload, no timer.
        self.panels_follow();
        self.publish(Topic::Workspaces);
        self.log(&format!(
            "mods reloaded: {} runnable in the workspaces that are up, {} with events on, {} command(s) ended",
            data.mods, data.event_mods, data.ended
        ));
        data
    }

    /// How many mod commands are still running (in the registry: started,
    /// or about to start), for a stop to wait on after it ended them.
    pub(super) fn mod_commands_left(&self) -> impl Fn() -> usize + Send + 'static {
        let live = Arc::clone(&self.mods.live);
        move || lock(&live).len()
    }

    /// Ends every mod's command (the daemon is stopping).
    pub(super) fn mods_shutdown(&self) {
        for live in lock(&self.mods.live).values() {
            live.kill();
        }
        if let Some(closer) = lock(&self.mods.dispatcher).take() {
            closer.close();
        }
    }

    // ------------------------------------------------------------- requests

    fn ws_of(&self, caller: &Caller, dir: Option<&str>) -> Option<WsInfo> {
        let id = match caller {
            Caller::Mod { workspace, .. } => workspace.clone(),
            _ => dir.and_then(|dir| self.resolve(&Caller::User, Some(dir)).ok()),
        }?;
        let registry = lock(&self.registry);
        let ws = registry.workspaces.get(&id)?;
        Some(WsInfo {
            id,
            dir: PathBuf::from(&ws.workspace.cwd),
        })
    }

    fn ws_json(&self, workspace: &str) -> Value {
        let registry = lock(&self.registry);
        match registry.workspaces.get(workspace) {
            Some(ws) => json!({
                "id": ws.workspace.id,
                "name": ws.workspace.name,
                "dir": ws.workspace.cwd,
            }),
            None => Value::Null,
        }
    }

    /// `mod-list`.
    pub(super) fn mod_list(
        &self,
        caller: &Caller,
        dir: Option<&str>,
    ) -> Result<ModListData, ErrorBody> {
        self.check(
            caller,
            &Action::Operate {
                what: "listing the installed mods".to_owned(),
            },
            None,
        )?;
        let dir = dir.map(PathBuf::from);
        let all = store::installed(&self.config_dir, dir.as_deref())
            .map_err(|problem| ErrorBody::new(code::IO, problem))?;
        Ok(ModListData {
            mods: all.iter().map(mod_view).collect(),
            // *(step 12)* One small file, read per `mod-list` (a screen asks
            // when it starts and after a reload), never per key.
            keys: store::keys(&self.config_dir)
                .0
                .into_iter()
                .map(|(key, target)| (key.to_string(), target))
                .collect(),
        })
    }

    /// `mod-run`: one press of an action. Answers when its command ended.
    pub(super) fn mod_run(
        self: &Arc<Self>,
        caller: &Caller,
        dir: Option<&str>,
        mod_id: &str,
        action: &str,
        agent: Option<&str>,
        run: Option<&str>,
    ) -> Result<ModRunData, ErrorBody> {
        self.check(
            caller,
            &Action::Operate {
                what: "running a mod's action".to_owned(),
            },
            None,
        )?;
        let ws = self.ws_of(caller, dir);
        if ws.is_none() && (agent.is_some() || run.is_some()) {
            return Err(ErrorBody::new(
                code::NOT_FOUND,
                "an agent or a run is of a workspace that is up, and none is here",
            )
            .next(format!("{APP} up")));
        }
        let installed = self.installed_for(ws.as_ref(), dir, mod_id)?;
        let manifest = installed
            .manifest
            .clone()
            .unwrap_or_else(unreachable_manifest);
        let Some(spec) = manifest.action(action).cloned() else {
            return Err(ErrorBody::new(
                code::NOT_FOUND,
                format!(
                    "mod '{mod_id}' has no action '{action}'; it has {}",
                    if manifest.actions.is_empty() {
                        "none".to_owned()
                    } else {
                        manifest
                            .actions
                            .iter()
                            .map(|a| a.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                ),
            )
            .next(format!("{APP} mod list")));
        };
        let run_id = match (&ws, run) {
            (Some(_), Some(run)) => Some(run.to_owned()),
            (Some(ws), None) if spec.contexts.contains(&Context::Run) => {
                self.run_status(&ws.id, None).ok().map(|view| view.id)
            }
            _ => None,
        };
        let Some(context) = crate::mods::cli::pick_context(
            &spec.contexts,
            ws.is_some(),
            agent.is_some(),
            run_id.is_some(),
        ) else {
            let wants = spec
                .contexts
                .iter()
                .map(|c| c.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(invalid(format!(
                "{mod_id}/{action} applies to: {wants}; this request has {}",
                match (&ws, agent) {
                    (None, _) => "no workspace that is up".to_owned(),
                    (Some(_), None) => "no agent".to_owned(),
                    (Some(_), Some(_)) => "no run".to_owned(),
                }
            ))
            .hint("an agent context needs --agent, a run context a run, a workspace context a team that is up"));
        };
        let ctx = self.context(context, ws.as_ref(), agent, run_id.as_deref())?;
        let mut json = ctx.json;
        json["mod"] = json!(mod_id);
        json["action"] = json!(action);
        let outcome = self.run_job(Job {
            installed: Arc::new(installed),
            what: format!("action {action}"),
            argv: spec.command.argv().to_vec(),
            timeout: Duration::from_secs(spec.timeout_s),
            workspace: ctx.workspace.as_ref().map(|ws| ws.id.clone()),
            context_json: json.to_string(),
            event: None,
            size: None,
        });
        Ok(ModRunData {
            mod_id: mod_id.to_owned(),
            action: action.to_owned(),
            context,
            outcome,
        })
    }

    /// The mod as it runs for this workspace (or the user's), checked
    /// against what was installed, files and all.
    fn installed_for(
        &self,
        ws: Option<&WsInfo>,
        dir: Option<&str>,
        mod_id: &str,
    ) -> Result<Installed, ErrorBody> {
        let dir = ws
            .map(|ws| ws.dir.clone())
            .or_else(|| dir.map(PathBuf::from));
        let found = store::find(&self.config_dir, dir.as_deref(), mod_id)
            .map_err(|problem| ErrorBody::new(code::IO, problem))?;
        let Some(installed) = found else {
            return Err(
                ErrorBody::new(code::NOT_FOUND, format!("no mod '{mod_id}' is installed"))
                    .hint("a mod runs once you installed it (for you, or for this workspace)")
                    .next(format!("{APP} mod list")),
            );
        };
        if let Some(problem) = &installed.problem {
            return Err(ErrorBody::new(
                code::UNSUPPORTED,
                format!("mod '{mod_id}' is not run: {problem}"),
            )
            .next(format!("{APP} mod list")));
        }
        Ok(installed)
    }

    fn context(
        &self,
        context: Context,
        ws: Option<&WsInfo>,
        agent: Option<&str>,
        run: Option<&str>,
    ) -> Result<Ctx, ErrorBody> {
        let ws = match context {
            Context::Global => None,
            _ => ws.cloned(),
        };
        let mut json = json!({
            "context": context.as_str(),
            "workspace": ws.as_ref().map_or(Value::Null, |ws| self.ws_json(&ws.id)),
            "agent": Value::Null,
            "run": Value::Null,
        });
        if let (Context::Agent, Some(ws), Some(agent)) = (context, &ws, agent) {
            let registry = lock(&self.registry);
            let found = registry
                .workspaces
                .get(&ws.id)
                .and_then(|w| w.agents.get(agent))
                .map(|rt| (rt.spec.parent.clone(), rt.run.is_some()));
            drop(registry);
            let Some((parent, running)) = found else {
                return Err(super::refusal_error(&pondlet_core::Refusal::UnknownAgent {
                    agent: agent.to_owned(),
                }));
            };
            let view = self
                .states
                .cell(&state_key(&ws.id, agent))
                .view_at(now_ms());
            json["agent"] = json!({
                "name": agent,
                "parent": parent,
                "running": running,
                "state": view.state,
                "message": view.message,
            });
        }
        if let (Context::Run, Some(ws), Some(run)) = (context, &ws, run) {
            let view = self.run_status(&ws.id, Some(run))?;
            json["run"] = json!({
                "id": view.id,
                "workflow": view.workflow,
                "state": view.state,
                "task": view.task,
            });
        }
        Ok(Ctx {
            workspace: ws,
            json,
        })
    }

    // --------------------------------------------------------------- panels

    /// `mod-panel`: the panel's latest output, and with `watch` a receiver
    /// for every change until it is dropped. *(step 12)* `size`: the
    /// columns and rows the watcher shows it at.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn mod_panel_open(
        self: &Arc<Self>,
        caller: &Caller,
        dir: Option<&str>,
        mod_id: &str,
        panel: &str,
        watch: bool,
        size: (Option<u16>, Option<u16>),
    ) -> Result<(PanelView, Option<Watcher>), ErrorBody> {
        self.check(
            caller,
            &Action::Operate {
                what: "running a mod's panel".to_owned(),
            },
            None,
        )?;
        let ws = self.ws_of(caller, dir);
        let key: PanelKey = (
            ws.as_ref().map(|ws| ws.id.clone()),
            mod_id.to_owned(),
            panel.to_owned(),
        );
        // What it is: read now (one small file), so the reply says the
        // panel's title and kind even before it ran.
        let view = self.describe_panel(ws.as_ref(), dir, &key);
        let mut panels = lock(&self.mods.panels);
        let rt = panels.entry(key.clone()).or_default();
        // The latest output stays across viewers; what it is comes from now.
        take_description(&mut rt.view, view);
        let current = rt.view.clone();
        if !watch {
            return Ok((current, None));
        }
        let id = self.mods.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = std::sync::mpsc::channel();
        rt.watchers.insert(id, sender);
        rt.sizes.insert(id, panel_size(size.0, size.1));
        // A panel whose mod is not (or no longer) runnable is still watched:
        // `mod-reload` tells the watcher when that changes.
        if current.problem.is_some() {
            return Ok((current, Some((key, id, receiver))));
        }
        drop(panels);
        self.panel_looked_at(&key);
        // A watcher wider than the panel last ran for: it runs again once
        // the width holds (a first run has just started with it).
        self.panel_size_changed(&key);
        Ok((current, Some((key, id, receiver))))
    }

    /// *(step 12)* A watcher shows the panel at a new size
    /// (`{"t":"resize"}` on its stream).
    pub(super) fn panel_resize(self: &Arc<Self>, key: &PanelKey, id: u64, cols: u16, rows: u16) {
        {
            let mut panels = lock(&self.mods.panels);
            let Some(rt) = panels.get_mut(key) else {
                return;
            };
            if !rt.watchers.contains_key(&id) {
                return;
            }
            rt.sizes.insert(id, panel_size(Some(cols), Some(rows)));
        }
        self.panel_size_changed(key);
    }

    /// *(step 12)* The watchers' widest width may have changed (one resized,
    /// came or went). When it is not the width the panel last ran at, the
    /// panel runs again - once, after the width has held for
    /// [`PANEL_SETTLE`], and never while a run goes (the end of that run
    /// looks again). Only the columns count: `LINES` alone changes no
    /// table, so a box made taller or shorter runs nothing. Nobody looking,
    /// a panel that cannot run or never ran (its first look runs it): no run.
    fn panel_size_changed(self: &Arc<Self>, key: &PanelKey) {
        let mut panels = lock(&self.mods.panels);
        let Some(rt) = panels.get_mut(key) else {
            return;
        };
        if rt.watchers.is_empty()
            || rt.view.problem.is_some()
            || rt.view.running
            || rt.view.last.is_none()
        {
            rt.settle_due = None;
            return;
        }
        if rt.view.cols == Some(rt.size().0) {
            rt.settle_due = None;
            return;
        }
        rt.settle_due = Some(Instant::now() + PANEL_SETTLE);
        if rt.settling {
            return;
        }
        rt.settling = true;
        drop(panels);
        let daemon = Arc::clone(self);
        let key = key.clone();
        spawn("mod-panel-settle", move || daemon.panel_settle(&key));
    }

    /// Waits until a new width has held, then runs the panel for it.
    fn panel_settle(self: &Arc<Self>, key: &PanelKey) {
        loop {
            let wait = {
                let mut panels = lock(&self.mods.panels);
                let Some(rt) = panels.get_mut(key) else {
                    return;
                };
                match rt.settle_due {
                    None => {
                        rt.settling = false;
                        return;
                    }
                    Some(due) => {
                        let now = Instant::now();
                        if now >= due {
                            rt.settle_due = None;
                            rt.settling = false;
                            let wanted = !rt.watchers.is_empty()
                                && rt.view.problem.is_none()
                                && !rt.view.running
                                && rt.view.cols != Some(rt.size().0);
                            drop(panels);
                            if wanted && !self.stopping.load(Ordering::SeqCst) {
                                self.panel_run(key);
                            }
                            return;
                        }
                        due - now
                    }
                }
            };
            std::thread::sleep(wait);
        }
    }

    /// A panel's title, kind and why it cannot run, from its mod as
    /// installed now.
    fn describe_panel(&self, ws: Option<&WsInfo>, dir: Option<&str>, key: &PanelKey) -> PanelView {
        let (_, mod_id, panel) = key;
        let mut view = PanelView {
            mod_id: mod_id.clone(),
            panel: panel.clone(),
            title: panel.clone(),
            workspace: key.0.clone(),
            ..PanelView::default()
        };
        match self.installed_for(ws, dir, mod_id) {
            Ok(installed) => match installed.manifest.as_ref().and_then(|m| m.panel(panel)) {
                Some(spec) => {
                    view.title = spec.title.clone();
                    view.render = spec.render;
                    view.refresh = spec.refresh.word();
                }
                None => view.problem = Some(format!("mod '{mod_id}' has no panel '{panel}'")),
            },
            Err(error) => view.problem = Some(error.message),
        }
        view
    }

    /// A watched panel that can run: it runs now if it never ran or its
    /// output is older than its interval, and its interval's clock starts.
    fn panel_looked_at(self: &Arc<Self>, key: &PanelKey) {
        let mut panels = lock(&self.mods.panels);
        let Some(rt) = panels.get_mut(key) else {
            return;
        };
        if rt.watchers.is_empty() || rt.view.problem.is_some() {
            return;
        }
        let current = rt.view.clone();
        let interval = pondlet_core::mods::Refresh::parse(&current.refresh)
            .ok()
            .and_then(|refresh| match refresh {
                pondlet_core::mods::Refresh::Interval(seconds) => Some(seconds),
                pondlet_core::mods::Refresh::Manual => None,
            });
        // Looked at for the first time, or its output is older than its
        // interval: it runs now.
        let stale = match (current.ran_at_ms, interval) {
            (None, _) => true,
            (Some(at), Some(seconds)) => now_ms().saturating_sub(at) >= seconds * 1000,
            (Some(_), None) => false,
        };
        let start_ticker = interval.is_some() && !rt.ticking;
        if start_ticker {
            rt.ticking = true;
        }
        drop(panels);
        if stale && !current.running {
            self.panel_run(key);
        }
        if let (true, Some(seconds)) = (start_ticker, interval) {
            let daemon = Arc::clone(self);
            let key = key.clone();
            spawn("mod-panel-tick", move || daemon.panel_ticker(&key, seconds));
        }
    }

    /// After `mod-reload`: every panel anyone holds is described again from
    /// the mods as installed now; a change goes to its watchers, and a
    /// watched panel that became runnable runs.
    fn panels_follow(self: &Arc<Self>) {
        let keys: Vec<PanelKey> = lock(&self.mods.panels).keys().cloned().collect();
        for key in keys {
            let ws = key.0.as_ref().and_then(|id| {
                let registry = lock(&self.registry);
                registry.workspaces.get(id).map(|ws| WsInfo {
                    id: id.clone(),
                    dir: PathBuf::from(&ws.workspace.cwd),
                })
            });
            if key.0.is_some() && ws.is_none() {
                continue;
            }
            let view = self.describe_panel(ws.as_ref(), None, &key);
            let became_runnable = {
                let mut panels = lock(&self.mods.panels);
                let Some(rt) = panels.get_mut(&key) else {
                    continue;
                };
                let was = rt.view.clone();
                take_description(&mut rt.view, view);
                if rt.view != was {
                    Self::broadcast(rt);
                }
                was.problem.is_some() && rt.view.problem.is_none()
            };
            if became_runnable {
                self.panel_looked_at(&key);
            }
        }
    }

    /// An `interval:N` panel's clock: runs only while somebody looks.
    fn panel_ticker(self: &Arc<Self>, key: &PanelKey, seconds: u64) {
        loop {
            std::thread::sleep(Duration::from_secs(seconds));
            if self.stopping.load(Ordering::SeqCst) {
                return;
            }
            {
                let mut panels = lock(&self.mods.panels);
                let Some(rt) = panels.get_mut(key) else {
                    return;
                };
                // Nobody looks, or its mod is gone: the clock stops (a
                // reload that makes it runnable again starts it anew).
                if rt.watchers.is_empty() || rt.view.problem.is_some() {
                    rt.ticking = false;
                    return;
                }
                if rt.view.running {
                    continue;
                }
            }
            self.panel_run(key);
        }
    }

    /// Streams a panel's changes to one viewer until it closes.
    pub(super) fn stream_panel(
        self: &Arc<Self>,
        conn: &Conn,
        reader: std::io::BufReader<Conn>,
        watcher: Watcher,
    ) {
        let (key, id, receiver) = watcher;
        let daemon = Arc::clone(self);
        let closing = key.clone();
        // The viewer sends only its new size (`resize`); its end of stream
        // ends the watch.
        spawn("mod-panel-eof", move || {
            let mut reader = reader;
            loop {
                match crate::client::read_frame::<crate::protocol::ClientFrame, _>(&mut reader) {
                    Ok(Some(crate::protocol::ClientFrame::Resize { cols, rows })) => {
                        daemon.panel_resize(&closing, id, cols, rows);
                    }
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => break,
                }
            }
            daemon.panel_unwatch(&closing, id);
        });
        while let Ok(view) = receiver.recv() {
            if crate::client::write_frame(conn, &ServerFrame::Panel { panel: view }).is_err() {
                break;
            }
        }
        self.panel_unwatch(&key, id);
    }

    /// *(merge)* Ends one watch of a panel (the page cancelled its stream):
    /// its sender goes, so the watcher's receiver ends too. *(step 12)* The
    /// widest width left may be another: the panel follows it.
    pub(super) fn panel_unwatch(self: &Arc<Self>, key: &PanelKey, id: u64) {
        let was = match lock(&self.mods.panels).get_mut(key) {
            Some(rt) if rt.watchers.contains_key(&id) => {
                rt.unwatch(id);
                true
            }
            _ => false,
        };
        if was {
            self.panel_size_changed(key);
        }
    }

    /// `mod-refresh`.
    pub(super) fn mod_refresh(
        self: &Arc<Self>,
        caller: &Caller,
        dir: Option<&str>,
        mod_id: &str,
        panel: &str,
    ) -> Result<PanelView, ErrorBody> {
        self.check(
            caller,
            &Action::Operate {
                what: "running a mod's panel".to_owned(),
            },
            None,
        )?;
        let ws = self.ws_of(caller, dir);
        let installed = self.installed_for(ws.as_ref(), dir, mod_id)?;
        if installed
            .manifest
            .as_ref()
            .and_then(|m| m.panel(panel))
            .is_none()
        {
            return Err(ErrorBody::new(
                code::NOT_FOUND,
                format!("mod '{mod_id}' has no panel '{panel}'"),
            ));
        }
        let key: PanelKey = (ws.map(|ws| ws.id), mod_id.to_owned(), panel.to_owned());
        lock(&self.mods.panels).entry(key.clone()).or_default();
        self.panel_run(&key);
        Ok(lock(&self.mods.panels)
            .get(&key)
            .map(|rt| rt.view.clone())
            .unwrap_or_default())
    }

    fn broadcast(rt: &mut PanelRt) {
        let view = rt.view.clone();
        rt.watchers
            .retain(|_, sender| sender.send(view.clone()).is_ok());
    }

    /// Starts one run of a panel unless one is going. *(step 12)* It runs
    /// at the watchers' size as it is now.
    fn panel_run(self: &Arc<Self>, key: &PanelKey) {
        let size = {
            let mut panels = lock(&self.mods.panels);
            let Some(rt) = panels.get_mut(key) else {
                return;
            };
            if rt.view.running {
                return;
            }
            rt.view.running = true;
            // A run for a new width that was waiting is this one.
            rt.settle_due = None;
            Self::broadcast(rt);
            rt.size()
        };
        let daemon = Arc::clone(self);
        let key = key.clone();
        spawn("mod-panel", move || {
            let (outcome, problem) = daemon.panel_once(&key, size);
            // `ansi` output as styled rows, made once here for every viewer
            // (design 6.6: the page draws them), outside the lock.
            let runs = outcome.as_ref().and_then(|(outcome, render)| {
                (*render == pondlet_core::mods::Render::Ansi)
                    .then(|| crate::page::screen::output_rows(&outcome.output, size.0))
            });
            {
                let mut panels = lock(&daemon.mods.panels);
                if let Some(rt) = panels.get_mut(&key) {
                    rt.view.running = false;
                    rt.view.problem = problem;
                    if let Some((outcome, _)) = outcome {
                        rt.view.last = Some(outcome);
                        rt.view.ran_at_ms = Some(now_ms());
                        rt.view.cols = Some(size.0);
                        rt.view.rows = Some(size.1);
                        rt.view.runs = runs;
                    }
                    Self::broadcast(rt);
                }
            }
            // The width changed while it ran: once more, when it holds.
            daemon.panel_size_changed(&key);
        });
    }

    fn panel_once(
        self: &Arc<Self>,
        key: &PanelKey,
        size: (u16, u16),
    ) -> (
        Option<(Outcome, pondlet_core::mods::Render)>,
        Option<String>,
    ) {
        let (workspace, mod_id, panel) = key;
        let ws = workspace.as_ref().and_then(|id| {
            let registry = lock(&self.registry);
            registry.workspaces.get(id).map(|w| WsInfo {
                id: id.clone(),
                dir: PathBuf::from(&w.workspace.cwd),
            })
        });
        let installed = match self.installed_for(ws.as_ref(), None, mod_id) {
            Ok(installed) => installed,
            Err(error) => return (None, Some(error.message)),
        };
        let Some(spec) = installed
            .manifest
            .as_ref()
            .and_then(|m| m.panel(panel))
            .cloned()
        else {
            return (None, Some(format!("mod '{mod_id}' has no panel '{panel}'")));
        };
        let context = if ws.is_some() {
            Context::Workspace
        } else {
            Context::Global
        };
        let mut json = match self.context(context, ws.as_ref(), None, None) {
            Ok(ctx) => ctx.json,
            Err(error) => return (None, Some(error.message)),
        };
        json["mod"] = json!(mod_id);
        json["panel"] = json!(panel);
        let outcome = self.run_job(Job {
            installed: Arc::new(installed),
            what: format!("panel {panel}"),
            argv: spec.command.argv().to_vec(),
            timeout: Duration::from_secs(spec.timeout_s),
            workspace: ws.map(|ws| ws.id),
            context_json: json.to_string(),
            event: None,
            size: Some(size),
        });
        (Some((outcome, spec.render)), None)
    }

    // --------------------------------------------------------------- events

    /// Starts or ends the dispatcher: it exists exactly while some
    /// workspace that is up has a mod with its events on.
    fn ensure_dispatcher(self: &Arc<Self>) {
        let wanted = lock(&self.mods.sets)
            .values()
            .any(|set| set.iter().any(|installed| events_on(installed)));
        let mut dispatcher = lock(&self.mods.dispatcher);
        match (wanted, dispatcher.is_some()) {
            (true, false) => {
                let subscription = self.bus.subscribe();
                *dispatcher = Some(subscription.closer());
                let weak = Arc::downgrade(self);
                spawn("mod-events", move || {
                    loop {
                        let _ = subscription.wait(Duration::from_secs(3600));
                        if subscription.is_closed() {
                            return;
                        }
                        let Some(daemon) = weak.upgrade() else { return };
                        if daemon.stopping.load(Ordering::SeqCst) {
                            return;
                        }
                        daemon.dispatch();
                    }
                });
                self.log("mod events: the dispatcher started (a mod has its events on)");
            }
            (false, true) => {
                if let Some(closer) = dispatcher.take() {
                    closer.close();
                }
                self.log("mod events: the dispatcher ended (no mod has its events on)");
            }
            _ => {}
        }
    }

    /// What a workspace looks like now, as events are derived from it.
    fn snapshot(&self, workspace: &str) -> Option<Seen> {
        let registry = lock(&self.registry);
        let ws = registry.workspaces.get(workspace)?;
        let now = now_ms();
        let states = ws
            .agents
            .keys()
            .map(|name| {
                let view = self.states.cell(&state_key(workspace, name)).view_at(now);
                (name.clone(), (view.state, view.source.as_str().to_owned()))
            })
            .collect();
        Some(Seen {
            states,
            last_report: ws.mail.reports().last().map_or(0, |report| report.id),
            mails: ws
                .mail
                .all_mail()
                .map(|mail| (mail.id, mail.status))
                .collect(),
            run: ws.run.as_ref().map(|run| run.id.clone()),
        })
    }

    /// One look after a change: compares each workspace with what was seen
    /// and queues the events for the mods that listen.
    fn dispatch(self: &Arc<Self>) {
        let started = Instant::now();
        self.mods.dispatches.fetch_add(1, Ordering::Relaxed);
        let sets: Vec<(String, Arc<Vec<Arc<Installed>>>)> = lock(&self.mods.sets)
            .iter()
            .filter(|(_, set)| set.iter().any(|installed| events_on(installed)))
            .map(|(id, set)| (id.clone(), Arc::clone(set)))
            .collect();
        for (workspace, set) in sets {
            let Some(now) = self.snapshot(&workspace) else {
                continue;
            };
            let found = {
                let mut seen = lock(&self.mods.seen);
                let before = seen.remove(&workspace).unwrap_or_default();
                let found = self.derive(&workspace, &before, &now);
                seen.insert(workspace.clone(), now);
                found
            };
            if found.is_empty() {
                continue;
            }
            let info = {
                let registry = lock(&self.registry);
                registry.workspaces.get(&workspace).map(|ws| WsInfo {
                    id: workspace.clone(),
                    dir: PathBuf::from(&ws.workspace.cwd),
                })
            };
            let Some(info) = info else { continue };
            for queued in found {
                for installed in set.iter().filter(|installed| events_on(installed)) {
                    let listens = installed
                        .manifest
                        .as_ref()
                        .is_some_and(|m| m.events.iter().any(|hook| hook.on == queued.kind));
                    if listens {
                        self.enqueue(
                            &info,
                            installed,
                            Queued {
                                kind: queued.kind,
                                key: queued.key.clone(),
                                json: queued.json.clone(),
                            },
                        );
                    }
                }
            }
        }
        let took = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.mods.dispatch_us.fetch_add(took, Ordering::Relaxed);
    }

    fn derive(&self, workspace: &str, before: &Seen, now: &Seen) -> Vec<Queued> {
        let ws_json = self.ws_json(workspace);
        let at = now_ms();
        let mut out = Vec::new();
        let event = |kind: EventKind, key: String, mut body: Value| {
            body["event"] = json!(kind.as_str());
            body["workspace"] = ws_json.clone();
            body["at_ms"] = json!(at);
            Queued {
                kind,
                key,
                json: body,
            }
        };
        for (agent, (state, source)) in &now.states {
            let previous = before.states.get(agent);
            if previous.map(|(state, _)| state) == Some(state) {
                continue;
            }
            let body = json!({
                "agent": agent,
                "state": state,
                "previous": previous.map(|(state, _)| *state),
                "source": source,
            });
            out.push(event(
                EventKind::AgentStateChanged,
                agent.clone(),
                body.clone(),
            ));
            if *state == AgentState::Blocked {
                out.push(event(EventKind::AgentBlocked, agent.clone(), body));
            }
        }
        if now.last_report > before.last_report {
            let registry = lock(&self.registry);
            if let Some(ws) = registry.workspaces.get(workspace) {
                for report in ws
                    .mail
                    .reports()
                    .iter()
                    .filter(|r| r.id > before.last_report)
                {
                    let (text, truncated) = cut(&report.text, 8 * 1024);
                    out.push(event(
                        EventKind::AgentReported,
                        String::new(),
                        json!({
                            "agent": report.from,
                            "to": report.to,
                            "report": report.id,
                            "text": text,
                            "truncated": truncated,
                            "blocked": report.blocked,
                        }),
                    ));
                }
            }
        }
        let mut mails: Vec<(&u64, &MailStatus)> = now.mails.iter().collect();
        mails.sort_by_key(|(id, _)| **id);
        for (id, status) in mails {
            let previous = before.mails.get(id);
            if previous == Some(status) {
                continue;
            }
            let kind = match status {
                MailStatus::Undelivered if previous.is_none() => EventKind::MessageQueued,
                MailStatus::Delivered => EventKind::MessageDelivered,
                _ => continue,
            };
            let registry = lock(&self.registry);
            let Some(mail) = registry
                .workspaces
                .get(workspace)
                .and_then(|ws| ws.mail.get(*id))
            else {
                continue;
            };
            out.push(event(
                kind,
                String::new(),
                json!({
                    "message": id,
                    "to": mail.to,
                    "from": mail.from,
                    "via": mail.via,
                    "status": mail.status.as_str(),
                    // The daemon's briefing (design 6.2) is a message like
                    // any other; this lets a "new mail" mod skip it.
                    "briefing": mail.via == pondlet_core::mail::Via::Briefing,
                }),
            ));
        }
        if now.run != before.run {
            if let Some(old) = &before.run {
                let view = self.run_status(workspace, Some(old)).ok();
                out.push(event(
                    EventKind::RunFinished,
                    String::new(),
                    json!({
                        "run": old,
                        "state": view.as_ref().map(|v| v.state.clone()),
                        "reason": view.as_ref().and_then(|v| v.reason.clone()),
                        "workflow": view.as_ref().map(|v| v.workflow.clone()),
                    }),
                ));
            }
            if let Some(new) = &now.run {
                let view = self.run_status(workspace, Some(new)).ok();
                out.push(event(
                    EventKind::RunStarted,
                    String::new(),
                    json!({
                        "run": new,
                        "workflow": view.as_ref().map(|v| v.workflow.clone()),
                        "task": view.as_ref().map(|v| v.task.clone()),
                    }),
                ));
            }
        }
        out
    }

    /// Queues an event for one mod, never blocking: a repeat of the same
    /// agent's state replaces the one waiting, and beyond [`QUEUE_CAP`] an
    /// event is dropped and counted.
    fn enqueue(self: &Arc<Self>, ws: &WsInfo, installed: &Arc<Installed>, item: Queued) {
        if !events_on(installed)
            || !installed
                .manifest
                .as_ref()
                .is_some_and(|m| m.events.iter().any(|hook| hook.on == item.kind))
        {
            return;
        }
        let key = (ws.id.clone(), installed.entry.id.clone());
        let mut queues = lock(&self.mods.queues);
        let queue = queues.entry(key.clone()).or_insert_with(|| Queue {
            installed: Arc::clone(installed),
            items: VecDeque::new(),
            working: false,
            dropped: 0,
        });
        queue.installed = Arc::clone(installed);
        self.mods.events.fetch_add(1, Ordering::Relaxed);
        if let Some(waiting) = (!item.key.is_empty())
            .then(|| {
                queue
                    .items
                    .iter_mut()
                    .find(|waiting| waiting.kind == item.kind && waiting.key == item.key)
            })
            .flatten()
        {
            *waiting = item;
        } else if queue.items.len() >= QUEUE_CAP {
            queue.dropped += 1;
            self.mods.dropped.fetch_add(1, Ordering::Relaxed);
        } else {
            queue.items.push_back(item);
        }
        if !queue.working {
            queue.working = true;
            let daemon = Arc::clone(self);
            let ws = ws.clone();
            spawn("mod-event", move || daemon.event_worker(&key, &ws));
        }
    }

    /// Runs one mod's queued events, one at a time, until none wait.
    fn event_worker(self: &Arc<Self>, key: &(String, String), ws: &WsInfo) {
        loop {
            let (item, installed) = {
                let mut queues = lock(&self.mods.queues);
                let Some(queue) = queues.get_mut(key) else {
                    return;
                };
                match queue.items.pop_front() {
                    Some(item) => (item, Arc::clone(&queue.installed)),
                    None => {
                        queue.working = false;
                        let dropped = std::mem::take(&mut queue.dropped);
                        drop(queues);
                        if dropped > 0 {
                            self.log(&format!(
                                "{}: mod {}: dropped {dropped} event(s): it is slower than the events (at most {QUEUE_CAP} wait)",
                                ws.id, key.1
                            ));
                        }
                        return;
                    }
                }
            };
            if self.stopping.load(Ordering::SeqCst) {
                return;
            }
            let Some(manifest) = installed.manifest.as_ref() else {
                continue;
            };
            let agent = item
                .json
                .get("agent")
                .and_then(Value::as_str)
                .map(str::to_owned);
            for hook in manifest.events.iter().filter(|hook| hook.on == item.kind) {
                let context = if agent.is_some() {
                    Context::Agent
                } else {
                    Context::Workspace
                };
                let mut json = match self.context(context, Some(ws), agent.as_deref(), None) {
                    Ok(ctx) => ctx.json,
                    Err(_) => match self.context(Context::Workspace, Some(ws), None, None) {
                        Ok(ctx) => ctx.json,
                        Err(_) => Value::Null,
                    },
                };
                json["mod"] = json!(installed.entry.id);
                json["event"] = json!(item.kind.as_str());
                // An event hands a mod what an agent or the user wrote only
                // when it holds `read`; without it, the event's kind, who
                // and when (design 6.5).
                let reads = installed.entry.permissions.contains(&Permission::Read);
                let payload = if reads {
                    item.json.clone()
                } else {
                    without_text(&item.json)
                };
                if !reads && let Some(agent) = json.get_mut("agent").and_then(Value::as_object_mut)
                {
                    agent.remove("message");
                }
                let outcome = self.run_job(Job {
                    installed: Arc::clone(&installed),
                    what: format!("event {}", item.kind.as_str()),
                    argv: hook.command.argv().to_vec(),
                    timeout: Duration::from_secs(hook.timeout_s),
                    workspace: Some(ws.id.clone()),
                    context_json: json.to_string(),
                    event: Some((item.kind.as_str().to_owned(), payload.to_string())),
                    size: None,
                });
                if outcome.result != "ok" {
                    self.log(&format!(
                        "{}: mod {}: event {} {}: {}",
                        ws.id,
                        installed.entry.id,
                        item.kind.as_str(),
                        outcome.result,
                        outcome.error.unwrap_or_default()
                    ));
                }
            }
        }
    }

    // -------------------------------------------------------------- running

    /// Runs one command of a mod to its end: a credential of its own, its
    /// environment, its whole process tree ended afterwards.
    fn run_job(&self, job: Job) -> Outcome {
        let started = Instant::now();
        let failed = |error: String| Outcome {
            result: "failed".to_owned(),
            error: Some(error),
            took_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            ..Outcome::default()
        };
        let installed = &job.installed;
        let entry = &installed.entry;
        let Some(program) = job.argv.first() else {
            return failed("the command is empty".to_owned());
        };
        // A program named by a path is the mod's own file.
        let program_path = Path::new(program);
        let program = if !program_path.is_absolute() && program.contains(['/', '\\']) {
            installed.root.join(program_path)
        } else {
            PathBuf::from(program)
        };
        // The files, as they are now, are the ones installed: checked right
        // before every start - an event's as much as an action's or a
        // panel's - so a hook edited while the team is up is not run. File
        // reads in the daemon, no process; an unchanged mod costs a walk of
        // its folder, not a read of its files (`store::verify_files`).
        if let Some(problem) = store::files_problem(&self.config_dir, entry, &installed.root) {
            return failed(format!("not run: {problem}"));
        }
        let config = store::config_dir_of(&self.config_dir, entry);
        let state = store::state_dir_of(&self.config_dir, entry);
        for dir in [&config, &state] {
            if let Err(error) = std::fs::create_dir_all(dir) {
                return failed(format!("cannot create {}: {error}", dir.display()));
            }
        }
        let token = match crate::util::random_token() {
            Ok(token) => token,
            Err(error) => return failed(format!("no credential: {error}")),
        };
        lock(&self.mods.grants).insert(
            token.clone(),
            Grant {
                mod_id: entry.id.clone(),
                workspace: job.workspace.clone(),
                permissions: entry.permissions.clone(),
            },
        );
        let id = self.mods.next.fetch_add(1, Ordering::Relaxed);
        let live = Arc::new(Live {
            mod_id: entry.id.clone(),
            workspace: job.workspace.clone(),
            what: job.what.clone(),
            tree: Mutex::new(None),
            cancelled: AtomicBool::new(false),
            pid: AtomicU32::new(0),
        });
        {
            // Still installed as it was, checked under the same lock
            // `mod-reload` looks at what runs with: a command whose check
            // came before `mod remove` changed the lock file is in the
            // registry when the reload after it looks (and is ended there);
            // one whose check came after starts nothing. Without this an
            // event worker could start the next queued event of a mod being
            // removed while its folder is deleted.
            let mut running = lock(&self.mods.live);
            // The same for a stop: `stopping` is set before `mods_shutdown`
            // ends what is in this registry under this lock, so a command
            // that gets here after that sweep starts nothing. Without this a
            // start that passed its caller's look at `stopping` just before
            // the stop was never ended, and on Unix (nothing closes a
            // process group with the daemon) it outlived the daemon.
            if self.stopping.load(Ordering::SeqCst) {
                drop(running);
                lock(&self.mods.grants).remove(&token);
                return Outcome {
                    result: "cancelled".to_owned(),
                    error: Some("not started: the daemon is stopping".to_owned()),
                    took_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    ..Outcome::default()
                };
            }
            if !still_installed(&self.config_dir, entry) {
                drop(running);
                lock(&self.mods.grants).remove(&token);
                return Outcome {
                    result: "cancelled".to_owned(),
                    error: Some("not started: the mod was removed or changed meanwhile".to_owned()),
                    took_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    ..Outcome::default()
                };
            }
            running.insert(id, Arc::clone(&live));
        }
        let outcome = self.spawn_and_wait(&job, &program, &token, &config, &state, &live, started);
        lock(&self.mods.grants).remove(&token);
        lock(&self.mods.live).remove(&id);
        self.log(&format!(
            "{}mod {}: {} {} in {} ms{}",
            job.workspace
                .as_ref()
                .map(|ws| format!("{ws}: "))
                .unwrap_or_default(),
            entry.id,
            job.what,
            outcome.result,
            outcome.took_ms,
            outcome
                .error
                .as_ref()
                .map(|error| format!(": {error}"))
                .unwrap_or_default()
        ));
        outcome
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_and_wait(
        &self,
        job: &Job,
        program: &Path,
        token: &str,
        config: &Path,
        state: &Path,
        live: &Arc<Live>,
        started: Instant,
    ) -> Outcome {
        let took = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let installed = &job.installed;
        let mut command = std::process::Command::new(program);
        // Exactly the documented environment of ours: nothing of the
        // daemon's own `PONDLET_*` (whoever started it) leaks through.
        let prefix = env_var("");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with(&prefix) {
                command.env_remove(key);
            }
        }
        command
            .args(&job.argv[1..])
            .current_dir(&installed.root)
            .env(env_var("TOKEN"), token)
            .env(env_var("SOCKET"), &self.endpoint.display)
            .env(env_var("CONFIG_DIR"), &self.config_dir)
            .env(
                env_var("BIN"),
                std::env::current_exe().unwrap_or_else(|_| PathBuf::from(APP)),
            )
            .env(env_var("MOD_ID"), &installed.entry.id)
            .env(env_var("MOD_ROOT"), &installed.root)
            .env(env_var("MOD_CONFIG_DIR"), config)
            .env(env_var("MOD_STATE_DIR"), state)
            .env(env_var("CONTEXT_JSON"), &job.context_json)
            .env_remove(env_var("EVENT"))
            .env_remove(env_var("EVENT_JSON"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if let Some((name, json)) = &job.event {
            command
                .env(env_var("EVENT"), name)
                .env(env_var("EVENT_JSON"), json);
        }
        // *(step 12)* A panel's command has no terminal; what a table
        // printer asks (`COLUMNS`, `LINES`) says how wide its viewers are.
        if let Some((cols, rows)) = job.size {
            command
                .env("COLUMNS", cols.to_string())
                .env("LINES", rows.to_string());
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console window for a program started by a detached daemon.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Its own process group, so the whole tree can be ended.
            command.process_group(0);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                return Outcome {
                    result: "failed".to_owned(),
                    error: Some(format!("cannot start {}: {error}", program.display())),
                    took_ms: took(),
                    ..Outcome::default()
                };
            }
        };
        self.mods.processes.fetch_add(1, Ordering::Relaxed);
        let pid = child.id();
        live.pid.store(pid, Ordering::SeqCst);
        self.pause_before_job_for_test(&format!("mod {}: its command", installed.entry.id), pid);
        match ProcessTree::adopt(pid) {
            Ok(tree) => *lock(&live.tree) = Some(tree),
            Err(error) => self.log(&format!(
                "mod {}: its command (pid {pid}) could not be put in a job of its own: {error}",
                installed.entry.id
            )),
        }
        if live.cancelled.load(Ordering::SeqCst) {
            live.kill();
        }
        let output = Arc::new(Mutex::new((Vec::<u8>::new(), false)));
        let stdout = child.stdout.take();
        let reader = {
            let output = Arc::clone(&output);
            spawn_joinable(move || {
                if let Some(mut stdout) = stdout {
                    let mut buffer = [0_u8; 16 * 1024];
                    while let Ok(read) = stdout.read(&mut buffer) {
                        if read == 0 {
                            break;
                        }
                        let mut kept = lock(&output);
                        let room = MAX_OUTPUT.saturating_sub(kept.0.len());
                        kept.0.extend_from_slice(&buffer[..read.min(room)]);
                        kept.1 |= read > room;
                    }
                }
            })
        };
        let errors = Arc::new(Mutex::new(Vec::<u8>::new()));
        let stderr = child.stderr.take();
        let error_reader = {
            let errors = Arc::clone(&errors);
            spawn_joinable(move || {
                if let Some(mut stderr) = stderr {
                    let mut buffer = [0_u8; 4096];
                    while let Ok(read) = stderr.read(&mut buffer) {
                        if read == 0 {
                            break;
                        }
                        let mut tail = lock(&errors);
                        tail.extend_from_slice(&buffer[..read]);
                        let excess = tail.len().saturating_sub(STDERR_TAIL);
                        tail.drain(..excess);
                    }
                }
            })
        };
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = done_tx.send(child.wait());
        });
        let (status, timed_out) = match done_rx.recv_timeout(job.timeout) {
            Ok(status) => (status.ok(), false),
            Err(_) => {
                live.kill();
                (done_rx.recv().ok().and_then(Result::ok), true)
            }
        };
        // Whatever it left running goes with it.
        if let Some(tree) = lock(&live.tree).take() {
            let _ = tree.kill();
        }
        // The readers end when the last holder of the pipes is gone; a
        // descendant that escaped the job could hold them, so they are not
        // waited on for ever.
        let _ = reader.recv_timeout(Duration::from_secs(5));
        let _ = error_reader.recv_timeout(Duration::from_secs(5));
        let (bytes, truncated) = std::mem::take(&mut *lock(&output));
        // UTF-8 if it is, else the system's code page (a `cmd` script's).
        // Cut at the end by the size limit, or by a kill (timeout or cancel).
        let mut text = crate::mods::text::decode(
            &bytes,
            truncated || timed_out || live.cancelled.load(Ordering::SeqCst),
        );
        if truncated {
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&format!("[output cut at {} MiB]", MAX_OUTPUT / 1024 / 1024));
        }
        // The tail is cut at its start, never at its end.
        let stderr = crate::mods::text::decode(&lock(&errors), false);
        let last_line = stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .map(|line| cut(line.trim(), 160).0);
        let exit = status.and_then(|status| status.code());
        let (result, error) = if live.cancelled.load(Ordering::SeqCst) && !timed_out {
            (
                "cancelled",
                Some("ended: the mod was removed or changed, or the daemon is stopping".to_owned()),
            )
        } else if timed_out {
            (
                "timed-out",
                Some(format!(
                    "no end within {} s; its whole process tree was ended",
                    job.timeout.as_secs()
                )),
            )
        } else if status.is_some_and(|status| status.success()) {
            ("ok", None)
        } else {
            (
                "failed",
                Some(format!(
                    "exited with {}{}",
                    exit.map_or_else(|| "a signal".to_owned(), |code| format!("code {code}")),
                    last_line
                        .map(|line| format!(": {line}"))
                        .unwrap_or_default()
                )),
            )
        };
        Outcome {
            result: result.to_owned(),
            exit,
            output: text,
            truncated,
            error,
            took_ms: took(),
        }
    }
}

/// A thread whose end can be waited for with a deadline.
fn spawn_joinable(body: impl FnOnce() + Send + 'static) -> Receiver<()> {
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        body();
        let _ = done.send(());
    });
    finished
}

/// Whether the lock file still records `entry` with the files it was run
/// for: a file read, once per command (which is a process anyway).
fn still_installed(config_dir: &Path, entry: &store::LockEntry) -> bool {
    store::Lock::read(config_dir).is_ok_and(|lock| {
        lock.find(&entry.id, entry.workspace.as_deref())
            .is_some_and(|now| now.digest == entry.digest)
    })
}

/// The fields of an event's payload that hold what an agent or the user
/// wrote: a report's text, a run's task, the reason a run ended (which
/// quotes what reached `finish`).
const TEXT_FIELDS: [&str; 4] = ["text", "truncated", "task", "reason"];

/// An event's payload for a mod without `read`: its kind, who and when,
/// none of [`TEXT_FIELDS`].
fn without_text(payload: &Value) -> Value {
    let mut payload = payload.clone();
    if let Some(fields) = payload.as_object_mut() {
        for field in TEXT_FIELDS {
            fields.remove(field);
        }
    }
    payload
}

fn events_on(installed: &Installed) -> bool {
    installed.problem.is_none()
        && installed.entry.events
        && installed
            .manifest
            .as_ref()
            .is_some_and(|manifest| !manifest.events.is_empty())
}

fn cut(text: &str, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text.to_owned(), false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}

fn unreachable_manifest() -> pondlet_core::mods::Manifest {
    pondlet_core::mods::Manifest {
        id: String::new(),
        name: String::new(),
        version: String::new(),
        description: None,
        min_version: None,
        platforms: Vec::new(),
        permissions: Vec::new(),
        actions: Vec::new(),
        events: Vec::new(),
        panels: Vec::new(),
    }
}

fn mod_view(installed: &Installed) -> ModView {
    let manifest = installed.manifest.as_ref();
    ModView {
        id: installed.entry.id.clone(),
        name: installed.entry.name.clone(),
        version: installed.entry.version.clone(),
        scope: installed.entry.scope().to_owned(),
        permissions: installed.entry.permissions.clone(),
        events_on: installed.entry.events,
        problem: installed.problem.clone(),
        actions: manifest
            .map(|m| {
                m.actions
                    .iter()
                    .map(|action| ActionView {
                        id: action.id.clone(),
                        title: action.title.clone(),
                        description: action.description.clone(),
                        contexts: action.contexts.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        panels: manifest
            .map(|m| {
                m.panels
                    .iter()
                    .map(|panel| PanelInfo {
                        id: panel.id.clone(),
                        title: panel.title.clone(),
                        render: panel.render,
                        refresh: panel.refresh.word(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        events: manifest
            .map(|m| m.events.iter().map(|hook| hook.on).collect())
            .unwrap_or_default(),
    }
}
