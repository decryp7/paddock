//! The commands that change a worktree's ownership or existence: `add`, `claim`, `reassign`, `release` and `drop`
//! (ADR 0083 §1). Each runs its read-check-write under the owner map's lock, so a refusal never leaves half a change.

use super::git::{Repo, WorkState, WorktreeInfo, git_at, is_under, key, worktrees};
use super::note::{Note, check_owner, format_utc, now_secs};
use super::owners::{Claim, OwnerError, OwnerMap, OwnerStore, same_path};
use super::procs;
use crate::git::{Git, GitError};
use crate::kept_names::{For, Kept};
use paddock_ci_config::settings::{PADDOCK_AGENT_ID, PADDOCK_AGENT_TYPE, PADDOCK_WORKTREE_ROOT};
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use serde_json::json;
use std::path::{Path, PathBuf};

/// The caller of a command: a named agent, or the coordinator (no agent id).
#[derive(Debug, Clone, Default)]
pub struct Caller {
    /// The agent id and type, when the caller is an agent.
    pub agent: Option<Agent>,
}

/// An agent's identity as the Claude Code hook reports it.
#[derive(Debug, Clone)]
pub struct Agent {
    /// `agent_id`.
    pub id: String,
    /// `agent_type`, possibly empty.
    pub kind: String,
}

impl Caller {
    /// From the arguments, else from `PADDOCK_AGENT_ID` and `PADDOCK_AGENT_TYPE` (read through `env`).
    pub fn resolve(id: Option<&str>, kind: Option<&str>, env: &dyn Fn(&str) -> Option<String>) -> Result<Caller, CliError> {
        let id = id
            .map(str::to_string)
            .or_else(|| env(PADDOCK_AGENT_ID.name))
            .filter(|s| !s.is_empty());
        let Some(id) = id else { return Ok(Caller::default()) };
        let ok = id.len() <= 128
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'@' | b'-'));
        if !ok {
            return Err(CliError::usage(format!("The agent id `{id}` is not valid."))
                .with_hint("Use the agent_id the hook reports: letters, digits and `._:@-`, at most 128 characters."));
        }
        let kind = kind
            .map(str::to_string)
            .or_else(|| env(PADDOCK_AGENT_TYPE.name))
            .unwrap_or_default();
        let kind = kind
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(40)
            .collect();
        Ok(Caller {
            agent: Some(Agent { id, kind }),
        })
    }

    fn by(&self) -> String {
        match &self.agent {
            Some(a) => format!("agent:{}", a.id),
            None => "coordinator".to_string(),
        }
    }
}

pub(super) fn git_failure(e: GitError) -> CliError {
    CliError::failure(e.to_string())
}

pub(super) fn owner_failure(e: OwnerError) -> CliError {
    CliError::failure(e.to_string())
}

/// `add`'s request.
pub struct AddRequest<'a> {
    /// The folder name, one path component under `root`.
    pub name: &'a str,
    /// The folder every agent worktree goes under.
    pub root: &'a Path,
    /// The new branch, or `None` for a detached copy.
    pub branch: Option<&'a str>,
    /// The commit-ish to start from.
    pub base: &'a str,
    /// `<role>:<task>`.
    pub owner: &'a str,
    /// Folders for a sparse cone checkout.
    pub sparse: &'a [String],
    /// The owner's session process, by identity, for the lock note ([`super::expiry`]); `None` names none.
    pub session: Option<paddock_proc::ProcessId>,
}

/// What a requested branch name refers to: nothing yet, a local branch, or a branch only a remote has.
enum Attach {
    New,
    /// A local branch, with its tip.
    Local(String),
    /// A remote-tracking ref such as `origin/fix/x`, with its tip; a local branch tracking it is made.
    Remote(String, String),
}

impl Attach {
    fn find(git: &Git, branch: &str) -> Result<Attach, CliError> {
        if let Some(sha) = git.commit_id(&format!("refs/heads/{branch}")).map_err(CliError::failure)? {
            return Ok(Attach::Local(sha));
        }
        let refs = git
            // Git leaves out a damaged one with a warning, and then the branch would be made anew.
            .without_a_word(&["for-each-ref", "--format=%(refname:strip=2) %(objectname)", "refs/remotes"])
            .map_err(git_failure)?;
        let mut found: Vec<(String, String)> = refs
            .lines()
            .filter_map(|l| l.split_once(' '))
            .filter(|(name, _)| name.split_once('/').is_some_and(|(_, b)| b == branch))
            .map(|(n, s)| (n.to_string(), s.to_string()))
            .collect();
        if found.len() > 1 {
            found.retain(|(n, _)| n.starts_with("origin/"));
        }
        match found.len() {
            0 => Ok(Attach::New),
            1 => {
                let (n, s) = found.remove(0);
                Ok(Attach::Remote(n, s))
            }
            _ => Err(CliError::usage(format!("The branch `{branch}` exists on several remotes."))
                .with_hint("Make a local branch of the one you mean first (`git branch <name> <remote>/<name>`), then run add again.")),
        }
    }

