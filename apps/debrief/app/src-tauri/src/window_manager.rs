//! Window operations: opening, listing, revealing and closing windows, and the window commands. What closing the last window does, the kit
//! decides and asks.
//!
//! Commands: `new_window`, `close_window`, `list_windows`, `focus_window`,
//! `set_window_title`, `resolve_open`.
//! Events: `debrief://windows-changed` (all windows) and `debrief://open-ask` (the window concerned).

use crate::app::App;
use crate::desk::{Gone, Look, Mirror, Opening};
use crate::notify::{notify, NotificationKind};
use crate::window_prefs::{OnClose, SharedPrefs, WindowPrefs, WINDOW_SECTION};
use crate::windows::{emit_to_window, label_order, queue_granted, queue_open, CurrentWindow, Windows, MAIN};
use crate::{err, CmdResult};
use serde::{Deserialize, Serialize};

pub const WINDOWS_EVENT: &str = "debrief://windows-changed";
pub const OPEN_ASK_EVENT: &str = "debrief://open-ask";
pub const DEFAULT_TITLE: &str = "Debrief";
const MAX_TITLE: usize = 200;
/// More windows than this are refused (each holds a workspace in memory).
const MAX_WINDOWS: usize = 32;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub label: String,
    pub title: String,
    pub focused: bool,
    pub visible: bool,
}

/// What a window's end sets off, once its browser is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterClose {
    /// Its live tail, plugins and workspace.
    FreeWorkspace,
    /// What the features keep for it.
    FreeFeatures,
    /// Its saved session: a closed window is not restored.
    ForgetSession,
    /// The other windows and the tray learn it.
    TellOthers,
}

/// The steps after a window went, in order. The session goes before its store: a break-off in between leaves a store that no session names, which
/// the next start removes, and never a session without its store. The session of one that could not be made stays, and while Debrief quits that of every window:
/// the next start can restore it.
fn after_close(exiting: bool, why: Gone) -> &'static [AfterClose] {
    use AfterClose::*;
    match (exiting, why) {
        (true, _) => &[FreeWorkspace, FreeFeatures],
        (false, Gone::NotMade) => &[FreeWorkspace, FreeFeatures, TellOthers],
        (false, Gone::Closed) if crate::lifecycle::sessions::planted("a_closed_window_is_forgotten_unless") => {
            &[FreeWorkspace, FreeFeatures, ForgetSession, TellOthers]
        }
        (false, Gone::Closed) => &[ForgetSession, FreeWorkspace, FreeFeatures, TellOthers],
    }
}

/// A window title from the UI: one line, at most 200 characters, never empty.
pub fn clean_title(title: &str) -> String {
    let t: String = title.chars().filter(|c| !c.is_control()).take(MAX_TITLE).collect();
    let t = t.trim();
    if t.is_empty() {
        DEFAULT_TITLE.to_string()
    } else {
        t.to_string()
    }
}

/// The open windows, `main` first.
pub fn list(app: &App) -> Vec<WindowInfo> {
    let windows = app.state::<Windows>();
    let mut out: Vec<WindowInfo> = app
        .desk()
        .windows()
        .into_iter()
        .filter_map(|label| {
            let look = app.desk().look(&label)?;
            let title = windows.get(&label).map(|s| s.title()).filter(|t| !t.is_empty());
            Some(WindowInfo {
                title: title.unwrap_or_else(|| DEFAULT_TITLE.into()),
                focused: look.focused,
                visible: look.visible,
                label,
            })
        })
        .collect();
    out.sort_by_key(|w| label_order(&w.label));
    out
}

/// The window's thread says how a window stands now: it is written down, and when that is news, everybody hears of it. Orders
/// ([`crate::desk::Desk`]) tell nobody anything; what they did is told here.
pub fn seen(app: &App, mirror: &Mirror, label: &str, look: Look) {
    if mirror.shows(label, look) {
        changed(app);
    }
}

/// Tells every window and the tray that the window list changed.
pub fn changed(app: &App) {
    let _ = app.emit(WINDOWS_EVENT, list(app));
}

