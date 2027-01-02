//! The landing slots: fixed worktrees `land-1`, `land-2`, ... that `./dev land` reuses for every landing (user decision 788 a; ER-51).
//!
//! A landing used to make `land-<branch slug>` and a build folder for it, so each landing had a NEW path: the shared compile cache reads its
//! base folders once, from `git worktree list` at the server's start, and compiled a worktree made later cold (landing 53's goldens row:
//! 537 s, 16 builds, against about 180 s before). A slot is made once, stays in that list and is switched to the commit of each landing; its
//! build folders (`gen-check`, `worktree build-dir`) follow the worktree's name, so they stay warm too, and they replace the per-branch ones.
//! What the rest of the tool knows of a slot is [`crate::kept_folders::land_slots`]: a numbered folder, one OS lock, the lock read by the eviction.
//!
//! - **Lock:** a slot is held under ONE lock for the whole landing (`slot-<k>.lock` under the git folder); the kernel drops it when the holder
//!   ends, however it ends, so nothing is judged from a pid read earlier (rule 53). A held slot is skipped; every slot skipped stops the
//!   landing with the reasons, before any push or dispatch.
//! - **What is land's own:** the record `slot-<k>.record` is written BEFORE the slot is made or switched (run, branch, target commit,
//!   `in-use`, the commit the slot was at) and again at the end (`ended`, with the commits land made there and the untracked files the landing
//!   left). A slot is reused only when no merge, rebase, cherry-pick or revert is unfinished, no tracked file is changed, its HEAD is a
//!   commit land recorded, no process works inside it and every untracked file is one the record lists; a killed landing has no list, so an
//!   untracked file then makes the slot foreign. A slot that is not land's own is skipped with the reason (the file is named) and never
//!   cleaned. After a red landing nothing is cleaned until the slot's next use. The removal functions of `worktree` keep a held slot and never
//!   expire an idle one (`worktree::inventory`, one lock for the whole removal).
//! - **The switch** leaves no file of the earlier branch: before and after the checkout every untracked file that is not ignored, then the ignored ones
//!   except what `docs/prerequisites.toml` declares (`provides`: `node_modules`, ...), the `target` folders and `.cargo`: those
//!   stay warm, and a prerequisite whose input changed is renewed by `worktree ready` from its content key, not from its existence.
//! - **Setting:** `git config paddock.landSlots` (default 2, at most 8). `./dev worktree add` could take a free slot of the same pool later.

use crate::ci_host::prune;
use crate::kept_folders::land_slots::{build_folders, kept_builds, land_lock_path, land_record_path, land_slot_name};
use crate::worktree::git::{Repo, git_at};
use crate::worktree::pool::{self, Taken};
use paddock_ci_config::settings::PADDOCK_PRUNE_UNIT;
use paddock_env::{There, there};
use paddock_proc::InstanceLock;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The slots a landing may use when `paddock.landSlots` is not set.
pub const DEFAULT_SLOTS: usize = 2;
/// The most slots the setting may name.
pub const MAX_SLOTS: usize = 8;
/// The git config key of the slot count.
pub const SETTING: &str = "paddock.landSlots";
/// The size limit of one slot's build folders: 20 GiB, so 40 GiB for the two (user decision 788 follow-up; docs/kept-folders.toml, entry
/// `land-slot-builds`). Measured 2026-12-20: one landing's gen-check folder 22.6 GiB, 13.2 GiB for another, its build folder 2 to 3 GiB.
///
/// It stays for the same reason as [`crate::pre_push::kept::CAP_GB`] (roadmap 1879).
pub const BUILD_CAP_BYTES: u64 = 20 * (1 << 30);

/// The slot count of this repository.
pub fn slot_count(repo: &Repo) -> usize {
    let set = repo.git().setting(&[], SETTING).unwrap_or_else(|why| {
        crate::log_text::eline(&format!(
            "::warning::{SETTING} is not known, so {DEFAULT_SLOTS} landing slots are used: {why}"
        ));
        None
    });
    set.and_then(|t| t.parse::<usize>().ok())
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
    /// The commits land knows in the slot besides the target: the one the slot was at before the switch, and each commit land itself made
    /// after it (the merge of main, the numbering, the growth release).
    pub heads: Vec<String>,
    /// The untracked files (not ignored) the landing left when it ended; `None` while it is in use or when it was killed, which makes any
    /// untracked file in the slot foreign.
    pub untracked: Option<Vec<String>>,
}

