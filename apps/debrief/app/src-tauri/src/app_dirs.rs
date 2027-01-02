//! Debrief's own folders. Everything resolves them here, so a debug build's `DEBRIEF_DATA_DIR` ([`crate::dev_overrides`]) relocates all of them at once:
//!
//! | folder                | normally                                  | with `DEBRIEF_DATA_DIR=<root>` |
//! |-----------------------|-------------------------------------------|----------------------------|
//! | data                  | the system's folder for an app's data     | `<root>/data`              |
//! | config                | the system's folder for an app's settings | `<root>/config`            |
//! | logs                  | the system's folder for an app's logs     | `<root>/logs`              |
//! | browser profiles, ... | the system's folder for data that stays   | `<root>/local`             |

use crate::app::App;
use std::path::{Path, PathBuf};

/// One of Debrief's folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppDir {
    Data,
    Config,
    Log,
}

impl AppDir {
    fn sub(self) -> &'static str {
        match self {
            Self::Data => "data",
            Self::Config => "config",
            Self::Log => "logs",
        }
    }
}

/// The folder under an override root.
pub fn under(root: &Path, dir: AppDir) -> PathBuf {
    root.join(dir.sub())
}

/// The webview's user data folder under an override root.
pub fn webview_data_dir(root: &Path) -> PathBuf {
    root.join("local")
}

/// The system did not say where this person's folders are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoFolder;

impl std::fmt::Display for NoFolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the system names no folder for this account")
    }
}

impl std::error::Error for NoFolder {}

/// One of the app's folders, resolved once at the start ([`crate::app_context::AppContext`]).
pub fn resolve(app: &App, dir: AppDir) -> Result<PathBuf, NoFolder> {
    let ctx = app.state::<crate::app_context::AppContext>();
    match dir {
        AppDir::Data => ctx.data.clone(),
        AppDir::Config => ctx.config.clone(),
        AppDir::Log => ctx.log.clone(),
    }
    .ok_or(NoFolder)
}

/// The folder of big files that stay on this computer.
pub fn webview_data(app: &App) -> Result<PathBuf, NoFolder> {
    app.state::<crate::app_context::AppContext>().local.clone().ok_or(NoFolder)
}

/// Debrief's data folder (sessions, the running marker, models, agent runs).
pub fn data(app: &App) -> Result<PathBuf, NoFolder> {
    resolve(app, AppDir::Data)
}

/// The message of a feature that cannot work without the data folder: what is unavailable, why and the next step. There is
/// no fallback folder: a fixed or guessable folder in the shared temp folder could be planted by another local user.
/// A release build names the real cause (the user's profile folder could not be found); only a debug build also names
/// `DEBRIEF_DATA_DIR`, which release builds never read ([`crate::dev_overrides`]).
pub fn data_missing_message(feature: &str, cause: &dyn std::fmt::Display) -> String {
    data_missing_message_for(feature, cause, cfg!(debug_assertions))
}

/// [`data_missing_message`] for a debug (`true`) or a release build, so both texts are tested.
pub fn data_missing_message_for(feature: &str, cause: &dyn std::fmt::Display, debug_build: bool) -> String {
    let mut m = format!(
        "{feature} is unavailable: your user profile folder could not be found ({cause}). Check that your account has a home folder (HOME, or the Windows profile) and restart Debrief."
    );
    if debug_build {
        m.push_str(" In a debug build, DEBRIEF_DATA_DIR=<folder you own> also works.");
    }
    m
}

/// `data` as a folder, or the [`data_missing_message`] for `feature`: the one place that decides what a missing data folder
/// means (fail closed).
pub fn require_data(data: Result<PathBuf, NoFolder>, feature: &str) -> Result<PathBuf, String> {
    data.map_err(|e| data_missing_message(feature, &e))
}

/// The most entries one start-up sweep looks at (a bound, ER-27: the work is logged, never unbounded).
const MAX_SWEPT: usize = 1000;

/// Whether the entry with this name must stay whatever its age (its owner may still use it).
pub type Keep = fn(&str) -> bool;