    /// For an existing branch: how far it is from `--base` and from its remote, refusing a branch that is already merged
    /// into the base or that is behind its remote (both are almost always a stale name, and work would start on old code).
    fn drift(&self, git: &Git, base: &str, base_sha: &str, branch: &str) -> Result<Option<Drift>, CliError> {
        let tip = match self {
            Attach::New => return Ok(None),
            Attach::Local(t) | Attach::Remote(_, t) => t.clone(),
        };
        let count = |a: &str, b: &str| -> Result<(u64, u64), CliError> {
            let out = git
                .text(&["rev-list", "--left-right", "--count", &format!("{a}...{b}")])
                .map_err(git_failure)?;
            let mut it = out.split_whitespace().map(|n| n.parse::<u64>().unwrap_or(0));
            Ok((it.next().unwrap_or(0), it.next().unwrap_or(0)))
        };
        let (behind_base, ahead_base) = count(base_sha, &tip)?;
        if ahead_base == 0 && behind_base > 0 {
            return Err(CliError::refused(format!(
                "The branch `{branch}` is already merged into {base} ({behind_base} commit(s) behind it, none of its own)."
            ))
            .with_hint("Use a new branch name for new work, or work on the branch that still has commits."));
        }
        let remote = match self {
            Attach::Remote(r, _) => Some(r.clone()),
            _ => {
                let r = format!("origin/{branch}");
                let there = git.object_id(&format!("refs/remotes/{r}")).map_err(CliError::failure)?;
                there.map(|_| r)
            }
        };
        let vs_remote = match remote {
            Some(r) => {
                let (behind, ahead) = count(&format!("refs/remotes/{r}"), &tip)?;
                if behind > 0 && ahead == 0 {
                    return Err(CliError::refused(format!(
                        "The local branch `{branch}` is {behind} commit(s) behind {r}."
                    ))
                    .with_hint(format!(
                        "Fast-forward it first: `git fetch origin && git branch -f {branch} {r}` (safe: it has no commit of its own), then run add again."
                    )));
                }
                Some((r, ahead, behind))
            }
            None => None,
        };
        Ok(Some(Drift {
            ahead_base,
            behind_base,
            vs_remote,
        }))
    }

    fn describe(&self) -> Option<String> {
        match self {
            Attach::New => None,
            Attach::Local(_) => Some("local branch".to_string()),
            Attach::Remote(r, _) => Some(format!("remote branch {r}")),
        }
    }
}

/// How an attached branch stands against `--base` and its remote.
struct Drift {
    ahead_base: u64,
    behind_base: u64,
    /// Remote ref, commits ahead, commits behind.
    vs_remote: Option<(String, u64, u64)>,
}

impl Drift {
    fn json(&self) -> serde_json::Value {
        json!({"ahead_of_base": self.ahead_base, "behind_base": self.behind_base,
               "remote": self.vs_remote.as_ref().map(|(r, a, b)| json!({"ref": r, "ahead": a, "behind": b}))})
    }

    fn text(&self, base: &str) -> String {
        let mut t = format!("The branch is {} ahead of and {} behind {base}", self.ahead_base, self.behind_base);
        if let Some((r, a, b)) = &self.vs_remote {
            t.push_str(&format!("; {a} ahead of and {b} behind {r}"));
        }
        t + "."
    }
}

/// The folder name is one plain path component.
pub fn check_name(name: &str) -> Result<(), CliError> {
    let ok = !name.is_empty()
        && name.len() <= 100
        && !name.starts_with(['.', '-'])
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(CliError::usage(format!("`{name}` is not a worktree name.")).with_hint(
            "Use one folder name of letters, digits and `._-` (no `/`, no leading `.` or `-`); the tool places it under the worktree root.",
        ))
    }
}

/// Where the worktree root comes from: `--root`, then git config `paddock.worktreeRoot`, then `PADDOCK_WORKTREE_ROOT`.
pub fn resolve_root(
    purpose: For,
    repo: &Repo,
    arg: Option<&Path>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<std::path::PathBuf, CliError> {
    if let Some(r) = arg {
        return Ok(r.to_path_buf());
    }
    root_setting(purpose, repo, env)?.ok_or_else(|| CliError::usage("No worktree root is set, so there is no safe place to make the worktree.")
        .with_hint("Pass --root <folder>, or run `git config paddock.worktreeRoot <folder>` once, or set PADDOCK_WORKTREE_ROOT (the folder is the machine's choice: put worktrees on the volume meant for them)."))
}

/// The worktree root as git's configuration names it, else the variable; `None` when neither does.
pub fn root_setting(_purpose: For, repo: &Repo, env: &dyn Fn(&str) -> Option<String>) -> Result<Option<PathBuf>, CliError> {
    let set = repo.git().setting(&[], "paddock.worktreeRoot").map_err(|why| {
        CliError::failure(format!("The worktree root is not known: {why}."))
            .with_hint("Look at `git config --get paddock.worktreeRoot`, then run this again.")
    })?;
    let named = |v: &String| !v.is_empty();
    Ok(set
        .filter(named)
        .or_else(|| env(PADDOCK_WORKTREE_ROOT.name).filter(named))
        .map(PathBuf::from))
}

fn known<'a>(list: &'a [WorktreeInfo], k: &str) -> Option<&'a WorktreeInfo> {
    list.iter().find(|w| same_path(&w.path.replace('\\', "/"), k))
}

/// The worktree at `path` as git lists it, never the primary checkout.
fn find_secondary(repo: &Repo, path: &Path) -> Result<(WorktreeInfo, String), CliError> {
    let k = key(path);
    let list = worktrees(repo).map_err(git_failure)?;
    match known(&list, &k) {
        Some(w) if w.path != list[0].path => Ok((w.clone(), k)),
        Some(_) => Err(CliError::refused(format!("{k} is the primary checkout, not an agent worktree."))
            .with_hint("Work in a worktree made with `./dev worktree add`.")),
        // Both answers refuse; the look only chooses the words.
        None if matches!(there(Path::new(&k).join(".git").metadata()), There::Yes(m) if m.is_file()) => Err(CliError::refused(format!(
            "{k} has a `.git` file but git no longer lists it as a worktree of this repository."
        ))
        .with_hint(
            "An `add` whose checkout timed out or a prune does this. Move or delete the folder (check it holds nothing unpushed), then run `./dev worktree add` again with the same branch: it attaches to the existing branch. `git worktree list` shows what git knows.",
        )),
        None => Err(CliError::refused(format!("{k} is not a worktree of this repository."))
            .with_hint("`./dev worktree list` shows the worktrees; make one with `./dev worktree add`.")),
    }
}

