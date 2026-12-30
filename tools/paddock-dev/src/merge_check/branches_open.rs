//! `./dev branches open`: every pushed branch that `origin/main` lacks (user decision 423), except `measure/*`, which never land: of those
//! it says how many there are and how old the oldest is.
//!
//! Finished work sat on pushed branches that nobody named. This lists them: the head, the date of the last commit, the owner (from the
//! worktree's lock note, when a worktree holds the branch) and whether the head has a green pre-push record (the one reader of them,
//! [`crate::pre_push::known::find`]) or, with `--trials`, a green trial.
//!
//! **Cost (rule 85).** The refs are read by ONE `git for-each-ref`, whatever the number of branches (a budget test counts the starts).
//! The pass records are files read one per branch (and the trial, only with `--trials`, is one network call per branch: both marked
//! `per-item`). It never fetches and writes nothing: run `git fetch origin` first for a current answer.

use crate::worktree::branches::{self, Listed};
use crate::worktree::note::Note;
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

/// A branch with no green record and a last commit this many days old or older is stale: its owner says keep or drop.
pub const STALE_DAYS: u64 = 7;

/// Where the facts come from (the tests' stand-in has canned answers and counts its git starts).
pub trait Source {
    /// The server's branches that are not in `base` ([`branches::not_in`]): one start for every branch.
    fn not_in_base(&self, base: &str) -> Result<Vec<Listed>, String>;
    /// `git worktree list --porcelain`: which worktree holds which branch and the lock note that says who owns it.
    fn worktrees(&self) -> Result<String, String>;
    /// The id of the green pre-push pass record of `head`, read from the record store. `Err` says why one that is there does not count.
    fn pass_record(&self, head: &str, base: &str) -> Result<Option<String>, String>;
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
    /// A pre-push record that does not count, and why: the branch may be finished all the same.
    Unused(String),
    /// No green record of either kind.
    None,
}

/// How an open branch stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// A green record: finished.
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

/// The branches of `all`, the listing of what is not in `base`, minus the tools' refs, with owner, record and standing.
fn open_among(src: &dyn Source, all: &[Listed], base: &str, now: u64, with_trials: bool) -> Result<Vec<Open>, String> {
    let worktrees = crate::log_text::or_warn(src.worktrees(), "who owns these branches is not known").unwrap_or_default();
    let owners = owners(&worktrees);
    let mut out = Vec::new();
    for b in all.iter().filter(|b| !b.never_lands()) {
        // per-item: the record is one small file of this head (and a trial lookup is one request, only with --trials)
        let record = match src.pass_record(&b.head, base) {
            Ok(Some(id)) => Record::PrePush(id),
            _ if with_trials && src.trial_green(&b.name, &b.head) == Some(true) => Record::Trial,
            Ok(None) => Record::None,
            Err(why) => Record::Unused(why),
        };
        let days = now.saturating_sub(b.date) / 86_400;
        let standing = match (&record, days >= STALE_DAYS) {
            (Record::None | Record::Unused(_), true) => Standing::Stale,
            (Record::None | Record::Unused(_), false) => Standing::Working,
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

/// One line about the measurement branches of `all`, which stand in no list because they never land; nothing when there is none.
fn measurements(all: &[Listed], base: &str, now: u64) -> Option<String> {
    let dates = all.iter().filter(|b| crate::trailers::is_measurement(&b.name)).map(|b| b.date);
    let (count, oldest) = (dates.clone().count(), dates.min()?);
    Some(format!(
        "{count} measure/* {} commits that {base} lacks, the oldest {} d old; they never land, so whoever has read a result can delete its branch",
        if count == 1 { "branch holds" } else { "branches hold" },
        now.saturating_sub(oldest) / 86_400
    ))
}

fn record_text(r: &Record) -> String {
    match r {
        Record::PrePush(id) => format!("green pre-push {id}"),
        Record::Trial => "green trial".to_string(),
        Record::Unused(why) => format!("no green record: {why}"),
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

/// The real source: git in `root`, the pre-push record store and (with `--trials`) the reader of trials.
pub struct Real<'a> {
    /// The repository root.
    pub root: &'a Path,
    /// Whether the trial reader may be asked.
    pub trials: bool,
    /// Reads the pre-push record of a head (its id), given the repository root, the head and the base. The reader lives in the `gates`
    /// layer (`pre_push::open_records::pass_record`) and is passed in by the caller, because this module's layer does not use it.
    pub records: PassRecord,
}

/// The pre-push record reader a caller passes in: root, head, base, and what [`Source::pass_record`] gives.
pub type PassRecord = fn(&Path, &str, &str) -> Result<Option<String>, String>;

impl Source for Real<'_> {
    fn not_in_base(&self, base: &str) -> Result<Vec<Listed>, String> {
        branches::not_in(&crate::git::Git::new(self.root), &[branches::SERVER], base)
            .map_err(|e| format!("the branches not in {base} cannot be listed: {e}"))
    }

    fn worktrees(&self) -> Result<String, String> {
        crate::git::Git::new(self.root)
            .text(&["worktree", "list", "--porcelain"])
            .map_err(|e| format!("the worktrees cannot be listed: {e}"))
    }

    fn pass_record(&self, head: &str, base: &str) -> Result<Option<String>, String> {
        (self.records)(self.root, head, base)
    }

    fn trial_green(&self, branch: &str, head: &str) -> Option<bool> {
        if !self.trials {
            return None;
        }
        let said = ask_trial(self.root, branch, head);
        crate::log_text::or_warn(said, &format!("whether {branch} has a green trial is not known"))
    }
}

/// Whether the newest trial of `branch` at `head` is green, as `./dev ci trial-verdict` says it.
fn ask_trial(root: &Path, branch: &str, head: &str) -> Result<bool, String> {
    let tool = crate::tool_cache::self_exe().map_err(|e| format!("this program cannot be found: {e}"))?;
    let mut cmd = paddock_proc::command(tool);
    cmd.args(["--json", "ci", "trial-verdict", "--branch", branch, "--member-sha", head])
        .current_dir(root);
    let out =
        paddock_proc::run_bounded(cmd, crate::ci_tool::build_limits()).map_err(|e| format!("`ci trial-verdict` could not run: {e}"))?;
    let code = match out.outcome {
        paddock_proc::Outcome::Exited(st) => st.code(),
        _ => None,
    };
    trial_said(code, &out.printed()?)
}

/// What `ci trial-verdict` ended and said: green or not. A running trial, or none, is not green; a state that its exit code contradicts is
/// no answer.
fn trial_said(code: Option<i32>, printed: &str) -> Result<bool, String> {
    let answer = printed.lines().find(|l| l.starts_with('{'));
    let said = answer.map(serde_json::from_str::<serde_json::Value>).transpose();
    let said = said.map_err(|e| format!("`ci trial-verdict` ended with {code:?}, and its answer is no JSON: {e}"))?;
    let word = |key: &str| said.as_ref().and_then(|s| s[key].as_str());
    match (word("state"), code) {
        (Some("green"), Some(0)) => Ok(true),
        (Some("red"), Some(5)) | (Some("running" | "no-run"), Some(6)) => Ok(false),
        (Some("not-measured"), Some(6)) => Err(word("why")
            .unwrap_or("`ci trial-verdict` could not measure it and gave no reason")
            .to_string()),
        (state, code) => Err(format!("`ci trial-verdict` said {state:?} and ended with {code:?}")),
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
        text.push(format!("no pushed branch is outside {base}"));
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
