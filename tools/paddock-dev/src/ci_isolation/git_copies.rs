//! The clean-up of the private copies of Git that `.gitea/actions/git-private` makes on a Windows runner (ADR 0138;
//! nightly 11848). The action (cmd and bash) computes the key, makes the copy and writes its owner file; this module never computes a key and
//! only reads owner files. A folder without a valid owner file is never touched, and the owner file itself is never removed apart from
//! the whole copy.
//!
//! Owner file `paddock-git-owner` (the one declaration of the format; the writer is git-private.sh, and a Windows
//! test reads a file that it really wrote): line 1 `paddock-git-copy 1`, then `key=<folder name>` and more `key=value` lines.
//!
//! Two jobs: (1) a copy that is not this job's (`PADDOCK_GIT_PRIVATE`), last used more than `UNUSED_DAYS` ago and that can be renamed
//! (Windows refuses while a program runs in it) is removed, under the copy's lock, which the action holds while it takes a copy; an
//! unfinished or set-aside copy (`git-<16 hex>.part-*`, `.broken-*`, `.removing-*`), with or without an owner file, goes the same way once
//! everything in it is that old. (2) The entries of this job's copy's `tmp` whose newest time (the later of made and changed, for the
//! entry and all inside it) is older than `TMP_DAYS` are removed, the folder itself stays.
//!
//! The last use of a copy is the TEXT of its `used` file (else `made_utc` of its owner file), never a file time. A copy whose text is no time
//! goes by the rule for leftovers. The file system's times
//! are read once into [`Stamp`] values and judged by pure functions, so no test ages a file by hand (a Mac moves the creation time with
//! the changed one, Linux and Windows do not: runs 7904 and 8976, nightly 9727).

use super::{Ctx, R, Sinks};
use paddock_ci_config::settings::declared;
use paddock_env::{There, there};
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

/// The text of the file `name` of `copy`, or `None` when it has none.
fn text_of(copy: &Path, name: &str) -> Result<Option<String>, String> {
    match there(std::fs::read_to_string(copy.join(name))) {
        There::Yes(text) => Ok(Some(text)),
        There::No => Ok(None),
        There::NotKnown(e) => Err(format!("its {name} cannot be read: {e}")),
    }
}

/// The `key=` value of a valid owner file, or `None` (missing, other header, no key).
pub fn owner_key(copy: &Path) -> Result<Option<String>, String> {
    Ok(text_of(copy, OWNER_FILE)?.and_then(|text| key_in(&text)))
}

fn key_in(text: &str) -> Option<String> {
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

/// The file system's two times of one entry, as values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
}

impl Stamp {
    /// # Errors
    /// A time that the file system keeps can't be read.
    fn of(m: &std::fs::Metadata) -> std::io::Result<Stamp> {
        Ok(Stamp {
            modified: Some(m.modified()?),
            created: match m.created() {
                Ok(at) => Some(at),
                Err(e) if e.kind() == std::io::ErrorKind::Unsupported => None,
                Err(e) => return Err(e),
            },
        })
    }

    /// The later of the two: a copy and an unpacked archive keep an old changed time, and only the creation time says they are new.
    fn newest(self) -> Option<SystemTime> {
        [self.modified, self.created].into_iter().flatten().max()
    }
}

fn older_than(t: SystemTime, now: SystemTime, days: u64) -> bool {
    now.duration_since(t).is_ok_and(|d| d > Duration::from_secs(days * 86_400))
}

/// Whether everything is older than `days`: nothing looked at, or an entry with no time, keeps.
fn expired(stamps: &[Stamp], now: SystemTime, days: u64) -> bool {
    !stamps.is_empty() && stamps.iter().all(|s| s.newest().is_some_and(|t| older_than(t, now, days)))
}

pub(crate) fn is_link(m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.file_type().is_symlink()
}

/// The times of `p` and everything inside it; a link counts as itself and is not entered, and what goes away meanwhile counts for nothing.
/// `Err` (keep) when something cannot be read or there are more than `budget` entries.
fn stamps_below(p: &Path, budget: usize) -> Result<Vec<Stamp>, String> {
    let mut out = Vec::new();
    let mut todo = vec![p.to_path_buf()];
    while let Some(at) = todo.pop() {
        if out.len() >= budget {
            return Err(format!("it holds more than {budget} entries"));
        }
        let told = |e: std::io::Error| format!("{} cannot be read: {e}", at.display());
        let m = match there(std::fs::symlink_metadata(&at)) {
            There::Yes(m) => m,
            There::No => continue,
            There::NotKnown(e) => return Err(told(e)),
        };
        out.push(Stamp::of(&m).map_err(told)?);
        if m.is_dir() && !is_link(&m) {
            let listed = std::fs::read_dir(&at).and_then(|rd| rd.map(|e| Ok(e?.path())).collect::<std::io::Result<Vec<_>>>());
            match there(listed) {
                There::Yes(below) => todo.extend(below),
                There::No => {}
                There::NotKnown(e) => return Err(told(e)),
            }
        }
    }
    Ok(out)
}

/// The time of the last job that took a copy: the text of its `used` file, else the `made_utc` line of its owner file.
/// `None` when neither is there, or the one that counts holds no time.
fn last_use(used: Option<&str>, owner: Option<&str>) -> Option<SystemTime> {
    let made = || owner?.lines().find_map(|l| l.trim().strip_prefix("made_utc="));
    used.or_else(made)?.trim().parse::<jiff::Timestamp>().ok().map(SystemTime::from)
}

/// The `git-<16 hex>` a folder of the action's naming starts with, and what follows it.
fn split_name(name: &str) -> Option<(&str, &str)> {
    let (head, rest) = (name.get(..20)?, name.get(20..)?);
    let hex = head.strip_prefix("git-")?;
    hex.bytes().all(|b| b.is_ascii_hexdigit()).then_some((head, rest))
}

/// An unfinished, broken or half removed copy, known by its name alone.
fn is_leftover(name: &str) -> bool {
    split_name(name).is_some_and(|(_, rest)| [".part-", ".broken-", ".removing-"].iter().any(|m| rest.starts_with(m)))
}

/// The lock file of a folder: the one the action opens for that key.
fn lock_name(name: &str) -> String {
    format!("{}.lock", split_name(name).map_or(name, |(key, _)| key))
}