fn require_locked(w: &WorktreeInfo, k: &str) -> Result<(), CliError> {
    if w.locked.is_some() {
        Ok(())
    } else {
        Err(CliError::refused(format!("{k} is not locked, so it has no owner."))
            .with_hint("Agent worktrees are locked when `./dev worktree add` makes them; ask the coordinator."))
    }
}

/// `add`: `git worktree add --lock --reason <owner note>` under the worktree root.
///
/// The owner map's lock is held only to check and reserve the path, and again to confirm it: the slow git work (a checkout of
/// a large tree) runs between the two with the lock free, so other claims never wait for it. **The reservation is the only
/// guard against two `add`s of one path**: git does not refuse an existing path atomically (the reviewer measured two raw
/// `git worktree add` of one path both succeeding in 5 of 30 runs). A reservation counts as long as the
/// program that made it is not proven gone.
pub fn add(repo: &Repo, caller: &Caller, req: &AddRequest<'_>) -> Result<Report, CliError> {
    let report = add_with(repo, caller, req, &crate::prerequisites::ready_note)?;
    Ok(if crate::stop_signals::came() {
        report.with_exit(paddock_cli::Exit::Interrupted)
    } else {
        report
    })
}

/// [`add`] with the step that makes the new worktree ready given (the tests hand a stand-in; the real one is
/// [`crate::prerequisites::ready_note`]).
pub fn add_with(repo: &Repo, caller: &Caller, req: &AddRequest<'_>, ready: &dyn Fn(&Path) -> String) -> Result<Report, CliError> {
    let (role, task) =
        check_owner(req.owner).map_err(|m| CliError::usage(m).with_hint("Write --owner implementer:RT-3 (role, a colon, task)."))?;
    check_name(req.name)?;
    if req.branch.is_some() && !req.sparse.is_empty() {
        return Err(CliError::usage("--sparse is for review copies (--detach); a branch worktree is a full checkout.")
            .with_hint(
                "The gates (conformance, `dev plan`, `gates check`) read most of the repository; a full checkout costs a little more disk and time (docs/benchmarks.md, \"Full against sparse worktree checkout\"). Drop --sparse, or add --detach for a review copy.",
            ));
    }
    let git = repo.git();
    let base_sha = git.commit_id(req.base).map_err(CliError::failure)?.ok_or_else(|| {
        CliError::usage(format!("The base `{}` is not a commit here.", req.base))
            .with_hint("Fetch it (`git fetch origin`) or name another base.")
    })?;
    let attach = match req.branch {
        Some(b) => Attach::find(&git, b)?,
        None => Attach::New,
    };
    let drift = attach.drift(&git, req.base, &base_sha, req.branch.unwrap_or_default())?;
    // An existing branch keeps its own commits: the base it was made from is the branch's tip, not `--base`.
    let base_sha = match &attach {
        Attach::New => base_sha,
        Attach::Local(sha) | Attach::Remote(_, sha) => sha.clone(),
    };
    let k = key(&req.root.join(req.name));
    let overlap_text = overlap_warning(repo, req.branch, &base_sha, &k);
    let branch_name = req.branch.unwrap_or("detached");
    let note = Note {
        role,
        task,
        branch: branch_name.to_string(),
        base: base_sha.clone(),
        created: Some(now_secs()),
        by: caller.by(),
        session: req.session,
    }
    .render();
    let me = paddock_proc::ProcessId::of(std::process::id()).ok_or_else(|| {
        CliError::failure("When this program started is not known, so the path can't be reserved for it.")
            .with_hint("Run it again; if it repeats, the system refuses to list its programs.")
    })?;
    let store = OwnerStore::open(&repo.common_dir);
    // 1. Under the lock: check, then reserve.
    store
        .update_as("worktree add (reserve)", |map| -> Result<(), CliError> {
            // The owner-map and reservation refusals come first and read only the owner map: `git worktree list` (in the nesting
            // check) can fail while another `add` is inside `git worktree add`, which makes `.git/worktrees/<name>` before it
            // writes its `commondir` (CI run 9539, macOS: exit 1 where the loser must get 4).
            if let Some(e) = map.get(&k) {
                return Err(
                    CliError::refused(format!("{k} is already in the owner map (agent {}).", e.agent_id))
                        .with_hint("Pick a new name; the coordinator frees an old entry with `./dev worktree reassign`."),
                );
            }
            if let Some(by) = map.pending_by(&k) {
                return Err(CliError::refused(format!(
                    "{k} is being made by another `worktree add` right now (process {}).",
                    by.pid()
                ))
                .with_hint("Pick another name, or run it again once that command has finished."));
            }
            check_nesting(repo, &k, map)?;
            match there(Path::new(&k).symlink_metadata()) {
                There::No => {}
                There::Yes(_) => {
                    return Err(
                        CliError::refused(format!("{k} already exists.")).with_hint("Pick a new name; never reuse another agent's folder.")
                    );
                }
                There::NotKnown(e) => {
                    return Err(CliError::failure(format!("Whether {k} already exists is not known: {e}."))
                        .with_hint("Repair the folder it is to stand in, or name another one with --root <folder>."));
                }
            }
            map.reserve(&k, me);
            Ok(())
        })
        .map_err(owner_failure)??;
    // 2. Without the lock: make it. A failure ends the reservation.
    let made = make_worktree(&git, req, &attach, &k, &base_sha, &note);
    // 3. Under the lock again: confirm (claim for an agent caller) or remove the reservation.
    let confirmed = store.update_as("worktree add (confirm)", |map| {
        map.unreserve(&k);
        if made.is_ok()
            && let Some(a) = &caller.agent
        {
            map.claim(&k, &a.id, &a.kind, &format_utc(now_secs()));
        }
    });
    made?;
    confirmed.map_err(|e| {
        CliError::failure(format!(
            "The worktree {k} was made and locked, but its owner entry was not written: {e}"
        ))
        .with_hint(format!("Run `./dev worktree claim {k}` as the agent that works in it."))
    })?;
    // A full worktree has no `node_modules`, no sccache wrapper and no libduckdb: make what docs/prerequisites.toml declares eager here
    // (one register, one lock, one log line per prerequisite). A failure is a warning with the next step, never a failed `add`. A branch
    // worktree and a full `--detach` copy get the same handling; only a `--sparse` review copy, which reads a few folders, is left.
    let deps_note = if req.sparse.is_empty() {
        ready(Path::new(&k))
    } else {
        String::new()
    };
    // The owner record `./dev disk` reads (kind, owner, branch, head, created, last used). A failure is told, never fatal.
    let mut record_note = String::new();
    let head = repo_head(&k).unwrap_or_else(|e| {
        record_note = format!("\nIts HEAD cannot be read ({e}), so the commit it was made at is recorded: {base_sha}.");
        base_sha
    });
    let mut rec = crate::disk::record::Record::new(
        crate::disk::record::Kind::Worktree,
        &caller.agent.as_ref().map_or_else(|| req.owner.to_string(), |a| a.id.clone()),
    );
    rec.branch = req.branch.unwrap_or("").to_string();
    rec.head.clone_from(&head);
    rec.repo = repo.common_dir.display().to_string();
    if let Err(e) = crate::disk::record::exclude_in_repo(&repo.common_dir).and_then(|()| crate::disk::record::write(Path::new(&k), &rec)) {
        record_note += &format!("\nNo disk owner record written: {e}. `./dev disk adopt` can write it.");
    }
    Ok(Report::new(
        json!({"path": k, "branch": req.branch, "head": head, "owner": req.owner, "locked": true, "note": note,
               "claimed_by": caller.agent.as_ref().map(|a| a.id.clone()), "attached": attach.describe(), "drift": drift.as_ref().map(Drift::json),
               "overlap": overlap_text.trim()}),
        format!(
            "Made {k} ({}{}), locked: {note}{record_note}{deps_note}",
            req.branch.map_or("detached".to_string(), |b| format!("branch {b}")),
            attach
                .describe()
                .map_or(String::new(), |d| format!(", attached to the existing {d}"))
        ) + &drift.as_ref().map_or(String::new(), |d| format!("\n{}", d.text(req.base)))
            + &overlap_text,
    ))
}

