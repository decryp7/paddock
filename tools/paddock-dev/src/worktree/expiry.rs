//! When a lock may be released (user decision 380, ER-21; the class seen twice: decision 235 on 2026-12-03 and again on 2026-12-11, when
//! 215 of 235 worktrees were locked, the dev disk 92% full and nothing but the landing step ever dropped a locked worktree).
//!
//! A worktree's lock says who it was made for; it never said whether that someone still exists. Now the lock note carries the owner's
//! session process by identity ([`super::note::Note::session`], rule 53: pid plus start time, never a bare pid), and [`life`] turns
//! the note into one of three answers:
//!
//! - [`Life::Alive`]: the session still runs, or the process table could not be read (not measured is never gone, ER-33);
//! - [`Life::Gone`]: the session's pid is free or now held by another process, proven by [`ProcessId::presence`];
//! - [`Life::Unknown`]: the note names no session (an old note, a free-text lock).
//!
//! **A gone session frees nothing by itself:** after a restart every session is gone while the work goes on. For both a gone and an
//! unnamed owner a waiting time of [`UNKNOWN_OWNER_MIN_AGE_SECS`] runs since the last sign of life (the lock was made, a commit or a
//! checkout, a file written at any depth; [`crate::safe_remove::rules::last_sign`]), and `worktree claim` renews the owner.
//!
//! `worktree clean` and `disk clean` release a lock only when [`Life::releasable`] AND the work is safe (HEAD on a remote, clean, no stash,
//! no process inside): the removal asks again ([`crate::safe_remove::remove_kind`]).

use super::git::{Repo, WorktreeInfo, key, worktrees};
use super::note::{Note, now_secs};
use paddock_ci_config::settings::PADDOCK_SESSION_PID;
use paddock_cli::CliError;
use paddock_proc::{Presence, ProcessId};

/// A lock whose owner is gone or unnamed is released only when nothing was used for this long: seven days (the age `list` already calls stale,
/// [`super::inventory::STALE_LOCK_SECS`]).
pub const UNKNOWN_OWNER_MIN_AGE_SECS: u64 = super::inventory::STALE_LOCK_SECS;

/// What is known of the owner of a locked worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Life {
    /// The owner's session runs (or could not be looked at).
    Alive,
    /// The owner's session is proven gone; `idle` is the seconds since the last sign of life (`None`: not known).
    Gone {
        /// Seconds since the last sign of life.
        idle: Option<u64>,
    },
    /// The note names no session; `age` is the seconds since the last sign of life (`None`: not known).
    Unknown {
        /// Seconds since the last sign of life.
        age: Option<u64>,
    },
}

impl Life {
    /// The lock may be released: the owner is gone or unknown, and nothing was used for [`UNKNOWN_OWNER_MIN_AGE_SECS`] (never when that
    /// is not known: ER-33).
    pub fn releasable(self) -> bool {
        match self {
            Life::Alive => false,
            Life::Gone { idle: age } | Life::Unknown { age } => age.is_some_and(|a| a >= UNKNOWN_OWNER_MIN_AGE_SECS),
        }
    }

    /// For the reason a lock is kept, or the reason it was released.
    pub fn describe(self) -> String {
        let (who, age) = match self {
            Life::Alive => return "its owner's session still runs".to_string(),
            Life::Gone { idle } => ("its owner's session is gone", idle),
            Life::Unknown { age } => ("its note names no session", age),
        };
        let wait = UNKNOWN_OWNER_MIN_AGE_SECS / 86_400;
        match age {
            Some(a) if a >= UNKNOWN_OWNER_MIN_AGE_SECS => format!("{who} and nothing was used for {} days", a / 86_400),
            Some(a) => format!("{who} and it was used {} days ago (released after {wait} days)", a / 86_400),
            None => format!("{who} and when it was last used is not known"),
        }
    }
}

