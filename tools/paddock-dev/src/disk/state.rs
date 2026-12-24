//! What state a tracked folder is in, and so what `clean` may do with it.
//!
//! [`classify`] is pure: it takes the facts and answers one state. [`inspect`] gathers the facts (git, the owner map, the
//! record, the clock). Anything that cannot be established counts against removal: a missing answer is never "safe".

use super::record::{self, Kind, Record};
use crate::worktree::git::{Repo, WorkState, git_at, key, worktrees};
use crate::worktree::owners::OwnerStore;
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
    /// The current folders of running processes (`None`: could not be read).
    pub process_folders: Option<Vec<PathBuf>>,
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
}

pub(crate) fn mtime(dir: &Path) -> u64 {
    std::fs::metadata(dir)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// What git says about a worktree folder.
struct GitFacts {
    live: bool,
    git_ok: bool,
    dirty: Option<bool>,
    unpushed: Option<bool>,
    merged: Option<bool>,
}

fn git_facts(dir: &Path, rec: &Record, ctx: &Context) -> GitFacts {
    let mut f = GitFacts {
        live: false,
        git_ok: false,
        dirty: None,
        unpushed: None,
        merged: None,
    };
    let Ok(repo) = Repo::discover(dir) else { return f };
    let me = key(dir);
    let Ok(list) = worktrees(&repo) else { return f };
    let Some(entry) = list.iter().find(|w| key(Path::new(&w.path)) == me) else {
        return f;
    };
    f.git_ok = true;
    let git = git_at(dir);
    let branch = entry.branch.clone().unwrap_or_default();
    // Locked, claimed by an agent (an unreadable owner map counts as claimed), or a train: never touched.
    let owned = OwnerStore::open(&repo.common_dir).read().map_or(true, |m| m.get(&me).is_some());
    f.live = entry.locked.is_some() || owned || branch.starts_with("train/") || rec.owner.starts_with("integrator");
    // Nothing known about its work is `None` for both. A stash is the removal's question: its refusal is a line of the report.
    if let Ok(work) = WorkState::of(dir) {
        f.dirty = Some(!work.uncommitted().is_empty());
        f.unpushed = Some(work.unpushed > 0);
    }
    f.merged = git
        .text(&[
            "for-each-ref",
            "--contains",
            "HEAD",
            "--format=%(refname)",
            "refs/remotes/origin/main",
            "refs/remotes/origin/train",
        ])
        .ok()
        .map(|s| !s.trim().is_empty());
    if let Some(folders) = &ctx.process_folders {
        f.live |= crate::worktree::procs::any_inside(folders, dir);
    }
    f
}

/// Gathers the facts of a folder and classifies it. `rec` is its record (`None`: an orphan).
pub fn inspect(dir: &Path, rec: Option<&Record>, ctx: &Context) -> Inspected {
    let Some(rec) = rec else {
        return Inspected {
            state: State::Orphan,
            last_used: mtime(dir),
            facts: Facts::default(),
        };
    };
    let scratch = crate::kept_folders::declared_scratch(&rec.owner);
    // Scratch is used when something is written in it, not only when its top folder changes.
    let touched = if scratch { super::orphan::last_activity(dir) } else { mtime(dir) };
    let last_used = rec.last_used.max(touched);
    let window = if rec.owner == crate::kept_folders::SCRATCH_OWNER {
        crate::kept_folders::SCRATCH_MAX_AGE.as_secs()
    } else {
        ctx.live_secs
    };
    let recent = ctx.now.saturating_sub(last_used) < window;
    let mut facts = Facts {
        has_record: true,
        live: recent,
        ..Facts::default()
    };
    // A worktree is judged by its own git state; a build folder or scratch by the worktree it serves, when it names one.
    // Scratch by declaration is judged by its own use, never by the git state of the worktree it serves (roadmap 1116).
    let judged: Option<PathBuf> = match rec.kind {
        _ if scratch => None,
        Kind::Worktree => Some(dir.to_path_buf()),
        _ if !rec.link.is_empty() && !crate::worktree::expiry::is_gone(Path::new(&rec.link)) => Some(PathBuf::from(&rec.link)),
        _ => None,
    };
    match judged {
        Some(wt) => {
            let linked = if wt == dir { None } else { record::read(&wt).ok().flatten() };
            let g = git_facts(&wt, linked.as_ref().unwrap_or(rec), ctx);
            facts.live |= g.live;
            facts.git_ok = g.git_ok;
            facts.dirty = g.dirty;
            facts.unpushed = g.unpushed;
            facts.merged = g.merged;
        }
        None => {
            facts.no_git_work = rec.kind != Kind::Worktree;
            facts.live |= scratch
                && ctx
                    .process_folders
                    .as_ref()
                    .is_some_and(|f| crate::worktree::procs::any_inside(f, dir));
        }
    }
    Inspected {
        state: classify(&facts),
        last_used,
        facts,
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

    /// Roadmap 1116: a test temp folder of a worktree with uncommitted work was "unsaved" and never cleaned. The control: a build
    /// folder linked to the same worktree still is.
    #[test]
    fn scratch_by_declaration_is_judged_by_its_own_use_and_never_by_its_worktrees_git_state() {
        let d = tempfile::tempdir().unwrap();
        let wt = d.path().join("not-a-repository");
        std::fs::create_dir_all(&wt).unwrap();
        let now = 2_000_000_000;
        let ctx = |folders: Vec<PathBuf>| Context {
            now,
            live_secs: 48 * 3600,
            process_folders: Some(folders),
        };
        let day = 86_400;
        let make = |name: &str, owner: &str, age_days: u64| {
            let dir = d.path().join(name);
            std::fs::create_dir_all(dir.join("notes")).unwrap();
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(now - age_days * day);
            for p in [dir.join("notes"), dir.clone()] {
                paddock_testkit::file_time::set_folder_time(&p, at);
            }
            let mut r = Record::new(Kind::Build, owner);
            r.created = now - age_days * day;
            r.last_used = r.created;
            r.link = wt.to_string_lossy().into_owned();
            (dir, r)
        };
        let state = |(dir, r): &(PathBuf, Record), folders: Vec<PathBuf>| inspect(dir, Some(r), &ctx(folders)).state;
        let tt = make("tt", crate::kept_folders::TEST_TMP_OWNER, 3);
        assert_eq!(state(&tt, Vec::new()), State::StalePushed);
        assert_eq!(state(&tt, vec![tt.0.join("notes")]), State::Live, "a process inside");
        assert_eq!(state(&make("build", "implementer:t", 3), Vec::new()), State::Unsaved, "control");
        // Agent scratch keeps 14 days.
        let owner = crate::kept_folders::SCRATCH_OWNER;
        assert_eq!(state(&make("young", owner, 13), Vec::new()), State::Live);
        assert_eq!(state(&make("old", owner, 15), Vec::new()), State::StalePushed);
        // A note written yesterday below a folder that did not change for weeks is use.
        let written = make("written", owner, 30);
        let note = written.0.join("notes/today.md");
        std::fs::write(&note, "x").unwrap();
        let yesterday = std::time::UNIX_EPOCH + std::time::Duration::from_secs(now - day);
        std::fs::File::options()
            .write(true)
            .open(&note)
            .unwrap()
            .set_modified(yesterday)
            .unwrap();
        for p in [written.0.join("notes"), written.0.clone()] {
            paddock_testkit::file_time::set_folder_time(&p, std::time::UNIX_EPOCH + std::time::Duration::from_secs(now - 30 * day));
        }
        assert_eq!(state(&written, Vec::new()), State::Live);
    }

    /// A build folder whose worktree cannot be looked at is not one whose worktree is gone.
    #[test]
    fn a_build_folder_whose_worktree_cannot_be_looked_at_is_unsaved() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("file"), "x").unwrap();
        let ctx = Context {
            now: 4_000_000_000,
            live_secs: 48 * 3600,
            process_folders: Some(Vec::new()),
        };
        for (link, want) in [("file/w", State::Unsaved), ("w", State::StalePushed)] {
            let mut r = Record::new(Kind::Build, "implementer:t");
            (r.created, r.last_used) = (1_000_000, 1_000_000);
            r.link = d.path().join(link).to_string_lossy().into_owned();
            assert_eq!(inspect(d.path(), Some(&r), &ctx).state, want, "{link}");
        }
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