/// The [`Keep`] of a folder whose entries nobody owns: nothing is kept for an owner, age alone decides (extracted bundles).
pub fn keep_never(_: &str) -> bool {
    false
}

/// Removes the entries of `root` that are older than `max_age` (their last change; those whose name does not start with
/// `prefix` are left alone, and those `keep` says an owner may still use stay whatever their age). At most [`MAX_SWEPT`]
/// entries are looked at. The removal never follows a link. Logs what was found, removed and kept (`what` names it); returns
/// how many were removed.
pub fn sweep_old(root: &Path, prefix: Option<&str>, max_age: std::time::Duration, what: &str, keep: Keep) -> usize {
    sweep_old_at(root, prefix, max_age, std::time::SystemTime::now(), what, &keep)
}

/// [`sweep_old`] with the clock and the keep predicate passed in.
pub fn sweep_old_at(
    root: &Path,
    prefix: Option<&str>,
    max_age: std::time::Duration,
    now: std::time::SystemTime,
    what: &str,
    keep: &dyn Fn(&str) -> bool,
) -> usize {
    paddock_env::test_guard::before_sweep(root);
    let entries = paddock_env::list_folder(root, |why| {
        log::warn!("The folder of {what} can't be listed in full, so old ones may stay: {why}");
    });
    let (mut looked, mut removed, mut failed) = (0usize, 0usize, 0usize);
    for entry in entries.into_iter().take(MAX_SWEPT) {
        if prefix.is_some_and(|p| !entry.file_name().to_string_lossy().starts_with(p)) {
            continue;
        }
        looked += 1;
        if keep(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        let old = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age >= max_age);
        if !old {
            continue;
        }
        let done = if meta.is_dir() {
            paddock_env::remove_tree(&path)
        } else {
            paddock_env::remove_file(&path)
        };
        match done {
            Ok(()) => removed += 1,
            Err(e) => {
                failed += 1;
                log::warn!(
                    "Could not remove {what} entry {}: {e}",
                    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                );
            }
        }
    }
    log::info!("Start-up sweep of {what}: {looked} looked at, {removed} removed, {failed} could not be removed");
    removed
}

/// Runs [`sweep_old`] on its own thread, off the start-up path (a sweep can remove GB-sized folders, ER-17). Only the
/// instance that holds the single-instance lock sweeps: a second instance could remove a folder the running one has open
/// (`main_instance`, the flag Settings ▸ Storage uses). Returns the thread, or `None` when the sweep is skipped.
pub fn sweep_in_background(
    root: PathBuf,
    prefix: Option<&'static str>,
    max_age: std::time::Duration,
    what: &'static str,
    keep: Keep,
    main_instance: bool,
) -> Option<std::thread::JoinHandle<usize>> {
    if !main_instance {
        log::info!("Start-up sweep of {what} skipped: this is not the main instance");
        return None;
    }
    let work = move || {
        // Bulk work nobody waits on (rule 52): below the user's own work.
        if !debrief_core::threads::lower_priority() {
            log::info!("The OS did not lower the priority of the {what} sweep; it runs at the normal level");
        }
        sweep_old(&root, prefix, max_age, what, keep)
    };
    match std::thread::Builder::new().name(format!("sweep {what}")).spawn(work) {
        Ok(handle) => Some(handle),
        Err(e) => {
            log::warn!("Start-up sweep of {what} could not start: {e}");
            None
        }
    }
}

/// Sets the modification time of a folder (marks it used now, or backdates it in a test): the shared setter, which opens a folder the
/// way Windows needs (`paddock_env::file_time::set_modified`).
pub fn set_folder_mtime(folder: &Path, when: std::time::SystemTime) -> std::io::Result<()> {
    paddock_env::file_time::set_modified(folder, when)
}

/// Debrief's config folder (settings, profiles, window state).
pub fn config(app: &App) -> Result<PathBuf, NoFolder> {
    resolve(app, AppDir::Config)
}

