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

#[cfg(all(test, windows))]
mod tests {
    /// The test program runs from the build folder, which is not below Program Files.
    #[test]
    fn a_copy_outside_program_files_has_nobody_to_hand_an_update_to() {
        let here = super::install_dir();
        assert!(here.is_some());
        assert!(super::update_install(here).installer.is_none());
        assert!(super::update_install(None).installer.is_none());
    }
}
