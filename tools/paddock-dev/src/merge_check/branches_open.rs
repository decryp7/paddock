//! `./dev branches open`: every pushed branch that is neither in `origin/main` nor in an open train (user decision 423),
//! except `measure/*`, which never land: of those it says how many there are and how old the oldest is.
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

use crate::worktree::branches::{self, Listed};
use crate::worktree::note::Note;
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// A branch with no green record and a last commit this many days old or older is stale: its owner says keep or drop.
pub const STALE_DAYS: u64 = 7;

/// Where the facts come from (the tests' stand-in has canned answers and counts its git starts).
pub trait Source {
    /// The server's branches that are not in `base` ([`branches::not_in`]): one start for every branch.
    fn not_in_base(&self, base: &str) -> Result<Vec<Listed>, String>;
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
    open_among(src, &src.not_in_base(base)?, base, now, with_trials)
}

/// [`open_branches`] among `all`, the listing the caller has read already.
fn open_among(src: &dyn Source, all: &[Listed], base: &str, now: u64, with_trials: bool) -> Result<Vec<Open>, String> {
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
    let worktrees = crate::log_text::or_warn(src.worktrees(), "who owns these branches is not known").unwrap_or_default();
    let owners = owners(&worktrees);
    let mut out = Vec::new();
    for b in all.iter().filter(|b| !b.never_lands() && !in_train.contains(&b.name)) {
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

/// One line about the branches of `all` that never land by their name (`trailers::never_lands`), which stand in no list; nothing when there is none.
fn measurements(all: &[Listed], base: &str, now: u64) -> Option<String> {
    let dates = all.iter().filter(|b| crate::trailers::never_lands(&b.name)).map(|b| b.date);
    let (count, oldest) = (dates.clone().count(), dates.min()?);
    Some(format!(
        "{count} measure/* or job/* {} commits that {base} lacks, the oldest {} d old; they never land, so whoever has read a result can delete its branch",
        if count == 1 { "branch holds" } else { "branches hold" },
        now.saturating_sub(oldest) / 86_400
    ))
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
    /// Reads the pre-push record of a head (its id), given the repository root, the head and the base. The reader lives in the `gates`
    /// layer (`pre_push::open_records::pass_record`) and is passed in by the caller, because this module's layer does not use it.
    pub records: PassRecord,
}

/// The pre-push record reader a caller passes in: root, head, base, and the record's id when the head has a green one.
pub type PassRecord = fn(&Path, &str, &str) -> Option<String>;

impl Source for Real<'_> {
    fn not_in_base(&self, base: &str) -> Result<Vec<Listed>, String> {
        branches::not_in(&crate::git::Git::new(self.root), &[branches::SERVER], base)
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
        (self.records)(self.root, head, base)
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
pub fn command(root: Option<&Path>, base: &str, trials: bool, records: PassRecord) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root)?;
    let now = crate::worktree::note::now_secs();
    let src = Real {
        root: &root,
        trials,
        records,
    };
    let (all, open) = src
        .not_in_base(base)
        .and_then(|all| open_among(&src, &all, base, now, trials).map(|open| (all, open)))
        .map_err(|e| CliError::failure(e).with_hint("Run `git fetch origin` first; this command never fetches."))?;
    let mut text: Vec<String> = open.iter().map(line).collect();
    if text.is_empty() {
        text.push(format!("no pushed branch is outside {base} and the open trains"));
    }
    let measured = measurements(&all, base, now);
    text.extend(measured.clone());
    let data = json!(
        open.iter()
            .map(|o| json!({
                "branch": o.name, "head": o.head, "date": o.date, "days": o.days, "owner": o.owner,
                "record": record_text(&o.record), "standing": format!("{:?}", o.standing).to_lowercase(),
            }))
            .collect::<Vec<_>>()
    );
    Ok(Report::new(
        json!({"base": base, "branches": data, "measurements": measured}),
        text.join("\n"),
    ))
}

#[cfg(test)]
mod tests;
