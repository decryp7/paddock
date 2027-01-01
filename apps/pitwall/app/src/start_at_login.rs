//! Pitwall's own start-at-login entry (Settings > Start at log-in). On Windows it is always the per-user `Run` value
//! ([`paddock_service::login::UserRunEntry`], family ADR 0053 section 6): Pitwall installs once for every user, so each user
//! decides for themselves, and it is never written while the app runs elevated (an elevated process may belong to another
//! account, and the machine-wide key would start Pitwall for everyone, which an unelevated "off" cannot remove). On the other systems it
//! comes with the GPUI version (a macOS launch agent, a Linux autostart file; roadmap 1597).

use paddock_service::login::{Elevation, UserRunEntry};
use paddock_service::port::System;
use std::path::PathBuf;

/// The name of the `Run` value: the product name, as in every version so far, so an upgrade rewrites the value instead of adding a
/// second one.
pub const RUN_VALUE: &str = "Pitwall";

/// The entry that starts `exe` hidden in the tray at login.
pub fn run_entry(exe: PathBuf, sys: Box<dyn System>, elevation: Box<dyn Elevation>) -> UserRunEntry {
    UserRunEntry::new(RUN_VALUE, exe, &[paddock_window::launch::HIDDEN_FLAG], sys, elevation)
}

#[cfg(windows)]
fn entry() -> Result<UserRunEntry, String> {
    let exe = std::env::current_exe().map_err(|e| format!("the app's folder cannot be found: {e}"))?;
    Ok(run_entry(
        exe,
        Box::new(paddock_service::RealSystem::new()),
        Box::new(paddock_service::login::ProcessElevation),
    ))
}

/// Whether Pitwall starts at log-in for the user running this process.
#[cfg(windows)]
pub fn is_enabled() -> Result<bool, String> {
    entry()?.is_on()
}

/// Turns start at log-in on or off for the user running this process and returns what is set afterwards.
#[cfg(windows)]
pub fn set_enabled(enabled: bool) -> Result<bool, String> {
    use paddock_service::login::Autostart;
    let mut entry = entry()?;
    entry.set(enabled)?;
    entry.is_on()
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_service::login::Autostart;
    use paddock_service::testing::FakeSystem;

    const EXE: &str = r"C:\Program Files\Pitwall\pitwall-app.exe";

    struct Elev(bool);
    impl Elevation for Elev {
        fn is_full(&mut self) -> bool {
            self.0
        }
    }

    fn entry(sys: &FakeSystem, elevated: bool) -> UserRunEntry {
        run_entry(EXE.into(), Box::new(sys.clone()), Box::new(Elev(elevated)))
    }

    #[test]
    fn the_run_value_is_pitwalls_name_and_starts_it_hidden() {
        let e = entry(&FakeSystem::new(), false);
        assert_eq!(e.command(), format!(r#""{EXE}" --hidden"#));
        assert_eq!(RUN_VALUE, "Pitwall");
    }

    #[test]
    fn turning_it_on_writes_the_users_value_only_and_reads_back_on() {
        let sys = FakeSystem::new();
        sys.emulate_run_registry();
        let mut e = entry(&sys, false);
        assert_eq!(e.is_on(), Ok(false));
        e.set(true).unwrap();
        assert_eq!(e.is_on(), Ok(true));
        assert!(
            sys.commands().iter().all(|c| !c.contains("HKLM") || !c.contains("add")),
            "{:?}",
            sys.commands()
        );
        e.set(false).unwrap();
        assert_eq!(e.is_on(), Ok(false));
    }

    #[test]
    fn an_elevated_app_never_writes_the_switch() {
        let sys = FakeSystem::new();
        sys.emulate_run_registry();
        let err = entry(&sys, true).set(true).unwrap_err();
        assert!(err.contains("administrator"), "{err}");
        assert!(sys.commands().iter().all(|c| !c.starts_with("reg add")), "{:?}", sys.commands());
    }
}
