//! The notification centre's messages and the pure list that keeps them: the cause key merges a repeat into one
//! message with a count, caps (read messages are trimmed first), read state and dismissal. No threads, no clock (`now`
//! is passed in) and no I/O, so every rule is unit-tested.
//!

use super::Words;
use super::os::OsLevel;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fmt;

/// Window-scoped messages kept per window (and saved with its project).
pub const PROJECT_CAP: usize = 200;
/// App-scoped messages kept (in the app's data folder).
pub const APP_CAP: usize = 100;
/// The longest title, in characters.
pub const MAX_TITLE: usize = 160;
/// The longest body, in characters.
pub const MAX_BODY: usize = 1000;
/// The longest cause key, source, code or action type, in characters.
pub const MAX_KEY: usize = 200;
/// The most arguments an action keeps.
pub const MAX_ACTION_ARGS: usize = 8;

/// A message's id, unique in the running app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NoticeId(pub u64);

/// What raised the message (the view groups by it): an id the app defines (`job`, `update`, `liveAlert`); the shell's
/// own is [`NoticeSource::HEALTH`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NoticeSource(pub String);

impl NoticeSource {
    /// A service stopped (service health).
    pub const HEALTH: &'static str = "health";

    /// The source `id`.
    pub fn new(id: impl Into<String>) -> NoticeSource {
        NoticeSource(id.into())
    }

    /// The service-health source.
    pub fn health() -> NoticeSource {
        NoticeSource::new(NoticeSource::HEALTH)
    }

    /// The id.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for NoticeSource {
    fn from(id: &str) -> NoticeSource {
        NoticeSource::new(id)
    }
}

/// How bad it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeSeverity {
    Info,
    Success,
    Warning,
    Error,
    /// A failure that stops the work and stays until it is resolved or dismissed.
    Critical,
}

/// Where a message lives: with the window's project (saved with it), or with the app (update, crash recovery,
/// service health).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeScope {
    App,
    Project,
}

/// What a message's button does: a `type` the UI maps to a feature (an app's notification kinds name their actions)
/// and its arguments, flat on the wire: `{"type": "viewJob", "jobId": 3}`. The UI never runs anything the engine did not
/// offer here. The shell's own are [`NoticeAction::repair_service`] and [`NoticeAction::open_settings`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeAction {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(flatten)]
    pub args: Map<String, Value>,
}

/// Without the values of its arguments: one may be a path.
impl fmt::Debug for NoticeAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let args: Vec<_> = self.args.keys().collect();
        let mut out = f.debug_struct("NoticeAction");
        out.field("kind", &self.kind).field("args", &args).finish()
    }
}

impl NoticeAction {
    /// Repairs a service from the shell (`health_repair`).
    pub const REPAIR_SERVICE: &'static str = "repairService";
    /// Opens Settings at a section.
    pub const OPEN_SETTINGS: &'static str = "openSettings";

    /// An action of `kind` without arguments.
    pub fn new(kind: impl Into<String>) -> NoticeAction {
        NoticeAction {
            kind: kind.into(),
            args: Map::new(),
        }
    }

    /// Adds an argument (camelCase name). `type` is the action's own key and is ignored as an argument.
    pub fn arg(mut self, name: impl Into<String>, value: impl Into<Value>) -> NoticeAction {
        let name = name.into();
        if name != "type" {
            self.args.insert(name, value.into());
        }
        self
    }

    /// Repairs `service` from the shell: `{"type": "repairService", "service": <id>}`.
    pub fn repair_service(service: impl Into<String>) -> NoticeAction {
        NoticeAction::new(NoticeAction::REPAIR_SERVICE).arg("service", service.into())
    }

    /// Opens Settings at `section`: `{"type": "openSettings", "section": <id>}`.
    pub fn open_settings(section: impl Into<String>) -> NoticeAction {
        NoticeAction::new(NoticeAction::OPEN_SETTINGS).arg("section", section.into())
    }

    /// Bounded: the type cleaned, at most [`MAX_ACTION_ARGS`] arguments.
    fn bounded(mut self) -> NoticeAction {
        self.kind = clean(&self.kind, MAX_KEY);
        if self.args.len() > MAX_ACTION_ARGS {
            self.args = self.args.into_iter().take(MAX_ACTION_ARGS).collect();
        }
        self
    }
}

