//! `list` and `clean`: what each worktree is, and the removal of the ones nobody holds (ADR 0083 §1).
//!
//! `clean` removes only a worktree that is **unlocked**, **merged** into the base, **clean** and **not in use**, and only
//! with `git worktree remove` (never `rm`, never `--force`): git itself refuses a locked or modified worktree, so a
//! mistake in these checks still cannot delete one. Locked ones are listed with their owner note and kept.

use super::expiry::Life;
use super::git::{Repo, WorkState, WorktreeInfo, git_at, worktrees};
use super::note::{Note, format_utc, now_secs};
use super::ops::{git_failure, owner_failure};
use super::owners::{Entry, OwnerStore};
use super::procs;
use paddock_cli::{CliError, Report};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A lock older than this is reported (ADR 0083 D3), never removed.
pub const STALE_LOCK_SECS: u64 = 7 * 24 * 3600;

/// Whether the worktree's work is in the base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merged {
    /// Its commits are in the base.
    Yes,
    /// It has commits the base lacks.
    No,
    /// Its branch is still at the commit it was made from.
    Empty,
    /// Cannot tell (no base, or no branch history).
    Unknown,
}

impl Merged {
    /// The word `list` prints.
    pub fn word(self) -> &'static str {
        match self {
            Merged::Yes => "yes",
            Merged::No => "no",
            Merged::Empty => "empty",
            Merged::Unknown => "unknown",
        }
    }
}

/// Everything `list` and `clean` know about one worktree.
#[derive(Debug, Clone)]
pub struct Row {
    /// Git's view of it.
    pub info: WorktreeInfo,
    /// The primary checkout.
    pub primary: bool,
    /// Its parsed lock note, when the lock has one of ours.
    pub note: Option<Note>,
    /// Who claimed it.
    pub owner: Option<Entry>,
    /// Seconds since the lock note's `created`.
    pub lock_age: Option<u64>,
    /// Merged into the base.
    pub merged: Merged,
    /// Uncommitted or untracked files (`None`: the folder is missing).
    pub dirty: Option<bool>,
    /// A process has its current folder inside (`None`: not known here).
    pub in_use: Option<bool>,
    /// For a locked worktree: whether its owner's session still exists ([`super::expiry`]); `None` when it is not locked.
    pub life: Option<Life>,
}

impl Row {
    /// The path in the form the owner map uses.
    pub fn key(&self) -> String {
        self.info.path.replace('\\', "/")
    }
}

fn merged_state(repo: &Repo, w: &WorktreeInfo, base: &str) -> Merged {
    let git = repo.git();
    let base_ok = git
        .succeeds(&["rev-parse", "--verify", "--quiet", &format!("{base}^{{commit}}")])
        .unwrap_or(false);
    if !base_ok || w.head.is_empty() {
        return Merged::Unknown;
    }
    if !git.succeeds(&["merge-base", "--is-ancestor", &w.head, base]).unwrap_or(false) {
        return Merged::No;
    }
    let Some(branch) = &w.branch else { return Merged::Yes };
    // A branch made from the base and never committed to is an ancestor of it too: tell it from a merged one by its first
    // reflog entry (the commit it was created at), as worktree.sh tells it by BASE_SHA.
    let log = git
        .text(&["reflog", "show", "--format=%H", &format!("refs/heads/{branch}")])
        .unwrap_or_default();
    match log.lines().last() {
        None => Merged::Unknown,
        Some(first) if first.trim() == w.head => Merged::Empty,
        Some(_) => Merged::Yes,
    }
}

