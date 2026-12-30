//! Debrief's own folders. Everything in the shell resolves them here, never through `app.path().app_*_dir()`
//! directly, so a debug build's `DEBRIEF_DATA_DIR` ([`crate::dev_overrides`]) relocates all of them at once:
//!
//! | folder        | normally (Tauri)               | with `DEBRIEF_DATA_DIR=<root>` |
//! |---------------|--------------------------------|----------------------------|
//! | data          | `app_data_dir`                 | `<root>/data`              |
//! | config        | `app_config_dir`               | `<root>/config`            |
//! | logs          | `app_log_dir`                  | `<root>/logs`              |
//! | webview data  | `app_local_data_dir` (Tauri's) | `<root>/local`             |
//!
//! Debrief keeps no cache of its own; the webview's caches live in its data folder.

use std::path::{Path, PathBuf};

use tauri::{Manager, Runtime};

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

/// The override root (`DEBRIEF_DATA_DIR`), if one is set.
#[cfg(not(test))]
fn root_of<R: Runtime, M: Manager<R>>(_app: &M) -> tauri::Result<Option<PathBuf>> {
    Ok(crate::dev_overrides::current().data_dir.clone())
}

/// In a unit test: the app's own root. An app without one has no folders, because Tauri would name those of the person who runs
/// the test.
#[cfg(test)]
fn root_of<R: Runtime, M: Manager<R>>(app: &M) -> tauri::Result<Option<PathBuf>> {
    let root = app.try_state::<TestRoot>().ok_or(tauri::Error::UnknownPath)?;
    Ok(Some(root.0.clone()))
}

/// The root of a mock app's folders ([`crate::test_support::mock_app`]).
#[cfg(test)]
pub(crate) struct TestRoot(pub PathBuf);

/// Resolves a folder: the override root's when one is set, else Tauri's.
pub fn resolve<R: Runtime, M: Manager<R>>(app: &M, dir: AppDir) -> tauri::Result<PathBuf> {
    resolve_with(app, dir, root_of(app)?.as_deref())
}

fn resolve_with<R: Runtime, M: Manager<R>>(app: &M, dir: AppDir, root: Option<&Path>) -> tauri::Result<PathBuf> {
    if let Some(root) = root {
        return Ok(under(root, dir));
    }
    let path = app.path();
    match dir {
        AppDir::Data => path.app_data_dir(),
        AppDir::Config => path.app_config_dir(),
        AppDir::Log => path.app_log_dir(),
    }
}

/// The webview's user data folder (its caches live inside): `<root>/local` under an override root, else
/// Tauri's `app_local_data_dir`, which Tauri gives WebView2 and WebKitGTK when no folder is set.
pub fn webview_data<R: Runtime, M: Manager<R>>(app: &M) -> tauri::Result<PathBuf> {
    webview_data_with(app, root_of(app)?.as_deref())
}

fn webview_data_with<R: Runtime, M: Manager<R>>(app: &M, root: Option<&Path>) -> tauri::Result<PathBuf> {
    match root {
        Some(root) => Ok(webview_data_dir(root)),
        None => app.path().app_local_data_dir(),
    }
}

/// Debrief's data folder (sessions, the running marker, models, agent runs).
pub fn data<R: Runtime, M: Manager<R>>(app: &M) -> tauri::Result<PathBuf> {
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
pub fn require_data(data: tauri::Result<PathBuf>, feature: &str) -> Result<PathBuf, String> {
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
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let (mut looked, mut removed, mut failed) = (0usize, 0usize, 0usize);
    for entry in entries.flatten().take(MAX_SWEPT) {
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
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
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
pub fn config<R: Runtime, M: Manager<R>>(app: &M) -> tauri::Result<PathBuf> {
    resolve(app, AppDir::Config)
}

/// Debrief's log folder (CLEF logs, error snapshots).
pub fn log<R: Runtime, M: Manager<R>>(app: &M) -> tauri::Result<PathBuf> {
    resolve(app, AppDir::Log)
}

/// The window-state plugin's file: absolute under an override root (the plugin joins it onto Tauri's config
/// folder, and joining an absolute path replaces that), else the plugin's default name.
pub fn window_state_file(root: Option<&Path>) -> Option<PathBuf> {
    root.map(|r| under(r, AppDir::Config).join(".window-state.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No data folder: the feature is unavailable with the next step, and no folder in the shared temp folder is offered.
    #[test]
    fn a_missing_data_folder_is_reported_with_the_next_step_never_replaced() {
        let m = require_data(Err(tauri::Error::WindowNotFound), "Video support").unwrap_err();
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

    #[test]
    fn an_override_root_holds_every_folder() {
        let app = crate::test_support::test_app_with_commands(None);
        let root_scratch = tempfile::tempdir().unwrap();
        let root = root_scratch.path().join("debrief-app-dirs-test");
        for (dir, sub) in [(AppDir::Data, "data"), (AppDir::Config, "config"), (AppDir::Log, "logs")] {
            assert_eq!(resolve_with(&app, dir, Some(&root)).unwrap(), root.join(sub));
        }
        assert_eq!(webview_data_dir(&root), root.join("local"));
        assert_eq!(webview_data_with(&app, Some(&root)).unwrap(), root.join("local"));
        assert_eq!(window_state_file(Some(&root)), Some(root.join("config").join(".window-state.json")));
        assert!(window_state_file(Some(&root)).unwrap().is_absolute());
        assert_eq!(window_state_file(None), None);
    }

    #[test]
    fn without_an_override_tauri_resolves_them() {
        let app = crate::test_support::test_app_with_commands(None);
        let p = app.path();
        assert_eq!(resolve_with(&app, AppDir::Data, None).ok(), p.app_data_dir().ok());
        assert_eq!(resolve_with(&app, AppDir::Config, None).ok(), p.app_config_dir().ok());
        assert_eq!(resolve_with(&app, AppDir::Log, None).ok(), p.app_log_dir().ok());
        assert_eq!(webview_data_with(&app, None).ok(), p.app_local_data_dir().ok());
    }

    /// A test writes nothing into the folders of the person who runs it (Tauri names those also for a mock app), and two tests
    /// don't meet in one folder.
    #[test]
    fn every_mock_app_has_folders_of_its_own() {
        use crate::test_support::{mock_app, test_app, test_app_safe_mode, test_app_with_commands};
        let folders = |app: &tauri::App<tauri::test::MockRuntime>| {
            [data(app), config(app), log(app), webview_data(app)].map(|folder| folder.expect("a mock app has every folder"))
        };
        let apps = [
            mock_app(tauri::test::mock_builder()),
            test_app(None),
            test_app_with_commands(None),
            test_app_safe_mode(),
        ];
        let temp = tempfile::env::temp_dir();
        let mut seen = std::collections::HashSet::new();
        for app in &apps {
            for folder in folders(app) {
                assert!(folder.starts_with(&temp), "{} is not in {}", folder.display(), temp.display());
                assert!(seen.insert(folder.clone()), "two folders at {}", folder.display());
            }
        }
        assert_eq!(seen.len(), 4 * apps.len());
    }

    /// Whoever builds a mock app past the helper gets no folder, not the real one.
    #[test]
    fn a_mock_app_made_another_way_has_no_folder() {
        let app = tauri::test::mock_app();
        assert!(data(&app).is_err() && config(&app).is_err() && log(&app).is_err() && webview_data(&app).is_err());
    }
}
