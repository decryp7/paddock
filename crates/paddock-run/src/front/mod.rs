//! The front of the tools a person types (decision 77 of 2026-11-26).
//!
//! A program called `cargo`, `npm`, `npx`, `node`, `git`, `playwright`, `ng` or `rustup` (a name in a folder written by
//! `run front install <dir>`, [`install`]) is a front: it finds the real tool further along `PATH` (skipping itself and every other build of
//! the front that the call came through, [`resolve`]) and runs it in its own place ([`shim::run`]): a typed command behaves as if there were no
//! front.
//!
//! - **On Unix the front becomes the tool**, the same process. On Windows it waits for it in the same console and passes its exit code on.
//! - **The record is made beside it** ([`record`]; on Unix by a helper that outlives the front, `helper`) and can never stop or hold it. A
//!   record that could not be made leaves a line in the troubleshooting log ([`shim::NOT_RECORDED`]).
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
pub(crate) mod project;
mod record;
pub(crate) mod resolve;
pub(crate) mod settings;
pub(crate) mod shim;
pub(crate) mod tryout;

use paddock_env::{There, there};
pub(crate) use shim::{FRONTED, called_as, run};
use std::path::{Path, PathBuf};

/// The usual folder of the fronts, for the home folder `home`.
pub fn in_home(home: &Path) -> PathBuf {
    home.join(".devkit/front")
}

/// Whether `run front install` has put its files into `dir`.
///
/// # Errors
///
/// When that cannot be looked at.
pub fn is_installed(dir: &Path) -> std::io::Result<bool> {
    match there(std::fs::metadata(dir.join(settings::FILE))) {
        There::Yes(file) => Ok(file.is_file()),
        There::No => Ok(false),
        There::NotKnown(e) => Err(e),
    }
}
