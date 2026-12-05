//! What an agent is doing, as far as anyone can tell: `working`, `blocked`,
//! `done`, `idle` or `unknown`.
//!
//! # Sources
//!
//! Five sources, in falling order of trust:
//!
//! 1. `hook` - the agent CLI's own hooks (Claude Code's, for one) reporting
//!    each transition at the moment it happens.
//! 2. `report` - anything else reporting explicitly: a wrapper, a script, an
//!    agent told to by its role.
//! 3. `osc` - an OSC 7501 sequence the program wrote into its own output
//!    (`ESC ] 7501 ; state=<s> ST`), parsed out of the terminal stream.
//! 4. `backend` - what the terminal backend can see, such as a backend that
//!    knows a terminal is waiting for input.
//! 5. `activity` - the fallback for an agent that says nothing: `working`
//!    while the terminal produced output in the last few seconds, `idle`
//!    otherwise. A guess, and labelled as one.
//!
//! The first three are *authoritative*: once one has spoken, `backend` and
//! `activity` are never consulted again for that agent. Output is not
//! evidence against a state the agent stated - an agent that said `blocked`
//! and is redrawing its prompt is still blocked - and letting a guess
//! overwrite a claim would make a page flicker between the two. Among the
//! authoritative sources the latest observation wins, with one exception:
//!
//! **A `blocked` the agent stated itself holds.** The agent says "I need you"
//! by running a command (`report`) or printing a sequence (`osc`); the hook
//! for that very command then says `working`, and the end of the turn says
//! `done`. Left alone, the one state an agent most needs to hold would last a
//! few milliseconds. So while such a `blocked` holds, a hook cannot replace
//! it with anything but another `blocked` (a permission prompt is the newer
//! reason), and an `osc` cannot replace a `blocked` that came from a `report`
//! (it ranks below it). The hold ends when the human answers
//! ([`StateCell::answered`]) or when the agent states something again through
//! a channel at least as strong as the one that set it.
//!
//! A `backend` observation is kept apart from the authoritative state and is
//! shown only while no authoritative source has spoken; a backend clears its
//! own observation by reporting `unknown`.
//!
//! `done` means "finished, and nobody has looked yet". It becomes `idle` when
//! the human has seen the agent ([`StateCell::seen`]), which is what makes
//! `done` worth showing at all.
//!
//! This module is pure state: the daemon owns the cells, its clock and its
//! requests decide when to look, and [`Published`] decides whether a look
//! found anything worth telling a page.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

/// How recently an agent must have produced output to count as working when
/// nothing better is known.
pub const ACTIVITY_WINDOW_MS: u64 = 3_000;

/// The longest message an observation may carry. A card shows one line of it.
pub const MAX_MESSAGE: usize = 500;

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum AgentState {
    Working,
    Blocked,
    Done,
    Idle,
    #[default]
    Unknown,
}

impl AgentState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Idle => "idle",
            Self::Unknown => "unknown",
        }
    }

    /// Parses a state an agent may report. `unknown` is not one: it is what
    /// the tool says when nobody has said anything, and an agent claiming it
    /// would only be erasing its own earlier report.
    pub fn reportable(value: &str) -> Option<Self> {
        match value {
            "working" => Some(Self::Working),
            "blocked" => Some(Self::Blocked),
            "done" => Some(Self::Done),
            "idle" => Some(Self::Idle),
            _ => None,
        }
    }
}

impl std::fmt::Display for AgentState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.pad(self.as_str())
    }
}

