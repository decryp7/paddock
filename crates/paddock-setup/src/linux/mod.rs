//! Updates of a package for Debian and Ubuntu: [`apply`] is the administrator's part, started by the app with [`ByPkexec`].

mod app;
pub mod apply;
pub mod packages;

pub use app::ByPkexec;
pub use apply::Updates;

use crate::apply::Refusal;
use crate::args::{Options, UsageError};
use crate::exit::Exit;
use crate::{BAKED, selftest};
use apply::{Built, Handed, Stopped};
use paddock_service::privileged::files::FileKind;
use paddock_service::privileged::trust::verify_chain;
use paddock_service::privileged::trust_real::RealTrust;
use paddock_updater::{Product, UpdateKey};
use std::path::{Path, PathBuf};

/// Whether `path` and every folder above it belong to root, and nobody else may change them. A link on the way is refused.
///
/// # Errors
/// What is wrong, or what could not be looked at.
pub fn of_root(path: &Path, kind: FileKind) -> Result<(), String> {
    let text = path.to_str().ok_or("its path is no text")?;
    verify_chain(&mut RealTrust, text, kind, None, false).map_err(|why| why.describe())
}

/// What the program was asked to do.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    SelfTest,
    Apply(Handed),
}

fn parse(args: &[String]) -> Result<Asked, UsageError> {
    let (name, rest) = args.split_first().ok_or(UsageError::NoCommand)?;
    let mut options = Options::collect(rest)?;
    let asked = match name.as_str() {
        // The bundler starts every program of a package with `--self-test`.
        "self-test" | "--self-test" => Asked::SelfTest,
        "apply-update" => {
            let file = PathBuf::from(options.required("--file")?);
            if !file.is_absolute() {
                return Err(UsageError::Invalid {
                    option: "--file",
                    reason: "the whole path is required",
                });
            }
            let (signature, version, size) = options.announced()?;
            Asked::Apply(Handed {
                file,
                signature,
                version,
                size,
            })
        }
        other => return Err(UsageError::UnknownCommand(other.to_string())),
    };
    options.finish()?;
    Ok(asked)
}

/// Runs the command. What went wrong is one sentence on standard error, for the app to show; all of it is in `setup.log`.
pub fn main(args: &[String]) -> i32 {
    let handed = match parse(args) {
        Ok(Asked::Apply(handed)) => handed,
        Ok(Asked::SelfTest) => {
            for line in selftest::report(&BAKED, crate::STOP_ALL_PRESENT, crate::TEST_SEAMS_PRESENT)
            {
                println!("{line}");
            }
            return Exit::Ok.code();
        }
        Err(why) => {
            eprintln!("The setup program was started with wrong arguments: {why}.");
            return Exit::Usage.code();
        }
    };
    // Whoever started this program chose what new files may be, and nobody else may write to ours.
    // SAFETY: it only sets a number of this process.
    unsafe { libc::umask(0o022) };
    match with_what_is_built_in(&handed) {
        Ok(()) => Exit::Ok.code(),
        Err(stopped) => {
            eprintln!("{}", sentence(&stopped));
            Exit::Refused(stopped.refusal).code()
        }
    }
}

fn with_what_is_built_in(handed: &Handed) -> Result<(), Stopped> {
    let no_key = |why: String| Stopped {
        refusal: Refusal::NoKey,
        why,
    };
    let key = UpdateKey::resolve([BAKED.update_key]).map_err(no_key)?;
    let (Some(key), Some(product)) = (key, BAKED.product) else {
        return Err(no_key("the key or the app's name is missing".into()));
    };
    let built = Built {
        product: Product::new(product).map_err(no_key)?,
        key,
    };
    let program = std::env::current_exe().map_err(|why| Stopped {
        refusal: Refusal::InstallDir,
        why: format!("where this program is could not be found out: {why}"),
    })?;
    let folder = |path: &Path| of_root(path, FileKind::Dir);
    apply::apply(
        handed,
        &built,
        &program,
        Path::new(apply::STATE),
        &folder,
        &mut packages::Debian,
    )
}

/// What the app shows. On Windows the refusals have sentences of their own, because the next step is another one there.
fn sentence(stopped: &Stopped) -> String {
    let why = stopped.why.trim_end_matches('.');
    match stopped.refusal {
        Refusal::NoKey
        | Refusal::Busy
        | Refusal::TooLarge
        | Refusal::SignatureInvalid
        | Refusal::NotNewer
        | Refusal::WrongProduct => stopped.refusal.sentence().to_string(),
        Refusal::SourceNotLocal => format!("The update can't be used ({why}). Download it again."),
        Refusal::InstallerEnded | Refusal::StartFailed => {
            format!("The system refused the update: {why}.")
        }
        Refusal::InstallDir
        | Refusal::Io
        | Refusal::Squatted
        | Refusal::UpdatesFolder
        | Refusal::LockUnknown => format!(
            "Something is wrong on this computer: {why}. Try again, or install the new package by hand."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(line: &str) -> Result<Asked, UsageError> {
        let words: Vec<String> = line.split('|').map(String::from).collect();
        parse(&words)
    }

    #[test]
    fn the_command_line_is_read_whole_or_refused() {
        let handed = Handed {
            file: "/tmp/a b.deb".into(),
            signature: "c2ln".into(),
            version: "1.2.0-rc.1".parse().unwrap(),
            size: Some(5),
        };
        let line = "apply-update|--file|/tmp/a b.deb|--signature|c2ln|--version|1.2.0-rc.1|--size|5|--restart";
        assert_eq!(asked(line), Ok(Asked::Apply(handed)));
        assert_eq!(asked("--self-test"), Ok(Asked::SelfTest));
        for wrong in [
            "",
            "guard",
            "self-test|--dir|/",
            "apply-update|--file|a.deb|--signature|c2ln|--version|1.2.0|--restart",
            "apply-update|--file|/a.deb|--signature|/a.sig|--version|1|--restart",
            "apply-update|--file|/a.deb|--signature|c2ln|--version|1.2.0|--installed|1.0.0|--restart",
        ] {
            assert!(asked(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn every_refusal_is_one_line_with_a_full_stop_and_no_word_of_windows() {
        for refusal in Refusal::ALL {
            let said = sentence(&Stopped {
                refusal,
                why: "seen.".into(),
            });
            assert!(said.ends_with('.') && !said.ends_with(".."), "{said}");
            for word in ["\n", "PC", "Windows", "setup.log", "Program Files"] {
                assert!(!said.contains(word), "{said}");
            }
        }
    }

    #[test]
    fn what_a_user_may_change_is_not_of_root() {
        let dir = tempfile::tempdir().unwrap();
        let folder = paddock_env::winpath::real(dir.path()).unwrap();
        assert!(of_root(&folder, FileKind::Dir).is_err());
        assert_eq!(of_root(Path::new("/"), FileKind::Dir), Ok(()));
    }
}
