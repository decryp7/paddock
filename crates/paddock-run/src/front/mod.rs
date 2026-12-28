//! The front of the tools a person types (decision 77 of 2026-11-26).
//!
//! A program called `cargo`, `npm`, `npx`, `node`, `git`, `playwright`, `ng` or `rustup` (a name in a folder written by
//! `run front install <dir>`, [`install`]) is a front: it finds the real tool further along `PATH` (skipping itself and every other build of
//! the front that the call came through, [`resolve`]) and runs it in its own place ([`shim::run`]): a typed command behaves as if there were no
//! front.
//!
//! - **On Unix the front becomes the tool**, the same process. On Windows it waits for it in the same console and passes its exit code on.
//! - **The record is made beside it** ([`record`]; on Unix by a helper that outlives the front, `helper`) and can never stop it or hold its
//!   start. A record that could not be made leaves a line in the troubleshooting log ([`shim::NOT_RECORDED`]); where the front still has the
//!   screen, it says when that log may lack a line (`lines`).
//! - Where the machine records nothing, the tool runs with nothing beside it.
//! - **A coding agent is refused** what the command rules of the repository forbid ([`judge`]); nobody else is asked.
//! - Nested: when `DEVKIT_RUN_HELD` names a live holder, the tool runs as a part of that step (the same rule as `run`).
//! - Opt out: `DEVKIT_FRONT=off`, or a file `.devkit-front-off` in the project folder or above ([`project`]): the real tool is run
//!   with no record.

#[cfg(unix)]
pub(crate) mod as_left;
pub mod coverage;
#[cfg(unix)]
mod helper;
pub(crate) mod install;
pub(crate) mod judge;
mod lines;
pub(crate) mod project;
mod record;
pub(crate) mod resolve;
pub(crate) mod settings;
pub(crate) mod shim;
pub(crate) mod tryout;

use paddock_env::{There, there};
pub(crate) use shim::{FRONTED, called_as, run};
use std::path::{Component, Path, PathBuf};

/// The usual folder of the fronts, for the home folder `home`.
pub fn in_home(home: &Path) -> PathBuf {
    home.join(".devkit/front")
}

/// The folder `dir` as the system knows it: in full, links followed, and what is not there yet behind the last part that is. On macOS a second
/// name of a disk (`/System/Volumes/Data`) stays, and what is not there keeps its large and small letters.
///
/// # Errors
///
/// When the system cannot say which folder it is. By its spelling alone nobody could.
pub(crate) fn real_name(dir: &Path) -> Result<PathBuf, String> {
    let whole = std::path::absolute(dir).map_err(|e| {
        format!(
            "{}: the folder that this runs in is not known: {e}",
            dir.display()
        )
    })?;
    let untold = |part: &Path, why: String| {
        let (dir, part) = (dir.display(), part.display());
        format!("it cannot be told which folder {dir} is: {part} {why}")
    };
    // Without a separator at the end: the system looks past a link with one.
    let whole: PathBuf = whole.components().collect();
    for part in whole.ancestors() {
        match there(part.symlink_metadata()) {
            There::No => {}
            There::NotKnown(e) => return Err(untold(part, format!("cannot be looked at: {e}"))),
            There::Yes(_) => {
                let real = match there(paddock_env::winpath::real(part)) {
                    There::Yes(real) => real,
                    There::No => {
                        return Err(untold(part, "is a link that leads to nothing".into()));
                    }
                    There::NotKnown(e) => {
                        return Err(untold(part, format!("cannot be followed: {e}")));
                    }
                };
                let rest = whole.strip_prefix(part).unwrap_or(Path::new(""));
                if rest.components().any(|c| c == Component::ParentDir) {
                    return Err(untold(
                        part,
                        "is there, but not all that stands before a `..`".into(),
                    ));
                }
                // One by one: `join` with nothing would add a separator.
                return Ok(rest.iter().fold(real, |at, name| at.join(name)));
            }
        }
    }
    Err(untold(&whole, "has no part that is there".into()))
}

/// Whether `run front install` has put its files into `dir`.
///
/// # Errors
///
/// When that cannot be looked at, or something else has the name of the last file.
pub fn is_installed(dir: &Path) -> std::io::Result<bool> {
    match there(std::fs::metadata(dir.join(settings::FILE))) {
        There::Yes(file) if file.is_file() => Ok(true),
        There::Yes(_) => Err(std::io::Error::other(format!(
            "{} is there and is no file",
            settings::FILE
        ))),
        // "Not there" is also the answer when a link on the way leads nowhere, such as to a disk that is away.
        There::No => real_name(dir).map(|_| false).map_err(std::io::Error::other),
        There::NotKnown(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something else under the name of the last file: an install was there, and nobody can say of what.
    #[test]
    fn a_last_file_that_is_none_does_not_mean_nothing_is_installed() {
        let t = tempfile::tempdir().unwrap();
        assert!(!is_installed(t.path()).unwrap());
        let file = t.path().join(settings::FILE);
        std::fs::create_dir(&file).unwrap();
        assert!(is_installed(t.path()).is_err());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, "").unwrap();
        assert!(is_installed(t.path()).unwrap());
    }
}
