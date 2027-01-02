//! Files from outside, of a later start, the system or the icon's menu: they open per the `openFilesIn` setting.
//!
//! Where they go is a pure function; [`open_files`] does it.

use crate::app::App;
use crate::window_manager::{ask_open, open_new, reveal, target};
use crate::window_prefs::{OpenFilesIn, SharedPrefs};
use crate::windows::{queue_open, Windows};
use std::path::PathBuf;

/// Ends the flags: every later argument is a path, even one that looks like a flag.
pub const END_OF_FLAGS: &str = "--";

/// The arguments before [`END_OF_FLAGS`]: the only ones read as flags (`--export-diagnostics`,
/// `--isolated`, `--safe-mode`, ...), so a path after it never switches on a mode.
pub fn flags<S: AsRef<str>>(args: &[S]) -> &[S] {
    let end = args.iter().position(|a| a.as_ref() == END_OF_FLAGS).unwrap_or(args.len());
    &args[..end]
}

/// Existing paths only, canonicalized (the edge between the OS and the app).
pub fn existing(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// The window files would go to: its label, and whether nothing is open there yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub label: String,
    pub pristine: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenPlan {
    /// Nothing to open: show and focus this window.
    Reveal(String),
    NewWindow(Vec<String>),
    OpenIn(String, Vec<String>),
    /// Ask in this window whether to open here or in a new window.
    Ask(String, Vec<String>),
}

impl OpenPlan {
    /// For logs (paths stay out of them).
    pub fn kind(&self) -> &'static str {
        match self {
            OpenPlan::Reveal(_) => "reveal",
            OpenPlan::NewWindow(_) => "new-window",
            OpenPlan::OpenIn(..) => "current-window",
            OpenPlan::Ask(..) => "ask",
        }
    }
}

/// Where files from another app go. An empty window is always reused.
pub fn plan(paths: Vec<String>, force_new_window: bool, setting: OpenFilesIn, target: Option<Target>) -> OpenPlan {
    let Some(t) = target else {
        return OpenPlan::NewWindow(paths);
    };
    if force_new_window {
        return OpenPlan::NewWindow(paths);
    }
    if paths.is_empty() {
        return OpenPlan::Reveal(t.label);
    }
    if t.pristine {
        return OpenPlan::OpenIn(t.label, paths);
    }
    match setting {
        OpenFilesIn::NewWindow => OpenPlan::NewWindow(paths),
        OpenFilesIn::CurrentWindow => OpenPlan::OpenIn(t.label, paths),
        OpenFilesIn::Ask => OpenPlan::Ask(t.label, paths),
    }
}

/// Opens files that came from outside (second launch, the OS, the tray) per the setting.
pub fn open_files(app: &App, paths: Vec<String>, force_new_window: bool) {
    let setting = app.state::<SharedPrefs>().get().open_files_in;
    let target = target(app).map(|label| Target {
        pristine: app.state::<Windows>().get(&label).is_some_and(|s| s.is_pristine()),
        label,
    });
    let plan = plan(paths, force_new_window, setting, target);
    log::info!(Plan = plan.kind(); "Opening files from another app");
    let result = match plan {
        OpenPlan::Reveal(label) => reveal(app, &label),
        OpenPlan::NewWindow(paths) => open_new(app, paths).map(|_| ()).map_err(|e| crate::CmdError::from(crate::err(e))),
        OpenPlan::OpenIn(label, paths) => {
            queue_open(app, &label, paths);
            reveal(app, &label)
        }
        OpenPlan::Ask(label, paths) => {
            let shown = reveal(app, &label);
            ask_open(app, &label, paths);
            shown
        }
    };
    if let Err(e) = result {
        log::warn!("could not open files from another app: {e}");
    }
}

/// Whether this process holds the single-instance lock.
pub struct SingleInstance(pub bool);

/// Gives the place of the running instance up before Debrief relaunches itself, so the new
/// process becomes the running instance instead of handing over to this one.
pub fn release(app: &App) {
    if app.state::<SingleInstance>().0 {
        app.system().give_up_place();
    }
}

