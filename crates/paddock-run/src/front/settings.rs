//! What a front knows of the program that installed it: where that program keeps its state and its run logs. The front knows no
//! project, so without this its records would go to the per-user folder and no view of the installing program would show them.

use crate::program::Around;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The file beside the names, in the installed folder.
pub const FILE: &str = "devkit-front.json";

/// Writes the folders `state` and `runs` into `dir`, whole or not at all.
///
/// # Errors
///
/// When the file cannot be written.
pub fn write(dir: &Path, state: &Path, runs: &Path) -> std::io::Result<()> {
    let text =
        json!({ "state": state.to_string_lossy(), "runs": runs.to_string_lossy() }).to_string();
    paddock_env::write_atomic(&dir.join(FILE), text.as_bytes(), false)
        .map_err(std::io::Error::other)
}

/// What the front in `dir` is told. A file that is missing or cannot be read tells nothing: the machine's own folders are used.
pub fn read(dir: &Path) -> Around {
    let text = std::fs::read(dir.join(FILE)).ok();
    let said: Option<Value> = text.and_then(|t| serde_json::from_slice(&t).ok());
    let folder = |key: &str| {
        Some(PathBuf::from(said.as_ref()?.get(key)?.as_str()?)).filter(|p| p.is_absolute())
    };
    Around {
        state: folder("state"),
        runs: folder("runs"),
        ..Around::default()
    }
}
