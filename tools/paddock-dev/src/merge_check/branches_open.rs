//! `./dev branches open`: every pushed branch that is neither in `origin/main` nor in an open train (user decision 423).
//!
//! Finished work sat on pushed branches that no train named, and a train's cut-off did not know about it. This lists them: the head, the
//! date of the last commit, the owner (from the worktree's lock note, when a worktree holds the branch) and whether the head has a green
//! pre-push record (the one reader of them, [`crate::pre_push::known::find`]) or, with `--trials`, a green trial. `merge ready-check` prints
//! the same list at the end of its run: the green ones are offered as candidates, the stale ones are named with a keep-or-drop line.
//!
//! **Cost (rule 85).** The refs are read by ONE `git for-each-ref` for every branch not in `origin/main`; each open train costs one more
//! (`--merged <train>`), so a run costs `1 + trains` git starts whatever the number of branches (a budget test counts them). The pass
//! records are files read one per branch (and the trial reader, only with `--trials`, is one network call per branch: both marked
//! `per-item`). It never fetches and writes nothing: run `git fetch origin` first for a current answer.

use crate::pre_push::known::{self, Lookups};
use crate::pre_push::train_split::Landing;
use crate::worktree::note::Note;
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Refs the tools make, never a branch of somebody's work: trains and their sync, trial and throwaway refs.
const TOOL_PREFIXES: [&str; 4] = ["train/", "sync/", "trial/", "throwaway/"];

/// A branch with no green record and a last commit this many days old or older is stale: its owner says keep or drop.
pub const STALE_DAYS: u64 = 7;

/// One remote branch not in main.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// The name without `origin/`.
    pub name: String,
    /// The head commit.
    pub head: String,
    /// The committer date of the head, seconds since the epoch.
    pub date: u64,
}

/// Where the facts come from (the tests' stand-in has canned answers and counts its git starts).
pub trait Source {
    /// `git for-each-ref refs/remotes/origin --no-merged <base> --format=...` as [`parse_listing`] reads it: one start for every branch.
    fn not_in_base(&self, base: &str) -> Result<String, String>;
    /// The names (one per line, `origin/<name>`) of the remote branches contained in the open train `train`: one start per train.
    fn merged_into(&self, train: &str) -> Result<String, String>;
    /// `git worktree list --porcelain`: which worktree holds which branch and the lock note that says who owns it.
    fn worktrees(&self) -> Result<String, String>;
    /// The id of the green pre-push pass record of `head`, read from the record store.
    fn pass_record(&self, head: &str, base: &str) -> Option<String>;
    /// Whether `branch` at `head` has a green trial (`Some(true)`), looked up only when asked (`None`: not asked or not measured).
    fn trial_green(&self, branch: &str, head: &str) -> Option<bool>;
}

/// What the head of an open branch has on record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// A green pre-push pass record (its id).
    PrePush(String),
    /// A green trial run.
    Trial,
    /// No green record of either kind.
    None,
}

/// How an open branch stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// A green record: finished, offered to the next train.
    Candidate,
    /// No green record, and its last commit is recent: work in progress.
    Working,
    /// No green record and its last commit is [`STALE_DAYS`] days old or older: keep or drop.
    Stale,
}

/// One branch of the answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    /// The branch name.
    pub name: String,
    /// Its head.
    pub head: String,
    /// The head's commit date (seconds).
    pub date: u64,
    /// Whole days from that date to now.
    pub days: u64,
    /// `<role>:<task>` of the worktree that holds it, when one does and says so.
    pub owner: Option<String>,
    /// What the head has on record.
    pub record: Record,
    /// Its standing.
    pub standing: Standing,
}

/// Reads the listing: lines of `<refname>\t<sha>\t<unix date>` for `origin/` branches; `origin` itself (the HEAD alias) and a line that
/// does not parse are skipped.
pub fn parse_listing(text: &str) -> Vec<Listed> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            let name = p.next()?.strip_prefix("origin/")?.to_string();
            let head = p.next()?.to_string();
            let date = p.next()?.trim().parse().ok()?;
            (!name.is_empty() && name != "HEAD" && p.next().is_none()).then_some(Listed { name, head, date })
        })
        .collect()
}

/// The owner of each branch some worktree holds, from its lock note.
pub fn owners(porcelain: &str) -> BTreeMap<String, String> {
    crate::worktree::git::parse_worktrees(porcelain)
        .into_iter()
        .filter_map(|w| {
            let note = Note::parse(w.locked.as_deref()?)?;
            Some((w.branch?, format!("{}:{}", note.role, note.task)))
        })
        .collect()
}

