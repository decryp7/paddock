//! The app's context, built once at the start (ADR 0016): Debrief's folders and run flags, and the app-wide
//! services that used to be created on first use (path grants, the recent lists, the per-window scopes). Built up front, they exist before any command or window event needs them, in the same
//! order every run, and tests build the same context (`test_support`).
//!
//! Process-wide statics that remain are the ones needed before the app exists (the debug overrides, the
//! activity log's configuration, the child-process log folder: the `--export-diagnostics` command line
//! uses them without an app).

use std::path::{Path, PathBuf};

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
    /// The folders of this account, or those below `root` (a test run). `resources`: what ships with Debrief.
    /// `None`: the system names no home folder.
    pub fn at(root: Option<&Path>, resources: Option<PathBuf>, launch: &crate::start::Launch) -> Option<AppContext> {
        let folders = crate::activity::report::cli::folders(root)?;
        let local = match root {
            Some(root) => crate::app_dirs::webview_data_dir(root),
            None => dirs::data_local_dir()?.join(crate::activity::report::cli::IDENTIFIER),
        };
        Some(AppContext {
            data: Some(folders.data),
            config: Some(folders.config),
            log: Some(folders.log),
            local: Some(local),
            resources,
            safe_mode: launch.safe_mode,
            single_instance: launch.single,
        })
    }

    /// A context without folders (nothing is written): what the tests run with.
    #[cfg(test)]
    pub fn for_tests() -> AppContext {
        AppContext::default()
    }
}
