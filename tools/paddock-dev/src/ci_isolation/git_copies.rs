//! The clean-up of the private copies of Git that `.gitea/actions/git-private` makes on a Windows runner (ADR NEW-windows-private-git;
//! nightly 11848). The action (PowerShell) computes the key, makes the copy and writes its owner file; this module never computes a key and
//! only reads owner files. A folder without a valid owner file is never touched, and the owner file itself is never removed apart from
//! the whole copy.
//!
//! Owner file `paddock-git-owner` (the one declaration of the format; the writer is the marked lines of git-private.ps1, and a Windows
//! test reads a file that those lines really wrote): line 1 `paddock-git-copy 1`, then `key=<folder name>` and more `key=value` lines.
//!
//! Two jobs: (1) a copy that is not this job's (`PADDOCK_GIT_PRIVATE`), whose `used` file (its time is set by the action at each job start)
//! is older than `UNUSED_DAYS` and that can be renamed (Windows refuses while a program runs in it) is removed; (2) the entries of this
//! job's copy's `tmp` whose newest time (the later of made and changed, for the entry and all inside it) is older than `TMP_DAYS` are removed,
//! the folder itself stays.

use super::{Ctx, R, Sinks};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The file that marks a folder as a copy of ours.
pub const OWNER_FILE: &str = "paddock-git-owner";
/// The first line of the owner file.
pub const OWNER_HEADER: &str = "paddock-git-copy 1";
/// A copy not used for this long is removed.
pub const UNUSED_DAYS: u64 = 2;
/// An entry of a copy's `tmp` untouched for this long is removed.
pub const TMP_DAYS: u64 = 7;
/// Entries looked at in one tree (a bound on a huge `tmp`).
const BUDGET: usize = 100_000;

/// The `key=` value of a valid owner file, or `None` (missing, other header, no key).
pub fn owner_key(copy: &Path) -> Option<String> {
    let text = std::fs::read_to_string(copy.join(OWNER_FILE)).ok()?;
    let mut lines = text.lines();
    if lines.next()?.trim() != OWNER_HEADER {
        return None;
    }
    lines
        .find_map(|l| l.trim().strip_prefix("key=").map(|k| k.trim().to_string()))
        .filter(|k| !k.is_empty())
}

/// `<runner folder>/paddock-git`, from `RUNNER_TEMP` (`<runner folder>/<work>/<job>/tmp`), the same folder the action uses.
fn copies_root(ctx: &Ctx) -> Option<PathBuf> {
    let t = ctx.get("RUNNER_TEMP")?.replace('\\', "/");
    let mut p = PathBuf::from(t.trim_end_matches('/'));
    for _ in 0..3 {
        p = p.parent()?.to_path_buf();
    }
    Some(p.join("paddock-git"))
}

fn made_or_changed(m: &std::fs::Metadata) -> Option<SystemTime> {
    [m.modified().ok(), m.created().ok()].into_iter().flatten().max()
}

fn is_link(m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.file_type().is_symlink()
}

/// The newest of made and changed time of `p` and everything inside it; a link counts as its own time and is not entered; a folder that
/// cannot be read, or too many entries, count as `now` (kept).
fn newest(p: &Path, now: SystemTime, budget: &mut usize) -> SystemTime {
    let Ok(m) = std::fs::symlink_metadata(p) else { return now };
    let mut t = made_or_changed(&m).unwrap_or(now);
    if !m.is_dir() || is_link(&m) {
        return t;
    }
    let Ok(rd) = std::fs::read_dir(p) else { return now };
    for e in rd.flatten() {
        if *budget == 0 {
            return now;
        }
        *budget -= 1;
        t = t.max(newest(&e.path(), now, budget));
    }
    t
}

fn older_than(t: SystemTime, now: SystemTime, days: u64) -> bool {
    now.duration_since(t).is_ok_and(|d| d > Duration::from_secs(days * 86_400))
}

/// The time of the last job that took a copy: its `used` file, else its owner file.
fn last_used(copy: &Path) -> Option<SystemTime> {
    [copy.join("used"), copy.join(OWNER_FILE)]
        .iter()
        .find_map(|f| std::fs::metadata(f).ok().and_then(|m| made_or_changed(&m)))
}

/// Cleans the copies and this job's `tmp`; every outcome of a look is one line.
pub fn sweep(ctx: &Ctx, io: &mut Sinks<'_>) -> R<()> {
    sweep_at(ctx, io, SystemTime::now());
    Ok(())
}

