//! Orphan build outputs (user decision 168, 2026-11-29): a folder directly under a root, or one of `gen-check` named like a worktree's key
//! ([`crate::kept_folders::worktree_key`]), that carries no owner record but is plainly a build output (cargo or node markers) is removed
//! by `./dev disk clean --apply` like a recorded stale build folder, and a folder named by the key of a worktree that goes with it. This module says which folder is one ([`ours`]); age,
//! processes and repositories are the removal's questions, in the orphan row of [`crate::safe_remove::rules`]. Everything else without a
//! record stays untouched: user folders, worktrees and repositories, and what the tooling keeps on purpose (CI slots, runners, sccache,
//! VMs, Docker, the register's caches: [`PROTECTED`]).

use super::config::GEN_CHECK;
use super::record;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Names (and `name-...` prefixes) of folders the tooling keeps on purpose or that belong to something else, never judged here:
/// CI slots and runners, sccache, VMs, Docker and the declared caches (`docs/kept-folders.toml`).
pub const PROTECTED: &[&str] = &[
    "ci", "runner", "runners", "slot", "slots", "sccache", "vm", "vm-data",
    // conformance: no-local-vm — a folder name the cleaner never judges, not a start
    "docker", "orbstack", "cache", "runs", "trials", "throttle", "pre-push", "wt", GEN_CHECK, "mutants",
];

/// A file or folder whose presence marks a cargo or node build output.
pub const MARKERS: &[&str] = &[".rustc_info.json", "CACHEDIR.TAG", "node_modules"];

fn protected(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with('.') || PROTECTED.iter().any(|p| n == *p || n.starts_with(&format!("{p}-")))
}

/// What marks `dir` as a build output: a marker in it or in one of its folders.
pub fn marker(dir: &Path) -> Option<PathBuf> {
    let here = |d: &Path| MARKERS.iter().map(|m| d.join(m)).find(|m| m.symlink_metadata().is_ok());
    here(dir).or_else(|| {
        let folders = std::fs::read_dir(dir).ok()?.flatten();
        folders
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .find_map(|e| here(&e.path()))
    })
}

fn secs(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The newest modification time of `dir`, its entries and the entries of its folders (two levels: a cargo target's `debug/...` gets a
/// new entry with every build, while the top folder's own time never moves).
pub fn last_activity(dir: &Path) -> u64 {
    let mtime = |p: &Path| p.symlink_metadata().and_then(|m| m.modified()).map_or(0, secs);
    let mut newest = mtime(dir);
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            newest = newest.max(mtime(&e.path()));
            if e.file_type().is_ok_and(|t| t.is_dir())
                && let Ok(inner) = std::fs::read_dir(e.path())
            {
                for i in inner.flatten() {
                    newest = newest.max(mtime(&i.path()));
                }
            }
        }
    }
    newest
}

/// Whether `disk clean` looks for orphans at `path`: directly under a root, and not a name the tooling keeps on purpose; or in a root's
/// `gen-check`, with a name that has a worktree's key.
pub fn swept(path: &Path, roots: &[PathBuf]) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return false;
    };
    roots
        .iter()
        .any(|r| (parent == r && !protected(name)) || (parent == r.join(GEN_CHECK) && crate::kept_folders::is_worktree_key(name)))
}

