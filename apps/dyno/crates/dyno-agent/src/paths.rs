//! Where the agent keeps its files: the folder `agent` in each of the app's own (data, cache, logs), so that the window and the agent
//! never write one file. A variable names another folder, which is how tests stay out of the real profile.

use dyno_core::{names, places};
use paddock_env::{AppDirs, FolderNotKnown, Os, ProcessVars, Source, Vars};
use std::path::{Path, PathBuf};

/// The one check of the agent's folders before anything is opened or written in them (ADR 0092, revised 2026-11-12): the agent's `run`,
/// `Running::start` and the app call it first, so the log, the instance lock, the crash and run markers and the database wait for it.
///
/// The usual folders are created owner-only (0700 on Unix, whatever the umask) when they are missing, with the app's own above them, so it
/// doesn't matter whether the window or the agent starts first. What exists is used as it is: the OS keeps other accounts out of the user's
/// profile, and Chrome, VS Code and Electron apps make the same assumption (XDG: an existing folder's permissions are not changed). A folder
/// that somebody chose ([`Source::is_supplied`]) is where other accounts can plausibly write (`C:\Dyno`, `/tmp`, a shared volume), so it is
/// made owner-only if missing and refused when other accounts can change it, like ssh's StrictModes and git's `safe.directory`. All the
/// checks run first: a refused folder leaves the others unmade too. A refusal means Dyno does not start: with the cause and the next step.
/// There is no memory-only mode, which would lose the settings and Wake-on-LAN passwords without a word.
///
/// # Errors
/// The text to show: the cause, the next step, and that nothing was started or changed.
pub fn check_root(dirs: &Dirs) -> Result<(), String> {
    // The window writes its log in the app's own folders, which a variable for the agent alone doesn't move. When nobody knows where they
    // are (no home folder), the window can't write there either.
    check_places(dirs, places::window().ok().as_ref())
}

/// [`check_root`] with the app's own folders passed in.
fn check_places(dirs: &Dirs, app: Option<&AppDirs>) -> Result<(), String> {
    let refused = |e: paddock_env::private::PrivateError| refusal_text(&e.to_string());
    let supplied = dirs.places.source().is_supplied();
    let windows: Vec<&Path> = app
        .filter(|app| app.source().is_supplied())
        .map(|app| vec![app.data(), app.logs()])
        .unwrap_or_default();
    for folder in &windows {
        paddock_env::private::check_named_folder(folder).map_err(refused)?;
    }
    let beside = [dirs.places.cache(), dirs.places.logs()];
    if supplied {
        for folder in std::iter::once(dirs.root()).chain(beside) {
            paddock_env::private::check_named_folder(folder).map_err(refused)?;
        }
    }
    check_root_with(dirs.root(), supplied)?;
    for folder in windows {
        check_root_with(folder, true)?;
    }
    for folder in beside {
        if supplied {
            check_root_with(folder, supplied)?;
        } else if let Err(e) = paddock_env::create_private_dir_all(folder) {
            log::warn!("The folder for the cache or the logs could not be made ({e}); it is tried again when something is written there");
        }
    }
    Ok(())
}

/// [`check_root`] with the "supplied by the user" decision passed in (tests).
///
/// # Errors
/// See [`check_root`].
pub fn check_root_with(root: &Path, supplied: bool) -> Result<(), String> {
    let failed = |why: String| {
        log::error!(
            "The data folder is not usable ({}); Dyno does not start",
            if supplied {
                "a folder the user named"
            } else {
                "the default folder"
            }
        );
        refusal_text(&why)
    };
    if supplied {
        // Checked first, from what exists, so a refused folder (and a refused parent) is left as it is: nothing is made inside it.
        paddock_env::private::check_named_folder(root).map_err(|e| failed(e.to_string()))?;
        paddock_env::private::PrivateDir::create_all(root)
            .map(|_| ())
            .map_err(|e| failed(e.to_string()))
    } else {
        paddock_env::create_private_dir_all(root).map_err(|e| failed(format!("{} could not be made ({e})", root.display())))
    }
}

