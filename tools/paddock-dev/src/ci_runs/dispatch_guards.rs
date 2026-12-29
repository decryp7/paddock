// ci-runs-reader: ci dispatch's guards read a branch's full runs and failed-only rounds, and main's newest nightly and push run
//! The guard `./dev ci dispatch` runs before a full dispatch (user, 2026-11-24; decision 932 of 2026-12-23: the green-main and train-audits
//! guards are deleted).
//!
//! - **failed-first** (ER-10): on any branch (user decision 759; before trains ended (decision 709) only on theirs), a full dispatch
//!   of a workflow that takes `since_run` is refused while the branch's last full run of that workflow is red and no failed-only round
//!   is green on the branch's current head. The refusal prints the
//!   exact failed-only command (`--input since_run=<the newest red run>`). The coordinator's override is `--full-anyway "<reason>"`,
//!   which is logged.
//!
//! The guard blocks (decision 932 of 2026-12-23: none waits for a first green run), and anything unreadable is "not measured", never a
//! pass (ER-33): it refuses too.
//!
//! A run's kind is read from its dispatch token ([`DispatchTag`], in the title through the workflow's `run-name`); a run without one
//! (dispatched before the token, or by another tool) is read from its plan job's mode line ([`read_marker`]): `full=true` is a full
//! run, anything else is not a full run and never counts as a failed-only round.

use super::client::{Client, RunInfo, TimedJob, encode_path};
use super::dispatch::{DispatchTag, ReadWorkflow, Request, RunKind, Target};
use crate::http::Http;
use crate::job_outcome::JobOutcome;
use crate::plan_since::read_marker;
use std::collections::BTreeSet;

/// A guard of `ci dispatch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// A failed-only round before a full run (ER-10).
    FailedFirst,
}

impl Guard {
    /// Its name in the log.
    pub fn name(self) -> &'static str {
        match self {
            Guard::FailedFirst => "failed-first",
        }
    }

    /// The guard of a name.
    pub fn parse(name: &str) -> Option<Guard> {
        [Guard::FailedFirst].into_iter().find(|g| g.name() == name)
    }

    /// Its override flag.
    pub fn override_flag(self) -> &'static str {
        match self {
            Guard::FailedFirst => "--full-anyway",
        }
    }
}

/// What a guard found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// Nothing to refuse; the text says what was seen.
    Pass(String),
    /// The dispatch should not go out.
    Refuse {
        /// Why.
        why: String,
        /// The next step, with the exact command where there is one.
        next: String,
    },
    /// The guard could not look (ER-33): never a pass.
    NotMeasured(String),
}

/// What the dispatch does with a guard's finding.
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// The dispatch goes on; the JSON row of the guard for the report.
    Go(serde_json::Value),
    /// The dispatch stops: a refusal (`not_measured: false`) or a finding that could not look (`true`).
    Stop {
        /// Whether the guard could not look (exit 6) rather than refused (exit 4).
        not_measured: bool,
        /// The message, the next step included.
        message: String,
    },
}

/// Applies the coordinator's override (a non-empty reason) to a guard's finding, and logs it: a pass as a plain line, a refusal or
/// not-measured as a `::warning::` (overridden with the reason) or an `::error::` (the dispatch stops).
pub fn decide(guard: Guard, finding: &Finding, override_reason: Option<&str>, log: &mut dyn std::io::Write) -> Decision {
    let name = guard.name();
    let row = |result: &str, detail: &str, overridden: Option<&str>| serde_json::json!({"guard": name, "result": result, "detail": detail, "overridden": overridden});
    let (result, why, next) = match finding {
        Finding::Pass(seen) => {
            paddock_cli::note(log, &format!("dispatch guard {name}: pass: {seen}"));
            return Decision::Go(row("pass", seen, None));
        }
        Finding::Refuse { why, next } => ("refuse", why.clone(), next.clone()),
        Finding::NotMeasured(why) => (
            "not-measured",
            format!("not measured, never a pass (ER-33): {why}"),
            "make the runs readable (GITEA_TOKEN, the server) and dispatch again".to_string(),
        ),
    };
    if let Some(reason) = override_reason {
        paddock_cli::note(
            log,
            &format!(
                "::warning::dispatch guard {name}: overridden by the coordinator ({} \"{reason}\"): {why}",
                guard.override_flag()
            ),
        );
        return Decision::Go(row(result, &why, Some(reason)));
    }
    let message = format!("dispatch: refused by guard {name}: {why}. Next: {next}.");
    paddock_cli::note(log, &format!("::error::{message}"));
    Decision::Stop {
        not_measured: matches!(finding, Finding::NotMeasured(_)),
        message,
    }
}