/// The action's lock (git-private.cmd keeps it open for writing, so this open without sharing fails while a job holds it, and a job waits
/// while it is held here); `None` while it is held. The script runs on Windows only, so other systems have nobody to share with. `Err`: whether a job holds it
/// is not known.
fn try_lock(path: &Path) -> Result<Option<std::fs::File>, String> {
    let mut o = std::fs::File::options();
    o.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(0);
    }
    /// `ERROR_SHARING_VIOLATION`: somebody has it open.
    const HELD: i32 = 32;
    match o.open(path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if cfg!(windows) && e.raw_os_error() == Some(HELD) => Ok(None),
        Err(e) => Err(format!(
            "whether a job uses it is not known, its lock {} cannot be opened: {e}",
            path.display()
        )),
    }
}

/// What a look at a copy that may go ends in.
#[derive(Debug, PartialEq, Eq)]
enum Claim<L> {
    /// Used not long ago.
    InUse,
    /// A job holds its lock.
    Held,
    /// Unused and locked: it may go while the lock is kept.
    Free(L),
    /// Whether it was used is not known, and why.
    NotKnown(String),
}

/// Looks, takes the lock without waiting, and looks again: a job may have taken the copy between the first look and the lock.
fn claim<L>(mut unused: impl FnMut() -> Result<bool, String>, lock: impl FnOnce() -> Result<Option<L>, String>) -> Claim<L> {
    match unused() {
        Ok(true) => {}
        Ok(false) => return Claim::InUse,
        Err(why) => return Claim::NotKnown(why),
    }
    let held = match lock() {
        Ok(Some(held)) => held,
        Ok(None) => return Claim::Held,
        Err(why) => return Claim::NotKnown(why),
    };
    match unused() {
        Ok(true) => Claim::Free(held),
        Ok(false) => Claim::InUse,
        Err(why) => Claim::NotKnown(why),
    }
}

/// Whether nothing used the folder `d` for `UNUSED_DAYS`.
fn unused(d: &Path, leftover: bool, now: SystemTime) -> Result<bool, String> {
    let used = text_of(d, "used")?;
    let owner = if leftover { None } else { text_of(d, OWNER_FILE)? };
    match last_use(used.as_deref(), owner.as_deref()) {
        Some(at) if !older_than(at, now, UNUSED_DAYS) => Ok(false),
        Some(_) if !leftover => Ok(true),
        // A leftover, or no time to go by: everything in it counts.
        _ => Ok(expired(&stamps_below(d, BUDGET)?, now, UNUSED_DAYS)),
    }
}

/// Cleans the copies and this job's `tmp`; every outcome of a look is one line.
pub fn sweep(ctx: &Ctx, io: &mut Sinks<'_>) -> R<()> {
    sweep_at(ctx, io, SystemTime::now());
    Ok(())
}