/// What a refused data folder may say in a log (ER-27, no user paths and no account ids in logs): the kind of folder ("a folder the user
/// named" or "the default folder", as [`check_root_with`] says) and the reason class (the words of [`paddock_env::Refusal::reason`],
/// never the path or the SID that makes it writable), found by looking at the folder again. It makes nothing.
pub fn refusal_class(dirs: &Dirs) -> (&'static str, &'static str) {
    use paddock_env::private::PrivateError;
    if !dirs.places.source().is_supplied() {
        return ("the default folder", "it could not be made or is not private");
    }
    let class = match paddock_env::private::check_named_folder(dirs.root()) {
        Err(PrivateError::Refused { why, .. }) => why.reason(),
        Err(_) => "it could not be inspected",
        Ok(()) => "it could not be made",
    };
    ("a folder the user named", class)
}

fn refusal_text(why: &str) -> String {
    format!(
        "Dyno did not start: {why}. Nothing was started or changed. Fix the folder, or start Dyno with {} set to a folder of your own.",
        names::DATA_VARIABLE
    )
}

/// What to do when no data folder can be used.
fn next_step() -> String {
    format!("Set HOME or {} to a folder you own", names::DATA_VARIABLE)
}

/// The reason an error gives, without the path (ER-27: no user paths in logs beyond what is already shown).
pub fn why(e: &paddock_env::EnvError) -> &'static str {
    match e {
        paddock_env::EnvError::NoHome(_) => "no home folder is known",
        paddock_env::EnvError::Io { op, .. } if *op == places::REFUSED => "a development build leaves the installed Dyno's folder alone",
        paddock_env::EnvError::Io { op, .. } if *op == "use folder" => "the fallback folder is not safe to use",
        paddock_env::EnvError::Io { .. } => "the fallback folder could not be made",
        _ => "the data folder could not be chosen",
    }
}

pub use dyno_core::places::app_id;

/// The agent's files.
#[derive(Debug, Clone)]
pub struct Dirs {
    places: AppDirs,
    /// The folder of the Dyno that was installed before, or why it isn't known. `None`: these are not the user's own folders, and whoever
    /// runs on them has no business in that one (ER-14).
    earlier: Option<Result<PathBuf, FolderNotKnown>>,
}

impl Dirs {
    /// The folders for the current user: `agent` below the app's own ([`AppDirs`] has the table), or the one folder that its
    /// variable names. When no home folder is known it is a private per-user one (see [`paddock_env::private_fallback_dir`]); a shared
    /// fixed path is never used.
    ///
    /// A program with no usable folder cannot work, so this stops it with a message that says what to fix (exit code 78).
    /// Use [`Dirs::try_current`] to handle the error instead.
    pub fn current() -> Dirs {
        Dirs::try_current().unwrap_or_else(|e| {
            eprintln!("dyno: {e}. {}", next_step());
            log::error!(Why = why(&e); "No usable data folder; stopping");
            std::process::exit(78)
        })
    }

    /// [`Dirs::current`] with the failure returned.
    ///
    /// # Errors
    /// No per-user folder is known and the private fallback cannot be made or is not safe to use.
    pub fn try_current() -> Result<Dirs, paddock_env::EnvError> {
        Dirs::chosen(places::agent(), &ProcessVars)
    }

    /// The same choice from an injected environment and temp folder (tests).
    ///
    /// # Errors
    /// See [`Dirs::try_current`].
    pub fn resolve(vars: &dyn Vars, temp: &Path) -> Result<Dirs, paddock_env::EnvError> {
        Dirs::chosen(places::part(&app_id()).resolve(vars, None, true, temp), vars)
    }

    fn chosen(places: Result<AppDirs, paddock_env::EnvError>, vars: &dyn Vars) -> Result<Dirs, paddock_env::EnvError> {
        match &places {
            Ok(places) if places.source() == Source::Fallback => {
                log::warn!("No home folder is known; using the private per-user fallback data folder")
            }
            Ok(_) => {}
            Err(e) => log::error!(Why = why(e); "The data folder is not known"),
        }
        let mut dirs = Dirs {
            places: places?,
            earlier: None,
        };
        if dirs.is_users_own() {
            dirs.earlier = Some(crate::old_history::place::old_folder(Os::current(), vars));
        }
        Ok(dirs)
    }

    /// A folder chosen by the caller.
    pub fn at(root: impl Into<PathBuf>) -> Dirs {
        Dirs {
            places: AppDirs::named(&app_id(), root),
            earlier: None,
        }
    }

