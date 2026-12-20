//! The landing slots: fixed worktrees `land-1`, `land-2`, ... that `./dev land` reuses for every landing (user decision 788 a; ER-51).
//!
//! A landing used to make `land-<branch slug>` and a build folder for it, so each landing had a NEW path: the shared compile cache reads its
//! base folders once, from `git worktree list` at the server's start, and compiled a worktree made later cold (landing 53's goldens row:
//! 537 s, 16 builds, against about 180 s before). A slot is made once, stays in that list and is switched to the commit of each landing; its
//! build folders (`gen-check`, `worktree build-dir`) follow the worktree's name, so they stay warm too, and they replace the per-branch ones.
//! The pool is the one the `merge ready-check` lanes use ([`crate::kept_folders::lanes`]: a numbered folder, one OS lock, the lock read by
//! the eviction), with another prefix.
//!
//! - **Lock:** a slot is held under ONE lock for the whole landing (`slot-<k>.lock` under the git folder); the kernel drops it when the holder
//!   ends, however it ends, so nothing is judged from a pid read earlier (rule 53). A held slot is skipped; every slot skipped stops the
//!   landing with the reasons, before any push or dispatch.
//! - **What is land's own:** the record `slot-<k>.record` is written BEFORE the switch (run, branch, target commit, `in-use`) and again at the
//!   end (`ended`, with the commits land made there). A slot is reused only when no merge, rebase, cherry-pick or revert is unfinished, no
//!   tracked file is changed, and its HEAD is the recorded target or a commit land recorded; so a landing that was killed (record `in-use`,
//!   lock free) is still land's own, and a slot someone worked in is skipped with the reason and never cleaned. After a red landing nothing
//!   is cleaned until the slot's next use.
//! - **The switch** leaves no file of the earlier branch: the checkout, then every untracked file that is not ignored, then the ignored ones
//!   except what `docs/prerequisites.toml` declares (`provides`: `node_modules`, `ui/dist`, ...), the `target` folders and `.cargo`: those
//!   stay warm, and a prerequisite whose input changed is renewed by `worktree ready` from its content key, not from its existence.
//! - **Setting:** `git config paddock.landSlots` (default 2, at most 8). `./dev worktree add` could take a free slot of the same pool later.

use crate::kept_folders::lanes::{land_lock_path, land_record_path, land_slot_name};
use crate::worktree::git::{Repo, git_at};
use crate::worktree::ops::{self, Agent, Caller};
use paddock_proc::{Claim, InstanceLock};
use std::path::{Path, PathBuf};

/// The slots a landing may use when `paddock.landSlots` is not set.
pub const DEFAULT_SLOTS: usize = 2;
/// The most slots the setting may name.
pub const MAX_SLOTS: usize = 8;
/// The git config key of the slot count.
pub const SETTING: &str = "paddock.landSlots";
/// The size limit of one slot's build folders: 20 GiB, so 40 GiB for the two (user decision 788 follow-up; docs/kept-folders.toml, entry
/// `land-slot-builds`). Measured 2026-12-20: one landing's gen-check folder 22.6 GiB, 13.2 GiB for another, its build folder 2 to 3 GiB.
pub const BUILD_CAP_BYTES: u64 = 20 * (1 << 30);

/// The slot count of this repository.
pub fn slot_count(repo: &Repo) -> usize {
    repo.git()
        .text(&["config", "--get", SETTING])
        .ok()
        .and_then(|t| t.trim().parse::<usize>().ok())
        .map_or(DEFAULT_SLOTS, |n| n.clamp(1, MAX_SLOTS))
}

/// Whether the landing is under way or its slot was let go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// A landing took the slot and has not written its end (it is running, or it was killed).
    InUse,
    /// The landing ended, green or red; the slot is as it left it.
    Ended,
}

/// What a landing wrote about its use of a slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// In use or ended.
    pub state: State,
    /// The landing's run id.
    pub run: String,
    /// The branch being landed.
    pub branch: String,
    /// The commit the slot was switched to.
    pub target: String,
    /// The commits land made in the slot after the switch (the merge of main, the numbering, the growth release).
    pub heads: Vec<String>,
}

impl Record {
    /// The text written to `slot-<k>.record`.
    pub fn render(&self) -> String {
        let state = match self.state {
            State::InUse => "in-use",
            State::Ended => "ended",
        };
        format!(
            "state={state}\nrun={}\nbranch={}\ntarget={}\nheads={}\n",
            self.run,
            self.branch,
            self.target,
            self.heads.join(" ")
        )
    }

