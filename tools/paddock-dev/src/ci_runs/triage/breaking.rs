// ci-runs-reader: ci triage: the last green and first red run of a NEW failure, and the commits between them (user decision 753)
//! For each failure `ci triage` calls NEW, the last run where it passed and the first run where it failed, with both commits, the
//! commits between them (`git log last_green..first_red`) and the files those commits changed.
//!
//! The walk reads the finished runs of the triaged run's workflow on the triaged run's own ref (main, or the branch), older than the
//! triaged run, newest first, a page of 50 at a time through the run list's `branch` filter, until a run where the failure passed.
//! The runs before it (newer) back to the triaged run that failed it are red; the oldest of them is the first red. A run that did not
//! run the job (skipped, cancelled, absent) or whose job failed before any test ran is passed over and counted. On a branch whose
//! runs never passed it, the last green is the triage's own comparison run on main, which passed it (that is why it is NEW).
//!
//! What cannot be read (a log, a job list, a commit this checkout lacks, more than [`MAX_PAGES`] pages) makes the answer for that
//! failure "not measured" with the reason, never a guessed pair (ER-33). A FLAKY failure (it passed on its retry) is not NEW and
//! gets no search. The files are every file the commits changed; the planner's reach per package is not applied.

use super::{InRun, JobState, Report, Status, Test, job_in};
use crate::ci_runs::client::{Client, RunInfo, TimedJob, encode_path};
use crate::git::Git;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The most pages of the run list read for one ref (50 runs a page).
pub const MAX_PAGES: u32 = 40;
/// The most commits read between the pair; more is "not measured" for the list, never a cut list.
pub const MAX_COMMITS: usize = 500;
/// Commits and files shown in the text; `--json` has all.
const TEXT_COMMITS: usize = 20;
const TEXT_FILES: usize = 30;

/// One run of the pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct At {
    /// The run's id.
    pub run: u64,
    /// The commit it tested.
    pub head: String,
}

/// What changed between the pair.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Range {
    /// The commits of `last_green..first_red`, newest first: full id and subject.
    pub commits: Vec<(String, String)>,
    /// The files those commits changed (from their merge base with the last green commit to the first red one).
    pub files: Vec<String>,
}

/// The answer for one NEW failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The pair and what changed.
    Found {
        /// The last run where it passed.
        green: At,
        /// Whether `green` is the triage's comparison run on main (a branch whose own runs never passed it).
        green_from_main: bool,
        /// The first run where it failed.
        red: At,
        /// Runs between the two (and older reds) that did not run it.
        not_run: usize,
        /// Runs read in the walk.
        runs_read: usize,
        /// What changed.
        range: Range,
    },
    /// The pair or what changed could not be read, with the reason.
    NotMeasured(String),
}

/// One NEW failure and its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Breaking {
    /// The failed job.
    pub job: String,
    /// The failure.
    pub test: Test,
    /// The answer.
    pub answer: Answer,
}

/// Reads what changed between two commits; the real one is [`range`].
pub type Between<'a> = &'a dyn Fn(&str, &str) -> Result<Range, String>;

