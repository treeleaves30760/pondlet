//! State sources: where [`Observation`]s come from.
//!
//! A source pushes observations into an [`ObservationSink`] from whatever
//! thread it runs on; the daemon's sink applies them to the agents' cells
//! ([`AgentStates`](crate::AgentStates) is one) with the precedence and hold
//! rules of [`crate::state`]. Push, not poll: nothing here asks a source
//! "anything new?" on a clock.
//!
//! `hook` and `report` arrive as requests to the daemon and are applied
//! directly; they need no `StateSource`. The trait is for sources that watch
//! something: a terminal's output (`osc`, `activity`) or a backend's own
//! signals (`backend`).

use std::sync::Arc;

use crate::state::{Observation, Source};

/// Receives observations. Called from a source's own threads, possibly from
/// several at once; must not block for long.
pub trait ObservationSink: Send + Sync {
    fn observe(&self, observation: Observation);
}

impl<F> ObservationSink for F
where
    F: Fn(Observation) + Send + Sync,
{
    fn observe(&self, observation: Observation) {
        self(observation);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// The source is already delivering to a sink.
    AlreadyStarted,
    Failed(String),
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyStarted => f.write_str("the state source is already started"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for SourceError {}

/// Something that observes agents and reports what it sees.
///
/// Object-safe, `Send + Sync`, no async runtime: a source runs on its own
/// threads (or on threads it already has, such as a terminal's reader) and
/// calls the sink.
pub trait StateSource: Send + Sync {
    /// The kinds of observation this source emits. Every observation it
    /// delivers carries one of these as its `source`.
    fn provides(&self) -> Vec<Source>;

    /// Starts delivering to `sink`. Observations made before this call are
    /// not replayed. Starting twice without a `stop` is an error.
    fn start(&self, sink: Arc<dyn ObservationSink>) -> Result<(), SourceError>;

    /// Stops delivering. Idempotent. A delivery already in progress on
    /// another thread may still complete.
    fn stop(&self);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AgentState, AgentStates};
    use std::sync::Mutex;

    /// A source that emits on demand, to check the traits fit together.
    #[derive(Default)]
    struct Manual {
        sink: Mutex<Option<Arc<dyn ObservationSink>>>,
    }

    impl Manual {
        fn emit(&self, observation: Observation) {
            if let Some(sink) = self.sink.lock().unwrap().as_ref() {
                sink.observe(observation);
            }
        }
    }

    impl StateSource for Manual {
        fn provides(&self) -> Vec<Source> {
            vec![Source::Backend]
        }

        fn start(&self, sink: Arc<dyn ObservationSink>) -> Result<(), SourceError> {
            let mut slot = self.sink.lock().unwrap();
            if slot.is_some() {
                return Err(SourceError::AlreadyStarted);
            }
            *slot = Some(sink);
            Ok(())
        }

        fn stop(&self) {
            self.sink.lock().unwrap().take();
        }
    }

    #[test]
    fn a_source_feeds_the_agent_states_through_a_shared_sink() {
        let states = Arc::new(AgentStates::new());
        let source: Arc<dyn StateSource> = Arc::new(Manual::default());
        source
            .start(Arc::clone(&states) as Arc<dyn ObservationSink>)
            .unwrap();
        assert_eq!(
            source.start(Arc::clone(&states) as Arc<dyn ObservationSink>),
            Err(SourceError::AlreadyStarted)
        );
        let manual = Manual::default();
        manual
            .start(Arc::clone(&states) as Arc<dyn ObservationSink>)
            .unwrap();
        manual.emit(Observation::new(
            "t-1",
            AgentState::Blocked,
            Source::Backend,
        ));
        assert_eq!(states.view("t-1").unwrap().state, AgentState::Blocked);
        manual.stop();
        manual.emit(Observation::new(
            "t-1",
            AgentState::Unknown,
            Source::Backend,
        ));
        assert_eq!(states.view("t-1").unwrap().state, AgentState::Blocked);
    }

    #[test]
    fn a_closure_is_a_sink() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink: Arc<dyn ObservationSink> = {
            let seen = Arc::clone(&seen);
            Arc::new(move |observation: Observation| seen.lock().unwrap().push(observation))
        };
        sink.observe(Observation::new("a", AgentState::Done, Source::Osc));
        assert_eq!(seen.lock().unwrap().len(), 1);
    }
}
