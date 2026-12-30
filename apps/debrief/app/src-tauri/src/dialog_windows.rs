//! Dialogs as real OS windows (ADR 0050): every dialog of Debrief (setup wizards, Settings, managers, About,
//! export and share wizards, pickers, confirmations that need more than a message box) is a window of its own,
//! owned by the Debrief window that opened it.
//!
//! A dialog belongs to a host window: its label is `d-<host>-<n>`, it has no workspace of its own
//! ([`crate::panel_windows::resolve`] gives it the host's, so every command works unchanged from inside it), it
//! hears the host's events and never outlives the host. One dialog window exists per dialog id and host: opening
//! it again focuses the existing one. A dialog can open dialogs of its own (a confirmation from Settings); the
//! answer goes to the window that opened it.
//!
//! * **Modal** dialogs disable their parent while they are open (owner window on Windows, child window on macOS,
//!   transient window on Linux; the UI also puts a scrim over the parent) and stay above it. On macOS the parent is
//!   NOT disabled natively: tao implements that as a sheet on the parent, and a child window of a parent that carries a
//!   sheet is never key, so the dialog showed greyed out and the app froze. There the UI scrim blocks the parent.
//! * **Modeless** dialogs are owned too (they stay above the parent and minimise with it) but the parent stays usable.
//!   Except on macOS, where a child window is confined to its parent's screen and vanishes when dragged to another
//!   display: modeless dialogs are independent windows there (see [`Parenting`]).
//!
//! This module decides; whoever shows the windows applies it. The input is checked and parked here at [`Dialogs::open`],
//! the dialog's window takes it with [`Dialogs::start_of`], and the result goes to the window that opened the dialog
//! ([`Dialogs::answered`]).
//!
//! Events: `debrief://dialog-result`, `debrief://dialog-closed` (to the parent), `debrief://dialog-close-requested` (to the dialog).

pub use crate::dialog_contracts::Modality;
use crate::dialog_contracts::{Contract, Contracts, Size};
use crate::dialog_placement::{self as placement, Remembered};
use crate::panel_windows::{valid_view_id, Bounds};
use crate::window_manager::clean_title;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Labels of dialog windows: `d-<host>-<n>`.
pub const LABEL_PREFIX: &str = "d-";
/// More dialog windows per host than this are refused.
pub const MAX_DIALOGS: usize = 8;
/// To the window that opened the dialog: it answered. Payload: [`DialogResult`].
pub const RESULT_EVENT: &str = "debrief://dialog-result";
/// To the window that opened the dialog: it is gone (with or without a result). Payload: [`DialogClosed`].
pub const CLOSED_EVENT: &str = "debrief://dialog-closed";
/// To the dialog: the user asked to close it (title bar, Cmd+W); the dialog decides and calls `dialog_close`.
pub const CLOSE_REQUESTED_EVENT: &str = "debrief://dialog-close-requested";

/// The largest input a dialog is opened with, and the largest result it answers with.
pub const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_RESULT_BYTES: usize = 1024 * 1024;
const MIN_SIZE: (f64, f64) = (320.0, 200.0);
const MAX_SIZE: f64 = 4096.0;
const DEFAULT_SIZE: (f64, f64) = (640.0, 520.0);
/// A dialog that did not answer a close request this long is closed anyway (a hung webview must not trap the user).
const CLOSE_GRACE: Duration = Duration::from_millis(1500);

/// How a dialog window is attached to its parent natively.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parenting {
    /// Owned / child / transient window: above the parent, minimised with it.
    Owned,
    /// An independent window (it can be dragged to any display).
    Independent,
}

impl Parenting {
    /// The parenting of a dialog of `modality` on the OS `os` (`std::env::consts::OS`).
    pub fn of(modality: Modality, os: &str) -> Parenting {
        match (os, modality) {
            ("macos", Modality::Modeless) => Parenting::Independent,
            _ => Parenting::Owned,
        }
    }
}

/// Whether opening a modal dialog disables its parent window natively (`set_enabled(false)`). Not on macOS, where that
/// begins a sheet on the parent and blocks the dialog's own window from becoming key.
pub fn disables_parent_natively(os: &str) -> bool {
    os != "macos"
}

