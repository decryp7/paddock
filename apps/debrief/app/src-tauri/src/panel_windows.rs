//! Panels popped out of a window into OS windows of their own (like the tool
//! windows of VS Code or Visual Studio).
//!
//! A pop-out belongs to a host window: its label is `p-<host>-<n>`, it has no
//! workspace of its own ([`crate::windows::CurrentWindow`] resolves it to the
//! host's state, so every command works unchanged from inside it), it hears
//! the host's events ([`crate::windows::emit_to_window`] fans out), and it
//! never outlives the host. Closing a pop-out docks its panel back: the host
//! gets `debrief://popout-closed` and puts the panel where it was.
//!
//! This module decides; whoever shows the windows applies it.
//!
//! Events (to the host only): `debrief://popout-closed`, `debrief://popouts-changed`.

use crate::window_manager::clean_title;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

/// Labels of pop-out windows: `p-<host>-<n>`.
pub const LABEL_PREFIX: &str = "p-";
/// More pop-outs per host window than this are refused.
pub const MAX_POPOUTS: usize = 12;
/// To the host: a pop-out is gone; dock its panel back. Payload: [`PopoutClosed`].
pub const POPOUT_CLOSED_EVENT: &str = "debrief://popout-closed";
/// To the host: a pop-out opened, moved, resized or closed (persist the layout).
pub const POPOUTS_CHANGED_EVENT: &str = "debrief://popouts-changed";
/// To the host: a pop-out window is being moved; where the cursor is. Payload: [`PopoutMoved`]. The host shows
/// its dock guides under the cursor and docks the panel when the window is dropped on one.
pub const POPOUT_MOVED_EVENT: &str = "debrief://popout-moved";

const MAX_VIEW_ID: usize = 64;
const MAX_PARAMS_BYTES: usize = 4096;
pub(crate) const MIN_WIDTH: f64 = 240.0;
pub(crate) const MIN_HEIGHT: f64 = 160.0;
pub(crate) const MAX_SIZE: f64 = 16_384.0;
const MAX_COORD: f64 = 100_000.0;
pub const DEFAULT_SIZE: (f64, f64) = (560.0, 420.0);

/// The host of a pop-out label (`p-main-3` → `main`, `p-w-2-1` → `w-2`), or
/// `None` when the label is not a pop-out's.
pub fn host_of(label: &str) -> Option<&str> {
    let rest = label.strip_prefix(LABEL_PREFIX)?;
    let (host, n) = rest.rsplit_once('-')?;
    let numeric = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    // A pop-out never hosts pop-outs.
    (numeric && !host.is_empty() && !host.starts_with(LABEL_PREFIX)).then_some(host)
}

pub fn is_popout(label: &str) -> bool {
    host_of(label).is_some()
}

/// The window whose workspace a label works on: a pop-out's host, else the label itself.
pub fn resolve(label: &str) -> &str {
    host_of(label).or_else(|| crate::dialog_windows::host_of(label)).unwrap_or(label)
}

pub fn popout_label(host: &str, n: u32) -> String {
    format!("{LABEL_PREFIX}{host}-{n}")
}

/// Is `id` a plausible view id (`timeline`, `query-results`, `profiling.flame`)?
pub fn valid_view_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    id.len() <= MAX_VIEW_ID
        && bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// A window's place on the desktop in logical pixels (outer position, inner size).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Bounds {
    /// Bounds a window can be given: finite, at least a usable size, nothing absurd.
    /// `None` when a value is not a number. (Placement on a visible monitor is the UI's job.)
    pub fn sanitized(self) -> Option<Bounds> {
        if ![self.x, self.y, self.width, self.height].iter().all(|v| v.is_finite()) {
            return None;
        }
        Some(Bounds {
            x: self.x.clamp(-MAX_COORD, MAX_COORD),
            y: self.y.clamp(-MAX_COORD, MAX_COORD),
            width: self.width.clamp(MIN_WIDTH, MAX_SIZE),
            height: self.height.clamp(MIN_HEIGHT, MAX_SIZE),
        })
    }
}

/// What the UI asks for when popping a panel out.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PopoutRequest {
    pub view_id: String,
    /// Opaque view parameters, handed back to the pop-out through `list_popouts`.
    #[serde(default)]
    pub params: Option<Value>,
    #[serde(default)]
    pub bounds: Option<Bounds>,
    /// The panel title (the window title is "<title> — <host title>").
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub keep_on_top: bool,
}