    /// Reads a record; `None` when it is not one (unreadable counts as a slot land did not write, ER-33).
    pub fn parse(text: &str) -> Option<Record> {
        let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(&format!("{k}=")));
        let state = match field("state")? {
            "in-use" => State::InUse,
            "ended" => State::Ended,
            _ => return None,
        };
        let target = field("target")?.trim().to_string();
        if target.is_empty() {
            return None;
        }
        Some(Record {
            state,
            run: field("run")?.to_string(),
            branch: field("branch")?.to_string(),
            target,
            heads: field("heads")?.split_whitespace().map(str::to_string).collect(),
        })
    }

    /// Whether `head` is a commit land left in the slot.
    pub fn knows(&self, head: &str) -> bool {
        self.target == head || self.heads.iter().any(|h| h == head)
    }
}

/// What is true of a slot's checkout, read once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    /// `HEAD`.
    pub head: String,
    /// A tracked file differs from `HEAD`.
    pub tracked_dirty: bool,
    /// The name of an unfinished merge, rebase, cherry-pick or revert.
    pub unfinished: Option<&'static str>,
}

/// Whether a slot that exists may be used again: `Err` says what is there that land did not leave. Never cleans anything.
pub fn judge(record: Option<&Record>, tree: &Tree) -> Result<(), String> {
    if let Some(what) = tree.unfinished {
        return Err(format!("an unfinished {what} is in it"));
    }
    if tree.tracked_dirty {
        return Err("tracked files in it are changed".to_string());
    }
    let Some(rec) = record else {
        return Err("it has no record of a landing".to_string());
    };
    if !rec.knows(&tree.head) {
        return Err(format!(
            "HEAD {} is not a commit land left there (its last landing: {}, target {})",
            short(&tree.head),
            rec.branch,
            short(&rec.target)
        ));
    }
    Ok(())
}

fn short(sha: &str) -> &str {
    &sha[..9.min(sha.len())]
}

/// The ignored paths of a slot that the switch removes: every one of `ignored` (as `git clean -ndX` lists them, a folder with a trailing
/// `/`) except a `target` or `.cargo` folder and what a prerequisite `provides` (the path itself, a folder it lies in, or a file or folder in it).
pub fn ignored_to_remove(ignored: &[String], provides: &[String]) -> Vec<String> {
    ignored
        .iter()
        .filter(|p| {
            let path = p.trim_end_matches('/');
            let kept_name = path.split('/').any(|c| c == "target" || c == ".cargo");
            let provided = provides.iter().any(|q| {
                let q = q.trim_end_matches('/');
                q == path || q.starts_with(&format!("{path}/")) || path.starts_with(&format!("{q}/"))
            });
            !(kept_name || provided)
        })
        .cloned()
        .collect()
}

/// The unfinished operation of a checkout, from the files git keeps in its folder for it.
fn unfinished_in(git_dir: &Path) -> Option<&'static str> {
    [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ]
    .into_iter()
    .find(|(f, _)| git_dir.join(f).exists())
    .map(|(_, what)| what)
}

/// Reads a checkout the way [`judge`] needs.
pub fn read_tree(path: &Path) -> Result<Tree, String> {
    let git = git_at(path);
    let text = |args: &[&str]| git.text(args).map_err(|e| format!("git {}: {e}", args.join(" ")));
    let head = text(&["rev-parse", "HEAD"])?.trim().to_string();
    let dirty = text(&["status", "--porcelain", "--untracked-files=no"])?;
    let git_dir = text(&["rev-parse", "--absolute-git-dir"])?;
    Ok(Tree {
        head,
        tracked_dirty: !dirty.trim().is_empty(),
        unfinished: unfinished_in(Path::new(git_dir.trim())),
    })
}

/// One held slot: the lock and its checkout, until the value is dropped.
pub struct Slot {
    _lock: InstanceLock,
    path: PathBuf,
    record: PathBuf,
    rec: Record,
    k: usize,
}

/// The slots one claim saw, and the notice for the first use of a slot.
pub enum Claimed {
    /// A slot is held and switched to the target.
    Slot(Slot, Vec<String>),
    /// No slot could be used: one reason per slot, in order.
    Busy(Vec<String>),
}

fn write_record(path: &Path, rec: &Record) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    paddock_env::write_atomic(path, rec.render().as_bytes(), false).map_err(|e| format!("{}: {e}", path.display()))
}

