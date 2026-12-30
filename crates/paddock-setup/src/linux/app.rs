//! The app's side: it hands the download to `paddock-setup`, which the system starts as administrator once the password is given.

use super::of_root;
use paddock_env::Os;
use paddock_service::privileged::elevate::{ELEVATION_TIMEOUT, ElevationError, run_elevated};
use paddock_service::privileged::files::FileKind;
use paddock_service::{Elevator, RealSystem, RegisterError, System};
use paddock_updater::packaging::Packaging;
use paddock_updater::refusal::Refusal;
use paddock_updater::{Installer, Package, UpdateError, apply_update_args, human_bytes};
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
    let refused = |refusal, detail: String| UpdateError::Refused {
        refusal,
        way: Packaging::Deb,
        detail,
    };
    of_root(program).map_err(|why| refused(Refusal::SetupUnsafe, why))?;
    let args = apply_update_args(package);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // It writes to the log how it ended.
    let Err(why) = run_elevated(Os::Linux, system, &mut OnlyWindows, program, &args, "") else {
        return Ok(());
    };
    Err(match why {
        ElevationError::Declined => refused(Refusal::Declined, String::new()),
        ElevationError::NotAuthorized(why) => refused(Refusal::NotAllowed, why),
        ElevationError::Unavailable(why) => refused(Refusal::NoPrompt, why),
        ElevationError::Invalid(why) => refused(Refusal::NotStarted, why),
        ElevationError::Failed {
            code: Some(code), ..
        } => match Refusal::of_setup(code) {
            Some(refusal @ Refusal::DiskFull) => refused(refusal, needs(package)),
            Some(refusal) => refused(refusal, String::new()),
            None => refused(
                Refusal::NotKnown,
                format!("the setup program ended with {code}"),
            ),
        },
        // Perhaps it still installs, or has. When the new version is there at the next start, this is not shown.
        ElevationError::Failed { code: None, .. } => {
            refused(Refusal::NotKnown, "the setup program was ended".into())
        }
        ElevationError::StillRunning(_) => refused(
            Refusal::NotKnown,
            "the setup program gave no answer in time".into(),
        ),
    })
}

/// Where the setup program needs room, and how much.
fn needs(package: &Package<'_>) -> String {
    let state = super::apply::STATE;
    // The package is copied there, and what is in it is unpacked beside the old version.
    match package.size {
        Some(size) => format!(
            "{state} is on it, and it needs about {} until the update is installed",
            human_bytes(size.saturating_mul(4))
        ),
        None => format!("{state} is on it"),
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
#[cfg(unix)]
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

    /// What the user reads.
    fn says(why: Result<(), UpdateError>) -> String {
        let why = why.unwrap_err();
        format!("{} {}", why.message(), why.next_step())
    }

    #[test]
    fn cancel_at_the_password_question_changes_nothing_and_every_end_has_its_words() {
        assert_eq!(hand(Output::ok(""), Ok(())).0, Ok(()));
        for (code, words) in [
            (126, "nothing was changed. Click \"Try again\""),
            (127, "Ask an administrator"),
            (4, "did not understand"),
            (5, "There is no log of it"),
            (21, "Another update of this app is running. Wait"),
            (23, "no file of yours"),
            (27, "start the app again"),
            (34, "/var/lib is on it"),
            (35, "Wait until the system's own updates are through"),
            (36, "it can't be replaced. There is no log of it. Download"),
            (
                37,
                "can't write to /var/lib. There is no log of it. Download",
            ),
            (
                101,
                "not known whether the update was installed (the setup program ended with 101)",
            ),
        ] {
            let said = says(hand(failed(code, "root saw something"), Ok(())).0);
            assert!(said.contains(words), "{code}: {said}");
        }
    }

    /// The setup program is not asked for words: what it saw could be somebody's secret.
    #[test]
    fn what_the_setup_program_prints_is_not_shown() {
        for code in (20..=37).chain([4, 5, 1, 101]) {
            let said = says(hand(failed(code, "root saw something"), Ok(())).0);
            assert!(!said.contains("root saw"), "{code}: {said}");
        }
    }

    #[test]
    fn an_end_without_an_answer_is_not_called_a_refusal() {
        let ended = Output {
            code: None,
            ..Output::default()
        };
        let said = says(hand(ended, Ok(())).0);
        assert!(
            said.contains("not known whether the update was installed"),
            "{said}"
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
