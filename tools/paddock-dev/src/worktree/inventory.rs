//! `list` and `clean`: what each worktree is, and the removal of the ones nobody holds (ADR 0083 §1).
//!
//! `clean` removes only a worktree that is **unlocked**, **merged** into the base, **clean** and **not in use**, and only
//! with `git worktree remove` (never `rm`, never `--force`): git itself refuses a locked or modified worktree, so a
//! mistake in these checks still cannot delete one. Locked ones are listed with their owner note and kept.

use super::expiry::Life;
use super::git::{Folder, Repo, WorkState, WorktreeInfo, git_at, worktrees};
use super::note::{Note, format_utc, now_secs};
use super::ops::{git_failure, owner_failure};
use super::owners::{Entry, OwnerStore};
use super::procs;
use crate::git::Git;
use crate::git_ask::Ancestry;
use paddock_cli::{CliError, Report};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A lock older than this is reported (ADR 0083 D3), never removed.
pub const STALE_LOCK_SECS: u64 = 7 * 24 * 3600;

/// Whether the worktree's work is in the base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merged {
    /// Its commits are in the base.
    Yes,
    /// It has commits the base lacks.
    No,
    /// Its branch is still at the commit it was made from.
    Empty,
    /// Not known, and why (no base, no branch history, a git that did not answer).
    Unknown(String),
}