impl Record {
    /// The text written to `slot-<k>.record`.
    pub fn render(&self) -> String {
        let state = match self.state {
            State::InUse => "in-use",
            State::Ended => "ended",
        };
        let mut out = format!(
            "state={state}\nrun={}\nbranch={}\ntarget={}\nheads={}\n",
            self.run,
            self.branch,
            self.target,
            self.heads.join(" ")
        );
        if let Some(list) = &self.untracked {
            out.push_str("untracked-list=yes\n");
            for f in list.iter().filter(|f| !f.contains('\n')) {
                out.push_str(&format!("untracked={f}\n"));
            }
        }
        out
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
        let untracked = field("untracked-list").map(|_| {
            text.lines()
                .filter_map(|l| l.strip_prefix("untracked="))
                .map(str::to_string)
                .collect()
        });
        Some(Record {
            state,
            run: field("run")?.to_string(),
            branch: field("branch")?.to_string(),
            target,
            heads: field("heads")?.split_whitespace().map(str::to_string).collect(),
            untracked,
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
    /// The tracked files that differ from `HEAD` (`git status --porcelain` lines, without untracked files).
    pub tracked_changed: Vec<String>,
    /// The name of an unfinished merge, rebase, cherry-pick or revert.
    pub unfinished: Option<&'static str>,
    /// The untracked files that are not ignored.
    pub untracked: Vec<String>,
}

/// Whether a slot that exists may be used again: `Err` says what is there that land did not leave. Never cleans anything.
pub fn judge(record: Option<&Record>, tree: &Tree) -> Result<(), String> {
    if let Some(what) = tree.unfinished {
        return Err(format!("an unfinished {what} is in it"));
    }
    if !tree.tracked_changed.is_empty() {
        let shown = tree.tracked_changed.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        let more = tree.tracked_changed.len().saturating_sub(3);
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        return Err(format!("tracked files in it are changed: {shown}{more}"));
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
    let foreign: Vec<&str> = match &rec.untracked {
        Some(list) => tree.untracked.iter().filter(|f| !list.contains(f)).map(String::as_str).collect(),
        None => tree.untracked.iter().map(String::as_str).collect(),
    };
    if !foreign.is_empty() {
        let shown = foreign.iter().take(3).copied().collect::<Vec<_>>().join(", ");
        let more = foreign.len().saturating_sub(3);
        let why = if rec.untracked.is_some() {
            "untracked files land did not leave"
        } else {
            "untracked files and no list of what land left (it was cut short)"
        };
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        return Err(format!("{why}: {shown}{more}"));
    }
    Ok(())
}

/// The line-ending settings of the machine's git: the only part of its configuration a slot's reads and switch take over. A slot is a
/// checkout written by the machine's git (`core.autocrlf=true` writes CRLF files), and the tool's scrubbed reader, which reads no global
/// configuration, saw every such file as changed (Windows run 11260: 11 slot tests, "tracked files in it are changed"). Everything else
/// stays scrubbed: a global `core.excludesFile` must not hide an untracked file of somebody's from the foreign check nor let the switch
/// delete it, and no secret of the environment reaches git's filters. Read once per claim, with the machine's own environment.
pub fn machine_line_endings(dir: &Path) -> Vec<String> {
    line_endings_from(crate::git_env::git().arg("-C").arg(dir).arg("config"))
}

/// [`machine_line_endings`] from one configuration file (a test's), not the machine's.
pub fn line_endings_from_file(file: &Path) -> Vec<String> {
    let mut cmd = crate::git_env::git();
    cmd.args(["config", "--file"]).arg(file);
    line_endings_from(&mut cmd)
}

fn line_endings_from(cmd: &mut std::process::Command) -> Vec<String> {
    const KEYS: [&str; 3] = ["core.autocrlf", "core.eol", "core.safecrlf"];
    // probe-quiet: exit status 1 is "no such key" (an answer); any other ending is warned below.
    let out = cmd.args(["--get-regexp", "^core\\.(autocrlf|eol|safecrlf)$"]).output();
    let out = match out {
        // Exit status 1 is "no such key": the answer is empty. Anything else is a git that could not read its configuration.
        Ok(o) if matches!(o.status.code(), Some(0 | 1)) => o,
        Ok(o) => {
            eprintln!(
                "::warning::land: git config ended with {}: the slot is read without the machine's line-ending settings",
                o.status
            );
            return Vec::new();
        }
        Err(e) => {
            eprintln!("::warning::land: git config could not start ({e}): the slot is read without the machine's line-ending settings");
            return Vec::new();
        }
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(k, _)| KEYS.contains(k))
        .map(|(k, v)| format!("{k}={v}"))
        .collect()
}

/// The git of one slot's checkout: the tool's scrubbed reader plus the machine's line-ending settings ([`machine_line_endings`]).
struct SlotGit {
    git: crate::git::Git<'static>,
    cfg: Vec<String>,
}

impl SlotGit {
    fn new(path: &Path, cfg: Vec<String>) -> SlotGit {
        SlotGit { git: git_at(path), cfg }
    }

    fn of(path: &Path) -> SlotGit {
        SlotGit::new(path, machine_line_endings(path))
    }

    fn text(&self, args: &[&str]) -> Result<String, crate::git::GitError> {
        let mut all: Vec<&str> = Vec::new();
        for c in &self.cfg {
            all.push("-c");
            all.push(c);
        }
        all.extend(args);
        self.git.text(&all)
    }
}

fn short(sha: &str) -> &str {
    &sha[..9.min(sha.len())]
}

/// The ignored paths of a slot that the switch removes: every one of `ignored` (a folder with a trailing `/`) except a `target` or `.cargo`
/// folder, the owner record, and what a prerequisite `provides` (the path itself, a folder it lies in, or a file or folder in it).
pub fn ignored_to_remove(ignored: &[String], provides: &[String]) -> Vec<String> {
    ignored
        .iter()
        .filter(|p| {
            let path = p.trim_end_matches('/');
            let kept_name = path
                .split('/')
                .any(|c| c == "target" || c == ".cargo" || c == crate::disk::record::FILE);
            let provided = provides.iter().any(|q| {
                let q = q.trim_end_matches('/');
                q == path || q.starts_with(&format!("{path}/")) || path.starts_with(&format!("{q}/"))
            });
            !(kept_name || provided)
        })
        .cloned()
        .collect()
}

/// The untracked files of a checkout that are not ignored (one start, NUL separated so a name with a space or a quote is exact).
fn untracked_in(git: &SlotGit) -> Result<Vec<String>, String> {
    git.git
        .listed(&["--others", "--exclude-standard"])
        .map_err(|e| format!("git ls-files: {e}"))
}

/// Reads a checkout the way [`judge`] needs.
pub fn read_tree(path: &Path) -> Result<Tree, String> {
    read_tree_with(&SlotGit::of(path))
}

fn read_tree_with(git: &SlotGit) -> Result<Tree, String> {
    let said = git
        .git
        .uncommitted_told(&settings_of(git), &["--untracked-files=all"])
        .map_err(String::from)?;
    tree_from(git, said, untracked_in(git)?)
}

fn settings_of(git: &SlotGit) -> Vec<&str> {
    git.cfg.iter().flat_map(|c| ["-c", c.as_str()]).collect()
}

/// The tree, from git's two answers about new files: the entries of `git status` (`said`) and the list of `git ls-files` (`untracked`).
/// A list that broke off without an error would hide a file from the judgement, and the switch deletes it: so the two must agree.
fn tree_from(git: &SlotGit, said: Vec<String>, untracked: Vec<String>) -> Result<Tree, String> {
    let text = |args: &[&str]| git.text(args).map_err(|e| format!("git {}: {e}", args.join(" ")));
    let is_new = |entry: &String| entry.starts_with("??");
    let new = said.iter().filter(|e| is_new(e)).count();
    if new != untracked.len() {
        return Err(format!(
            "which new files are in it is not known: git status names {new} and git ls-files {}",
            untracked.len()
        ));
    }
    let mut tracked_changed = said;
    tracked_changed.extend(git.git.told_not_to_look(&settings_of(git), &[]).map_err(String::from)?);
    tracked_changed.retain(|e| !is_new(e));
    let git_dir = text(&["rev-parse", "--absolute-git-dir"])?;
    Ok(Tree {
        head: text(&["rev-parse", "HEAD"])?.trim().to_string(),
        tracked_changed: tracked_changed.iter().map(|l| l.trim().to_string()).collect(),
        unfinished: crate::worktree::git::unfinished_in(Path::new(git_dir.trim()))?,
        untracked,
    })
}

/// What a claim needs from the machine, each behind a seam so a test hands its own.
pub struct Env<'a> {
    /// Whether the running compile cache server was started with this worktree among its base folders.
    pub known_to_cache: &'a dyn Fn(&Path) -> bool,
    /// The working folders of the running processes (`worktree::procs::process_folders`).
    pub process_folders: &'a dyn Fn() -> Result<Vec<PathBuf>, String>,
    /// The machine's line-ending settings for a checkout ([`machine_line_endings`]; a test hands its own).
    pub line_endings: &'a dyn Fn(&Path) -> Vec<String>,
    /// Where the kept build folders live (the parent of the worktree root), when known.
    pub dev_targets: Option<PathBuf>,
}

/// One held slot: the lock and its checkout, until the value is dropped.
pub struct Slot {
    _lock: InstanceLock,
    path: PathBuf,
    record: PathBuf,
    rec: Record,
    k: usize,
    dev_targets: Option<PathBuf>,
    /// The machine's line-ending settings, read at the claim.
    cfg: Vec<String>,
    /// The size limit of each build folder ([`BUILD_CAP_BYTES`]; a test sets a small one).
    cap: u64,
    /// Which files the landing left was asked before its CI wait ([`Slot::record_untracked`]), with or without an answer.
    listed: bool,
    /// The slot was given up unused: dropping it writes no end and cuts nothing, the record stays what the last user left.
    skipped: bool,
}

/// The slots one claim saw, and the notice for the first use of a slot.
pub enum Claimed {
    /// A slot is held and switched to the target.
    Slot(Box<Slot>, Vec<String>),
    /// No slot could be used: one reason per slot, in order.
    Busy(Vec<String>),
}

fn write_record(path: &Path, rec: &Record) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    paddock_env::write_atomic(path, rec.render().as_bytes(), false).map_err(|e| format!("{}: {e}", path.display()))
}

/// The record at `path`; `None` when there is none, or a text that is not one.
fn read_record(path: &Path) -> Result<Option<Record>, String> {
    match there(std::fs::read_to_string(path)) {
        There::Yes(text) => Ok(Record::parse(&text)),
        There::No => Ok(None),
        There::NotKnown(e) => Err(format!("its record {} cannot be read: {e}", path.display())),
    }
}

/// Takes the first slot that is free and is land's own, switches it to `target` and returns it. A held, foreign, unreadable or busy slot is
/// skipped with its reason; the others are tried. Nothing in a skipped slot is touched.
pub fn claim(repo: &Repo, root: &Path, branch: &str, target: &str, run: &str, env: &Env) -> Result<Claimed, String> {
    let mut why = Vec::new();
    let new_record = |heads: Vec<String>| Record {
        state: State::InUse,
        run: run.to_string(),
        branch: branch.to_string(),
        target: target.to_string(),
        heads,
        untracked: None,
    };
    // The processes are read once, and only when a slot exists to look at.
    let mut processes: Option<Result<Vec<PathBuf>, String>> = None;
    let mut notes: Vec<String> = Vec::new();
    let mut process_notice = false;
    for k in 1..=slot_count(repo) {
        let name = land_slot_name(k);
        let record_path = land_record_path(repo, k);
        // The record of a slot that is made now is written BEFORE it is made, so a landing killed in between leaves what it was doing.
        let mut write_first = || write_record(&record_path, &new_record(Vec::new()));
        let taken = match pool::take(repo, root, &name, &land_lock_path(repo, k), "land", target, &mut write_first) {
            Ok(t) => t,
            Err(e) => {
                why.push(format!("{name} could not be made: {e}; the next slot is tried"));
                continue;
            }
        };
        let (lock, path, made) = match taken {
            Taken::Held => {
                why.push(match read_record(&record_path) {
                    Ok(Some(r)) if r.state == State::Ended => format!(
                        "{name} is held, though its last landing ({}) has ended: the disk clean looks at a build folder of it, or a landing just begins",
                        r.branch
                    ),
                    Ok(Some(r)) => format!("{name} is held by another landing (landing {})", r.branch),
                    Ok(None) => format!("{name} is held by another landing"),
                    Err(e) => format!("{name} is held by another landing ({e})"),
                });
                continue;
            }
            Taken::Foreign(w) => {
                why.push(format!("{name} is not usable: {w}; the next slot is tried"));
                continue;
            }
            Taken::Ready { lock, path, made } => (lock, path, made),
        };
        let cfg = (env.line_endings)(&path);
        let mut slot = Slot {
            _lock: lock,
            path: path.clone(),
            record: record_path.clone(),
            rec: new_record(Vec::new()),
            k,
            dev_targets: env.dev_targets.clone(),
            cap: BUILD_CAP_BYTES,
            cfg: cfg.clone(),
            listed: false,
            skipped: false,
        };
        if made {
            write_record(&record_path, &slot.rec)?;
        } else {
            slot.skipped = true;
            // The process list first (`lsof` can take a minute), the tree last, right before the judgement and the clean.
            let procs = processes.get_or_insert_with(|| (env.process_folders)());
            let inside = match procs {
                Ok(folders) => crate::worktree::procs::any_inside(folders, &path)
                    .then(|| "a process works inside it: close it or wait until it ends".to_string()),
                // Where no list exists at all (Windows) the claim goes on, with a notice; a list that FAILED to be read skips the slot (ER-33).
                Err(e) if e.contains("not implemented on this OS") => {
                    if !process_notice {
                        notes.push(format!(
                            "which processes work inside a slot cannot be read on this OS ({e}): slots are judged without it"
                        ));
                        process_notice = true;
                    }
                    None
                }
                Err(e) => Some(format!("the process list cannot be read ({e})")),
            };
            let tree = match read_tree_with(&SlotGit::new(&path, cfg.clone())) {
                Ok(t) => t,
                Err(e) => {
                    why.push(format!("{name} could not be read ({e}); repair what this names, then land again"));
                    continue;
                }
            };
            let judged = match inside {
                Some(w) => Err(w),
                None => read_record(&record_path).and_then(|old| judge(old.as_ref(), &tree).map(|()| old)),
            };
            let old = match judged {
                Ok(old) => old,
                Err(w) => {
                    let next = if w.starts_with("a process") || w.starts_with("the process list") {
                        "close what runs there or try again later".to_string()
                    } else {
                        let at = crate::ci_tool::quote(&path.display().to_string());
                        format!(
                            "look at it with `git -C {at} status`. Files that git doesn't track: save what you need and delete them, and the slot is \
                             used again. Anything else: `./dev worktree release {at}`, then `./dev worktree drop {at}`, which names what still holds it"
                        )
                    };
                    why.push(format!("{name} holds work land did not leave: {w}; {next}"));
                    continue;
                }
            };
            let mut heads = old.map(|r| r.heads).unwrap_or_default();
            heads.push(tree.head.clone());
            slot.rec = new_record(heads);
            // From here the slot is used: its record says so, whether the switch works or not.
            slot.skipped = false;
            if let Err(e) = slot.switch(target) {
                why.push(format!("{name} could not be switched: {e}"));
                // The record keeps the old HEAD among its heads, so the next claim finds the slot land's own.
                slot.skipped = true;
                continue;
            }
        }
        if !(env.known_to_cache)(&path) {
            notes.push(format!(
                "{name} isn't known to the compile cache: its compiles are cold until the cache server is restarted (`./dev sccache restart`)"
            ));
        }
        return Ok(Claimed::Slot(Box::new(slot), std::mem::take(&mut notes)));
    }
    Ok(Claimed::Busy(why))
}

impl Slot {
    fn git(&self) -> SlotGit {
        SlotGit::new(&self.path, self.cfg.clone())
    }

    /// The checkout.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A smaller limit for each build folder, for a test of the cut.
    #[cfg(test)]
    pub fn with_cap(&mut self, cap: u64) {
        self.cap = cap;
    }

    /// The slot's number.
    pub fn index(&self) -> usize {
        self.k
    }

    /// Switches a slot this value holds and has judged land's own to `target`, leaving no file of the earlier branch: the untracked files
    /// first (so a file the new commit tracks cannot block the checkout), the record (before the checkout), the checkout, the files that
    /// only the earlier commit ignored, then the ignored files except what the new tree keeps warm.
    fn switch(&mut self, target: &str) -> Result<(), String> {
        let git = self.git();
        let run = |args: &[&str]| {
            git.text(args)
                .map_err(|e| format!("git {} in {}: {e}", args.join(" "), self.path.display()))
        };
        pool::clean_untracked(&|a| git.text(a).map_err(|e| e.to_string()))?;
        write_record(&self.record, &self.rec)?;
        run(&["checkout", "--quiet", "--detach", target])?;
        // What only the earlier commit ignored is a new file now, and the push check would take it for an uncommitted change (roadmap 2151).
        pool::clean_untracked(&|a| git.text(a).map_err(|e| e.to_string()))?;
        let ignored = git.git.listed(&["--others", "--ignored", "--exclude-standard", "--directory"]);
        let ignored = ignored.map_err(|e| format!("which ignored files are in {} is not known: {e}", self.path.display()))?;
        let mut provides: Vec<String> = Vec::new();
        if let Some(reg) = crate::prerequisites::registry::load(&self.path)? {
            // What a prerequisite provides stays only while its stamp still matches its inputs at the new commit: `worktree ready` then finds it
            // current by content. A stale one goes, so it is made again, never mistaken for the new tree's.
            let stale = crate::prerequisites::stale_provides(&self.path, &reg);
            provides = reg
                .entries
                .iter()
                .flat_map(|e| e.provides.clone())
                .filter(|p| !stale.contains(p))
                .collect();
        }
        let gone = ignored_to_remove(&ignored, &provides);
        // per-item: one git start per 200 paths, not per path
        for chunk in gone.chunks(200) {
            // conformance: scoped-cleanup — see `pool::clean_untracked`; the pathspec is only paths git listed as ignored in this slot.
            let mut args: Vec<&str> = vec!["clean", "-fdXq", "--"];
            args.extend(chunk.iter().map(String::as_str));
            run(&args)?;
        }
        Ok(())
    }

    /// Switches the slot this world holds to the commit of its next landing (a second round, or the next branch of a queue): the same switch as
    /// a claim, for a slot that is already held. The untracked files it has now are its own.
    pub fn reuse(&mut self, branch: &str, target: &str, run: &str) -> Result<(), String> {
        let tree = read_tree_with(&self.git())?;
        // The slot is still land's own, judged as a claim judges it: no tracked file changed, nothing unfinished, a HEAD land knows and no
        // untracked file but those recorded before the wait (a later `git add --all` would commit somebody's edit).
        judge(Some(&self.rec), &tree).map_err(|w| format!("the slot is not land's own any more: {w}"))?;
        let mut heads = self.rec.heads.clone();
        if !heads.contains(&tree.head) {
            heads.push(tree.head);
        }
        self.rec = Record {
            state: State::InUse,
            run: run.to_string(),
            branch: branch.to_string(),
            target: target.to_string(),
            heads,
            untracked: None,
        };
        self.listed = false;
        self.switch(target)
    }

    /// Records the untracked files the landing has made so far (generator output of the push check), before it waits for CI: a file that
    /// appears later is foreign to the next use or to a second round.
    pub fn record_untracked(&mut self) {
        self.listed = true;
        if let Err(e) = self.list_files() {
            eprintln!("{}", self.files_not_known(&e));
        }
        self.say(write_record(&self.record, &self.rec));
    }

    /// Takes the files that are there now for the landing's. Without a list every one of them is foreign to the next use.
    fn list_files(&mut self) -> Result<(), String> {
        self.rec.untracked = None;
        self.rec.untracked = Some(untracked_in(&self.git())?);
        Ok(())
    }

    fn files_not_known(&self, e: &str) -> String {
        format!(
            "::warning::land: which files the landing left in slot {k} is not known: {e}. They stay, and no landing uses this slot while it holds a \
             file that git neither tracks nor ignores. Next step: `git -C {path} status` lists them; save what you need and delete them, then the \
             slot is used again",
            k = self.k,
            path = crate::ci_tool::quote(&self.path.display().to_string())
        )
    }

    fn say(&self, recorded: Result<(), String>) {
        if let Err(e) = recorded {
            eprintln!("{}", self.not_recorded(&e));
        }
    }

    fn not_recorded(&self, e: &str) -> String {
        format!(
            "::warning::land: what the landing did in slot {} is not recorded whole, so the next one may not use that slot: {e}",
            self.k
        )
    }

    /// The landing is over: the record says so with the files it left, and each build folder of the slot is cut to its limit while the lock
    /// is still held. Returns what was removed or could not be, one line each, for the landing's log.
    pub fn finish(mut self) -> Vec<String> {
        self.end()
    }

    fn end(&mut self) -> Vec<String> {
        if self.skipped {
            return Vec::new();
        }
        self.skipped = true;
        self.rec.state = State::Ended;
        // What was asked before the CI wait stays, also when it got no answer: a file saved while CI ran is not the landing's, so the next claim
        // finds it foreign. Only a landing that never asked (it ended before its push check) takes the files as they are now.
        let mut lines = Vec::new();
        if !self.listed
            && let Err(e) = self.list_files()
        {
            lines.push(self.files_not_known(&e));
        }
        if let Err(e) = write_record(&self.record, &self.rec) {
            lines.push(format!("::warning::land: the end of slot {} could not be recorded: {e}", self.k));
            return lines;
        }
        lines.extend(cap_builds_of(&self.path, self.cap, self.dev_targets.as_deref()));
        lines
    }

    /// Records the commit land itself just made in the slot (the merge of main, the numbering, the growth release; only land's own commits
    /// are named, never one found there), so the next use knows it.
    pub fn note_head(&mut self) {
        let sha = match self.git().text(&["rev-parse", "HEAD"]) {
            Ok(sha) => sha,
            Err(e) => return self.say(Err(format!("git rev-parse HEAD: {e}"))),
        };
        let sha = sha.trim().to_string();
        if !self.rec.knows(&sha) {
            self.rec.heads.push(sha);
            self.say(write_record(&self.record, &self.rec));
        }
    }
}

/// Cuts each build folder of the held checkout `path` to `cap` bytes, the incremental caches first, then the folder. The lines it printed,
/// and a warning for each folder it could not cut.
fn cap_builds_of(path: &Path, cap: u64, dev_targets: Option<&Path>) -> Vec<String> {
    // The cap in KiB (the prune unit setting set to `kb`) and the home folder the removal guard refuses.
    let mut env: HashMap<String, String> = HashMap::from([(PADDOCK_PRUNE_UNIT.name.to_string(), "kb".to_string())]);
    env.extend(crate::process_env::var("HOME").map(|home| ("HOME".to_string(), home)));
    let mut said = Vec::new();
    let of = |found: crate::kept_folders::Folders, said: &mut Vec<String>| {
        said.extend(found.unread.iter().map(|(p, why)| {
            format!(
                "::warning::land: {} is not cut to its cap: {why}. Next step: give this user the right to read it",
                p.display()
            )
        }));
        found.folders
    };
    let mut folders = of(build_folders(path), &mut said);
    folders.extend(of(dev_targets.map(|d| kept_builds(path, d)).unwrap_or_default(), &mut said));
    // per-item: one size walk per build folder of the slot (a handful), no process
    for dir in folders {
        let mut out = Vec::new();
        if let Err(e) = prune::cap_folder(&env, &dir, cap.div_ceil(1024), &mut out) {
            said.push(format!("::warning::land: {} could not be cut to its cap: {e}", dir.display()));
        }
        said.extend(String::from_utf8_lossy(&out).lines().map(str::to_string));
    }
    said
}

impl Drop for Slot {
    /// A slot dropped without [`Slot::finish`] (an early return, a panic) ends the same way; its lines go to the error output, not into the landing's log.
    fn drop(&mut self) {
        self.end().iter().for_each(|line| eprintln!("{line}"));
    }
}

#[cfg(test)]
mod tests;