/// The overlap warning ([`super::overlap`]) for a worktree about to be made at `k`: other locked worktrees that change files the
/// base carries or have this branch's topic. Never refuses; a worktree that cannot be read is said so (ER-33). Empty when nothing
/// overlaps.
fn overlap_warning(repo: &Repo, branch: Option<&str>, base_sha: &str, k: &str) -> String {
    use super::overlap;
    let run = |dir: &Path, args: &[&str]| git_at(dir).text(args).map_err(|e| e.to_string());
    let list = match worktrees(repo) {
        Ok(l) => l,
        Err(e) => {
            return format!(
                "\n::warning::worktree add: the overlap check could not list the worktrees: {e}. Next step: run `./dev worktree list`."
            );
        }
    };
    let (others, unread) = overlap::gather(&run, &list, k);
    // The new work's files: what its base carries that main lacks. A base git cannot compare is reported, not taken for empty.
    let (files, base_note) = match overlap::base_files(&run, &repo.primary, base_sha) {
        Ok(f) => (f, String::new()),
        Err(e) => (
            Default::default(),
            format!(
                "\n::warning::worktree add: the overlap check could not compare the base with {}: {e}. Only branch topics were compared.",
                overlap::MAIN
            ),
        ),
    };
    let mut text = overlap::render(&overlap::overlaps(branch, &files, &others)) + &base_note;
    for u in unread {
        text.push_str(&format!(
            "\n::warning::worktree add: the overlap check could not read {u}. Next step: look at that worktree by hand."
        ));
    }
    text
}

/// Never inside, or around, the primary, another worktree, an owner-map path or a path another `add` has reserved. Run under
/// the lock against the worktrees as they are now, so two `add`s with different roots cannot nest.
fn check_nesting(repo: &Repo, k: &str, map: &OwnerMap) -> Result<(), CliError> {
    let list = worktrees(repo).map_err(git_failure)?;
    let mut others: Vec<(String, String)> = list
        .iter()
        .enumerate()
        .map(|(i, w)| {
            (
                w.path.replace('\\', "/"),
                if i == 0 { "the primary checkout" } else { "another worktree" }.to_string(),
            )
        })
        .collect();
    others.extend(map.iter().map(|(p, _)| (p.to_string(), "another worktree".to_string())));
    others.extend(
        map.pending_paths()
            .into_iter()
            .map(|p| (p, "a worktree another `add` is making".to_string())),
    );
    for (other, what) in others {
        let (inside, around) = (is_under(k, &other), is_under(&other, k));
        // The very same path is judged by the checks after this one (existing folder, owner map, reservation).
        if (inside || around) && !(inside && around) {
            return Err(
                CliError::refused(format!("{k} is {} {other}, {what}.", if inside { "inside" } else { "around" }))
                    .with_hint("Choose a worktree root outside every checkout (`--root`, `paddock.worktreeRoot`)."),
            );
        }
    }
    Ok(())
}