/// Where an agent's state came from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Hook,
    Report,
    Osc,
    Backend,
    Activity,
    #[default]
    None,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hook => "hook",
            Self::Report => "report",
            Self::Osc => "osc",
            Self::Backend => "backend",
            Self::Activity => "activity",
            Self::None => "none",
        }
    }

    /// Precedence: higher outranks lower.
    pub fn rank(self) -> u8 {
        match self {
            Self::Hook => 5,
            Self::Report => 4,
            Self::Osc => 3,
            Self::Backend => 2,
            Self::Activity => 1,
            Self::None => 0,
        }
    }

    /// `hook`, `report` and `osc`: the agent's own word.
    pub fn is_authoritative(self) -> bool {
        matches!(self, Self::Hook | Self::Report | Self::Osc)
    }

    /// Parses the source an external report names. Only the two a client can
    /// honestly claim are accepted; `osc`, `backend` and `activity` are
    /// observed by the daemon itself, never asserted to it.
    pub fn reportable(value: &str) -> Option<Self> {
        match value {
            "hook" => Some(Self::Hook),
            "report" => Some(Self::Report),
            _ => None,
        }
    }
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.pad(self.as_str())
    }
}

/// One thing a source saw.
///
/// `agent` is the key the source knows the agent by. Sources that watch a
/// terminal (`osc`, `backend`, `activity`) key by the terminal id, and the
/// daemon, which knows which agent runs in which terminal, re-keys them.
///
/// For `activity`, `state` is ignored and `at_ms` is the time of the output.
/// For `backend`, `unknown` withdraws the backend's earlier observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observation {
    pub agent: String,
    pub state: AgentState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub source: Source,
    /// Milliseconds since the unix epoch.
    pub at_ms: u64,
}

impl Observation {
    pub fn new(agent: impl Into<String>, state: AgentState, source: Source) -> Self {
        Self {
            agent: agent.into(),
            state,
            message: None,
            source,
            at_ms: crate::now_ms(),
        }
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    pub fn at(mut self, at_ms: u64) -> Self {
        self.at_ms = at_ms;
        self
    }
}

/// An agent's state as a card shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateView {
    pub state: AgentState,
    pub source: Source,
    pub message: Option<String>,
    /// Milliseconds since the epoch the state rests on; `None` before
    /// anything is known.
    pub at_ms: Option<u64>,
}

#[derive(Debug, Clone)]
struct Slot {
    state: AgentState,
    source: Source,
    message: Option<String>,
    at_ms: u64,
    /// A `blocked` the agent stated itself, not yet answered.
    hold: bool,
}

#[derive(Debug, Default)]
struct Slots {
    /// The latest authoritative observation (`hook`, `report`, `osc`).
    claimed: Option<Slot>,
    /// The latest `backend` observation.
    backend: Option<Slot>,
    /// What the program itself last said through a hook or OSC 7501, kept
    /// even when a hold kept it off the card. A `report` is not here: an
    /// agent runs `report` in the middle of its turn, so it says nothing
    /// about whether the prompt is free.
    turn: Option<Turn>,
    /// A hook or OSC 7501 has said `idle` or `done` at least once.
    ready_once: bool,
    /// When a hook or OSC 7501 last said `working`; 0 for never.
    working_at_ms: u64,
}

/// [`StateCell::turn`]'s answer: what the delivery rule's gate and its
/// confirmation read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnInfo {
    /// What the program last said about its turn.
    pub last: Option<Turn>,
    /// It has said `idle` or `done` at least once since launch.
    pub ready_once: bool,
    /// When it last said `working`, ms since the epoch; 0 for never.
    pub working_at_ms: u64,
}

/// What the program last said about its own turn, through a hook or OSC
/// 7501. The delivery rule's gate reads this, not the card's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub state: AgentState,
    pub source: Source,
    /// When it was said, milliseconds since the epoch.
    pub at_ms: u64,
}

/// One agent's state. Lock-free on the output path: recording activity only
/// stores a timestamp, so a terminal's reader never waits on a reader of this.
#[derive(Debug, Default)]
pub struct StateCell {
    slots: Mutex<Slots>,
    /// Milliseconds since the epoch of the last output; 0 for none yet.
    last_output_ms: AtomicU64,
}