/// Takes the first slot that is free and is land's own, switches it to `target` and returns it. A held, foreign or unreadable slot is skipped
/// with its reason; the others are tried. Nothing in a skipped slot is touched.
pub fn claim(
    repo: &Repo,
    root: &Path,
    branch: &str,
    target: &str,
    run: &str,
    known_to_cache: &dyn Fn(&Path) -> bool,
) -> Result<Claimed, String> {
    let mut why = Vec::new();
    for k in 1..=slot_count(repo) {
        let name = land_slot_name(k);
        let lock = match InstanceLock::claim(&land_lock_path(repo, k)) {
            Ok(Claim::Acquired(l)) => l,
            Ok(Claim::Held) => {
                let by = std::fs::read_to_string(land_record_path(repo, k))
                    .ok()
                    .and_then(|t| Record::parse(&t))
                    .map_or_else(String::new, |r| format!(" (landing {})", r.branch));
                why.push(format!("{name} is held by another landing{by}"));
                continue;
            }
            Ok(Claim::Unsupported) => {
                return Err(format!(
                    "the lock of {name} cannot be taken on this file system, so a slot cannot be held"
                ));
            }
            Err(e) => return Err(e.to_string()),
        };
        let record = land_record_path(repo, k);
        let wanted = root.join(&name);
        let mut notes = Vec::new();
        let made = !wanted.join(".git").exists();
        if made {
            let owner = format!("integrator:{name}");
            let caller = Caller {
                agent: Some(Agent {
                    id: name.clone(),
                    kind: "land".to_string(),
                }),
            };
            let req = ops::AddRequest {
                name: &name,
                root,
                branch: None,
                base: target,
                owner: &owner,
                sparse: &[],
                // A slot belongs to the tool, not to an agent's session.
                session: None,
            };
            ops::add(repo, &caller, &req).map_err(|e| format!("{name} could not be made: {}", e.message.lines().next().unwrap_or("")))?;
        } else {
            let rec = std::fs::read_to_string(&record).ok().and_then(|t| Record::parse(&t));
            let tree = match read_tree(&wanted) {
                Ok(t) => t,
                Err(e) => {
                    why.push(format!("{name} could not be read ({e})"));
                    continue;
                }
            };
            if let Err(w) = judge(rec.as_ref(), &tree) {
                why.push(format!(
                    "{name} holds work land did not leave: {w}; read it, then `./dev worktree release {}` and `./dev worktree drop {}`",
                    wanted.display(),
                    wanted.display()
                ));
                continue;
            }
        }
        if !known_to_cache(&wanted) {
            notes.push(format!(
                "{name} isn't known to the compile cache: its compiles are cold until the cache server is restarted (`./dev sccache restart`)"
            ));
        }
        let rec = Record {
            state: State::InUse,
            run: run.to_string(),
            branch: branch.to_string(),
            target: target.to_string(),
            heads: Vec::new(),
        };
        // Before the switch: a killed landing leaves a record that says what it was doing.
        write_record(&record, &rec)?;
        if !made {
            switch(&wanted, target)?;
        }
        return Ok(Claimed::Slot(
            Slot {
                _lock: lock,
                path: wanted,
                record,
                rec,
                k,
            },
            notes,
        ));
    }
    Ok(Claimed::Busy(why))
}

/// Switches a slot that passed [`judge`] to `target` and leaves no file of the earlier branch behind (see the module doc).
fn switch(path: &Path, target: &str) -> Result<(), String> {
    let git = git_at(path);
    let run = |args: &[&str]| {
        git.text(args)
            .map_err(|e| format!("git {} in {}: {e}", args.join(" "), path.display()))
    };
    run(&["checkout", "--quiet", "--detach", target])?;
    // conformance: scoped-cleanup — the checkout is a landing slot (made and held by `land` under its lock, judged land's own by its record).
    run(&["clean", "-fdq"])?;
    let listed = run(&["clean", "-ndX"])?;
    let ignored: Vec<String> = listed
        .lines()
        .filter_map(|l| l.strip_prefix("Would remove "))
        .map(str::to_string)
        .collect();
    let provides: Vec<String> = match crate::prerequisites::registry::load(path)? {
        Some(reg) => reg.entries.iter().flat_map(|e| e.provides.clone()).collect(),
        None => Vec::new(),
    };
    let gone = ignored_to_remove(&ignored, &provides);
    // per-item: one git start per 200 paths, not per path
    for chunk in gone.chunks(200) {
        let mut args: Vec<&str> = vec!["clean", "-fdXq", "--"];
        args.extend(chunk.iter().map(String::as_str));
        // conformance: scoped-cleanup — see above; only paths `git clean -ndX` listed as ignored in this slot.
        run(&args)?;
    }
    Ok(())
}

impl Slot {
    /// The checkout.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The slot's number.
    pub fn index(&self) -> usize {
        self.k
    }

    /// Records a commit land made in the slot, so the next use knows it for land's own.
    pub fn note_head(&mut self) {
        if let Ok(t) = read_tree(&self.path)
            && !self.rec.knows(&t.head)
        {
            self.rec.heads.push(t.head);
            let _ = write_record(&self.record, &self.rec);
        }
    }

    /// Cuts the slot's build folders to [`BUILD_CAP_BYTES`], while the lock is held and no build runs in them.
    pub fn cap_builds(&self, dev_targets: Option<&Path>) -> Vec<String> {
        crate::merge_check::ready_check::scratch::cap_builds_of(&self.path, BUILD_CAP_BYTES, dev_targets)
    }
}

impl Drop for Slot {
    /// The landing is over (green, red or stopped): the record says so and keeps the last commit; the checkout stays as it is.
    fn drop(&mut self) {
        self.note_head();
        self.rec.state = State::Ended;
        let _ = write_record(&self.record, &self.rec);
    }
}

#[cfg(test)]
mod tests;