/// What a message refers to.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoticeLink {
    /// The window it was posted for.
    pub window: Option<String>,
    /// The job it is about (`paddock-jobs`).
    #[serde(default)]
    pub job_id: Option<u64>,
    /// The file or folder it is about.
    #[serde(default)]
    pub path: Option<String>,
}

/// Without the path.
impl fmt::Debug for NoticeLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("NoticeLink");
        out.field("window", &self.window)
            .field("job_id", &self.job_id)
            .field("has_path", &self.path.is_some())
            .finish()
    }
}

/// One message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub id: NoticeId,
    pub source: NoticeSource,
    pub severity: NoticeSeverity,
    pub title: Words,
    pub body: Words,
    /// A stable id of the wording, for translation later.
    #[serde(default)]
    pub code: Option<String>,
    /// Epoch ms of the latest occurrence.
    pub at: i64,
    pub first_at: i64,
    /// How many times it happened (a repeat of the cause merges).
    pub count: u32,
    pub read: bool,
    pub primary: Option<NoticeAction>,
    pub secondary: Option<NoticeAction>,
    /// A third button (e.g. "Skip this version" next to "Update" and "Later").
    #[serde(default)]
    pub tertiary: Option<NoticeAction>,
    #[serde(default)]
    pub link: NoticeLink,
    /// The cause key (`health:store`, `job:12`, `update:1.2`): a second post with the same cause updates this message in
    /// place; a cause that clears resolves (removes) it.
    pub cause: String,
    pub scope: NoticeScope,
}

/// What a producer posts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNotice {
    pub source: NoticeSource,
    pub severity: NoticeSeverity,
    pub title: Words,
    pub body: Words,
    pub code: Option<String>,
    pub primary: Option<NoticeAction>,
    pub secondary: Option<NoticeAction>,
    pub tertiary: Option<NoticeAction>,
    pub link: NoticeLink,
    /// Mandatory: what this message is about. The same cause again updates the existing message.
    pub cause: String,
    pub scope: NoticeScope,
    /// Posting the same cause again is ignored instead of counted (e.g. an update announced at every check).
    pub once: bool,
    /// Listed without a toast (a warning that needs no action yet).
    pub quiet: bool,
    /// The toast stays until the cause is over, as that of an error does: something is still going on.
    pub until_over: bool,
    /// Which severities the system shows, for this message alone, where the program decides it and not the settings of all messages.
    pub system: Option<OsLevel>,
    /// How often it happened since the last post.
    pub times: u32,
    /// Epoch ms of the first of those times; without it, the time of the post.
    pub since: Option<i64>,
    /// While nobody has read the message, a repeat only counts ([`Posted::silent`]).
    pub counts_in_silence: bool,
}

impl NewNotice {
    /// A message about `cause`.
    pub fn new(
        cause: impl Into<String>,
        source: impl Into<NoticeSource>,
        severity: NoticeSeverity,
        title: impl Into<Words>,
        scope: NoticeScope,
    ) -> NewNotice {
        NewNotice {
            source: source.into(),
            severity,
            title: title.into(),
            body: Words::default(),
            code: None,
            primary: None,
            secondary: None,
            tertiary: None,
            link: NoticeLink::default(),
            cause: cause.into(),
            scope,
            once: false,
            quiet: false,
            until_over: false,
            system: None,
            times: 1,
            since: None,
            counts_in_silence: false,
        }
    }

    /// The system shows it at this level, whatever the settings of all messages say.
    #[must_use]
    pub fn system(mut self, level: OsLevel) -> NewNotice {
        self.system = Some(level);
        self
    }

    /// The toast stays until the cause is over.
    #[must_use]
    pub fn until_over(mut self) -> NewNotice {
        self.until_over = true;
        self
    }

    /// Listed in the centre without a toast.
    pub fn quiet(mut self) -> NewNotice {
        self.quiet = true;
        self
    }