/// `git worktree add --lock`, then the sparse cone (made without a checkout first, so the full tree is never written).
fn make_worktree(git: &Git, req: &AddRequest<'_>, attach: &Attach, k: &str, base_sha: &str, note: &str) -> Result<(), CliError> {
    let mut args = vec!["worktree", "add", "--lock", "--reason", note];
    if !req.sparse.is_empty() {
        args.push("--no-checkout");
    }
    let remote_ref;
    match (req.branch, attach) {
        (Some(b), Attach::New) => args.extend(["-b", b, k, base_sha]),
        (Some(b), Attach::Local(_)) => args.extend([k, b]),
        (Some(b), Attach::Remote(r, _)) => {
            remote_ref = r.clone();
            args.extend(["--track", "-b", b, k, &remote_ref]);
        }
        (None, _) => args.extend(["--detach", k, base_sha]),
    }
    git.text(&args).map_err(git_failure)?;
    if req.sparse.is_empty() {
        return Ok(());
    }
    let at = git_at(Path::new(k));
    let mut s = vec!["sparse-checkout", "set", "--cone"];
    s.extend(req.sparse.iter().map(String::as_str));
    let steps = at.text(&s).and_then(|_| at.text(&["checkout", "--force", "HEAD"]));
    steps.map(|_| ()).map_err(|e| {
        CliError::failure(format!("The worktree {k} was made (locked) but the sparse checkout failed: {e}"))
            .with_hint("Fix the folder names and run `git sparse-checkout set --cone ...` in it.")
    })
}

fn need_agent(caller: &Caller, what: &str) -> Result<Agent, CliError> {
    caller.agent.clone().ok_or_else(|| {
        CliError::usage(format!("`{what}` needs the agent's id."))
            .with_hint("Pass --agent <agent_id> (the guard hook passes it), or set PADDOCK_AGENT_ID.")
    })
}

/// A bare folder name (no separator) stands for the worktree of that name; anything else is the path as given. A name that is
/// also a folder of the current directory is taken as that path, so a path never changes meaning.
fn by_name(repo: &Repo, path: &Path) -> Result<std::path::PathBuf, CliError> {
    let text = path.to_string_lossy();
    if text.is_empty() || text.contains(['/', '\\']) || !matches!(there(path.metadata()), There::No) {
        return Ok(path.to_path_buf());
    }
    let list = worktrees(repo).map_err(git_failure)?;
    let hits: Vec<&WorktreeInfo> = list
        .iter()
        .skip(1)
        .filter(|w| {
            Path::new(&w.path.replace('\\', "/"))
                .file_name()
                .is_some_and(|n| n.to_string_lossy() == text)
        })
        .collect();
    match hits.as_slice() {
        [one] => Ok(one.path.clone().into()),
        [] => Ok(path.to_path_buf()),
        many => Err(CliError::usage(format!("`{text}` names {} worktrees.", many.len()))
            .with_hint("Pass the full path (`./dev worktree list` shows them).")),
    }
}

/// `claim`: binds the locked worktree to the calling agent.
pub fn claim(repo: &Repo, caller: &Caller, path: &Path) -> Result<Report, CliError> {
    let agent = need_agent(caller, "worktree claim")?;
    let path = &by_name(repo, path)?;
    let store = OwnerStore::open(&repo.common_dir);
    let (k, outcome) = store
        .update(|map| -> Result<(String, Claim), CliError> {
            let (w, k) = find_secondary(repo, path)?;
            require_locked(&w, &k)?;
            let c = map.claim(&k, &agent.id, &agent.kind, &format_utc(now_secs()));
            Ok((k, c))
        })
        .map_err(owner_failure)??;
    match outcome {
        Claim::Granted | Claim::Already => {
            // The last use, for `./dev disk`; the claim holds without it.
            let late = match crate::disk::record::touch(Path::new(&k)) {
                Ok(_) => String::new(),
                Err(why) => format!(" Its last use could not be written down, so `./dev disk` shows an earlier one: {why}."),
            };
            Ok(Report::new(
                json!({"path": k, "agent_id": agent.id, "already": outcome == Claim::Already}),
                format!("{k} is claimed by {}.{late}", agent.id),
            ))
        }
        Claim::Held(e) => Err(CliError::refused(format!("{k} is claimed by {}.", e.agent_id))
            .with_hint(format!("The coordinator reassigns it with `./dev worktree reassign {k}`."))),
    }
}

/// `reassign`: the coordinator clears the owner entry and keeps the lock.
pub fn reassign(repo: &Repo, caller: &Caller, path: &Path) -> Result<Report, CliError> {
    if caller.agent.is_some() {
        return Err(CliError::refused("Only the coordinator reassigns a worktree.")
            .with_hint("Ask the coordinator; an agent never frees another agent's worktree."));
    }
    let k = key(path);
    let store = OwnerStore::open(&repo.common_dir);
    let (previous, locked) = store
        .update(|map| -> Result<(Option<String>, bool), CliError> {
            let list = worktrees(repo).map_err(git_failure)?;
            let w = known(&list, &k);
            let prev = map.get(&k).map(|e| e.agent_id.clone());
            if w.is_none() && prev.is_none() {
                return Err(CliError::refused(format!("{k} is not a worktree and has no owner entry."))
                    .with_hint("`./dev worktree list` shows the worktrees."));
            }
            map.remove(&k);
            Ok((prev, w.is_some_and(|w| w.locked.is_some())))
        })
        .map_err(owner_failure)??;
    let said = previous
        .as_deref()
        .map_or("had no owner".to_string(), |p| format!("was claimed by {p}"));
    Ok(Report::new(
        json!({"path": k, "previous": previous, "locked": locked}),
        format!("{k} {said}; it is free to claim{}.", if locked { " and stays locked" } else { "" }),
    ))
}

