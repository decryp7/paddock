//! A check an app (or a shared crate) runs in its own tests (rule 40): [`sync_generated`], a generated file equals what
//! the code generates now, or is rewritten when `PADDOCK_WRITE_TS` is set; a stale file fails the test, so it fails CI.
//!
//! It reads files; it is meant for tests and build checks, not for the running app.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The environment variable that turns [`sync_generated`] from checking into writing.
pub const WRITE_VAR: &str = "PADDOCK_WRITE_TS";

/// Whether [`sync_generated`] checks or writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    /// Compare; a difference is an error.
    Check,
    /// Rewrite the file when it differs.
    Write,
}

impl WriteMode {
    /// [`WriteMode::Write`] when [`WRITE_VAR`] is set, else [`WriteMode::Check`].
    pub fn from_env() -> WriteMode {
        Self::from_var(std::env::var_os(WRITE_VAR))
    }

    /// The mode for the value of [`WRITE_VAR`] (set to anything but empty or `0`: write).
    pub fn from_var(value: Option<std::ffi::OsString>) -> WriteMode {
        match value {
            Some(v) if !v.is_empty() && v != "0" => WriteMode::Write,
            _ => WriteMode::Check,
        }
    }
}

/// What [`sync_generated`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Synced {
    /// The file was current.
    Current,
    /// The file was missing or stale and was rewritten.
    Written,
}

/// Why [`sync_generated`] failed.
#[derive(Debug)]
pub enum GeneratedError {
    /// The file is missing or differs from the generated text (in [`WriteMode::Check`]).
    Stale { path: PathBuf },
    /// The file could not be written.
    Io { path: PathBuf, source: io::Error },
}

impl std::fmt::Display for GeneratedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GeneratedError::Stale { path } => write!(
                f,
                "{} is stale or missing; run the test again with {WRITE_VAR}=1 and commit the file",
                path.display()
            ),
            GeneratedError::Io { path, source } => {
                write!(f, "cannot write {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for GeneratedError {}

/// Checks (or, in [`WriteMode::Write`], rewrites) the generated file `path` against `text`. Line endings on disk are
/// normalised first (a Windows checkout with `core.autocrlf` is not stale).
pub fn sync_generated(path: &Path, text: &str, mode: WriteMode) -> Result<Synced, GeneratedError> {
    let on_disk = fs::read_to_string(path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    if on_disk == text {
        return Ok(Synced::Current);
    }
    if mode == WriteMode::Check {
        return Err(GeneratedError::Stale {
            path: path.to_path_buf(),
        });
    }
    let io = |source| GeneratedError::Io {
        path: path.to_path_buf(),
        source,
    };
    fs::create_dir_all(path.parent().unwrap_or(Path::new(""))).map_err(io)?;
    fs::write(path, text).map_err(io)?;
    Ok(Synced::Written)
}