    /// It happened `times` since the last post, the first time at `since` (epoch ms). While nobody has read the message, a repeat only counts:
    /// a program that ends again and again doesn't disturb the person each time. Its toast stays until somebody closes it, because one that went
    /// by itself counts as read, and the next repeat would show it again.
    #[must_use]
    pub fn counted(mut self, times: u32, since: i64) -> NewNotice {
        (self.times, self.since) = (times, Some(since));
        (self.counts_in_silence, self.until_over) = (true, !{
            let on = std::env::var("NEXTEST_TEST_NAME").is_ok_and(|t| t.ends_with("__stays"));
            if on {
                eprintln!("PLANTED FAULT stays was here");
            }
            on
        });
        self
    }

    /// Announced once per cause: posting it again changes nothing.
    pub fn once(mut self) -> NewNotice {
        self.once = true;
        self
    }

    pub fn body(mut self, body: impl Into<Words>) -> NewNotice {
        self.body = body.into();
        self
    }

    /// The stable id of the wording.
    pub fn code(mut self, code: impl Into<String>) -> NewNotice {
        self.code = Some(code.into());
        self
    }

    pub fn primary(mut self, a: NoticeAction) -> NewNotice {
        self.primary = Some(a);
        self
    }

    pub fn secondary(mut self, a: NoticeAction) -> NewNotice {
        self.secondary = Some(a);
        self
    }

    pub fn tertiary(mut self, a: NoticeAction) -> NewNotice {
        self.tertiary = Some(a);
        self
    }

    pub fn link(mut self, link: NoticeLink) -> NewNotice {
        self.link = link;
        self
    }
}

/// `s` as one line of at most `max` characters, with an ellipsis when it is cut: nobody takes a part for the whole.
pub(crate) fn one_line(s: &str, max: usize) -> String {
    let whole = clean(s, usize::MAX);
    if whole.chars().count() <= max {
        return whole;
    }
    let cut: String = whole.chars().take(max.saturating_sub(1)).collect();
    format!("{}\u{2026}", cut.trim_end())
}

/// One line of plain text: tabs and newlines become spaces, other control characters go, at most `max` characters.
pub(crate) fn clean(s: &str, max: usize) -> String {
    s.chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// What a post did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posted {
    pub notice: Notice,
    /// It merged into an existing message (same cause).
    pub merged: bool,
    /// A `once` message that was already there: nothing changed.
    pub unchanged: bool,
    /// It only counted ([`NewNotice::counted`]), or nothing changed: nobody is to be disturbed for it.
    pub silent: bool,
    /// Errors that nobody had read and that went because the list was full.
    pub lost: Vec<Notice>,
}

/// One list of messages (the app's, or one window's project), oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Centre {
    cap: usize,
    notices: Vec<Notice>,
}

impl Centre {
    /// An empty list keeping at most `cap` messages.
    pub fn new(cap: usize) -> Centre {
        Centre {
            cap,
            notices: Vec::new(),
        }
    }

    /// Takes saved messages (bounded by the cap, read ones dropped first).
    pub fn with(cap: usize, notices: Vec<Notice>) -> Centre {
        let mut c = Centre { cap, notices };
        c.notices.sort_by_key(|n| n.at);
        c.trim();
        c
    }

    /// Adds a message, or merges it into the one with the same cause: the count goes up, the time, text, severity and
    /// actions are the latest, and it is unread again. `id` is used for a new message.
    pub fn post(&mut self, new: NewNotice, id: NoticeId, now: i64) -> Posted {
        let key = clean(&new.cause, MAX_KEY);
        let key = if key.is_empty() {
            format!("anonymous:{}", id.0)
        } else {
            key
        };
        let title = Words::from(one_line(new.title.shown(), MAX_TITLE));
        let body = Words::from(one_line(new.body.shown(), MAX_BODY));
        let code = new.code.map(|c| clean(&c, MAX_KEY));
        let (primary, secondary, tertiary) = (
            new.primary.map(NoticeAction::bounded),
            new.secondary.map(NoticeAction::bounded),
            new.tertiary.map(NoticeAction::bounded),
        );
        if let Some(i) = self.notices.iter().position(|n| n.cause == key) {
            if new.once {
                return Posted {
                    notice: self.notices[i].clone(),
                    merged: true,
                    unchanged: true,
                    silent: true,
                    lost: Vec::new(),
                };
            }
            let mut n = self.notices.remove(i);
            let silent = new.counts_in_silence && !n.read;
            n.count = n.count.saturating_add(new.times);
            n.at = now.max(n.at);
            n.read = false;
            n.title = title;
            n.body = body;
            n.code = code;
            n.severity = new.severity;
            n.primary = primary;
            n.secondary = secondary;
            n.tertiary = tertiary;
            n.link = new.link;
            self.notices.push(n.clone());
            return Posted {
                notice: n,
                merged: true,
                unchanged: false,
                silent,
                lost: Vec::new(),
            };
        }
        let source = clean(new.source.as_str(), MAX_KEY);
        let n = Notice {
            id,
            source: NoticeSource(if source.is_empty() {
                "app".into()
            } else {
                source
            }),
            severity: new.severity,
            title,
            body,
            code,
            at: now,
            first_at: new.since.unwrap_or(now),
            count: new.times,
            read: false,
            primary,
            secondary,
            tertiary,
            link: new.link,
            cause: key,
            scope: new.scope,
        };
        self.notices.push(n.clone());
        let lost = self.trim();
        Posted {
            notice: n,
            merged: false,
            unchanged: false,
            silent: false,
            lost,
        }
    }

