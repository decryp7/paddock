//! The first question of a start: may Dyno use its data folder? A folder that the user named and that other accounts can write is refused
//! (ADR 0092). The agent will not start in it either, so the app says why and what to do, and ends.
//!
//! [`start`] is the way to the windows: for a refused folder nothing else runs, no log is opened in it and nothing is read from it.

/// The proof that the data folder was checked and can be used. Only [`StartGate::open`] makes one, because the field is private.
pub struct StartGate(());

impl StartGate {
    /// Checks the data folder.
    ///
    /// # Errors
    /// The text to show when the folder is refused (the cause and the next step).
    pub fn open(dirs: &dyno_agent::paths::Dirs) -> Result<StartGate, String> {
        dyno_agent::paths::check_root(dirs).map(|()| StartGate(()))
    }

    /// Makes the windows; only an open gate can.
    pub fn make<B>(self, make: impl FnOnce() -> B) -> B {
        make()
    }
}

/// What [`start`] decided.
pub enum Decided<G, B> {
    /// The folder can be used: what `after_gate` keeps alive, and what `make` made.
    Go(G, B),
    /// The folder is refused: the text to show. The program then ends with [`dyno_agent::cli::EXIT_DATA_FOLDER_REFUSED`].
    Refused(String),
}

/// Checks the data folder, then runs `after_gate` (the report without a window, the log) and `make` (the windows). For a refused folder
/// neither runs.
pub fn start<G, B>(dirs: &dyno_agent::paths::Dirs, after_gate: impl FnOnce() -> G, make: impl FnOnce() -> B) -> Decided<G, B> {
    let gate = match StartGate::open(dirs) {
        Ok(gate) => gate,
        Err(text) => return Decided::Refused(text),
    };
    let kept = after_gate();
    Decided::Go(kept, gate.make(make))
}

/// Whether a refusal may be written to the log file: only to the system's own place for logs. When the place was named by the user
/// (portable mode, `<ID>_HOME`) it may be the refused folder itself, and then the text goes to standard error alone.
pub fn refusal_may_be_logged(dirs: Result<&paddock_env::AppDirs, &paddock_env::EnvError>) -> bool {
    dirs.is_ok_and(|d| d.source() == paddock_env::Source::Os)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Dirs::at` is a folder the user named, so it is checked; the default folder is not (`paths::check_root_with`).
    #[cfg(unix)]
    #[test]
    fn a_named_data_folder_others_can_write_is_refused_with_the_cause_and_the_next_step_and_a_private_one_is_not() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let open = tmp.path().join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        let text = StartGate::open(&dyno_agent::paths::Dirs::at(&open)).err().expect("refused");
        assert!(
            text.contains("did not start") && text.contains("chmod go-w") && text.contains(dyno_core::edition::RELEASE.data_variable),
            "{text}"
        );
        assert_eq!(
            std::fs::metadata(&open).unwrap().permissions().mode() & 0o777,
            0o777,
            "never tightened"
        );
    }

    /// For a refused folder neither step runs; for a usable one each runs once, the log first.
    #[cfg(unix)]
    #[test]
    fn start_runs_neither_step_for_a_refused_folder_and_each_once_for_a_usable_one() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let open = tmp.path().join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        let (mut after, mut made) = (0, 0);
        let refused = start(&dyno_agent::paths::Dirs::at(&open), || after += 1, || made += 1);
        assert!(matches!(refused, Decided::Refused(ref t) if t.contains("did not start")));
        assert_eq!((after, made), (0, 0), "nothing ran for a refused folder");
        let order = std::cell::RefCell::new(Vec::new());
        let go = start(
            &dyno_agent::paths::Dirs::at(tmp.path().join("own")),
            || order.borrow_mut().push("log"),
            || order.borrow_mut().push("windows"),
        );
        assert!(matches!(go, Decided::Go(..)));
        assert_eq!(*order.borrow(), ["log", "windows"]);
    }

    /// Windows twin: a named folder Everyone may write is refused by `start` before either step. Owed to the Windows runner or VM.
    #[cfg(windows)]
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "a Windows-only test runs icacls on its own temporary folder to set its access list"
    )]
    fn windows_start_runs_neither_step_for_a_named_folder_everyone_can_write() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let open = tmp.path().join("open");
        std::fs::create_dir(&open).unwrap();
        let out = std::process::Command::new("icacls")
            .arg(&open)
            .args(["/grant", "*S-1-1-0:(OI)(CI)F"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let (mut after, mut made) = (0, 0);
        let refused = start(&dyno_agent::paths::Dirs::at(&open), || after += 1, || made += 1);
        assert!(matches!(refused, Decided::Refused(ref t) if t.contains("did not start")));
        assert_eq!((after, made), (0, 0));
    }

    #[test]
    fn a_refusal_is_logged_only_in_the_systems_own_place() {
        use paddock_env::{AppDirs, AppId, MapVars, Os};
        let id = AppId::new(crate::APP_ID, crate::APP_NAME).unwrap();
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let named = AppDirs::resolve(&id, Os::current(), &MapVars::new().with(&id.home_var(), tmp.path()), None, true).unwrap();
        assert!(!refusal_may_be_logged(Ok(&named)));
        let home = MapVars::new()
            .with("HOME", tmp.path())
            .with("LOCALAPPDATA", tmp.path())
            .with("APPDATA", tmp.path())
            .with("USERPROFILE", tmp.path());
        let own = AppDirs::resolve(&id, Os::current(), &home, None, true).unwrap();
        assert!(refusal_may_be_logged(Ok(&own)));
    }
}
