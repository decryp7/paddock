//! The seal of an app for macOS. "To seal" means Apple's `codesign`: it writes into the app what every file in it has to be, and macOS
//! refuses to start one that was changed afterwards.
//!
//! - [`seal`] seals the programs inside first and the app last, because the app's seal covers theirs.
//! - [`verify`] asks macOS whether the seal holds, [`look`] reads who made it and how.
//!
//! - [`made_by`] asks macOS whether a seal is ours: made with our certificate, for this name.
//!
//! [`Signer`] says who seals. Without an identity no keychain is opened. With one, whoever calls has unlocked the keychain before; this crate
//! reads no password. The hardened runtime is never turned on: without an identity of Apple's macOS would then refuse the libraries of other
//! makers (rule 23).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_proc::{Limits, Outcome, Output, RunError, command, run_bounded};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Apple's program, by its whole path: a program of the same name on the `PATH` isn't it.
const CODESIGN: &str = "/usr/bin/codesign";

/// A program or library inside the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// Where it is.
    pub path: PathBuf,
    /// The name that macOS knows it by, such as `net.example.app.worker`.
    pub identifier: String,
}

/// Why nothing could be sealed or read.
#[derive(Debug, thiserror::Error)]
pub enum SealError {
    /// `codesign` said no.
    #[error("codesign refused {}: {said}", .path.display())]
    Refused {
        /// What it was asked about.
        path: PathBuf,
        /// Its words.
        said: String,
    },
    /// `codesign` could not be run.
    #[error("{0} The seal can only be made and read on a Mac.")]
    NotRun(#[from] RunError),
    /// It gave no answer, or only a part of one. So nothing is known about the seal.
    #[error("codesign didn't answer about {}: {why}", .path.display())]
    NoAnswer {
        /// What it was asked about.
        path: PathBuf,
        /// What became of it.
        why: String,
    },
    /// Its answer has not the form that we know.
    #[error("codesign says nothing about the {0} of the seal. Look at `codesign -dvvv <file>`")]
    Unreadable(&'static str),
}

/// Who made a seal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Maker {
    /// Only the linker, when it built the program. macOS calls a downloaded app like this damaged and registers no service of it.
    Linker,
    /// `codesign` without an identity.
    Nobody,
    /// Somebody with an identity.
    Identity {
        /// Apple's id of the team, when it has one.
        team: Option<String>,
    },
}

/// What a seal says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seal {
    /// The name that macOS knows the program or app by.
    pub identifier: String,
    /// Who made it.
    pub maker: Maker,
    /// The hardened runtime is on.
    pub hardened: bool,
}

/// The SHA-1 of a certificate, by which macOS knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Certificate(String);

impl FromStr for Certificate {
    type Err = &'static str;

    /// Takes 40 hex digits and nothing else: the text goes into the question that macOS is asked.
    fn from_str(text: &str) -> Result<Certificate, &'static str> {
        let good = text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit());
        good.then(|| Certificate(text.to_ascii_lowercase()))
            .ok_or("is no SHA-1 of a certificate, which has 40 hex digits")
    }
}

impl fmt::Display for Certificate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Who seals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signer {
    /// Nobody: a seal without an identity. macOS then takes every new version for another app.
    Nobody,
    /// The owner of a certificate. macOS then knows the next version again, and it keeps the rights that a person gave the last one.
    Identity {
        /// Which one.
        certificate: Certificate,
        /// The file of the keychain that it lies in. It has to be unlocked.
        keychain: PathBuf,
    },
}

impl Signer {
    /// What `codesign` is told, up to the name.
    fn asks(&self) -> Vec<OsString> {
        let mut asks: Vec<OsString> =
            vec!["--force".into(), "--timestamp=none".into(), "--sign".into()];
        match self {
            Signer::Nobody => asks.push("-".into()),
            Signer::Identity {
                certificate,
                keychain,
            } => asks.extend([
                certificate.to_string().into(),
                "--keychain".into(),
                keychain.into(),
            ]),
        }
        asks
    }
}

/// Seals `parts` in the order given, then `app` with the name `identifier`, all as `signer`. An older seal is replaced.
///
/// # Errors
/// The first one that `codesign` refused. The app is then not sealed: make it again.
pub fn seal(
    app: &Path,
    identifier: &str,
    parts: &[Part],
    signer: &Signer,
) -> Result<(), SealError> {
    let inside = parts
        .iter()
        .map(|p| (p.path.as_path(), p.identifier.as_str()));
    // per-item: `codesign` takes one identifier for all files of a call, and every program has its own.
    for (path, identifier) in inside.chain([(app, identifier)]) {
        let mut how = signer.asks();
        how.extend(["--identifier".into(), identifier.into()]);
        codesign(&how, path)?;
    }
    Ok(())
}

/// Asks macOS whether the seal of `app` and of everything in it holds.
///
/// # Errors
/// It doesn't, or that could not be asked.
pub fn verify(app: &Path) -> Result<(), SealError> {
    codesign(&["--verify", "--deep", "--strict"], app).map(drop)
}