impl StateCell {
    /// Records an observation according to the rules in the module docs.
    /// Returns whether it was kept (a held `blocked` drops some).
    pub fn observe(&self, observation: &Observation) -> bool {
        match observation.source {
            Source::Activity => {
                self.touch_at(observation.at_ms);
                true
            }
            Source::Backend => {
                let Ok(mut slots) = self.slots.lock() else {
                    return false;
                };
                slots.backend = (observation.state != AgentState::Unknown).then(|| Slot {
                    state: observation.state,
                    source: Source::Backend,
                    message: clean_message(observation.message.as_deref()),
                    at_ms: observation.at_ms,
                    hold: false,
                });
                true
            }
            Source::Hook | Source::Report | Source::Osc => self.claim(observation),
            Source::None => false,
        }
    }

    fn claim(&self, observation: &Observation) -> bool {
        if observation.state == AgentState::Unknown {
            return false;
        }
        let Ok(mut slots) = self.slots.lock() else {
            return false;
        };
        if matches!(observation.source, Source::Hook | Source::Osc) {
            slots.turn = Some(Turn {
                state: observation.state,
                source: observation.source,
                at_ms: observation.at_ms,
            });
            match observation.state {
                AgentState::Idle | AgentState::Done => slots.ready_once = true,
                AgentState::Working => {
                    slots.working_at_ms = slots.working_at_ms.max(observation.at_ms);
                }
                _ => {}
            }
        }
        if let Some(current) = slots.claimed.as_ref()
            && current.hold
            && observation.state != AgentState::Blocked
            && (observation.source == Source::Hook
                || observation.source.rank() < current.source.rank())
        {
            return false;
        }
        slots.claimed = Some(Slot {
            state: observation.state,
            source: observation.source,
            message: clean_message(observation.message.as_deref()),
            at_ms: observation.at_ms,
            hold: observation.state == AgentState::Blocked
                && matches!(observation.source, Source::Report | Source::Osc),
        });
        true
    }

    /// Records an authoritative state observed now. Shorthand for
    /// [`observe`](Self::observe) when the agent key does not matter.
    pub fn report(&self, state: AgentState, source: Source, message: Option<&str>) -> bool {
        let mut observation = Observation::new(String::new(), state, source);
        observation.message = message.map(str::to_owned);
        self.observe(&observation)
    }

    /// Notes that the agent produced output at `at_ms`.
    pub fn touch_at(&self, at_ms: u64) {
        self.last_output_ms.fetch_max(at_ms, Ordering::Relaxed);
    }

    /// Notes that the agent produced output just now.
    pub fn touch(&self) {
        self.touch_at(crate::now_ms());
    }

    /// The human has answered: a `blocked` the agent stated itself no longer
    /// holds. The observation that follows says what the agent is doing now.
    pub fn answered(&self) {
        if let Ok(mut slots) = self.slots.lock()
            && let Some(claimed) = slots.claimed.as_mut()
        {
            claimed.hold = false;
        }
    }

    /// The human has seen this agent: `done` becomes `idle`, keeping its
    /// source - the agent's word is still what the state rests on. Returns
    /// whether anything changed. A held `blocked` is untouched: looking is
    /// not answering.
    pub fn seen(&self) -> bool {
        self.seen_at(crate::now_ms())
    }

    pub fn seen_at(&self, now_ms: u64) -> bool {
        let Ok(mut guard) = self.slots.lock() else {
            return false;
        };
        let slots = &mut *guard;
        let mut changed = false;
        for slot in [slots.claimed.as_mut(), slots.backend.as_mut()]
            .into_iter()
            .flatten()
        {
            if slot.state == AgentState::Done {
                slot.state = AgentState::Idle;
                slot.at_ms = now_ms;
                changed = true;
            }
        }
        changed
    }

    pub fn view(&self) -> StateView {
        self.view_at(crate::now_ms())
    }

    /// The last output the activity source recorded, ms since the epoch;
    /// 0 for none yet.
    pub fn last_output_ms(&self) -> u64 {
        self.last_output_ms.load(Ordering::Relaxed)
    }

    /// What the program last said about its turn through a hook or OSC
    /// 7501, and whether it has said `idle` or `done` at least once since
    /// this cell was made (the agent's launch).
    pub fn turn(&self) -> TurnInfo {
        self.slots
            .lock()
            .map(|slots| TurnInfo {
                last: slots.turn,
                ready_once: slots.ready_once,
                working_at_ms: slots.working_at_ms,
            })
            .unwrap_or_default()
    }