/// Reads every worktree: git's data, the lock note, the owner map, merged, dirty and in-use.
pub fn rows(repo: &Repo, base: &str, with_in_use: bool) -> Result<Vec<Row>, CliError> {
    let list = worktrees(repo).map_err(git_failure)?;
    let owners = OwnerStore::open(&repo.common_dir).read().map_err(owner_failure)?;
    let folders = if with_in_use { Some(procs::process_folders()) } else { None };
    let now = now_secs();
    let mut out = Vec::new();
    for (i, mut w) in list.iter().cloned().enumerate() {
        // git marks a missing folder prunable only when it is not locked; a missing folder is missing either way.
        if !Path::new(&w.path).exists() {
            w.prunable = true;
        }
        let k = w.path.replace('\\', "/");
        let note = w.locked.as_deref().and_then(Note::parse);
        let dirty = if w.prunable {
            None
        } else {
            git_at(Path::new(&w.path))
                .text(&["status", "--porcelain"])
                .ok()
                .map(|s| !s.trim().is_empty())
        };
        let in_use = match &folders {
            Some(Ok(f)) if !w.prunable => Some(procs::any_inside(f, &PathBuf::from(&w.path))),
            _ => None,
        };
        let lock_age = note.as_ref().and_then(|n| n.created).map(|c| now.saturating_sub(c));
        // per-item: one process look (and, for an old free-text lock, one git call) per locked worktree; the owners differ per row.
        let life = super::expiry::lock_life(&w, now);
        out.push(Row {
            life,
            primary: i == 0,
            lock_age,
            merged: merged_state(repo, &w, base),
            owner: owners.get(&k).cloned(),
            note,
            dirty,
            in_use,
            info: w,
        });
    }
    Ok(out)
}

fn row_json(r: &Row) -> Value {
    json!({
        "path": r.key(),
        "primary": r.primary,
        "branch": r.info.branch,
        "detached": r.info.detached,
        "head": r.info.head,
        "locked": r.info.locked.is_some(),
        "lock_note": r.info.locked,
        "owner_note": r.note.as_ref().map(|n| format!("{}:{}", n.role, n.task)),
        "created": r.note.as_ref().and_then(|n| n.created).map(format_utc),
        "agent_id": r.owner.as_ref().map(|e| e.agent_id.clone()),
        "agent_type": r.owner.as_ref().map(|e| e.agent_type.clone()),
        "lock_age_secs": r.lock_age,
        "stale_lock": r.lock_age.is_some_and(|a| a > STALE_LOCK_SECS),
        "merged": r.merged.word(),
        "dirty": r.dirty,
        "in_use": r.in_use,
        "prunable": r.info.prunable,
    })
}

/// `list`: every worktree with branch, lock note, claimed agent, lock age, merged, dirty and in-use.
pub fn list(repo: &Repo, base: &str) -> Result<Report, CliError> {
    let rows = rows(repo, base, true)?;
    let mut text = String::new();
    for r in &rows {
        let state = match r.dirty {
            Some(true) => "dirty",
            Some(false) => "clean",
            None => "missing",
        };
        let lock = match (&r.info.locked, &r.note) {
            (None, _) => "unlocked".to_string(),
            (Some(_), Some(n)) => format!("locked {}:{}", n.role, n.task),
            (Some(reason), None) => format!("locked ({})", if reason.is_empty() { "no note" } else { reason }),
        };
        let agent = r.owner.as_ref().map_or("-", |e| e.agent_id.as_str());
        let age = r.lock_age.map_or("-".to_string(), |a| format!("{}d", a / 86_400));
        let use_ = match r.in_use {
            Some(true) => "in-use",
            Some(false) => "idle",
            None => "use?",
        };
        text.push_str(&format!(
            "{}{}  {}  {}  agent {}  age {}  merged {}  {}  {}\n",
            r.key(),
            if r.primary { " (primary)" } else { "" },
            r.info.branch.as_deref().unwrap_or(if r.info.detached { "(detached)" } else { "-" }),
            lock,
            agent,
            age,
            r.merged.word(),
            state,
            use_,
        ));
    }
    Ok(Report::new(
        json!({"base": base, "worktrees": rows.iter().map(row_json).collect::<Vec<_>>()}),
        text,
    ))
}

