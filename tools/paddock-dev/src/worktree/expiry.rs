//! When a lock may be released (user decision 380, ER-21; the class seen twice: decision 235 on 2026-12-03 and again on 2026-12-11, when
//! 215 of 235 worktrees were locked, the dev disk 92% full and nothing but the landing step ever dropped a locked worktree).
//!
//! A worktree's lock says who it was made for; it never said whether that someone still exists. Now the lock note carries the owner's
//! session process by identity ([`super::note::Note::session`], rule 53: pid plus start time, never a bare pid), and [`life`] turns
//! the note into one of three answers:
//!
//! - [`Life::Alive`]: the session still runs, or the process table could not be read (not measured is never gone, ER-33);
//! - [`Life::Gone`]: the session's pid is free or now held by another process, proven by [`ProcessId::presence`];
//! - [`Life::Unknown`]: the note names no session (an old note, a free-text lock). Releasable only when the lock is older than
//!   [`UNKNOWN_OWNER_MIN_AGE_SECS`].
//!
//! `worktree clean` releases a lock only when [`Life::releasable`] AND the work is safe (HEAD on a remote, clean, no stash,
//! no process inside): the same checks every unlocked removal already makes ([`super::inventory::keep_reason`]).

use super::git::{Folder, Repo, WorktreeInfo, git_at, key, worktrees};
use super::note::{Note, now_secs};
use paddock_ci_config::settings::PADDOCK_SESSION_PID;
use paddock_cli::CliError;
use paddock_proc::{Presence, ProcessId};

/// A lock whose note names no session is released only when it is older than this: seven days (the age `list` already calls stale,
/// [`super::inventory::STALE_LOCK_SECS`]).
pub const UNKNOWN_OWNER_MIN_AGE_SECS: u64 = super::inventory::STALE_LOCK_SECS;

/// What is known of the owner of a locked worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Life {
    /// The owner's session runs (or could not be looked at).
    Alive,
    /// The owner's session is proven gone.
    Gone,
    /// The note names no session; `age` is the lock's age in seconds (`None`: not known either).
    Unknown {
        /// Seconds since the lock was made, or since its commit when the note has no time.
        age: Option<u64>,
    },
}

impl Life {
    /// The lock may be released: the owner is proven gone, or unknown for longer than [`UNKNOWN_OWNER_MIN_AGE_SECS`] (never when the
    /// age is not known: ER-33).
    pub fn releasable(self) -> bool {
        match self {
            Life::Alive => false,
            Life::Gone => true,
            Life::Unknown { age } => age.is_some_and(|a| a >= UNKNOWN_OWNER_MIN_AGE_SECS),
        }
    }

    /// For the reason a lock is kept, or the reason it was released.
    pub fn describe(self) -> String {
        match self {
            Life::Alive => "its owner's session still runs".to_string(),
            Life::Gone => "its owner's session is gone".to_string(),
            Life::Unknown { age: Some(a) } if a >= UNKNOWN_OWNER_MIN_AGE_SECS => {
                format!("its note names no session and the lock is {} days old", a / 86_400)
            }
            Life::Unknown { age: Some(a) } => format!(
                "its note names no session and the lock is {} days old (released after {})",
                a / 86_400,
                UNKNOWN_OWNER_MIN_AGE_SECS / 86_400
            ),
            Life::Unknown { age: None } => "its note names no session and its age is not known".to_string(),
        }
    }
}

/// The owner of a lock, from its note. `look` asks the process table about a session (the real one is [`ProcessId::presence`]; a test
/// hands its own). `lock_age` is the age of the note's `created`, `head_age` the age of HEAD's commit, used when the note has no time.
pub fn life(note: Option<&Note>, lock_age: Option<u64>, head_age: Option<u64>, look: &dyn Fn(ProcessId) -> Presence) -> Life {
    match note.and_then(|n| n.session) {
        Some(session) => match look(session) {
            Presence::Gone => Life::Gone,
            Presence::Running | Presence::Unknown => Life::Alive,
        },
        None => Life::Unknown {
            age: lock_age.or(head_age),
        },
    }
}

