//! The two ports of a hand-off, so tests never touch the user's machine (rule 7): what exists on disk and starting a
//! program.

use paddock_env::{There, there};
use std::ffi::OsString;
use std::path::Path;

/// Whether a path is an existing regular file.
pub trait FileProbe: Send + Sync {
    /// True for an existing file; an error when nobody can look.
    fn is_file(&self, path: &Path) -> std::io::Result<bool>;
}

/// The real file system.
#[derive(Debug, Clone, Copy, Default)]
pub struct DiskProbe;

impl FileProbe for DiskProbe {
    fn is_file(&self, path: &Path) -> std::io::Result<bool> {
        match there(path.metadata()) {
            There::Yes(found) => Ok(found.is_file()),
            There::No => Ok(false),
            There::NotKnown(why) => Err(why),
        }
    }
}

/// Starts a program without waiting for it (the app it opens keeps running).
pub trait Spawner: Send + Sync {
    /// Starts `program` with `args`, detached, with no console window, and returns at once.
    fn launch(&self, program: &Path, args: &[OsString]) -> Result<(), String>;
}