impl Merged {
    /// The word `list` prints.
    pub fn word(&self) -> &'static str {
        match self {
            Merged::Yes => "yes",
            Merged::No => "no",
            Merged::Empty => "empty",
            Merged::Unknown(_) => "unknown",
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
    /// Uncommitted or untracked files (`Err`: why that is not known).
    pub dirty: Result<bool, String>,
    /// A process has its current folder inside (`Err`: why that is not known here).
    pub in_use: Result<bool, String>,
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
    if w.head.is_empty() {
        return Merged::Unknown("its HEAD is not known".into());
    }
    match git.is_ancestor(&w.head, base).and_then(Ancestry::known) {
        Ok(true) => {}
        Ok(false) => return Merged::No,
        Err(why) => return Merged::Unknown(why),
    }
    let Some(branch) = &w.branch else { return Merged::Yes };
    // A branch made from the base and never committed to is an ancestor of it too: tell it from a merged one by its first
    // reflog entry (the commit it was created at), as worktree.sh tells it by BASE_SHA.
    let log = match git.text(&["reflog", "show", "--format=%H", &format!("refs/heads/{branch}")]) {
        Ok(log) => log,
        Err(e) => return Merged::Unknown(e.to_string()),
    };
    match log.lines().last() {
        None => Merged::Unknown(format!("the branch {branch} has no history")),
        Some(first) if first.trim() == w.head => Merged::Empty,
        Some(_) => Merged::Yes,
    }
}

/// Reads every worktree: git's data, the lock note, the owner map, merged, dirty and in-use.
pub fn rows(repo: &Repo, base: &str, with_in_use: bool) -> Result<Vec<Row>, CliError> {
    rows_with(repo, base, with_in_use.then(procs::process_folders))
}

/// [`rows`] with the process list given (`None`: not looked at, so `in_use` is not known): the one reader the removal functions and their
/// tests share, so a test can state what the machine's process list says instead of depending on the system (ER-62).
fn rows_with(repo: &Repo, base: &str, folders: Option<Result<Vec<PathBuf>, String>>) -> Result<Vec<Row>, CliError> {
    let list = worktrees(repo).map_err(git_failure)?;
    let owners = OwnerStore::open(&repo.common_dir).read().map_err(owner_failure)?;
    let now = now_secs();
    let mut out = Vec::new();
    for (i, w) in list.into_iter().enumerate() {
        let k = w.path.replace('\\', "/");
        let note = w.locked.as_deref().and_then(Note::parse);
        // Elsewhere git would answer for a repository above it, or fail.
        let dirty = if w.folder != Folder::There {
            Err("its checkout is not there".to_string())
        } else {
            git_at(Path::new(&w.path))
                .uncommitted(&[])
                .map(|lines| !lines.is_empty())
                .map_err(|e| e.to_string())
        };
        let in_use = match &folders {
            None => Err("nobody asked".to_string()),
            Some(_) if w.folder == Folder::Gone => Err("its folder is missing".to_string()),
            Some(Err(why)) => Err(why.clone()),
            Some(Ok(f)) => Ok(procs::any_inside(f, &PathBuf::from(&w.path))),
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
        "dirty": r.dirty.as_ref().ok(),
        "unread": match (&r.info.folder, &r.dirty, &r.in_use) {
            (Folder::NotKnown(why), ..) | (Folder::There, Err(why), _) | (Folder::There, _, Err(why)) => Some(why),
            _ => None,
        },
        "in_use": r.in_use.as_ref().ok(),
        // What `git worktree prune` would forget.
        "prunable": matches!(r.info.folder, Folder::Gone | Folder::NoGit),
    })
}

/// `list`: every worktree with branch, lock note, claimed agent, lock age, merged, dirty and in-use.
pub fn list(repo: &Repo, base: &str) -> Result<Report, CliError> {
    let rows = rows(repo, base, true)?;
    let mut text = String::new();
    for r in &rows {
        let state = match r.dirty {
            Ok(true) => "dirty",
            Ok(false) => "clean",
            // conformance: dropped-error — one word in a table; `clean` says why, and so does `unread` in the JSON
            Err(_) => match r.info.folder {
                Folder::Gone => "missing",
                Folder::NoGit => "no-.git",
                _ => "state?",
            },
        };
        let lock = match (&r.info.locked, &r.note) {
            (None, _) => "unlocked".to_string(),
            (Some(_), Some(n)) => format!("locked {}:{}", n.role, n.task),
            (Some(reason), None) => format!("locked ({})", if reason.is_empty() { "no note" } else { reason }),
        };
        let agent = r.owner.as_ref().map_or("-", |e| e.agent_id.as_str());
        let age = r.lock_age.map_or("-".to_string(), |a| format!("{}d", a / 86_400));
        let use_ = match r.in_use {
            Ok(true) => "in-use",
            Ok(false) => "idle",
            // conformance: dropped-error — as above
            Err(_) => "use?",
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
    keep_reason_in(r, base, landed, false)
}

/// [`keep_reason`], where `scratch` says the landing names the worktree as one of the train's sync scratch worktrees
/// ([`Landed::is_scratch`]): those are rebuilt per train, so whether their tip is in the base is no reason to keep them (decision 357);
/// uncommitted work, a commit no remote has (checked by [`clean`]), a stash and a process inside still are.
fn keep_reason_in(r: &Row, base: &str, landed: bool, scratch: bool) -> Option<String> {
    if r.primary {
        return Some("the primary checkout".to_string());
    }
    match &r.info.folder {
        Folder::There => {}
        Folder::Gone => return Some("its folder is missing (git worktree prune)".to_string()),
        Folder::NoGit => {
            return Some(
                "its folder is there, but the `.git` in it is gone, or a file took its place: look at what is there and delete it by hand, then \
                 `git worktree prune`"
                    .to_string(),
            );
        }
        Folder::NotKnown(why) => {
            return Some(format!(
                "whether its checkout is there is not known ({why}); give this user the right to look at it, then run this again"
            ));
        }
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
        match &r.merged {
            _ if landed && scratch => {}
            Merged::Yes => {}
            Merged::No => return Some(format!("not merged into {base}")),
            Merged::Empty if landed => {}
            Merged::Empty => return Some("no commits yet".to_string()),
            Merged::Unknown(why) => return Some(format!("cannot tell whether it is merged into {base}: {why}")),
        }
    }
    match &r.dirty {
        Ok(false) => {}
        Ok(true) => return Some("uncommitted changes".to_string()),
        Err(why) => {
            return Some(format!(
                "whether it has uncommitted changes is not known: {why}; run `git status` in it"
            ));
        }
    }
    match &r.in_use {
        Ok(false) => None,
        Ok(true) => Some("a process has its current folder inside".to_string()),
        Err(why) => Some(format!(
            "whether a process uses it is not known here ({why}). {}",
            super::ops::drop_by_hand(&r.key(), r.info.locked.is_some(), r.owner.is_some())
        )),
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
    /// Whether a worktree on `branch` belongs to the landing: the train, a member, or one of the train's sync scratch branches
    /// ([`Landed::is_scratch`]).
    pub fn names(&self, branch: &str) -> bool {
        branch == self.train || self.members.iter().any(|m| branch == member_branch(m)) || self.is_scratch(branch)
    }

    /// The train's label, the integrator's short name for it: the part after the last `-` of its last path segment
    /// (`train/2026-12-09-bh` is `bh`). `None` when the name has no such part.
    fn label(&self) -> Option<&str> {
        let last = self.train.rsplit('/').next().unwrap_or(&self.train);
        last.rsplit_once('-').map(|(_, l)| l).filter(|l| !l.is_empty())
    }

    /// Whether `branch` is one of the train's sync scratch branches (decision 357): `sync/<member>`, `sync/<member>/<sha>` and
    /// `trial/sync/<member>/<sha>` of a named member, and the integrator's `wip/integrator-<train label>-sync-<n>` worktree branches of
    /// this train. They are rebuilt per train, so the landing drops them whether their member landed or was pulled.
    pub fn is_scratch(&self, branch: &str) -> bool {
        self.members.iter().any(|m| {
            let m = member_branch(m);
            branch == format!("sync/{m}") || branch.starts_with(&format!("sync/{m}/")) || branch.starts_with(&format!("trial/sync/{m}/"))
        }) || self
            .label()
            .is_some_and(|l| branch.starts_with(&format!("wip/integrator-{l}-sync-")))
    }
}

/// The one delete of a local branch. `sha` is the tip read before: git refuses a branch that moved since.
fn delete_branch(repo: &Repo, branch: &str, sha: &str) -> Result<(), String> {
    crate::safe_remove::only_a_tests_own(&repo.common_dir)?;
    let git = repo.git();
    git.text(&["update-ref", "-d", &format!("refs/heads/{branch}"), sha])
        .map(|_| ())
        .map_err(|e| e.stderr.trim().to_string())
}

/// The landing's scratch branches that no worktree has checked out (the worktrees are [`clean`]'s rows): each dropped unless its tip is
/// on no remote branch or a stash names it, which keep it with the reason (decision 357). Two git reads for all of them and one delete
/// each; the delete names the tip read, so git refuses a branch that moved since.
fn clean_scratch_branches(repo: &Repo, l: &Landed, dry_run: bool) -> (Vec<serde_json::Value>, Vec<serde_json::Value>, String) {
    let git = repo.git();
    let (mut removed, mut kept, mut text) = (Vec::new(), Vec::new(), String::new());
    let listed = match git.text(&[
        "for-each-ref",
        "--format=%(refname:short)%00%(objectname)%00%(worktreepath)",
        "refs/heads/sync/",
        "refs/heads/trial/sync/",
        "refs/heads/wip/",
    ]) {
        Ok(t) => t,
        Err(e) => {
            let why = format!("the sync branches could not be listed: {}", e.stderr.trim());
            text.push_str(&format!("keep every sync branch ({why})\n"));
            kept.push(json!({"branch": "*", "reason": why}));
            return (removed, kept, text);
        }
    };
    let found: Vec<(String, String)> = listed
        .lines()
        .filter_map(|line| {
            let mut f = line.split('\0');
            let (b, sha, wt) = (f.next()?, f.next()?, f.next().unwrap_or(""));
            (wt.is_empty() && l.is_scratch(b)).then(|| (b.to_string(), sha.to_string()))
        })
        .collect();
    if found.is_empty() {
        return (removed, kept, text);
    }
    // The tips no remote branch holds: `rev-list` lists every commit reachable from them and from no remote, so a tip is unpushed
    // exactly when it is listed itself.
    let mut args = vec!["rev-list".to_string()];
    args.extend(found.iter().map(|(_, sha)| sha.clone()));
    args.extend(["--not".to_string(), "--remotes".to_string()]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let unpushed = match git.text(&args) {
        Ok(t) => t,
        Err(e) => {
            let why = format!("which commits no remote has could not be read: {}", e.stderr.trim());
            for (b, _) in &found {
                text.push_str(&format!("keep branch {b} ({why})\n"));
                kept.push(json!({"branch": b, "reason": why}));
            }
            return (removed, kept, text);
        }
    };
    let unpushed: std::collections::HashSet<&str> = unpushed.lines().map(str::trim).collect();
    let stashes = stashes(&git);
    // per-item: one `update-ref -d` per branch, each naming the tip read above so git refuses a branch that moved since.
    for (b, sha) in &found {
        let why = if unpushed.contains(sha.as_str()) {
            Some(format!("its tip {} is a commit on no remote branch", &sha[..sha.len().min(9)]))
        } else {
            kept_by_a_stash(&stashes, b)
        };
        if let Some(why) = why {
            text.push_str(&format!("keep branch {b} ({why})\n"));
            kept.push(json!({"branch": b, "reason": why}));
            continue;
        }
        if dry_run {
            text.push_str(&format!("would delete branch {b}\n"));
            removed.push(json!({"branch": b, "sha": sha, "dry_run": true}));
            continue;
        }
        match delete_branch(repo, b, sha) {
            Ok(()) => {
                text.push_str(&format!("deleted branch {b}\n"));
                removed.push(json!({"branch": b, "sha": sha}));
            }
            Err(e) => {
                let why = format!("it could not be deleted: {e}");
                text.push_str(&format!("keep branch {b} ({why})\n"));
                kept.push(json!({"branch": b, "reason": why}));
            }
        }
    }
    (removed, kept, text)
}

/// The landing step is the integrator's own: refuses a train that is still outside the base, and a caller that is another agent than the
/// one that owns the train's worktree (the coordinator, with no agent id, may always run it).
fn authorize_landed(repo: &Repo, base: &str, l: &Landed, rows: &[Row], caller: &super::ops::Caller) -> Result<(), CliError> {
    let git = repo.git();
    // A train whose branch is gone was dropped by an earlier call of this command (it keeps the members that stayed): each
    // worktree's own tip must still be in the base, which `keep_reason` checks for every one of them.
    let unknown = |why: String| {
        CliError::failure(format!(
            "Whether the train {} is in {base} is not known: {why}. Nothing was dropped.",
            l.train
        ))
        .with_hint("Fetch (`git fetch origin`), then run it again.")
    };
    let mut tip = git.commit_id(&format!("refs/heads/{}", l.train)).map_err(unknown)?;
    if tip.is_none() {
        tip = git.commit_id(&format!("refs/remotes/origin/{}", l.train)).map_err(unknown)?;
    }
    if let Some(tip) = tip
        && !git.is_ancestor(&tip, base).and_then(Ancestry::known).map_err(unknown)?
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

/// The subjects of all stashes, or why git could not list them.
fn stashes(git: &Git<'_>) -> Result<String, String> {
    // Asked first: `stash list` prints an empty list for a ref whose file is damaged.
    match git.object_id("refs/stash")? {
        Some(_) => git.text(&["stash", "list", "--format=%gs"]).map_err(String::from),
        None => Ok(String::new()),
    }
}

/// Why the stashes `listed` keep the worktree of `branch`: one names it (git writes `WIP on <branch>:` or `On <branch>:`), so its work is in
/// no commit, or it is not known whether one does.
fn kept_by_a_stash(listed: &Result<String, String>, branch: &str) -> Option<String> {
    let names = |l: &str| l.starts_with(&format!("WIP on {branch}:")) || l.starts_with(&format!("On {branch}:"));
    match listed {
        Ok(subjects) if subjects.lines().any(names) => Some(format!("a stash names branch {branch} (its work is in no commit)")),
        Ok(_) => None,
        Err(why) => Some(format!("whether a stash holds its work is not known: {why}")),
    }
}

/// `clean`: removes the worktrees [`keep_reason`] frees, with their merged branch. With `landed`, only the worktrees that landing
/// names are looked at, and a lock does not keep them (git still unlocks and removes without `--force`, and puts the lock back
/// when it refuses). `env`: where the folder of the kept build folders is asked for.
pub fn clean(
    repo: &Repo,
    base: &str,
    dry_run: bool,
    landed: Option<&Landed>,
    caller: &super::ops::Caller,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Report, CliError> {
    clean_in(repo, base, dry_run, landed, caller, procs::process_folders(), env)
}

/// [`clean`] with the process list given. Where it is an error (Windows: no list exists) every worktree is kept, by design.
fn clean_in(
    repo: &Repo,
    base: &str,
    dry_run: bool,
    landed: Option<&Landed>,
    caller: &super::ops::Caller,
    folders: Result<Vec<PathBuf>, String>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Report, CliError> {
    let rows = rows_with(repo, base, Some(folders))?;
    if let Some(l) = landed {
        authorize_landed(repo, base, l, &rows, caller)?;
    }
    clean_rows(repo, base, dry_run, landed, &rows, env)
}

fn clean_rows(
    repo: &Repo,
    base: &str,
    dry_run: bool,
    landed: Option<&Landed>,
    rows: &[Row],
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Report, CliError> {
    let store = OwnerStore::open(&repo.common_dir);
    let (mut removed, mut kept) = (Vec::new(), Vec::new());
    let mut text = String::new();
    for r in rows
        .iter()
        .filter(|r| !r.primary)
        .filter(|r| landed.is_none_or(|l| r.info.branch.as_deref().is_some_and(|b| l.names(b))))
    {
        let k = r.key();
        // A landing slot is kept by design and never expires by the age of its lock (the next landing reuses it); a `merge ready-check` lane
        // expires like any worktree (user decision 380). A run that holds either keeps it: `pool::remove` takes the lock for the removal.
        if crate::kept_folders::lanes::land_slot_index(Path::new(&k)).is_some() && landed.is_none() {
            text.push_str(&format!(
                "keep {k} (a landing slot is kept by design; `worktree drop` removes it)\n"
            ));
            kept.push(json!({"path": k, "reason": "a landing slot is kept by design"}));
            continue;
        }
        let scratch = landed.is_some_and(|l| r.info.branch.as_deref().is_some_and(|b| l.is_scratch(b)));
        let why = match keep_reason_in(r, base, landed.is_some(), scratch) {
            Some(w) if w == "uncommitted changes" => Some(match WorkState::of(Path::new(&k)) {
                Ok(s) if !s.uncommitted().is_empty() => format!("uncommitted changes ({})", s.uncommitted()),
                Ok(_) => w,
                // conformance: dropped-error — it stays either way, and only the names of the files are missing
                Err(_) => w,
            }),
            Some(w) => Some(w),
            // Merged into the base is not pushed when the base is a local branch: a commit no remote has stays. For a released lock this
            // is the whole "pushed" test (HEAD is on some remote branch, user decision 380).
            None => match WorkState::of(Path::new(&k)) {
                Ok(s) if s.unpushed > 0 => Some(format!("{} commit(s) on no remote branch", s.unpushed)),
                Ok(_) => r.info.branch.as_deref().and_then(|b| kept_by_a_stash(&stashes(&repo.git()), b)),
                Err(e) => Some(format!("its state is unknown: {}", e.stderr.trim())),
            },
        };
        if let Some(why) = why {
            text.push_str(&format!("keep {k} ({why})\n"));
            kept.push(json!({"path": k, "reason": why}));
            continue;
        }
        if dry_run {
            if let Err(why) = crate::safe_remove::hidden_work(Path::new(&k)) {
                text.push_str(&format!("keep {k} ({why})\n"));
                kept.push(json!({"path": k, "reason": why}));
                continue;
            }
            let (kept_text, kept_data) = super::ops::evict_kept(repo, &k, true, env);
            let released = r.life.filter(|l| landed.is_none() && l.releasable()).map(Life::describe);
            text.push_str(&format!(
                "would remove {k}{}{}{kept_text}\n",
                r.info.branch.as_ref().map_or(String::new(), |b| format!(", branch {b}")),
                released.as_ref().map_or(String::new(), |w| format!(" (lock released: {w})"))
            ));
            removed.push(json!({"path": k, "branch": r.info.branch, "dry_run": true, "evicted": kept_data, "lock_released": released}));
            continue;
        }
        // No --force: git refuses what is modified. A locked worktree reaches here only when its landing named it or its owner is released:
        // the one removal lifts the lock, removes, and puts the lock back when git refuses; it holds a lane's or slot's lock throughout.
        // The returned lock is held until this iteration ends, past the eviction of the kept build folders below.
        let _lane = match super::pool::remove(repo, &k, r.info.locked.as_deref()) {
            Ok(held) => held,
            Err(super::pool::Kept(why)) => {
                text.push_str(&format!("keep {k} ({why})\n"));
                kept.push(json!({"path": k, "reason": why}));
                continue;
            }
        };
        let owner_note = store.forget(&k).map_or(String::new(), |why| format!("\n{why}"));
        let (kept_text, kept_data) = super::ops::evict_kept(repo, &k, false, env);
        let mut branch_note = String::new();
        if let Some(b) = &r.info.branch {
            // The tip is an ancestor of the base, or (a sync scratch branch) a remote has it, so no commit is lost; naming the
            // snapshot head makes git refuse if the branch moved since (`branch -d` would compare with the primary's HEAD instead).
            match delete_branch(repo, b, &r.info.head) {
                Ok(()) => branch_note = format!(", branch {b}"),
                Err(e) => branch_note = format!(", branch {b} kept ({e})"),
            }
        }
        let released = match r.life {
            Some(l) if landed.is_none() && l.releasable() => Some(l.describe()),
            _ => None,
        };
        text.push_str(&format!(
            "removed {k}{branch_note}{}{owner_note}{kept_text}\n",
            released.as_ref().map_or(String::new(), |w| format!(" (lock released: {w})"))
        ));
        removed.push(json!({"path": k, "branch": r.info.branch, "evicted": kept_data, "lock_released": released}));
    }
    // The landing's sync branches that no worktree holds (decision 357): after the worktrees, whose branches went with them.
    let (removed_branches, kept_branches) = match landed {
        Some(l) => {
            let (r, k, t) = clean_scratch_branches(repo, l, dry_run);
            text.push_str(&t);
            (r, k)
        }
        None => (Vec::new(), Vec::new()),
    };
    Ok(Report::new(
        json!({"base": base, "dry_run": dry_run, "landed": landed.map(|l| l.train.clone()), "removed": removed, "kept": kept,
               "removed_branches": removed_branches, "kept_branches": kept_branches}),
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
                folder: Folder::There,
            },
            primary: false,
            note: None,
            owner: None,
            lock_age: None,
            merged: Merged::Yes,
            dirty: Ok(false),
            in_use: Ok(false),
            life: None,
        }
    }

    #[test]
    fn an_idle_clean_merged_unlocked_worktree_is_the_only_one_removed() {
        assert_eq!(keep_reason(&row(), "origin/main", false), None);
    }

    #[test]
    fn where_other_processes_cannot_be_read_everything_is_kept() {
        // The Windows branch: `process_folders` is an error there, so `in_use` is not known for every row.
        let r = Row {
            in_use: Err("no list".into()),
            ..row()
        };
        assert!(keep_reason(&r, "origin/main", false).unwrap().contains("not known here (no list)"));
        assert!(
            keep_reason(&Row { in_use: Ok(true), ..row() }, "origin/main", false)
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
                        folder: Folder::Gone,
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
                    merged: Merged::Unknown("no base".into()),
                    ..row()
                },
                "cannot tell",
            ),
            (Row { dirty: Ok(true), ..row() }, "uncommitted"),
            (
                Row {
                    dirty: Err("git said no".into()),
                    ..row()
                },
                "uncommitted changes is not known: git said no",
            ),
            (
                Row {
                    dirty: Err("git said no".into()),
                    info: WorktreeInfo {
                        folder: Folder::NotKnown("no rights".into()),
                        ..row().info
                    },
                    ..row()
                },
                "is there is not known (no rights)",
            ),
            (
                Row {
                    dirty: Err("git said no".into()),
                    info: WorktreeInfo {
                        folder: Folder::NoGit,
                        ..row().info
                    },
                    ..row()
                },
                "`.git` in it is gone",
            ),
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
        for other in [
            "fix/ab",
            "sync/fix/ab/abc1234",
            "main",
            "train/2026-12-02-av",
            "feat/fix/a",
            "wip/integrator-av-sync-m1",
            "wip/integrator-au-other",
        ] {
            assert!(!l.names(other), "{other}");
        }
    }

    /// Decision 357: the train's sync scratch branches are its members' `sync/` and `trial/sync/` ones and the integrator's
    /// `wip/integrator-<label>-sync-*` ones of this train; a member's own branch and the train are named but are not scratch.
    #[test]
    fn the_scratch_branches_are_the_sync_ones_of_named_members_and_this_trains_integrator_ones() {
        let l = Landed {
            train: "train/2026-12-02-au".into(),
            members: vec!["fix/a".into()],
        };
        for scratch in [
            "sync/fix/a",
            "sync/fix/a/abc1234",
            "trial/sync/fix/a/abc1234",
            "wip/integrator-au-sync-m7",
        ] {
            assert!(l.is_scratch(scratch) && l.names(scratch), "{scratch}");
        }
        for not in [
            "fix/a",
            "train/2026-12-02-au",
            "wip/integrator-av-sync-m7",
            "sync/fix/b",
            "wip/integrator-au-x",
        ] {
            assert!(!l.is_scratch(not), "{not}");
        }
        let unlabelled = Landed {
            train: "train".into(),
            members: Vec::new(),
        };
        assert!(!unlabelled.is_scratch("wip/integrator--sync-m1") && !unlabelled.is_scratch("wip/integrator-train-sync-m1"));
    }

    /// Decision 357: a landing drops a scratch worktree that is not in the base, but nothing else that is not.
    #[test]
    fn a_scratch_worktree_goes_unmerged_but_still_stays_dirty_or_busy() {
        for merged in [Merged::No, Merged::Unknown("no base".into()), Merged::Empty] {
            let r = Row {
                merged: merged.clone(),
                ..row()
            };
            assert_eq!(keep_reason_in(&r, "origin/main", true, true), None);
            // Control: a member's own worktree that is not in the base stays (an empty one never did: decision 235).
            assert_eq!(
                keep_reason_in(&r, "origin/main", true, false).is_some(),
                merged != Merged::Empty,
                "control: a member's own worktree stays"
            );
        }
        let dirty = Row {
            merged: Merged::No,
            dirty: Ok(true),
            ..row()
        };
        assert!(keep_reason_in(&dirty, "origin/main", true, true).unwrap().contains("uncommitted"));
        let busy = Row { in_use: Ok(true), ..row() };
        assert!(keep_reason_in(&busy, "origin/main", true, true).unwrap().contains("current folder"));
        assert!(
            keep_reason_in(
                &Row {
                    merged: Merged::No,
                    ..row()
                },
                "origin/main",
                false,
                true
            )
            .is_some(),
            "outside a landing nothing is scratch"
        );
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
            (Row { dirty: Ok(true), ..row() }, "uncommitted"),
            (Row { in_use: Ok(true), ..row() }, "current folder"),
            (Row { primary: true, ..row() }, "primary"),
        ] {
            assert!(keep_reason(&r, "origin/main", true).unwrap().contains(want), "{want}");
        }
    }

    /// A repository with one commit and a merged, clean, unlocked worktree called `name`.
    fn repo_with_worktree(name: &str) -> (tempfile::TempDir, Repo, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let main = d.path().join("main");
        std::fs::create_dir_all(&main).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let out = crate::git_env::git().args(args).current_dir(dir).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["config", "user.name", "t"]);
        git(&main, &["config", "user.email", "t@example.invalid"]);
        git(&main, &["config", "commit.gpgsign", "false"]);
        // `worktree clean` reads the checkout with a scrubbed git (no global configuration): with the machine's `core.autocrlf=true` the
        // checkout holds CRLF files that reader sees as changed and keeps (run 11260), so this fixture says its own line-ending rule.
        git(&main, &["config", "core.autocrlf", "false"]);
        std::fs::write(main.join("a.txt"), "x\n").unwrap();
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-q", "-m", "chore: base"]);
        // a remote that has the commit, so "no commit is lost" holds for a removal
        let bare = d.path().join("origin.git");
        git(d.path(), &["init", "-q", "--bare", bare.to_str().unwrap()]);
        git(&main, &["remote", "add", "origin", bare.to_str().unwrap()]);
        git(&main, &["push", "-q", "origin", "main"]);
        git(&main, &["fetch", "-q", "origin"]);
        let wt = d.path().join("wt").join(name);
        std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
        git(&main, &["worktree", "add", "--detach", "-q", wt.to_str().unwrap(), "HEAD"]);
        let repo = Repo::discover(&main).unwrap();
        (d, repo, wt)
    }

    /// git's own refusal is the second barrier in front of the only copy of a new file, and this setting in the repository takes it away.
    #[test]
    fn a_setting_of_the_repository_opens_no_way_past_gits_own_refusal() {
        let (_d, repo, wt) = repo_with_worktree("other");
        std::fs::write(wt.join("only-here.txt"), "x").unwrap();
        repo.git().text(&["config", "status.showUntrackedFiles", "no"]).unwrap();
        // Our own question comes first and names it. Git's refusal is asked by itself, as the removal asks it.
        let Err(super::super::pool::Kept(why)) = super::super::pool::remove(&repo, wt.to_str().unwrap(), None) else {
            panic!("the worktree is gone");
        };
        assert!(why.contains("only-here.txt"), "{why}");
        let why = repo
            .git()
            .text(&["worktree", "remove", wt.to_str().unwrap()])
            .unwrap_err()
            .to_string();
        assert!(why.contains("contains modified or untracked files"), "{why}");
        assert!(wt.join("only-here.txt").try_exists().unwrap());
    }

    fn caller() -> super::super::ops::Caller {
        super::super::ops::Caller { agent: None }
    }

    /// Class fix (P1-2): the one removal takes the pool lock: a held landing slot or ready-check lane is kept whatever its lock note says; an
    /// idle landing slot is kept by design; an idle lane whose old git lock names no session expires like any worktree (decision 380).
    /// No repository is there, so nothing could go even without the barrier.
    #[test]
    fn a_unit_test_deletes_no_branch_of_a_real_repository() {
        let outside = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let repo = Repo {
            common_dir: outside.join(".git"),
            primary: outside,
            look: None,
        };
        let said = delete_branch(&repo, "sync/a", "0").unwrap_err();
        assert!(said.contains("is outside the temp folder"), "{said}");
    }

    /// What `list` and `clean` say of the worktree, and what every reader of the list gets.
    #[cfg(unix)]
    fn said_of_the_worktree(repo: &Repo) -> (Folder, String, String) {
        let folder = worktrees(repo).unwrap()[1].folder.clone();
        let text = clean_in(repo, "HEAD", false, None, &caller(), Ok(Vec::new()), &|_| None)
            .unwrap()
            .text;
        (folder, list(repo, "HEAD").unwrap().text, text)
    }

    /// A look that failed is not "missing", though git calls it so too: the list and `clean` say that it is not known, and `clean` keeps it. A
    /// link to itself can be followed by nobody, root included. The controls are a folder that is gone and one without its `.git`.
    #[cfg(unix)]
    #[test]
    fn a_worktree_that_cannot_be_looked_at_is_not_a_missing_one() {
        let (_d, repo, wt) = repo_with_worktree("other");
        std::fs::remove_file(wt.join(".git")).unwrap();
        let (folder, list, clean) = said_of_the_worktree(&repo);
        assert_eq!(folder, Folder::NoGit);
        assert!(
            list.contains("no-.git") && clean.contains("the `.git` in it is gone"),
            "{list}{clean}"
        );
        crate::safe_remove::delete_folder(&wt).unwrap();
        let (folder, list, clean) = said_of_the_worktree(&repo);
        assert_eq!(folder, Folder::Gone);
        assert!(list.contains("missing") && clean.contains("its folder is missing"), "{list}{clean}");
        std::fs::write(&wt, "somebody's file").unwrap();
        let (folder, list, clean) = said_of_the_worktree(&repo);
        assert_eq!(folder, Folder::NoGit);
        assert!(list.contains("no-.git") && clean.contains("a file took its place"), "{list}{clean}");
        assert!(super::super::pool::remove(&repo, wt.to_str().unwrap(), None).is_err());
        assert_eq!(std::fs::read_to_string(&wt).unwrap(), "somebody's file", "it is not ours");
        std::fs::remove_file(&wt).unwrap();
        std::os::unix::fs::symlink(&wt, &wt).unwrap();
        let (folder, list, clean) = said_of_the_worktree(&repo);
        assert!(matches!(folder, Folder::NotKnown(_)), "{folder:?}");
        assert!(
            clean.contains("is there is not known") && !format!("{list}{clean}").contains("missing"),
            "{list}{clean}"
        );
    }

    /// Follows the steps that `said` prints between its backticks.
    fn follow(repo: &Repo, said: &str) {
        let coordinator = caller();
        let steps: Vec<&str> = said.split('`').skip(1).step_by(2).collect();
        assert!(!steps.is_empty(), "{said}");
        for step in steps {
            let words: Vec<&str> = step.split(' ').collect();
            let path = Path::new(words.last().unwrap().trim_matches('\''));
            let env = |_: &str| None;
            let done = match words[..words.len() - 1] {
                ["git", "worktree", "lock"] => {
                    repo.git().text(&["worktree", "lock", path.to_str().unwrap()]).unwrap();
                    continue;
                }
                ["./dev", "worktree", "reassign"] => super::super::ops::reassign(repo, &coordinator, path),
                ["./dev", "worktree", "claim", "--agent", me] => {
                    super::super::ops::claim(repo, &super::super::ops::Caller::resolve(Some(me), None, &env).unwrap(), path)
                }
                ["./dev", "worktree", "drop", "--agent", me] => super::super::ops::drop_own(
                    repo,
                    &super::super::ops::Caller::resolve(Some(me), None, &env).unwrap(),
                    path,
                    &super::super::ops::DropOptions {
                        kept_in: None,
                        dry_run: false,
                    },
                    &env,
                ),
                _ => panic!("nobody has tried `{step}`"),
            };
            if let Err(why) = done {
                panic!("`{step}` does not work: {why}");
            }
        }
    }

    /// Nobody can tell whether a program works in it: `clean` keeps it, and the steps it names work for a worktree without a lock, for one
    /// whose lock has expired, and for one that somebody had claimed. Each has the control that goes with a list.
    #[test]
    fn clean_keeps_a_worktree_without_a_list_of_the_programs_and_its_next_step_works() {
        let expired = "owner=builder:x; branch=detached; base=abc; created=2026-01-01T00:00:00Z; by=coordinator";
        for (locked, claimed) in [(false, false), (true, false), (true, true), (false, true)] {
            for list in [false, true] {
                let (_d, repo, wt) = repo_with_worktree("other");
                let k = wt.to_str().unwrap();
                if locked || claimed {
                    repo.git().text(&["worktree", "lock", "--reason", expired, k]).unwrap();
                }
                if claimed {
                    let env = |_: &str| None;
                    let gone = super::super::ops::Caller::resolve(Some("gone"), None, &env).unwrap();
                    super::super::ops::claim(&repo, &gone, &wt).unwrap();
                }
                if !locked && claimed {
                    repo.git().text(&["worktree", "unlock", k]).unwrap();
                }
                let folders = if list { Ok(Vec::new()) } else { Err("no list".to_string()) };
                let text = clean_in(&repo, "HEAD", false, None, &caller(), folders, &|_| None).unwrap().text;
                assert_eq!(wt.try_exists().unwrap(), !list, "locked {locked}, claimed {claimed}: {text}");
                if !list {
                    assert!(text.contains("(no list)") && !text.contains("worktree remove"), "{text}");
                    follow(&repo, &text);
                    assert!(!wt.try_exists().unwrap(), "{text}");
                }
            }
        }
    }

    /// `clean` and `drop` take the kept build folders from the dev-targets folder that their caller names, never from the process's own.
    #[test]
    fn a_removed_worktrees_build_folders_go_from_the_folder_that_the_caller_names() {
        use super::super::ops::{Caller, DropOptions, claim, drop_own};
        for dropped in [false, true] {
            let (d, repo, wt) = repo_with_worktree("other");
            let targets = d.path().join("dt");
            let kept = targets.join(format!("{}-crates", crate::kept_folders::worktree_key(&wt)));
            crate::kept_folders::record_owner(&kept, "dev:build", &wt).unwrap();
            let env = |k: &str| (k == crate::places::DEV_TARGETS_ENV).then(|| targets.to_str().unwrap().to_string());
            let said = if dropped {
                repo.git().text(&["worktree", "lock", wt.to_str().unwrap()]).unwrap();
                let me = Caller::resolve(Some("me"), None, &|_| None).unwrap();
                claim(&repo, &me, &wt).unwrap();
                let opts = DropOptions {
                    kept_in: None,
                    dry_run: false,
                };
                drop_own(&repo, &me, &wt, &opts, &env).unwrap()
            } else {
                clean_in(&repo, "HEAD", false, None, &caller(), Ok(Vec::new()), &env).unwrap()
            };
            assert!(!wt.try_exists().unwrap(), "{}", said.text);
            assert!(said.text.contains("-crates"), "{}", said.text);
            // Without a list of the programs (Windows) nobody can tell whether one works in it: it stays, and the line says so.
            match procs::process_folders() {
                Ok(_) => assert!(!kept.try_exists().unwrap(), "dropped {dropped}: {}", said.text),
                Err(why) => assert!(kept.try_exists().unwrap() && said.text.contains(&why), "{}\n{why}", said.text),
            }
        }
    }

    /// A commit that no remote has stays, whatever a person does with the steps.
    #[test]
    fn the_steps_for_a_worktree_that_nobody_can_look_into_lose_no_commit() {
        let (_d, repo, wt) = repo_with_worktree("other");
        let git = crate::git_env::git()
            .args(["-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "chore: mine"])
            .current_dir(&wt)
            .output()
            .unwrap();
        assert!(git.status.success(), "{git:?}");
        let steps = super::super::ops::drop_by_hand(wt.to_str().unwrap(), false, false);
        let followed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| follow(&repo, &steps)));
        assert!(followed.is_err() && wt.try_exists().unwrap());
    }

    /// A state that git can't tell is not a clean one. A folder stands in the index's place, so `git status` fails.
    #[test]
    fn a_worktree_whose_state_git_cannot_tell_has_no_clean_row() {
        let (_d, repo, wt) = repo_with_worktree("other");
        let index = repo.common_dir.join("worktrees/other/index");
        std::fs::remove_file(&index).unwrap();
        std::fs::create_dir(&index).unwrap();
        let rows = rows_with(&repo, "HEAD", Some(Ok(Vec::new()))).unwrap();
        assert!(rows[1].dirty.is_err(), "{:?}", rows[1].dirty);
        let text = clean_in(&repo, "HEAD", false, None, &caller(), Ok(Vec::new()), &|_| None)
            .unwrap()
            .text;
        assert!(
            wt.try_exists().unwrap() && text.contains("uncommitted changes is not known"),
            "{text}"
        );
    }

    /// The owner list breaks after `clean` has read it: the worktree goes, and the line says that its entry stays.
    #[test]
    fn an_owner_entry_that_cannot_be_dropped_is_said() {
        let (_d, repo, wt) = repo_with_worktree("other");
        let rows = rows_with(&repo, "HEAD", Some(Ok(Vec::new()))).unwrap();
        std::fs::write(repo.common_dir.join("paddock-worktree-owners.json"), "{").unwrap();
        assert!(OwnerStore::open(&repo.common_dir).read().is_err(), "the look fails here");
        let text = clean_rows(&repo, "HEAD", false, None, &rows, &|_| None).unwrap().text;
        assert!(!wt.try_exists().unwrap());
        assert!(
            text.contains("removed ") && text.contains("its owner-map entry could not be dropped"),
            "{text}"
        );
    }

    /// Git answered when the list was made and can't any more right before the removal.
    #[test]
    fn a_worktree_whose_commits_cannot_be_asked_about_before_the_removal_stays() {
        let (_d, repo, wt) = repo_with_worktree("other");
        let rows = rows_with(&repo, "HEAD", Some(Ok(Vec::new()))).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: nowhere\n").unwrap();
        let text = clean_rows(&repo, "HEAD", false, None, &rows, &|_| None).unwrap().text;
        assert!(wt.try_exists().unwrap());
        assert!(text.contains("keep ") && text.contains("its state is unknown"), "{text}");
    }

    /// The same with lost rights, on the worktree itself (git then calls it prunable, for it cannot see the `.git` in it) and on the folder
    /// around it.
    #[cfg(unix)]
    #[test]
    fn a_worktree_without_the_right_to_look_into_it_is_not_a_missing_one() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let (_d, repo, wt) = repo_with_worktree("other");
        for (shut, mode) in [(wt.as_path(), 0o000), (wt.parent().unwrap(), 0o600)] {
            let rights = paddock_testkit::shut_folder(shut, mode);
            let (folder, list, clean) = said_of_the_worktree(&repo);
            // The one removal asks before git does: git would forget the worktree and leave its folder.
            let kept = super::super::pool::remove(&repo, wt.to_str().unwrap(), None).err();
            drop(rights);
            assert!(matches!(folder, Folder::NotKnown(_)), "{folder:?}");
            assert!(
                clean.contains("is there is not known") && !format!("{list}{clean}").contains("missing"),
                "{list}{clean}"
            );
            assert!(kept.is_some_and(|k| k.0.contains("is not known")), "{}", shut.display());
            assert_eq!(worktrees(&repo).unwrap()[1].folder, Folder::There);
        }
    }

    /// Whether a run holds a slot that cannot be looked at is not known, and the one removal stops there: it asks git nothing.
    #[cfg(unix)]
    #[test]
    fn a_slot_that_cannot_be_looked_at_counts_as_held() {
        let (_d, repo, wt) = repo_with_worktree("land-1");
        crate::safe_remove::delete_folder(&wt).unwrap();
        std::os::unix::fs::symlink(&wt, &wt).unwrap();
        let Err(kept) = super::super::pool::remove(&repo, wt.to_str().unwrap(), None) else {
            panic!("it was removed");
        };
        assert!(kept.0.contains("whether a run holds it is not known"), "{}", kept.0);
    }

    /// The pool makes nothing where it could not look: the folder may be a worktree in use.
    #[cfg(unix)]
    #[test]
    fn the_pool_takes_no_worktree_that_it_cannot_look_at() {
        let (_d, repo, wt) = repo_with_worktree("other");
        std::fs::remove_file(wt.join(".git")).unwrap();
        std::os::unix::fs::symlink(wt.join(".git"), wt.join(".git")).unwrap();
        let (root, lock) = (wt.parent().unwrap(), wt.with_extension("lock"));
        let taken = super::super::pool::take(&repo, root, "other", &lock, "test", "HEAD", &mut || panic!("it is made"));
        let Err(why) = taken else { panic!("it was taken") };
        assert!(why.contains("whether other is a worktree is not known"), "{why}");
    }

    #[test]
    fn a_held_slot_or_lane_is_never_removed_an_idle_slot_is_kept_and_an_idle_lane_expires() {
        let hold = |path: PathBuf| match paddock_proc::InstanceLock::claim(&path).unwrap() {
            paddock_proc::Claim::Acquired(l) => l,
            _ => panic!("the lock was not free"),
        };
        let old_lock = |repo: &Repo, wt: &Path| {
            // a git lock with a time long ago and no session: `clean` would release it
            let reason = "owner=land:test; branch=detached; base=abc; created=2026-01-01T00:00:00Z; by=coordinator";
            repo.git()
                .text(&["worktree", "lock", "--reason", reason, wt.to_str().unwrap()])
                .unwrap();
        };
        // a held landing slot, with an old lock
        let (_d, repo, wt) = repo_with_worktree("land-1");
        old_lock(&repo, &wt);
        let lock = crate::kept_folders::lanes::land_lock_path(&repo, 1);
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        let held = hold(lock);
        let clean_free = |repo: &Repo| clean_in(repo, "HEAD", false, None, &caller(), Ok(Vec::new()), &|_| None).unwrap();
        let report = clean_free(&repo);
        assert!(wt.try_exists().unwrap(), "a held slot stays: {}", report.text);
        drop(held);
        let report = clean_free(&repo);
        assert!(
            wt.try_exists().unwrap(),
            "an idle slot never expires by the age of its lock: {}",
            report.text
        );
        assert!(report.text.contains("kept by design"), "{}", report.text);
        // a held lane with an old lock is kept; the same lane idle expires
        let (_d2, repo2, lane) = repo_with_worktree("ready-check-lane-1");
        old_lock(&repo2, &lane);
        let lane_lock = crate::kept_folders::lanes::lock_path(&repo2, 1);
        std::fs::create_dir_all(lane_lock.parent().unwrap()).unwrap();
        let held = hold(lane_lock);
        let report = clean_free(&repo2);
        assert!(lane.try_exists().unwrap(), "a held lane stays: {}", report.text);
        drop(held);
        // The controls name the process list (nobody has a folder inside), so they hold on every system, Windows included.
        let report = clean_free(&repo2);
        assert!(
            !lane.try_exists().unwrap(),
            "the control: an idle lane with a released lock expires: {}",
            report.text
        );
        // the control: a worktree of another name is removed by `clean`
        let (_d3, repo3, wt3) = repo_with_worktree("other");
        let report = clean_in(&repo3, "HEAD", false, None, &caller(), Ok(Vec::new()), &|_| None).unwrap();
        assert!(
            !wt3.try_exists().unwrap(),
            "the control: an idle merged worktree of another name goes: {}",
            report.text
        );
    }
}