    /// The state at `now_ms`, so a test can pin the clock.
    pub fn view_at(&self, now_ms: u64) -> StateView {
        if let Ok(slots) = self.slots.lock()
            && let Some(slot) = slots.claimed.as_ref().or(slots.backend.as_ref())
        {
            return StateView {
                state: slot.state,
                source: slot.source,
                message: slot.message.clone(),
                at_ms: Some(slot.at_ms),
            };
        }
        activity(self.last_output_ms.load(Ordering::Relaxed), now_ms)
    }
}

/// The fallback, from the last output alone. An agent that has drawn nothing
/// yet is `unknown`: there is no evidence either way, and `idle` would claim
/// the agent is waiting for someone when it may not have started.
fn activity(last_output_ms: u64, now_ms: u64) -> StateView {
    if last_output_ms == 0 {
        return StateView {
            state: AgentState::Unknown,
            source: Source::None,
            message: None,
            at_ms: None,
        };
    }
    let state = if now_ms.saturating_sub(last_output_ms) < ACTIVITY_WINDOW_MS {
        AgentState::Working
    } else {
        AgentState::Idle
    };
    StateView {
        state,
        source: Source::Activity,
        message: None,
        at_ms: Some(last_output_ms),
    }
}

fn clean_message(message: Option<&str>) -> Option<String> {
    message
        .map(|text| one_line(text, MAX_MESSAGE))
        .filter(|text| !text.is_empty())
}

/// `text` as one line of at most `limit` characters.
pub fn one_line(text: &str, limit: usize) -> String {
    text.trim()
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(limit)
        .collect()
}

/// Every agent's cell, by agent key. Also an [`ObservationSink`], so a state
/// source can feed it directly.
///
/// [`ObservationSink`]: crate::source::ObservationSink
#[derive(Debug, Default)]
pub struct AgentStates {
    cells: Mutex<BTreeMap<String, Arc<StateCell>>>,
}

impl AgentStates {
    pub fn new() -> Self {
        Self::default()
    }

    /// The agent's cell, created empty on first use.
    pub fn cell(&self, agent: &str) -> Arc<StateCell> {
        let mut cells = self
            .cells
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(cells.entry(agent.to_owned()).or_default())
    }

    /// Records `observation` and returns whether the agent's visible state
    /// changed, so the caller knows whether to publish and log it.
    pub fn apply(&self, observation: &Observation) -> bool {
        let cell = self.cell(&observation.agent);
        let now = crate::now_ms().max(observation.at_ms);
        let before = cell.view_at(now);
        cell.observe(observation);
        let after = cell.view_at(now);
        (before.state, before.source, &before.message)
            != (after.state, after.source, &after.message)
    }

    pub fn view(&self, agent: &str) -> Option<StateView> {
        let cells = self.cells.lock().ok()?;
        cells.get(agent).map(|cell| cell.view())
    }

    /// Every agent's view, by key.
    pub fn views(&self) -> Vec<(String, StateView)> {
        let Ok(cells) = self.cells.lock() else {
            return Vec::new();
        };
        let now = crate::now_ms();
        cells
            .iter()
            .map(|(agent, cell)| (agent.clone(), cell.view_at(now)))
            .collect()
    }

    pub fn answered(&self, agent: &str) {
        self.cell(agent).answered();
    }

    pub fn seen(&self, agent: &str) -> bool {
        self.cell(agent).seen()
    }

    /// Forgets an agent, as when its terminal is gone for good.
    pub fn remove(&self, agent: &str) {
        if let Ok(mut cells) = self.cells.lock() {
            cells.remove(agent);
        }
    }
}

impl crate::source::ObservationSink for AgentStates {
    fn observe(&self, observation: Observation) {
        self.apply(&observation);
    }
}

/// A workspace's one word: the most urgent state of any live agent, or
/// `empty` with none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceState {
    Blocked,
    Working,
    Done,
    Idle,
    Unknown,
    Empty,
}

