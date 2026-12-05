//! Mail: what waits in an agent's inbox, the reports agents hand up, and
//! the file both are kept in so they survive a daemon restart (design 6.2).
//!
//! `<config>/workspaces/<id>/mail.jsonl` is append-only: one record when a
//! message is queued or a report made, one when a message's status changes.
//! Loading replays it (a line that is not a record - a write cut short by a
//! crash - is skipped and counted, [`MailBook::skipped_on_load`]); a file
//! past [`COMPACT_AT`] is rewritten as its current state when the workspace
//! is loaded, and again while it runs, whenever the file has grown past
//! twice what the last rewrite left (and at least [`COMPACT_AT`]).
//! Appending costs one locked write, so queuing a message stays inside the
//! request budget (design 7).
//!
//! **Bounded.** At most [`MAX_WAITING`] messages, and at most
//! [`MAX_WAITING_BYTES`] of text, wait for one agent. A message that would
//! pass either is refused - nothing is queued, nothing dropped - with an
//! error ([`io::ErrorKind::QuotaExceeded`], [`is_full`]) that names the rule
//! and says what to do. The briefing is exempt: one small message per start.
//!
//! Statuses: `undelivered` (waiting for the delivery rule), `typing` (the
//! daemon is typing it now), `delivered` (typed and the agent took it up),
//! `unconfirmed` (typed, and the agent did not say `working` within the
//! confirmation window: kept, shown, never retyped), `read` (handed to the
//! agent by `wait` instead), `cancelled` (its run ended, or its agent was
//! removed, before it could be typed). A message the daemon was typing when
//! it stopped loads as `unconfirmed`: it may have reached the prompt, and a
//! message is never typed twice.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::event_log::JsonlFile;
use crate::store::is_id;

/// Past this size the mail file is rewritten as its current state when it
/// is loaded.
pub const COMPACT_AT: u64 = 1024 * 1024;

/// The most settled (no longer waiting) messages kept per workspace, and the
/// most reports. Waiting messages are always kept.
pub const KEEP_SETTLED: usize = 1000;

/// The most messages that may wait (`undelivered` or `typing`) for one
/// agent. Mail waits while its agent is busy and is typed as one delivery
/// at its next free prompt; an honest team does not pile up hundreds.
pub const MAX_WAITING: usize = 500;

/// The most text, in bytes, that may wait for one agent: four of the
/// largest messages the protocol carries (a request line is at most 4 MiB).
pub const MAX_WAITING_BYTES: usize = 16 * 1024 * 1024;

/// Whether `error` is a refusal by [`MAX_WAITING`] or [`MAX_WAITING_BYTES`]
/// (its text says which, and what to do), not a failure to write.
pub fn is_full(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::QuotaExceeded
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MailStatus {
    Undelivered,
    Typing,
    Delivered,
    Unconfirmed,
    Read,
    Cancelled,
}

impl MailStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Undelivered => "undelivered",
            Self::Typing => "typing",
            Self::Delivered => "delivered",
            Self::Unconfirmed => "unconfirmed",
            Self::Read => "read",
            Self::Cancelled => "cancelled",
        }
    }

    /// Still to be typed (or being typed).
    pub fn is_waiting(self) -> bool {
        matches!(self, Self::Undelivered | Self::Typing)
    }
}

impl std::fmt::Display for MailStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.pad(self.as_str())
    }
}

/// How a message came to be in the inbox; decides its header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "via", rename_all = "kebab-case")]
pub enum Via {
    /// `send <agent>`: from the user or an agent above.
    Direct,
    /// `send "#channel"`.
    Channel { channel: String },
    /// A wire from `from` fired.
    Wire,
    /// `from` handed a report up.
    Report { blocked: bool },
    /// The daemon's briefing, put in the inbox when the agent's terminal is
    /// started (design 6.2): its role and its place in the team. Always
    /// typed alone, before anything else waiting, and never part of a run.
    Briefing,
}

/// One message in an inbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mail {
    /// Per workspace, from 1.
    pub id: u64,
    /// The agent it is for.
    pub to: String,
    /// `user` or an agent's name.
    pub from: String,
    #[serde(flatten)]
    pub via: Via,
    pub text: String,
    pub at_ms: u64,
    pub status: MailStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_at_ms: Option<u64>,
    /// Why the status is what it is, when that is worth saying.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The run it belongs to, if a run was going when it was queued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

