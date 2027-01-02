//! The app's context, built once at the start (ADR 0016): Debrief's folders and run flags, and the app-wide
//! services that used to be created on first use (path grants, the recent lists, the per-window scopes). Built up front, they exist before any command or window event needs them, in the same
//! order every run, and tests build the same context (`test_support`).
//!
//! Process-wide statics that remain are the ones needed before the app exists (the activity log's configuration, the child-process log
//! folder: the `--export-diagnostics` command line uses them without an app).

use paddock_env::AppDirs;
use std::path::PathBuf;

/// Debrief's folders and how this run was started.
#[derive(Debug, Clone, Default)]
pub struct AppContext {
    pub data: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub log: Option<PathBuf>,
    /// Big files that stay on this computer (browser profiles).
    pub local: Option<PathBuf>,
    /// What ships with Debrief (the demo, the store worker's library).
    pub resources: Option<PathBuf>,
    pub safe_mode: bool,
    /// This process is the single (main) instance.
    pub single_instance: bool,
}

impl AppContext {
    /// The kit's folders. `resources`: what ships with Debrief. `main`: no other Debrief may run beside this one in these folders.
    pub fn of(dirs: &AppDirs, resources: Option<PathBuf>, safe_mode: bool, main: bool) -> AppContext {
        AppContext {
            data: Some(dirs.data().to_owned()),
            config: Some(dirs.config().to_owned()),
            log: Some(dirs.logs().to_owned()),
            local: Some(dirs.data().to_owned()),
            resources,
            safe_mode,
            single_instance: main,
        }
    }

    /// A test's own folders below `root`.
    #[cfg(test)]
    pub fn below(root: &std::path::Path) -> AppContext {
        use crate::app_dirs::{under, AppDir};
        AppContext {
            data: Some(under(root, AppDir::Data)),
            config: Some(under(root, AppDir::Config)),
            log: Some(under(root, AppDir::Log)),
            local: Some(root.join("local")),
            ..AppContext::default()
        }
    }

    /// A context without folders (nothing is written): what the tests run with.
    #[cfg(test)]
    pub fn for_tests() -> AppContext {
        AppContext::default()
    }
}