/// Opens a new, empty window with its own workspace; `pending` is opened by
/// its UI on startup. Returns the window's label.
pub fn open_new(app: &App, pending: Vec<String>) -> anyhow::Result<String> {
    open_as(app, pending, Opening::Shown)
}

/// [`open_new`], and the window may stay hidden.
pub(crate) fn open_as(app: &App, pending: Vec<String>, opening: Opening) -> anyhow::Result<String> {
    let windows = app.state::<Windows>();
    if app.desk().windows().len() >= MAX_WINDOWS {
        anyhow::bail!("Debrief already has {MAX_WINDOWS} windows open; close one first");
    }
    let label = windows.next_label();
    let state = windows.get_or_create(&label)?;
    crate::paths::grant_read_all(app, &label, &pending, crate::paths::GrantSource::CommandLine);
    state.queue(pending);
    // Before the order: the window can be gone again when it returns, and then nobody would free what the features made.
    crate::window_scoped::created(app, &label);
    if let Err(e) = app.desk().open(&label, opening) {
        windows.remove(&label, Gone::NotMade);
        crate::window_scoped::destroyed(app, &label);
        anyhow::bail!("could not open a window: {e}");
    }
    windows.note_focus(&label);
    log::info!(Windows = app.desk().windows().len() as u64; "Window opened");
    changed(app);
    Ok(label)
}

/// Shows, restores and focuses a window.
pub fn reveal(app: &App, label: &str) -> CmdResult<()> {
    crate::error::lift(app.desk().reveal(label))
}

/// The window files and tray actions go to: the last focused one, else `main`, else any.
pub fn target(app: &App) -> Option<String> {
    let there = |label: &String| app.desk().look(label).is_some();
    app.state::<Windows>()
        .last_focused()
        .filter(there)
        .or_else(|| Some(MAIN.to_string()).filter(there))
        .or_else(|| list(app).into_iter().next().map(|w| w.label))
}

/// Asks a window's user whether files from another app open there or in a new window.
pub fn ask_open(app: &App, label: &str, paths: Vec<String>) {
    let names: Vec<String> = paths
        .iter()
        .map(|p| {
            std::path::Path::new(p)
                .file_name()
                .map_or_else(|| p.clone(), |n| n.to_string_lossy().into_owned())
        })
        .collect();
    match CurrentWindow::of(app, label) {
        Ok(win) => {
            // One question at a time. What comes while it is open waits with the rest, and the answer is for all.
            if win.add_pending_ask(paths) {
                emit_to_window(
                    app,
                    label,
                    OPEN_ASK_EVENT,
                    serde_json::json!({ "count": names.len(), "names": names }),
                );
            }
        }
        Err(e) => log::warn!("could not ask where to open files: {e}"),
    }
}

/// Quits Debrief; windows destroyed from now on keep their sessions for recovery.
pub fn quit(app: &App) {
    begin_quit(app);
    app.system().end();
}

/// What quitting does before the program ends: windows destroyed from now on keep their sessions.
fn begin_quit(app: &App) {
    app.state::<Windows>().set_exiting();
    log::info!(Windows = app.desk().windows().len() as u64; "Quit requested");
}

/// Tells the user an import finished in a window that is not in front.
pub fn import_finished(app: &App, label: &str, events: u64) {
    crate::names::after_import(app, label);
    let title = app.state::<Windows>().get(label).map(|s| s.title()).unwrap_or_default();
    let place = if title.is_empty() {
        "a background window".to_string()
    } else {
        format!("\u{201c}{title}\u{201d}")
    };
    let Some(look) = app.desk().look(label) else { return };
    let body = format!("{events} events loaded in {place}.");
    notify(
        app,
        NotificationKind::ImportFinished,
        look.focused && look.visible,
        "Import finished",
        &body,
    );
}

/// A window came to the front: files from other apps go there.
pub fn focused(app: &App, label: &str) {
    app.state::<Windows>().note_focus(label);
    crate::notification_centre::on_focus(app, label);
}

