//! What state a tracked folder is in, and so what `clean` may do with it.
//!
//! [`classify`] is pure: it takes the facts and answers one state. [`inspect`] gathers the facts (git, the owner map, the
//! record, the clock). Anything that cannot be established counts against removal: a missing answer is never "safe".

use super::record::{self, Kind, Record};
use crate::worktree::git::{Repo, git_at, key, worktrees};
use crate::worktree::owners::OwnerStore;
use paddock_env::{There, there};
use std::path::{Path, PathBuf};

/// The state of a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum State {
    /// Locked, owned, a train, or used within the live window: never touched.
    Live,
    /// Its branch is merged into main or a train, and nothing in it is unsaved.
    Merged,
    /// Clean, and every commit is on a remote.
    StalePushed,
    /// Dirty, has unpushed commits, or something about it could not be established.
    Unsaved,
    /// No owner record.
    Orphan,
}

impl State {
    /// The word in the report and the index.
    pub fn word(self) -> &'static str {
        match self {
            State::Live => "live",
            State::Merged => "merged",
            State::StalePushed => "stale-pushed",
            State::Unsaved => "unsaved",
            State::Orphan => "orphan",
        }
    }

    /// Reads the word back.
    pub fn parse(w: &str) -> Option<State> {
        Some(match w {
            "live" => State::Live,
            "merged" => State::Merged,
            "stale-pushed" => State::StalePushed,
            "unsaved" => State::Unsaved,
            "orphan" => State::Orphan,
            _ => return None,
        })
    }

    /// The states `clean --apply` may remove.
    pub fn reclaimable(self) -> bool {
        matches!(self, State::Merged | State::StalePushed)
    }
}

/// What is known about one folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// The folder has an owner record.
    pub has_record: bool,
    /// Locked, claimed by an agent, a train worktree, or used within the live window.
    pub live: bool,
    /// The folder is a git worktree of a repository that could be read.
    pub git_ok: bool,
    /// Uncommitted or untracked files (`None`: not established).
    pub dirty: Option<bool>,
    /// Commits that are on no remote (`None`: not established).
    pub unpushed: Option<bool>,
    /// HEAD is in main or a train (`None`: not established).
    pub merged: Option<bool>,
    /// The folder holds no git work at all (a build folder or scratch with nothing linked): there is nothing to lose.
    pub no_git_work: bool,
}

/// The one state the facts give.
pub fn classify(f: &Facts) -> State {
    if !f.has_record {
        return State::Orphan;
    }
    if f.live {
        return State::Live;
    }
    if f.no_git_work {
        return State::StalePushed;
    }
    if !f.git_ok || f.dirty != Some(false) || f.unpushed != Some(false) {
        return State::Unsaved;
    }
    if f.merged == Some(true) {
        State::Merged
    } else {
        State::StalePushed
    }
}

/// What the gathering needs from outside: the clock and the folders processes are in.
pub struct Context {
    /// Now, seconds since the epoch.
    pub now: u64,
    /// The live window in seconds.
    pub live_secs: u64,
    /// The current folders of running processes (`Err`: why they could not be read).
    pub process_folders: Result<Vec<PathBuf>, String>,
}

/// The state, the last-used time and a reason for a folder.
#[derive(Debug, Clone)]
pub struct Inspected {
    /// The state.
    pub state: State,
    /// The later of the record's last use and the folder's own modification time.
    pub last_used: u64,
    /// The facts the state came from.
    pub facts: Facts,
    /// What about the folder, or the worktree it serves, could not be looked at, why, and the next step. No state that a removal takes then.
    pub unread: Option<String>,
}

/// When something was last made or removed directly in `dir`. `Err`: that is not known, which is not "long ago".
pub(crate) fn mtime(dir: &Path) -> std::io::Result<u64> {
    crate::look::written(&std::fs::metadata(dir)?)
}

/// What git says about a worktree folder.
struct GitFacts {
    live: bool,
    git_ok: bool,
    dirty: Option<bool>,
    unpushed: Option<bool>,
    merged: Option<bool>,
    /// The first thing that could not be found out, and why.
    unread: Option<String>,
}

/// The way out where this user may not look.
const LOOK: &str = "Next step: give this user the right to look there";