/// Why `clean` keeps a worktree; `None` when it may be removed. `landed`: the landing step names this worktree (see [`Landed`]), so a
/// lock does not keep it and a branch with no commits of its own is no reason either; everything else still does. A lock whose owner is
/// released ([`Life::releasable`], user decision 380) does not keep it either, and "merged" is replaced by what the caller checks next
/// for every removal: no commit that no remote has.
pub fn keep_reason(r: &Row, base: &str, landed: bool) -> Option<String> {
    if r.primary {
        return Some("the primary checkout".to_string());
    }
    if r.info.prunable {
        return Some("its folder is missing (git worktree prune)".to_string());
    }
    let expired = !landed && r.life.is_some_and(Life::releasable);
    if let Some(reason) = r.info.locked.as_ref().filter(|_| !landed && !expired) {
        let why = r.life.map_or(String::new(), |l| format!("; {}", l.describe()));
        return Some(match &r.note {
            Some(n) => format!(
                "locked: owner {}:{}{}{why}",
                n.role,
                n.task,
                r.owner.as_ref().map_or(String::new(), |e| format!(", agent {}", e.agent_id))
            ),
            None => format!("locked: {}{why}", if reason.is_empty() { "no note" } else { reason }),
        });
    }
    if expired {
        // A released lock is no merge: the work may sit on a pushed branch only. The pushed check ([`WorkState::unpushed`]) follows in
        // `clean`; an empty HEAD cannot be checked at all.
        if r.info.head.is_empty() {
            return Some("its HEAD is not known".to_string());
        }
    } else {
        match r.merged {
            Merged::Yes => {}
            Merged::No => return Some(format!("not merged into {base}")),
            Merged::Empty if landed => {}
            Merged::Empty => return Some("no commits yet".to_string()),
            Merged::Unknown => return Some(format!("cannot tell whether it is merged into {base}")),
        }
    }
    if r.dirty != Some(false) {
        return Some("uncommitted changes".to_string());
    }
    match r.in_use {
        Some(false) => None,
        Some(true) => Some("a process has its current folder inside".to_string()),
        None => Some("whether a process uses it is not known here".to_string()),
    }
}

/// What a train's landing names (user decision 235, 2026-12-03): the train's branch, its members' branches and the integrator's sync
/// branches of those members. `./dev worktree clean --landed` drops these even though they are locked, because the landing step is
/// the one moment that says their work is in main; the owner map, git's lock and the process check still protect everything else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landed {
    /// The train's branch.
    pub train: String,
    /// The members' branches (`./dev merge member`'s arguments).
    pub members: Vec<String>,
}

/// The member's own branch: a `sync/<member>/<sha>` ref (which `./dev merge member` also takes) names its member.
fn member_branch(m: &str) -> &str {
    let Some(rest) = m.strip_prefix("sync/") else { return m };
    match rest.rsplit_once('/') {
        Some((name, sha)) if (7..=40).contains(&sha.len()) && sha.bytes().all(|b| b.is_ascii_hexdigit()) => name,
        _ => rest,
    }
}

impl Landed {
    /// Whether a worktree on `branch` belongs to the landing: the train, a member, or `sync/<member>[/<sha>]` or
    /// `trial/sync/<member>/<sha>` of a member.
    pub fn names(&self, branch: &str) -> bool {
        branch == self.train
            || self.members.iter().any(|m| {
                let m = member_branch(m);
                branch == m
                    || branch == format!("sync/{m}")
                    || branch.starts_with(&format!("sync/{m}/"))
                    || branch.starts_with(&format!("trial/sync/{m}/"))
            })
    }
}