/// A pop-out as the UI sees it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PopoutInfo {
    pub label: String,
    pub host: String,
    pub view_id: String,
    pub title: String,
    pub params: Option<Value>,
    pub bounds: Option<Bounds>,
    /// Name of the monitor the window is on, when the platform says.
    pub monitor: Option<String>,
    pub keep_on_top: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PopoutClosed {
    pub label: String,
    pub view_id: String,
}

/// A pop-out window moved: the cursor in logical screen coordinates.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PopoutMoved {
    pub label: String,
    pub view_id: String,
    pub x: f64,
    pub y: f64,
}

/// A physical screen position in logical pixels; `None` for a nonsensical scale or position.
pub fn to_logical(x: f64, y: f64, scale: f64) -> Option<(f64, f64)> {
    (x.is_finite() && y.is_finite() && scale.is_finite() && scale > 0.0).then(|| (x / scale, y / scale))
}

#[derive(Debug, Clone)]
struct Entry {
    host: String,
    view_id: String,
    title: String,
    params: Option<Value>,
    keep_on_top: bool,
}

/// Which pop-outs exist, keyed by label. Whoever shows the windows keeps one.
#[derive(Default)]
pub struct Popouts {
    map: Mutex<BTreeMap<String, Entry>>,
    next: AtomicU32,
}

impl Popouts {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Entry>> {
        crate::sync::lock(&self.map)
    }

    /// The label of the pop-out showing `view_id` for `host`, if there is one.
    pub fn find(&self, host: &str, view_id: &str) -> Option<String> {
        self.lock()
            .iter()
            .find(|(_, e)| e.host == host && e.view_id == view_id)
            .map(|(l, _)| l.clone())
    }

    /// Reserves a label for a new pop-out of `host`; fails past [`MAX_POPOUTS`].
    fn reserve(&self, host: &str, entry: Entry) -> anyhow::Result<String> {
        let mut map = self.lock();
        if map.values().filter(|e| e.host == host).count() >= MAX_POPOUTS {
            anyhow::bail!("At most {MAX_POPOUTS} panels can be popped out of one window; dock one back first");
        }
        let label = popout_label(host, self.next.fetch_add(1, Ordering::SeqCst) + 1);
        map.insert(label.clone(), entry);
        Ok(label)
    }

    fn remove(&self, label: &str) -> Option<Entry> {
        self.lock().remove(label)
    }

    /// Labels of the host's pop-outs, oldest first.
    pub fn of_host(&self, host: &str) -> Vec<String> {
        let mut labels: Vec<String> = self.lock().iter().filter(|(_, e)| e.host == host).map(|(l, _)| l.clone()).collect();
        labels.sort_by_key(|l| l.rsplit_once('-').and_then(|(_, n)| n.parse::<u32>().ok()).unwrap_or(u32::MAX));
        labels
    }

    fn get(&self, label: &str) -> Option<Entry> {
        self.lock().get(label).cloned()
    }

    /// Pops `request.view_id` out of `host`: the label of its window, and whether that window is there already (then it is
    /// brought to the front). When the window can't be made, give the label back with [`Popouts::closed`]: the panel stays
    /// where it is.
    pub fn open(&self, host: &str, request: &PopoutRequest) -> anyhow::Result<(String, bool)> {
        if is_popout(host) {
            anyhow::bail!("a pop-out cannot host pop-outs");
        }
        if !valid_view_id(&request.view_id) {
            anyhow::bail!("not a view id: {:?}", request.view_id.chars().take(MAX_VIEW_ID).collect::<String>());
        }
        if request.params.as_ref().is_some_and(|p| p.to_string().len() > MAX_PARAMS_BYTES) {
            anyhow::bail!("the view parameters are larger than {MAX_PARAMS_BYTES} bytes");
        }
        if let Some(existing) = self.find(host, &request.view_id) {
            return Ok((existing, true));
        }
        let entry = Entry {
            host: host.to_string(),
            view_id: request.view_id.clone(),
            title: clean_title(request.title.as_deref().unwrap_or(&request.view_id)),
            params: request.params.clone(),
            keep_on_top: request.keep_on_top,
        };
        Ok((self.reserve(host, entry)?, false))
    }