/// The host of a dialog label (`d-main-3` -> `main`, `d-w-2-1` -> `w-2`), or `None`.
pub fn host_of(label: &str) -> Option<&str> {
    let rest = label.strip_prefix(LABEL_PREFIX)?;
    let (host, n) = rest.rsplit_once('-')?;
    let numeric = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    (numeric && !host.is_empty() && !host.starts_with(LABEL_PREFIX) && !host.starts_with(crate::panel_windows::LABEL_PREFIX))
        .then_some(host)
}

pub fn is_dialog(label: &str) -> bool {
    host_of(label).is_some()
}

/// What the UI asks for when opening a dialog. The kind, modality, required choice and minimum size are not asked for:
/// they come from the dialog's declared contract ([`Contracts`]), which Rust owns.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DialogRequest {
    pub dialog_id: String,
    /// Tells apart the windows of a dialog that is open once per input (a hash of the input; letters and digits).
    #[serde(default)]
    pub instance: Option<String>,
    pub title: String,
    /// The typed input of the dialog, handed to its webview through `dialog_take_input`.
    #[serde(default)]
    pub input: Option<Value>,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub min_width: Option<f64>,
    #[serde(default)]
    pub min_height: Option<f64>,
    /// What the UI remembered of this dialog: its size and its offset from the parent window (never an absolute
    /// screen position). The shell decides where it goes ([`crate::dialog_placement::place`]).
    #[serde(default)]
    pub remembered: Option<Remembered>,
}

/// A dialog window as the UI sees it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogInfo {
    pub label: String,
    pub dialog_id: String,
    /// The window existed already and was focused.
    pub existing: bool,
}