    /// These folders with a made-up one of an earlier Dyno.
    #[cfg(test)]
    pub(crate) fn with_earlier(self, folder: PathBuf) -> Dirs {
        Dirs {
            earlier: Some(Ok(folder)),
            ..self
        }
    }

    /// The folder of the Dyno that was installed before, when these are the user's own folders.
    pub fn earlier(&self) -> Option<Result<&Path, &FolderNotKnown>> {
        self.earlier.as_ref().map(|known| known.as_deref())
    }

    /// The folders by their kind.
    pub fn places(&self) -> &AppDirs {
        &self.places
    }

    /// The data folder.
    pub fn root(&self) -> &Path {
        self.places.data()
    }

    /// Where the macOS agent keeps Wake-on-LAN passwords: owner-only files, never the Keychain (see `dyno_platform::wol::os_store`).
    pub fn secrets_folder(&self) -> PathBuf {
        self.root().join("secrets")
    }

    /// The history database.
    pub fn database(&self) -> PathBuf {
        self.root().join("dyno.db")
    }

    /// The folder for rebuildable files, kept out of backups.
    pub fn cache_folder(&self) -> PathBuf {
        self.places.cache().to_path_buf()
    }

    /// The saved-views cache database (ADR 0029): rebuildable, so never in the data folder.
    pub fn cache_db(&self) -> PathBuf {
        self.cache_folder().join("cache.db")
    }

    /// Where the fetched text of one list subscription (or one geo database) is kept: `<cache folder>/intel/<id>`. The id is
    /// one of Dyno's own slugs (letters, digits and `-`), never user text; anything else is replaced.
    pub fn intel_cache(&self, id: &str) -> PathBuf {
        let slug: String = id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
            .take(64)
            .collect();
        self.cache_folder().join("intel").join(slug)
    }

    /// The user's own lists, subscriptions and allow entries (user data, so in the data folder, not in the cache).
    pub fn intel_lists(&self) -> PathBuf {
        self.root().join("intel-lists.json")
    }

    /// When each subscription and geo source was last tried: kept outside the cache, so clearing the cache cannot cause an early
    /// fetch.
    pub fn intel_fetch_state(&self) -> PathBuf {
        self.root().join("intel-fetch.json")
    }

    /// Where Dyno keeps tools it extracted itself (`tools/smartmontools-<version>/`): its own folder, no administrator rights.
    pub fn tools(&self) -> PathBuf {
        self.root().join("tools")
    }

    /// Where a tool download is staged before the helper gets it (rebuildable, so never user data); the job empties it.
    pub fn tool_staging(&self) -> PathBuf {
        self.cache_folder().join("tools")
    }

    /// The user's settings.
    pub fn settings(&self) -> PathBuf {
        self.root().join("settings.json")
    }

    /// The benchmark run history.
    pub fn benchmarks(&self) -> PathBuf {
        self.root().join("benchmarks.json")
    }

    /// The discovery file the app reads to find a running agent.
    pub fn discovery(&self) -> PathBuf {
        self.root().join("agent.json")
    }

    /// The lock only one agent per data folder can hold ([`crate::instance`]).
    pub fn instance_lock(&self) -> PathBuf {
        self.root().join("agent.lock")
    }

    /// The folder of the agent's dated logs.
    pub fn logs(&self) -> PathBuf {
        self.places.logs().to_path_buf()
    }

    /// Where plugins live (`<id>/plugin.toml`).
    pub fn plugins(&self) -> PathBuf {
        self.root().join("plugins")
    }

    /// Whether this is the user's own data folder, not one that somebody chose for this run.
    pub fn is_users_own(&self) -> bool {
        match self.places.source() {
            Source::Os | Source::Portable | Source::Fallback => true,
            Source::Named | Source::Override => false,
        }
    }