/// The owner of a locked worktree as git lists it (`None` when it is not locked): its note, the age of the lock and, when the note has no
/// time (an old free-text lock), the age of HEAD's commit, over the real process table. The one reader `clean`, `list` and the kept-folder
/// cap use (ER-22).
pub fn lock_life(w: &WorktreeInfo, now: u64) -> Option<Life> {
    let reason = w.locked.as_deref()?;
    let note = Note::parse(reason);
    let lock_age = note.as_ref().and_then(|n| n.created).map(|c| now.saturating_sub(c));
    let head_age = if lock_age.is_none() && w.folder == Folder::There {
        git_at(std::path::Path::new(&w.path))
            .text(&["log", "-1", "--format=%ct", "HEAD"])
            // conformance: dropped-error — without an age the lock holds, and `Life::describe` says that its age is not known
            .ok()
            .and_then(|t| t.trim().parse::<u64>().ok())
            .map(|c| now.saturating_sub(c))
    } else {
        None
    };
    Some(life_now(note.as_ref(), lock_age, head_age))
}

/// Why nothing that belongs to the worktree at `dir` may go: a lock that still holds, an agent's claim, or a process in it (`open`: the
/// paths the processes have open). `None` when it is gone or nobody holds it. What cannot be read is a reason (ER-33). A `land` or
/// `merge ready-check` run holds a worktree through its lane ([`crate::kept_folders::lanes::hold`]), which the caller takes.
pub fn held_reason(dir: &std::path::Path, open: &[std::path::PathBuf]) -> Option<String> {
    match dir.try_exists() {
        Ok(false) => return None,
        Ok(true) => {}
        Err(e) => return Some(format!("whether its worktree is there is not known ({e})")),
    }
    let real = match paddock_env::winpath::real(dir) {
        Ok(real) => real,
        Err(e) => return Some(format!("where its worktree really is, is not known ({e})")),
    };
    if super::procs::any_inside(open, dir) || super::procs::any_inside(open, &real) {
        return Some("a process works in its worktree".to_string());
    }
    let repo = match Repo::discover(dir) {
        Ok(r) => r,
        Err(e) => return Some(format!("its worktree's repository cannot be read ({e})")),
    };
    let list = match worktrees(&repo) {
        Ok(l) => l,
        Err(e) => return Some(format!("its repository's worktrees cannot be listed ({e})")),
    };
    let me = key(dir);
    let Some(entry) = list.iter().find(|w| key(std::path::Path::new(&w.path)) == me) else {
        return Some("git does not list its worktree".to_string());
    };
    if let Some(life) = lock_life(entry, now_secs()).filter(|l| !l.releasable()) {
        return Some(format!("its worktree is locked and {}", life.describe()));
    }
    match super::owners::OwnerStore::open(&repo.common_dir).read() {
        Ok(owners) => owners.get(&me).map(|e| format!("agent {} has claimed its worktree", e.agent_id)),
        Err(e) => Some(format!("the owner map cannot be read ({e})")),
    }
}

/// [`life`] over the real process table.
pub fn life_now(note: Option<&Note>, lock_age: Option<u64>, head_age: Option<u64>) -> Life {
    life(note, lock_age, head_age, &ProcessId::presence)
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
        None => detect_session(
            &paddock_proc::snapshot(),
            std::process::id(),
            paddock_proc::processes_with_command_lines,
        ),
    }
}