impl Mail {
    /// The header it is typed under: `[from user]`, `[from #review ·
    /// developer]`, `[wire from developer]`, `[report from developer]`,
    /// `[briefing from <APP>]`.
    pub fn header(&self) -> String {
        match &self.via {
            Via::Direct => format!("[from {}]", self.from),
            Via::Channel { channel } => format!("[from #{channel} · {}]", self.from),
            Via::Wire => format!("[wire from {}]", self.from),
            Via::Report { blocked: false } => format!("[report from {}]", self.from),
            Via::Report { blocked: true } => format!("[report from {} · blocked]", self.from),
            Via::Briefing => format!("[briefing from {}]", self.from),
        }
    }
}

/// A report an agent handed up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// Per workspace, from 1.
    pub id: u64,
    pub from: String,
    /// The parent it went to, or `user`.
    pub to: String,
    pub text: String,
    pub blocked: bool,
    pub at_ms: u64,
    /// The message that carries it to the parent's prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

/// One line of the mail file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum MailRecord {
    Queued {
        mail: Mail,
    },
    Status {
        id: u64,
        status: MailStatus,
        at_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Report {
        report: Report,
    },
}

/// Where a workspace's mail lives. Refuses anything but a workspace id.
pub fn mail_path(config_dir: &Path, workspace: &str) -> io::Result<PathBuf> {
    if !is_id(workspace) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("'{workspace}' is not a workspace id"),
        ));
    }
    Ok(config_dir
        .join("workspaces")
        .join(workspace)
        .join("mail.jsonl"))
}

/// A workspace's messages and reports, in memory, and their file.
#[derive(Debug)]
pub struct MailBook {
    file: Option<JsonlFile>,
    mail: BTreeMap<u64, Mail>,
    reports: Vec<Report>,
    next_mail: u64,
    next_report: u64,
    /// Lines of the file that were not records when it was loaded.
    skipped: usize,
    /// The file's size as far as this book knows: what loading or the last
    /// rewrite left, plus every append since.
    file_bytes: u64,
    /// The size at which the file is rewritten next while running.
    compact_at: u64,
}

impl MailBook {
    /// A book with no file (tests).
    pub fn in_memory() -> Self {
        Self {
            file: None,
            mail: BTreeMap::new(),
            reports: Vec::new(),
            next_mail: 1,
            next_report: 1,
            skipped: 0,
            file_bytes: 0,
            compact_at: COMPACT_AT,
        }
    }

    /// How many lines of the file were skipped when it was loaded, because
    /// they were not records (a write cut short). For the daemon's log.
    pub fn skipped_on_load(&self) -> usize {
        self.skipped
    }

    /// Loads the workspace's mail file (an absent file is an empty book),
    /// turning a message left `typing` into `unconfirmed`, and compacts a
    /// large file.
    pub fn load(config_dir: &Path, workspace: &str) -> io::Result<Self> {
        let path = mail_path(config_dir, workspace)?;
        let file = JsonlFile::new(path.clone(), u64::MAX);
        let (records, skipped): (Vec<MailRecord>, usize) = file.read_counted()?;
        let mut book = Self::in_memory();
        book.skipped = skipped;
        book.file_bytes = std::fs::metadata(&path).map_or(0, |meta| meta.len());
        for record in records {
            book.replay(record);
        }
        let now = crate::now_ms();
        let interrupted: Vec<u64> = book
            .mail
            .values()
            .filter(|mail| mail.status == MailStatus::Typing)
            .map(|mail| mail.id)
            .collect();
        book.file = Some(file);
        for id in interrupted {
            book.set_status(
                id,
                MailStatus::Unconfirmed,
                now,
                Some("the daemon stopped while typing it; it is not typed again".to_owned()),
            )?;
        }
        book.trim();
        if std::fs::metadata(&path).is_ok_and(|meta| meta.len() >= COMPACT_AT) {
            book.compact()?;
        }
        book.compact_at = next_compaction(book.file_bytes);
        Ok(book)
    }

