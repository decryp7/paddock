//! Dyno's side of the per-machine Windows install (family ADR 0053 section 4): the updater's hand-off to
//! `$INSTDIR\paddock-setup.exe apply-update`. The contract, the installer lock and the install folder are `paddock_setup::wiring`, one
//! implementation for every app that adopts the install (rule 55).

#[cfg(windows)]
pub use paddock_setup::wiring::{install_dir, SetupLock};
pub use paddock_setup::wiring::{install_dir_ok, reparse_above, SetupFacts};

/// How a found update is installed on Windows (family ADR 0053): the verified download goes to `paddock-setup.exe apply-update` in the
/// install folder, elevated through one Windows prompt. Nothing installs when Dyno quits.
#[cfg(windows)]
pub struct UpdateInstall {
    /// The install folder.
    pub folder: Option<std::path::PathBuf>,
    /// Hands the download over. `None`: this copy only says that there is an update (the log says why).
    pub installer: Option<std::sync::Arc<dyn paddock_updater::Installer>>,
    /// Whether this account is an administrator, also with a filtered token.
    pub administrator: bool,
    /// Held by an installer that runs. At the start the updater waits for it, with a limit.
    pub lock: SetupLock,
}

/// [`UpdateInstall`] for the copy in `folder` ([`install_dir`]).
#[cfg(windows)]
pub fn update_install(folder: Option<std::path::PathBuf>) -> UpdateInstall {
    use std::sync::Arc;
    // The elevated program is never found through a relative name or in a folder that an ordinary user can change.
    let installer = paddock_setup::wiring::handoff_for(folder.clone(), Arc::new(paddock_updater::ShellElevator), Arc::new(SetupFacts))
        .map_err(|why| crate::logging::info(&format!("updates cannot be installed from this copy, they are only offered: {why}")))
        // conformance: dropped-error — logged just above.
        .ok();
    UpdateInstall {
        folder,
        installer,
        administrator: paddock_updater::is_administrator(),
        lock: SetupLock::new(crate::IDENTIFIER),
    }
}

#[cfg(test)]
mod tests {
    /// The test program runs from the build folder, which is not below Program Files.
    #[cfg(windows)]
    #[test]
    fn a_copy_outside_program_files_has_nobody_to_hand_an_update_to() {
        let here = super::install_dir();
        assert!(here.is_some());
        assert!(super::update_install(here).installer.is_none());
        assert!(super::update_install(None).installer.is_none());
    }

    fn macro_body<'a>(hooks: &'a str, name: &str) -> &'a str {
        hooks
            .split(&format!("!macro {name}"))
            .nth(1)
            .and_then(|m| m.split("!macroend").next())
            .unwrap_or_else(|| panic!("no macro {name}"))
    }

    /// Review of B6b (finding A): the uninstaller runs elevated from wherever it was started, so it runs no program of `$INSTDIR`
    /// (the agent's stop, the helper's uninstall) unless the include trusts the folder and `check-dir` accepts it.
    #[test]
    fn the_uninstaller_runs_no_program_of_its_folder_unless_the_folder_is_accepted() {
        let hooks = include_str!("../windows/installer-hooks.nsh");
        let pre = macro_body(hooks, "NSIS_HOOK_PREUNINSTALL");
        let asked = pre.find("PADDOCK_DIR_ACCEPTED").expect("PREUNINSTALL asks the include");
        let stop = pre.find("_DYNO_GRACEFUL_STOP").expect("the graceful stop is called");
        assert!(asked < stop, "the question comes before the first program is run: {pre}");
        let helper = pre.find("paddock-dyno-helper.exe").expect("the helper's uninstall");
        assert!(
            asked < helper && pre[..helper].rfind("$DynoDirOk == 1").is_some(),
            "the helper's uninstall is guarded: {pre}"
        );
        let graceful = macro_body(hooks, "_DYNO_GRACEFUL_STOP");
        let (un, installer) = graceful.split_once("!else").expect("an uninstaller branch and an installer branch");
        let at_guard = un.find("$DynoDirOk == 1").expect("guarded in the uninstaller");
        assert!(at_guard < un.find("paddock-dyno-agent.exe").unwrap(), "{un}");
        assert!(
            !installer.contains("DynoDirOk"),
            "the installer's PREINSTALL has passed PADDOCK_CHECK_DIR: {installer}"
        );
        assert!(
            !pre.contains("paddock-dyno-agent.exe"),
            "no direct run of the agent in PREUNINSTALL: {pre}"
        );
        // Trusted folder, tool missing: the helper's service goes with sc.exe, only on a real uninstall, and the user is told.
        let (_, fallback) = pre
            .split_once("${ElseIf} $PaddockTrusted == 1")
            .expect("a fallback for a missing tool");
        assert!(fallback.contains("$PaddockHaveSetup == 0"), "{fallback}");
        assert!(
            fallback.contains("sc.exe\" stop PaddockDynoHelper") && fallback.contains("sc.exe\" delete PaddockDynoHelper"),
            "{fallback}"
        );
        assert!(fallback.contains("MessageBox") && fallback.contains("${Silent}"), "{fallback}");
        assert!(pre.contains("${If} $UpdateMode <> 1"), "an update keeps the helper: {pre}");
    }
}