/// The coordinator's overrides, each with its logged reason (the queue has none).
#[derive(Debug, Clone, Copy, Default)]
pub struct Overrides<'a> {
    /// `--full-anyway`: the failed-first guard.
    pub full_anyway: Option<&'a str>,
}

/// A blocking guard stopped the dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopped {
    /// Whether the guard could not look (exit 6) rather than refused (exit 4).
    pub not_measured: bool,
    /// The message, the next step included (also logged as an `::error::`).
    pub message: String,
}

/// Which guards a dispatch meets ([`applies`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applies {
    /// failed-first: a full run of a workflow that takes `since_run`, on any branch (user decision 759).
    pub failed_first: bool,
}

/// The guards a dispatch of `kind` on `git_ref` meets. failed-first covers every branch since trains are gone (user decisions 709 and
/// 759: after a red full run, the next full run on that branch waits for a green failed-only round, `--full-anyway "<reason>"` the
/// logged override).
pub fn applies(kind: RunKind, takes_since: bool) -> Applies {
    Applies {
        failed_first: kind == RunKind::Full && takes_since,
    }
}

/// The guards of one dispatch, the one entry point of `ci dispatch` and the landing queue, as [`applies`] picks them: failed-first for a
/// full run of a workflow that takes `since_run` on any branch, decided by its finding and its override. The JSON rows of the guards that let it go, or the stop.
#[allow(clippy::too_many_arguments)]
pub fn check(
    http: &mut dyn Http,
    target: &Target<'_>,
    root: &std::path::Path,
    read: ReadWorkflow<'_>,
    req: &Request,
    overrides: Overrides<'_>,
    log: &mut dyn std::io::Write,
) -> Result<Vec<serde_json::Value>, Stopped> {
    let kind = RunKind::of(&req.inputs);
    let applies = applies(kind, takes_since_run(&req.workflow, read));
    if !applies.failed_first {
        return Ok(Vec::new());
    }
    let branch = req.git_ref.strip_prefix("refs/heads/").unwrap_or(&req.git_ref).to_string();
    let Target { server, repo, token } = *target;
    let mut rows = Vec::new();
    let mut go = |d: Decision| match d {
        Decision::Go(row) => {
            rows.push(row);
            Ok(())
        }
        Decision::Stop { not_measured, message } => Err(Stopped { not_measured, message }),
    };
    if applies.failed_first {
        let mut client = Client::new(http, server, repo, token);
        let finding = match client.branch_head(&branch) {
            Ok(Some(head)) => match read_runs(&mut client, &req.workflow, &branch) {
                Ok(runs) => {
                    let finding = failed_first(&runs, &head, &req.workflow, &branch);
                    match (&finding, red_chain(&runs)) {
                        (Finding::Refuse { .. }, Some((full, newest_red))) => {
                            let (full_head, newest_red) = (full.head.clone(), newest_red);
                            drop(client);
                            let revert = round_not_needed(root, &full_head, &head);
                            let round = round_is_full(http, target, newest_red, read);
                            without_round(finding, revert, round)
                        }
                        _ => finding,
                    }
                }
                Err(e) => Finding::NotMeasured(format!("the runs of {} on {branch} cannot be read: {e}", req.workflow)),
            },
            Ok(None) => Finding::NotMeasured(format!("branch {branch} is not on the server")),
            Err(e) => Finding::NotMeasured(format!("the head of {branch} cannot be read: {e}")),
        };
        go(decide(Guard::FailedFirst, &finding, overrides.full_anyway, log))?;
    }
    Ok(rows)
}

/// One run of a branch's workflow, newest first, as the failed-first guard needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastRun {
    /// The run's id.
    pub id: u64,
    /// The commit it ran on.
    pub head: String,
    /// Whether it has finished.
    pub finished: bool,
    /// `success`, `failure`, `cancelled`... (empty while it runs).
    pub conclusion: String,
    /// Its kind; `None` when it cannot be told (no token and no readable mode line).
    pub kind: Option<RunKind>,
}