    fn replay(&mut self, record: MailRecord) {
        match record {
            MailRecord::Queued { mail } => {
                self.next_mail = self.next_mail.max(mail.id + 1);
                self.mail.insert(mail.id, mail);
            }
            MailRecord::Status {
                id,
                status,
                at_ms,
                note,
            } => {
                if let Some(mail) = self.mail.get_mut(&id) {
                    mail.status = status;
                    mail.status_at_ms = Some(at_ms);
                    mail.note = note;
                }
            }
            MailRecord::Report { report } => {
                self.next_report = self.next_report.max(report.id + 1);
                self.reports.push(report);
            }
        }
    }

    fn write(&mut self, record: &MailRecord) -> io::Result<()> {
        if let Some(file) = &self.file {
            self.file_bytes += file.append_len(record)?;
        }
        Ok(())
    }

    /// Called once the book holds what was just written: rewrites a file
    /// that has grown past [`MailBook::compact_at`]. The record is already
    /// safe in the file, so a rewrite that fails is not the caller's error;
    /// it is tried again once the file has grown by [`COMPACT_AT`] more.
    fn maybe_compact(&mut self) {
        if self.file.is_none() || self.file_bytes < self.compact_at {
            return;
        }
        self.trim();
        match self.compact() {
            Ok(()) => self.compact_at = next_compaction(self.file_bytes),
            Err(_) => self.compact_at = self.file_bytes.saturating_add(COMPACT_AT),
        }
    }