/// What a dialog's own webview needs to render.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogStart {
    pub dialog_id: String,
    pub title: String,
    pub modality: Modality,
    pub input: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogResult {
    pub label: String,
    pub dialog_id: String,
    pub result: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogClosed {
    pub label: String,
    pub dialog_id: String,
    /// Its size and its offset from the parent window when it closed (logical px), for remembering.
    pub remembered: Option<Remembered>,
}

#[derive(Debug, Clone)]
struct Entry {
    host: String,
    parent: String,
    dialog_id: String,
    instance: Option<String>,
    title: String,
    modality: Modality,
    required_choice: bool,
    input: Option<Value>,
    bounds: Option<Bounds>,
    asked: Option<Instant>,
    /// The window watchdog found its page not answering: nobody can make the required choice, so the OS close may.
    unresponsive: bool,
}

/// Which dialog windows exist, keyed by label. Whoever shows the windows keeps one.
pub struct Dialogs {
    map: Mutex<BTreeMap<String, Entry>>,
    next: AtomicU32,
    contracts: std::sync::Arc<Contracts>,
}

/// Debrief's dialog contracts: the file generated from the registry (`dialog-registry.ts`), embedded and parsed once.
/// This is the one line of Debrief glue; the rest of the module takes its contracts as a parameter.
pub fn debrief_contracts() -> std::sync::Arc<Contracts> {
    static CONTRACTS: std::sync::OnceLock<std::sync::Arc<Contracts>> = std::sync::OnceLock::new();
    CONTRACTS
        .get_or_init(|| {
            // The embedded file is validated by a test (and by the TypeScript spec that generates it); a broken one is
            // a build defect, so the app starts with no dialogs rather than with unchecked ones.
            std::sync::Arc::new(Contracts::parse(include_str!("../dialog-contracts.json")).unwrap_or_else(|e| {
                log::error!("{e}");
                Contracts::empty()
            }))
        })
        .clone()
}

impl Default for Dialogs {
    /// The contracts embedded in this build (`dialog-contracts.json`).
    fn default() -> Self {
        Self::with_contracts(debrief_contracts())
    }
}

impl Dialogs {
    /// Dialogs governed by `contracts`.
    pub fn with_contracts(contracts: std::sync::Arc<Contracts>) -> Self {
        Self {
            map: Mutex::default(),
            next: AtomicU32::default(),
            contracts,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Entry>> {
        crate::sync::lock(&self.map)
    }

    /// The window of `dialog_id` opened by `parent`, if there is one (the parent is the one waiting for the answer).
    fn find(&self, parent: &str, dialog_id: &str, instance: Option<&str>) -> Option<String> {
        self.lock()
            .iter()
            .find(|(_, e)| e.parent == parent && e.dialog_id == dialog_id && e.instance.as_deref() == instance)
            .map(|(l, _)| l.clone())
    }

    fn reserve(&self, entry: Entry) -> anyhow::Result<String> {
        let mut map = self.lock();
        if map.values().filter(|e| e.host == entry.host).count() >= MAX_DIALOGS {
            anyhow::bail!("At most {MAX_DIALOGS} dialogs can be open at once; close one first");
        }
        let label = format!("{LABEL_PREFIX}{}-{}", entry.host, self.next.fetch_add(1, Ordering::SeqCst) + 1);
        map.insert(label.clone(), entry);
        Ok(label)
    }

    fn remove(&self, label: &str) -> Option<Entry> {
        self.lock().remove(label)
    }

    fn get(&self, label: &str) -> Option<Entry> {
        self.lock().get(label).cloned()
    }

    /// Labels of the host's dialogs.
    pub fn of_host(&self, host: &str) -> Vec<String> {
        self.lock().iter().filter(|(_, e)| e.host == host).map(|(l, _)| l.clone()).collect()
    }

    /// Opens `request` for the window `caller`: the label its window gets, and the contract that says how it behaves.
    /// Only dialogs with a declared contract open; the contract, not the window, decides kind, modality and floor. The
    /// one that `caller` has open already is brought to the front instead (`existing`). When its window can't be made,
    /// give the label back with [`Dialogs::closed`].
    pub fn open(&self, caller: &str, request: &DialogRequest) -> anyhow::Result<(DialogInfo, Contract)> {
        validate(request)?;
        let contract = self
            .contracts
            .get(&request.dialog_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("this version of Debrief has no dialog {:?}", request.dialog_id))?;
        if request.instance.is_some() && !contract.instanced {
            anyhow::bail!("the dialog {} does not take an instance key", request.dialog_id);
        }
        let info = |label, existing| DialogInfo {
            label,
            dialog_id: request.dialog_id.clone(),
            existing,
        };
        if let Some(label) = self.find(caller, &request.dialog_id, request.instance.as_deref()) {
            return Ok((info(label, true), contract));
        }
        let label = self.reserve(Entry {
            host: crate::panel_windows::resolve(caller).to_string(),
            parent: caller.to_string(),
            dialog_id: request.dialog_id.clone(),
            instance: request.instance.clone(),
            title: clean_title(&request.title),
            modality: contract.modality,
            required_choice: contract.required_choice,
            input: request.input.clone(),
            bounds: None,
            asked: None,
            unresponsive: false,
        })?;
        Ok((info(label, false), contract))
    }

    /// What the dialog's own window needs to render; `None` for a window that is no dialog.
    pub fn start_of(&self, label: &str) -> Option<DialogStart> {
        self.get(label).map(|e| DialogStart {
            dialog_id: e.dialog_id,
            title: e.title,
            modality: e.modality,
            input: e.input,
        })
    }

    /// The user or the system asked to close a dialog window. It has no close button of its own, so on a modal this means
    /// Cancel: the dialog decides (unsaved edits), and one that does not answer in time is closed anyway.
    pub fn close_requested(&self, label: &str, now: Instant) -> CloseAnswer {
        let mut map = self.lock();
        let Some(entry) = map.get_mut(label) else {
            return CloseAnswer::Close;
        };
        if entry.required_choice {
            // No Cancel to map the request to: the dialog stays until it is answered, unless it cannot answer.
            return if entry.unresponsive {
                CloseAnswer::Close
            } else {
                CloseAnswer::Stay
            };
        }
        if entry.asked.is_some_and(|t| now.duration_since(t) >= CLOSE_GRACE) {
            return CloseAnswer::Close;
        }
        entry.asked = Some(now);
        CloseAnswer::Ask
    }

    /// The watchdog found a dialog not answering, or answering again. A required choice that hangs can then be closed by
    /// the system's close (rule 19: the way out never depends on what hangs).
    pub fn unresponsive(&self, label: &str, unresponsive: bool) {
        if let Some(e) = self.lock().get_mut(label) {
            e.unresponsive = unresponsive;
        }
    }

    /// A dialog moved or was resized: remember where it is.
    pub fn moved(&self, label: &str, bounds: Option<Bounds>) {
        if let Some(e) = self.lock().get_mut(label) {
            e.bounds = bounds;
        }
    }

    /// The dialog answered with `result` (`None`: dismissed): what its parent hears, and who that is.
    pub fn answered(&self, label: &str, result: Option<Value>) -> Result<Option<(String, DialogResult)>, String> {
        let entry = self.get(label).ok_or("this is not a dialog window")?;
        if result.as_ref().is_some_and(|r| r.to_string().len() > MAX_RESULT_BYTES) {
            return Err(format!("the dialog result is larger than {MAX_RESULT_BYTES} bytes"));
        }
        Ok(result.map(|r| {
            let result = DialogResult {
                label: label.to_string(),
                dialog_id: entry.dialog_id,
                result: Some(r),
            };
            (entry.parent, result)
        }))
    }

    /// A dialog window is gone; its parent stands at `parent_at`. `None`: it was no dialog, or it went with its host.
    pub fn closed(&self, label: &str, parent_at: impl FnOnce(&str) -> Option<(f64, f64)>) -> Option<AfterDialog> {
        let entry = self.remove(label)?;
        let at = entry.bounds.zip(parent_at(&entry.parent));
        Some(AfterDialog {
            frees_parent: entry.modality == Modality::Modal && self.modal_children_of(&entry.parent) == 0,
            parent: entry.parent,
            closed: DialogClosed {
                label: label.to_string(),
                dialog_id: entry.dialog_id,
                remembered: at.and_then(|(b, p)| placement::remembered_of(b, p)),
            },
        })
    }

    /// The host is gone: its dialogs close with it, and nobody is told. Their labels.
    pub fn host_closed(&self, host: &str) -> Vec<String> {
        let labels = self.of_host(host);
        for label in &labels {
            self.remove(label);
        }
        labels
    }

    fn modal_children_of(&self, parent: &str) -> usize {
        self.lock()
            .values()
            .filter(|e| e.parent == parent && e.modality == Modality::Modal)
            .count()
    }
}

/// What to do about a request to close a dialog's window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAnswer {
    Close,
    /// Tell the dialog ([`CLOSE_REQUESTED_EVENT`]); it decides.
    Ask,
    Stay,
}

/// What follows when a dialog window is gone. While Debrief ends, nothing does.
#[derive(Debug, Clone, PartialEq)]
pub struct AfterDialog {
    /// It gets the focus and hears [`CLOSED_EVENT`] with `closed`.
    pub parent: String,
    /// It was blocked by this dialog, and no other blocks it.
    pub frees_parent: bool,
    pub closed: DialogClosed,
}

/// A size within what a window can sensibly be; `None` for a value that is not a number.
fn clamp_size(v: Option<f64>, min: f64, default: f64) -> f64 {
    match v {
        Some(v) if v.is_finite() => v.clamp(min, MAX_SIZE),
        _ => default.max(min),
    }
}

/// The validated window geometry of a request: (width, height, min width, min height). The dialog's kind sets a floor
/// ([`Contract::min_size`]: a viewer is never smaller than 680x560) that a request cannot go below.
pub fn geometry(r: &DialogRequest, contract: &Contract) -> (f64, f64, f64, f64) {
    let floor = contract.min_size.unwrap_or(Size {
        width: MIN_SIZE.0,
        height: MIN_SIZE.1,
    });
    let min_w = clamp_size(r.min_width, MIN_SIZE.0, MIN_SIZE.0).max(floor.width);
    let min_h = clamp_size(r.min_height, MIN_SIZE.1, MIN_SIZE.1).max(floor.height);
    (
        clamp_size(r.width, min_w, DEFAULT_SIZE.0),
        clamp_size(r.height, min_h, DEFAULT_SIZE.1),
        min_w,
        min_h,
    )
}

/// Validates a request: a plausible dialog id, a title, an input within the cap.
pub fn validate(r: &DialogRequest) -> anyhow::Result<()> {
    if !valid_view_id(&r.dialog_id) {
        anyhow::bail!("not a dialog id: {:?}", r.dialog_id.chars().take(64).collect::<String>());
    }
    if r.instance
        .as_ref()
        .is_some_and(|i| i.is_empty() || i.len() > 16 || !i.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        anyhow::bail!("not an instance key");
    }
    if r.input.as_ref().is_some_and(|i| i.to_string().len() > MAX_INPUT_BYTES) {
        anyhow::bail!("the dialog input is larger than {MAX_INPUT_BYTES} bytes");
    }
    Ok(())
}

/// The title-bar buttons of a dialog window: (closable, minimizable, maximizable). None: every dialog, modal or
/// modeless, closes from its content (a Close or Cancel button, Escape, Cmd/Ctrl+W), and a window-manager close
/// request reaches the dialog as its own Close/Cancel ([`close_requested`]). Modeless windows stay resizable and movable.
pub fn title_buttons(_modality: Modality) -> (bool, bool, bool) {
    (false, false, false)
}

/// The window height (logical px) that fits `content` px of dialog content: within the minimum and `max` (the work
/// area's height less a margin), `None` for a value that is not a number.
pub fn fitted_height(content: f64, max: f64) -> Option<f64> {
    if !content.is_finite() || !max.is_finite() {
        return None;
    }
    Some(content.ceil().clamp(MIN_SIZE.1, max.clamp(MIN_SIZE.1, MAX_SIZE)))
}

/// The height a dialog window is set to when its content measures `content` px: fitted, but never below the dialog's
/// own floor (a viewer opens at 560 and is not fitted down to its first short state) and, for a viewer, never below
/// the height it has (a result being read does not shrink under the reader, even when the user made it taller).
pub fn fit_target(kind: crate::dialog_contracts::Kind, content: f64, max: f64, floor: f64, current: f64) -> Option<f64> {
    let fitted = fitted_height(content, max)?.max(floor);
    Some(if kind == crate::dialog_contracts::Kind::Viewer {
        fitted.max(current)
    } else {
        fitted
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::MAIN;

    /// Contracts for the ids these tests open (the real ones are checked against the table in `commands.rs`).
    fn test_contracts() -> std::sync::Arc<Contracts> {
        let entry = |id: &str, kind: &str, modality: &str, required: bool, instanced: bool, min: &str| {
            format!(
                r#""{id}": {{ "kind": "{kind}", "modality": "{modality}", "requiredChoice": {required}, "instanced": {instanced}, "minSize": {min}, "commands": [] }}"#
            )
        };
        let mut e = vec![
            entry("ai-setup", "form", "modeless", false, true, "null"),
            entry("settings", "tool", "modeless", false, false, "null"),
            entry("about", "viewer", "modeless", false, false, r#"{ "width": 680, "height": 560 }"#),
            entry("close-prompt", "decision", "modal", true, false, "null"),
            entry("unsaved-changes", "decision", "modal", false, false, "null"),
            entry("a", "form", "modeless", false, false, "null"),
            entry("b", "decision", "modal", false, false, "null"),
            entry("x", "decision", "modal", false, false, "null"),
            entry("confirm-x", "decision", "modal", false, false, "null"),
            entry("too-many", "form", "modeless", false, false, "null"),
        ];
        e.extend((0..MAX_DIALOGS).map(|i| entry(&format!("d{i}"), "form", "modeless", false, false, "null")));
        let json = format!(r#"{{ "version": 1, "base": [], "dialogs": {{ {} }} }}"#, e.join(","));
        std::sync::Arc::new(Contracts::parse(&json).expect("test contracts"))
    }

    fn contract(id: &str) -> Contract {
        test_contracts().get(id).expect("test contract").clone()
    }

    fn request(id: &str) -> DialogRequest {
        DialogRequest {
            dialog_id: id.into(),
            instance: None,
            title: "Set up the AI assistant".into(),
            input: Some(serde_json::json!({ "modelId": "m1" })),
            width: Some(760.0),
            height: None,
            min_width: None,
            min_height: None,
            remembered: None,
        }
    }

    #[test]
    fn a_dialog_window_is_fitted_to_its_content_within_bounds() {
        assert_eq!(fitted_height(180.2, 900.0), Some(MIN_SIZE.1.max(181.0)));
        assert_eq!(fitted_height(50.0, 900.0), Some(MIN_SIZE.1));
        assert_eq!(fitted_height(5000.0, 700.0), Some(700.0));
        assert_eq!(fitted_height(f64::NAN, 700.0), None);
        assert_eq!(fitted_height(300.0, f64::INFINITY), None);
    }

    #[test]
    fn a_viewer_is_never_fitted_below_its_floor_or_shrunk_and_a_decision_fits_exactly() {
        use crate::dialog_contracts::Kind::{Decision, Viewer};
        // A viewer opened at 560 with a short first state stays 560; it grows with the content; it never shrinks.
        assert_eq!(fit_target(Viewer, 300.0, 900.0, 560.0, 560.0), Some(560.0));
        assert_eq!(fit_target(Viewer, 700.0, 900.0, 560.0, 560.0), Some(700.0));
        assert_eq!(
            fit_target(Viewer, 600.0, 900.0, 560.0, 800.0),
            Some(800.0),
            "the user made it taller"
        );
        assert_eq!(fit_target(Viewer, 5000.0, 700.0, 560.0, 560.0), Some(700.0), "up to the screen");
        // A decision is exactly its content (the shell only ever asks to grow).
        assert_eq!(fit_target(Decision, 181.0, 900.0, MIN_SIZE.1, 520.0), Some(MIN_SIZE.1.max(181.0)));
        assert_eq!(fit_target(Decision, f64::NAN, 900.0, MIN_SIZE.1, 520.0), None);
    }

    #[test]
    fn macos_modeless_dialogs_are_independent_and_macos_never_disables_the_parent_natively() {
        use Modality::*;
        assert_eq!(Parenting::of(Modeless, "macos"), Parenting::Independent);
        assert_eq!(Parenting::of(Modal, "macos"), Parenting::Owned);
        for os in ["windows", "linux"] {
            assert_eq!(Parenting::of(Modeless, os), Parenting::Owned);
            assert!(disables_parent_natively(os));
        }
        assert!(!disables_parent_natively("macos"));
    }

    #[test]
    fn labels_parse_to_their_host_and_are_not_popouts() {
        assert_eq!(host_of("d-main-1"), Some("main"));
        assert_eq!(host_of("d-w-2-13"), Some("w-2"));
        for not in [
            "main",
            "d-",
            "d-main",
            "d-main-x",
            "d-d-main-1-2",
            "d-p-main-1-2",
            "p-main-1",
            "x-main-1",
        ] {
            assert_eq!(host_of(not), None, "{not}");
        }
        assert!(is_dialog("d-main-1") && !is_dialog("p-main-1"));
        assert_eq!(crate::panel_windows::resolve("d-w-2-4"), "w-2");
        assert!(!crate::panel_windows::is_popout("d-main-1"));
    }

    #[test]
    fn requests_are_validated_and_sizes_bounded() {
        assert!(validate(&request("ai-setup")).is_ok());
        for bad in ["", "../x", "a b", "x?y", &"x".repeat(65)] {
            assert!(validate(&request(bad)).is_err(), "{bad}");
        }
        let mut big = request("ai-setup");
        big.input = Some(Value::String("x".repeat(MAX_INPUT_BYTES + 1)));
        assert!(validate(&big).unwrap_err().to_string().contains("larger"));
        for bad in ["", "a b", "../x", &"x".repeat(17)] {
            let mut r = request("a");
            r.instance = Some(bad.to_string());
            assert!(validate(&r).is_err(), "{bad}");
        }
        let mut r = request("a");
        r.width = Some(f64::NAN);
        r.height = Some(1e9);
        r.min_width = Some(10.0);
        assert_eq!(geometry(&r, &contract("a")), (DEFAULT_SIZE.0, MAX_SIZE, MIN_SIZE.0, MIN_SIZE.1));
        // The kind's floor wins over a smaller request: a viewer is never below 680x560.
        // A remembered place is an offset from the parent; absolute bounds are refused.
        assert!(serde_json::from_value::<DialogRequest>(
            serde_json::json!({ "dialogId": "a", "title": "t", "bounds": { "x": 1, "y": 1, "width": 400, "height": 300 } })
        )
        .is_err());
        let r: DialogRequest = serde_json::from_value(
            serde_json::json!({ "dialogId": "a", "title": "t", "remembered": { "dx": 1, "dy": 2, "width": 400, "height": 300 } }),
        )
        .unwrap();
        assert_eq!(r.remembered.map(|m| (m.dx, m.dy)), Some((1.0, 2.0)));
        let mut small = request("about");
        small.width = Some(400.0);
        small.height = Some(300.0);
        small.min_width = Some(320.0);
        small.min_height = Some(200.0);
        assert_eq!(geometry(&small, &contract("about")), (680.0, 560.0, 680.0, 560.0));
        assert!(serde_json::from_value::<DialogRequest>(serde_json::json!({ "dialogId": "a", "title": "t", "evil": 1 })).is_err());
        // The webview cannot choose its own modality or required choice: those come from the contract.
        for field in ["modality", "requiredChoice"] {
            let mut v = serde_json::json!({ "dialogId": "a", "title": "t" });
            v[field] = serde_json::json!("modal");
            assert!(serde_json::from_value::<DialogRequest>(v).is_err(), "{field}");
        }
    }

    #[test]
    fn no_dialog_window_has_title_bar_buttons() {
        for modality in [Modality::Modal, Modality::Modeless] {
            assert_eq!(title_buttons(modality), (false, false, false), "{modality:?}");
        }
    }

    fn dialogs() -> Dialogs {
        Dialogs::with_contracts(test_contracts())
    }

    fn opened(d: &Dialogs, caller: &str, id: &str) -> String {
        d.open(caller, &request(id)).unwrap().0.label
    }

    #[test]
    fn opening_twice_focuses_the_one_window_and_hands_the_input_to_it_only() {
        let d = dialogs();
        let (first, _) = d.open(MAIN, &request("ai-setup")).unwrap();
        assert_eq!((first.label.as_str(), first.existing), ("d-main-1", false));
        assert_eq!(crate::panel_windows::resolve("d-main-1"), MAIN, "it works on its host's workspace");
        let (again, _) = d.open(MAIN, &request("ai-setup")).unwrap();
        assert_eq!((again.label.as_str(), again.existing), ("d-main-1", true));
        // One window per input for an instanced dialog; one per parent for the others.
        let mut keyed = request("ai-setup");
        keyed.instance = Some("k2".into());
        assert!(!d.open(MAIN, &keyed).unwrap().0.existing);
        assert_eq!(opened(&d, "w-2", "ai-setup"), "d-w-2-3");
        // A dialog's own dialog belongs to the same host.
        assert_eq!(opened(&d, "d-main-1", "confirm-x"), "d-main-4");
        let start = d.start_of("d-main-1").unwrap();
        assert_eq!(start.input.unwrap()["modelId"], "m1");
        assert!(d.start_of(MAIN).is_none(), "only a dialog has an input");
    }

    #[test]
    fn only_dialogs_with_a_contract_open_and_the_contract_decides_modality() {
        let d = dialogs();
        let e = d.open(MAIN, &request("not-a-dialog")).unwrap_err().to_string();
        assert!(e.contains("no dialog"), "{e}");
        let mut keyed = request("about");
        keyed.instance = Some("k1".into());
        assert!(
            d.open(MAIN, &keyed).unwrap_err().to_string().contains("instance"),
            "only an instanced dialog takes a key"
        );
        // The close prompt is a modal required choice by contract, whatever the window asks.
        let (_, contract) = d.open(MAIN, &request("close-prompt")).unwrap();
        assert_eq!((contract.modality, contract.required_choice), (Modality::Modal, true));
        assert_eq!(d.start_of("d-main-1").unwrap().modality, Modality::Modal);
    }

    #[test]
    fn the_embedded_contracts_open_every_dialog_the_registry_defines() {
        let d = Dialogs::default();
        let contracts = debrief_contracts();
        assert!(contracts.ids().count() > 0, "the embedded contracts were read");
        // MAX_DIALOGS per host: open and close in turn.
        for id in contracts.ids() {
            let (info, c) = d.open(MAIN, &request(id)).unwrap_or_else(|e| panic!("{id}: {e}"));
            let entry = d.get(&info.label).unwrap();
            assert_eq!((entry.modality, entry.required_choice), (c.modality, c.required_choice), "{id}");
            assert_eq!(d.host_closed(MAIN), [info.label]);
        }
    }

    #[test]
    fn at_most_eight_dialogs_per_host() {
        let d = dialogs();
        for i in 0..MAX_DIALOGS {
            opened(&d, MAIN, &format!("d{i}"));
        }
        assert!(d.open(MAIN, &request("too-many")).unwrap_err().to_string().contains("At most 8"));
        assert_eq!(d.host_closed(MAIN).len(), MAX_DIALOGS, "the host takes them along");
        assert!(d.of_host(MAIN).is_empty());
    }

    #[test]
    fn a_result_goes_to_the_parent_and_closing_reports_where_the_window_was() {
        let d = dialogs();
        let label = opened(&d, MAIN, "ai-setup");
        let (to, answer) = d.answered(&label, Some(serde_json::json!(true))).unwrap().expect("an answer");
        assert_eq!(to, MAIN);
        assert_eq!(
            serde_json::to_value(answer).unwrap(),
            serde_json::json!({ "label": "d-main-1", "dialogId": "ai-setup", "result": true })
        );
        let bounds = Bounds {
            x: 130.0,
            y: 90.0,
            width: 700.0,
            height: 500.0,
        };
        d.moved(&label, Some(bounds));
        let after = d.closed(&label, |_| Some((100.0, 50.0))).unwrap();
        assert!(!after.frees_parent, "a modeless dialog blocked nobody");
        // The remembered place is an offset from the parent, never an absolute position.
        assert_eq!(after.closed.remembered, placement::remembered_of(bounds, (100.0, 50.0)));
        assert!(after.closed.remembered.is_some());
        assert!(d.closed(&label, |_| None).is_none(), "closed once");
        // Dismissed: the parent only hears that it closed.
        let label = opened(&d, MAIN, "ai-setup");
        assert_eq!(d.answered(&label, None), Ok(None));
    }

    #[test]
    fn a_parent_is_free_again_when_its_last_modal_dialog_is_gone() {
        let d = dialogs();
        let (a, b) = (opened(&d, MAIN, "unsaved-changes"), opened(&d, MAIN, "confirm-x"));
        assert!(!d.closed(&a, |_| None).unwrap().frees_parent, "the other one still blocks it");
        assert!(d.closed(&b, |_| None).unwrap().frees_parent);
    }

    #[test]
    fn oversized_results_are_refused_and_only_dialogs_may_close() {
        let d = dialogs();
        let label = opened(&d, MAIN, "ai-setup");
        let big = Some(Value::String("x".repeat(MAX_RESULT_BYTES + 1)));
        assert!(d.answered(&label, big).is_err());
        assert!(d.answered(MAIN, None).is_err());
    }

    #[test]
    fn a_close_request_goes_to_the_dialog_first_and_a_hung_dialog_is_closed_anyway() {
        let (d, t0) = (dialogs(), Instant::now());
        let label = opened(&d, MAIN, "settings");
        assert_eq!(d.close_requested(&label, t0), CloseAnswer::Ask, "the dialog decides");
        assert_eq!(
            d.close_requested(&label, t0 + CLOSE_GRACE),
            CloseAnswer::Close,
            "no answer: closed anyway"
        );
        assert_eq!(d.close_requested("d-main-9", t0), CloseAnswer::Close, "unknown windows just close");
    }

    #[test]
    fn a_required_choice_stays_until_it_is_answered_or_its_page_hangs() {
        let (d, t0) = (dialogs(), Instant::now());
        let label = opened(&d, MAIN, "close-prompt");
        assert_eq!(d.close_requested(&label, t0), CloseAnswer::Stay);
        assert_eq!(
            d.close_requested(&label, t0 + CLOSE_GRACE * 2),
            CloseAnswer::Stay,
            "never closed behind the user's back"
        );
        // The watchdog decided that it does not answer: nothing could ever answer the choice.
        d.unresponsive(&label, true);
        assert_eq!(d.close_requested(&label, t0), CloseAnswer::Close);
        d.unresponsive(&label, false);
        assert_eq!(
            d.close_requested(&label, t0),
            CloseAnswer::Stay,
            "it answers again: the choice is required again"
        );
        d.unresponsive("d-main-9", true);
    }
}