/// The nearest `claude` ancestor of `me`, by identity; `Ok(None)` when there is none. A process table that cannot be read is an error: a lock
/// that names no session expires after 7 days, although the agent may still work.
fn detect_session(
    table: &paddock_proc::Table,
    me: u32,
    lines: impl FnOnce() -> Option<Vec<(ProcessId, String)>>,
) -> Result<Option<ProcessId>, CliError> {
    let not_known = || {
        CliError::failure("The process table could not be read, so it is not known which session this worktree belongs to.")
            .with_hint("Pass the pid of the long-lived agent process (--session-pid), or set PADDOCK_SESSION_PID=none: a lock without a session expires after 7 days.")
    };
    if table.is_empty() {
        return Err(not_known());
    }
    let mut ancestors = Vec::new();
    let mut at = me;
    // A bounded walk: a parent chain is a few levels deep, and `parent_of` ends it at the first unsound link.
    for _ in 0..64 {
        let Some(parent) = paddock_proc::parent_of(table, at) else { break };
        if let Some(id) = paddock_proc::identity(table, parent) {
            ancestors.push(id);
        }
        at = parent;
    }
    if ancestors.is_empty() {
        return Ok(None);
    }
    let lines = lines().ok_or_else(not_known)?;
    let chain: Vec<(ProcessId, String)> = ancestors
        .into_iter()
        .filter_map(|id| lines.iter().find(|(i, _)| *i == id).map(|(i, l)| (*i, l.clone())))
        .collect();
    Ok(pick_session(&chain))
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

    #[test]
    fn a_session_proven_gone_is_gone_and_a_running_or_unreadable_one_is_alive() {
        let n = note(Some(id(7)));
        assert_eq!(life(Some(&n), Some(5), None, &|_| Presence::Gone), Life::Gone);
        assert_eq!(life(Some(&n), Some(5), None, &|_| Presence::Running), Life::Alive);
        // Not measured is never gone (ER-33).
        assert_eq!(life(Some(&n), Some(5), None, &|_| Presence::Unknown), Life::Alive);
        assert!(Life::Gone.releasable() && !Life::Alive.releasable());
    }

    /// Nobody can look at the worktree (a name with a zero byte), or git can't say whose it is: what belongs to it stays. One that is gone
    /// holds nothing.
    #[test]
    fn a_worktree_of_which_nobody_can_say_whether_it_is_held_holds() {
        let d = tempfile::tempdir().unwrap();
        let why = held_reason(std::path::Path::new("a\0b"), &[]).unwrap();
        assert!(why.contains("whether its worktree is there is not known"), "{why}");
        let why = held_reason(d.path(), &[]).unwrap();
        assert!(why.contains("its worktree's repository cannot be read"), "{why}");
        assert_eq!(held_reason(&d.path().join("gone"), &[]), None);
    }

    #[test]
    fn the_session_is_asked_by_identity_not_by_pid() {
        let n = note(Some(id(7)));
        let asked = std::cell::Cell::new(None);
        life(Some(&n), None, None, &|p| {
            asked.set(Some(p));
            Presence::Running
        });
        assert_eq!(asked.get(), Some(id(7)), "the look gets pid and start time together");
    }

    #[test]
    fn a_note_with_no_session_is_released_only_when_older_than_seven_days() {
        let week = UNKNOWN_OWNER_MIN_AGE_SECS;
        let never = &|_: ProcessId| -> Presence { unreachable!("no session to look at") };
        let n = note(None);
        assert!(!life(Some(&n), Some(week - 1), None, never).releasable());
        assert!(life(Some(&n), Some(week), None, never).releasable());
        // No time in the note: the commit's age stands in; with neither, never (ER-33).
        assert!(life(None, None, Some(week + 1), never).releasable());
        assert!(!life(None, None, None, never).releasable());
        assert!(life(Some(&n), Some(week), None, never).describe().contains("no session"));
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
    fn a_table_that_cannot_be_read_is_no_missing_session() {
        let entry = |pid, parent| paddock_proc::ProcEntry {
            pid,
            parent: Some(parent),
            rss: 0,
            started: Some(id(pid).started()),
            is_thread: false,
        };
        let table = paddock_proc::table_from([entry(10, 1), entry(11, 10)]);
        let claude = || Some(vec![(id(10), "/usr/local/bin/claude".to_string())]);
        assert_eq!(detect_session(&table, 11, claude).unwrap(), Some(id(10)));
        assert_eq!(detect_session(&table, 11, || Some(Vec::new())).unwrap(), None);
        for blind in [detect_session(&table, 11, || None), detect_session(&Default::default(), 11, claude)] {
            assert!(blind.unwrap_err().to_string().contains("could not be read"));
        }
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
