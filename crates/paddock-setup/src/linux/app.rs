//! The app's side: it hands the download to `paddock-setup`, which the system starts as administrator once the password is given.

use super::of_root;
use paddock_env::Os;
use paddock_service::privileged::elevate::{ELEVATION_TIMEOUT, ElevationError, run_elevated};
use paddock_service::privileged::files::FileKind;
use paddock_service::{Elevator, RealSystem, RegisterError, System};
use paddock_updater::{Installer, Package, UpdateError, apply_update_args};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The program beside the app's own.
const SETUP: &str = "paddock-setup";

/// Installs updates of a package for Debian or Ubuntu, after the system has asked for an administrator's password.
#[derive(Debug)]
pub struct ByPkexec {
    program: PathBuf,
}

impl ByPkexec {
    /// For the app whose program is `app`.
    ///
    /// # Errors
    /// `paddock-setup` isn't beside it, or not only root may change it.
    pub fn new(app: &Path) -> Result<ByPkexec, String> {
        let program = app.with_file_name(SETUP);
        of_root(&program, FileKind::File)?;
        Ok(ByPkexec { program })
    }
}

impl Installer for ByPkexec {
    fn install(&self, package: &Package<'_>, _relaunch: bool) -> Result<(), UpdateError> {
        let of_root = |program: &Path| of_root(program, FileKind::File);
        // For the password too, so it is long.
        let mut system = RealSystem::new().with_timeout(ELEVATION_TIMEOUT);
        hand_over(&self.program, &of_root, &mut system, package)
    }
}

/// Starts `program` with the rights of an administrator, for `package`. It looks at the program itself, so nobody can forget to.
fn hand_over(
    program: &Path,
    of_root: &dyn Fn(&Path) -> Result<(), String>,
    system: &mut dyn System,
    package: &Package<'_>,
) -> Result<(), UpdateError> {
    let refused = |reason: String| UpdateError::NotInstalled { reason };
    of_root(program).map_err(|why| refused(format!("The setup program is not safe: {why}.")))?;
    let args = apply_update_args(package);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // It writes to the log how it ended.
    match run_elevated(Os::Linux, system, &mut OnlyWindows, program, &args, "") {
        Ok(()) => Ok(()),
        Err(ElevationError::Declined) => Err(refused(
            "No password was given, so nothing was changed.".into(),
        )),
        Err(ElevationError::Failed {
            code: Some(_),
            reason,
        }) => Err(refused(reason)),
        // Perhaps it still installs, or has. When the new version is there at the next start, this is not shown.
        Err(
            why @ (ElevationError::Failed { code: None, .. } | ElevationError::StillRunning(_)),
        ) => Err(UpdateError::InstallFailed {
            detail: format!("it is not known whether the update was installed: {why}"),
        }),
        Err(why) => Err(refused(why.to_string())),
    }
}

/// [`run_elevated`] asks for one, and uses it on Windows.
struct OnlyWindows;

impl Elevator for OnlyWindows {
    fn run_elevated(&mut self, _: &Path, _: &[&str], _: Duration) -> Result<i32, RegisterError> {
        Err(RegisterError::Unavailable("not on this system".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_service::Output;
    use paddock_service::testing::FakeSystem;

    const PROGRAM: &str = "/usr/lib/A B/paddock-setup";

    fn hand(answer: Output, of_root: Result<(), String>) -> (Result<(), UpdateError>, FakeSystem) {
        let system = FakeSystem::new();
        system.answer("pkexec", answer);
        let package = Package {
            file: Path::new("/home/a/x.deb"),
            manifest: &Default::default(),
            version: "1.1.0",
            signature: "c2ln",
            size: Some(3),
        };
        let done = hand_over(
            Path::new(PROGRAM),
            &|_| of_root.clone(),
            &mut system.clone(),
            &package,
        );
        (done, system)
    }

    fn failed(code: i32, says: &str) -> Output {
        Output {
            code: Some(code),
            stderr: says.into(),
            ..Output::default()
        }
    }

    #[test]
    fn cancel_at_the_password_question_changes_nothing_and_a_refusal_says_why() {
        assert_eq!(hand(Output::ok(""), Ok(())).0, Ok(()));
        let cancel = hand(failed(126, "Request dismissed"), Ok(())).0;
        let nothing = cancel.unwrap_err().to_string();
        assert!(nothing.contains("nothing was changed"), "{nothing}");
        let not_newer = hand(failed(27, "It is not newer.\n"), Ok(())).0;
        let reason = "It is not newer.".to_string();
        assert_eq!(not_newer, Err(UpdateError::NotInstalled { reason }));
        let nobody = hand(failed(127, "Not authorized"), Ok(())).0.unwrap_err();
        assert!(
            nobody.to_string().contains("ask an administrator"),
            "{nobody}"
        );
    }

    #[test]
    fn an_end_without_an_answer_is_not_called_a_refusal() {
        let ended = Output {
            code: None,
            ..Output::default()
        };
        let why = hand(ended, Ok(())).0.unwrap_err();
        assert!(
            matches!(&why, UpdateError::InstallFailed { detail } if detail.contains("not known")),
            "{why}"
        );
    }

    #[test]
    fn a_program_outside_a_folder_of_root_is_not_started() {
        let (done, system) = hand(Output::ok(""), Err("somebody may write there".into()));
        let why = done.unwrap_err().to_string();
        assert!(why.contains("somebody may write there"), "{why}");
        assert_eq!(system.calls(), []);

        // The rule itself: a program in a folder of the user that runs this test.
        let dir = tempfile::tempdir().unwrap();
        let folder = paddock_env::winpath::real(dir.path()).unwrap();
        std::fs::write(folder.join(SETUP), "").unwrap();
        assert!(ByPkexec::new(&folder.join("app")).is_err());
    }
}