impl PastRun {
    /// Whether it says something about its commit.
    fn counted(&self) -> bool {
        self.finished && !self.conclusion.is_empty() && !passed_over(&self.conclusion)
    }
}

/// Whether a run that ended so says nothing about its commit, so that the one before it still counts.
pub fn passed_over(conclusion: &str) -> bool {
    matches!(conclusion, "cancelled" | "skipped")
}

fn short(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

/// The failed-first guard over a branch's runs of `workflow` (newest first) and the branch's current head.
pub fn failed_first(runs: &[PastRun], head: &str, workflow: &str, git_ref: &str) -> Finding {
    let mut last_full = None;
    for r in runs {
        match &r.kind {
            Some(RunKind::Full) if r.counted() => {
                last_full = Some(r);
                break;
            }
            None if r.counted() => {
                return Finding::NotMeasured(format!(
                    "run {} of {workflow} on {git_ref} has no dispatch token and no readable plan mode line: it may be a newer full run",
                    r.id
                ));
            }
            _ => {}
        }
    }
    let Some(full) = last_full else {
        return Finding::Pass(format!("no finished full run of {workflow} on {git_ref} yet"));
    };
    if full.conclusion == "success" {
        return Finding::Pass(format!("the last full run {} of {workflow} on {git_ref} is green", full.id));
    }
    let rounds: Vec<&PastRun> = runs
        .iter()
        .filter(|r| r.id > full.id && matches!(r.kind, Some(RunKind::Since(_))))
        .collect();
    if let Some(g) = rounds.iter().find(|r| r.finished && r.conclusion == "success" && r.head == head) {
        return Finding::Pass(format!(
            "the last full run {} is {}, and failed-only round {} is green on the head {}",
            full.id,
            full.conclusion,
            g.id,
            short(head)
        ));
    }
    let newest_red = rounds
        .iter()
        .find(|r| r.finished && r.conclusion == "failure")
        .map_or(full.id, |r| r.id);
    let going: Vec<String> = rounds.iter().filter(|r| !r.finished).map(|r| r.id.to_string()).collect();
    let mut next =
        format!("run the failed-only round first: ./dev ci dispatch {workflow} --ref {git_ref} --input since_run={newest_red} --max 2h");
    if !going.is_empty() {
        next = format!(
            "wait for failed-only round(s) {} (`./dev wait --ci-run <id> --max 2h`), or {next}",
            going.join(", ")
        );
    }
    next.push_str(
        "; when that round is green on this head, dispatch the full run again (a coordinator who must skip it: --full-anyway \"<reason>\")",
    );
    Finding::Refuse {
        why: format!(
            "the last full run {} of {workflow} on {git_ref} is {} and no failed-only round after it is green on the head {} (ER-10)",
            full.id,
            full.conclusion,
            short(head)
        ),
        next,
    }
}

/// A builder's trial after a red trial (user decision 759 (3)): the red run whose failed-only round the next trial dispatch is, or `None`
/// for the whole trial. `runs` are the trial ref's runs of the workflow, newest first ([`read_runs`] on `trial/<branch>`): the last
/// finished trial (a member run) decides; when it is red and no finished failed-only round after it is green, the round reruns the
/// newest red run of that chain. A cancelled or skipped run counts as neither.
pub fn trial_round(runs: &[PastRun]) -> Option<u64> {
    let last = runs.iter().find(|r| r.kind == Some(RunKind::Member) && r.counted())?;
    if last.conclusion == "success" {
        return None;
    }
    let rounds: Vec<&PastRun> = runs
        .iter()
        .filter(|r| r.id > last.id && matches!(r.kind, Some(RunKind::Since(_))) && r.counted())
        .collect();
    if rounds.iter().any(|r| r.conclusion == "success") {
        return None;
    }
    Some(rounds.iter().find(|r| r.conclusion == "failure").map_or(last.id, |r| r.id))
}

/// The red full run the failed-first guard measures from, and the newest red run of its chain (the full run, or a failed-only round
/// after it): `None` when the last finished full run is green or there is none.
pub fn red_chain(runs: &[PastRun]) -> Option<(&PastRun, u64)> {
    let full = runs.iter().find(|r| r.kind == Some(RunKind::Full) && r.counted())?;
    if full.conclusion == "success" {
        return None;
    }
    let newest_red = runs
        .iter()
        .filter(|r| r.id > full.id && matches!(r.kind, Some(RunKind::Since(_))))
        .find(|r| r.finished && r.conclusion == "failure")
        .map_or(full.id, |r| r.id);
    Some((full, newest_red))
}

/// The failed-first finding with its two allowances (user, 2026-11-25), a full run may go without a
/// failed-only round when the round would add nothing, because every commit since the red full run cleanly reverts a member's merge
/// (`revert`), or because the round would rerun everything on the same head anyway (`round_full`: its rerun plan is the whole run).
/// Each is `Ok(Some(why))` when it holds; `Ok(None)` or `Err` (it could not be told) leaves the refusal as it is. Only a refusal
/// changes; the full run before landing stays mandatory whatever this says (ER-10).
pub fn without_round(finding: Finding, revert: Result<Option<String>, String>, round_full: Result<Option<String>, String>) -> Finding {
    let Finding::Refuse { why, .. } = &finding else { return finding };
    let mut unread = Vec::new();
    let mut allowed = None;
    for said in [revert, round_full] {
        match said {
            Ok(found) => allowed = allowed.or(found),
            Err(e) => unread.push(e),
        }
    }
    let Some(allowed) = allowed else {
        if unread.is_empty() {
            return finding;
        }
        let Finding::Refuse { why, next } = finding else { return finding };
        return Finding::Refuse {
            why: format!("{why} (whether the round would add nothing is not known: {})", unread.join("; ")),
            next,
        };
    };
    Finding::Pass(format!(
        "{why}, but no failed-only round is needed: {allowed}; the full run before landing is this run (ER-10)"
    ))
}

/// How many first-parent commits the walk looks at: a branch is a few commits plus its merges of main, and the walk ends at the first
/// commit that is not a merge of main.
const MAX_WALK: usize = 400;

/// The head and the commits it differs from only by merges of `base`, newest first: the walk down the first-parent line from `head`,
/// continuing past a commit while it is a merge whose second parent is already in `base`. The last one is the
/// branch's own tip.
fn chain(git: &crate::git::Git, head: &str, base: &str) -> Result<Vec<String>, String> {
    let log = git
        .text(&["rev-list", "--first-parent", "--parents", &format!("--max-count={MAX_WALK}"), head])
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for line in log.lines() {
        let ids: Vec<&str> = line.split_whitespace().collect();
        let Some(commit) = ids.first() else { continue };
        out.push((*commit).to_string());
        let [_, _, second, ..] = ids.as_slice() else { break };
        if !git.is_ancestor(second, base)?.known()? {
            break;
        }
    }
    if out.is_empty() {
        return Err(format!("git lists no commit for {head}"));
    }
    Ok(out)
}

/// Whether `to` differs from `from` only by merges of `origin/main`: the one answer of `./dev land` (it skips the failed-only round then)
/// and of the failed-first guard (it lets the full run go then), read with [`chain`] (decision 932 of 2026-12-23: the
/// guard refused five landings on 22 December that the landing had decided to send at once). `Ok(Some(why))` when it holds, `Ok(None)`
/// when the branch changed something of its own, `Err` when git cannot tell.
pub fn only_main_merges(root: &std::path::Path, from: &str, to: &str) -> Result<Option<String>, String> {
    // The same commit is no merge of main: a second full run on an unchanged red head is the failed-only round's work, never a pass.
    if from == to {
        return Ok(None);
    }
    let git = crate::git::Git::new(root);
    let chain = chain(&git, to, "refs/remotes/origin/main")?;
    Ok(chain
        .iter()
        .any(|c| c == from)
        .then(|| format!("{} differs from the red run's {} only by merges of main", short(to), short(from))))
}

/// The reason a full run needs no failed-only round after the red full run at `from`, when the commits since it only revert members
/// cleanly or only merge main (`Ok(None)`: neither; `Err`: git could not tell and neither held).
pub fn round_not_needed(root: &std::path::Path, from: &str, to: &str) -> Result<Option<String>, String> {
    match clean_reverts(root, from, to) {
        Ok(Some(w)) => Ok(Some(w)),
        other => match only_main_merges(root, from, to) {
            Ok(Some(w)) => Ok(Some(w)),
            Ok(None) => other,
            Err(e) => other.and_then(|o| o.map_or(Err(e), |w| Ok(Some(w)))),
        },
    }
}

/// Whether every commit of `from..to` (first parent) cleanly reverts a member's merge: a commit with one parent that names the merge
/// it pulls (git's `This reverts commit <sha>` line, or a train's own `(merge <sha>)` in the subject) and whose change is exactly the
/// inverse of that merge's change against its first parent (the same files, the same removed and added lines). `Ok(None)` when one is
/// not, or there is no commit; `Err` when git cannot tell (a commit missing here: fetch the branch first).
pub fn clean_reverts(root: &std::path::Path, from: &str, to: &str) -> Result<Option<String>, String> {
    let git = crate::git::Git::new(root);
    let range = format!("{from}..{to}");
    let commits: Vec<String> = git
        .text(&["rev-list", "--first-parent", "--reverse", &range])?
        .lines()
        .map(str::to_string)
        .collect();
    if commits.is_empty() {
        return Ok(None);
    }
    let parents = |c: &str| -> Result<usize, String> {
        Ok(git
            .text(&["rev-list", "--parents", "-n", "1", c])?
            .split_whitespace()
            .count()
            .saturating_sub(1))
    };
    let mut said = Vec::new();
    for c in &commits {
        if parents(c)? != 1 {
            return Ok(None);
        }
        let message = git.text(&["log", "-1", "--format=%B", c])?;
        let mut named = crate::merge_check::reverted_base::trailer_targets(&message);
        named.extend(merge_named(&message));
        let undone = format!("{c}^");
        let mut clean = None;
        for x in named {
            let Some(x) = git.commit_id(&x)? else { continue };
            if parents(&x)? < 2 {
                continue;
            }
            let merged_diff = git.text(&[
                "diff",
                "--binary",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                &format!("{x}^1"),
                &x,
            ])?;
            let put_back_diff = git.text(&["diff", "--binary", "--no-color", "--no-ext-diff", "--no-textconv", c, &undone])?;
            let (merged, put_back) = (changed_lines(&merged_diff), changed_lines(&put_back_diff));
            if !merged.is_empty() && merged == put_back {
                clean = Some(x);
                break;
            }
        }
        match clean {
            Some(x) => said.push(format!("{} reverts the merge {} exactly", short(c), short(&x))),
            None => return Ok(None),
        }
    }
    Ok(Some(said.join("; ")))
}

/// The merges an old train's own pull-out names in its subject: `revert: pull <branch> (merge <sha>) from <train>`.
fn merge_named(message: &str) -> Vec<String> {
    let first = message.lines().next().unwrap_or("");
    first
        .match_indices("(merge ")
        .filter_map(|(i, m)| {
            let hex: String = first[i + m.len()..].chars().take_while(char::is_ascii_hexdigit).collect();
            first[i + m.len() + hex.len()..].starts_with(')').then_some(hex)
        })
        .filter(|h| (7..=64).contains(&h.len()))
        .collect()
}

/// What a diff changes, without its positions: the file headers and the removed and added lines, in order (hunk headers and index
/// lines dropped, so the same change at shifted lines compares equal).
fn changed_lines(diff: &str) -> Vec<&str> {
    diff.lines()
        .filter(|l| {
            l.starts_with("diff --git ") || ((l.starts_with('+') || l.starts_with('-')) && !l.starts_with("+++") && !l.starts_with("---"))
        })
        .collect()
}

/// Whether the failed-only round of `run` would rerun the whole run anyway (its rerun plan is "everything": the plan job failed, or a
/// failed job this ci.yml cannot gate alone), so a full run on the same head is the same run.
pub fn round_is_full(http: &mut dyn Http, target: &Target<'_>, run: u64, read: ReadWorkflow<'_>) -> Result<Option<String>, String> {
    let mut runs = crate::plan_since::GiteaRuns::new(http, target.server, target.repo, target.token.to_string());
    let plan = crate::plan_since::since_run(&mut runs, super::client::rerun_jobs, run, read, &mut |_| {})?;
    Ok(plan
        .everything
        .map(|why| format!("the failed-only round of run {run} would rerun everything ({why})")))
}

/// Jobs whose failure only restates other jobs' (the nightly's installers verdict): left out when another job failed too.
const AGGREGATES: &[&str] = &["installers verdict"];

/// The failed jobs of a finished run's job list: failures, and cancelled jobs marked as not measured; a reusable workflow's caller
/// (it spans its children, which are listed) and an aggregate whose inputs also failed are left out.
pub fn failed_jobs(jobs: &[TimedJob]) -> Vec<String> {
    let mut out: Vec<(bool, String)> = jobs
        .iter()
        .filter(|j| !j.is_caller())
        .filter_map(|j| match j.outcome {
            JobOutcome::Failed => Some((AGGREGATES.iter().any(|a| j.name.starts_with(a)), j.name.clone())),
            JobOutcome::Cancelled => Some((false, format!("{} (cancelled: not measured)", j.name))),
            // A finished run's job: a pass, a skip (the gate or a failed need left it out), or a word the reader does not know.
            JobOutcome::Passed | JobOutcome::Skipped | JobOutcome::Unfinished | JobOutcome::Unknown(_) => None,
        })
        .collect();
    if out.iter().any(|(agg, _)| !agg) {
        out.retain(|(agg, _)| !agg);
    }
    out.into_iter().map(|(_, n)| n).collect()
}

/// How many pages of 50 runs the readers look through at most.
pub(super) const PAGES: u32 = 4;
/// How many finished nightlies that measured nothing are passed over at most.
pub(super) const SKIPPED_NIGHTS: usize = 10;

pub(super) fn on_branch(r: &RunInfo, branch: &str) -> bool {
    r.git_ref().strip_prefix("refs/heads/").unwrap_or(r.git_ref()) == branch
}

/// What the night reader does with a nightly run by how the server says it ended: every state the server knows has an arm, and a state it
/// does not know is unread, never passed over (decision 932 of 2026-12-23, review of 3e13991343: a cancelled night with three red jobs, run 8331,
/// was dropped before the reader saw it and the green night behind it, 8284, cleared the landing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fate {
    /// Read its jobs: red ones hold, a green one is the answer. `success`, `failure` and `cancelled` (a cancelled night's jobs are named
    /// "not measured", so it is red, and a cancelled night that left no red job tested nothing and is unread).
    Judge,
    /// Not finished: red so far when a job has failed (it holds now); nothing red yet says nothing, and the night before speaks.
    Running,
    /// By design it did nothing: its own gate ended it (`skipped`). It never clears the night before it.
    PassedOver,
    /// A state this code does not know: unread, with its run.
    Unknown,
}