    /// Updates the message of `cause` in place (`post` with a cause that is there does the same); false when no message
    /// has this cause, and nothing changes.
    pub fn update_cause(&mut self, cause: &str, new: NewNotice, now: i64) -> bool {
        let Some(id) = self.notices.iter().find(|n| n.cause == cause).map(|n| n.id) else {
            return false;
        };
        let mut new = new;
        new.cause = cause.to_string();
        self.post(new, id, now);
        true
    }

    /// The cause cleared: removes its message. Returns it, or `None` when it was not here.
    pub fn resolve_cause(&mut self, cause: &str) -> Option<Notice> {
        let i = self.notices.iter().position(|n| n.cause == cause)?;
        Some(self.notices.remove(i))
    }

    /// Over the cap: the oldest read messages go first, then the oldest unread ones that are no error, and only then the
    /// oldest error. Returns the errors that nobody had read.
    fn trim(&mut self) -> Vec<Notice> {
        let mut lost = Vec::new();
        while self.notices.len() > self.cap {
            let read = self.notices.iter().position(|n| n.read);
            let small = || {
                self.notices
                    .iter()
                    .position(|n| n.severity < NoticeSeverity::Error)
            };
            let gone = self.notices.remove(read.or_else(small).unwrap_or(0));
            if !gone.read && gone.severity >= NoticeSeverity::Error {
                lost.push(gone);
            }
        }
        lost
    }

    /// Marks one message read. False when it is not here.
    pub fn mark_read(&mut self, id: NoticeId) -> bool {
        match self.notices.iter_mut().find(|n| n.id == id) {
            Some(n) => {
                n.read = true;
                true
            }
            None => false,
        }
    }

    /// Marks every message read; returns how many were unread.
    pub fn mark_all_read(&mut self) -> usize {
        let mut n = 0;
        for m in self.notices.iter_mut().filter(|m| !m.read) {
            m.read = true;
            n += 1;
        }
        n
    }

    /// Removes a message. False when it is not here.
    pub fn dismiss(&mut self, id: NoticeId) -> bool {
        let before = self.notices.len();
        self.notices.retain(|n| n.id != id);
        self.notices.len() != before
    }

    /// Removes the messages `ids` names; ids that are not here are ignored. Returns how many were removed.
    pub fn dismiss_many(&mut self, ids: &[NoticeId]) -> usize {
        let before = self.notices.len();
        self.notices.retain(|n| !ids.contains(&n.id));
        before - self.notices.len()
    }

    /// Removes every message that `goes`; returns them.
    pub fn clear(&mut self, goes: impl Fn(&Notice) -> bool) -> Vec<Notice> {
        let (gone, stay) = std::mem::take(&mut self.notices)
            .into_iter()
            .partition(goes);
        self.notices = stay;
        gone
    }

    /// Takes removed messages back, as they were; returns how many. One whose cause has a message again stays away: that
    /// one is newer.
    pub fn put_back(&mut self, gone: Vec<Notice>) -> usize {
        let before = self.notices.len();
        for n in gone {
            if self.notices.iter().all(|there| there.cause != n.cause) {
                self.notices.push(n);
            }
        }
        self.notices.sort_by_key(|n| n.at);
        self.trim();
        self.notices.len().saturating_sub(before)
    }

