//! Orphan build outputs (user decision 168, 2026-11-29): a folder directly under a root that carries no owner record but is plainly a
//! build output (cargo or node markers), has not been written for [`MIN_IDLE_SECS`] and is open in no process, is removed by
//! `./dev disk clean --apply` like a recorded stale build folder. Everything else without a record stays untouched: user folders,
//! worktrees and repositories, and what the tooling keeps on purpose (CI slots, runners, sccache, VMs, Docker, the register's
//! caches: [`PROTECTED`]).
//!
//! Not measured is not a pass (ER-33): when the processes' open files cannot be read, nothing is judged unused.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// An orphan must have been idle this long: seven days (user decision 168).
pub const MIN_IDLE_SECS: u64 = 7 * 24 * 3600;

/// Names (and `name-...` prefixes) of folders the tooling keeps on purpose or that belong to something else, never judged here:
/// CI slots and runners, sccache, VMs, Docker and the declared caches (`docs/kept-folders.toml`).
pub const PROTECTED: &[&str] = &[
    "ci",
    "runner",
    "runners",
    "slot",
    "slots",
    "sccache",
    "vm",
    "vm-data",
    // conformance: no-local-vm — a folder name the cleaner never judges, not a start
    "docker",
    "orbstack",
    "cache",
    "runs",
    "trials",
    "throttle",
    "pre-push",
    "wt",
    "gen-check",
    "mutants",
];

/// A file or folder whose presence marks a cargo or node build output.
pub const MARKERS: &[&str] = &[".rustc_info.json", "CACHEDIR.TAG", "node_modules"];

fn protected(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with('.') || PROTECTED.iter().any(|p| n == *p || n.starts_with(&format!("{p}-")))
}

/// Whether `dir` or one of its children carries a build-output marker.
pub fn has_markers(dir: &Path) -> bool {
    let here = |d: &Path| MARKERS.iter().any(|m| d.join(m).symlink_metadata().is_ok());
    if here(dir) {
        return true;
    }
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().any(|e| e.file_type().is_ok_and(|t| t.is_dir()) && here(&e.path())))
        .unwrap_or(false)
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

/// `Ok(())` when the unrecorded folder `path` may be removed as an orphan build output, else why it is kept. `roots` are the roots
/// `disk` tracks (only their direct children are judged), `now` seconds since the epoch, `open` reads the paths processes have open (asked last: it is the slow part).
pub fn judge(path: &Path, roots: &[PathBuf], now: u64, open: &dyn Fn() -> Result<Vec<PathBuf>, String>) -> Result<(), String> {
    if !roots.iter().any(|r| path.parent() == Some(r.as_path())) {
        return Err("it is not directly under a root".into());
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if protected(name) {
        return Err("it is a folder the tooling keeps on purpose (CI, runners, sccache, VMs, Docker, caches)".into());
    }
    if path.join(".git").symlink_metadata().is_ok() {
        return Err("it is a git repository or worktree".into());
    }
    if !has_markers(path) {
        return Err("it has no cargo or node build markers".into());
    }
    let since = now.saturating_sub(MIN_IDLE_SECS);
    let newest = crate::safe_remove::rules::newest_write(path, since + 1)?;
    if newest > since {
        return Err(format!(
            "it was written {} day(s) ago (less than 7)",
            now.saturating_sub(newest) / 86_400
        ));
    }
    let open = open().map_err(|e| format!("the processes' open files cannot be read ({e}), so whether something uses it is not known"))?;
    let real = paddock_env::winpath::real(path).unwrap_or_else(|_| path.to_path_buf());
    if open.iter().any(|o| o.starts_with(path) || o.starts_with(&real)) {
        return Err("a process has a file or folder in it open".into());
    }
    Ok(())
}

/// Removes the orphan `path` after judging it again now: it is given an owner record (kind build, last used when it was last written, so
/// it reads as stale), which is what [`crate::safe_remove::remove`] proves a folder is the tooling's by, and the record is taken away
/// again when the removal is refused (a folder with a record would otherwise be judged by the lighter 48-hour rule next time).
pub fn remove(path: &Path, roots: &[PathBuf], now: u64) -> Result<(), crate::safe_remove::Refusal> {
    judge(path, roots, now, &crate::worktree::procs::open_paths)?;
    let mut rec = super::record::Record::new(super::record::Kind::Build, "dev:disk-clean-orphan");
    rec.last_used = last_activity(path);
    rec.created = rec.last_used;
    super::record::write(path, &rec)?;
    crate::safe_remove::remove(path, roots).map(|_| ()).inspect_err(|why| {
        // A partly removed one keeps its record: the next clean takes it by that.
        if matches!(why, crate::safe_remove::Refusal::Kept(_)) {
            let _ = std::fs::remove_file(super::record::path_of(path));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_testkit::file_time::set_folder_time;
    use std::time::Duration;

    const NOW: u64 = 2_000_000_000;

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
        assert!(why.contains("less than 7"), "{why}");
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
        assert!(judge(&dir, &r, NOW, &|| held.clone()).unwrap_err().contains("open"));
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