    /// Which kind of folder this is, for the logs (never the user's path): every launch path of an installed agent
    /// (the app's child, the login item, the Windows `Run` entry) must log "user data folder".
    pub fn kind(&self) -> &'static str {
        match self.places.source() {
            Source::Os => "user data folder",
            Source::Portable => "portable folder",
            Source::Fallback => "temp folder (no home folder)",
            Source::Named => "named folder",
            Source::Override => "home override",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::MapVars;

    #[test]
    fn files_live_under_the_root() {
        let d = Dirs::at("/x/dyno");
        assert_eq!(d.database(), Path::new("/x/dyno/dyno.db"));
        assert_eq!(d.discovery(), Path::new("/x/dyno/agent.json"));
        assert_eq!(d.root(), Path::new("/x/dyno"));
        for p in [d.settings(), d.logs(), d.plugins(), d.instance_lock()] {
            assert!(p.starts_with("/x/dyno"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn with_no_home_the_data_folder_is_a_private_per_user_folder_never_the_shared_fixed_path() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = paddock_testkit::Scratch::new(); // folders in the caller's own group, whatever TMPDIR's disk gives
        let tmp = scratch.work();
        let d = Dirs::resolve(&MapVars::new(), &tmp).unwrap();
        assert_ne!(d.root(), tmp.join("Dyno"));
        assert!(d.root().starts_with(&tmp));
        assert_eq!(std::fs::metadata(d.root()).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(paddock_env::check_own_folder(d.root(), paddock_env::Links::Refuse), Ok(()));
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_fallback_folder_is_refused_not_used() {
        let scratch = paddock_testkit::Scratch::new(); // folders in the caller's own group, whatever TMPDIR's disk gives
        let tmp = scratch.work();
        let first = Dirs::resolve(&MapVars::new(), &tmp).unwrap();
        let name = first.root().file_name().unwrap().to_owned();
        std::fs::remove_dir(first.root()).unwrap();
        let attacker = tmp.join("attacker");
        std::fs::create_dir(&attacker).unwrap();
        std::os::unix::fs::symlink(&attacker, tmp.join(name)).unwrap();
        assert!(Dirs::resolve(&MapVars::new(), &tmp).is_err());
        assert_eq!(std::fs::read_dir(&attacker).unwrap().count(), 0, "nothing was written there");
    }

    #[cfg(unix)]
    #[test]
    fn the_default_folder_is_used_as_it_is_even_when_others_can_write_it_and_a_missing_one_is_made_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = paddock_testkit::Scratch::new(); // folders in the caller's own group, whatever TMPDIR's disk gives
        let tmp = scratch.work();
        let root = tmp.join("data");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
        check_root_with(&root, false).unwrap();
        assert_eq!(
            std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
            0o777,
            "an existing default folder is not changed"
        );
        let made = tmp.join("a").join("new");
        check_root_with(&made, false).unwrap();
        assert_eq!(std::fs::metadata(&made).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_the_user_named_is_refused_when_others_can_write_it_and_left_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let root = tmp.path().join("data");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
        let e = check_root_with(&root, true).unwrap_err();
        assert!(
            e.contains("did not start") && e.contains("chmod go-w") && e.contains(names::DATA_VARIABLE),
            "cause and next step: {e}"
        );
        assert_eq!(
            std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
            0o777,
            "never tightened"
        );
        // A missing one is made owner-only; one under a parent others can change is refused.
        let made = tmp.path().join("new");
        check_root_with(&made, true).unwrap();
        assert_eq!(std::fs::metadata(&made).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(check_root_with(&root.join("inner"), true).is_err());
    }

    /// Windows: a folder the user named under a place Everyone may write (the root of `C:\` is one) is refused; the default is not.
    /// Owed to the Windows runner or VM, with the manual check of an Administrators-owned `%LOCALAPPDATA%\Dyno` (used, not refused).
    #[cfg(windows)]
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "a Windows-only test runs icacls on its own temporary folder to set its access list"
    )]
    fn windows_a_named_folder_everyone_can_write_is_refused_and_the_default_is_used() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let root = tmp.path().join("data");
        std::fs::create_dir(&root).unwrap();
        let out = std::process::Command::new("icacls")
            .arg(&root)
            .args(["/grant", "*S-1-1-0:(OI)(CI)F"])
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(check_root_with(&root, true).unwrap_err().contains("did not start"));
        check_root_with(&root, false).unwrap();
    }

    /// Dyno with all its folders moved to `home`.
    #[cfg(unix)]
    fn moved_to(home: &Path, tmp: &paddock_testkit::PrivateTemp) -> Dirs {
        let vars = MapVars::new().with(&app_id().home_var(), home);
        Dirs::resolve(&vars, tmp.path()).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn the_app_folders_the_user_supplied_are_refused_like_a_named_data_folder_and_the_os_own_are_not() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let root = tmp.path().join("home");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
        let e = check_root(&moved_to(&root, &tmp)).unwrap_err();
        assert!(
            e.contains("did not start") && e.contains("chmod go-w"),
            "logs, crash marker and run marker: {e}"
        );
        let os_own = Dirs::resolve(&MapVars::new().with("HOME", root), tmp.path()).unwrap();
        assert_eq!(check_root(&os_own), Ok(()), "the OS's own places are not checked");
    }

    /// The window makes the app's folders, the agent its own below them. Whoever comes first, all of them are for their owner only.
    #[cfg(unix)]
    #[test]
    fn the_agent_first_or_the_window_first_gives_the_same_rights() {
        use std::os::unix::fs::PermissionsExt;
        for window_first in [true, false] {
            let tmp = paddock_testkit::private_tempdir().unwrap();
            let vars = MapVars::new().with("HOME", tmp.path());
            let window = AppDirs::resolve(&app_id(), paddock_env::Os::current(), &vars, None, true).unwrap();
            let agent = Dirs::resolve(&vars, tmp.path()).unwrap();
            if window_first {
                window.ensure().unwrap();
            }
            check_root(&agent).unwrap();
            window.ensure().unwrap();
            for folder in [
                window.data(),
                window.cache(),
                window.logs(),
                agent.root(),
                &agent.cache_folder(),
                &agent.logs(),
            ] {
                let mode = std::fs::metadata(folder).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o700, "{} with the window first: {window_first}", folder.display());
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_refused_named_folder_has_nothing_made_inside_it() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o777)).unwrap();
        // The folder itself is missing under one others can write: refused, and not made.
        assert!(check_root_with(&home.join("data"), true).is_err());
        assert!(!home.join("data").exists());
        // `<ID>_HOME` open to others: none of its folders is created before the refusal.
        assert!(check_root(&moved_to(&home, &tmp)).is_err());
        assert_eq!(
            std::fs::read_dir(&home).unwrap().count(),
            0,
            "nothing was made inside the refused folder"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_world_writable_temp_folder_without_the_sticky_bit_holds_no_fallback() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = paddock_testkit::Scratch::new(); // folders in the caller's own group, whatever TMPDIR's disk gives
        let tmp = scratch.work();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o777)).unwrap();
        let e = Dirs::resolve(&MapVars::new(), &tmp).unwrap_err();
        assert!(e.to_string().contains("use folder"), "{e}");
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0, "nothing was made there");
    }

    #[test]
    fn a_refusal_names_the_variable_that_is_read() {
        let words = next_step();
        assert!(words.contains("HOME") && words.contains(names::DATA_VARIABLE));
        assert_eq!(why(&paddock_env::EnvError::NoHome("x")), "no home folder is known");
    }

    #[test]
    fn only_a_folder_that_nobody_chose_is_the_users_own() {
        let home = MapVars::new().with("HOME", "/u").with("USERPROFILE", "C:\\u");
        // conformance: abs-path — a path of another system as text; nothing here asks this system about it
        let of = |vars: &MapVars| Dirs::resolve(vars, Path::new("/none")).unwrap();
        assert!(of(&home).is_users_own());
        // Moved for a test or a development agent, also when it is moved to where it would be anyway (ER-14).
        let same = home.clone().with(names::DATA_VARIABLE, of(&home).root());
        assert_eq!(of(&same).root(), of(&home).root());
        assert!(!of(&same).is_users_own() && !Dirs::at("/x").is_users_own());
        let moved = app_id().home_var();
        assert!(!of(&home.with(&moved, "/moved")).is_users_own());
    }

    /// Nobody but the user's own agent reads the history of the user's earlier Dyno (ER-14).
    #[test]
    fn only_the_users_own_folders_know_the_earlier_dyno() {
        let home = MapVars::new()
            .with("HOME", "/u")
            .with("USERPROFILE", "C:\\u")
            .with("LOCALAPPDATA", "C:\\u\\Local")
            .with("APPDATA", "C:\\u\\Roaming");
        // conformance: abs-path — a path of another system as text; nothing here asks this system about it
        let of = |vars: &MapVars| Dirs::resolve(vars, Path::new("/none")).unwrap();
        let expected = crate::old_history::place::old_folder(Os::current(), &home).unwrap();
        assert_eq!(of(&home).earlier(), Some(Ok(expected.as_path())));
        assert_ne!(of(&home).root(), expected);
        assert_eq!(of(&home.clone().with(names::DATA_VARIABLE, "/named")).earlier(), None);
        assert_eq!(of(&home.with(&app_id().home_var(), "/moved")).earlier(), None);
        assert_eq!(Dirs::at("/x").earlier(), None);
    }

    #[test]
    fn rebuildable_files_are_beside_the_data_in_tests_and_in_the_cache_folder_otherwise() {
        let d = Dirs::at("/x/dyno");
        assert_eq!(d.intel_cache("list-1"), Path::new("/x/dyno/cache/intel/list-1"));
        assert_eq!(
            d.intel_cache("../etc"),
            Path::new("/x/dyno/cache/intel/___etc"),
            "an id never leaves the folder"
        );
        // conformance: abs-path — a path of another system as text; nothing here asks this system about it
        assert_eq!(d.cache_db(), Path::new("/x/dyno/cache/cache.db"));
        // conformance: abs-path — a path of another system as text; nothing here asks this system about it
        let d = Dirs::resolve(&MapVars::new().with("HOME", "/u").with("USERPROFILE", "C:\\u"), Path::new("/none")).unwrap();
        assert!(!d.cache_db().starts_with(d.root()), "never inside the data folder");
        assert!(!d.intel_cache("a").starts_with(d.root()), "never inside the data folder");
        assert!(
            d.intel_fetch_state().starts_with(d.root()),
            "the last fetch time is not in the cache"
        );
        assert!(d.intel_lists().starts_with(d.root()));
    }

    /// No test meets the agent, the history or the settings of the Dyno that is installed on its computer.
    #[test]
    fn a_test_gets_no_folder_of_the_installed_dyno() {
        let refused = Dirs::try_current().expect_err("this test has no folder of its own");
        assert!(why(&refused).contains("development build"), "{refused}");
        assert_eq!(
            places::TEST_RUN_VARIABLE,
            paddock_testkit::process::TEST_RUN_VAR,
            "one name for the programs of a test"
        );
    }

    /// Both Dynos read the same environment, and this one writes in no folder of the one that was installed before it.
    #[test]
    fn nothing_is_written_in_a_folder_of_the_installed_dyno() {
        let of = |name| paddock_testkit::path::abs(["home", name]);
        let old_folder = of("old");
        let home = MapVars::new()
            .with("HOME", of("u"))
            .with("USERPROFILE", of("u"))
            .with("APPDATA", of("u").join("roaming"))
            .with("LOCALAPPDATA", of("u").join("local"))
            .with("DYNO_DATA_DIR", &old_folder);
        let d = Dirs::resolve(&home, &of("none")).unwrap();
        for one in [d.root().to_path_buf(), d.cache_folder(), d.logs()] {
            assert!(
                !one.starts_with(&old_folder),
                "the installed Dyno's variable moves nothing here: {one:?}"
            );
            for part in one.components() {
                let part = part.as_os_str().to_string_lossy().to_ascii_lowercase();
                assert!(part != "dyno" && part != "net.decryptology.dyno", "{one:?}");
            }
        }
    }

    /// The window writes its log into the app's own folders even when a variable names a private folder for the agent. When other accounts
    /// can change those, nothing starts, and the named folder isn't made either.
    #[cfg(unix)]
    #[test]
    fn a_named_data_folder_is_not_made_when_a_supplied_app_home_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = paddock_testkit::Scratch::new();
        let tmp = scratch.work();
        let home = tmp.join("home");
        std::fs::create_dir(&home).unwrap();
        let id = app_id();
        let vars = MapVars::new().with(&id.home_var(), home.clone().into_os_string());
        let app = AppDirs::resolve(&id, paddock_env::Os::current(), &vars, None, true).unwrap();
        let named = tmp.join("named");
        let dirs = Dirs::at(&named);
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(check_places(&dirs, Some(&app)).unwrap_err().contains("did not start"));
        assert!(!named.exists() && !home.join("logs").exists());
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        check_places(&dirs, Some(&app)).unwrap();
        assert!(named.is_dir() && app.logs().is_dir());
    }
}