/// The landing step is the integrator's own: refuses a train that is still outside the base, and a caller that is another agent than the
/// one that owns the train's worktree (the coordinator, with no agent id, may always run it).
fn authorize_landed(repo: &Repo, base: &str, l: &Landed, rows: &[Row], caller: &super::ops::Caller) -> Result<(), CliError> {
    let git = repo.git();
    // A train whose branch is gone was dropped by an earlier call of this command (it keeps the members that stayed): each
    // worktree's own tip must still be in the base, which `keep_reason` checks for every one of them.
    let tip = ["refs/heads/", "refs/remotes/origin/"]
        .iter()
        .find_map(|p| {
            git.text(&["rev-parse", "--verify", "--quiet", &format!("{p}{}^{{commit}}", l.train)])
                .ok()
        })
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    if let Some(tip) = tip
        && !git.succeeds(&["merge-base", "--is-ancestor", &tip, base]).unwrap_or(false)
    {
        return Err(CliError::refused(format!(
            "The train {} (at {}) is not in {base} yet; nothing was dropped.",
            l.train,
            &tip[..tip.len().min(9)]
        ))
        .with_hint("Land it first (land-train step 10), fetch, then drop."));
    }
    let owner = rows
        .iter()
        .find(|r| r.info.branch.as_deref() == Some(l.train.as_str()))
        .and_then(|r| r.owner.as_ref());
    match (owner, &caller.agent) {
        (Some(e), Some(a)) if e.agent_id != a.id => Err(CliError::refused(format!(
            "The train's worktree belongs to agent {}; only that integrator (or the coordinator) drops its landing.",
            e.agent_id
        ))
        .with_hint("Run it as the agent that landed the train.")),
        _ => Ok(()),
    }
}

/// Whether a stash names `branch` (git writes `WIP on <branch>:` or `On <branch>:`): its work is in no commit, so the worktree stays.
fn stash_names(repo: &Repo, branch: &str) -> bool {
    let subjects = repo.git().text(&["stash", "list", "--format=%gs"]).unwrap_or_default();
    subjects
        .lines()
        .any(|l| l.starts_with(&format!("WIP on {branch}:")) || l.starts_with(&format!("On {branch}:")))
}

/// `clean`: removes the worktrees [`keep_reason`] frees, with their merged branch. With `landed`, only the worktrees that landing
/// names are looked at, and a lock does not keep them (git still unlocks and removes without `--force`, and puts the lock back
/// when it refuses).
pub fn clean(repo: &Repo, base: &str, dry_run: bool, landed: Option<&Landed>, caller: &super::ops::Caller) -> Result<Report, CliError> {
    let rows = rows(repo, base, true)?;
    if let Some(l) = landed {
        authorize_landed(repo, base, l, &rows, caller)?;
    }
    clean_rows(repo, base, dry_run, landed, false, &rows)
}

/// Only the locked worktrees whose owner is released ([`Life::releasable`]), under the same checks as every removal: what `disk clean`
/// runs before it looks at folders (user decision 380), so the self-clean frees the locks nobody holds any more.
pub fn release_expired(repo: &Repo, base: &str, dry_run: bool) -> Result<Report, CliError> {
    let rows = rows(repo, base, true)?;
    clean_rows(repo, base, dry_run, None, true, &rows)
}