impl From<AgentState> for WorkspaceState {
    fn from(state: AgentState) -> Self {
        match state {
            AgentState::Blocked => Self::Blocked,
            AgentState::Working => Self::Working,
            AgentState::Done => Self::Done,
            AgentState::Idle => Self::Idle,
            AgentState::Unknown => Self::Unknown,
        }
    }
}

/// The roll-up order, most urgent first: a workspace shows the first of these
/// that any of its live agents is in.
pub const ROLL_UP: [AgentState; 5] = [
    AgentState::Blocked,
    AgentState::Working,
    AgentState::Done,
    AgentState::Idle,
    AgentState::Unknown,
];

/// How many live agents are in each state, and the workspace's one word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RollUp {
    pub state: WorkspaceState,
    pub counts: BTreeMap<AgentState, usize>,
}

pub fn roll_up(states: impl IntoIterator<Item = AgentState>) -> RollUp {
    let mut counts = BTreeMap::new();
    for state in states {
        *counts.entry(state).or_insert(0) += 1;
    }
    let state = ROLL_UP
        .into_iter()
        .find(|state| counts.get(state).copied().unwrap_or(0) > 0)
        .map_or(WorkspaceState::Empty, WorkspaceState::from);
    RollUp { state, counts }
}

/// What the pages were last told, so the daemon's clock can publish a change
/// once and stay quiet while nothing moves.
///
/// Activity flips on its own, with no event to hang a signal on, so it is
/// noticed by comparison: the daemon looks on a slow clock, and publishes
/// `agents` only when some agent's state differs from what this holds, and
/// `workspaces` only when some workspace's roll-up does. A busy agent whose
/// output never pauses costs nothing at all, and one that keeps pausing costs
/// at most one signal per tick - the bus coalesces repeats on top of that.
#[derive(Debug, Default)]
pub struct Published {
    inner: Mutex<PublishedState>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct PublishedState {
    agents: BTreeMap<String, (AgentState, String)>,
    workspaces: BTreeMap<String, Vec<(AgentState, usize)>>,
}

/// One agent as the comparison needs it.
#[derive(Debug, Clone)]
pub struct Observed {
    pub id: String,
    pub workspace: Option<String>,
    pub running: bool,
    pub state: AgentState,
    /// Anything else on the card whose change the pages should hear about
    /// promptly.
    pub extra: String,
}

/// What changed since the last look.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub agents: bool,
    pub workspaces: bool,
}