    /// Rewrites the file as the book's current state.
    fn compact(&mut self) -> io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let mut text = Vec::new();
        for mail in self.mail.values() {
            serde_json::to_writer(&mut text, &MailRecord::Queued { mail: mail.clone() })
                .map_err(io::Error::other)?;
            text.push(b'\n');
        }
        for report in &self.reports {
            serde_json::to_writer(
                &mut text,
                &MailRecord::Report {
                    report: report.clone(),
                },
            )
            .map_err(io::Error::other)?;
            text.push(b'\n');
        }
        crate::fs_util::atomic_write(file.path(), &text)?;
        self.file_bytes = text.len() as u64;
        Ok(())
    }

    /// Whether `bytes` more of text may wait for `to` ([`MAX_WAITING`],
    /// [`MAX_WAITING_BYTES`]): `Err` is the refusal, said for the sender.
    /// Asked by [`MailBook::queue`]; a caller that queues one message to
    /// several agents asks first for each, so it queues all or none.
    pub fn room_for(&self, to: &str, bytes: usize) -> Result<(), String> {
        let (count, waiting) = self
            .inbox(to)
            .filter(|mail| mail.status.is_waiting())
            .fold((0_usize, 0_usize), |(count, total), mail| {
                (count + 1, total + mail.text.len())
            });
        let app = crate::APP;
        if count >= MAX_WAITING {
            return Err(format!(
                "'{to}' already has {count} messages waiting, the most that may wait for one \
                 agent ({MAX_WAITING}); nothing was queued. Wait until '{to}' has taken what \
                 waits (`{app} status {to}` shows its inbox), or send fewer messages"
            ));
        }
        if waiting.saturating_add(bytes) > MAX_WAITING_BYTES {
            return Err(format!(
                "'{to}' already has {} KiB of messages waiting, and this one ({} KiB) would pass \
                 the most that may wait for one agent ({} MiB); nothing was queued. Wait until \
                 '{to}' has taken what waits (`{app} status {to}` shows its inbox), or put the \
                 text in a file and send its path",
                waiting / 1024,
                bytes.div_ceil(1024),
                MAX_WAITING_BYTES / 1024 / 1024
            ));
        }
        Ok(())
    }

    /// Keeps every waiting message and the newest settled ones.
    fn trim(&mut self) {
        let settled: Vec<u64> = self
            .mail
            .values()
            .filter(|mail| !mail.status.is_waiting())
            .map(|mail| mail.id)
            .collect();
        if settled.len() > KEEP_SETTLED {
            for id in &settled[..settled.len() - KEEP_SETTLED] {
                self.mail.remove(id);
            }
        }
        if self.reports.len() > KEEP_SETTLED {
            let excess = self.reports.len() - KEEP_SETTLED;
            self.reports.drain(..excess);
        }
    }

    /// Queues a message: assigns its id, writes it, keeps it. Refused
    /// ([`is_full`]) when it would pass what may wait for its agent.
    pub fn queue(&mut self, mut mail: Mail) -> io::Result<u64> {
        if mail.via != Via::Briefing {
            self.room_for(&mail.to, mail.text.len())
                .map_err(|refusal| io::Error::new(io::ErrorKind::QuotaExceeded, refusal))?;
        }
        mail.id = self.next_mail;
        mail.status = MailStatus::Undelivered;
        let id = mail.id;
        self.write(&MailRecord::Queued { mail: mail.clone() })?;
        self.next_mail += 1;
        self.mail.insert(id, mail);
        if self.mail.len() > KEEP_SETTLED * 2 {
            self.trim();
        }
        self.maybe_compact();
        Ok(id)
    }

    /// Records a report: assigns its id, writes it, keeps it.
    pub fn report(&mut self, mut report: Report) -> io::Result<u64> {
        report.id = self.next_report;
        let id = report.id;
        self.write(&MailRecord::Report {
            report: report.clone(),
        })?;
        self.next_report += 1;
        self.reports.push(report);
        if self.reports.len() > KEEP_SETTLED * 2 {
            self.trim();
        }
        self.maybe_compact();
        Ok(id)
    }

    /// Changes a message's status and writes the change. Unknown ids are
    /// ignored.
    pub fn set_status(
        &mut self,
        id: u64,
        status: MailStatus,
        at_ms: u64,
        note: Option<String>,
    ) -> io::Result<()> {
        let Some(mail) = self.mail.get_mut(&id) else {
            return Ok(());
        };
        mail.status = status;
        mail.status_at_ms = Some(at_ms);
        mail.note.clone_from(&note);
        self.write(&MailRecord::Status {
            id,
            status,
            at_ms,
            note,
        })?;
        self.maybe_compact();
        Ok(())
    }

    pub fn get(&self, id: u64) -> Option<&Mail> {
        self.mail.get(&id)
    }

    /// Every message for `agent`, oldest first.
    pub fn inbox<'a>(&'a self, agent: &'a str) -> impl Iterator<Item = &'a Mail> + 'a {
        self.mail.values().filter(move |mail| mail.to == agent)
    }

    /// The messages waiting to be typed into `agent`, oldest first.
    pub fn waiting(&self, agent: &str) -> Vec<Mail> {
        self.inbox(agent)
            .filter(|mail| mail.status == MailStatus::Undelivered)
            .cloned()
            .collect()
    }

    pub fn all_mail(&self) -> impl Iterator<Item = &Mail> {
        self.mail.values()
    }

    pub fn reports(&self) -> &[Report] {
        &self.reports
    }

    /// A report's status: its message's, or `for-user` when it went to the
    /// user.
    pub fn report_status(&self, report: &Report) -> String {
        match report.mail.and_then(|id| self.mail.get(&id)) {
            Some(mail) => mail.status.as_str().to_owned(),
            None if report.to == "user" => "for-user".to_owned(),
            // *(step 5)* Handed to the built-in top agent, which has no
            // inbox: its brain was asked instead.
            None if report.mail.is_none() => "for-conductor".to_owned(),
            None => "gone".to_owned(),
        }
    }
}