fn sweep_at(ctx: &Ctx, io: &mut Sinks<'_>, now: SystemTime) {
    let Some(root) = copies_root(ctx) else { return };
    let mine = ctx
        .get(declared::PADDOCK_GIT_PRIVATE.name)
        .map(|p| PathBuf::from(p.replace('\\', "/")));
    let home = ctx.get("USERPROFILE").or_else(|| ctx.get("HOME")).map(PathBuf::from);
    let listed = std::fs::read_dir(&root).and_then(|rd| rd.map(|e| Ok(e?.path())).collect::<std::io::Result<Vec<_>>>());
    let mut dirs = match there(listed) {
        There::Yes(found) => found,
        There::No => return,
        There::NotKnown(e) => {
            io.say(format!(
                "::warning::git-private: nothing in {} is cleaned: it cannot be listed ({e})",
                root.display()
            ));
            return;
        }
    };
    dirs.retain(|p| match there(p.metadata()) {
        There::Yes(m) => m.is_dir(),
        There::No => false,
        There::NotKnown(e) => {
            io.say(format!(
                "::warning::git-private: kept {}: it cannot be looked at ({e})",
                p.display()
            ));
            false
        }
    });
    dirs.sort();
    for d in dirs {
        let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let leftover = is_leftover(&name);
        let ours = if leftover { Ok(true) } else { owner_key(&d).map(|k| k.is_some()) };
        match ours {
            Ok(true) => {}
            Ok(false) => continue,
            Err(why) => {
                io.say(not_known(&d, &why));
                continue;
            }
        }
        let is_mine = mine.as_ref().is_some_and(|m| m == &d);
        if is_mine {
            sweep_tmp(&d, home.as_deref(), io, now);
            continue;
        }
        let _lock = match claim(|| unused(&d, leftover, now), || try_lock(&root.join(lock_name(&name)))) {
            Claim::InUse => continue,
            Claim::Held => {
                io.say(format!("git-private: kept {} (a job holds its lock)", d.display()));
                continue;
            }
            Claim::NotKnown(why) => {
                io.say(not_known(&d, &why));
                continue;
            }
            Claim::Free(lock) => lock,
        };
        if let Err(why) = crate::safe_remove::only_a_tests_own(&d) {
            io.say(format!("::warning::git-private: kept {why}"));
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
        match crate::safe_remove::remove_under(&root, &gone, home.as_deref()) {
            Ok(_) => io.say(format!(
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

/// The line for a copy or an entry that stays, because it cannot be told whether it may go.
fn not_known(copy: &Path, why: &str) -> String {
    format!(
        "::warning::git-private: kept {0}: {why}. Next: when no job runs on this machine, make it readable or delete {0}",
        copy.display()
    )
}

fn sweep_tmp(copy: &Path, home: Option<&Path>, io: &mut Sinks<'_>, now: SystemTime) {
    let tmp = copy.join("tmp");
    let listed = std::fs::read_dir(&tmp).and_then(|rd| rd.map(|e| Ok(e?.path())).collect::<std::io::Result<Vec<_>>>());
    let mut entries = match there(listed) {
        There::Yes(entries) => entries,
        There::No => return,
        There::NotKnown(e) => {
            io.say(format!(
                "::warning::git-private: nothing in {} is cleaned: it cannot be listed ({e})",
                tmp.display()
            ));
            return;
        }
    };
    entries.sort();
    for e in entries {
        match stamps_below(&e, BUDGET) {
            Ok(stamps) if expired(&stamps, now, TMP_DAYS) => {}
            Ok(_) => continue,
            Err(why) => {
                io.say(not_known(&e, &why));
                continue;
            }
        }
        // A link is removed as a link, never followed.
        match crate::safe_remove::remove_under(&tmp, &e, home) {
            Ok(_) => io.say(format!("git-private: removed {} (older than {TMP_DAYS} days)", e.display())),
            Err(err) => io.say(format!("git-private: kept {} ({err})", e.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_isolation::testkit::ctx;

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
        std::fs::write(c.join("used"), jiff::Timestamp::now().to_string()).unwrap();
        c
    }

    /// A copy whose last job was long ago.
    fn long_unused(c: &Path) {
        std::fs::write(c.join("used"), "2020-01-01T00:00:00.0000000Z").unwrap();
    }

    fn run(temp: &Path, mine: Option<&Path>) -> String {
        run_at(temp, mine, SystemTime::now())
    }

    fn run_at(temp: &Path, mine: Option<&Path>, now: SystemTime) -> String {
        let mine_s = mine.map(|m| m.display().to_string()).unwrap_or_default();
        let c = ctx(&[("RUNNER_TEMP", &temp.display().to_string()), ("PADDOCK_GIT_PRIVATE", &mine_s)]);
        let (mut o, mut e) = (Vec::new(), Vec::new());
        sweep_at(&c, &mut Sinks { out: &mut o, err: &mut e }, now);
        String::from_utf8(e).unwrap()
    }

    #[test]
    fn an_owner_file_is_read_by_its_header_and_key_only() {
        let d = tempfile::tempdir().unwrap();
        let (r, _) = runner(d.path());
        let c = copy(&r, "git-aaaa", true);
        let owner_key = |c: &Path| super::owner_key(c).unwrap();
        assert_eq!(owner_key(&c).as_deref(), Some("git-aaaa"));
        std::fs::write(c.join(OWNER_FILE), "paddock-git-copy 2\nkey=git-aaaa\n").unwrap();
        assert_eq!(owner_key(&c), None, "another version is not read");
        std::fs::write(c.join(OWNER_FILE), format!("{OWNER_HEADER}\ngit_version=x\n")).unwrap();
        assert_eq!(owner_key(&c), None, "no key");
        assert_eq!(owner_key(&copy(&r, "git-bbbb", false)), None, "no file");
    }

    /// A folder that cannot be listed, and a copy that cannot be looked at, stay and are named.
    #[cfg(unix)]
    #[test]
    fn what_the_sweep_cannot_look_at_is_named() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let link = r.join("paddock-git/git-loop");
        std::os::unix::fs::symlink(&link, &link).unwrap();
        let said = run(&temp, None);
        assert!(said.contains("git-loop: it cannot be looked at"), "{said}");
        std::fs::remove_file(&link).unwrap();
        let root = r.join("paddock-git");
        crate::safe_remove::delete_folder(&root).unwrap();
        std::os::unix::fs::symlink(&root, &root).unwrap();
        let said = run(&temp, None);
        assert!(said.contains("is cleaned: it cannot be listed"), "{said}");
    }

    #[test]
    fn a_copy_unused_for_days_is_removed_and_a_fresh_one_and_this_jobs_stay() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let stale = copy(&r, "git-1111", true);
        let fresh = copy(&r, "git-2222", true);
        let mine = copy(&r, "git-3333", true);
        for c in [&stale, &mine] {
            long_unused(c);
        }
        let said = run(&temp, Some(&mine));
        assert!(!stale.try_exists().unwrap(), "{said}");
        assert!(fresh.try_exists().unwrap() && mine.try_exists().unwrap());
        assert!(said.contains("removed the copy"), "{said}");
    }

    #[test]
    fn a_folder_without_our_owner_file_is_never_touched() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let other = copy(&r, "somebody-elses", false);
        long_unused(&other);
        run(&temp, None);
        assert!(other.try_exists().unwrap());
    }

    #[test]
    fn a_copy_that_cannot_be_renamed_is_kept() {
        // A refused rename stands in for Windows' refusal while a program runs inside: the name the sweep wants is taken by a folder with
        // something in it, which no system's rename replaces (Windows replaces a file, run 11867).
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let stale = copy(&r, "git-4444", true);
        long_unused(&stale);
        let taken = format!("{}.removing-{}", stale.display(), std::process::id());
        std::fs::create_dir(&taken).unwrap();
        std::fs::write(Path::new(&taken).join("f"), "x").unwrap();
        let said = run(&temp, None);
        assert!(stale.try_exists().unwrap(), "{said}");
        assert!(said.contains("cannot be renamed"), "{said}");
    }

    #[test]
    fn this_jobs_tmp_loses_its_old_entries_and_keeps_its_folder() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let mine = copy(&r, "git-5555", true);
        let t = mine.join("tmp");
        std::fs::create_dir_all(t.join("folder")).unwrap();
        std::fs::write(t.join("folder/f"), "x").unwrap();
        std::fs::write(t.join("file"), "x").unwrap();
        let said = run(&temp, Some(&mine));
        assert!(
            t.join("folder/f").try_exists().unwrap() && t.join("file").try_exists().unwrap(),
            "new entries stay: {said}"
        );
        let said = run_at(&temp, Some(&mine), SystemTime::now() + DAY * 8);
        assert!(
            !t.join("folder").try_exists().unwrap() && !t.join("file").try_exists().unwrap(),
            "{said}"
        );
        assert!(paddock_testkit::path::is_dir(&t) && paddock_testkit::path::is_file(mine.join(OWNER_FILE)));
    }

    fn at(days: u64) -> Option<SystemTime> {
        Some(SystemTime::UNIX_EPOCH + DAY * days as u32)
    }

    fn stamp(modified: u64, created: u64) -> Stamp {
        Stamp {
            modified: at(modified),
            created: at(created),
        }
    }

    #[test]
    fn the_time_of_an_entry_is_the_later_of_made_and_changed() {
        let none = Stamp {
            modified: None,
            created: None,
        };
        // (entry, its time): the first is a file copied or unpacked today, which keeps an old changed time.
        for (entry, want) in [(stamp(1, 90), at(90)), (stamp(90, 1), at(90)), (none, None)] {
            assert_eq!(entry.newest(), want, "{entry:?}");
        }
        let now = at(100).unwrap();
        for (entries, want) in [
            (vec![stamp(1, 1), stamp(2, 2)], true),
            (vec![stamp(1, 1), stamp(1, 99)], false),
            (vec![stamp(1, 1), stamp(99, 1)], false),
            (vec![stamp(1, 1), none], false),
            (vec![], false),
        ] {
            assert_eq!(expired(&entries, now, TMP_DAYS), want, "{entries:?}");
        }
    }

    #[test]
    fn the_times_read_are_the_file_systems_own_for_the_entry_and_all_inside_it() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("f"), "x").unwrap();
        let m = std::fs::metadata(d.path().join("f")).unwrap();
        let read = Stamp::of(&m).unwrap();
        assert_eq!((read.modified, read.created), (m.modified().ok(), m.created().ok()));
        assert_eq!(stamps_below(d.path(), 10).map(|s| s.len()), Ok(2));
        assert_eq!(stamps_below(d.path(), 1), Err("it holds more than 1 entries".into()));
        assert_eq!(stamps_below(&d.path().join("gone"), 10), Ok(vec![]));
        assert!(!expired(&[], SystemTime::now(), 0), "what is gone needs no removal");
    }

    #[test]
    fn the_last_use_comes_from_text() {
        let (used, owner) = ("2026-01-02T00:00:00.1234567Z\r\n", "x\nmade_utc=2025-01-02T00:00:00.0000000Z\n");
        let time = |t: &str| SystemTime::from(t.parse::<jiff::Timestamp>().unwrap());
        assert_eq!(last_use(Some(used), Some(owner)), Some(time("2026-01-02T00:00:00.1234567Z")));
        assert_eq!(last_use(None, Some(owner)), Some(time("2025-01-02T00:00:00Z")));
        assert_eq!(last_use(None, Some("x")), None);
        let damaged = last_use(Some("t"), Some(owner));
        assert_eq!(damaged, None, "the older day in the owner file does not stand in for it");
    }

    #[test]
    fn only_our_naming_is_a_leftover_and_it_has_its_keys_lock() {
        for (name, leftover) in [
            ("git-0123456789abcdef.part-7", true),
            ("git-0123456789abcdef.broken-20260101000000", true),
            ("git-0123456789abcdef.removing-7", true),
            ("git-0123456789abcdef.removing-7.going", true),
            ("git-0123456789abcdef.removing-7.2.going", true),
            ("git-0123456789abcdef", false),
            ("git-0123456789abcdef.old", false),
            ("git-0123456789abcdeg.part-7", false),
            ("git-backup.part-7", false),
        ] {
            assert_eq!(is_leftover(name), leftover, "{name}");
        }
        assert_eq!(lock_name("git-0123456789abcdef.part-7"), "git-0123456789abcdef.lock");
    }

    #[test]
    fn a_copy_taken_between_the_look_and_the_lock_is_kept() {
        let mut looks = [true, false].into_iter();
        assert_eq!(claim(|| Ok(looks.next().unwrap()), || Ok(Some(()))), Claim::InUse);
        assert_eq!(claim(|| Ok(true), || Ok(None::<()>)), Claim::Held);
        assert_eq!(
            claim(|| Ok(true), || Err::<Option<()>, _>("no right".into())),
            Claim::NotKnown("no right".into())
        );
        assert_eq!(claim(|| Ok(true), || Ok(Some(()))), Claim::Free(()));
        assert_eq!(
            claim::<()>(|| Ok(false), || panic!("no lock is taken for a copy in use")),
            Claim::InUse
        );
        let mut looks = [Ok(true), Err("it cannot be read".to_string())].into_iter();
        assert_eq!(
            claim(|| looks.next().unwrap(), || Ok(Some(()))),
            Claim::NotKnown("it cannot be read".into())
        );
        assert_eq!(
            claim::<()>(
                || Err("no".to_string()),
                || panic!("no lock is taken for a copy that may be in use")
            ),
            Claim::NotKnown("no".into())
        );
    }

    /// A file stands where the folder belongs.
    #[cfg(unix)]
    #[test]
    fn a_tmp_folder_that_cannot_be_listed_is_named() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let mine = copy(&r, "git-3333", true);
        let tmp = mine.join("tmp");
        crate::safe_remove::delete_folder(&tmp).unwrap();
        std::fs::write(&tmp, "").unwrap();
        let said = run(&temp, Some(&mine));
        assert!(
            said.contains(&format!("::warning::git-private: nothing in {} is cleaned", tmp.display())),
            "{said}"
        );
    }

    /// The files say when a copy was used last. One that can't be read keeps the copy, and a person hears it. A folder stands in its place,
    /// because no user can read that as a file, root neither.
    #[test]
    fn a_copy_whose_last_use_cannot_be_read_is_kept() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let c = copy(&r, "git-aaaa", true);
        long_unused(&c);
        let owner = format!("{OWNER_HEADER}\nkey=git-aaaa\nmade_utc=2020-01-01T00:00:00Z\n");
        std::fs::write(c.join(OWNER_FILE), owner).unwrap();
        for file in ["used", OWNER_FILE] {
            let (file_at, aside) = (c.join(file), c.join("aside"));
            std::fs::rename(&file_at, &aside).unwrap();
            std::fs::create_dir(&file_at).unwrap();
            let said = run(&temp, None);
            assert!(c.try_exists().unwrap(), "{said}");
            assert!(
                said.contains(&format!("its {file} cannot be read")) && said.contains("Next:"),
                "{said}"
            );
            std::fs::rename(&file_at, d.path().join(file)).unwrap();
            std::fs::rename(&aside, &file_at).unwrap();
        }
        let said = run(&temp, None);
        assert!(!c.try_exists().unwrap(), "control: {said}");
    }

    /// A copy whose `used` holds no time goes by itself, once everything in it is old enough.
    #[test]
    fn a_copy_with_damaged_text_goes_like_a_leftover() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let c = copy(&r, "git-aaaa", true);
        std::fs::write(c.join("used"), "2020-01-\0").unwrap();
        let said = run(&temp, None);
        assert!(c.try_exists().unwrap(), "a job may have cut the text just now: {said}");
        let said = run_at(&temp, None, SystemTime::now() + DAY * 3);
        assert!(!c.try_exists().unwrap(), "{said}");
    }

    /// A leftover and an entry of `tmp` that can't be looked into stay, and a person hears why.
    #[cfg(unix)]
    #[test]
    fn what_cannot_be_looked_into_stays_with_its_reason() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let left = copy(&r, "git-0123456789abcdef.part-42", false);
        let mine = copy(&r, "git-3333", true);
        let entry = mine.join("tmp/entry");
        std::fs::create_dir(&entry).unwrap();
        // The names in this one can be read, and nothing about them.
        let names = mine.join("tmp/names");
        std::fs::create_dir(&names).unwrap();
        std::fs::write(names.join("x"), "").unwrap();
        let _shut = [(left.join("tmp"), 0o000), (entry.clone(), 0o000), (names.clone(), 0o600)]
            .map(|(p, mode)| paddock_testkit::shut_folder(&p, mode));
        if std::fs::read_dir(&entry).is_ok() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file or folder", "run it as another user");
        }
        let said = run_at(&temp, Some(&mine), SystemTime::now() + DAY * 30);
        assert!(left.try_exists().unwrap() && entry.try_exists().unwrap(), "{said}");
        for kept in [&left, &entry, &names] {
            assert!(said.contains(&format!("kept {}: ", kept.display())), "{said}");
        }
        assert_eq!(said.matches("cannot be read").count(), 3, "{said}");
    }

    #[cfg(windows)]
    #[test]
    fn a_copy_whose_lock_a_job_holds_is_kept() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let stale = copy(&r, "git-8888", true);
        long_unused(&stale);
        let held = try_lock(&r.join("paddock-git/git-8888.lock")).unwrap().expect("free");
        let said = run(&temp, None);
        assert!(stale.try_exists().unwrap() && said.contains("holds its lock"), "{said}");
        drop(held);
        let said = run(&temp, None);
        assert!(!stale.try_exists().unwrap(), "{said}");
    }

    #[test]
    fn the_last_use_is_the_text_of_the_used_file() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let stale = copy(&r, "git-7777", true);
        std::fs::write(stale.join("used"), "2020-01-01T00:00:00.0000000Z").unwrap();
        let said = run(&temp, None);
        assert!(!stale.try_exists().unwrap(), "{said}");
    }

    #[test]
    fn an_unfinished_copy_without_an_owner_file_is_removed_after_the_same_days() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let left = [".part-42", ".broken-20260101000000", ".removing-7"].map(|end| copy(&r, &format!("git-0123456789abcdef{end}"), false));
        let other = copy(&r, "git-backup.part-1", false);
        for c in left.iter().chain([&other]) {
            std::fs::remove_file(c.join("used")).unwrap();
        }
        let said = run(&temp, None);
        assert!(left.iter().all(|c| c.try_exists().unwrap()), "a copy being made stays: {said}");
        let said = run_at(&temp, None, SystemTime::now() + DAY * 3);
        assert!(left.iter().all(|c| !c.try_exists().unwrap()), "{said}");
        assert!(other.try_exists().unwrap(), "not our naming: {said}");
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
        long_unused(&stale);
        let c = ctx(&[("RUNNER_TEMP", &temp.display().to_string()), ("RUNNER_OS", "Windows")]);
        let (code, _, err) = crate::ci_isolation::testkit::go(&c, &["tmpdir", "sweep"]);
        assert_eq!(code, 0, "{err}");
        assert!(!stale.try_exists().unwrap(), "{err}");
    }

    /// The folder of the action `git-private`.
    const ACTION: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.gitea/actions/git-private");

    #[test]
    fn the_owner_file_is_written_before_the_copy_and_the_usertemp_line_goes() {
        let text = std::fs::read_to_string(Path::new(ACTION).join("git-private.sh")).unwrap();
        let at = |needle: &str| text.find(needle).unwrap_or_else(|| panic!("{needle} is missing"));
        assert!(
            at("> \"$part/$owner_name\"") < at("robocopy.exe\""),
            "a copy that is cut off must already be known as ours"
        );
        assert!(text.contains(&format!("'{OWNER_HEADER}' \"key=$GP_NAME\"")) && text.contains(&format!("owner_name='{OWNER_FILE}'")));
        assert!(at("sed /usertemp/d") < at("exit 10"), "before the copy is checked");
    }

    /// Nightly 11848 and its fix, on the real Git bash: a bash of job A runs with TMP on A's folder, the folder goes when A ends, and the
    /// next bash of the same Git starts. A small Git and the copy that the action makes of it stand for the Git of the jobs, each with a mount
    /// table of its own, so nothing else on the machine is touched: with the installed `usertemp` line the next bash warns (the fault, the
    /// control), with the action's copy it is quiet and its /tmp is the folder inside the copy.
    #[cfg(windows)]
    #[test]
    fn a_bash_of_a_copy_keeps_its_tmp_when_the_first_bashs_temp_folder_goes() {
        let d = tempfile::tempdir().unwrap();
        let small = d.path().join("small");
        small_git(&installed_git(), &small);
        let (faulty, _) = lost_tmp(d.path(), &small, true, || ());
        println!("with the usertemp line: {faulty:?}");
        assert!(
            faulty.0.contains("could not find /tmp"),
            "the control did not show the fault: {faulty:?}"
        );
        let copy = Start::of(d.path(), &small).run().copy();
        let (fixed, _) = lost_tmp(d.path(), &copy, false, || ());
        println!("the action's copy: {fixed:?}");
        assert!(!fixed.0.contains("could not find /tmp"), "{fixed:?}");
        assert!(fixed.1.ends_with("\\tmp") && fixed.1.contains("paddock-git"), "{fixed:?}");
    }

    /// The Git these tests run under.
    #[cfg(windows)]
    fn installed_git() -> PathBuf {
        // <root>/mingw64/libexec/git-core
        let exec = crate::git_env::git().arg("--exec-path").output().unwrap();
        let exec = PathBuf::from(String::from_utf8_lossy(&exec.stdout).trim());
        exec.ancestors().nth(3).expect("the Git root above --exec-path").to_path_buf()
    }

    /// The two lines of an installed Git's etc\fstab (read on the runner, run 11853).
    #[cfg(windows)]
    const FSTAB: &str = "none / cygdrive binary,posix=0,noacl,user 0 0\nnone /tmp usertemp binary,posix=0,noacl 0 0\n";

    /// The programs that git-private.sh starts, and bash.
    #[cfg(windows)]
    const PROGRAMS: [&str; 12] = [
        "bash.exe",
        "cygpath.exe",
        "date.exe",
        "df.exe",
        "grep.exe",
        "mkdir.exe",
        "mv.exe",
        "rm.exe",
        "sed.exe",
        "sha256sum.exe",
        "sleep.exe",
        "stat.exe",
    ];

    /// A small Git that the action takes for an installed one: bash and the programs of its script, `cmd\git.exe` with the program it starts,
    /// their DLLs and the installed fstab.
    #[cfg(windows)]
    fn small_git(installed: &Path, at: &Path) {
        for (folder, programs) in [
            ("usr\\bin", &PROGRAMS[..]),
            ("mingw64\\bin", &["git.exe"][..]),
            ("cmd", &["git.exe"][..]),
        ] {
            std::fs::create_dir_all(at.join(folder)).unwrap();
            for e in std::fs::read_dir(installed.join(folder)).unwrap() {
                let e = e.unwrap();
                let name = e.file_name().to_string_lossy().to_lowercase();
                if name.ends_with(".dll") || programs.contains(&name.as_str()) {
                    std::fs::copy(e.path(), at.join(folder).join(&name)).unwrap();
                }
            }
        }
        std::fs::create_dir_all(at.join("etc")).unwrap();
        std::fs::write(at.join("etc\\fstab"), FSTAB).unwrap();
    }

    /// A holder bash (job A) of the Git at `git` with TMP on a folder, that folder removed, then a second bash (job B): B's stderr and its
    /// `/tmp`, and what `meanwhile` gave while the table was in that state. `usertemp`: whether the first bash's `/tmp` must be that folder.
    #[cfg(windows)]
    fn lost_tmp<T>(d: &Path, git: &Path, usertemp: bool, meanwhile: impl FnOnce() -> T) -> ((String, String), T) {
        use std::io::{BufRead, Write};
        use std::process::Stdio;

        let short = d.join("job-a-tmp");
        std::fs::create_dir(&short).unwrap();
        let bash = |tmp: &Path, script: &str| {
            let mut c = paddock_proc::command(git.join("usr\\bin\\bash.exe"));
            c.args(["-c", script])
                .current_dir(d)
                .env("TMP", tmp)
                .env("TEMP", tmp)
                .env_remove("TMPDIR");
            c
        };
        // `read` waits in bash itself (no child process); closing its input, a panic included, ends it.
        let mut holder = bash(&short, "/usr/bin/cygpath -w /tmp; read line")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut seen = String::new();
        std::io::BufReader::new(holder.stdout.take().unwrap()).read_line(&mut seen).unwrap();
        let alive = holder.try_wait().unwrap().is_none();
        println!("holder alive: {alive}, its /tmp: {}", seen.trim());
        assert!(alive, "the holder is not alive");
        assert_eq!(
            seen.trim().ends_with("job-a-tmp"),
            usertemp,
            "the holder's table is not the expected one: {seen}"
        );
        crate::safe_remove::remove_under(d, &short, None).unwrap();
        let other = d.join("job-b-tmp");
        std::fs::create_dir_all(&other).unwrap();
        let out = bash(&other, "/usr/bin/cygpath -w /tmp").output().unwrap();
        let got = meanwhile();
        holder.stdin.take().unwrap().write_all(b"\n").unwrap();
        holder.wait().unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
        ((text(&out.stderr), text(&out.stdout)), got)
    }

    /// One job's start: the action's step as the runner runs it.
    #[cfg(windows)]
    struct Start<'a> {
        d: &'a Path,
        /// First on PATH; `None`: no Git on PATH.
        git: Option<&'a Path>,
        /// The runner's folder below `d`.
        runner: &'a str,
        scope: &'a str,
        action: PathBuf,
    }

    /// What it said, and what it gave the later steps.
    #[cfg(windows)]
    #[derive(Debug)]
    struct Started {
        ok: bool,
        said: String,
        env: String,
        path: String,
    }

    #[cfg(windows)]
    impl Started {
        /// The private copy that the later steps use.
        fn copy(&self) -> PathBuf {
            let folder = self.env.lines().find_map(|l| l.strip_prefix("PADDOCK_GIT_PRIVATE="));
            let folder = PathBuf::from(folder.unwrap_or_else(|| panic!("no private copy: {self:?}")));
            assert_eq!(self.path.trim(), folder.join("bin").display().to_string(), "{self:?}");
            assert!(self.ok, "{self:?}");
            folder
        }

        /// It went on with the Git at `git`, with one warning that holds `why`.
        fn went_on_with(&self, git: &Path, why: &str) {
            assert!(self.ok && self.env.is_empty(), "{self:?}");
            assert_eq!(self.path.trim(), git.join("bin").display().to_string(), "{self:?}");
            assert_eq!(self.said.matches("::warning::").count(), 1, "{self:?}");
            assert!(self.said.contains(why), "{why}: {self:?}");
        }
    }

    #[cfg(windows)]
    impl<'a> Start<'a> {
        fn of(d: &'a Path, git: &'a Path) -> Self {
            Start {
                d,
                git: Some(git),
                runner: "läufer eins",
                scope: "kept",
                action: PathBuf::from(ACTION),
            }
        }

        fn temp(&self) -> PathBuf {
            self.d.join(self.runner).join("work\\0123456789abcdef\\tmp")
        }

        /// The folder of the copies.
        fn copies(&self) -> PathBuf {
            self.d.join(self.runner).join("paddock-git")
        }

        /// The action with one text of one of its files changed.
        fn changed(mut self, file: &str, from: &str, to: &str) -> Self {
            let at = tempfile::tempdir_in(self.d).unwrap().keep();
            for name in ["git-private.cmd", "git-private.sh"] {
                let text = std::fs::read_to_string(self.action.join(name)).unwrap();
                assert!(name != file || text.contains(from), "{from} is not in {name}");
                let text = if name == file { text.replace(from, to) } else { text };
                std::fs::write(at.join(name), text).unwrap();
            }
            self.action = at;
            self
        }

        fn run(&self) -> Started {
            std::fs::create_dir_all(self.temp()).unwrap();
            let files = tempfile::tempdir_in(self.d).unwrap();
            let (path, env) = (files.path().join("path"), files.path().join("env"));
            // The runner writes the step's line into a file and calls it.
            let step = files.path().join("step.cmd");
            std::fs::write(
                &step,
                format!("@echo off\r\ncall \"{}/git-private.cmd\"\r\n", self.action.display()),
            )
            .unwrap();
            let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
            let first = self.git.map(|g| g.join("cmd"));
            let out = paddock_proc::command(system.join("cmd.exe"))
                .args(["/D", "/E:ON", "/V:OFF", "/C"])
                .arg(&step)
                .env("PATH", std::env::join_paths(first.into_iter().chain([system])).unwrap())
                .env("PADDOCK_GIT_SCOPE", self.scope)
                .env("RUNNER_TEMP", self.temp())
                .env("GITHUB_PATH", &path)
                .env("GITHUB_ENV", &env)
                .output()
                .unwrap();
            let read = |f: PathBuf| match there(std::fs::read_to_string(f)) {
                There::Yes(text) => text,
                There::No => String::new(),
                There::NotKnown(e) => panic!("{e}"),
            };
            let started = Started {
                ok: out.status.success(),
                said: format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
                env: read(env),
                path: read(path),
            };
            println!("{started:?}");
            started
        }

        /// The names in the folder of the copies that are folders.
        fn folders(&self) -> Vec<String> {
            let listed = std::fs::read_dir(self.copies()).unwrap().map(Result::unwrap);
            let folders = listed.filter(|e| paddock_testkit::path::is_dir(e.path()));
            folders.map(|e| e.file_name().to_string_lossy().into_owned()).collect()
        }
    }

    /// The action as a job runs it, on a small Git first on PATH, whose folder has the signs that cmd reads, and in a runner folder with a space
    /// and an umlaut: a copy is made, the next job
    /// finds it, a copy found whose bash no longer keeps its own `/tmp` is one warning and the job goes on with the installed Git (the control runs
    /// the script without that check and takes the broken copy), and a new copy that fails its check leaves nothing behind.
    #[cfg(windows)]
    #[test]
    fn the_action_makes_a_copy_finds_it_and_refuses_one_that_fails_its_check() {
        let d = tempfile::tempdir().unwrap();
        let small = d.path().join("small (x86) & two");
        small_git(&installed_git(), &small);
        let kept = Start::of(d.path(), &small);
        let made = kept.run();
        assert!(made.said.contains("git-private: made "), "{made:?}");
        let copy = made.copy();
        assert!(copy.starts_with(kept.copies()), "{copy:?}");
        let owner = std::fs::read_to_string(copy.join(OWNER_FILE)).unwrap();
        assert_eq!(
            owner_key(&copy).unwrap().as_deref(),
            copy.file_name().and_then(|n| n.to_str()),
            "{owner}"
        );
        assert!(
            split_name(&owner_key(&copy).unwrap().unwrap()).is_some_and(|(_, rest)| rest.is_empty()),
            "{owner}"
        );
        assert!(owner.contains(&format!("installed={}\n", small.display())), "{owner}");
        assert!(last_use(None, Some(&owner)).is_some(), "{owner}");
        assert!(last_use(std::fs::read_to_string(copy.join("used")).ok().as_deref(), None).is_some());
        assert!(!std::fs::read_to_string(copy.join("etc\\fstab")).unwrap().contains("usertemp"));
        assert_eq!(kept.folders().len(), 1, "no unfinished copy stays");
        long_unused(&copy);
        let found = kept.run();
        assert!(found.said.contains("git-private: found "), "{found:?}");
        assert_eq!(found.copy(), copy);
        assert!(
            !std::fs::read_to_string(copy.join("used")).unwrap().starts_with("2020"),
            "the day of this job"
        );

        // Broken after it was made: the usertemp line is back, so its bash's /tmp is the job's TMP again.
        std::fs::write(copy.join("etc\\fstab"), FSTAB).unwrap();
        kept.run().went_on_with(&small, "did not pass its check");
        let without = Start::of(d.path(), &small).changed("git-private.sh", "passes \"$GP_DST\" || exit 30", ":");
        assert_eq!(
            without.run().copy(),
            copy,
            "the control: without the check the broken copy is taken"
        );

        // Without its owner file it is set aside, and a new one is made.
        std::fs::remove_file(copy.join(OWNER_FILE)).unwrap();
        let again = kept.run();
        assert!(again.said.contains("git-private: made "), "{again:?}");
        assert_eq!(again.copy(), copy);
        assert_eq!(kept.folders().iter().filter(|n| is_leftover(n)).count(), 1, "{:?}", kept.folders());

        // A new copy that cannot pass (its /tmp is mounted elsewhere) is removed again.
        std::fs::write(small.join("etc\\fstab"), "C:/Windows /tmp ntfs binary,posix=0,noacl 0 0\n").unwrap();
        let second = Start {
            runner: "second",
            ..Start::of(d.path(), &small)
        };
        second.run().went_on_with(&small, "did not pass its check");
        assert!(second.folders().is_empty(), "a failed copy is left behind: {:?}", second.folders());
    }

    /// The first bash of a job is the installed one, and its `/tmp` may be gone already: that is the fault the copy is made against.
    #[cfg(windows)]
    #[test]
    fn the_action_makes_a_copy_while_the_installed_git_has_lost_its_tmp() {
        let d = tempfile::tempdir().unwrap();
        let small = d.path().join("small");
        small_git(&installed_git(), &small);
        let own = Start {
            scope: "job",
            ..Start::of(d.path(), &small)
        };
        let (faulty, started) = lost_tmp(d.path(), &small, true, || own.run());
        assert!(faulty.0.contains("could not find /tmp"), "the fault was not there: {faulty:?}");
        assert!(started.said.contains("git-private: made "), "{started:?}");
        assert!(
            started.copy().starts_with(own.temp()),
            "a job of its own keeps its copy in its own folder"
        );
    }

    /// What keeps a job from a copy is one warning, and nothing stays behind.
    #[cfg(windows)]
    #[test]
    fn the_action_goes_on_with_the_installed_git_when_it_can_make_no_copy() {
        let d = tempfile::tempdir().unwrap();
        let small = d.path().join("small");
        small_git(&installed_git(), &small);
        let start = || Start::of(d.path(), &small);

        let full = start().changed("git-private.sh", "needs_mb=1024", "needs_mb=2000000000");
        full.run().went_on_with(&small, "MB free, a copy needs");
        assert!(full.folders().is_empty());
        let failed = start().changed("git-private.sh", "/E /MT:16", "/no-such-option");
        failed.run().went_on_with(&small, "robocopy failed with code 16");
        assert!(failed.folders().is_empty(), "{:?}", failed.folders());

        let unwritten = start().changed("git-private.sh", "> \"$part/etc/fstab\"", "> \"$part/no-folder/fstab\"");
        unwritten.run().went_on_with(&small, "the fstab of the copy could not be written");
        assert!(unwritten.folders().is_empty(), "{:?}", unwritten.folders());

        // Another job makes the folder of the copies in the same moment: this job's own `mkdir` fails, and it goes on.
        let second = start().changed(
            "git-private.cmd",
            "mkdir \"%GP_PARENT%\"",
            "mkdir \"%GP_PARENT%\" & mkdir \"%GP_PARENT%\"",
        );
        let second = Start {
            runner: "first of two",
            ..second
        };
        second.run().copy();

        // The clean-up holds the lock: no step runs meanwhile, and the job waits only its time.
        let copy = start().run().copy();
        // A good copy that cannot be handed on is not called broken, nor the installed Git when it cannot be.
        let handed = |file: &str| {
            start()
                .changed("git-private.sh", &format!("$(cygpath -u \"${file}\")"), "/no/such/file")
                .run()
        };
        handed("GITHUB_ENV").went_on_with(&small, "ended with code 1");
        let said = handed("GITHUB_PATH");
        assert!(!said.ok && said.said.contains("could not be put on the job's PATH"), "{said:?}");
        assert!(!said.said.contains("does not run"), "{said:?}");
        let lock = copy.with_extension("lock");
        long_unused(&copy);
        let held = try_lock(&lock).unwrap().expect("free after a job's start");
        // The job that holds it makes a copy under a name that this job gets too: %RANDOM% is the clock in whole seconds.
        let others = copy.with_extension("part-12345");
        std::fs::create_dir(&others).unwrap();
        let waits =
            start()
                .changed("git-private.cmd", "%TRY% lss 300", "%TRY% lss 2")
                .changed("git-private.cmd", "%RANDOM%%RANDOM%", "12345");
        waits.run().went_on_with(&small, "could not be opened in 5 minutes");
        assert!(others.try_exists().unwrap(), "the copy of the job that holds the lock is gone");
        crate::safe_remove::delete_folder(&others).unwrap();
        assert!(
            std::fs::read_to_string(copy.join("used")).unwrap().starts_with("2020"),
            "nobody took the copy"
        );
        drop(held);
        assert_eq!(waits.run().copy(), copy);
    }

    /// No Git at all is red, with the next step.
    #[cfg(windows)]
    #[test]
    fn the_action_is_red_without_an_installed_git() {
        let d = tempfile::tempdir().unwrap();
        let none = Start {
            git: None,
            ..Start::of(d.path(), d.path())
        };
        let said = none
            .changed("git-private.cmd", "SOFTWARE\\GitForWindows", "SOFTWARE\\NoSuchGit")
            .run();
        assert!(!said.ok && said.path.is_empty(), "{said:?}");
        assert!(
            said.said.contains("::error::") && said.said.contains("Next step: install Git"),
            "{said:?}"
        );
    }

    /// A copy of ours that stands first on PATH (a step before this one put it there) is not the installed Git.
    #[cfg(windows)]
    #[test]
    fn the_action_never_copies_a_copy() {
        let d = tempfile::tempdir().unwrap();
        let small = d.path().join("small");
        small_git(&installed_git(), &small);
        let copy = Start::of(d.path(), &small).run().copy();
        let second = Start::of(d.path(), &copy).changed("git-private.cmd", "SOFTWARE\\GitForWindows", "SOFTWARE\\NoSuchGit");
        let said = second.run();
        assert!(!said.ok && said.said.contains("Git for Windows is not installed"), "{said:?}");
    }

    /// Each step names its own Git's files by `/`, so it first asks whether its bash is the one of the Git it was told.
    #[cfg(windows)]
    #[test]
    fn a_step_in_the_bash_of_another_git_does_nothing() {
        let d = tempfile::tempdir().unwrap();
        let (small, other, parent) = (d.path().join("small"), d.path().join("other"), d.path().join("copies"));
        small_git(&installed_git(), &small);
        std::fs::create_dir(&other).unwrap();
        std::fs::create_dir(&parent).unwrap();
        let part = parent.join("git-0123456789abcdef.part-1");
        let step = |name: &str| {
            let out = paddock_proc::command(small.join("usr\\bin\\bash.exe"))
                .arg(PathBuf::from(ACTION).join("git-private.sh"))
                .arg(name)
                .env("GP_ROOT", &other)
                .env("GP_PARENT", &parent)
                .env("GP_NAME", "git-0123456789abcdef")
                .env("GP_DST", parent.join("git-0123456789abcdef"))
                .env("GP_PART", &part)
                .env("GITHUB_PATH", d.path().join("path"))
                .output()
                .unwrap();
            println!("{name}: {out:?}");
            (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
        };
        assert_eq!(step("key"), (Some(1), String::new()));
        let (code, said) = step("make");
        assert!(code == Some(20) && said.contains("is not the one of the installed Git"), "{said}");
        assert!(!part.try_exists().unwrap());
        std::fs::create_dir(&part).unwrap();
        let (code, said) = step("check");
        assert!(code == Some(30) && said.contains("does not run from the copy"), "{said}");
    }

    /// A folder stands in the lock's place: nobody can open that for writing, and it says nothing about a job.
    #[test]
    fn a_copy_whose_lock_cannot_be_opened_stays_with_the_reason() {
        let d = tempfile::tempdir().unwrap();
        let (r, temp) = runner(d.path());
        let stale = copy(&r, "git-9999", true);
        long_unused(&stale);
        let lock = r.join("paddock-git").join(lock_name("git-9999"));
        std::fs::create_dir(&lock).unwrap();
        let said = run(&temp, None);
        assert!(
            stale.try_exists().unwrap() && said.contains("whether a job uses it is not known"),
            "{said}"
        );
        crate::safe_remove::delete_folder(&lock).unwrap();
        let said = run(&temp, None);
        assert!(!stale.try_exists().unwrap(), "{said}");
    }
}