/// The owner of a lock, from its note. `look` asks the process table about a session (the real one is [`ProcessId::presence`]; a test
/// hands its own). `idle` says how long ago the last sign of life was; it is asked only for a gone or unnamed owner.
pub fn life(note: Option<&Note>, idle: &dyn Fn() -> Option<u64>, look: &dyn Fn(ProcessId) -> Presence) -> Life {
    match note.and_then(|n| n.session) {
        Some(session) => match look(session) {
            Presence::Gone => Life::Gone { idle: idle() },
            Presence::Running | Presence::Unknown => Life::Alive,
        },
        None => Life::Unknown { age: idle() },
    }
}

/// The owner of a locked worktree as git lists it (`None` when it is not locked): its note and, for a gone or unnamed owner, the last
/// sign of life, over the real process table. The one reader the removal and the kept-folder cap use (ER-22); it walks the tree.
pub fn lock_life(w: &WorktreeInfo, now: u64) -> Option<Life> {
    lock_life_from(w, now, true)
}

/// [`lock_life`] without the walk: what a list of many worktrees reads. A file written lately is not seen, so a lock it calls released
/// is only a candidate, which the removal asks again.
pub fn lock_life_by_marks(w: &WorktreeInfo, now: u64) -> Option<Life> {
    lock_life_from(w, now, false)
}

fn lock_life_from(w: &WorktreeInfo, now: u64, walk: bool) -> Option<Life> {
    let reason = w.locked.as_deref()?;
    let note = Note::parse(reason);
    let idle = || {
        let made = note.as_ref().and_then(|n| n.created);
        // The cheap answer first: a lock made lately needs no walk.
        let since = now.saturating_sub(UNKNOWN_OWNER_MIN_AGE_SECS);
        if let Some(c) = made.filter(|c| *c > since) {
            return Some(now.saturating_sub(c));
        }
        if w.prunable {
            return made.map(|c| now.saturating_sub(c));
        }
        let dir = std::path::Path::new(&w.path);
        let used = if walk {
            crate::safe_remove::rules::last_sign(dir, since + 1)
        } else {
            crate::safe_remove::rules::last_mark(dir)
        }
        .ok()?;
        Some(now.saturating_sub(used.max(made.unwrap_or(0))))
    };
    Some(life(note.as_ref(), &idle, &ProcessId::presence))
}

/// Whether a worktree is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// Something is at its path.
    There,
    /// Nothing is there, and the folder that held it says so.
    Gone,
    /// It could not be told, and why.
    Unknown(String),
}

/// Whether something is at `dir`. A folder that cannot be looked at (a right that is missing) is not known to be gone, nor is one whose
/// parent folder is missing too, or is a drive root or a top-level folder: its disk may be away (`/Volumes/<disk>`, `D:`). What this
/// cannot see is a mount point that stays as an empty folder and holds worktrees directly.
pub fn place(dir: &std::path::Path) -> Place {
    match dir.try_exists() {
        Ok(true) => return Place::There,
        Ok(false) => {}
        Err(e) => return Place::Unknown(format!("it cannot be looked at ({e})")),
    }
    match dir.parent() {
        Some(parent) if parent.is_dir() && crate::safe_remove::check_root(parent, None).is_ok() => Place::Gone,
        _ => Place::Unknown("nothing is there, and its disk may be away".to_string()),
    }
}

/// Whether `e`, the answer for `path`, says that nothing is there. Windows says "not found" also for a path that goes through a file,
/// where the other systems say that it cannot be looked at.
pub fn says_absent(path: &std::path::Path, e: &std::io::Error) -> bool {
    let through_a_file = || {
        let there = path.ancestors().skip(1).find_map(|a| a.symlink_metadata().ok().map(|_| a));
        there.is_some_and(|a| !a.is_dir())
    };
    e.kind() == std::io::ErrorKind::NotFound && !through_a_file()
}

/// Whether the worktree at `dir` is known to be gone ([`place`]).
pub fn is_gone(dir: &std::path::Path) -> bool {
    place(dir) == Place::Gone
}