fn sweep_at(ctx: &Ctx, io: &mut Sinks<'_>, now: SystemTime) {
    let Some(root) = copies_root(ctx) else { return };
    let mine = ctx.get("PADDOCK_GIT_PRIVATE").map(|p| PathBuf::from(p.replace('\\', "/")));
    let Ok(rd) = std::fs::read_dir(&root) else { return };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    for d in dirs {
        if owner_key(&d).is_none() {
            continue;
        }
        let is_mine = mine.as_ref().is_some_and(|m| m == &d);
        if is_mine {
            sweep_tmp(&d, io, now);
            continue;
        }
        let Some(used) = last_used(&d) else { continue };
        if !older_than(used, now, UNUSED_DAYS) {
            continue;
        }
        let gone = PathBuf::from(format!("{}.removing-{}", d.display(), std::process::id()));
        if let Err(e) = std::fs::rename(&d, &gone) {
            io.say(format!(
                "git-private: kept {} (unused for {UNUSED_DAYS} days, but it cannot be renamed, so it is in use: {e})",
                d.display()
            ));
            continue;
        }
        match std::fs::remove_dir_all(&gone) {
            Ok(()) => io.say(format!(
                "git-private: removed the copy {} (not used for {UNUSED_DAYS} days)",
                d.display()
            )),
            Err(e) => io.say(format!(
                "::warning::git-private: removed only part of {} ({e}); the rest is {}",
                d.display(),
                gone.display()
            )),
        }
    }
}