fn git_facts(dir: &Path, rec: &Record, ctx: &Context) -> GitFacts {
    let mut f = GitFacts {
        live: false,
        git_ok: false,
        dirty: None,
        unpushed: None,
        merged: None,
        unread: None,
    };
    let not_told = |why: &dyn std::fmt::Display| Some(format!("git does not say what is in {}: {why}", dir.display()));
    let me = key(dir);
    let (repo, list) = match Repo::discover(dir).and_then(|repo| worktrees(&repo).map(|list| (repo, list))) {
        Ok(both) => both,
        Err(why) => {
            f.unread = not_told(&why);
            return f;
        }
    };
    let Some(entry) = list.iter().find(|w| key(Path::new(&w.path)) == me) else {
        return f;
    };
    f.git_ok = true;
    let git = git_at(dir);
    let branch = entry.branch.clone().unwrap_or_default();
    // Locked, claimed by an agent (an unreadable owner map counts as claimed), or a train: never touched.
    let owned = match OwnerStore::open(&repo.common_dir).read() {
        Ok(owners) => owners.get(&me).is_some(),
        Err(why) => {
            f.unread = Some(format!("whether an agent has claimed {} is not known: {why}", dir.display()));
            true
        }
    };
    f.live = entry.locked.is_some() || owned || branch.starts_with("train/") || rec.owner.starts_with("integrator");
    match git.uncommitted(&["--", ".", &format!(":(exclude){}", record::FILE)]) {
        Ok(lines) => f.dirty = Some(!lines.is_empty()),
        Err(why) => f.unread = f.unread.take().or_else(|| not_told(&why)),
    }
    let unread = &mut f.unread;
    let mut ask = |args: &[&str]| match git.text(args) {
        Ok(text) => Some(text.trim().to_string()),
        Err(why) => {
            *unread = unread.take().or_else(|| not_told(&why));
            None
        }
    };
    let unpushed = ask(&["rev-list", "--count", "HEAD", "--not", "--remotes"]);
    let merged = ask(&[
        "for-each-ref",
        "--contains",
        "HEAD",
        "--format=%(refname)",
        "refs/remotes/origin/main",
        "refs/remotes/origin/train",
    ]);
    f.unpushed = unpushed.and_then(|s| s.parse::<u64>().ok()).map(|n| n > 0);
    f.merged = merged.map(|s| !s.is_empty());
    // Where they can't be read, the caller has said so (`Context`).
    if let Ok(folders) = &ctx.process_folders {
        f.live |= crate::worktree::procs::any_inside(folders, dir);
    }
    f
}

