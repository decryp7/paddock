//! Keeping tauri-build's `externalBin` copy away from the programs cargo links.
//!
//! tauri-build copies every `bundle.externalBin` file to `target/<profile>/<name>`, over the binary of that name that
//! cargo placed there. While a sidecar is only an empty placeholder (tests, `cargo check`), that replaces a real program
//! with a 0-byte file. So while any sidecar is a placeholder tauri-build is told there is no `externalBin` ([`hide_external_bin`]),
//! and empty copies an older build left behind are removed ([`stale_copies`], [`remove_files`]). Everything here is a pure
//! function of its arguments or a plain file-system call, so it is tested without Tauri.

use std::fs;
use std::path::{Path, PathBuf};

use crate::BuildError;
use paddock_env::{There, there};

/// What is known of `file`; `None`: it is missing.
fn looked_at(file: &Path) -> Result<Option<fs::Metadata>, BuildError> {
    match there(fs::metadata(file)) {
        There::Yes(of) => Ok(Some(of)),
        There::No => Ok(None),
        There::NotKnown(source) => Err(BuildError::Io {
            path: file.to_path_buf(),
            source,
        }),
    }
}

/// Whether a sidecar file is a placeholder: missing or empty (a real program is never empty).
///
/// # Errors
///
/// When the file cannot be looked at: taken for a placeholder, a real sidecar would be missing in the installer.
pub fn is_placeholder(file: &Path) -> Result<bool, BuildError> {
    Ok(looked_at(file)?.is_none_or(|of| of.len() == 0))
}

/// Whether any of the sidecar files is a placeholder.
///
/// # Errors
///
/// As [`is_placeholder`].
pub fn any_placeholder(files: &[PathBuf]) -> Result<bool, BuildError> {
    let mut any = false;
    for file in files {
        any |= is_placeholder(file)?;
    }
    Ok(any)
}

/// The value for `TAURI_CONFIG` that removes `bundle.externalBin` from tauri-build's view. `current` is the existing value:
/// Tauri merges it as a JSON merge patch, where `null` removes a key, so its other keys are kept. A value that is not a JSON
/// object is replaced (Tauri would refuse it anyway).
pub fn hide_external_bin(current: Option<&str>) -> String {
    let mut patch = current
        // conformance: dropped-error — text that is no JSON is replaced like every value that is no object: Tauri would refuse it anyway
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    if !patch["bundle"].is_object() {
        patch["bundle"] = serde_json::json!({});
    }
    patch["bundle"]["externalBin"] = serde_json::Value::Null;
    patch.to_string()
}

/// `target/<profile>`, from Cargo's `OUT_DIR` (`target/<profile>/build/<package>-<hash>/out`, and since cargo 1.100
/// `target/<profile>/build/<package>/<hash>/out`). `None` for any other shape.
///
/// This mirrors tauri-build's own `target_dir_from_out_dir` heuristic, which is where tauri-build copies the sidecars to; cargo
/// gives a build script no variable for the profile folder (rust-lang/cargo#5457), so both read it from `OUT_DIR`'s shape.
pub fn profile_dir(out_dir: &Path) -> Option<PathBuf> {
    paddock_env::cargo_layout::profile_dir_of_dir(out_dir)
}

/// The files tauri-build writes for the sidecars: `<profile_dir>/<name><ext>`.
pub fn copy_paths(profile_dir: &Path, names: &[String], ext: &str) -> Vec<PathBuf> {
    names
        .iter()
        .map(|n| profile_dir.join(format!("{n}{ext}")))
        .collect()
}

/// The copies that exist as empty files, left by a build from before the placeholders were hidden.
///
/// # Errors
///
/// When a copy cannot be looked at.
pub fn stale_copies(copies: &[PathBuf]) -> Result<Vec<PathBuf>, BuildError> {
    let mut stale = Vec::new();
    for copy in copies {
        if looked_at(copy)?.is_some_and(|of| of.is_file() && of.len() == 0) {
            stale.push(copy.clone());
        }
    }
    Ok(stale)
}

/// Removes the files; a file that is already gone is fine. Returns the files removed.
pub fn remove_files(files: &[PathBuf]) -> Result<Vec<PathBuf>, BuildError> {
    let mut removed = Vec::new();
    for file in files {
        match fs::remove_file(file) {
            Ok(()) => removed.push(file.clone()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(BuildError::Io {
                    path: file.clone(),
                    source,
                });
            }
        }
    }
    Ok(removed)
}