    /// The pop-outs of the window's group (the host and its pop-outs see the same list). `place`: where one stands now.
    pub fn list(&self, window: &str, place: impl Fn(&str) -> (Option<Bounds>, Option<String>)) -> Vec<PopoutInfo> {
        let labels = self.of_host(resolve(window));
        let info = |label: String| {
            let e = self.get(&label)?;
            let (bounds, monitor) = place(&label);
            Some(PopoutInfo {
                label,
                host: e.host,
                view_id: e.view_id,
                title: e.title,
                params: e.params,
                bounds,
                monitor,
                keep_on_top: e.keep_on_top,
            })
        };
        labels.into_iter().filter_map(info).collect()
    }

    /// Whether `window` may dock the pop-out back: only one of its own group.
    pub fn may_dock(window: &str, popout: &str) -> bool {
        host_of(popout) == Some(resolve(window))
    }

    /// Keeps the pop-out above its host's window (or not). An owner can't be changed on a live window, so a new window
    /// takes its place: its label, or `None` when it is that way already. The old one is forgotten: its end docks nothing.
    pub fn keep_on_top(&self, label: &str, on: bool) -> Result<Option<String>, String> {
        if !is_popout(label) {
            return Err("only a pop-out window can stay on top of its window".into());
        }
        let mut map = self.lock();
        let entry = map.get(label).cloned().ok_or("the pop-out was closed")?;
        if entry.keep_on_top == on {
            return Ok(None);
        }
        let fresh = popout_label(&entry.host, self.next.fetch_add(1, Ordering::SeqCst) + 1);
        map.insert(fresh.clone(), Entry { keep_on_top: on, ..entry });
        map.remove(label);
        Ok(Some(fresh))
    }

    /// A pop-out window is gone: what its host hears, so that it docks the panel back. `None` when it was forgotten
    /// already or Debrief is `exiting` (the layout keeps the pop-out for next time).
    pub fn closed(&self, label: &str, exiting: bool) -> Option<(String, PopoutClosed)> {
        let entry = self.remove(label)?;
        log::info!(Popout = label, Host = entry.host.as_str(); "Pop-out closed");
        let closed = PopoutClosed {
            label: label.to_string(),
            view_id: entry.view_id,
        };
        (!exiting).then_some((entry.host, closed))
    }

    /// The host is gone: its pop-outs close with it, and nothing is docked back. Their labels.
    pub fn host_closed(&self, host: &str) -> Vec<String> {
        let labels = self.of_host(host);
        for label in &labels {
            self.remove(label);
        }
        labels
    }

