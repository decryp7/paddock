//! Which folder holds fronts (the names `run front install` writes, such as `cargo` and `node`). A front finds the real tool on the `PATH` of
//! its caller, so whoever looks a program up for a child that gets a shorter `PATH` has to pass over such a folder.

use crate::{There, there};
use std::path::Path;

/// The file that an install writes last into its folder. The start of `dev` looks for it by this name too.
pub const FILE: &str = "devkit-front.json";

/// Whether `dir` holds fronts. A folder that is not there holds none.
///
/// # Errors
///
/// When the file can't be looked at, or something else has its name.
pub fn are_in(dir: &Path) -> std::io::Result<bool> {
    match there(std::fs::metadata(dir.join(FILE))) {
        There::Yes(file) if file.is_file() => Ok(true),
        There::Yes(_) => Err(std::io::Error::other(format!(
            "{FILE} is there and is no file"
        ))),
        There::No => Ok(false),
        There::NotKnown(e) => Err(e),
    }
}
