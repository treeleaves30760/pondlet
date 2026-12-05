//! The daemon-wide event bus.
//!
//! Events are invalidation signals and nothing more: `{"t":"event",
//! "topic":"agents"}` tells a page that its copy of the agent list is stale,
//! and the page refetches it over the ordinary authenticated routes. Carrying
//! no data is the design, not a shortcut: every reader can share one bus
//! without learning anything through it the routes would not tell them, and
//! nothing is lost when a signal is.
//!
//! That last property shapes the implementation. Each subscriber holds a
//! *set* of pending events rather than a queue: publishing `agents` twice
//! before the reader looks leaves one `agents` pending, not two. A slow or
//! stalled reader therefore costs at most one entry per distinct event, and
//! there is no queue to overflow and no event to drop - the failure mode a
//! bounded channel would have, where a burst of `agents` could push out the
//! one `workspaces` the page needed.
//!
//! Publishing never blocks on a subscriber. Nothing here holds a lock across
//! a write to a socket; the reader takes its pending set and writes after.
//! A reader waits for the next signal with [`Subscription::wait`], which
//! wakes as soon as anything is published - push, not polling.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde::Serialize;

/// What changed. Kebab-case on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Topic {
    /// An agent's state, or the set of agents.
    Agents,
    /// The workspace registry or a workspace's roll-up.
    Workspaces,
    /// One workspace's board.
    Board,
    /// A report was handed up in one workspace.
    Reports,
    /// A workflow run in one workspace started, moved or ended.
    Runs,
}

impl Topic {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "agents" => Self::Agents,
            "workspaces" => Self::Workspaces,
            "board" => Self::Board,
            "reports" => Self::Reports,
            "runs" => Self::Runs,
            _ => return None,
        })
    }

    /// Whether the topic is about one workspace, and so names it.
    pub fn is_per_workspace(self) -> bool {
        matches!(self, Self::Board | Self::Reports | Self::Runs)
    }
}

/// One signal, as a reader receives it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Event {
    pub topic: Topic,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
}

impl Event {
    pub fn topic(topic: Topic) -> Self {
        Self {
            topic,
            workspace: None,
        }
    }

    pub fn for_workspace(topic: Topic, workspace: impl Into<String>) -> Self {
        Self {
            topic,
            workspace: Some(workspace.into()),
        }
    }

    /// The text frame an events socket sends.
    pub fn frame(&self) -> String {
        #[derive(Serialize)]
        struct Frame<'a> {
            t: &'static str,
            #[serde(flatten)]
            event: &'a Event,
        }
        serde_json::to_string(&Frame {
            t: "event",
            event: self,
        })
        .unwrap_or_else(|_| r#"{"t":"event","topic":"agents"}"#.to_owned())
    }
}

/// The most distinct events one subscriber holds. Topics times workspaces is
/// small; this only bounds a reader that never reads against a daemon that
/// keeps publishing for ever-new workspaces.
pub const MAX_PENDING: usize = 512;

#[derive(Default)]
struct Pending {
    events: Mutex<BTreeSet<Event>>,
    ready: Condvar,
    /// Set by a [`Closer`]: the reader is going away; wake it for good.
    closed: std::sync::atomic::AtomicBool,
}

type Shared = Arc<Pending>;

#[derive(Default)]
pub struct EventBus {
    next: AtomicU64,
    subscribers: Mutex<Vec<(u64, Shared)>>,
}

impl EventBus {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Marks `event` pending for every subscriber and wakes any that wait.
    pub fn publish(&self, event: Event) {
        let Ok(subscribers) = self.subscribers.lock() else {
            return;
        };
        for (_, shared) in subscribers.iter() {
            if let Ok(mut pending) = shared.events.lock() {
                if pending.len() >= MAX_PENDING && !pending.contains(&event) {
                    // A reader this far behind refetches everything it shows
                    // when it next reads; one per-topic signal is as good as
                    // a thousand per-workspace ones.
                    let topic = event.topic;
                    pending.retain(|held| held.topic != topic);
                    pending.insert(Event::topic(topic));
                } else {
                    pending.insert(event.clone());
                }
            }
            shared.ready.notify_all();
        }
    }

    /// Starts receiving events. Dropping the subscription stops it.
    pub fn subscribe(self: &Arc<Self>) -> Subscription {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let shared: Shared = Arc::default();
        if let Ok(mut subscribers) = self.subscribers.lock() {
            subscribers.push((id, Arc::clone(&shared)));
        }
        Subscription {
            id,
            shared,
            bus: Arc::clone(self),
        }
    }

    /// How many subscriptions are live.
    pub fn subscribers(&self) -> usize {
        self.subscribers.lock().map(|list| list.len()).unwrap_or(0)
    }
}

pub struct Subscription {
    id: u64,
    shared: Shared,
    bus: Arc<EventBus>,
}

impl Subscription {
    /// Everything published since the last call, each distinct event once.
    pub fn take(&self) -> Vec<Event> {
        self.shared
            .events
            .lock()
            .map(|mut pending| std::mem::take(&mut *pending).into_iter().collect())
            .unwrap_or_default()
    }