/// `release`: unlocks the worktree and forgets its owner. The owner, or the coordinator after the agent ended.
pub fn release(repo: &Repo, caller: &Caller, path: &Path) -> Result<Report, CliError> {
    let store = OwnerStore::open(&repo.common_dir);
    let k = store
        .update(|map| -> Result<String, CliError> {
            let (w, k) = find_secondary(repo, path)?;
            require_locked(&w, &k)?;
            authorize_owner(map, caller, &k, "release")?;
            repo.git().text(&["worktree", "unlock", &k]).map_err(git_failure)?;
            map.remove(&k);
            Ok(k)
        })
        .map_err(owner_failure)??;
    Ok(Report::new(
        json!({"path": k, "locked": false}),
        format!("Released {k}: unlocked and no owner."),
    ))
}

/// The owner, or the coordinator, may act on `k`.
fn authorize_owner(map: &OwnerMap, caller: &Caller, k: &str, what: &str) -> Result<(), CliError> {
    match (&caller.agent, map.get(k)) {
        (None, _) => Ok(()),
        (Some(a), Some(e)) if e.agent_id == a.id => Ok(()),
        (Some(_), Some(e)) => Err(
            CliError::refused(format!("{k} belongs to agent {}; only its owner can {what} it.", e.agent_id))
                .with_hint("Work in your own worktree; the coordinator frees one after its agent ended."),
        ),
        (Some(_), None) => Err(
            CliError::refused(format!("{k} is not claimed by any agent; only the coordinator can {what} it."))
                .with_hint("Claim your own worktree with `./dev worktree claim <path>`."),
        ),
    }
}

/// The steps to the drop of `k` where nobody can tell whether a program works in it. They end in our own `drop`: it looks for work that no
/// remote has, and takes the claim and the kept folders with it. `claim` needs a lock and nobody else's claim.
pub(super) fn drop_by_hand(k: &str, locked: bool, claimed: bool) -> String {
    let k = crate::ci_tool::quote(k);
    let mut steps = Vec::new();
    if !locked {
        steps.push(format!("`git worktree lock {k}`"));
    }
    if claimed {
        steps.push(format!("`./dev worktree reassign {k}`"));
    }
    steps.push(format!("`./dev worktree claim --agent me {k}`"));
    steps.push(format!("`./dev worktree drop --agent me {k}`"));
    format!("When you know that no program works in it: {}", steps.join(", then "))
}

/// Refuses to remove the free worktree `k` while some process has its current folder at or below it, or when the folders
/// of processes could not be read (the answer is then unknown, and unknown is not "unused").
fn not_in_use(k: &str, folders: Result<Vec<PathBuf>, String>) -> Result<(), CliError> {
    match folders {
        Err(why) => Err(CliError::refused(format!(
            "{k} is free, but whether a process still works in it cannot be checked here ({why}); nothing was removed."
        ))
        .with_hint(format!("{}.", drop_by_hand(k, false, false)))),
        Ok(f) if procs::any_inside(&f, Path::new(k)) => Err(CliError::refused(format!(
            "{k} is free, but a process has its current folder in it (an agent may still work there); nothing was removed."
        ))
        .with_hint("Wait until that process ends, or ask its owner; then drop again.")),
        Ok(_) => Ok(()),
    }
}