/// Takes the place back that [`release`] gave up, when no new process came: a second start hands over to this one again.
fn regain(app: &App) {
    if app.state::<SingleInstance>().0 {
        if let Err(e) = app.system().take_place_back() {
            log::warn!("Another Debrief has the place of the running one now, so a second start goes there: {e}");
        }
    }
}

/// Starts a new process in the place of this one. This one first gives up its place: the new one must become the running instance,
/// not hand over to this one. It quits only when the new one has started; a start that failed, or an administrator prompt that was
/// declined, leaves the user with this one, in its place.
pub fn replace<E>(app: &App, start: impl FnOnce() -> Result<(), E>) -> Result<(), E> {
    release(app);
    if let Err(e) = start() {
        regain(app);
        return Err(e);
    }
    crate::window_manager::quit(app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::samples;

    #[test]
    fn everything_after_the_end_of_flags_is_a_path() {
        assert_eq!(flags(&["--isolated", "--", "--export-diagnostics"]), ["--isolated"]);
        assert_eq!(flags(&["a", "b"]), ["a", "b"]);
        assert!(flags::<&str>(&[]).is_empty());
    }

    #[test]
    fn existing_keeps_real_paths_only() {
        let found = existing(&[samples().join("csv"), PathBuf::from("/does/not/exist")]);
        assert_eq!(found.len(), 1);
        assert!(std::path::Path::new(&found[0]).is_absolute());
    }

    #[test]
    fn plans_per_setting() {
        use OpenFilesIn::*;
        let busy = || {
            Some(Target {
                label: "w-2".into(),
                pristine: false,
            })
        };
        let empty = || {
            Some(Target {
                label: "main".into(),
                pristine: true,
            })
        };
        let p = || vec!["/a".to_string()];
        assert_eq!(plan(p(), false, NewWindow, busy()), OpenPlan::NewWindow(p()));
        assert_eq!(plan(p(), false, CurrentWindow, busy()), OpenPlan::OpenIn("w-2".into(), p()));
        assert_eq!(plan(p(), false, Ask, busy()), OpenPlan::Ask("w-2".into(), p()));
        assert_eq!(
            plan(p(), false, NewWindow, empty()),
            OpenPlan::OpenIn("main".into(), p()),
            "an empty window is reused"
        );
        assert_eq!(plan(p(), true, CurrentWindow, empty()), OpenPlan::NewWindow(p()), "--new-window");
        assert_eq!(plan(vec![], false, Ask, busy()), OpenPlan::Reveal("w-2".into()));
        assert_eq!(plan(vec![], true, Ask, busy()), OpenPlan::NewWindow(vec![]));
        assert_eq!(
            plan(p(), false, CurrentWindow, None),
            OpenPlan::NewWindow(p()),
            "no window left (tray)"
        );
    }

    #[test]
    fn only_who_holds_the_place_gives_it_up() {
        // Only who holds the place gives it up.
        for (held, given_up) in [(false, 0), (true, 1)] {
            let app = crate::test_support::test_app_with(None, |parts| parts.context.single_instance = held);
            release(&app);
            assert_eq!(app.screen().gave_up_place(), given_up);
        }
    }

    /// A start that failed and an administrator prompt that was declined leave this process in its place.
    #[test]
    fn a_restart_quits_only_when_the_new_process_has_started() {
        for (held, starts, taken_back) in [(true, true, 0), (true, false, 1), (false, true, 0), (false, false, 0)] {
            let app = crate::test_support::test_app_with(None, |parts| parts.context.single_instance = held);
            let end = replace(&app, || {
                assert_eq!(app.screen().gave_up_place(), usize::from(held), "before the new one starts");
                starts.then_some(()).ok_or("declined")
            });
            assert_eq!(end.is_ok(), starts);
            let screen = app.screen();
            assert_eq!(
                (screen.took_place_back(), screen.ended()),
                (taken_back, starts),
                "held: {held}, starts: {starts}"
            );
        }
    }
}