fn sweep_tmp(copy: &Path, io: &mut Sinks<'_>, now: SystemTime) {
    let Ok(rd) = std::fs::read_dir(copy.join("tmp")) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for e in entries {
        let mut budget = BUDGET;
        if !older_than(newest(&e, now, &mut budget), now, TMP_DAYS) {
            continue;
        }
        let r = match std::fs::symlink_metadata(&e) {
            Ok(m) if m.is_dir() && !is_link(&m) => std::fs::remove_dir_all(&e),
            Ok(_) => std::fs::remove_file(&e),
            Err(_) => continue,
        };
        match r {
            Ok(()) => io.say(format!("git-private: removed {} (older than {TMP_DAYS} days)", e.display())),
            Err(err) => io.say(format!("git-private: kept {} ({err})", e.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_isolation::testkit::ctx;
    use paddock_testkit::file_time::set_folder_time;

    const DAY: Duration = Duration::from_secs(86_400);

    /// A runner folder with `paddock-git` and a job `tmp`; returns (runner folder, job's RUNNER_TEMP).
    fn runner(d: &Path) -> (PathBuf, PathBuf) {
        let temp = d.join("work/0123456789abcdef/tmp");
        std::fs::create_dir_all(&temp).unwrap();
        std::fs::create_dir_all(d.join("paddock-git")).unwrap();
        (d.to_path_buf(), temp)
    }

    fn copy(d: &Path, name: &str, owner: bool) -> PathBuf {
        let c = d.join("paddock-git").join(name);
        std::fs::create_dir_all(c.join("tmp")).unwrap();
        if owner {
            std::fs::write(c.join(OWNER_FILE), format!("{OWNER_HEADER}\nkey={name}\ngit_version=x\n")).unwrap();
        }
        std::fs::write(c.join("used"), "t").unwrap();
        c
    }

    fn run(temp: &Path, mine: Option<&Path>) -> String {
        let mine_s = mine.map(|m| m.display().to_string()).unwrap_or_default();
        let c = ctx(&[("RUNNER_TEMP", &temp.display().to_string()), ("PADDOCK_GIT_PRIVATE", &mine_s)]);
        let (mut o, mut e) = (Vec::new(), Vec::new());
        sweep(&c, &mut Sinks { out: &mut o, err: &mut e }).unwrap();
        String::from_utf8(e).unwrap()
    }

    fn old(p: &Path, days: u64) {
        set_folder_time(p, SystemTime::now() - DAY * days as u32);
    }

    #[test]
    fn an_owner_file_is_read_by_its_header_and_key_only() {
        let d = tempfile::tempdir().unwrap();
        let (r, _) = runner(d.path());
        let c = copy(&r, "git-aaaa", true);
        assert_eq!(owner_key(&c).as_deref(), Some("git-aaaa"));
        std::fs::write(c.join(OWNER_FILE), "paddock-git-copy 2\nkey=git-aaaa\n").unwrap();
        assert_eq!(owner_key(&c), None, "another version is not read");
        std::fs::write(c.join(OWNER_FILE), format!("{OWNER_HEADER}\ngit_version=x\n")).unwrap();
        assert_eq!(owner_key(&c), None, "no key");
        assert_eq!(owner_key(&copy(&r, "git-bbbb", false)), None, "no file");
    }

    #[test]
    fn a_copy_unused_for_days_is_removed_and_a_fresh_one_and_this_jobs_stay() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let stale = copy(&r, "git-1111", true);
        let fresh = copy(&r, "git-2222", true);
        let mine = copy(&r, "git-3333", true);
        for c in [&stale, &mine] {
            old(&c.join("used"), 3);
        }
        let said = run(&temp, Some(&mine));
        assert!(!stale.exists(), "{said}");
        assert!(fresh.exists() && mine.exists());
        assert!(said.contains("removed the copy"), "{said}");
    }

    #[test]
    fn a_folder_without_our_owner_file_is_never_touched() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let other = copy(&r, "somebody-elses", false);
        old(&other.join("used"), 30);
        run(&temp, None);
        assert!(other.exists());
    }

    #[test]
    fn a_copy_that_cannot_be_renamed_is_kept() {
        // A held rename target stands in for Windows' refusal while a program runs inside: the name the sweep wants is taken by a file.
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let stale = copy(&r, "git-4444", true);
        old(&stale.join("used"), 5);
        let taken = format!("{}.removing-{}", stale.display(), std::process::id());
        std::fs::write(&taken, "x").unwrap();
        let said = run(&temp, None);
        assert!(stale.exists(), "{said}");
        assert!(said.contains("cannot be renamed"), "{said}");
    }

    #[test]
    fn this_jobs_tmp_loses_only_entries_old_in_made_and_changed_time_and_keeps_its_folder() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let mine = copy(&r, "git-5555", true);
        let t = mine.join("tmp");
        let stale = t.join("stale");
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::write(stale.join("f"), "x").unwrap();
        // An old folder holding a file that is new (a copy or an unpacked archive keeps old times; here the file is simply new).
        let held = t.join("held");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(held.join("new"), "x").unwrap();
        for p in [&stale.join("f"), &stale, &held] {
            old(p, 9);
        }
        let said = run(&temp, Some(&mine));
        assert!(!stale.exists(), "{said}");
        assert!(held.join("new").exists(), "{said}");
        assert!(t.is_dir() && mine.join(OWNER_FILE).is_file());
    }

    #[test]
    fn the_sweep_without_a_runner_temp_does_nothing() {
        let c = ctx(&[]);
        let (mut o, mut e) = (Vec::new(), Vec::new());
        sweep(&c, &mut Sinks { out: &mut o, err: &mut e }).unwrap();
        assert!(e.is_empty());
    }

    #[test]
    fn the_tmpdir_sweep_of_a_windows_job_reaches_the_copies() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let stale = copy(&r, "git-6666", true);
        old(&stale.join("used"), 4);
        let c = ctx(&[("RUNNER_TEMP", &temp.display().to_string()), ("RUNNER_OS", "Windows")]);
        let (code, _, err) = crate::ci_isolation::testkit::go(&c, &["tmpdir", "sweep"]);
        assert_eq!(code, 0, "{err}");
        assert!(!stale.exists(), "{err}");
    }

    /// The action's own lines (between the `owner-begin` and `owner-end` marks of git-private.ps1) write a file that this module reads.
    #[test]
    fn the_marked_lines_of_the_action_exist_and_write_a_file_the_reader_accepts() {
        let ps1 = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../.gitea/actions/git-private/git-private.ps1"
        ))
        .unwrap();
        let (_, rest) = ps1.split_once("# owner-begin").expect("owner-begin mark");
        let (lines, _) = rest.split_once("# owner-end").expect("owner-end mark");
        let lines = lines.split_once('\n').map(|x| x.1).unwrap_or("");
        assert!(lines.contains("paddock-git-copy 1") && lines.contains("key=$name"), "{lines}");
        #[cfg(windows)]
        {
            let d = tempfile::tempdir().unwrap();
            let script = format!(
                "$ErrorActionPreference='Stop'; $part='{}'; $ownerName='{OWNER_FILE}'; $name='git-0123456789abcdef'; $ver='git version 2.55.0.windows.2'; $root='C:\\x'\n{lines}",
                d.path().display()
            );
            let out = std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", "Invoke-Expression $env:PS1"])
                .env("PS1", script)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(owner_key(d.path()).as_deref(), Some("git-0123456789abcdef"));
        }
    }
}