/// Every conclusion the server is known to give a finished run, for the test that walks through them all.
#[cfg(test)]
pub(super) const KNOWN_CONCLUSIONS: [&str; 4] = ["success", "failure", "cancelled", "skipped"];

/// The fate of a run on main by its status and conclusion; the one place that names them.
pub(super) fn fate(r: &RunInfo) -> Fate {
    if !r.finished() {
        return Fate::Running;
    }
    match r.conclusion.as_str() {
        "success" | "failure" | "cancelled" => Fate::Judge,
        "skipped" => Fate::PassedOver,
        _ => Fate::Unknown,
    }
}

/// The night that speaks for main, with its jobs: the NEWEST nightly run on main (a scheduled one when `scheduled`), and every night is
/// answered ([`Fate`]): judged, red so far, or unread with its run. A night that tested nothing because its own gate ended it is passed over
/// by name, so it never clears the red night before it; when it has a red job all the same (the audit does not wait for the gate) and the
/// night behind it is green, it is the one that speaks. `Ok(None)`: none among the newest runs. A night whose record cannot be read is an
/// error with its run, never green and never passed over (ER-33).
pub(super) fn newest_night(client: &mut Client, scheduled: bool) -> Result<Option<(RunInfo, Vec<TimedJob>)>, super::nightly_hold::Unread> {
    use super::nightly_hold::Unread;
    use super::tested::{Tested, of_run};
    let mut ended_red = None;
    let mut skipped = 0;
    for page in 1..=PAGES {
        let p = client.runs_page_where(page, "branch=main").map_err(Unread::of)?;
        let n = p.runs.len();
        for r in p.runs {
            if !on_branch(&r, "main") || !super::nightly_hold::is_a_night(r.workflow()) || (scheduled && r.event != "schedule") {
                continue;
            }
            // Every failure below names the run it was reading: `nightly-ack --unmeasured --run <id>` is the way out of a night that cannot be judged.
            let at = |why: String| Unread { run: Some(r.id), why };
            let fate = fate(&r);
            match fate {
                Fate::PassedOver => {
                    skipped += 1;
                    if skipped >= SKIPPED_NIGHTS {
                        return Ok(ended_red);
                    }
                    continue;
                }
                Fate::Unknown => {
                    return Err(at(format!(
                        "run {} ended in a state this reader does not know (status {:?}, conclusion {:?})",
                        r.id, r.status, r.conclusion
                    )));
                }
                Fate::Running | Fate::Judge => {}
            }
            let jobs = client
                .all_jobs(r.id)
                .map_err(&at)?
                .ok_or_else(|| at(format!("run {} has no job list", r.id)))?;
            let red = !failed_jobs(&jobs).is_empty();
            if fate == Fate::Running {
                if red {
                    return Ok(Some((r, jobs)));
                }
                continue; // still running with nothing red yet: the night before speaks
            }
            // A cancelled night with no failed or cancelled job in its list (jobs that never started may not be listed at all) is no green
            // night: it is unread with its run, whatever else was tested.
            if r.conclusion == "cancelled" && !red {
                return Err(at(format!(
                    "run {} was cancelled and no job of it is red or cancelled in its list",
                    r.id
                )));
            }
            let tested = of_run(client, &r, &jobs).map_err(|e| at(format!("what run {} tested is not measured: {e}", r.id)))?;
            if tested != Tested::Nothing {
                return Ok(if red { Some((r, jobs)) } else { ended_red.or(Some((r, jobs))) });
            }
            if red && ended_red.is_none() {
                ended_red = Some((r, jobs));
            }
            skipped += 1;
            if skipped >= SKIPPED_NIGHTS {
                return Ok(ended_red);
            }
        }
        if n < 50 {
            break;
        }
    }
    Ok(ended_red)
}