impl Published {
    pub fn observe(&self, observed: &[Observed]) -> Changes {
        let mut next = PublishedState::default();
        let mut per_workspace: BTreeMap<String, Vec<AgentState>> = BTreeMap::new();
        for agent in observed {
            next.agents
                .insert(agent.id.clone(), (agent.state, agent.extra.clone()));
            if let Some(workspace) = &agent.workspace {
                let states = per_workspace.entry(workspace.clone()).or_default();
                if agent.running {
                    states.push(agent.state);
                }
            }
        }
        for (workspace, states) in per_workspace {
            next.workspaces
                .insert(workspace, roll_up(states).counts.into_iter().collect());
        }
        let Ok(mut current) = self.inner.lock() else {
            return Changes::default();
        };
        let changes = Changes {
            agents: current.agents != next.agents,
            workspaces: current.workspaces != next.workspaces,
        };
        *current = next;
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(cell: &StateCell, state: AgentState, source: Source, message: Option<&str>) -> bool {
        cell.report(state, source, message)
    }

    #[test]
    fn silence_then_output_then_silence() {
        let cell = StateCell::default();
        let view = cell.view_at(10_000);
        assert_eq!(view.state, AgentState::Unknown);
        assert_eq!(view.source, Source::None);
        assert_eq!(view.at_ms, None);

        cell.touch_at(10_000);
        let view = cell.view_at(11_000);
        assert_eq!(
            (view.state, view.source),
            (AgentState::Working, Source::Activity)
        );
        assert_eq!(view.at_ms, Some(10_000));
        let view = cell.view_at(10_000 + ACTIVITY_WINDOW_MS);
        assert_eq!(
            (view.state, view.source),
            (AgentState::Idle, Source::Activity)
        );
        // An older activity stamp arriving late never moves the clock back.
        cell.touch_at(5_000);
        assert_eq!(cell.view_at(11_000).at_ms, Some(10_000));
    }

    #[test]
    fn a_report_is_never_overridden_by_activity_or_the_backend() {
        let cell = StateCell::default();
        at(
            &cell,
            AgentState::Blocked,
            Source::Hook,
            Some("needs\napproval"),
        );
        cell.touch_at(50_000);
        let view = cell.view_at(50_100);
        assert_eq!(view.state, AgentState::Blocked);
        assert_eq!(view.source, Source::Hook);
        assert_eq!(view.message.as_deref(), Some("needs approval"));
        // Long after the output stopped, too.
        assert_eq!(cell.view_at(999_999_999).state, AgentState::Blocked);
        // And a backend observation does not displace it.
        at(&cell, AgentState::Working, Source::Backend, None);
        assert_eq!(cell.view_at(50_100).source, Source::Hook);

        // The latest authoritative observation wins, whichever kind it is.
        at(&cell, AgentState::Working, Source::Report, None);
        let view = cell.view_at(50_100);
        assert_eq!(
            (view.state, view.source, view.message),
            (AgentState::Working, Source::Report, None)
        );
        at(&cell, AgentState::Done, Source::Osc, None);
        assert_eq!(cell.view_at(50_100).source, Source::Osc);
        at(&cell, AgentState::Working, Source::Hook, None);
        assert_eq!(cell.view_at(50_100).source, Source::Hook);
    }

    #[test]
    fn the_backend_outranks_activity_and_withdraws_with_unknown() {
        let cell = StateCell::default();
        cell.touch_at(10_000);
        at(
            &cell,
            AgentState::Blocked,
            Source::Backend,
            Some("awaiting input"),
        );
        let view = cell.view_at(10_500);
        assert_eq!(
            (view.state, view.source),
            (AgentState::Blocked, Source::Backend)
        );
        at(&cell, AgentState::Unknown, Source::Backend, None);
        assert_eq!(cell.view_at(10_500).source, Source::Activity);
        // An authoritative source takes over from the backend for good.
        at(&cell, AgentState::Blocked, Source::Backend, None);
        at(&cell, AgentState::Working, Source::Osc, None);
        assert_eq!(cell.view_at(10_500).source, Source::Osc);
        at(&cell, AgentState::Idle, Source::Backend, None);
        assert_eq!(cell.view_at(10_500).source, Source::Osc);
    }

    #[test]
    fn a_blocked_the_agent_reported_outlasts_the_hooks_until_the_person_answers() {
        let cell = StateCell::default();
        at(&cell, AgentState::Working, Source::Hook, None);
        at(
            &cell,
            AgentState::Blocked,
            Source::Report,
            Some("need the key"),
        );
        // The hook for the very command that reported it, then the end of the turn.
        assert!(!at(&cell, AgentState::Working, Source::Hook, None));
        assert!(!at(&cell, AgentState::Done, Source::Hook, None));
        // A weaker source cannot release it either.
        assert!(!at(&cell, AgentState::Working, Source::Osc, None));
        let view = cell.view();
        assert_eq!(view.state, AgentState::Blocked);
        assert_eq!(view.message.as_deref(), Some("need the key"));
        // Looking at the agent does not answer it.
        assert!(!cell.seen());
        assert_eq!(cell.view().state, AgentState::Blocked);

        // The person sends a prompt.
        cell.answered();
        at(&cell, AgentState::Working, Source::Hook, None);
        assert_eq!(cell.view().state, AgentState::Working);
        assert_eq!(cell.view().message, None);

        // The agent can always take its own word back, and a permission
        // prompt is a newer reason to be blocked.
        at(&cell, AgentState::Blocked, Source::Report, Some("a"));
        at(&cell, AgentState::Working, Source::Report, None);
        assert_eq!(cell.view().state, AgentState::Working);
        at(&cell, AgentState::Blocked, Source::Report, Some("a"));
        at(&cell, AgentState::Blocked, Source::Hook, None);
        assert_eq!(cell.view().source, Source::Hook);
        at(&cell, AgentState::Working, Source::Hook, None);
        assert_eq!(cell.view().state, AgentState::Working);
    }

    #[test]
    fn a_blocked_from_osc_holds_against_hooks_but_yields_to_a_report() {
        let cell = StateCell::default();
        at(&cell, AgentState::Blocked, Source::Osc, Some("approve?"));
        assert!(!at(&cell, AgentState::Working, Source::Hook, None));
        assert_eq!(cell.view().state, AgentState::Blocked);
        // The program can take its own word back through the same channel.
        assert!(at(&cell, AgentState::Working, Source::Osc, None));
        assert_eq!(cell.view().state, AgentState::Working);
        // And a report, which outranks osc, can release an osc hold.
        at(&cell, AgentState::Blocked, Source::Osc, None);
        assert!(at(&cell, AgentState::Idle, Source::Report, None));
        assert_eq!(
            (cell.view().state, cell.view().source),
            (AgentState::Idle, Source::Report)
        );
    }

    #[test]
    fn seen_turns_done_into_idle_and_nothing_else() {
        let cell = StateCell::default();
        assert!(!cell.seen(), "nothing reported, nothing to clear");
        at(&cell, AgentState::Working, Source::Hook, None);
        assert!(!cell.seen());
        assert_eq!(cell.view().state, AgentState::Working);
        at(&cell, AgentState::Done, Source::Hook, None);
        assert!(cell.seen());
        let view = cell.view();
        assert_eq!((view.state, view.source), (AgentState::Idle, Source::Hook));
        assert!(!cell.seen(), "a second look changes nothing");
    }

    #[test]
    fn only_the_four_states_and_two_sources_can_be_reported() {
        for state in ["working", "blocked", "done", "idle"] {
            assert_eq!(AgentState::reportable(state).unwrap().as_str(), state);
        }
        assert_eq!(AgentState::reportable("unknown"), None);
        assert_eq!(AgentState::reportable("Working"), None);
        assert_eq!(Source::reportable("hook"), Some(Source::Hook));
        assert_eq!(Source::reportable("report"), Some(Source::Report));
        for observed in ["osc", "backend", "activity", "none"] {
            assert_eq!(Source::reportable(observed), None, "{observed}");
        }
        // And an authoritative `unknown` is refused outright.
        let cell = StateCell::default();
        assert!(!at(&cell, AgentState::Unknown, Source::Report, None));
    }

    #[test]
    fn the_precedence_is_the_documented_one() {
        let order = [
            Source::Hook,
            Source::Report,
            Source::Osc,
            Source::Backend,
            Source::Activity,
            Source::None,
        ];
        for pair in order.windows(2) {
            assert!(pair[0].rank() > pair[1].rank(), "{pair:?}");
        }
        let authoritative: Vec<_> = order.iter().filter(|s| s.is_authoritative()).collect();
        assert_eq!(
            authoritative,
            [&Source::Hook, &Source::Report, &Source::Osc]
        );
    }

    #[test]
    fn the_roll_up_follows_the_designed_order() {
        use AgentState::*;
        for (states, expected) in [
            (vec![], WorkspaceState::Empty),
            (vec![Unknown, Idle], WorkspaceState::Idle),
            (vec![Idle, Done], WorkspaceState::Done),
            (vec![Done, Working, Idle], WorkspaceState::Working),
            (vec![Working, Blocked, Unknown], WorkspaceState::Blocked),
            (vec![Unknown], WorkspaceState::Unknown),
        ] {
            let rolled = roll_up(states.clone());
            assert_eq!(rolled.state, expected, "{states:?}");
            assert_eq!(rolled.counts.values().sum::<usize>(), states.len());
        }
        assert_eq!(
            serde_json::to_string(&WorkspaceState::Empty).unwrap(),
            "\"empty\""
        );
    }

    #[test]
    fn the_registry_reports_visible_changes_only() {
        let states = AgentStates::new();
        let blocked = Observation::new("lead", AgentState::Blocked, Source::Report);
        assert!(states.apply(&blocked));
        assert!(!states.apply(&blocked), "the same state again is no change");
        let hook = Observation::new("lead", AgentState::Working, Source::Hook);
        assert!(!states.apply(&hook), "held");
        assert_eq!(states.view("lead").unwrap().state, AgentState::Blocked);
        assert!(states.view("tests").is_none());

        use crate::source::ObservationSink;
        states.observe(Observation::new("tests", AgentState::Done, Source::Osc));
        assert_eq!(states.views().len(), 2);
        assert!(states.seen("tests"));
        states.remove("tests");
        assert_eq!(states.views().len(), 1);
    }

    fn observed(id: &str, workspace: &str, state: AgentState) -> Observed {
        Observed {
            id: id.to_owned(),
            workspace: Some(workspace.to_owned()),
            running: true,
            state,
            extra: String::new(),
        }
    }

    #[test]
    fn a_change_is_published_once_and_a_still_daemon_stays_quiet() {
        let published = Published::default();
        let first = [
            observed("a", "ws-1", AgentState::Working),
            observed("b", "ws-1", AgentState::Idle),
        ];
        assert_eq!(
            published.observe(&first),
            Changes {
                agents: true,
                workspaces: true
            }
        );
        assert_eq!(published.observe(&first), Changes::default());

        // b goes idle -> working: the workspace's word stays `working`, but
        // its counts changed, and the card shows those too.
        let second = [
            observed("a", "ws-1", AgentState::Working),
            observed("b", "ws-1", AgentState::Working),
        ];
        assert_eq!(
            published.observe(&second),
            Changes {
                agents: true,
                workspaces: true
            }
        );

        // A change to the card only.
        let mut third = second.clone();
        third[0].extra = "resized".to_owned();
        assert_eq!(
            published.observe(&third),
            Changes {
                agents: true,
                workspaces: false
            }
        );

        // An exited agent no longer counts toward its workspace.
        let mut fourth = third.clone();
        fourth[1].running = false;
        assert!(published.observe(&fourth).workspaces);
    }

    #[test]
    fn the_turn_is_what_the_program_said_not_what_a_report_claimed() {
        let cell = StateCell::default();
        assert_eq!(cell.turn(), TurnInfo::default());
        at(&cell, AgentState::Working, Source::Osc, None);
        assert_eq!(cell.turn().last.unwrap().state, AgentState::Working);
        assert!(!cell.turn().ready_once);
        assert!(cell.turn().working_at_ms > 0);
        // A report in the middle of the turn changes the card, not the turn.
        at(&cell, AgentState::Done, Source::Report, None);
        assert_eq!(cell.view().state, AgentState::Done);
        assert_eq!(cell.turn().last.unwrap().state, AgentState::Working);
        // A hold keeps a hook's word off the card but not out of the turn.
        at(&cell, AgentState::Blocked, Source::Report, Some("?"));
        at(&cell, AgentState::Idle, Source::Hook, None);
        assert_eq!(cell.view().state, AgentState::Blocked);
        assert_eq!(
            cell.turn().last.unwrap(),
            Turn {
                state: AgentState::Idle,
                source: Source::Hook,
                at_ms: cell.turn().last.unwrap().at_ms
            }
        );
        assert!(cell.turn().ready_once, "said idle once");
        // Activity and the backend never touch it.
        cell.touch();
        at(&cell, AgentState::Working, Source::Backend, None);
        assert_eq!(cell.turn().last.unwrap().state, AgentState::Idle);
    }

    #[test]
    fn a_message_is_one_bounded_line() {
        assert_eq!(one_line("  a\tb\nc  ", 100), "a b c");
        assert_eq!(one_line(&"x".repeat(900), MAX_MESSAGE).len(), MAX_MESSAGE);
    }
}