fn clean_rows(
    repo: &Repo,
    base: &str,
    dry_run: bool,
    landed: Option<&Landed>,
    only_expired: bool,
    rows: &[Row],
) -> Result<Report, CliError> {
    let store = OwnerStore::open(&repo.common_dir);
    let (mut removed, mut kept) = (Vec::new(), Vec::new());
    let mut text = String::new();
    for r in rows
        .iter()
        .filter(|r| !r.primary)
        .filter(|r| landed.is_none_or(|l| r.info.branch.as_deref().is_some_and(|b| l.names(b))))
        .filter(|r| !only_expired || (r.info.locked.is_some() && r.life.is_some_and(Life::releasable)))
    {
        let k = r.key();
        let why = match keep_reason(r, base, landed.is_some()) {
            Some(w) if w == "uncommitted changes" => Some(match WorkState::of(Path::new(&k)) {
                Ok(s) if !s.uncommitted().is_empty() => format!("uncommitted changes ({})", s.uncommitted()),
                _ => w,
            }),
            Some(w) => Some(w),
            // Merged into the base is not pushed when the base is a local branch: a commit no remote has stays. For a released lock this
            // is the whole "pushed" test (HEAD is on some remote branch, user decision 380).
            None => match WorkState::of(Path::new(&k)) {
                Ok(s) if s.unpushed > 0 => Some(format!("{} commit(s) on no remote branch", s.unpushed)),
                Ok(_) => r
                    .info
                    .branch
                    .as_deref()
                    .filter(|b| stash_names(repo, b))
                    .map(|b| format!("a stash names branch {b} (its work is in no commit)")),
                Err(e) => Some(format!("its state is unknown: {}", e.stderr.trim())),
            },
        };
        if let Some(why) = why {
            text.push_str(&format!("keep {k} ({why})\n"));
            kept.push(json!({"path": k, "reason": why}));
            continue;
        }
        if dry_run {
            let (kept_text, kept_data) = super::ops::evict_kept(repo, &k, true);
            let released = r.life.filter(|l| landed.is_none() && l.releasable()).map(Life::describe);
            text.push_str(&format!(
                "would remove {k}{}{}{kept_text}\n",
                r.info.branch.as_ref().map_or(String::new(), |b| format!(", branch {b}")),
                released.as_ref().map_or(String::new(), |w| format!(" (lock released: {w})"))
            ));
            removed.push(json!({"path": k, "branch": r.info.branch, "dry_run": true, "evicted": kept_data, "lock_released": released}));
            continue;
        }
        // No --force: git refuses what is modified. A locked worktree reaches here only when its landing named it: unlock, remove,
        // and put the lock back when git refuses.
        let relock = r.info.locked.clone();
        if let Some(reason) = &relock
            && let Err(e) = repo.git().text(&["worktree", "unlock", &k])
        {
            let why = format!("git would not unlock it: {}", e.stderr.trim());
            text.push_str(&format!("keep {k} ({why})\n"));
            kept.push(json!({"path": k, "reason": why, "lock": reason}));
            continue;
        }
        if let Err(e) = repo.git().text(&["worktree", "remove", &k]) {
            let back = relock.as_ref().map_or(String::new(), |reason| {
                match repo.git().text(&["worktree", "lock", "--reason", reason, &k]) {
                    Ok(_) => "; the lock was put back".to_string(),
                    Err(le) => format!(
                        "; the lock could NOT be put back ({}): run `git worktree lock --reason \"{reason}\" {k}`",
                        le.stderr.trim()
                    ),
                }
            });
            let why = format!("git would not remove it: {}{back}", e.stderr.trim());
            text.push_str(&format!("keep {k} ({why})\n"));
            kept.push(json!({"path": k, "reason": why}));
            continue;
        }
        let _ = store.update(|m| m.remove(&k));
        let (kept_text, kept_data) = super::ops::evict_kept(repo, &k, false);
        let mut branch_note = String::new();
        if let Some(b) = &r.info.branch {
            // The tip is an ancestor of the base, so no commit is lost; naming the snapshot head makes git refuse if the
            // branch moved since (`branch -d` would compare with the primary's HEAD instead).
            match repo.git().text(&["update-ref", "-d", &format!("refs/heads/{b}"), &r.info.head]) {
                Ok(_) => branch_note = format!(", branch {b}"),
                Err(e) => branch_note = format!(", branch {b} kept ({})", e.stderr.trim()),
            }
        }
        let released = match r.life {
            Some(l) if landed.is_none() && l.releasable() => Some(l.describe()),
            _ => None,
        };
        text.push_str(&format!(
            "removed {k}{branch_note}{}{kept_text}\n",
            released.as_ref().map_or(String::new(), |w| format!(" (lock released: {w})"))
        ));
        removed.push(json!({"path": k, "branch": r.info.branch, "evicted": kept_data, "lock_released": released}));
    }
    Ok(Report::new(
        json!({"base": base, "dry_run": dry_run, "landed": landed.map(|l| l.train.clone()), "removed": removed, "kept": kept}),
        text,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> Row {
        Row {
            info: WorktreeInfo {
                path: "/w/a".into(),
                head: "abc".into(),
                branch: Some("a".into()),
                detached: false,
                locked: None,
                prunable: false,
            },
            primary: false,
            note: None,
            owner: None,
            lock_age: None,
            merged: Merged::Yes,
            dirty: Some(false),
            in_use: Some(false),
            life: None,
        }
    }

    #[test]
    fn an_idle_clean_merged_unlocked_worktree_is_the_only_one_removed() {
        assert_eq!(keep_reason(&row(), "origin/main", false), None);
    }

    #[test]
    fn where_other_processes_cannot_be_read_everything_is_kept() {
        // The Windows branch: `process_folders` is an error there, so `in_use` is `None` for every row.
        let r = Row { in_use: None, ..row() };
        assert!(keep_reason(&r, "origin/main", false).unwrap().contains("not known here"));
        assert!(
            keep_reason(
                &Row {
                    in_use: Some(true),
                    ..row()
                },
                "origin/main",
                false
            )
            .unwrap()
            .contains("current folder")
        );
    }

    #[test]
    fn every_other_state_keeps_with_its_reason() {
        let b = "origin/main";
        let cases: Vec<(Row, &str)> = vec![
            (Row { primary: true, ..row() }, "primary"),
            (
                Row {
                    info: WorktreeInfo {
                        locked: Some(String::new()),
                        ..row().info
                    },
                    ..row()
                },
                "locked",
            ),
            (
                Row {
                    info: WorktreeInfo {
                        prunable: true,
                        ..row().info
                    },
                    ..row()
                },
                "prune",
            ),
            (
                Row {
                    merged: Merged::No,
                    ..row()
                },
                "not merged",
            ),
            (
                Row {
                    merged: Merged::Empty,
                    ..row()
                },
                "no commits",
            ),
            (
                Row {
                    merged: Merged::Unknown,
                    ..row()
                },
                "cannot tell",
            ),
            (
                Row {
                    dirty: Some(true),
                    ..row()
                },
                "uncommitted",
            ),
            (Row { dirty: None, ..row() }, "uncommitted"),
        ];
        for (r, want) in cases {
            let why = keep_reason(&r, b, false).unwrap_or_default();
            assert!(why.contains(want), "{want}: {why}");
        }
    }

    #[test]
    fn a_landing_names_the_train_its_members_and_their_sync_branches_only() {
        let l = Landed {
            train: "train/2026-12-02-au".into(),
            members: vec!["fix/a".into(), "sync/fix/b/abc1234".into()],
        };
        for named in [
            "train/2026-12-02-au",
            "fix/a",
            "sync/fix/a",
            "sync/fix/a/abc1234",
            "trial/sync/fix/a/abc1234",
            "fix/b",
        ] {
            assert!(l.names(named), "{named}");
        }
        for other in ["fix/ab", "sync/fix/ab/abc1234", "main", "train/2026-12-02-av", "feat/fix/a"] {
            assert!(!l.names(other), "{other}");
        }
    }

    #[test]
    fn a_landing_overrides_the_lock_and_an_empty_branch_but_nothing_else() {
        let locked = WorktreeInfo {
            locked: Some("owner=implementer:a".into()),
            ..row().info
        };
        assert_eq!(
            keep_reason(
                &Row {
                    info: locked.clone(),
                    ..row()
                },
                "origin/main",
                true
            ),
            None
        );
        assert!(
            keep_reason(&Row { info: locked, ..row() }, "origin/main", false)
                .unwrap()
                .contains("locked")
        );
        assert_eq!(
            keep_reason(
                &Row {
                    merged: Merged::Empty,
                    ..row()
                },
                "origin/main",
                true
            ),
            None
        );
        for (r, want) in [
            (
                Row {
                    merged: Merged::No,
                    ..row()
                },
                "not merged",
            ),
            (
                Row {
                    dirty: Some(true),
                    ..row()
                },
                "uncommitted",
            ),
            (
                Row {
                    in_use: Some(true),
                    ..row()
                },
                "current folder",
            ),
            (Row { primary: true, ..row() }, "primary"),
        ] {
            assert!(keep_reason(&r, "origin/main", true).unwrap().contains(want), "{want}");
        }
    }
}