/// The runs of `workflow` on `branch`, newest first, down to and including its last finished full run; each run's kind read
/// from its token, else from its plan job's mode line.
pub fn read_runs(client: &mut Client, workflow: &str, branch: &str) -> Result<Vec<PastRun>, String> {
    let mut out = Vec::new();
    let query = format!("event=workflow_dispatch&branch={}", encode_path(branch));
    for page in 1..=PAGES {
        let p = client.runs_page_where(page, &query)?;
        let n = p.runs.len();
        for r in p.runs.into_iter().filter(|r| r.workflow() == workflow && on_branch(r, branch)) {
            let kind = match DispatchTag::of_title(&r.title) {
                Some(t) => Some(t.kind),
                None if !r.finished() => Some(RunKind::Part),
                None => kind_from_plan_log(client, r.id),
            };
            let full = kind == Some(RunKind::Full) && r.finished() && !passed_over(&r.conclusion);
            let unknown = kind.is_none() && r.finished();
            out.push(PastRun {
                id: r.id,
                head: r.head_sha.clone(),
                finished: r.finished(),
                conclusion: r.conclusion.clone(),
                kind,
            });
            if full || unknown {
                return Ok(out);
            }
        }
        if n < 50 {
            break;
        }
    }
    Ok(out)
}

/// A run's kind from its plan job's `plan mode: full=` line: `full=true` a full run, `false` a narrowed one; `None` when the job or
/// its log cannot be read or has no such line.
fn kind_from_plan_log(client: &mut Client, run: u64) -> Option<RunKind> {
    let not_known = format!("whether run {run} was a full one is not known");
    let jobs = crate::log_text::or_warn(client.all_jobs(run), &not_known)??;
    let plan = jobs.iter().find(|j| j.name.starts_with("plan"))?;
    let log = crate::log_text::or_warn(client.log(plan.id), &not_known)??;
    let full = crate::log_text::or_warn(read_marker(&log)?, &not_known)?;
    Some(if full { RunKind::Full } else { RunKind::Part })
}

/// Whether `workflow` takes the `since_run` input (its failures can be rerun alone): only such a workflow has the failed-first guard.
pub fn takes_since_run(workflow: &str, read: ReadWorkflow<'_>) -> bool {
    super::dispatch::takes_input(workflow, read, "since_run")
}

/// The apps of main (`apps/<app>/paddock.ci.json` at `origin/main`): a nightly ran on main, so the hold reads main's apps, whatever
/// checkout asks. A commit that cannot be read is an error, never "no apps".
pub fn apps_on_main(root: &std::path::Path) -> Result<BTreeSet<String>, String> {
    crate::git::Git::new(root)
        .paths(&["ls-tree", "-r", "-z", "--name-only", "origin/main", "--", "apps"])
        .map(|files| crate::plan::apps_of(&files))
        .map_err(|e| format!("the apps of origin/main cannot be read: {e}"))
}

#[cfg(test)]
mod tests;