    /// Waits up to `timeout` for something to be pending, then takes it.
    /// Returns at once if something already is; an empty result means the
    /// timeout passed with nothing published, or the subscription was closed
    /// ([`is_closed`](Self::is_closed)).
    pub fn wait(&self, timeout: Duration) -> Vec<Event> {
        let Ok(pending) = self.shared.events.lock() else {
            return Vec::new();
        };
        let closed = &self.shared.closed;
        let Ok((mut pending, _)) =
            self.shared
                .ready
                .wait_timeout_while(pending, timeout, |pending| {
                    pending.is_empty() && !closed.load(Ordering::Acquire)
                })
        else {
            return Vec::new();
        };
        std::mem::take(&mut *pending).into_iter().collect()
    }

    /// A handle another thread uses to end this subscription's waits: the
    /// thread that notices its client has gone closes it, and the thread
    /// waiting to push to that client wakes at once instead of on a timer.
    pub fn closer(&self) -> Closer {
        Closer(Arc::clone(&self.shared))
    }

    /// Whether a [`Closer`] has closed this subscription.
    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }
}

/// Ends a [`Subscription`]'s waits from another thread. See
/// [`Subscription::closer`].
#[derive(Clone)]
pub struct Closer(Shared);

impl Closer {
    pub fn close(&self) {
        // Under the lock, so a reader between its check and its wait cannot
        // miss the wake-up.
        let _held = self.0.events.lock();
        self.0.closed.store(true, Ordering::Release);
        self.0.ready.notify_all();
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Ok(mut subscribers) = self.bus.subscribers.lock() {
            subscribers.retain(|(id, _)| *id != self.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_repeated_event_is_delivered_once() {
        let bus = EventBus::new();
        let subscription = bus.subscribe();
        bus.publish(Event::topic(Topic::Agents));
        bus.publish(Event::topic(Topic::Agents));
        bus.publish(Event::topic(Topic::Workspaces));
        assert_eq!(
            subscription.take(),
            vec![Event::topic(Topic::Agents), Event::topic(Topic::Workspaces)]
        );
        assert!(subscription.take().is_empty());
    }

    #[test]
    fn every_subscriber_hears_and_a_dropped_one_stops() {
        let bus = EventBus::new();
        let first = bus.subscribe();
        let second = bus.subscribe();
        bus.publish(Event::topic(Topic::Workspaces));
        assert_eq!(first.take().len(), 1);
        assert_eq!(second.take().len(), 1);
        drop(first);
        assert_eq!(bus.subscribers(), 1);
    }

    #[test]
    fn a_reader_that_never_reads_holds_a_bounded_set() {
        let bus = EventBus::new();
        let subscription = bus.subscribe();
        for index in 0..(MAX_PENDING * 3) {
            bus.publish(Event::for_workspace(Topic::Board, format!("ws-{index:08}")));
        }
        bus.publish(Event::topic(Topic::Agents));
        let pending = subscription.take();
        assert!(pending.len() <= MAX_PENDING + 1, "{}", pending.len());
        assert!(pending.contains(&Event::topic(Topic::Agents)));
        assert!(pending.iter().any(|event| event.topic == Topic::Board));
    }

    #[test]
    fn a_waiting_reader_is_woken_by_a_publish() {
        let bus = EventBus::new();
        let subscription = bus.subscribe();
        let publisher = {
            let bus = Arc::clone(&bus);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                bus.publish(Event::topic(Topic::Agents));
            })
        };
        let started = Instant::now();
        let events = subscription.wait(Duration::from_secs(30));
        assert_eq!(events, vec![Event::topic(Topic::Agents)]);
        assert!(started.elapsed() < Duration::from_secs(10));
        publisher.join().unwrap();
        // With nothing pending, a wait times out empty.
        assert!(subscription.wait(Duration::from_millis(10)).is_empty());
    }

    #[test]
    fn a_closer_wakes_a_waiting_reader_for_good() {
        let bus = EventBus::new();
        let subscription = bus.subscribe();
        let closer = subscription.closer();
        let closing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            closer.close();
        });
        let started = Instant::now();
        assert!(subscription.wait(Duration::from_secs(60)).is_empty());
        assert!(started.elapsed() < Duration::from_secs(30));
        assert!(subscription.is_closed());
        // And every later wait returns at once.
        let again = Instant::now();
        assert!(subscription.wait(Duration::from_secs(60)).is_empty());
        assert!(again.elapsed() < Duration::from_secs(30));
        closing.join().unwrap();
    }

    #[test]
    fn frames_match_the_contract() {
        assert_eq!(
            Event::topic(Topic::Agents).frame(),
            r#"{"t":"event","topic":"agents"}"#
        );
        assert_eq!(
            Event::for_workspace(Topic::Board, "ws-7qk2m9xb").frame(),
            r#"{"t":"event","topic":"board","workspace":"ws-7qk2m9xb"}"#
        );
        assert_eq!(Topic::parse("workspaces"), Some(Topic::Workspaces));
        assert_eq!(Topic::parse("detonate"), None);
    }
}