/// A window has painted its first frame. The start-up work that the main window did not need starts now.
pub fn painted(app: &App, label: &str) {
    if label == MAIN {
        crate::startup_timings::mark(app, crate::startup_timings::Mark::FirstPaint);
        crate::after_first_paint::first_paint(app);
    }
    log::info!(Window = label; "Window {label} ready");
}

/// Files were dropped on a window. They are the user's choice: commands of this window may read them, and they open there.
pub fn dropped(app: &App, label: &str, paths: Vec<String>) {
    crate::paths::grant_read_all(app, label, &paths, crate::paths::GrantSource::Drop);
    queue_granted(app, label, paths);
}

/// The window's thread says that a window is gone, and why. It leaves the list first, so that nobody is told of one that still holds it; then
/// its workspace is freed and its background work stops. The session of a closed window is forgotten, unless Debrief is quitting. A second word
/// about the same window does nothing.
pub fn gone(app: &App, mirror: &Mirror, label: &str, why: Gone) {
    if mirror.gone(label) {
        destroyed(app, label, why);
    }
}

fn destroyed(app: &App, label: &str, why: Gone) {
    log::info!(Window = label, Made = why != Gone::NotMade; "Window destroyed");
    crate::browser::owner_destroyed(app, label);
    let windows = app.state::<Windows>();
    for step in after_close(windows.exiting(), why) {
        match step {
            AfterClose::FreeWorkspace => {
                // Off the main thread and bounded (see `lifecycle::teardown_step`): dropping the state stops its live
                // tail, deactivates its plugins and frees the workspace; the registries notify the tray and windows.
                use crate::lifecycle::{teardown_step, TEARDOWN_STEP_LIMIT};
                let state = windows.remove(label, why);
                teardown_step("window state", TEARDOWN_STEP_LIMIT, move || drop(state));
            }
            // See `window_scoped`.
            AfterClose::FreeFeatures => crate::window_scoped::destroyed(app, label),
            AfterClose::ForgetSession => {
                // Nothing to do when the closing did it, as it should. The window is gone now, so nobody can be asked any more.
                if let Err(e) = app.state::<crate::lifecycle::Lifecycle>().close_session(label) {
                    log::warn!(Window = label; "The work of a closed window could not be removed ({e}): the next start opens it again");
                }
            }
            AfterClose::TellOthers => changed(app),
        }
    }
}

/// Opens a new, empty window and focuses it.
pub async fn new_window(app: App) -> CmdResult<WindowInfo> {
    let label = open_new(&app, Vec::new()).map_err(err)?;
    list(&app)
        .into_iter()
        .find(|w| w.label == label)
        .ok_or_else(|| "the window closed".into())
}

/// Quits Debrief: every window closes at once (File ▸ Exit, Debrief ▸ Quit Debrief). The UI asks about unsaved work in the
/// calling window first; other windows keep their autosaved sessions.
pub async fn quit_app(app: App) -> CmdResult<()> {
    quit(&app);
    Ok(())
}

/// Closes the calling window as its close button does (the close setting applies).
pub async fn close_window(app: App, label: String) -> CmdResult<()> {
    crate::error::lift(app.desk().close(&label))
}

pub async fn list_windows(app: App) -> Vec<WindowInfo> {
    list(&app)
}

pub async fn focus_window(app: App, label: String) -> CmdResult<()> {
    reveal(&app, &label)
}

/// Sets the calling window's title (the UI shows the project name there).
pub async fn set_window_title(app: App, state: CurrentWindow, title: String) -> CmdResult<()> {
    let title = clean_title(&title);
    if state.title() == title {
        return Ok(());
    }
    app.desk().set_title(state.label(), &title)?;
    state.set_title(&title);
    changed(&app);
    Ok(())
}

/// What the last window does when it closes is the person's setting from now on. When that can't be stored, the log says so.
pub fn remember_close(app: &App, on_close: OnClose) {
    let prefs = WindowPrefs {
        on_close,
        ..app.state::<SharedPrefs>().get()
    };
    match crate::settings::store(app).set(WINDOW_SECTION, &prefs.to_json()) {
        Ok(r) if r.applied => {}
        Ok(_) => log::warn!("the close choice could not be remembered"),
        Err(e) => log::warn!("the close choice could not be remembered: {e}"),
    }
}

