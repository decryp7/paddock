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
use paddock_proc::self_test;
use paddock_service::privileged::files::FileKind;
use paddock_service::privileged::trust::verify_chain;
use paddock_service::privileged::trust_real::RealTrust;
use paddock_updater::packaging::Packaging;
use paddock_updater::{Product, UpdateKey};
use std::ffi::OsString;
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
    /// Whether it starts, as the bundler asks every program of a package.
    Starts,
    /// What was built into it.
    SelfTest,
    Apply(Handed),
}

fn parse(args: &[String], caller: u32) -> Result<Asked, UsageError> {
    let (name, rest) = args.split_first().ok_or(UsageError::NoCommand)?;
    let mut options = Options::collect(rest)?;
    let asked = match name.as_str() {
        self_test::FLAG => Asked::Starts,
        "self-test" => Asked::SelfTest,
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
                caller,
            })
        }
        other => return Err(UsageError::UnknownCommand(other.to_string())),
    };
    options.finish()?;
    Ok(asked)
}

/// The user who asked: `pkexec` says it, and nobody can say it in its place. Without `pkexec` it is whoever started this program.
fn caller(by_pkexec: Option<OsString>, own: u32) -> Result<u32, String> {
    let Some(said) = by_pkexec else {
        return Ok(own);
    };
    let number = said.to_str().and_then(|said| said.parse().ok());
    number.ok_or_else(|| "it is not known who asked for the update".into())
}

/// Runs the command. The app gets only the exit code, and makes the words for the user of it: what this program saw may be nobody else's
/// matter. What it was is in `setup.log`.
pub fn main(args: &[String]) -> i32 {
    // SAFETY: it only reads a number of this process, and never fails.
    let own = unsafe { libc::getuid() };
    let asked = caller(std::env::var_os("PKEXEC_UID"), own)
        .and_then(|caller| parse(args, caller).map_err(|why| why.to_string()));
    let handed = match asked {
        Ok(Asked::Apply(handed)) => handed,
        Ok(Asked::Starts) => {
            return self_test::run(
                "paddock-setup",
                crate::PROGRAM_VERSION,
                &[],
                &mut std::io::stdout(),
            );
        }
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
            eprintln!("{}", stopped.refusal.says(Packaging::Deb).what);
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
        refusal: Refusal::NoPackage,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(line: &str) -> Result<Asked, UsageError> {
        let words: Vec<String> = line.split('|').map(String::from).collect();
        parse(&words, 7)
    }

    #[test]
    fn the_command_line_is_read_whole_or_refused() {
        let handed = Handed {
            file: "/tmp/a b.deb".into(),
            signature: "c2ln".into(),
            version: "1.2.0-rc.1".parse().unwrap(),
            size: Some(5),
            caller: 7,
        };
        let line = "apply-update|--file|/tmp/a b.deb|--signature|c2ln|--version|1.2.0-rc.1|--size|5|--restart";
        assert_eq!(asked(line), Ok(Asked::Apply(handed)));
        assert_eq!(asked("--self-test"), Ok(Asked::Starts));
        assert_eq!(asked("self-test"), Ok(Asked::SelfTest));
        for wrong in [
            "",
            "guard",
            "self-test|--dir|/",
            "--self-test|--dir|/",
            "apply-update|--file|a.deb|--signature|c2ln|--version|1.2.0|--restart",
            "apply-update|--file|/a.deb|--signature|/a.sig|--version|1|--restart",
            "apply-update|--file|/a.deb|--signature|c2ln|--version|1.2.0|--installed|1.0.0|--restart",
        ] {
            assert!(asked(wrong).is_err(), "{wrong}");
        }
    }

    /// The app gets only the number.
    #[test]
    fn each_command_ends_with_its_number() {
        let code = |line: &str| main(&line.split('|').map(String::from).collect::<Vec<_>>());
        for test in ["--self-test", "self-test"] {
            assert_eq!(code(test), Exit::Ok.code());
        }
        assert_eq!(code("guard"), Exit::Usage.code());
        // This build has no key, so nothing is looked at.
        let line = "apply-update|--file|/a.deb|--signature|c2ln|--version|1.2.0|--restart";
        assert_eq!(code(line), Exit::Refused(Refusal::NoKey).code());
    }

    #[test]
    fn pkexec_says_who_asked_and_nobody_is_guessed() {
        assert_eq!(caller(Some("1000".into()), 0), Ok(1000));
        assert_eq!(caller(None, 501), Ok(501));
        for strange in ["", "-1", "root", "1000 "] {
            assert!(caller(Some(strange.into()), 0).is_err(), "{strange:?}");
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