/// What one run says about a failure.
enum Seen {
    Green(&'static str),
    Red,
    NotRun(String),
}

/// The run list of one workflow on one ref, older than a run, newest first, read a page at a time as needed.
struct RefRuns {
    workflow: String,
    git_ref: String,
    before: u64,
    pages: u32,
    exhausted: bool,
    runs: Vec<RunInfo>,
}

impl RefRuns {
    fn get(&mut self, client: &mut Client, i: usize, log: &mut dyn FnMut(&str)) -> Result<Option<RunInfo>, String> {
        while self.runs.len() <= i && !self.exhausted {
            if self.pages >= MAX_PAGES {
                return Err(format!(
                    "no run of {} on {} older than run {} passed it in the newest {} runs ({MAX_PAGES} pages)",
                    self.workflow,
                    self.git_ref,
                    self.before,
                    MAX_PAGES * 50
                ));
            }
            self.pages += 1;
            let branch = self.git_ref.strip_prefix("refs/heads/").unwrap_or(&self.git_ref);
            let page = client.runs_page_where(self.pages, &format!("branch={}", encode_path(branch)))?;
            log(&format!(
                "breaking-commit: read page {} of the runs on {} ({} runs)",
                self.pages,
                self.git_ref,
                page.runs.len()
            ));
            if page.runs.len() < 50 {
                self.exhausted = true;
            }
            let mut add: Vec<RunInfo> = page
                .runs
                .into_iter()
                .filter(|r| {
                    r.id < self.before
                        && r.workflow() == self.workflow
                        && r.git_ref() == self.git_ref
                        && matches!(r.conclusion.as_str(), "success" | "failure" | "cancelled")
                })
                .collect();
            add.sort_by_key(|r| std::cmp::Reverse(r.id));
            self.runs.extend(add);
        }
        Ok(self.runs.get(i).cloned())
    }
}

/// What `run` says about `test` of `job`; `Err` when it cannot be read.
fn seen(client: &mut Client, run: &RunInfo, jobs: &[TimedJob], job: &str, test: &Test, log: &mut dyn FnMut(&str)) -> Result<Seen, String> {
    let state = match job_in(client, run, jobs, job, log) {
        InRun::NotRun(why) => return Ok(Seen::NotRun(why)),
        InRun::Result(s) => s,
    };
    match (state, test) {
        (JobState::Passed, _) => Ok(Seen::Green("its job passed")),
        (JobState::NoResult(why), _) => Err(why),
        (JobState::Failed(Err(why)), _) => Err(format!("run {}: {why}", run.id)),
        (JobState::Failed(Ok(_)), Test::WholeJob) => Ok(Seen::Red),
        (JobState::Failed(Ok(names)), Test::Named(n)) if names.contains(n) => Ok(Seen::Red),
        (JobState::Failed(Ok(names)), Test::Named(_)) if names.is_empty() => {
            Ok(Seen::NotRun(format!("run {}: the job failed before any test ran", run.id)))
        }
        (JobState::Failed(Ok(_)), Test::Named(_)) => Ok(Seen::Green("its job failed in other tests")),
        (_, Test::Unread(why)) => Err(why.clone()),
    }
}

/// The pair for one failure of `run` (which failed it), or why it cannot be named.
#[allow(clippy::too_many_arguments)]
fn walk(
    client: &mut Client,
    runs: &mut RefRuns,
    jobs: &mut BTreeMap<u64, Vec<TimedJob>>,
    run: &RunInfo,
    job: &str,
    test: &Test,
    main_green: Option<At>,
    log: &mut dyn FnMut(&str),
) -> Result<(At, bool, At, usize, usize), String> {
    let mut red = At {
        run: run.id,
        head: run.head_sha.clone(),
    };
    let (mut not_run, mut read) = (0, 0);
    let mut i = 0;
    loop {
        let Some(r) = runs.get(client, i, log)? else {
            // The ref's runs end without a pass: on a branch, main's comparison run passed it.
            return match (&main_green, runs.git_ref.as_str()) {
                (Some(g), r) if r != "refs/heads/main" => {
                    log(&format!(
                        "breaking-commit: no run on {r} passed it; the last green is main run {} (the triage's comparison)",
                        g.run
                    ));
                    Ok((g.clone(), true, red, not_run, read))
                }
                _ => Err(format!(
                    "no finished run of {} on {} older than run {} passed it (the run list ends after {} page(s))",
                    runs.workflow, runs.git_ref, run.id, runs.pages
                )),
            };
        };
        i += 1;
        if let std::collections::btree_map::Entry::Vacant(e) = jobs.entry(r.id) {
            let js = client
                .timed_jobs(r.id)?
                .ok_or_else(|| format!("the server has no job list for run {}", r.id))?;
            e.insert(js);
        }
        read += 1;
        match seen(client, &r, &jobs[&r.id], job, test, log)? {
            Seen::Green(how) => {
                log(&format!(
                    "breaking-commit: run {} ({}) passed it: {how}",
                    r.id,
                    crate::git::short(&r.head_sha)
                ));
                let green = At {
                    run: r.id,
                    head: r.head_sha.clone(),
                };
                return Ok((green, false, red, not_run, read));
            }
            Seen::Red => {
                log(&format!(
                    "breaking-commit: run {} ({}) failed it too",
                    r.id,
                    crate::git::short(&r.head_sha)
                ));
                red = At {
                    run: r.id,
                    head: r.head_sha.clone(),
                };
            }
            Seen::NotRun(why) => {
                log(&format!("breaking-commit: run {} did not run it: {why}", r.id));
                not_run += 1;
            }
        }
    }
}

/// The last green and first red run of every NEW failure of `report`. Read-only.
pub fn find(client: &mut Client, report: &Report, between: Between, log: &mut dyn FnMut(&str)) -> Vec<Breaking> {
    let new: Vec<_> = report.rows.iter().filter(|r| r.status == Status::New).collect();
    if new.is_empty() {
        return Vec::new();
    }
    let run = match client.run(report.run) {
        Ok(Some(r)) => r,
        Ok(None) => return not_measured_all(&new, &format!("run {} does not exist on this server", report.run)),
        Err(e) => return not_measured_all(&new, &format!("run {} could not be read: {e}", report.run)),
    };
    let mut runs = RefRuns {
        workflow: run.workflow().to_string(),
        git_ref: run.git_ref().to_string(),
        before: run.id,
        pages: 0,
        exhausted: false,
        runs: Vec::new(),
    };
    let mut jobs: BTreeMap<u64, Vec<TimedJob>> = BTreeMap::new();
    let mut out = Vec::new();
    for row in new {
        // per-item: one walk per NEW failure; the run list and job lists are read once and shared.
        log(&format!(
            "breaking-commit: start: job \"{}\" {} on {} from run {}",
            row.job,
            row.test.label(),
            runs.git_ref,
            run.id
        ));
        // The triage's comparison for this job (an older main run when the newest did not run it): it passed the failure.
        let main_green = report
            .older
            .get(&row.job)
            .map(|(_, id, head)| (*id, head.clone()))
            .or_else(|| report.baseline.as_ref().filter(|b| b.2).map(|b| (b.0, b.1.clone())))
            .map(|(run, head)| At { run, head });
        let answer = match walk(client, &mut runs, &mut jobs, &run, &row.job, &row.test, main_green, log) {
            Err(why) => Answer::NotMeasured(why),
            Ok((green, green_from_main, red, not_run, runs_read)) => match between(&green.head, &red.head) {
                Err(why) => Answer::NotMeasured(format!(
                    "last green run {} ({}), first red run {} ({}), but what changed between them could not be read: {why}",
                    green.run,
                    crate::git::short(&green.head),
                    red.run,
                    crate::git::short(&red.head)
                )),
                Ok(range) => Answer::Found {
                    green,
                    green_from_main,
                    red,
                    not_run,
                    runs_read,
                    range,
                },
            },
        };
        match &answer {
            Answer::Found {
                green,
                red,
                runs_read,
                range,
                ..
            } => log(&format!(
                "breaking-commit: end: ok: last green run {} ({}), first red run {} ({}); {runs_read} run(s) read, {} commit(s), {} file(s)",
                green.run,
                crate::git::short(&green.head),
                red.run,
                crate::git::short(&red.head),
                range.commits.len(),
                range.files.len()
            )),
            Answer::NotMeasured(why) => log(&format!("breaking-commit: end: not measured: {why}")),
        }
        out.push(Breaking {
            job: row.job.clone(),
            test: row.test.clone(),
            answer,
        });
    }
    out
}

fn not_measured_all(rows: &[&super::Row], why: &str) -> Vec<Breaking> {
    rows.iter()
        .map(|r| Breaking {
            job: r.job.clone(),
            test: r.test.clone(),
            answer: Answer::NotMeasured(why.to_string()),
        })
        .collect()
}

/// What changed between `green` and `red` in the checkout `git` reads: the commits of `green..red` and the files they changed.
pub fn range(git: &Git, green: &str, red: &str) -> Result<Range, String> {
    for c in [green, red] {
        if !git.has_commit(c)? {
            return Err(format!(
                "commit {} is not in this checkout; run `git fetch origin` and run the triage again",
                crate::git::short(c)
            ));
        }
    }
    let spec = format!("{green}..{red}");
    let max = format!("--max-count={}", MAX_COMMITS + 1);
    let text = git
        .text(&["log", "--no-decorate", "--no-color", &max, "--format=%H%x09%s", &spec])
        .map_err(|e| e.to_string())?;
    let commits: Vec<(String, String)> = text
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(h, s)| (h.to_string(), s.to_string()))
        .collect();
    if commits.len() > MAX_COMMITS {
        return Err(format!("{spec} holds more than {MAX_COMMITS} commits"));
    }
    let base = git
        .merge_base(green, red)?
        .ok_or_else(|| format!("{green} and {red} have no common commit"))?;
    let files = git.changed_paths(&base, red)?;
    Ok(Range { commits, files })
}