/// `drop`: removes a worktree that is the caller's own (claimed by it) or free (unlocked and unowned, as `release` leaves
/// it), for any caller, the coordinator included. Refuses another agent's worktree, a locked unowned one, unpushed commits
/// and uncommitted changes; always forgets the owner entry of what it removes.
///
/// `--kept-in <bundle>` ([`super::kept_in`]) lets commits no remote has go when the bundle holds the worktree's HEAD; everything else
/// still refuses. `--dry-run` runs every check and removes nothing. `env`: where the folder of the kept build folders is asked for.
pub fn drop_own(
    repo: &Repo,
    caller: &Caller,
    path: &Path,
    opts: &DropOptions,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Report, CliError> {
    // The bundle is read before the owner map is locked: fetching a big one must not hold up a claim. The worktree may move on meanwhile,
    // so the HEAD it covered is compared again inside the lock.
    let covered = match opts.kept_in {
        None => None,
        Some(bundle) => {
            let (_, k) = find_secondary(repo, path)?;
            // A bad bundle path is refused whatever the worktree holds.
            super::kept_in::bundle_file(bundle)?;
            match WorkState::of(Path::new(&k)) {
                Ok(s) if s.unpushed > 0 && s.uncommitted().is_empty() => Some(super::kept_in::check(Path::new(&k), bundle)?),
                Ok(_) => None, // the checks below name what is wrong
                // conformance: dropped-error — the same look is made again below, under the lock, and a failure there refuses
                Err(_) => None,
            }
        }
    };
    let store = OwnerStore::open(&repo.common_dir);
    let (k, _lane) = store
        .update(|map| -> Result<(String, Option<super::pool::Removed>), CliError> {
            let (w, k) = find_secondary(repo, path)?;
            not_half_way(repo, &k, opts.dry_run)?;
            let mut free = false;
            match (map.get(&k), &caller.agent) {
                (Some(e), Some(a)) if e.agent_id == a.id => {}
                (Some(e), _) => {
                    return Err(
                        CliError::refused(format!("{k} belongs to agent {}; only that agent can drop it.", e.agent_id)).with_hint(
                            "The coordinator frees it with `./dev worktree reassign` or `release` once its agent ended, then drops it.",
                        ),
                    );
                }
                (None, _) if w.locked.is_none() => free = true,
                (None, _) => {
                    return Err(CliError::refused(format!("{k} is locked and not claimed by you."))
                        .with_hint("Claim it with `./dev worktree claim`, or `release` it (unlock) and then drop it."));
                }
            }
            // Never removes work no remote has, and never with --force: staged, modified and untracked files and commits on
            // no remote branch each refuse (a failed commit chained before a removal once lost an agent's work).
            let state = WorkState::of(Path::new(&k)).map_err(|e| {
                git_failure(e)
                    .with_hint("The state of the worktree is unknown, so nothing was removed. Fix the git error, then drop again.")
            })?;
            let uncommitted = state.uncommitted();
            if !uncommitted.is_empty() {
                return Err(CliError::refused(format!(
                    "{k} has uncommitted changes or untracked files ({uncommitted}); nothing was removed."
                ))
                .with_hint(format!(
                    "Commit and push them, or delete the files you do not need, then drop again. A merge that stopped half way and that nobody needs ends with `git -C '{k}' merge --abort`."
                )));
            }
            if state.unpushed > 0 {
                let held = match &covered {
                    Some(c) => {
                        let head = repo_head(&k).map_err(|e| {
                            git_failure(e).with_hint(
                                "Which commit is checked out is not known, so nothing was removed. Fix the git error, then drop again.",
                            )
                        })?;
                        head == c.head
                    }
                    None => false,
                };
                if !held {
                    return Err(CliError::refused(format!(
                        "{k} has {} commit(s) that are on no remote branch{}; nothing was removed.",
                        state.unpushed,
                        if opts.kept_in.is_some() {
                            " and the bundle does not cover its HEAD"
                        } else {
                            ""
                        }
                    ))
                    .with_hint(
                        "Push them (or cherry-pick what you need elsewhere, or `--kept-in <bundle>` that holds them), then drop again.",
                    ));
                }
            }
            // A free worktree (no owner, no lock) says nothing about who still works in it: "pushed and clean" is not "unused"
            // (ER-2). Refuses while a process has its folder at or below it, and when that cannot be read (Windows).
            if free {
                not_in_use(&k, procs::process_folders())?;
            }
            if opts.dry_run {
                crate::safe_remove::hidden_work(Path::new(&k))
                    .map_err(|why| CliError::refused(format!("{k} would not be removed: {why}.")))?;
                return Ok((k, None));
            }
            // The one removal (it holds the slot lock): a lock that is lifted for it is put back when git refuses.
            let held = super::pool::remove(repo, &k, &w.head, w.locked.as_deref()).map_err(|e| {
                CliError::failure(format!("{k} was not removed: {}.", e.0)).with_hint("Read the reason, then drop again.")
            })?;
            map.remove(&k);
            // The slot lock goes on being held past the eviction of the kept folders below.
            Ok((k, Some(held)))
        })
        .map_err(owner_failure)??;
    let (note, evicted) = evict_kept(repo, &k, opts.dry_run, env);
    let kept_in = covered.as_ref().map(|c| {
        json!({
            "bundle": c.bundle.display().to_string(), "head": c.head, "heads": c.heads, "commits": c.commits, "covered": c.listed,
        })
    });
    let why = covered.as_ref().map(|c| format!("\nkept in: {}", c.line())).unwrap_or_default();
    if let Some(c) = &covered {
        // The decision is logged where a run is read (ER-27); a bundle path and commit ids hold no secret.
        eprintln!(
            "::notice::worktree drop {k}: {}{}",
            c.line(),
            if opts.dry_run { " (dry run)" } else { "" }
        );
    }
    let (verb, removed) = if opts.dry_run { ("Would drop", false) } else { ("Dropped", true) };
    Ok(Report::new(
        json!({"path": k, "removed": removed, "dry_run": opts.dry_run, "evicted": evicted, "kept_in": kept_in}),
        format!("{verb} {k}.{why}{note}"),
    ))
}

/// A removal of `k` that stopped is undone first, so that the questions of this one find the folder. A dry run only says it.
fn not_half_way(repo: &Repo, k: &str, dry_run: bool) -> Result<(), CliError> {
    let unknown = |why| CliError::failure(format!("{k} was not removed: {why}.")).with_hint("Settle that, then drop again.");
    if !dry_run {
        if super::away::put_back(&repo.common_dir, Path::new(k)).map_err(unknown)? {
            eprintln!("::notice::worktree drop {k}: an earlier removal had stopped; its folder is back in its place");
        }
        return Ok(());
    }
    match super::away::stopped(&repo.common_dir, Path::new(k)).map_err(unknown)? {
        None => Ok(()),
        Some(away) => Err(CliError::refused(format!(
            "An earlier removal of {k} stopped; its folder is whole in {}.",
            away.display()
        ))
        .with_hint("Drop it without --dry-run: that puts the folder back first and asks everything again.")),
    }
}

/// What `drop` may be asked besides the worktree.
pub struct DropOptions<'a> {
    /// A bundle that holds the commits no remote has.
    pub kept_in: Option<&'a Path>,
    /// Check and say what would go; remove nothing.
    pub dry_run: bool,
}

/// The commit a worktree has checked out now.
fn repo_head(dir: &str) -> Result<String, GitError> {
    git_at(Path::new(dir)).text(&["rev-parse", "HEAD"]).map(|s| s.trim().to_string())
}

