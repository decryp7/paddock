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
    rows_with(repo, base, with_in_use.then(procs::process_folders))
}

/// [`rows`] with the process list given (`None`: not looked at, so `in_use` is `None`): the one reader the removal functions and their
/// tests share, so a test can state what the machine's process list says instead of depending on the system (ER-62).
fn rows_with(repo: &Repo, base: &str, folders: Option<Result<Vec<PathBuf>, String>>) -> Result<Vec<Row>, CliError> {
    let list = worktrees(repo).map_err(git_failure)?;
    let owners = OwnerStore::open(&repo.common_dir).read().map_err(owner_failure)?;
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
        // per-item: one process look and a few file reads per locked worktree, no walk (the owners differ per row); a removal walks.
        let life = super::expiry::lock_life_by_marks(&w, now);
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
    keep_reason_in(r, base, landed, false)
}

/// [`keep_reason`], where `scratch` says the landing names the worktree as one of the train's sync scratch worktrees
/// ([`Landed::is_scratch`]): those are rebuilt per train, so whether their tip is in the base is no reason to keep them (decision 357);
/// uncommitted work, a commit no remote has (checked by [`clean`]), a stash and a process inside still are.
fn keep_reason_in(r: &Row, base: &str, landed: bool, scratch: bool) -> Option<String> {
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
            _ if landed && scratch => {}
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
    let stashes = git.text(&["stash", "list", "--format=%gs"]).unwrap_or_default();
    // per-item: one `update-ref -d` per branch, each naming the tip read above so git refuses a branch that moved since.
    for (b, sha) in &found {
        let why = if unpushed.contains(sha.as_str()) {
            Some(format!("its tip {} is a commit on no remote branch", &sha[..sha.len().min(9)]))
        } else if stashes
            .lines()
            .any(|s| s.starts_with(&format!("WIP on {b}:")) || s.starts_with(&format!("On {b}:")))
        {
            Some(format!("a stash names branch {b} (its work is in no commit)"))
        } else {
            None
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
        match git.text(&["update-ref", "-d", &format!("refs/heads/{b}"), sha]) {
            Ok(_) => {
                text.push_str(&format!("deleted branch {b}\n"));
                removed.push(json!({"branch": b, "sha": sha}));
            }
            Err(e) => {
                let why = format!("git would not delete it: {}", e.stderr.trim());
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
pub(crate) fn stash_names(repo: &Repo, branch: &str) -> bool {
    let subjects = repo.git().text(&["stash", "list", "--format=%gs"]).unwrap_or_default();
    subjects
        .lines()
        .any(|l| l.starts_with(&format!("WIP on {branch}:")) || l.starts_with(&format!("On {branch}:")))
}

/// `clean`: removes the worktrees [`keep_reason`] frees, with their merged branch. With `landed`, only the worktrees that landing
/// names are looked at, and a lock does not keep them (git still unlocks and removes without `--force`, and puts the lock back
/// when it refuses).
pub fn clean(repo: &Repo, base: &str, dry_run: bool, landed: Option<&Landed>, caller: &super::ops::Caller) -> Result<Report, CliError> {
    clean_in(repo, base, dry_run, landed, caller, procs::process_folders())
}

/// [`clean`] with the process list given. Where it is an error (Windows: no list exists) every worktree is kept, by design.
fn clean_in(
    repo: &Repo,
    base: &str,
    dry_run: bool,
    landed: Option<&Landed>,
    caller: &super::ops::Caller,
    folders: Result<Vec<PathBuf>, String>,
) -> Result<Report, CliError> {
    let rows = rows_with(repo, base, Some(folders.clone()))?;
    if let Some(l) = landed {
        authorize_landed(repo, base, l, &rows, caller)?;
    }
    clean_rows(repo, base, dry_run, landed, false, &rows, &folders)
}

/// Only the locked worktrees whose owner is released ([`Life::releasable`]), under the same checks as every removal: what `disk clean`
/// runs before it looks at folders (user decision 380), so the self-clean frees the locks nobody holds any more.
///
/// Where the process list cannot be read (Windows) nothing is removed, so the lanes and landing folders there are cleaned by hand; `land`
/// and the ready-check lanes run on the Mac today.
pub fn release_expired(repo: &Repo, base: &str, dry_run: bool) -> Result<Report, CliError> {
    release_expired_in(repo, base, dry_run, procs::process_folders())
}

/// [`release_expired`] with the process list given.
fn release_expired_in(repo: &Repo, base: &str, dry_run: bool, folders: Result<Vec<PathBuf>, String>) -> Result<Report, CliError> {
    let rows = rows_with(repo, base, Some(folders.clone()))?;
    clean_rows(repo, base, dry_run, None, true, &rows, &folders)
}

fn clean_rows(
    repo: &Repo,
    base: &str,
    dry_run: bool,
    landed: Option<&Landed>,
    only_expired: bool,
    rows: &[Row],
    folders: &Result<Vec<PathBuf>, String>,
) -> Result<Report, CliError> {
    let (mut removed, mut kept) = (Vec::new(), Vec::new());
    let mut text = String::new();
    for r in rows
        .iter()
        .filter(|r| !r.primary)
        .filter(|r| landed.is_none_or(|l| r.info.branch.as_deref().is_some_and(|b| l.names(b))))
        .filter(|r| !only_expired || (r.info.locked.is_some() && r.life.is_some_and(Life::releasable)))
    {
        let k = r.key();
        // A landing slot is kept by design and never expires by the age of its lock (the next landing reuses it); a `merge ready-check` lane
        // expires like any worktree (user decision 380). A run that holds either keeps it: `pool::remove` takes the lock for the removal.
        // The landing's own checkout is the same thing as a slot, known by the owner its lock names.
        let landing = crate::kept_folders::lanes::land_slot_index(Path::new(&k)).is_some()
            || r.info
                .locked
                .as_deref()
                .and_then(Note::parse)
                .is_some_and(|n| n.is_landing_checkout());
        if landing && landed.is_none() {
            text.push_str(&format!(
                "keep {k} (a landing slot or checkout is kept by design; `worktree drop` removes it)\n"
            ));
            kept.push(json!({"path": k, "reason": "a landing slot or checkout is kept by design"}));
            continue;
        }
        let scratch = landed.is_some_and(|l| r.info.branch.as_deref().is_some_and(|b| l.is_scratch(b)));
        let why = match keep_reason_in(r, base, landed.is_some(), scratch) {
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
        let kind = crate::safe_remove::Kind::Worktree {
            repo,
            allow: crate::safe_remove::Allow {
                lock: landed.is_some(),
                claim: landed.is_some(),
                ..crate::safe_remove::Allow::default()
            },
        };
        let seen = crate::safe_remove::Seen::with(folders.clone());
        if dry_run {
            // The same questions as the removal, the walk included, so the list names only what would go.
            if let Err(why) = crate::safe_remove::check_kind(&kind, Path::new(&k), &[], &seen) {
                text.push_str(&format!("keep {k} ({why})\n"));
                kept.push(json!({"path": k, "reason": why}));
                continue;
            }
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
        // No --force: git refuses what is modified. A locked worktree reaches here only when its landing named it or its owner is released:
        // the one removal lifts the lock, removes, and puts the lock back when git refuses; it holds a lane's or slot's lock throughout.
        // The returned lock is held until this iteration ends, past the eviction of the kept build folders below.
        let _lane = match crate::safe_remove::remove_kind(&kind, Path::new(&k), &[], &seen) {
            Ok((_, held)) => held,
            Err(why) => {
                text.push_str(&format!("keep {k} ({why})\n"));
                kept.push(json!({"path": k, "reason": why}));
                continue;
            }
        };
        let (kept_text, kept_data) = super::ops::evict_kept(repo, &k, false);
        let mut branch_note = String::new();
        if let Some(b) = &r.info.branch {
            // The tip is an ancestor of the base, or (a sync scratch branch) a remote has it, so no commit is lost; naming the
            // snapshot head makes git refuse if the branch moved since (`branch -d` would compare with the primary's HEAD instead).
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
        for merged in [Merged::No, Merged::Unknown, Merged::Empty] {
            let r = Row { merged, ..row() };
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
            dirty: Some(true),
            ..row()
        };
        assert!(keep_reason_in(&dirty, "origin/main", true, true).unwrap().contains("uncommitted"));
        let busy = Row {
            in_use: Some(true),
            ..row()
        };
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

    fn caller() -> super::super::ops::Caller {
        super::super::ops::Caller { agent: None }
    }

    /// Gives the worktree's files and git marks a time long ago: its last sign of life.
    fn unused_for_long(repo: &Repo, wt: &Path) {
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 86_400);
        let git_dir = repo.common_dir.join("worktrees").join(wt.file_name().unwrap());
        for p in [wt.join("a.txt"), wt.join(".git"), git_dir.join("HEAD"), git_dir.join("logs/HEAD")] {
            if p.exists() {
                std::fs::File::options().write(true).open(&p).unwrap().set_modified(at).unwrap();
            }
        }
        paddock_testkit::file_time::set_folder_time(wt, at);
    }

    /// Class fix (P1-2): the one removal takes the pool lock: a held landing slot or ready-check lane is kept whatever its lock note says; an
    /// idle landing slot is kept by design; an idle lane whose old git lock names no session expires like any worktree (decision 380).
    #[test]
    fn a_held_slot_or_lane_is_never_removed_an_idle_slot_is_kept_and_an_idle_lane_expires() {
        let hold = |path: PathBuf| match paddock_proc::InstanceLock::claim(&path).unwrap() {
            paddock_proc::Claim::Acquired(l) => l,
            _ => panic!("the lock was not free"),
        };
        let old_lock = |repo: &Repo, wt: &Path| {
            // a git lock with a time long ago and no session: `release_expired` would release it
            let reason = "owner=land:test; branch=detached; base=abc; created=2026-01-01T00:00:00Z; by=coordinator";
            repo.git()
                .text(&["worktree", "lock", "--reason", reason, wt.to_str().unwrap()])
                .unwrap();
        };
        // a held landing slot, with an old lock: both functions keep it
        let (_d, repo, wt) = repo_with_worktree("land-1");
        old_lock(&repo, &wt);
        unused_for_long(&repo, &wt);
        let lock = crate::kept_folders::lanes::land_lock_path(&repo, 1);
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        let held = hold(lock);
        for report in [
            clean(&repo, "HEAD", false, None, &caller()).unwrap(),
            release_expired(&repo, "HEAD", false).unwrap(),
        ] {
            assert!(wt.exists(), "a held slot stays: {}", report.text);
        }
        drop(held);
        let report = release_expired(&repo, "HEAD", false).unwrap();
        assert!(wt.exists(), "an idle slot never expires by the age of its lock: {}", report.text);
        assert!(report.text.contains("kept by design"), "{}", report.text);
        // a held lane with an old lock is kept; the same lane idle expires
        let (_d2, repo2, lane) = repo_with_worktree("ready-check-lane-1");
        old_lock(&repo2, &lane);
        unused_for_long(&repo2, &lane);
        let lane_lock = crate::kept_folders::lanes::lock_path(&repo2, 1);
        std::fs::create_dir_all(lane_lock.parent().unwrap()).unwrap();
        let held = hold(lane_lock);
        let report = release_expired(&repo2, "HEAD", false).unwrap();
        assert!(lane.exists(), "a held lane stays: {}", report.text);
        drop(held);
        // The controls name the process list (nobody has a folder inside), so they hold on every system, Windows included.
        let report = release_expired_in(&repo2, "HEAD", false, Ok(Vec::new())).unwrap();
        assert!(
            !lane.exists(),
            "the control: an idle lane with a released lock expires: {}",
            report.text
        );
        // the landing's own checkout is kept by the same rule, known by its owner and not by its path
        let (_d4, repo4, own) = repo_with_worktree("landing-checkout");
        let reason = "owner=coordinator:land; branch=detached; base=abc; created=2026-01-01T00:00:00Z; by=coordinator";
        repo4
            .git()
            .text(&["worktree", "lock", "--reason", reason, own.to_str().unwrap()])
            .unwrap();
        unused_for_long(&repo4, &own);
        let report = release_expired_in(&repo4, "HEAD", false, Ok(Vec::new())).unwrap();
        assert!(own.exists(), "{}", report.text);
        assert!(report.text.contains("kept by design"), "{}", report.text);
        // the control: a worktree of another name is removed by `clean`
        let (_d3, repo3, wt3) = repo_with_worktree("other");
        let report = clean_in(&repo3, "HEAD", false, None, &caller(), Ok(Vec::new())).unwrap();
        assert!(
            !wt3.exists(),
            "the control: an idle merged worktree of another name goes: {}",
            report.text
        );
    }
}

#[cfg(all(test, unix))]
mod walk_budget {
    use super::*;
    use crate::safe_remove::rules::WALKS;

    fn git(dir: &Path, args: &[&str]) {
        assert!(crate::git::git_text(dir, args).is_some(), "git {args:?} in {dir:?}");
    }

    /// Rule 85 (review P2-8): `list` walks no tree, however many locks a gone owner left (56.6 s for 50 worktrees on this Mac).
    #[test]
    fn listing_walks_no_tree_and_cleaning_walks_only_what_it_may_remove() {
        let d = tempfile::tempdir().unwrap();
        let base = paddock_env::winpath::real(d.path()).unwrap();
        let primary = base.join("primary");
        std::fs::create_dir_all(&primary).unwrap();
        git(&primary, &["init", "-q", "-b", "main"]);
        paddock_testkit::git_fixture::lf_only(&primary);
        git(
            &primary,
            &[
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "one",
            ],
        );
        for name in ["a", "b", "c"] {
            let dir = base.join(name);
            git(&primary, &["worktree", "add", "-q", "--detach", dir.to_str().unwrap()]);
            std::fs::write(dir.join("uncommitted"), "x").unwrap();
            // A session that is gone, on a lock made long ago: the case that needs the last sign of life.
            let note = "owner=implementer:x; branch=x; base=abc; created=2026-01-01T00:00:00Z; by=coordinator; session=999999999@1";
            git(&primary, &["worktree", "lock", "--reason", note, dir.to_str().unwrap()]);
            // git's own marks are old too: a commit or checkout made lately would answer without a walk.
            for mark in ["HEAD", "logs/HEAD"] {
                let mark = primary.join(".git/worktrees").join(name).join(mark);
                paddock_testkit::file_time::set_folder_time(&mark, std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000));
            }
        }
        let repo = Repo::discover(&primary).unwrap();
        let before = WALKS.with(std::cell::Cell::get);
        let listed = list(&repo, "main").unwrap();
        assert_eq!(WALKS.with(std::cell::Cell::get) - before, 0, "{}", listed.text);
        // Every one is kept for its uncommitted file, which git says without a walk.
        let cleaned = clean_in(&repo, "main", true, None, &crate::worktree::ops::Caller::default(), Ok(Vec::new())).unwrap();
        assert_eq!(WALKS.with(std::cell::Cell::get) - before, 0, "{}", cleaned.text);
        // A clean one with an ignored file written just now: only the walk sees it, and the dry run asks as the removal does.
        std::fs::write(primary.join(".git/info/exclude"), "ignored\n").unwrap();
        std::fs::write(base.join("a/ignored"), "new").unwrap();
        std::fs::remove_file(base.join("a/uncommitted")).unwrap();
        git(&primary, &["remote", "add", "origin", "."]);
        git(&primary, &["update-ref", "refs/remotes/origin/main", "main"]);
        let again = clean_in(&repo, "main", true, None, &crate::worktree::ops::Caller::default(), Ok(Vec::new())).unwrap();
        assert_eq!(WALKS.with(std::cell::Cell::get) - before, 1, "{}", again.text);
        assert!(!again.text.contains("would remove"), "{}", again.text);
    }
}
