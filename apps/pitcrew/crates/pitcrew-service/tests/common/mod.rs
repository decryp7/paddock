//! What every service test shares: it runs on invented folders, names and pipes, never on an installed Pitcrew (ER-14).
//!
//! The Windows CI runner runs as a child of the user's own Pitcrew service, so the real service, its folder and its pipe
//! `\\.\pipe\pitcrew` are on the machine the tests run on. [`assert_invented`] is the guard every test calls before it creates
//! or starts anything: it panics when a folder is, or is inside, the installed service's data folder, or when the pipe the
//! service would serve is the installed one.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// The installed service's data folder on this machine (`None` when the OS gives no such folder).
pub fn installed_data_dir() -> Option<PathBuf> {
    pitcrew_service::paths::data_dir()
}

/// Panics when `folder` is the installed service's data folder or inside it, or `data` would be served on the installed pipe.
/// Called before anything is created, so a mistake touches nothing.
pub fn assert_invented(folder: &Path, data: &Path) {
    assert_invented_against(folder, data, installed_data_dir().as_deref());
}

/// [`assert_invented`] with the installed folder given.
pub fn assert_invented_against(folder: &Path, data: &Path, installed: Option<&Path>) {
    let norm = |p: &Path| p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase();
    if let Some(installed) = installed {
        let (inst, here) = (norm(installed), norm(folder));
        assert!(
            here != inst && !here.starts_with(&format!("{inst}/")),
            "a test would use the installed Pitcrew's folder {}: tests use invented folders only",
            folder.display()
        );
    }
    #[cfg(windows)]
    assert_ne!(
        pitcrew_service::ipc::pipe_name(data),
        pitcrew_service::ipc::PIPE_NAME,
        "a test would serve the installed Pitcrew's pipe: tests use invented pipe names only"
    );
    #[cfg(not(windows))]
    let _ = data;
}