/// Why the worktree at `dir` must not lose its kept folders (a build folder serving it): `None` when it is gone, or when nobody holds it
/// (not locked, or its lock's owner is released) and no process works inside. A worktree that cannot be read counts as held (ER-33), as
/// does an unreadable process list.
pub fn held_reason(dir: &std::path::Path, processes: &crate::safe_remove::ProcessFolders) -> Option<String> {
    held_reason_in(dir, processes, false)
}

/// [`held_reason`] for a caller that holds the lane or slot lock itself (`lane_taken`), so the lock is not asked.
pub fn held_reason_in(dir: &std::path::Path, processes: &crate::safe_remove::ProcessFolders, lane_taken: bool) -> Option<String> {
    if is_gone(dir) {
        return None;
    }
    // A `merge ready-check` lane a run holds keeps everything, whatever its git lock says (user decision 368): the run builds in it.
    let lane = if lane_taken {
        Ok(crate::kept_folders::lanes::Hold::NotALane)
    } else {
        crate::kept_folders::lanes::hold(dir)
    };
    match lane {
        Ok(crate::kept_folders::lanes::Hold::Held) => return Some("a `merge ready-check` or `land` run holds this lane".to_string()),
        Err(why) => return Some(format!("whether a `merge ready-check` run holds this lane is not known ({why})")),
        Ok(_) => {}
    }
    let Ok(repo) = Repo::discover(dir) else {
        return Some("its worktree's repository cannot be read".to_string());
    };
    let Ok(list) = worktrees(&repo) else {
        return Some("its repository's worktrees cannot be listed".to_string());
    };
    let me = key(dir);
    let entry = list.iter().find(|w| key(std::path::Path::new(&w.path)) == me)?;
    if let Some(life) = lock_life(entry, now_secs()).filter(|l| !l.releasable()) {
        return Some(format!("the worktree is locked and {}", life.describe()));
    }
    match processes {
        Ok(folders) if super::procs::any_inside(folders, dir) => Some("a process works in the worktree".to_string()),
        Ok(_) => None,
        Err(why) => Some(format!("whether a process uses the worktree is not known ({why})")),
    }
}

/// The environment variable that names the session (`<pid>`), or turns the detection off (`none`).
pub const SESSION_ENV: &str = PADDOCK_SESSION_PID.name;

/// Which of the caller's ancestors is the agent's session: the nearest whose program is `claude` (its own name, or the script a
/// `node` runs). `chain` is the ancestors from the nearest, each with its command line. Pure, so its edges are tested.
pub fn pick_session(chain: &[(ProcessId, String)]) -> Option<ProcessId> {
    chain
        .iter()
        .find(|(_, line)| {
            line.split_whitespace().take(2).any(|word| {
                word.rsplit(['/', '\\'])
                    .next()
                    .is_some_and(|base| base == "claude" || base == "claude.exe")
            })
        })
        .map(|(id, _)| *id)
}

/// The session a new lock names: `--session-pid` (or [`SESSION_ENV`]) says which process, taken by identity now; `none` records no
/// session; with neither, the nearest `claude` ancestor of this process, if there is one. A named pid that no process holds is refused
/// (a typo would make the lock look abandoned).
pub fn resolve_session(arg: Option<u32>, env: &dyn Fn(&str) -> Option<String>) -> Result<Option<ProcessId>, CliError> {
    let named = match (arg, env(SESSION_ENV).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())) {
        (Some(pid), _) => Some(pid),
        (None, Some(v)) if v == "none" => return Ok(None),
        (None, Some(v)) => Some(
            v.parse::<u32>()
                .map_err(|_| CliError::usage(format!("{SESSION_ENV}=`{v}` is not a process id or `none`.")))?,
        ),
        (None, None) => None,
    };
    match named {
        Some(pid) => ProcessId::of(pid).map(Some).ok_or_else(|| {
            CliError::usage(format!("No process {pid} runs, so it cannot be the session of this worktree."))
                .with_hint("Pass the pid of the long-lived agent process (--session-pid), or leave it out.")
        }),
        None => Ok(detect_session()),
    }
}