/// Debrief's log folder (CLEF logs, error snapshots).
pub fn log(app: &App) -> Result<PathBuf, NoFolder> {
    resolve(app, AppDir::Log)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No data folder: the feature is unavailable with the next step, and no folder in the shared temp folder is offered.
    #[test]
    fn a_missing_data_folder_is_reported_with_the_next_step_never_replaced() {
        let m = require_data(Err(crate::app_dirs::NoFolder), "Video support").unwrap_err();
        assert!(m.starts_with("Video support is unavailable"), "{m}");
        assert!(m.contains("user profile folder could not be found"), "{m}");
        assert_eq!(require_data(Ok(PathBuf::from("/data")), "x"), Ok(PathBuf::from("/data")));
    }

    /// A release build never reads `DEBRIEF_DATA_DIR`, so its message names the real cause and the remedy that works.
    #[test]
    fn the_release_message_names_the_profile_folder_and_never_the_debug_variable() {
        let release = data_missing_message_for("Opening bundles", &"x", false);
        assert!(release.contains("user profile folder could not be found"), "{release}");
        assert!(release.contains("restart Debrief"), "{release}");
        assert!(!release.contains("DEBRIEF_DATA_DIR"), "{release}");
        let debug = data_missing_message_for("Opening bundles", &"x", true);
        assert!(debug.contains("DEBRIEF_DATA_DIR"), "{debug}");
        assert_eq!(data_missing_message("a", &"x").contains("DEBRIEF_DATA_DIR"), cfg!(debug_assertions));
    }

    /// The sweep runs off the start-up path and only in the main instance: a second instance could remove a folder the
    /// running one has open.
    #[test]
    fn the_background_sweep_runs_in_the_main_instance_only() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let root = tempfile::tempdir().unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 3600);
        let make = |name: &str| {
            let p = root.path().join(name);
            std::fs::create_dir(&p).unwrap();
            set_folder_mtime(&p, old).unwrap();
        };
        make("a");
        let day = std::time::Duration::from_secs(24 * 3600);
        assert!(sweep_in_background(root.path().to_path_buf(), None, 7 * day, "test entries", keep_never, false).is_none());
        assert!(root.path().join("a").exists(), "a second instance sweeps nothing");
        let handle =
            sweep_in_background(root.path().to_path_buf(), None, 7 * day, "test entries", keep_never, true).expect("main instance");
        assert_eq!(handle.join().unwrap(), 1);
        assert!(!root.path().join("a").exists());
    }

    /// The keep predicate reaches the removal through the background sweep (review finding 14, M6): an entry it names stays.
    #[test]
    fn the_background_sweep_hands_its_keep_to_the_removal() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let root = tempfile::tempdir().unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 3600);
        for name in ["kept", "gone"] {
            let p = root.path().join(name);
            std::fs::create_dir(&p).unwrap();
            set_folder_mtime(&p, old).unwrap();
        }
        let day = std::time::Duration::from_secs(24 * 3600);
        let handle =
            sweep_in_background(root.path().to_path_buf(), None, 7 * day, "test entries", |n| n == "kept", true).expect("main instance");
        assert_eq!(handle.join().unwrap(), 1);
        assert!(root.path().join("kept").exists(), "the keep predicate was ignored");
        assert!(!root.path().join("gone").exists());
    }

    #[test]
    fn the_start_up_sweep_removes_old_entries_with_the_prefix_and_keeps_the_rest() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let root = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now();
        let old = now - std::time::Duration::from_secs(10 * 24 * 3600);
        let make = |name: &str, when: std::time::SystemTime| {
            let p = root.path().join(name);
            std::fs::create_dir(&p).unwrap();
            std::fs::write(p.join("f"), b"x").unwrap();
            set_folder_mtime(&p, when).unwrap();
        };
        make("x-old", old);
        make("x-new", now);
        make("other-old", old);
        let day = std::time::Duration::from_secs(24 * 3600);
        assert_eq!(sweep_old_at(root.path(), Some("x-"), 7 * day, now, "test entries", &keep_never), 1);
        assert!(!root.path().join("x-old").exists());
        assert!(root.path().join("x-new").exists(), "recent: kept");
        assert!(root.path().join("other-old").exists(), "another name: untouched");
        assert_eq!(sweep_old_at(&root.path().join("missing"), None, day, now, "none", &keep_never), 0);
    }
}