/// Gathers the facts of a folder and classifies it. `rec` is its record (`None`: an orphan).
pub fn inspect(dir: &Path, rec: Option<&Record>, ctx: &Context) -> Inspected {
    // 0 is shown as "-", and `unread` says why.
    let (written, mut unread) = match mtime(dir) {
        Ok(t) => (t, None),
        Err(e) => (0, Some(format!("when it was last written to cannot be read ({e}). {LOOK}"))),
    };
    let Some(rec) = rec else {
        return Inspected {
            state: State::Orphan,
            last_used: written,
            facts: Facts::default(),
            unread,
        };
    };
    let last_used = rec.last_used.max(written);
    let recent = ctx.now.saturating_sub(last_used) < ctx.live_secs;
    let mut facts = Facts {
        has_record: true,
        live: recent,
        ..Facts::default()
    };
    // A worktree is judged by its own git state; a build folder or scratch by the worktree it serves, when it names one.
    let judged: Option<PathBuf> = match rec.kind {
        Kind::Worktree => Some(dir.to_path_buf()),
        _ if rec.link.is_empty() => None,
        _ => match there(Path::new(&rec.link).metadata()) {
            There::Yes(m) if m.is_dir() => Some(PathBuf::from(&rec.link)),
            There::Yes(_) | There::No => None,
            There::NotKnown(e) => {
                unread = Some(format!(
                    "the worktree it serves, {}, could not be looked at ({e}). {LOOK}",
                    rec.link
                ));
                None
            }
        },
    };
    match judged {
        Some(wt) => {
            let linked = if wt == dir { Ok(None) } else { record::read(&wt) };
            let linked = linked.unwrap_or_else(|why| {
                unread = unread.take().or_else(|| {
                    Some(format!(
                        "whose the worktree it serves is, {}, is not known: {why}. {LOOK}",
                        wt.display()
                    ))
                });
                None
            });
            let g = git_facts(&wt, linked.as_ref().unwrap_or(rec), ctx);
            unread = unread.or(g.unread);
            facts.live |= g.live;
            facts.git_ok = g.git_ok;
            facts.dirty = g.dirty;
            facts.unpushed = g.unpushed;
            facts.merged = g.merged;
        }
        None => facts.no_git_work = rec.kind != Kind::Worktree && unread.is_none(),
    }
    let state = match classify(&facts) {
        s if unread.is_some() && s.reclaimable() => State::Unsaved,
        s => s,
    };
    Inspected {
        state,
        last_used,
        facts,
        unread,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Facts {
        Facts {
            has_record: true,
            git_ok: true,
            dirty: Some(false),
            unpushed: Some(false),
            merged: Some(false),
            ..Facts::default()
        }
    }

    /// A build folder serves a worktree that nobody can look at (a name with a zero byte, for root too): it may hold work, so it is not a
    /// folder with nothing to lose. One whose worktree is gone is (the control).
    #[test]
    fn a_folder_whose_worktree_cannot_be_looked_at_is_unsaved_and_says_why() {
        let d = tempfile::tempdir().unwrap();
        let gone = d.path().join("gone").display().to_string();
        let ctx = Context {
            now: u64::MAX,
            live_secs: 1,
            process_folders: Ok(Vec::new()),
        };
        for (link, state) in [("a\0b", State::Unsaved), (gone.as_str(), State::StalePushed)] {
            let mut rec = Record::new(Kind::Build, "builder:test");
            rec.link = link.to_string();
            let seen = inspect(d.path(), Some(&rec), &ctx);
            assert_eq!(seen.state, state, "{link:?}");
            assert_eq!(seen.unread.is_some(), state == State::Unsaved, "{link:?}: {:?}", seen.unread);
        }
    }

    /// A folder whose time cannot be read (a name with a zero byte, for root too) is not an old one: no state that a removal takes, with the
    /// reason. One whose time can be read is as before (the control).
    #[test]
    fn a_folder_whose_time_cannot_be_read_is_not_an_old_one() {
        let d = tempfile::tempdir().unwrap();
        let nowhere = Path::new("a\0b");
        assert!(mtime(nowhere).is_err() && mtime(d.path()).unwrap() > 0);
        let ctx = Context {
            now: u64::MAX,
            live_secs: 1,
            process_folders: Ok(Vec::new()),
        };
        let rec = Record::new(Kind::Build, "builder:test");
        for (dir, record, state) in [
            (nowhere, Some(&rec), State::Unsaved),
            (nowhere, None, State::Orphan),
            (d.path(), Some(&rec), State::StalePushed),
            (d.path(), None, State::Orphan),
        ] {
            let seen = inspect(dir, record, &ctx);
            assert_eq!(seen.state, state, "{dir:?}");
            assert_eq!(seen.unread.is_some(), dir == nowhere, "{dir:?}: {:?}", seen.unread);
        }
    }

    /// The same for a folder that serves a clean, pushed worktree: git finds nothing to lose there, and only the time that cannot be read keeps it
    /// from counting as done.
    #[test]
    fn a_folder_of_a_finished_worktree_whose_time_cannot_be_read_is_unsaved() {
        let d = tempfile::tempdir().unwrap();
        let git = git_at(d.path());
        for args in [
            &["init", "-q"][..],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ],
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        ] {
            git.text(args).unwrap();
        }
        let ctx = Context {
            now: u64::MAX,
            live_secs: 1,
            process_folders: Ok(Vec::new()),
        };
        let mut rec = Record::new(Kind::Build, "builder:test");
        rec.link = d.path().display().to_string();
        for (dir, state) in [(d.path(), State::Merged), (Path::new("a\0b"), State::Unsaved)] {
            assert_eq!(inspect(dir, Some(&rec), &ctx).state, state, "{dir:?}");
        }
    }

    /// The list of claims, the worktree's record or git itself can't be read: no state that a removal takes, and the reason. A folder in the
    /// place of a file does it on every system, for root too. Without the fault the same folder is merged (the control).
    #[test]
    fn a_worktree_that_tells_only_a_part_is_not_a_finished_one() {
        let d = tempfile::tempdir().unwrap();
        let git = git_at(d.path());
        for args in [
            &["init", "-q"][..],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ],
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        ] {
            git.text(args).unwrap();
        }
        let ctx = Context {
            now: u64::MAX,
            live_secs: 1,
            process_folders: Ok(Vec::new()),
        };
        let build = tempfile::tempdir().unwrap();
        let mut rec = Record::new(Kind::Build, "builder:test");
        rec.link = d.path().display().to_string();
        let see = || inspect(build.path(), Some(&rec), &ctx);
        assert_eq!((see().state, see().unread), (State::Merged, None));
        let owners = OwnerStore::open(&d.path().join(".git")).file();
        for (fault, state, says) in [
            (owners, State::Live, "claimed"),
            (record::path_of(d.path()), State::Unsaved, "whose the worktree"),
            (d.path().join(".git/index"), State::Unsaved, "git does not say"),
        ] {
            let away = fault.with_extension("away");
            let was = fault.try_exists().unwrap();
            if was {
                std::fs::rename(&fault, &away).unwrap();
            }
            std::fs::create_dir(&fault).unwrap();
            assert!(std::fs::read(&fault).is_err(), "the look fails here");
            let seen = see();
            assert_eq!(seen.state, state, "{}", fault.display());
            assert!(seen.unread.as_deref().is_some_and(|why| why.contains(says)), "{:?}", seen.unread);
            std::fs::rename(&fault, tempfile::tempdir_in(build.path()).unwrap().keep().join("fault")).unwrap();
            if was {
                std::fs::rename(&away, &fault).unwrap();
            }
        }
        assert_eq!(see().state, State::Merged, "each fault is gone again");
    }

    #[test]
    fn no_record_is_an_orphan_whatever_else_is_true() {
        assert_eq!(
            classify(&Facts {
                has_record: false,
                live: true,
                ..base()
            }),
            State::Orphan
        );
    }

    #[test]
    fn live_beats_every_other_state() {
        assert_eq!(
            classify(&Facts {
                live: true,
                dirty: Some(true),
                ..base()
            }),
            State::Live
        );
    }

    #[test]
    fn dirty_unpushed_or_unknown_is_unsaved() {
        for f in [
            Facts {
                dirty: Some(true),
                ..base()
            },
            Facts {
                unpushed: Some(true),
                ..base()
            },
            Facts { dirty: None, ..base() },
            Facts { unpushed: None, ..base() },
            Facts { git_ok: false, ..base() },
            Facts {
                merged: Some(true),
                dirty: Some(true),
                ..base()
            },
        ] {
            assert_eq!(classify(&f), State::Unsaved, "{f:?}");
        }
    }

    #[test]
    fn clean_and_pushed_is_merged_or_stale_pushed() {
        assert_eq!(
            classify(&Facts {
                merged: Some(true),
                ..base()
            }),
            State::Merged
        );
        assert_eq!(
            classify(&Facts {
                merged: Some(false),
                ..base()
            }),
            State::StalePushed
        );
        assert_eq!(classify(&Facts { merged: None, ..base() }), State::StalePushed);
    }

    #[test]
    fn a_build_folder_with_no_worktree_and_no_use_is_stale_pushed() {
        let f = Facts {
            has_record: true,
            no_git_work: true,
            ..Facts::default()
        };
        assert_eq!(classify(&f), State::StalePushed);
        assert_eq!(classify(&Facts { live: true, ..f }), State::Live);
    }

    #[test]
    fn only_merged_and_stale_pushed_are_reclaimable() {
        for (s, want) in [
            (State::Live, false),
            (State::Merged, true),
            (State::StalePushed, true),
            (State::Unsaved, false),
            (State::Orphan, false),
        ] {
            assert_eq!(s.reclaimable(), want);
            assert_eq!(State::parse(s.word()), Some(s));
        }
    }
}