/// The nearest `claude` ancestor of this process, by identity; `None` when there is none or the table cannot be read.
fn detect_session() -> Option<ProcessId> {
    let table = paddock_proc::snapshot();
    let me = std::process::id();
    let mut ancestors = Vec::new();
    let mut at = me;
    // A bounded walk: a parent chain is a few levels deep, and `parent_of` ends it at the first unsound link.
    for _ in 0..64 {
        let Some(parent) = paddock_proc::parent_of(&table, at) else { break };
        if let Some(id) = paddock_proc::identity(&table, parent) {
            ancestors.push(id);
        }
        at = parent;
    }
    if ancestors.is_empty() {
        return None;
    }
    let lines = paddock_proc::processes_with_command_lines();
    let chain: Vec<(ProcessId, String)> = ancestors
        .into_iter()
        .filter_map(|id| lines.iter().find(|(i, _)| *i == id).map(|(i, l)| (*i, l.clone())))
        .collect();
    pick_session(&chain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_proc::StartTime;

    fn id(pid: u32) -> ProcessId {
        ProcessId::new(pid, StartTime::from_micros(1_000_000))
    }

    fn note(session: Option<ProcessId>) -> Note {
        Note {
            role: "implementer".into(),
            task: "t".into(),
            branch: "b".into(),
            base: String::new(),
            created: Some(1),
            by: "coordinator".into(),
            session,
        }
    }

    /// A path below a file answers with an error that is not "not found", as a folder without the right to look into it does.
    #[test]
    fn a_worktree_that_cannot_be_looked_at_is_held_and_one_that_is_gone_is_not() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("file"), "x").unwrap();
        let (unknown, gone) = (d.path().join("file/w"), d.path().join("w"));
        assert!(!is_gone(&unknown) && is_gone(&gone));
        assert!(held_reason(&unknown, &Ok(Vec::new())).is_some());
        assert_eq!(held_reason(&gone, &Ok(Vec::new())), None);
    }

    /// The folder that held the worktree is there and may not be looked into: that it does not show the worktree says nothing.
    #[cfg(unix)]
    #[test]
    fn a_worktree_in_a_shut_folder_that_cannot_be_looked_at_is_held() {
        use std::os::unix::fs::PermissionsExt;
        if !paddock_testkit::denied::modes_bind() {
            paddock_testkit::not_measured!(paddock_testkit::denied::NOT_BOUND);
        }
        let d = tempfile::tempdir().unwrap();
        let shut = d.path().join("shut");
        std::fs::create_dir(&shut).unwrap();
        let mode = |m: u32| std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o000);
        let got = place(&shut.join("w"));
        mode(0o700);
        assert!(matches!(got, Place::Unknown(_)), "{got:?}");
        assert_eq!(place(&shut.join("w")), Place::Gone, "control: open again, it says so");
    }

    /// The answer Windows gives for a path through a file (CI run 11944), asked on every system.
    #[test]
    fn a_not_found_below_a_file_does_not_say_that_nothing_is_there() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("file"), "x").unwrap();
        let not_found = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert!(says_absent(&d.path().join("gone/below"), &not_found));
        assert!(!says_absent(&d.path().join("file/below"), &not_found));
        assert!(!says_absent(
            &d.path().join("gone"),
            &std::io::Error::from(std::io::ErrorKind::PermissionDenied)
        ));
    }

    /// The disk a path lies on can be away: then its worktree is not known to be gone, and what serves it stays. Only the folder that
    /// held it can say so, and not one that holds the mounted disks themselves.
    #[test]
    fn a_worktree_on_a_disk_that_is_not_there_is_not_known_to_be_gone() {
        let d = tempfile::tempdir().unwrap();
        let base = paddock_env::winpath::real(d.path()).unwrap();
        // `/Volumes/<disk>` on macOS, a drive's top folder on Windows, `/tmp/<name>` and the like on Linux.
        let top: std::path::PathBuf = base.components().take(if cfg!(windows) { 2 } else { 1 }).collect();
        let first = base.strip_prefix(&top).unwrap().components().next().unwrap();
        let disk = if cfg!(windows) { top } else { top.join(first) }.join("paddock-no-such-disk");
        assert!(!disk.exists());
        for away in [disk.clone(), disk.join("wt/w"), base.join("mount/wt/w")] {
            assert!(!is_gone(&away), "{}", away.display());
            assert!(held_reason(&away, &Ok(Vec::new())).is_some(), "{}", away.display());
        }
        assert!(is_gone(&base.join("w")), "control: the folder that held it is there");
    }

    #[test]
    fn a_session_proven_gone_is_gone_and_a_running_or_unreadable_one_is_alive() {
        let n = note(Some(id(7)));
        let week = UNKNOWN_OWNER_MIN_AGE_SECS;
        let old = || Some(week);
        assert_eq!(life(Some(&n), &old, &|_| Presence::Gone), Life::Gone { idle: Some(week) });
        assert_eq!(life(Some(&n), &old, &|_| Presence::Running), Life::Alive);
        // Not measured is never gone (ER-33).
        assert_eq!(life(Some(&n), &old, &|_| Presence::Unknown), Life::Alive);
        assert!(!Life::Alive.releasable());
    }

    #[test]
    fn the_session_is_asked_by_identity_not_by_pid() {
        let n = note(Some(id(7)));
        let asked = std::cell::Cell::new(None);
        life(Some(&n), &|| None, &|p| {
            asked.set(Some(p));
            Presence::Running
        });
        assert_eq!(asked.get(), Some(id(7)), "the look gets pid and start time together");
    }

    /// A gone session and a note without one start the same waiting time; with no known last use, nothing is ever released.
    #[test]
    fn a_gone_or_unnamed_owner_is_released_only_after_seven_days_without_a_sign_of_life() {
        let week = UNKNOWN_OWNER_MIN_AGE_SECS;
        for (n, look) in [(note(Some(id(7))), Presence::Gone), (note(None), Presence::Running)] {
            let at = |age: Option<u64>| life(Some(&n), &|| age, &|_| look);
            assert!(!at(Some(week - 1)).releasable(), "{n:?}");
            assert!(at(Some(week)).releasable(), "{n:?}");
            assert!(!at(None).releasable(), "{n:?}");
        }
        assert!(life(None, &|| Some(week), &|_| Presence::Running).describe().contains("no session"));
    }

    #[test]
    fn the_nearest_claude_ancestor_is_the_session() {
        let chain = vec![
            (id(10), "/bin/zsh -c ./dev worktree add".to_string()),
            (id(11), "node /Users/x/.local/bin/claude --resume".to_string()),
            (id(12), "/Applications/Terminal".to_string()),
            (id(13), "/usr/local/bin/claude".to_string()),
        ];
        assert_eq!(pick_session(&chain), Some(id(11)));
        assert_eq!(pick_session(&chain[..1]), None);
        assert_eq!(
            pick_session(&[(id(1), "/opt/claude-tools/run --claude".to_string())]),
            None,
            "a name that only contains claude is not it"
        );
    }

    #[test]
    fn a_named_session_is_taken_by_identity_and_a_missing_one_is_refused() {
        let none = |_: &str| None;
        let me = std::process::id();
        let got = resolve_session(Some(me), &none).unwrap().unwrap();
        assert_eq!(got.pid(), me);
        assert!(got.confirmed_running(), "the identity read now is this process's own");
        assert!(resolve_session(Some(u32::MAX - 1), &none).is_err(), "no process holds that pid");
        let env = |k: &str| (k == SESSION_ENV).then(|| "none".to_string());
        assert_eq!(
            resolve_session(None, &env).unwrap(),
            None,
            "`none` records no session and detects none"
        );
        let env = |k: &str| (k == SESSION_ENV).then(|| me.to_string());
        assert_eq!(resolve_session(None, &env).unwrap().unwrap().pid(), me);
        let env = |k: &str| (k == SESSION_ENV).then(|| "x".to_string());
        assert!(resolve_session(None, &env).is_err());
    }
}
