//! The cause-key notification centre (Paddock ADR 0010): things that happened and may need attention (a job finished,
//! a service stopped, an update, a crash recovered). One notification per cause, updated in place; a cause that clears
//! is resolved. Dedupe happens once, here, and every window receives the same list.
//!
//! - [`centre`]: the pure list (cause-key merge with counts, caps, read state).
//! - [`persist`]: the versioned records: a window's project messages travel with its project, the app's live in a
//!   file in the app's data folder.
//! - [`os`]: OS notifications over the centre: one policy, rate limits, quiet hours, buttons and clicks (plan X8).
//! - [`health`]: what a service-health change means for the centre (one message per outage, with Repair).
//! - Here: [`NotificationCentre`], the app's list and every window's project list, with the app list saved off the
//!   locks by a debounced writer.
//!
//! Windows are keyed by the label of the top-level window (`main`, `w-<n>`); the app maps a dialog or pop-out
//! to its host.

pub mod centre;
pub mod health;
pub mod os;
pub mod persist;
pub mod window;
mod words;
mod writer;

use crate::Clock;
use centre::{APP_CAP, Centre, NewNotice, Notice, NoticeId, NoticeScope, PROJECT_CAP, Posted};
use persist::NoticesRecord;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use writer::Debounced;

pub use words::Words;

/// An OS notification clicked (the app focused) within this time opens its message.
pub const OPEN_WITHIN_MS: i64 = 120_000;
/// How long changes to the app list wait before they are written (bursts are written once).
pub const SAVE_DELAY: Duration = Duration::from_millis(250);

/// A window's messages: its project's and the app's, newest first.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoticesSnapshot {
    /// Grows with every change of any list; a window keeps the newest (an answer to `notifications_list` can cross an
    /// event). It is read before the lists, so a snapshot holds at least the changes up to it.
    pub revision: u64,
    pub notices: Vec<Notice>,
    pub unread: usize,
}

/// What a window hears when its list changed.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoticesEvent {
    #[serde(flatten)]
    pub snapshot: NoticesSnapshot,
    /// The message just posted or merged (the UI previews it as a toast); none for a quiet one or another change.
    pub posted: Option<Notice>,
}

/// A window's list after its project messages were restored, and why not all of them loaded.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredNotices {
    pub snapshot: NoticesSnapshot,
    pub warning: Option<String>,
}

/// How many messages each list keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    pub app: usize,
    pub project: usize,
}