/// Asks macOS whether the seal of `path` carries the name `identifier` and is made with `certificate`. A right such as Full Disk Access is
/// bound to these two.
///
/// # Errors
/// It is another seal, or that could not be asked.
pub fn made_by(path: &Path, identifier: &str, certificate: &Certificate) -> Result<(), SealError> {
    let ours = format!("-R=identifier \"{identifier}\" and certificate leaf = H\"{certificate}\"");
    codesign(&["--verify", "--strict", &ours], path).map(drop)
}

/// Reads the seal of a program or app.
///
/// # Errors
/// It has none, or it could not be read.
pub fn look(path: &Path) -> Result<Seal, SealError> {
    read(&codesign(&["--display", "-vvv"], path)?)
}

/// Runs `codesign` on `path` and returns what it printed, all of which it writes to its error output.
fn codesign(args: &[impl AsRef<OsStr>], path: &Path) -> Result<String, SealError> {
    let mut asked = command(CODESIGN);
    // Its words are read, so they have to be the English ones.
    asked.args(args).arg(path).env("LC_ALL", "C");
    answer(path, &run_bounded(asked, Limits::hang_guarded())?)
}

/// What `codesign` said about `path`. Only one that ended by itself has said no.
fn answer(path: &Path, out: &Output) -> Result<String, SealError> {
    let path = path.to_path_buf();
    match out.outcome {
        Outcome::Exited(status) if status.success() => {
            let whole = out.stderr().text();
            whole.map_err(|cut| SealError::NoAnswer {
                path,
                why: cut.into(),
            })
        }
        Outcome::Exited(status) if status.code().is_some() => Err(SealError::Refused {
            path,
            said: out.stderr().last_words().trim().to_string(),
        }),
        ended => Err(SealError::NoAnswer {
            path,
            why: format!("{ended:?}"),
        }),
    }
}

/// Reads what `codesign --display -vvv` printed.
///
/// # Errors
/// A line that we need is missing.
pub fn read(printed: &str) -> Result<Seal, SealError> {
    let field = |name: &str| printed.lines().find_map(|line| line.strip_prefix(name));
    let flags = printed
        .lines()
        .filter(|line| line.starts_with("CodeDirectory "))
        .find_map(|line| line.split_once(" flags=")?.1.split_whitespace().next())
        .ok_or(SealError::Unreadable("flags"))?;
    // `0x20002(adhoc,linker-signed)`, and `0x0(none)` with an identity.
    let named = flags
        .split_once('(')
        .and_then(|(_, names)| names.strip_suffix(')'))
        .ok_or(SealError::Unreadable("flags"))?;
    let has = |flag: &str| named.split(',').any(|name| name == flag);
    let maker = if has("linker-signed") {
        Maker::Linker
    } else if has("adhoc") {
        Maker::Nobody
    } else if field("Authority=").is_some() {
        let team = field("TeamIdentifier=").filter(|team| *team != "not set");
        Maker::Identity {
            team: team.map(str::to_string),
        }
    } else {
        return Err(SealError::Unreadable("maker"));
    };
    Ok(Seal {
        identifier: field("Identifier=")
            .ok_or(SealError::Unreadable("name"))?
            .to_string(),
        maker,
        hardened: has("runtime"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With our own keychain this can only be tried in the job of a release. Here it is only read what would be asked.
    #[test]
    fn an_identity_is_named_by_its_certificate_and_its_keychain() {
        let certificate: Certificate = "0123456789ABCDEF0123456789abcdef01234567".parse().unwrap();
        let signer = Signer::Identity {
            certificate,
            keychain: "/k/ci.keychain-db".into(),
        };
        let words = |signer: &Signer| signer.asks().join(OsStr::new(" "));
        assert_eq!(
            words(&signer),
            "--force --timestamp=none --sign 0123456789abcdef0123456789abcdef01234567 --keychain /k/ci.keychain-db"
        );
        assert_eq!(words(&Signer::Nobody), "--force --timestamp=none --sign -");
        for wrong in [
            "",
            "-",
            "Somebody",
            "0123456789abcdef0123456789abcdef0123456\"",
            "01234567",
        ] {
            assert!(wrong.parse::<Certificate>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn only_a_codesign_that_ended_by_itself_has_said_no() {
        let about = |outcome| answer(Path::new("Try.app"), &Output::fake(outcome, "", "words"));
        assert_eq!(about(Outcome::fake_exit(0)).unwrap(), "words");
        let no = about(Outcome::fake_exit(1)).unwrap_err();
        assert!(matches!(no, SealError::Refused { said, .. } if said == "words"));
        let none = about(Outcome::TimedOut).unwrap_err();
        assert!(matches!(none, SealError::NoAnswer { .. }));
        let mut part =
            Output::fake(Outcome::TimedOut, "", "wor").ended_unknown("the rest is missing");
        part.outcome = Outcome::fake_exit(0);
        let cut = answer(Path::new("Try.app"), &part).unwrap_err();
        assert!(
            matches!(cut, SealError::NoAnswer { why, .. } if why.contains("the rest is missing"))
        );
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            // Somebody ended it: signal 9.
            let ended = Outcome::Exited(std::process::ExitStatus::from_raw(9));
            let none = about(ended).unwrap_err();
            assert!(matches!(none, SealError::NoAnswer { .. }));
        }
    }
}