/// The kept folders of the worktree `k` (its recorded build and scratch folders under the dev-targets folder,
/// [`crate::kept_folders`]): removed, or with `plan` only counted. Returns the text for the report and the JSON of what was
/// found. `env`: where the dev-targets folder is asked for. Never an error: the worktree is already gone, so a folder that stays is said, not failed (ER-27).
pub(super) fn evict_kept(repo: &Repo, k: &str, plan: bool, env: &dyn Fn(&str) -> Option<String>) -> (String, serde_json::Value) {
    let targets = match crate::places::dev_targets_in(For::Kept(Kept::WorktreeBuild), repo, env) {
        Ok(t) => t,
        Err(e) => {
            return (
                format!(
                    "\nThe kept folders of {k} were not looked for: {} Repair the setting `paddock.worktreeRoot` of git; then `./dev disk clean --apply` takes them when nothing was written in them for 7 days.",
                    e.message
                ),
                json!({"looked": false, "removed": [], "kept": [], "bytes": 0}),
            );
        }
    };
    let ev = if plan {
        crate::kept_folders::plan_for_worktree(&targets, Path::new(k))
    } else {
        crate::kept_folders::evict_for_worktree(&targets, Path::new(k))
    };
    let mut text = String::new();
    let verb = if plan { "would remove" } else { "removed" };
    for e in &ev.removed {
        text.push_str(&format!("\n{verb} {} ({} MiB)", e.path.display(), e.bytes / (1 << 20)));
    }
    for (p, why) in &ev.kept {
        text.push_str(&format!("\nkept {} ({why})", p.display()));
    }
    let data = json!({
        "looked": true,
        "dry_run": plan,
        "removed": ev.removed.iter().map(|e| json!({"path": e.path.display().to_string(), "bytes": e.bytes})).collect::<Vec<_>>(),
        "kept": ev.kept.iter().map(|(p, w)| json!({"path": p.display().to_string(), "reason": w})).collect::<Vec<_>>(),
        "bytes": ev.bytes(),
    });
    (text, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Git warns of a damaged name, leaves it out and ends well. The branch counted as new then, beside the one on the server.
    #[test]
    fn a_damaged_remote_branch_is_not_a_new_one() {
        let d = tempfile::tempdir().unwrap();
        let git = git_at(d.path());
        git.text(&["init", "-q"]).unwrap();
        assert!(matches!(Attach::find(&git, "fix/x"), Ok(Attach::New)));
        let names = d.path().join(".git/refs/remotes/origin/fix");
        std::fs::create_dir_all(&names).unwrap();
        std::fs::write(names.join("x"), "damaged\n").unwrap();
        let why = Attach::find(&git, "fix/x").map(drop).unwrap_err().to_string();
        assert!(why.contains("refs/remotes/origin/fix/x"), "{why}");
    }

    #[test]
    fn a_free_worktree_with_a_process_inside_or_an_unreadable_process_list_is_not_dropped() {
        let k = "/wt/free";
        assert!(not_in_use(k, Ok(vec![PathBuf::from("/elsewhere"), PathBuf::from("/wt/free-not")])).is_ok());
        let inside = not_in_use(k, Ok(vec![PathBuf::from("/wt/free/crates/x")])).unwrap_err();
        assert!(inside.to_string().contains("current folder"), "{inside}");
        let unknown = not_in_use(k, Err("no lsof".into())).unwrap_err();
        assert!(unknown.to_string().contains("cannot be checked"), "{unknown}");
    }
}

#[cfg(test)]
mod root_tests {
    use super::*;
    use std::path::PathBuf;

    /// The root as `worktree add` asks for it.
    fn resolve_root(repo: &Repo, arg: Option<&Path>, env: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf, CliError> {
        super::resolve_root(For::Kept(Kept::Worktrees), repo, arg, env)
    }

    fn repo_with(config: Option<&str>) -> (tempfile::TempDir, Repo) {
        let d = tempfile::tempdir().unwrap();
        let git = git_at(d.path());
        git.text(&["init", "-q"]).unwrap();
        if let Some(v) = config {
            git.text(&["config", "paddock.worktreeRoot", v]).unwrap();
        }
        let repo = Repo::discover(d.path()).unwrap();
        (d, repo)
    }

    fn env_with(v: Option<&'static str>) -> impl Fn(&str) -> Option<String> {
        move |k| (k == "PADDOCK_WORKTREE_ROOT").then(|| v.map(String::from)).flatten()
    }

    #[test]
    fn the_flag_beats_git_config_and_the_environment() {
        let (_d, repo) = repo_with(Some("/cfg"));
        let got = resolve_root(&repo, Some(Path::new("/flag")), &env_with(Some("/env"))).unwrap();
        assert_eq!(got, PathBuf::from("/flag"));
    }

    #[test]
    fn git_config_beats_the_environment() {
        let (_d, repo) = repo_with(Some("/cfg"));
        assert_eq!(resolve_root(&repo, None, &env_with(Some("/env"))).unwrap(), PathBuf::from("/cfg"));
    }

    #[test]
    fn the_environment_is_used_when_git_config_is_unset_and_empty_is_ignored() {
        let (_d, repo) = repo_with(None);
        assert_eq!(resolve_root(&repo, None, &env_with(Some("/env"))).unwrap(), PathBuf::from("/env"));
        assert!(resolve_root(&repo, None, &env_with(Some(""))).is_err());
    }

    #[test]
    fn with_nothing_set_it_refuses_and_names_no_machine_path() {
        let (_d, repo) = repo_with(None);
        let err = resolve_root(&repo, None, &env_with(None)).unwrap_err();
        assert!(err.text().contains("No worktree root") && !err.text().contains("/Volumes/"));
    }

    /// The worktree is gone when this is said, so no step may lead back to the drop.
    #[test]
    fn kept_folders_that_were_not_looked_for_name_a_step_that_still_works() {
        let (d, repo) = repo_with(Some("/cfg"));
        std::fs::write(d.path().join(".git/config"), "[broken").unwrap();
        let said = evict_kept(&repo, "/wt/gone", false, &env_with(None)).0;
        assert!(
            said.contains("were not looked for") && said.contains("./dev disk clean --apply"),
            "{said}"
        );
        assert!(!said.contains("run this again"), "{said}");
        // `./dev run` names the folder to every step, and it is looked in then, whatever git's settings say.
        let named = d.path().display().to_string();
        let env = |k: &str| (k == crate::places::DEV_TARGETS_ENV).then(|| named.clone());
        assert_eq!(evict_kept(&repo, "/wt/gone", true, &env).1["looked"], true);
    }
}