/// Whether every answer was measured.
pub fn all_measured(found: &[Breaking]) -> bool {
    found.iter().all(|b| matches!(b.answer, Answer::Found { .. }))
}

/// The answers as text, one block per NEW failure.
pub fn text(found: &[Breaking]) -> String {
    let mut out = String::new();
    for b in found {
        out.push_str(&format!("breaking commit of \"{}\" {}: ", b.job, b.test.label()));
        match &b.answer {
            Answer::NotMeasured(why) => out.push_str(&format!("not measured: {why}\n")),
            Answer::Found {
                green,
                green_from_main,
                red,
                not_run,
                runs_read,
                range,
            } => {
                out.push_str(&format!(
                    "last green run {} ({}){}, first red run {} ({}); {runs_read} run(s) read, {not_run} did not run it\n",
                    green.run,
                    crate::git::short(&green.head),
                    if *green_from_main { " on main" } else { "" },
                    red.run,
                    crate::git::short(&red.head)
                ));
                out.push_str(&format!(
                    "  {} commit(s) in {}..{}:\n",
                    range.commits.len(),
                    crate::git::short(&green.head),
                    crate::git::short(&red.head)
                ));
                for (h, s) in range.commits.iter().take(TEXT_COMMITS) {
                    out.push_str(&format!("    {} {s}\n", crate::git::short(h)));
                }
                if range.commits.len() > TEXT_COMMITS {
                    out.push_str(&format!("    ... {} more (use --json)\n", range.commits.len() - TEXT_COMMITS));
                }
                out.push_str(&format!(
                    "  {} file(s) changed (all files; the planner's reach per package is not applied):\n",
                    range.files.len()
                ));
                for f in range.files.iter().take(TEXT_FILES) {
                    out.push_str(&format!("    {f}\n"));
                }
                if range.files.len() > TEXT_FILES {
                    out.push_str(&format!("    ... {} more (use --json)\n", range.files.len() - TEXT_FILES));
                }
            }
        }
    }
    out
}

/// The answers as JSON.
pub fn json(found: &[Breaking]) -> Value {
    Value::Array(
        found
            .iter()
            .map(|b| {
                let mut v = json!({
                    "job": b.job,
                    "test": match &b.test { Test::Named(n) => json!(n), _ => Value::Null },
                    "whole_job": b.test == Test::WholeJob,
                });
                match &b.answer {
                    Answer::NotMeasured(why) => {
                        v["measured"] = json!(false);
                        v["why"] = json!(why);
                    }
                    Answer::Found {
                        green,
                        green_from_main,
                        red,
                        not_run,
                        runs_read,
                        range,
                    } => {
                        v["measured"] = json!(true);
                        v["last_green"] = json!({"run": green.run, "head": green.head, "from_main": green_from_main});
                        v["first_red"] = json!({"run": red.run, "head": red.head});
                        v["not_run"] = json!(not_run);
                        v["runs_read"] = json!(runs_read);
                        v["commits"] = range.commits.iter().map(|(h, s)| json!({"sha": h, "subject": s})).collect();
                        v["files"] = json!(range.files);
                        v["files_scope"] = json!("all");
                    }
                }
                v
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests;