impl Default for Caps {
    fn default() -> Caps {
        Caps {
            app: APP_CAP,
            project: PROJECT_CAP,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct PendingOpen {
    id: NoticeId,
    window: Option<String>,
    at: i64,
}

/// The app's messages and each window's project messages.
pub struct NotificationCentre {
    app: Mutex<Centre>,
    projects: Mutex<HashMap<String, Centre>>,
    caps: Caps,
    next: AtomicU64,
    /// Counts the changes of every list (see [`NoticesSnapshot::revision`]).
    revision: AtomicU64,
    /// Writes the app list to its file, debounced, off the centre's locks (none: in memory only).
    writer: Option<Debounced>,
    /// The app list's file, named when a flush finds a write lost.
    file: Option<PathBuf>,
    clock: Arc<dyn Clock>,
    pending: Mutex<Option<PendingOpen>>,
    /// What each window's [`NotificationCentre::dismiss_all`] removed last, for [`NotificationCentre::put_back`]. Locked after the lists.
    removed: Mutex<HashMap<String, Removed>>,
}

/// The messages that one window removed at once.
struct Removed {
    project: Vec<Notice>,
    app: Vec<Notice>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl NotificationCentre {
    /// A centre whose app messages are saved in `file` (and loaded from it: missing or damaged gives none); `None`
    /// keeps them in memory only.
    pub fn new(file: Option<PathBuf>, clock: Arc<dyn Clock>) -> NotificationCentre {
        Self::with_caps(file, clock, Caps::default())
    }

    /// [`NotificationCentre::new`] with other caps.
    pub fn with_caps(
        file: Option<PathBuf>,
        clock: Arc<dyn Clock>,
        caps: Caps,
    ) -> NotificationCentre {
        let store = file.as_deref().map(persist::AppFile::new);
        let saved = store
            .as_ref()
            .map(persist::AppFile::load)
            .unwrap_or_default();
        let app = Centre::with(caps.app, saved);
        NotificationCentre {
            next: AtomicU64::new(app.max_id() + 1),
            revision: AtomicU64::new(0),
            app: Mutex::new(app),
            projects: Mutex::new(HashMap::new()),
            caps,
            writer: store.map(|store| {
                Debounced::on_clock(clock.clone(), SAVE_DELAY, move |notices: Vec<Notice>| {
                    if let Err(e) = store.save(&notices) {
                        log::warn!(target: "paddock_health", "The notifications could not be saved: {e}");
                    }
                })
            }),
            file,
            clock,
            pending: Mutex::new(None),
            removed: Mutex::new(HashMap::new()),
        }
    }

    fn id(&self) -> NoticeId {
        NoticeId(self.next.fetch_add(1, Ordering::SeqCst))
    }

    /// Notes a change of a list (called while its lock is held, so a snapshot that reads the new revision sees it).
    fn changed(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
    }

    /// Notes a change when `changed` holds; returns it.
    fn changed_if(&self, changed: bool) -> bool {
        if changed {
            self.changed();
        }
        changed
    }

    /// Queues the app list for its file (written by the debounced writer, never under the centre's locks).
    fn save_app(&self, app: &Centre) {
        if let Some(w) = &self.writer {
            w.schedule(app.notices().to_vec());
        }
    }

    /// Writes what is pending now (the app is closing; tests) and waits for the writer to finish. True when everything is
    /// written; false only when the writer never answered within the hang guard.
    pub fn flush(&self) -> bool {
        let written = self.writer.as_ref().is_none_or(Debounced::flush);
        if !written {
            log::warn!(
                target: "paddock_health",
                "The notifications writer did not finish within the hang guard; messages since the last save to {} are lost.",
                self.file.as_deref().map_or_else(|| "its file".into(), |f| f.display().to_string())
            );
        }
        written
    }

    /// Posts a message: app-scoped ones to the app list, project-scoped ones to `window`'s (without a window they go to
    /// the app list too).
    pub fn post(&self, window: Option<&str>, mut new: NewNotice) -> Posted {
        let now = self.clock.wall_ms();
        let id = self.id();
        if new.link.window.is_none() {
            new.link.window = window.map(str::to_string);
        }
        let posted = match (new.scope, window) {
            (NoticeScope::Project, Some(w)) => {
                let mut projects = lock(&self.projects);
                let p = projects
                    .entry(w.to_string())
                    .or_insert_with(|| Centre::new(self.caps.project))
                    .post(new, id, now);
                self.changed_if(!p.unchanged);
                p
            }
            _ => {
                new.scope = NoticeScope::App;
                let mut app = lock(&self.app);
                let p = app.post(new, id, now);
                if !p.unchanged {
                    self.changed();
                    self.save_app(&app);
                }
                p
            }
        };
        if !posted.lost.is_empty() {
            log::warn!(
                target: "paddock_health",
                "The list of notifications is full: {} errors that nobody read were dropped, the oldest first.",
                posted.lost.len()
            );
        }
        if !posted.unchanged {
            let n = &posted.notice;
            log::info!(
                target: "paddock_health",
                Source = n.source.as_str(),
                Severity = format!("{:?}", n.severity).as_str(),
                Count = n.count;
                "{}", if posted.merged { "Notification merged" } else { "Notification posted" }
            );
        }
        posted
    }

    /// Runs `f` on the list holding the message (the window's project list, then the app list).
    fn with_list<T>(&self, window: &str, f: impl Fn(&mut Centre) -> Option<T>) -> Option<T> {
        {
            let mut projects = lock(&self.projects);
            if let Some(t) = projects.get_mut(window).and_then(&f) {
                self.changed();
                return Some(t);
            }
        }
        let mut app = lock(&self.app);
        let t = f(&mut app);
        if t.is_some() {
            self.changed();
            self.save_app(&app);
        }
        t
    }

    /// The window's messages: its project's and the app's, newest first.
    pub fn snapshot(&self, window: &str) -> NoticesSnapshot {
        let revision = self.revision.load(Ordering::SeqCst);
        let mut notices: Vec<Notice> = lock(&self.app).notices().to_vec();
        if let Some(p) = lock(&self.projects).get(window) {
            notices.extend(p.notices().iter().cloned());
        }
        notices.sort_by(|a, b| b.at.cmp(&a.at).then(b.id.cmp(&a.id)));
        let unread = notices.iter().filter(|n| !n.read).count();
        NoticesSnapshot {
            revision,
            notices,
            unread,
        }
    }

    /// The message `id` wherever it is (the app's list, then any window's), and the window it was posted for.
    pub fn find(&self, id: NoticeId) -> Option<Notice> {
        let in_app = lock(&self.app)
            .notices()
            .iter()
            .find(|n| n.id == id)
            .cloned();
        in_app.or_else(|| {
            lock(&self.projects)
                .values()
                .find_map(|c| c.notices().iter().find(|n| n.id == id).cloned())
        })
    }

    /// Every message, the app's and those of each window, in no order.
    pub fn all(&self) -> Vec<Notice> {
        let mut all = lock(&self.app).notices().to_vec();
        all.extend(
            lock(&self.projects)
                .values()
                .flat_map(|c| c.notices().iter().cloned()),
        );
        all
    }

    /// Marks one message read. False when the window cannot see it.
    pub fn mark_read(&self, window: &str, id: NoticeId) -> bool {
        self.with_list(window, |c| c.mark_read(id).then_some(()))
            .is_some()
    }

    /// The cause cleared for this window alone, or without one for the whole app alone: its own message goes. True when one was removed.
    pub fn resolve_in(&self, window: Option<&str>, cause: &str) -> bool {
        let Some(window) = window else {
            for removed in lock(&self.removed).values_mut() {
                removed.app.retain(|n| n.cause != cause);
            }
            let mut app = lock(&self.app);
            let gone = app.resolve_cause(cause).is_some();
            if gone {
                self.save_app(&app);
            }
            return self.changed_if(gone);
        };
        if let Some(removed) = lock(&self.removed).get_mut(window) {
            removed.project.retain(|n| n.cause != cause);
        }
        let mut projects = lock(&self.projects);
        let gone = projects
            .get_mut(window)
            .and_then(|c| c.resolve_cause(cause));
        self.changed_if(gone.is_some())
    }

    /// The cause cleared (the service is back): removes its message from the app list and every window's list. True
    /// when one was removed.
    pub fn resolve(&self, cause: &str) -> bool {
        let mut any = false;
        self.forget_removed(|n| n.cause == cause);
        {
            let mut projects = lock(&self.projects);
            for c in projects.values_mut() {
                any |= self.changed_if(c.resolve_cause(cause).is_some());
            }
        }
        let mut app = lock(&self.app);
        if app.resolve_cause(cause).is_some() {
            self.changed();
            self.save_app(&app);
            any = true;
        }
        any
    }

    /// Removes one message. False when the window cannot see it.
    pub fn dismiss(&self, window: &str, id: NoticeId) -> bool {
        self.with_list(window, |c| c.dismiss(id).then_some(()))
            .is_some()
    }

    /// Removes the messages `ids` names from the window's project list and the app list; ids the window cannot see are
    /// ignored. Returns how many were removed (one revision step for the whole call).
    pub fn dismiss_many(&self, window: &str, ids: &[NoticeId]) -> usize {
        let project = lock(&self.projects)
            .get_mut(window)
            .map_or(0, |c| c.dismiss_many(ids));
        let mut app = lock(&self.app);
        let from_app = app.dismiss_many(ids);
        if from_app > 0 {
            self.save_app(&app);
        }
        let removed = project + from_app;
        self.changed_if(removed > 0);
        removed
    }

    /// Removes every message that the window sees (its project's and the app's) and that `goes`. The caller names those that
    /// the user saw, so that one that arrived meanwhile stays. Returns how many were removed.
    /// [`NotificationCentre::put_back`] takes them back.
    pub fn dismiss_all(&self, window: &str, goes: impl Fn(&Notice) -> bool) -> usize {
        let project = lock(&self.projects)
            .get_mut(window)
            .map_or_else(Vec::new, |c| c.clear(&goes));
        let mut app = lock(&self.app);
        let from_app = app.clear(&goes);
        if !from_app.is_empty() {
            self.save_app(&app);
        }
        let count = project.len() + from_app.len();
        if self.changed_if(count > 0) {
            let removed = Removed {
                project,
                app: from_app,
            };
            lock(&self.removed).insert(window.to_string(), removed);
        }
        count
    }

    /// These are over: [`NotificationCentre::put_back`] doesn't bring them back.
    pub fn forget_removed(&self, over: impl Fn(&Notice) -> bool) {
        for removed in lock(&self.removed).values_mut() {
            removed.project.retain(|n| !over(n));
            removed.app.retain(|n| !over(n));
        }
    }

    /// Whether [`NotificationCentre::put_back`] has something to undo in this window, though it may all be over.
    pub fn can_put_back(&self, window: &str) -> bool {
        lock(&self.removed).contains_key(window)
    }

    /// Undoes the last [`NotificationCentre::dismiss_all`] of this window, once; returns how many messages came back. One
    /// whose cause is over, or has a newer message, stays away.
    pub fn put_back(&self, window: &str) -> usize {
        let Some(removed) = lock(&self.removed).remove(window) else {
            return 0;
        };
        let project = if removed.project.is_empty() {
            0
        } else {
            lock(&self.projects)
                .entry(window.to_string())
                .or_insert_with(|| Centre::new(self.caps.project))
                .put_back(removed.project)
        };
        let mut app = lock(&self.app);
        let to_app = app.put_back(removed.app);
        if to_app > 0 {
            self.save_app(&app);
        }
        let count = project + to_app;
        self.changed_if(count > 0);
        count
    }

    /// Marks the window's messages (its project's and the app's) read; returns how many were unread.
    pub fn mark_all_read(&self, window: &str) -> usize {
        let project = {
            let mut projects = lock(&self.projects);
            let n = projects.get_mut(window).map_or(0, Centre::mark_all_read);
            self.changed_if(n > 0);
            n
        };
        let mut app = lock(&self.app);
        let n = app.mark_all_read();
        if n > 0 {
            self.changed();
            self.save_app(&app);
        }
        project + n
    }

    /// The window's project messages, as saved with its project.
    pub fn record(&self, window: &str) -> NoticesRecord {
        NoticesRecord::new(
            lock(&self.projects)
                .get(window)
                .map(|c| c.notices().to_vec())
                .unwrap_or_default(),
        )
    }

    /// Replaces the window's project messages with saved ones (renumbered); returns why not all loaded.
    pub fn restore(&self, window: &str, value: Option<&Value>) -> Option<String> {
        let (saved, warning) = NoticesRecord::from_value(value);
        let renumbered = saved
            .into_iter()
            .map(|mut n| {
                n.id = self.id();
                n.scope = NoticeScope::Project;
                n.link.window = Some(window.to_string());
                n
            })
            .collect();
        let mut projects = lock(&self.projects);
        projects.insert(
            window.to_string(),
            Centre::with(self.caps.project, renumbered),
        );
        // What the window had before belongs to something else.
        lock(&self.removed).retain(|of, removed| {
            if of == window {
                removed.project.clear();
            }
            of != window || !removed.app.is_empty()
        });
        self.changed();
        warning
    }

    /// A window closed: its project messages go with it.
    pub fn forget_window(&self, window: &str) {
        let mut projects = lock(&self.projects);
        if projects.remove(window).is_some() {
            self.changed();
        }
        drop(projects);
        lock(&self.removed).remove(window);
    }

    /// An OS notification for `id` was shown: focusing the app soon after opens it.
    pub fn note_shown(&self, id: NoticeId, window: Option<&str>) {
        *lock(&self.pending) = Some(PendingOpen {
            id,
            window: window.map(str::to_string),
            at: self.clock.wall_ms(),
        });
    }

    /// The message to open now that the app got the focus (once), if an OS notification was shown recently, and the
    /// window it was posted for.
    pub fn take_pending(&self) -> Option<(NoticeId, Option<String>)> {
        let p = lock(&self.pending).take()?;
        (self.clock.wall_ms() - p.at <= OPEN_WITHIN_MS).then_some((p.id, p.window))
    }
}

#[cfg(test)]
mod tests;