/// `Ok(())` when `path` is a build output without an owner record that is the tooling's to remove: `disk clean` looks for it there
/// ([`swept`]), or the key of `worktree` names it. `roots` are the roots `disk` tracks.
pub fn ours(path: &Path, roots: &[PathBuf], worktree: Option<&Path>) -> Result<(), String> {
    match worktree {
        Some(w) => {
            if !roots.iter().any(|r| crate::kept_folders::keyed(r, w).iter().any(|k| k == path)) {
                return Err("the worktree's key does not name it".into());
            }
        }
        None if swept(path, roots) => {}
        None if roots.iter().any(|r| path.parent() == Some(r.as_path())) => {
            return Err("it is a folder the tooling keeps on purpose (CI, runners, sccache, VMs, Docker, caches)".into());
        }
        None => return Err("it is not directly under a root, nor in its gen-check under a worktree's key".into()),
    }
    match record::read(path) {
        Ok(None) => {}
        Ok(Some(_)) => return Err("it has an owner record".into()),
        Err(e) => return Err(format!("its owner record is unreadable ({e})")),
    }
    match path.join(".git").symlink_metadata() {
        Ok(_) => return Err("it is a git repository or worktree".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("whether it is a git repository is not known ({e})")),
    }
    marker(path)
        .map(|_| ())
        .ok_or_else(|| "it has no cargo or node build markers".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_testkit::file_time::set_folder_time;
    use std::time::Duration;

    const NOW: u64 = 2_000_000_000;

    /// What the one removal says about `dir`.
    fn judge(dir: &Path, roots: &[PathBuf], now: u64, open: &dyn Fn() -> Result<Vec<PathBuf>, String>) -> Result<(), String> {
        use crate::safe_remove::{Kind, Seen, check_kind};
        let seen = Seen {
            open,
            now,
            ..Seen::with(Ok(Vec::new()))
        };
        check_kind(&Kind::Orphan { worktree: None }, dir, roots, &seen).map(|_| ())
    }

    /// A folder under a root with `marker` (a file name, or `None`) whose newest entry is `age_days` old.
    fn orphan(root: &Path, name: &str, marker: Option<&str>, age_days: u64) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(dir.join("debug/out")).unwrap();
        if let Some(m) = marker {
            std::fs::write(dir.join(m), "x").unwrap();
        }
        std::fs::write(dir.join("debug/out/lib.rlib"), vec![0u8; 1000]).unwrap();
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(NOW - age_days * 86_400);
        for p in [
            dir.join("debug/out/lib.rlib"),
            dir.join("debug/out"),
            dir.join("debug"),
            dir.join(marker.unwrap_or("none")),
            dir.clone(),
        ] {
            if p.is_dir() {
                set_folder_time(&p, t);
            } else if p.is_file() {
                std::fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
            }
        }
        dir
    }

    fn roots(d: &tempfile::TempDir) -> Vec<PathBuf> {
        vec![paddock_env::winpath::real(d.path()).unwrap()]
    }

    #[test]
    fn a_cargo_orphan_idle_for_seven_days_may_go() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(&d);
        let dir = orphan(&r[0], "old-target", Some("CACHEDIR.TAG"), 7);
        assert_eq!(judge(&dir, &r, NOW, &|| Ok(Vec::new())), Ok(()));
    }

    #[test]
    fn a_node_orphan_with_node_modules_counts_the_same() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(&d);
        let dir = orphan(&r[0], "old-node", None, 9);
        std::fs::create_dir(dir.join("node_modules")).unwrap();
        set_folder_time(
            &dir.join("node_modules"),
            SystemTime::UNIX_EPOCH + Duration::from_secs(NOW - 9 * 86_400),
        );
        set_folder_time(&dir, SystemTime::UNIX_EPOCH + Duration::from_secs(NOW - 9 * 86_400));
        assert_eq!(judge(&dir, &r, NOW, &|| Ok(Vec::new())), Ok(()));
    }

    #[test]
    fn a_six_day_old_orphan_is_kept() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(&d);
        let dir = orphan(&r[0], "young-target", Some(".rustc_info.json"), 6);
        let why = judge(&dir, &r, NOW, &|| Ok(Vec::new())).unwrap_err();
        assert!(why.contains("in the last 7 days"), "{why}");
    }

    #[test]
    fn a_new_file_deep_in_the_target_keeps_it_though_the_top_folder_is_old() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(&d);
        let dir = orphan(&r[0], "busy-target", Some("CACHEDIR.TAG"), 30);
        std::fs::write(dir.join("debug/out/fresh.o"), "x").unwrap();
        let now = secs(SystemTime::now());
        assert!(judge(&dir, &r, now, &|| Ok(Vec::new())).is_err(), "a build wrote into it just now");
    }

    #[test]
    fn an_orphan_a_process_has_open_is_kept_and_so_is_one_whose_open_files_cannot_be_read() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(&d);
        let dir = orphan(&r[0], "held-target", Some("CACHEDIR.TAG"), 30);
        let held = Ok(vec![dir.join("debug/out/lib.rlib")]);
        assert!(judge(&dir, &r, NOW, &|| held.clone()).unwrap_err().contains("file inside"));
        let unknown = Err("lsof printed nothing".to_string());
        assert!(judge(&dir, &r, NOW, &|| unknown.clone()).unwrap_err().contains("not known"));
        let elsewhere = Ok(vec![r[0].join("another/file")]);
        assert_eq!(
            judge(&dir, &r, NOW, &|| elsewhere.clone()),
            Ok(()),
            "control: an unrelated open file does not hold it"
        );
    }

    #[test]
    fn an_orphan_without_markers_is_kept_however_old() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(&d);
        let dir = orphan(&r[0], "someones-photos", None, 400);
        assert!(judge(&dir, &r, NOW, &|| Ok(Vec::new())).unwrap_err().contains("no cargo or node"));
    }

    #[test]
    fn what_the_tooling_keeps_and_repositories_are_never_orphans() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(&d);
        for name in [
            "sccache-s3",
            "ci-slots",
            "vm-data",
            "docker",
            "runner",
            "cache",
            ".hidden",
            "gen-check",
        ] {
            let dir = orphan(&r[0], name, Some("CACHEDIR.TAG"), 90);
            assert!(
                judge(&dir, &r, NOW, &|| Ok(Vec::new())).unwrap_err().contains("on purpose"),
                "{name}"
            );
        }
        let repo = orphan(&r[0], "a-clone", Some("CACHEDIR.TAG"), 90);
        std::fs::write(repo.join(".git"), "gitdir: x").unwrap();
        assert!(judge(&repo, &r, NOW, &|| Ok(Vec::new())).unwrap_err().contains("git"));
        let nested = orphan(&r[0].join("inner"), "deep", Some("CACHEDIR.TAG"), 90);
        assert!(judge(&nested, &r, NOW, &|| Ok(Vec::new())).unwrap_err().contains("directly under"));
    }
}