    /// A pop-out is being moved with the cursor at `x`, `y` (physical) on a screen of `scale`: what its host hears, so
    /// that it shows where the panel would dock.
    pub fn dragged(&self, label: &str, (x, y): (f64, f64), scale: f64) -> Option<PopoutMoved> {
        let entry = self.get(label)?;
        let (x, y) = to_logical(x, y, scale)?;
        Some(PopoutMoved {
            label: label.to_string(),
            view_id: entry.view_id,
            x,
            y,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{test_app, window};
    use crate::windows::{CurrentWindow, Windows, MAIN};
    use std::sync::Arc;

    fn request(view: &str) -> PopoutRequest {
        PopoutRequest {
            view_id: view.into(),
            params: None,
            bounds: Some(Bounds {
                x: 10.0,
                y: 20.0,
                width: 500.0,
                height: 300.0,
            }),
            title: Some("Inspector".into()),
            keep_on_top: false,
        }
    }

    #[test]
    fn labels_parse_to_their_host() {
        assert_eq!(host_of("p-main-1"), Some("main"));
        assert_eq!(host_of("p-w-2-13"), Some("w-2"));
        assert_eq!(popout_label("w-3", 4), "p-w-3-4");
        assert_eq!(host_of(&popout_label("w-3", 4)), Some("w-3"));
        for not in [
            "main",
            "w-2",
            "p-",
            "p-main",
            "p-main-",
            "p--1",
            "p-main-x",
            "p-p-main-1-2",
            "x-main-1",
        ] {
            assert_eq!(host_of(not), None, "{not}");
        }
        assert_eq!(resolve("p-main-7"), "main");
        assert_eq!(resolve("w-2"), "w-2");
        assert!(is_popout("p-main-1") && !is_popout("main"));
    }

    #[test]
    fn view_ids_and_bounds_are_validated() {
        for ok in ["timeline", "query-results", "profiling.flame", "a_b", "x1"] {
            assert!(valid_view_id(ok), "{ok}");
        }
        for bad in ["", "-x", "a b", "a/b", "../x", "x?y=1", "a#b", &"x".repeat(65)] {
            assert!(!valid_view_id(bad), "{bad}");
        }
        let b = |x: f64, y: f64, width: f64, height: f64| Bounds { x, y, width, height };
        assert_eq!(b(1.0, 2.0, 3.0, 4.0).sanitized(), Some(b(1.0, 2.0, MIN_WIDTH, MIN_HEIGHT)));
        assert_eq!(
            b(1e9, -1e9, 1e9, 500.0).sanitized(),
            Some(b(MAX_COORD, -MAX_COORD, MAX_SIZE, 500.0))
        );
        assert_eq!(b(f64::NAN, 0.0, 500.0, 500.0).sanitized(), None);
        assert_eq!(b(0.0, 0.0, f64::INFINITY, 500.0).sanitized(), None);
        let parsed: PopoutRequest = serde_json::from_value(serde_json::json!({ "viewId": "events" })).unwrap();
        assert!(parsed.bounds.is_none() && !parsed.keep_on_top);
        assert!(serde_json::from_value::<PopoutRequest>(serde_json::json!({ "viewId": "events", "evil": 1 })).is_err());
    }

    fn nowhere(_: &str) -> (Option<Bounds>, Option<String>) {
        (None, None)
    }

    #[test]
    fn popping_out_opens_a_window_of_the_host_group_and_refuses_bad_requests() {
        let p = Popouts::default();
        assert_eq!(p.open(MAIN, &request("inspector")).unwrap(), ("p-main-1".into(), false));
        // Popping out the same view again brings the existing window to the front.
        assert_eq!(p.open(MAIN, &request("inspector")).unwrap(), ("p-main-1".into(), true));
        let listed = p.list("p-main-1", nowhere);
        assert_eq!(listed, p.list(MAIN, nowhere), "a pop-out sees its group's list");
        assert_eq!(
            (listed[0].host.as_str(), listed[0].view_id.as_str(), listed[0].title.as_str()),
            ("main", "inspector", "Inspector")
        );
        let mut bad = request("../etc");
        assert!(p.open(MAIN, &bad).is_err());
        bad.view_id = "events".into();
        bad.params = Some(serde_json::json!("x".repeat(MAX_PARAMS_BYTES + 1)));
        assert!(p.open(MAIN, &bad).unwrap_err().to_string().contains("bytes"));
        assert!(p
            .open("p-main-1", &request("events"))
            .unwrap_err()
            .to_string()
            .contains("cannot host"));
        let mut untitled = request("events");
        untitled.title = None;
        p.open(MAIN, &untitled).unwrap();
        assert_eq!(p.list(MAIN, nowhere)[1].title, "events");
    }

    #[test]
    fn at_most_twelve_popouts_per_host() {
        let p = Popouts::default();
        for i in 0..MAX_POPOUTS {
            p.open(MAIN, &request(&format!("view{i}"))).unwrap();
        }
        let e = p.open(MAIN, &request("one-too-many")).unwrap_err().to_string();
        assert!(e.contains("At most 12"), "{e}");
        // Another window has a budget of its own.
        assert!(p.open("w-2", &request("view0")).is_ok());
        // Closing one frees a slot.
        p.closed("p-main-3", false);
        assert!(p.open(MAIN, &request("one-too-many")).is_ok());
    }

    #[test]
    fn closing_a_popout_docks_the_panel_back_into_the_host_but_not_at_the_end() {
        let p = Popouts::default();
        p.open(MAIN, &request("inspector")).unwrap();
        let (host, closed) = p.closed("p-main-1", false).unwrap();
        assert_eq!(host, MAIN);
        assert_eq!(
            serde_json::to_value(closed).unwrap(),
            serde_json::json!({ "label": "p-main-1", "viewId": "inspector" })
        );
        assert!(p.closed("p-main-1", false).is_none(), "once");
        // While quitting nothing is docked back (the layout keeps the pop-out for next time).
        p.open(MAIN, &request("events")).unwrap();
        assert!(p.closed("p-main-2", true).is_none());
        assert!(p.of_host(MAIN).is_empty());
    }

    #[test]
    fn closing_the_host_closes_its_popouts_without_docking() {
        let p = Popouts::default();
        for (host, view) in [(MAIN, "inspector"), (MAIN, "events"), ("w-2", "events")] {
            p.open(host, &request(view)).unwrap();
        }
        assert_eq!(p.host_closed("w-2"), ["p-w-2-3"]);
        assert!(p.closed("p-w-2-3", false).is_none(), "nothing is docked back");
        assert_eq!(p.of_host(MAIN).len(), 2, "other hosts keep theirs");
    }

    #[test]
    fn commands_from_a_popout_reach_the_host_workspace() {
        let app = test_app(None);
        window(&app, MAIN);
        let host = CurrentWindow::of(&app, MAIN).unwrap();
        host.set_title("Incident");
        let from_popout = CurrentWindow::of(&app, "p-main-1").unwrap();
        assert!(Arc::ptr_eq(host.arc(), from_popout.arc()), "same workspace");
        assert_eq!(from_popout.label(), MAIN);
        let summary = crate::ask::ask(&app, "p-main-1", "workspace_summary", serde_json::json!({}), None).unwrap();
        assert!(summary.get("total").is_some(), "{summary}");
        assert!(
            app.state::<Windows>().get("p-main-1").is_none(),
            "a pop-out has no workspace of its own"
        );
        // A pop-out of a closed host resolves to nothing.
        app.screen().gone(&app, MAIN, crate::desk::Gone::Closed);
        assert!(CurrentWindow::of(&app, "p-main-1").is_err());
    }

    #[test]
    fn a_window_docks_only_the_popouts_of_its_own_group() {
        assert!(Popouts::may_dock(MAIN, "p-main-1"));
        assert!(Popouts::may_dock("p-main-2", "p-main-1"));
        assert!(!Popouts::may_dock(MAIN, "p-w-9-1") && !Popouts::may_dock(MAIN, MAIN));
    }

    #[test]
    fn moving_a_popout_tells_its_host_where_the_cursor_is() {
        let p = Popouts::default();
        p.open(MAIN, &request("inspector")).unwrap();
        let moved = p.dragged("p-main-1", (200.0, 100.0), 2.0).unwrap();
        assert_eq!((moved.view_id.as_str(), moved.x, moved.y), ("inspector", 100.0, 50.0));
        assert!(p.dragged("p-main-9", (1.0, 1.0), 1.0).is_none() && p.dragged(MAIN, (1.0, 1.0), 1.0).is_none());
        assert_eq!(to_logical(f64::NAN, 1.0, 1.0), None);
        assert_eq!(to_logical(1.0, 1.0, 0.0), None);
    }

    #[test]
    fn popouts_are_not_app_windows() {
        let app = test_app(None);
        for label in [MAIN, "p-main-1"] {
            window(&app, label);
        }
        let labels: Vec<String> = crate::window_manager::list(&app).into_iter().map(|w| w.label).collect();
        assert_eq!(labels, ["main"], "the tray and Window menu list app windows only");
        // Closing a pop-out always just closes it (no tray/quit question).
        assert_eq!(
            crate::window_manager::close_requested(&app, "p-main-1"),
            crate::window_manager::CloseDecision::Close
        );
        // Focusing a pop-out makes its host the target for files from other apps.
        crate::window_manager::focused(&app, "p-main-1");
        assert_eq!(crate::window_manager::target(&app).as_deref(), Some(MAIN));
    }

    /// Owning cannot change on a live window: "keep on top of Debrief" gives the pop-out a new window (the same panel,
    /// still popped out, nothing docked back).
    #[test]
    fn keeping_on_top_of_the_host_replaces_the_popout_without_docking_it_back() {
        let p = Popouts::default();
        let (first, _) = p.open(MAIN, &request("inspector")).unwrap();
        assert_eq!(p.keep_on_top(&first, false), Ok(None), "that way already");
        let fresh = p.keep_on_top(&first, true).unwrap().unwrap();
        let listed = p.list(MAIN, nowhere);
        assert_eq!(listed.len(), 1, "replaced, not duplicated");
        assert_eq!(
            (listed[0].label.as_str(), listed[0].view_id.as_str()),
            (fresh.as_str(), "inspector")
        );
        assert!(listed[0].keep_on_top);
        assert!(p.closed(&first, false).is_none(), "nothing is docked back");
        assert!(p.keep_on_top(MAIN, true).is_err() && p.keep_on_top(&first, true).is_err());
    }
}