/// The user's answer to `debrief://open-ask`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenChoice {
    /// Open the waiting files in the asking window.
    Here,
    NewWindow,
    /// The dialog was dismissed: the waiting files are dropped.
    Cancel,
}

/// The user's answer to `debrief://open-ask`: open the waiting files in this window
/// or a new one, or drop them. The files are taken either way, so a later
/// answer opens nothing.
pub async fn resolve_open(app: App, state: CurrentWindow, choice: OpenChoice) -> CmdResult<()> {
    let paths = state.take_pending_ask();
    if paths.is_empty() {
        return Ok(());
    }
    match choice {
        OpenChoice::Here => queue_open(&app, state.label(), paths),
        OpenChoice::NewWindow => {
            open_new(&app, paths).map_err(err)?;
        }
        OpenChoice::Cancel => log::info!(Files = paths.len() as u64; "Opening files from another app cancelled"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Now as _;
    use crate::test_support::{main_window, test_app, window};
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_closed_window_is_forgotten_unless_debrief_quits() {
        use AfterClose::*;
        for (exiting, why, steps) in [
            (false, Gone::Closed, &[ForgetSession, FreeWorkspace, FreeFeatures, TellOthers][..]),
            (false, Gone::NotMade, &[FreeWorkspace, FreeFeatures, TellOthers]),
            (true, Gone::Closed, &[FreeWorkspace, FreeFeatures]),
            (true, Gone::NotMade, &[FreeWorkspace, FreeFeatures]),
        ] {
            assert_eq!(after_close(exiting, why), steps, "{exiting} {why:?}");
        }
    }

    /// A start opens the work of the last run, and the system refuses the window. Nobody closed anything.
    #[test]
    fn a_window_that_could_not_be_made_leaves_its_session_and_is_in_no_list() {
        let d = crate::test_support::TempDir::new("window-not-made");
        let life = crate::lifecycle::Lifecycle::begin(Some(d.0.clone()), false);
        let app = crate::test_support::test_app_with(None, |parts| parts.lifecycle = life.into());
        let project = debrief_core::project::ProjectFile {
            version: 1,
            name: "saved".into(),
            ..Default::default()
        };
        let life = app.state::<crate::lifecycle::Lifecycle>();
        life.save_session("w-2", &project, crate::lifecycle::Holds::Work).unwrap();
        let saved = crate::lifecycle::keep::tests::file_of(life, "w-2").unwrap();
        let main = window(&app, MAIN);
        let lists = Arc::new(Mutex::new(Vec::new()));
        let heard = lists.clone();
        main.listen(WINDOWS_EVENT, move |e| heard.lock().unwrap().push(e.payload().to_string()));
        assert_eq!(open_new(&app, Vec::new()).unwrap(), "w-2");
        let work = Arc::downgrade(&app.state::<Windows>().get("w-2").unwrap());
        app.screen().gone(&app, "w-2", Gone::NotMade);
        assert!(saved.try_exists().unwrap(), "its work can be restored");
        assert!(work.upgrade().is_none(), "its workspace is free");
        assert!(app.desk().look("w-2").is_none());
        let lists = lists.lock().unwrap();
        assert!(
            lists.first().unwrap().contains("w-2") && !lists.last().unwrap().contains("w-2"),
            "{lists:?}"
        );
    }

    /// The session names the store; without it the notes and the pasted texts would be lost.
    #[test]
    fn a_window_that_could_not_be_made_leaves_the_store_of_its_session_and_a_closed_one_takes_it_along() {
        paddock_testkit::only_on_ci!("removes a store");
        for (why, stays) in [(Gone::NotMade, true), (Gone::Closed, false)] {
            let d = crate::test_support::TempDir::new("window-not-made-store");
            let life = crate::lifecycle::Lifecycle::begin(Some(d.0.clone()), false);
            let app = crate::test_support::test_app_with(None, |parts| parts.lifecycle = life.into());
            open_new(&app, Vec::new()).unwrap();
            let state = app.state::<Windows>().get("w-2").unwrap();
            let store = state.engine.store().unwrap().store_dir();
            drop(state);
            let project = debrief_core::project::ProjectFile {
                version: 1,
                store: Some(store.to_string_lossy().into_owned()),
                ..Default::default()
            };
            let life = app.state::<crate::lifecycle::Lifecycle>();
            life.save_session("w-2", &project, crate::lifecycle::Holds::Work).unwrap();
            assert!(store.try_exists().unwrap());
            app.screen().gone(&app, "w-2", why);
            assert_eq!(store.try_exists().unwrap(), stays, "{why:?}");
        }
    }

    /// The window can be gone before the one that opened it goes on.
    #[test]
    fn features_hear_of_a_window_before_it_is_made_and_of_its_end_when_nobody_makes_it() {
        let app = crate::test_support::test_app(None);
        let heard = Arc::new(Mutex::new(Vec::new()));
        let (made, ended) = (heard.clone(), heard.clone());
        crate::window_scoped::register(
            &app,
            crate::window_scoped::Scope::on_destroyed("test", move |_, l| ended.lock().unwrap().push(format!("gone {l}"))).with_created(
                move |app, l| {
                    let there = app.desk().look(l).is_some();
                    made.lock().unwrap().push(format!("new {l}, ordered: {there}"));
                },
            ),
        );
        open_new(&app, Vec::new()).unwrap();
        app.screen().stops_taking_orders();
        assert!(open_new(&app, Vec::new()).is_err());
        assert_eq!(
            *heard.lock().unwrap(),
            ["new w-2, ordered: false", "new w-3, ordered: false", "gone w-3"]
        );
        assert!(app.state::<Windows>().get("w-3").is_none());
    }

    /// The rule at the place that deletes: the file of the saved session is there or gone.
    #[test]
    fn a_window_that_closes_while_debrief_quits_keeps_its_saved_session() {
        paddock_testkit::only_on_ci!("removes a session");
        for quits in [true, false] {
            let d = crate::test_support::TempDir::new("window-session");
            let project = debrief_core::project::ProjectFile {
                version: 1,
                name: "saved".into(),
                ..Default::default()
            };
            let life = crate::lifecycle::Lifecycle::begin(Some(d.0.clone()), false);
            let app = crate::test_support::test_app_with(None, |parts| parts.lifecycle = life.into());
            let life = app.state::<crate::lifecycle::Lifecycle>();
            life.save_session("w-2", &project, crate::lifecycle::Holds::Work).unwrap();
            let saved = crate::lifecycle::keep::tests::file_of(life, "w-2").unwrap();
            window(&app, "w-2");
            if quits {
                begin_quit(app.handle());
            }
            app.screen().gone(&app, "w-2", Gone::Closed);
            assert_eq!(saved.try_exists().unwrap(), quits, "quits: {quits}");
        }
    }

    #[test]
    fn titles_are_cleaned() {
        assert_eq!(clean_title("  Incident\n — Debrief "), "Incident — Debrief");
        assert_eq!(clean_title("\u{7}"), DEFAULT_TITLE);
        assert_eq!(clean_title(&"x".repeat(500)).len(), MAX_TITLE);
    }

    #[test]
    fn windows_open_list_reveal_and_free_their_workspace() {
        let app = test_app(None);
        let h = app.handle().clone();
        let main = window(&app, MAIN);
        let changes = Arc::new(Mutex::new(0));
        let c = changes.clone();
        main.listen(WINDOWS_EVENT, move |_| *c.lock().unwrap() += 1);

        let label = open_new(&h, vec!["/x".into()]).unwrap();
        assert_eq!(label, "w-2");
        assert_eq!(CurrentWindow::of(&h, &label).unwrap().take_pending(), ["/x"]);
        let info = crate::runtime::block_on(new_window(h.clone())).unwrap();
        assert_eq!(info.label, "w-3");
        assert_eq!(info.title, DEFAULT_TITLE);
        let labels: Vec<String> = list_windows(h.clone()).now().into_iter().map(|w| w.label).collect();
        assert_eq!(labels, ["main", "w-2", "w-3"]);
        assert!(*changes.lock().unwrap() >= 2, "every window hears about new windows");
        assert_eq!(target(&h).as_deref(), Some("w-3"), "the newest window has the focus");
        focus_window(h.clone(), "w-2".into()).now().unwrap();
        assert!(focus_window(h.clone(), "w-99".into()).now().is_err());

        // Titles reach the window list.
        set_window_title(h.clone(), CurrentWindow::of(&h, "w-2").unwrap(), "Incident — Debrief".into())
            .now()
            .unwrap();
        set_window_title(h.clone(), CurrentWindow::of(&h, "w-2").unwrap(), "Incident — Debrief".into())
            .now()
            .unwrap();
        assert!(list(&h).iter().any(|w| w.title == "Incident — Debrief"));

        // Destroying a window frees its state, its tasks and its session.
        let state = app.state::<Windows>().get("w-2").unwrap();
        let weak = Arc::downgrade(&state);
        drop(state);
        app.state::<crate::background::BackgroundTasks>()
            .register(
                crate::background::TaskSpec {
                    id: "live:w-2".into(),
                    label: "Live tail".into(),
                    kind: crate::background::TaskKind::LiveTail,
                    window: Some("w-2".into()),
                },
                None,
            )
            .unwrap();
        app.screen().gone(&h, "w-2", Gone::Closed);
        assert!(weak.upgrade().is_none());
        assert_eq!(app.state::<crate::background::BackgroundTasks>().running(), 0);
        assert!(CurrentWindow::of(&h, "w-2").is_err());
        assert_eq!(target(&h).as_deref(), Some("w-3"), "the last focused window");
        // After quitting starts, sessions are kept.
        app.state::<Windows>().set_exiting();
        app.screen().gone(&h, "w-3", Gone::Closed);
        assert_eq!(target(&h).as_deref(), Some(MAIN), "falls back to main");
    }

    /// A window hears how many others there are: each change once, and not again when nothing changed.
    #[test]
    fn everybody_hears_once_that_a_window_was_hidden_or_shown() {
        let app = test_app(None);
        let main = window(&app, MAIN);
        window(&app, "w-2");
        let lists = Arc::new(Mutex::new(Vec::new()));
        let heard = lists.clone();
        main.listen(WINDOWS_EVENT, move |e| {
            let list: serde_json::Value = serde_json::from_str(e.payload()).unwrap();
            heard.lock().unwrap().push((list[1]["visible"] == true, list[1]["focused"] == true));
        });
        reveal(&app, "w-2").unwrap();
        reveal(&app, "w-2").unwrap();
        assert_eq!(*lists.lock().unwrap(), [(true, true)]);
        app.desk().hide("w-2").unwrap();
        app.desk().hide("w-2").unwrap();
        assert_eq!(*lists.lock().unwrap(), [(true, true), (false, false)]);
    }

    #[test]
    fn files_that_come_while_the_question_is_open_wait_with_the_others() {
        let app = test_app(None);
        let h = app.handle().clone();
        let asked = Arc::new(Mutex::new(0));
        let a = asked.clone();
        window(&app, MAIN).listen(OPEN_ASK_EVENT, move |_| *a.lock().unwrap() += 1);
        ask_open(&h, MAIN, vec!["/logs/a.log".into()]);
        ask_open(&h, MAIN, vec!["/logs/b.log".into()]);
        assert_eq!(*asked.lock().unwrap(), 1, "one question");
        crate::runtime::block_on(resolve_open(h.clone(), main_window(&app), OpenChoice::Here)).unwrap();
        assert_eq!(main_window(&app).take_pending(), ["/logs/a.log", "/logs/b.log"]);
    }

    #[test]
    fn open_ask_and_resolve_open() {
        let app = test_app(None);
        let h = app.handle().clone();
        let main = window(&app, MAIN);
        let asked = Arc::new(Mutex::new(Vec::<String>::new()));
        let a = asked.clone();
        main.listen(OPEN_ASK_EVENT, move |e| a.lock().unwrap().push(e.payload().to_string()));
        ask_open(&h, MAIN, vec!["/logs/a.log".into(), "/logs/b".into()]);
        let payload: serde_json::Value = serde_json::from_str(&asked.lock().unwrap()[0]).unwrap();
        assert_eq!(payload, serde_json::json!({ "count": 2, "names": ["a.log", "b"] }));
        // "This window": the paths are queued here.
        crate::runtime::block_on(resolve_open(h.clone(), main_window(&app), OpenChoice::Here)).unwrap();
        assert_eq!(main_window(&app).take_pending(), ["/logs/a.log", "/logs/b"]);
        // Nothing waiting: nothing happens.
        crate::runtime::block_on(resolve_open(h.clone(), main_window(&app), OpenChoice::NewWindow)).unwrap();
        assert_eq!(list(&h).len(), 1);
        // "New window": they go to a new window.
        ask_open(&h, MAIN, vec!["/logs/c".into()]);
        crate::runtime::block_on(resolve_open(h.clone(), main_window(&app), OpenChoice::NewWindow)).unwrap();
        assert_eq!(CurrentWindow::of(&h, "w-2").unwrap().take_pending(), ["/logs/c"]);
        ask_open(&h, "gone", vec![]);
    }

    #[test]
    fn cancelling_the_open_ask_drops_the_waiting_files() {
        let app = test_app(None);
        let h = app.handle().clone();
        window(&app, MAIN);
        ask_open(&h, MAIN, vec!["/logs/a.log".into()]);
        crate::runtime::block_on(resolve_open(h.clone(), main_window(&app), OpenChoice::Cancel)).unwrap();
        // A later answer (a stale dialog, a second click) opens nothing.
        crate::runtime::block_on(resolve_open(h.clone(), main_window(&app), OpenChoice::Here)).unwrap();
        crate::runtime::block_on(resolve_open(h.clone(), main_window(&app), OpenChoice::NewWindow)).unwrap();
        assert!(main_window(&app).take_pending().is_empty());
        assert_eq!(list(&h).len(), 1, "no new window");
        // A new ask after a cancel works as usual.
        ask_open(&h, MAIN, vec!["/logs/b".into()]);
        crate::runtime::block_on(resolve_open(h.clone(), main_window(&app), OpenChoice::Here)).unwrap();
        assert_eq!(main_window(&app).take_pending(), ["/logs/b"]);
    }

    #[test]
    fn open_choices_parse_from_the_wire() {
        let parse = |s: &str| serde_json::from_value::<OpenChoice>(serde_json::json!(s));
        assert_eq!(parse("here").unwrap(), OpenChoice::Here);
        assert_eq!(parse("newWindow").unwrap(), OpenChoice::NewWindow);
        assert_eq!(parse("cancel").unwrap(), OpenChoice::Cancel);
        assert!(parse("true").is_err() && parse("Here").is_err());
        assert!(serde_json::from_value::<OpenChoice>(serde_json::json!(true)).is_err());
    }

    #[test]
    fn the_answer_that_is_to_be_remembered_is_the_setting() {
        let app = test_app(None);
        remember_close(app.handle(), OnClose::Tray);
        assert_eq!(app.state::<SharedPrefs>().get().on_close, OnClose::Tray);
    }

    #[test]
    fn the_window_that_came_to_the_front_is_the_last_one_used() {
        let app = test_app(None);
        window(&app, MAIN);
        focused(app.handle(), MAIN);
        assert_eq!(app.state::<Windows>().last_focused().as_deref(), Some(MAIN));
    }

    /// File ▸ Exit and Debrief ▸ Quit Debrief (`quit_app`): one step quits every window.
    #[test]
    fn quitting_keeps_the_sessions_of_the_windows_it_closes() {
        let app = crate::test_support::test_app_with_commands(None);
        crate::test_support::window(&app, "w-2");
        assert!(!app.state::<Windows>().exiting() && !app.screen().ended());
        quit(app.handle());
        assert!(app.screen().ended());
        assert!(app.state::<Windows>().exiting(), "windows destroyed now keep their sessions");
    }
}