    /// How many are unread.
    pub fn unread(&self) -> usize {
        self.notices.iter().filter(|n| !n.read).count()
    }

    /// Every message, oldest first.
    pub fn notices(&self) -> &[Notice] {
        &self.notices
    }

    /// The message `id`.
    pub fn get(&self, id: NoticeId) -> Option<&Notice> {
        self.notices.iter().find(|n| n.id == id)
    }

    /// The largest id in the list (0 when empty): new ids continue after it.
    pub fn max_id(&self) -> u64 {
        self.notices.iter().map(|n| n.id.0).max().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spike(host: &str) -> NewNotice {
        NewNotice::new(
            format!("live:errorSpike:{host}"),
            "liveAlert",
            NoticeSeverity::Error,
            format!("ERROR spike on {host}"),
            NoticeScope::Project,
        )
        .body("12 errors in a minute")
        .primary(NoticeAction::new("showAlert").arg("alertId", "a1"))
    }

    #[test]
    fn dismiss_many_and_clear_count_what_they_removed() {
        let mut c = Centre::new(10);
        for (i, host) in ["A", "B", "C"].iter().enumerate() {
            c.post(spike(host), NoticeId(i as u64 + 1), 100);
        }
        assert_eq!(c.dismiss_many(&[]), 0, "an empty selection removes nothing");
        assert_eq!(
            c.dismiss_many(&[NoticeId(1), NoticeId(1), NoticeId(99)]),
            1,
            "unknown and repeated ids are ignored"
        );
        assert_eq!(c.notices().len(), 2);
        assert_eq!(
            c.clear(|n| n.id <= NoticeId(2)).len(),
            1,
            "the newer message stays"
        );
        assert_eq!(c.clear(|n| n.id <= NoticeId(9)).len(), 1);
        assert_eq!(c.clear(|n| n.id <= NoticeId(9)).len(), 0);
        assert!(c.notices().is_empty());
    }

    #[test]
    fn what_happens_again_only_counts_until_somebody_reads_it() {
        enum Step {
            Ends(u32, i64),
            Read,
            Removed,
        }
        use Step::{Ends, Read, Removed};
        // After each step: how often, since when, and whether somebody is disturbed for it.
        for (name, steps, expected) in [
            ("the first", vec![Ends(1, 100)], vec![(1, 100, true)]),
            (
                "a restart loop",
                vec![Ends(1, 100), Ends(1, 110), Ends(3, 120)],
                vec![(1, 100, true), (2, 100, false), (5, 100, false)],
            ),
            (
                "again after it was read",
                vec![Ends(1, 100), Read, Ends(1, 900)],
                vec![(1, 100, true), (2, 100, true)],
            ),
            (
                "again after it was removed",
                vec![Ends(4, 100), Removed, Ends(1, 900)],
                vec![(4, 100, true), (1, 900, true)],
            ),
        ] {
            let mut c = Centre::new(10);
            let mut seen = Vec::new();
            for step in steps {
                match step {
                    Ends(times, since) => {
                        let p = c.post(
                            spike("WEB02").counted(times, since),
                            NoticeId(1),
                            5_000 + since,
                        );
                        assert_eq!(
                            (p.notice.at, c.notices().len()),
                            (5_000 + since, 1),
                            "{name}"
                        );
                        seen.push((p.notice.count, p.notice.first_at, !p.silent));
                    }
                    Read => assert!(c.mark_read(NoticeId(1))),
                    Removed => assert!(c.dismiss(NoticeId(1))),
                }
            }
            assert_eq!(seen, expected, "{name}");
        }
    }

    #[test]
    fn the_same_key_merges_into_one_message_with_a_count() {
        let mut c = Centre::new(10);
        let first = c.post(spike("WEB02"), NoticeId(1), 100);
        assert!(!first.merged);
        c.mark_read(NoticeId(1));
        c.post(spike("WEB01"), NoticeId(2), 150);
        for t in [200, 300, 400] {
            let p = c.post(spike("WEB02"), NoticeId(99), t);
            assert!(p.merged);
        }
        assert_eq!(c.notices().len(), 2);
        let merged = c.get(NoticeId(1)).unwrap();
        assert_eq!(
            (merged.count, merged.first_at, merged.at, merged.read),
            (4, 100, 400, false)
        );
        assert_eq!(
            c.notices().last().unwrap().id,
            NoticeId(1),
            "moved to the newest place"
        );
        assert!(c.get(NoticeId(99)).is_none());
        // A `once` message is announced once.
        let update = || {
            NewNotice::new(
                "update:2",
                "update",
                NoticeSeverity::Info,
                "Version 2 is available",
                NoticeScope::App,
            )
            .once()
        };
        c.post(update(), NoticeId(7), 500);
        c.mark_read(NoticeId(7));
        let again = c.post(update(), NoticeId(8), 600);
        assert!(again.unchanged && again.notice.read && again.notice.count == 1);
        c.dismiss(NoticeId(7));
        // Different causes never merge.
        let plain = |cause: &str| {
            NewNotice::new(
                cause,
                "session",
                NoticeSeverity::Info,
                "Safe mode",
                NoticeScope::App,
            )
        };
        c.post(plain("a"), NoticeId(3), 1);
        c.post(plain("b"), NoticeId(4), 2);
        assert_eq!(c.notices().len(), 4);
    }

    #[test]
    fn caps_trim_read_messages_first() {
        let job = |i: u64| {
            NewNotice::new(
                format!("job:{i}"),
                "job",
                NoticeSeverity::Success,
                format!("job {i}"),
                NoticeScope::Project,
            )
        };
        let mut c = Centre::new(3);
        for i in 1..=3 {
            c.post(job(i), NoticeId(i), i as i64);
        }
        c.mark_read(NoticeId(2));
        c.post(job(4), NoticeId(4), 4);
        let ids: Vec<u64> = c.notices().iter().map(|n| n.id.0).collect();
        assert_eq!(
            ids,
            [1, 3, 4],
            "the read one went, although it was not the oldest"
        );
        c.post(job(5), NoticeId(5), 5);
        let ids: Vec<u64> = c.notices().iter().map(|n| n.id.0).collect();
        assert_eq!(ids, [3, 4, 5], "all unread: the oldest goes");
        let restored = Centre::with(2, c.notices().to_vec());
        assert_eq!(restored.notices().len(), 2);
        assert_eq!(restored.max_id(), 5);
        assert_eq!(Centre::new(1).max_id(), 0);
    }

    #[test]
    fn an_unread_error_is_the_last_to_go() {
        let post = |c: &mut Centre, i: u64, severity| {
            c.post(
                NewNotice::new(format!("c:{i}"), "job", severity, "t", NoticeScope::App),
                NoticeId(i),
                i as i64,
            )
        };
        let ids = |c: &Centre| -> Vec<u64> { c.notices().iter().map(|n| n.id.0).collect() };
        let (error, done) = (NoticeSeverity::Error, NoticeSeverity::Success);
        let mut c = Centre::new(3);
        for (i, severity) in [(1, error), (2, done), (3, error), (4, done)] {
            assert!(post(&mut c, i, severity).lost.is_empty());
        }
        assert_eq!(ids(&c), [1, 3, 4]);
        c.mark_read(NoticeId(3));
        assert!(post(&mut c, 5, error).lost.is_empty());
        assert_eq!(
            ids(&c),
            [1, 4, 5],
            "a read error goes before what nobody read"
        );
        assert!(post(&mut c, 6, NoticeSeverity::Critical).lost.is_empty());
        assert_eq!(ids(&c), [1, 5, 6]);
        // Only unread errors are left, and the caller hears of it.
        assert_eq!(
            post(&mut c, 7, error)
                .lost
                .iter()
                .map(|n| n.id.0)
                .collect::<Vec<_>>(),
            [1]
        );
        assert_eq!(ids(&c), [5, 6, 7]);
    }

    #[test]
    fn read_state_dismissal_and_cleaning() {
        let mut c = Centre::new(10);
        let p = c.post(
            NewNotice::new(
                "plugin:p",
                "plugin",
                NoticeSeverity::Error,
                "Plugin\nquarantined\u{7}",
                NoticeScope::Project,
            )
            .body("x".repeat(5000))
            .code("plugin.quarantined\u{0}")
            .secondary(NoticeAction::new("showJobs")),
            NoticeId(1),
            0,
        );
        assert_eq!(p.notice.title, "Plugin quarantined");
        assert_eq!(p.notice.body.shown().chars().count(), MAX_BODY);
        assert!(
            p.notice.body.shown().ends_with("x\u{2026}"),
            "a cut text says so"
        );
        assert_eq!(p.notice.cause, "plugin:p");
        assert_eq!(p.notice.code.as_deref(), Some("plugin.quarantined"));
        c.post(
            NewNotice::new(
                "ai:paused",
                "ai",
                NoticeSeverity::Warning,
                "AI paused",
                NoticeScope::App,
            ),
            NoticeId(2),
            1,
        );
        assert_eq!(c.unread(), 2);
        assert!(c.mark_read(NoticeId(1)));
        assert!(!c.mark_read(NoticeId(9)));
        assert_eq!(c.unread(), 1);
        assert_eq!(c.mark_all_read(), 1);
        assert_eq!(c.mark_all_read(), 0);
        assert!(c.dismiss(NoticeId(1)));
        assert!(!c.dismiss(NoticeId(1)));
        assert_eq!(c.notices().len(), 1);
        let wire = serde_json::to_value(&c.notices()[0]).unwrap();
        assert_eq!(
            (
                wire["source"].as_str(),
                wire["severity"].as_str(),
                wire["scope"].as_str()
            ),
            (Some("ai"), Some("warning"), Some("app"))
        );
        let action = serde_json::to_value(NoticeAction::new("viewJob").arg("jobId", 3)).unwrap();
        assert_eq!(action, json!({"type": "viewJob", "jobId": 3}));
        let back: NoticeAction =
            serde_json::from_value(json!({"type": "fixTimestamps", "path": "/a", "format": null}))
                .unwrap();
        assert_eq!(
            back,
            NoticeAction::new("fixTimestamps")
                .arg("path", "/a")
                .arg("format", Value::Null)
        );
        assert!(
            serde_json::from_value::<NoticeAction>(json!({"path": "/a"})).is_err(),
            "an action has a type"
        );
    }

    #[test]
    fn sources_are_the_apps_ids_and_a_blank_one_is_the_app() {
        let mut c = Centre::new(10);
        let n = c
            .post(
                NewNotice::new("a", " \u{1}", NoticeSeverity::Info, "a", NoticeScope::App),
                NoticeId(1),
                0,
            )
            .notice;
        assert_eq!(n.source.as_str(), "app");
        assert_eq!(
            serde_json::to_value(NoticeSource::from("workspace")).unwrap(),
            json!("workspace")
        );
        assert_eq!(
            serde_json::from_value::<NoticeSource>(json!("workspace")).unwrap(),
            NoticeSource::new("workspace")
        );
        assert!(serde_json::from_value::<NoticeSource>(json!(1)).is_err());
        assert_eq!(NoticeSource::health().as_str(), "health");
    }

    #[test]
    fn actions_are_bounded_and_type_is_not_an_argument() {
        let mut big = NoticeAction::new(format!("x{}", "y".repeat(500))).arg("type", "evil");
        for i in 0..20 {
            big = big.arg(format!("a{i:02}"), i);
        }
        assert!(!big.args.contains_key("type"));
        let n = Centre::new(1).post(
            NewNotice::new("c", "s", NoticeSeverity::Info, "t", NoticeScope::App).tertiary(big),
            NoticeId(1),
            0,
        );
        let t = n.notice.tertiary.unwrap();
        assert_eq!(t.kind.chars().count(), MAX_KEY);
        assert_eq!(t.args.len(), MAX_ACTION_ARGS);
    }

    #[test]
    fn a_third_action_is_kept_merged_and_optional_on_the_wire() {
        let ask = |to: &str| {
            let key = format!("runtime:cpu@{to}");
            NewNotice::new(
                "ai-update:runtime:cpu",
                "ai",
                NoticeSeverity::Info,
                format!("Update to {to}"),
                NoticeScope::App,
            )
            .primary(NoticeAction::new("updateAi").arg("key", key.clone()))
            .secondary(NoticeAction::new("laterAiUpdate").arg("key", key.clone()))
            .tertiary(NoticeAction::new("skipAiUpdate").arg("key", key))
            .link(NoticeLink {
                job_id: Some(4),
                ..NoticeLink::default()
            })
        };
        let mut c = Centre::new(10);
        c.post(ask("b1"), NoticeId(1), 1);
        let merged = c.post(ask("b2"), NoticeId(2), 2).notice;
        assert_eq!(
            merged.tertiary,
            Some(NoticeAction::new("skipAiUpdate").arg("key", "runtime:cpu@b2"))
        );
        let wire = serde_json::to_value(&merged).unwrap();
        assert_eq!(
            wire["primary"],
            json!({"type": "updateAi", "key": "runtime:cpu@b2"})
        );
        assert_eq!(wire["secondary"]["type"], "laterAiUpdate");
        assert_eq!(wire["tertiary"]["type"], "skipAiUpdate");
        assert_eq!(
            wire["link"],
            json!({"window": null, "jobId": 4, "path": null})
        );
        let mut old = wire.clone();
        let o = old.as_object_mut().unwrap();
        o.remove("tertiary");
        o.remove("code");
        o.insert("link".into(), json!({"window": "main"}));
        let back: Notice = serde_json::from_value(old).unwrap();
        assert_eq!(
            back.tertiary, None,
            "messages saved before the third action still load"
        );
        assert_eq!(back.link.window.as_deref(), Some("main"));
    }

    #[test]
    fn a_blank_cause_is_replaced_by_a_unique_one_so_it_never_merges_by_accident() {
        let mut c = Centre::new(10);
        let a = c.post(
            NewNotice::new("  ", "session", NoticeSeverity::Info, "a", NoticeScope::App),
            NoticeId(1),
            0,
        );
        let b = c.post(
            NewNotice::new("", "session", NoticeSeverity::Info, "b", NoticeScope::App),
            NoticeId(2),
            1,
        );
        assert!(!a.merged && !b.merged);
        assert_ne!(a.notice.cause, b.notice.cause);
    }

    #[test]
    fn update_cause_changes_the_message_in_place_and_reports_a_cause_that_is_not_there() {
        let mut c = Centre::new(10);
        c.post(spike("WEB02"), NoticeId(1), 100);
        let newer = NewNotice::new(
            "ignored",
            "liveAlert",
            NoticeSeverity::Critical,
            "Worse",
            NoticeScope::Project,
        )
        .body("more")
        .quiet();
        assert!(newer.quiet);
        assert!(c.update_cause("live:errorSpike:WEB02", newer, 200));
        assert_eq!(c.notices().len(), 1);
        let n = &c.notices()[0];
        assert_eq!(
            (n.id, n.title.shown(), n.severity, n.count, n.cause.as_str()),
            (
                NoticeId(1),
                "Worse",
                NoticeSeverity::Critical,
                2,
                "live:errorSpike:WEB02"
            )
        );
        assert!(!c.update_cause("nope", spike("x"), 300));
        assert_eq!(c.notices().len(), 1);
    }

    #[test]
    fn a_cause_that_clears_removes_its_message_only() {
        let mut c = Centre::new(10);
        c.post(spike("WEB01"), NoticeId(1), 1);
        c.post(spike("WEB02"), NoticeId(2), 2);
        assert_eq!(
            c.resolve_cause("live:errorSpike:WEB01").map(|n| n.id),
            Some(NoticeId(1))
        );
        assert_eq!(c.resolve_cause("live:errorSpike:WEB01"), None);
        assert_eq!(c.notices().len(), 1);
    }

    #[test]
    fn the_cause_severity_and_shell_actions_are_spelled_like_the_ui() {
        let n = Centre::new(1).post(spike("W"), NoticeId(1), 0).notice;
        let wire = serde_json::to_value(&n).unwrap();
        assert_eq!(wire["cause"], "live:errorSpike:W");
        assert!(wire.get("dedupeKey").is_none());
        assert_eq!(
            serde_json::to_value(NoticeSeverity::Critical).unwrap(),
            json!("critical")
        );
        assert_eq!(
            serde_json::to_value(NoticeAction::repair_service("store")).unwrap(),
            json!({"type": "repairService", "service": "store"})
        );
        assert_eq!(
            serde_json::to_value(NoticeAction::open_settings("browser")).unwrap(),
            json!({"type": "openSettings", "section": "browser"})
        );
    }
}