/// The size at which a file that is `size` now is rewritten next: twice
/// that, and at least [`COMPACT_AT`], so a file that is mostly waiting mail
/// is not rewritten on every append.
fn next_compaction(size: u64) -> u64 {
    size.saturating_mul(2).max(COMPACT_AT)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WS: &str = "ws-7qk2m9xb";

    fn mail(to: &str, text: &str) -> Mail {
        Mail {
            id: 0,
            to: to.to_owned(),
            from: "user".to_owned(),
            via: Via::Direct,
            text: text.to_owned(),
            at_ms: 1,
            status: MailStatus::Undelivered,
            status_at_ms: None,
            note: None,
            run: None,
        }
    }

    #[test]
    fn headers_say_where_a_message_came_from() {
        let mut m = mail("dev", "x");
        assert_eq!(m.header(), "[from user]");
        m.via = Via::Channel {
            channel: "review".into(),
        };
        m.from = "developer".into();
        assert_eq!(m.header(), "[from #review · developer]");
        m.via = Via::Wire;
        assert_eq!(m.header(), "[wire from developer]");
        m.via = Via::Report { blocked: false };
        assert_eq!(m.header(), "[report from developer]");
        m.via = Via::Briefing;
        m.from = crate::APP.into();
        assert_eq!(m.header(), format!("[briefing from {}]", crate::APP));
    }

    #[test]
    fn mail_and_its_statuses_survive_a_reload() {
        let temp = tempfile::tempdir().unwrap();
        let mut book = MailBook::load(temp.path(), WS).unwrap();
        let first = book.queue(mail("dev", "one")).unwrap();
        let second = book.queue(mail("dev", "two")).unwrap();
        let third = book.queue(mail("lead", "three")).unwrap();
        assert_eq!((first, second, third), (1, 2, 3));
        book.set_status(first, MailStatus::Delivered, 5, None)
            .unwrap();
        book.set_status(second, MailStatus::Typing, 6, None)
            .unwrap();
        book.report(Report {
            id: 0,
            from: "dev".into(),
            to: "lead".into(),
            text: "done".into(),
            blocked: false,
            at_ms: 7,
            mail: Some(third),
            run: None,
        })
        .unwrap();
        drop(book);

        let mut book = MailBook::load(temp.path(), WS).unwrap();
        assert_eq!(book.get(first).unwrap().status, MailStatus::Delivered);
        // Interrupted while typing: never typed again.
        let interrupted = book.get(second).unwrap();
        assert_eq!(interrupted.status, MailStatus::Unconfirmed);
        assert!(interrupted.note.as_deref().unwrap().contains("not typed"));
        assert_eq!(book.waiting("lead").len(), 1);
        assert!(book.waiting("dev").is_empty());
        assert_eq!(book.reports().len(), 1);
        assert_eq!(book.report_status(&book.reports()[0]), "undelivered");
        // Ids continue where they stopped.
        assert_eq!(book.queue(mail("dev", "four")).unwrap(), 4);
        let reloaded = MailBook::load(temp.path(), WS).unwrap();
        assert_eq!(reloaded.waiting("dev").len(), 1);
    }

    #[test]
    fn a_large_file_is_compacted_on_load_without_losing_waiting_mail() {
        let temp = tempfile::tempdir().unwrap();
        let mut book = MailBook::load(temp.path(), WS).unwrap();
        let waiting = book.queue(mail("lead", "keep me")).unwrap();
        let big = "x".repeat(2048);
        for _ in 0..600 {
            let id = book.queue(mail("dev", &big)).unwrap();
            book.set_status(id, MailStatus::Delivered, 1, None).unwrap();
        }
        drop(book);
        let path = mail_path(temp.path(), WS).unwrap();
        let before = std::fs::metadata(&path).unwrap().len();
        assert!(before >= COMPACT_AT);
        let book = MailBook::load(temp.path(), WS).unwrap();
        let after = std::fs::metadata(&path).unwrap().len();
        assert!(after < before, "{after} >= {before}");
        assert_eq!(book.waiting("lead")[0].id, waiting);
        let again = MailBook::load(temp.path(), WS).unwrap();
        assert_eq!(again.waiting("lead").len(), 1);
        assert_eq!(again.all_mail().count(), book.all_mail().count());
    }

    #[test]
    fn a_torn_tail_loads_and_the_next_message_is_kept() {
        let temp = tempfile::tempdir().unwrap();
        let mut book = MailBook::load(temp.path(), WS).unwrap();
        let first = book.queue(mail("dev", "先修解析器")).unwrap();
        let cancelled = book.queue(mail("dev", "取消這個")).unwrap();
        drop(book);
        // A crash cuts a status record inside a Chinese character, with no
        // newline after it.
        let path = mail_path(temp.path(), WS).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(
            &mut file,
            b"{\"kind\":\"status\",\"id\":1,\"note\":\"\xe5\x85",
        )
        .unwrap();
        drop(file);

        let mut book = MailBook::load(temp.path(), WS).expect("a torn line is not fatal");
        assert_eq!(book.skipped_on_load(), 1);
        assert_eq!(book.waiting("dev").len(), 2);
        // The next record is not glued to the fragment: the cancel holds.
        book.set_status(cancelled, MailStatus::Cancelled, 9, None)
            .unwrap();
        let book = MailBook::load(temp.path(), WS).unwrap();
        assert_eq!(book.skipped_on_load(), 1);
        assert_eq!(book.get(cancelled).unwrap().status, MailStatus::Cancelled);
        let waiting: Vec<u64> = book.waiting("dev").iter().map(|mail| mail.id).collect();
        assert_eq!(waiting, [first]);
    }

    #[test]
    fn waiting_mail_is_bounded_and_the_sender_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let mut book = MailBook::load(temp.path(), WS).unwrap();
        for index in 0..MAX_WAITING {
            book.queue(mail("lead", &format!("done {index}"))).unwrap();
        }
        let path = mail_path(temp.path(), WS).unwrap();
        let before = std::fs::metadata(&path).unwrap().len();
        let refused = book.queue(mail("lead", "one more")).unwrap_err();
        assert!(is_full(&refused), "{refused}");
        let text = refused.to_string();
        assert!(text.contains("500") && text.contains("'lead'"), "{text}");
        assert!(text.contains("nothing was queued"), "{text}");
        assert!(text.contains("status lead"), "says what to do: {text}");
        // Nothing written, nothing kept, no id spent.
        assert_eq!(std::fs::metadata(&path).unwrap().len(), before);
        assert_eq!(book.waiting("lead").len(), MAX_WAITING);
        // Another agent's inbox is its own.
        book.queue(mail("dev", "fine")).unwrap();
        // The briefing is never refused.
        let mut briefing = mail("lead", "your role");
        briefing.via = Via::Briefing;
        let briefing = book.queue(briefing).unwrap();
        // Once one is taken (and the briefing, which waits too), there is
        // room again.
        let first = book.waiting("lead")[0].id;
        for id in [first, briefing] {
            book.set_status(id, MailStatus::Delivered, 2, None).unwrap();
        }
        book.queue(mail("lead", "one more")).unwrap();
        assert!(book.room_for("lead", 1).is_err());

        // The bytes: a few large messages, then one that would pass.
        let mut book = MailBook::in_memory();
        let big = "x".repeat(MAX_WAITING_BYTES / 4);
        for _ in 0..4 {
            book.queue(mail("rev", &big)).unwrap();
        }
        let refused = book.queue(mail("rev", "y")).unwrap_err();
        assert!(is_full(&refused));
        assert!(refused.to_string().contains("16 MiB"), "{refused}");
        assert!(refused.to_string().contains("file"), "{refused}");
        assert!(book.room_for("other", MAX_WAITING_BYTES).is_ok());
        assert!(book.room_for("other", MAX_WAITING_BYTES + 1).is_err());
    }

    #[test]
    fn a_growing_file_is_compacted_while_running() {
        let temp = tempfile::tempdir().unwrap();
        let mut book = MailBook::load(temp.path(), WS).unwrap();
        let path = mail_path(temp.path(), WS).unwrap();
        let waiting = book.queue(mail("lead", "keep me")).unwrap();
        let big = "x".repeat(4096);
        let mut largest = 0;
        // Far more than the threshold goes through the file, settled as it
        // goes; nothing reloads the book.
        for _ in 0..2000 {
            let id = book.queue(mail("dev", &big)).unwrap();
            book.set_status(id, MailStatus::Delivered, 1, None).unwrap();
            largest = largest.max(std::fs::metadata(&path).unwrap().len());
        }
        // 2000 x 4 KiB passed through; the file never held much more than
        // the settled mail kept (1000 x 4 KiB) twice over.
        assert!(largest < 3 * COMPACT_AT + 8 * 1024 * 1024, "{largest}");
        let now = std::fs::metadata(&path).unwrap().len();
        assert!(now < 2000 * 4096, "{now}");
        // What the file says is what the book holds.
        let again = MailBook::load(temp.path(), WS).unwrap();
        assert_eq!(again.skipped_on_load(), 0);
        assert_eq!(again.waiting("lead")[0].id, waiting);
        // (The book may hold a few more settled ones than a reload keeps.)
        assert!(again.all_mail().count() >= KEEP_SETTLED);
        for kept in again.all_mail() {
            assert_eq!(book.get(kept.id), Some(kept));
        }
        assert_eq!(book.queue(mail("dev", "next")).unwrap(), 2002);
    }

    #[test]
    fn a_bad_workspace_id_never_becomes_a_path() {
        let temp = tempfile::tempdir().unwrap();
        assert!(MailBook::load(temp.path(), "../x").is_err());
    }
}