/// The answer: the branches not in `base`, minus the tools' refs and the ones an open train holds, with owner, record and standing.
pub fn open_branches(src: &dyn Source, base: &str, now: u64, with_trials: bool) -> Result<Vec<Open>, String> {
    let all = parse_listing(&src.not_in_base(base)?);
    // Open trains: the trains that are not in main (the listing is only branches not in the base).
    let trains: Vec<&Listed> = all.iter().filter(|b| b.name.starts_with("train/")).collect();
    let mut in_train: BTreeSet<String> = BTreeSet::new();
    for t in &trains {
        // per-item: one start per open train, however many branches there are
        for line in src.merged_into(&format!("origin/{}", t.name))?.lines() {
            if let Some(n) = line.trim().strip_prefix("origin/") {
                in_train.insert(n.to_string());
            }
        }
    }
    let owners = owners(&src.worktrees().unwrap_or_default());
    let mut out = Vec::new();
    for b in all
        .iter()
        .filter(|b| !TOOL_PREFIXES.iter().any(|p| b.name.starts_with(p)) && !in_train.contains(&b.name))
    {
        // per-item: the record is one small file of this head (and a trial lookup is one request, only with --trials)
        let record = match src.pass_record(&b.head, base) {
            Some(id) => Record::PrePush(id),
            None if with_trials && src.trial_green(&b.name, &b.head) == Some(true) => Record::Trial,
            None => Record::None,
        };
        let days = now.saturating_sub(b.date) / 86_400;
        let standing = match (&record, days >= STALE_DAYS) {
            (Record::None, true) => Standing::Stale,
            (Record::None, false) => Standing::Working,
            _ => Standing::Candidate,
        };
        out.push(Open {
            name: b.name.clone(),
            head: b.head.clone(),
            date: b.date,
            days,
            owner: owners.get(&b.name).cloned(),
            record,
            standing,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn record_text(r: &Record) -> String {
    match r {
        Record::PrePush(id) => format!("green pre-push {id}"),
        Record::Trial => "green trial".to_string(),
        Record::None => "no green record".to_string(),
    }
}

/// One line of the list.
pub fn line(o: &Open) -> String {
    format!(
        "{}  {}  {} d ago  {}  {}",
        o.name,
        &o.head[..o.head.len().min(10)],
        o.days,
        o.owner.as_deref().unwrap_or("no owner"),
        record_text(&o.record)
    )
}

/// The lines `merge ready-check` prints at the cut-off: the candidates, then each stale branch with its keep-or-drop line.
pub fn cutoff_lines(open: &[Open]) -> Vec<String> {
    let mut out = Vec::new();
    for o in open.iter().filter(|o| o.standing == Standing::Candidate) {
        out.push(format!("candidate: {}", line(o)));
    }
    for o in open.iter().filter(|o| o.standing == Standing::Stale) {
        out.push(format!(
            "stale: {}\n  keep or drop? Keep: push a commit, or name it for a train. Drop: ask {} to delete it (`git push origin --delete {}`).",
            line(o),
            o.owner.as_deref().unwrap_or("its author"),
            o.name
        ));
    }
    out
}

/// The real source: git in `root`, the pre-push record store and (with `--trials`) the member trial reader.
pub struct Real<'a> {
    /// The repository root.
    pub root: &'a Path,
    /// Whether the trial reader may be asked.
    pub trials: bool,
}

struct NoLookups;

impl Lookups for NoLookups {
    fn ls_remote(&self, _: &str) -> Option<String> {
        None
    }
    fn ci_green(&self, _: &str) -> Result<u64, String> {
        Err("not looked up here: this list reads pass records only".into())
    }
    fn landing(&self, _: &str) -> Landing {
        Landing::NotHeld("not looked up here".into())
    }
}

impl Source for Real<'_> {
    fn not_in_base(&self, base: &str) -> Result<String, String> {
        crate::git::Git::new(self.root)
            .text(&[
                "for-each-ref",
                "refs/remotes/origin",
                "--no-merged",
                base,
                "--format=%(refname:short)\t%(objectname)\t%(committerdate:unix)",
            ])
            .map_err(|e| format!("the branches not in {base} cannot be listed: {e}"))
    }

    fn merged_into(&self, train: &str) -> Result<String, String> {
        crate::git::Git::new(self.root)
            .text(&[
                "for-each-ref",
                "refs/remotes/origin",
                "--merged",
                train,
                "--format=%(refname:short)",
            ])
            .map_err(|e| format!("the branches in {train} cannot be listed: {e}"))
    }

    fn worktrees(&self) -> Result<String, String> {
        crate::git::Git::new(self.root)
            .text(&["worktree", "list", "--porcelain"])
            .map_err(|e| format!("the worktrees cannot be listed: {e}"))
    }

    fn pass_record(&self, head: &str, base: &str) -> Option<String> {
        let state = crate::git::state_dir(self.root);
        let (found, _) = known::find(
            self.root,
            &state,
            None,
            std::slice::from_ref(&head.to_string()),
            &[base],
            &NoLookups,
        );
        found?.first().map(|e| e.id())
    }

    fn trial_green(&self, branch: &str, head: &str) -> Option<bool> {
        if !self.trials {
            return None;
        }
        let answer = super::member_trial::Reader::read(&super::member_trial::Real, self.root, branch, head, &[]);
        let step = super::member_trial::interpret(answer, branch);
        Some(step.data["outcome"] == "green")
    }
}

/// `./dev branches open`.
pub fn command(root: Option<&Path>, base: &str, trials: bool) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root)?;
    let now = crate::worktree::note::now_secs();
    let open = open_branches(&Real { root: &root, trials }, base, now, trials)
        .map_err(|e| CliError::failure(e).with_hint("Run `git fetch origin` first; this command never fetches."))?;
    let mut text: Vec<String> = open.iter().map(line).collect();
    if text.is_empty() {
        text.push(format!("no pushed branch is outside {base} and the open trains"));
    }
    let data = json!(
        open.iter()
            .map(|o| json!({
                "branch": o.name, "head": o.head, "date": o.date, "days": o.days, "owner": o.owner,
                "record": record_text(&o.record), "standing": format!("{:?}", o.standing).to_lowercase(),
            }))
            .collect::<Vec<_>>()
    );
    Ok(Report::new(json!({"base": base, "branches": data}), text.join("\n")))
}

#[cfg(test)]
mod tests;
