// ci-runs-reader: says for a person whether main is green; no landing and no tag reads it
//! Is the main branch of a repository green? The one answer to that question for a page: green, red or still running, each with its run, or
//! why it is not known.
//!
//! The project whose landings `./dev land` makes is judged as they are: by the counting run of main's newest commit ([`Judged::AsLandings`]). A newer
//! run of something else, such as a mutation run, says nothing about it. Every other repository is judged by the newest run of each workflow
//! that its main branch still has ([`Judged::ByWorkflows`]). The job that makes the page may not read the runs of another private repository:
//! Gitea gives its token only the code there. So such a one is judged by what the jobs of main's newest commit reported ([`Judged::ByReports`]).

use super::client::{Client, RUNS_A_PAGE, Report, RunInfo, encode_path};
use super::dispatch_guards::passed_over;
use super::green::{self, Touched};
use super::time::ts;
use super::verdict::{self, Verdict};
use crate::plan_since::workflow_file;
use devkit_roadmap::{Main, MainState, Run, Seen};
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::path::Path;

/// The branch.
const MAIN: &str = "main";

/// The address of the repository `repo` on `server`.
pub fn address(server: &str, repo: &str) -> String {
    format!("{}/{repo}", server.trim_end_matches('/'))
}

/// What a main branch is judged by.
#[derive(Debug, Clone, Copy)]
pub enum Judged<'a> {
    /// The counting run of its newest commit, as a landing reads it.
    AsLandings {
        /// The workflow of that run.
        workflow: &'a str,
        /// A checkout of the repository.
        root: &'a Path,
    },
    /// The newest run of each of its workflows.
    ByWorkflows {
        /// The run that asks, when it is one of this repository: it cannot judge itself.
        own: Option<u64>,
    },
    /// What the jobs of its newest commit reported to it.
    ByReports,
}

/// Whether main of the repository that `client` reads is green. `at` is the [`address`] of the repository.
pub fn main_state(client: &mut Client<'_>, at: &str, by: Judged<'_>) -> Seen<Main> {
    match by {
        Judged::AsLandings { workflow, root } => counting_run(client, at, workflow, &mut |client, sha| {
            for_a_person(client, workflow, sha, &mut |c, s| green::landing_touched_in(c, workflow, root, s))
        }),
        Judged::ByWorkflows { own } => each_workflow(client, at, own),
        Judged::ByReports => each_report(client, at),
    }
}

/// The verdict that a landing reads, without its caution. A test that failed once and passed at the second try is red only in code that the
/// change reaches. When nobody can tell what the change reaches, a landing takes everything. A person is told that it is not known, unless
/// something else is red.
fn for_a_person(
    client: &mut Client<'_>,
    workflow: &str,
    sha: &str,
    touched: &mut dyn FnMut(&mut Client<'_>, &str) -> Option<Touched>,
) -> Verdict {
    let mut doubt = None;
    let (verdict, _) = verdict::landing_verdict_with(client, workflow, sha, None, &mut |c, s| {
        let touched = touched(c, s)?;
        doubt = touched.unbounded.then(|| touched.measured.clone());
        Some(if touched.unbounded { Touched::default() } else { touched })
    });
    match (verdict, doubt) {
        (Verdict::GreenWithFixItems { run, .. }, Some(why)) => {
            Verdict::NotMeasured(format!("run {run} had a test that passed only at the second try, and {why}"))
        }
        (verdict, _) => verdict,
    }
}

/// The newest commit of main.
fn newest(client: &mut Client<'_>) -> Seen<String> {
    let head = client.branch_head(MAIN)?;
    head.ok_or_else(|| "the server shows no branch main here: a wrong repository name, or a token without access to it".into())
}

/// How the counting run of `workflow` on main's newest commit ended. `grade` is the reader that landings use, asked about that commit.
fn counting_run(client: &mut Client<'_>, at: &str, workflow: &str, grade: &mut dyn FnMut(&mut Client<'_>, &str) -> Verdict) -> Seen<Main> {
    let head = newest(client)?;
    let what = "the counting run of its newest commit";
    let mut refused = None;
    let (state, run, says) = match grade(client, &head) {
        Verdict::Green { run } => (MainState::Green, run, what.to_string()),
        Verdict::GreenWithFixItems { run, items } => {
            let tests = if items.len() == 1 {
                "1 test"
            } else {
                &format!("{} tests", items.len())
            };
            (MainState::Green, run, format!("{what}; {tests} passed only at the second try"))
        }
        Verdict::Red { run: Some(run), reason } => {
            refused = Some(reason);
            (MainState::Red, run, what.to_string())
        }
        // Only smaller runs say nothing of the whole, and one that has just begun has not said yet how much it tests.
        Verdict::Red { run: None, reason: why } | Verdict::NotMeasured(why) => {
            let runs = runs_of(client, &format!("head_sha={head}"), |r| r.head_sha == head)?;
            let going = runs.iter().find(|r| !r.finished() && workflow_file(&r.path) == workflow);
            let Some(going) = going else { return Err(why) };
            let runs = runs_of(client, &format!("branch={}", encode_path(MAIN)), |r| r.head_branch == MAIN)?;
            let of: Vec<&RunInfo> = runs.iter().filter(|r| workflow_file(&r.path) == workflow).collect();
            return Ok(shown(at, MainState::Running, going, format!("{what}; {}", last(&of)?)));
        }
    };
    let info = client.run(run)?;
    let info = info.ok_or_else(|| format!("the server no longer shows run {run}, which was just judged"))?;
    // A landing refuses some runs that passed, out of caution. That is no fault to look for in this run.
    if let Some(why) = refused.filter(|_| info.conclusion == "success") {
        return Err(why);
    }
    Ok(shown(at, state, &info, says))
}

/// How the newest run of each workflow of main ended: one red one is red, else one that still runs is running.
fn each_workflow(client: &mut Client<'_>, at: &str, own: Option<u64>) -> Seen<Main> {
    let (workflows, off): (Vec<_>, Vec<_>) = client.workflows()?.into_iter().partition(|w| w.active);
    if workflows.is_empty() {
        return Err("its main branch has no workflow that runs".into());
    }
    let mut runs = runs_of(client, &format!("branch={}", encode_path(MAIN)), |r| r.head_branch == MAIN)?;
    runs.retain(|r| Some(r.id) != own);
    let mut found: Vec<(MainState, &RunInfo, String)> = Vec::new();
    let (mut without, mut doubts) = (Vec::new(), Vec::new());
    for file in workflows.iter().map(|w| &w.file) {
        let of: Vec<&RunInfo> = runs.iter().filter(|r| workflow_file(&r.path) == *file).collect();
        match of.iter().find(|r| !r.finished() || !passed_over(&r.conclusion)) {
            None => without.push(file.as_str()),
            Some(r) if r.finished() => {
                let state = ended(r)?;
                let mut says = file.clone();
                let newer = || of.iter().take_while(|n| n.id != r.id);
                if let Some(newer) = newer().find(|n| n.conclusion == "cancelled").or_else(|| newer().next()) {
                    let ended = format!("run {} of {file} was {}", newer.id, newer.conclusion);
                    // Nobody tested what a stopped run was for. An older red one stays red, and a skipped run had nothing to do.
                    if newer.conclusion == "cancelled" && state == MainState::Green {
                        doubts.push(format!("{ended}, and the last one that ended by itself, run {}, was green", r.id));
                    }
                    says.push_str(&format!(" ({ended})"));
                }
                found.push((state, r, says));
            }
            Some(r) => found.push((MainState::Running, r, format!("{file}; {}", last(&of)?))),
        }
    }
    let looked = format!("among the newest {} runs of main", runs.len());
    let worst = |state| found.iter().find(|(s, ..)| *s == state);
    let first = worst(MainState::Red).or_else(|| worst(MainState::Running));
    if first.is_none() && !doubts.is_empty() {
        return Err(doubts.join("; "));
    }
    let Some((state, run, says)) = first.or_else(|| found.iter().max_by_key(|(_, r, _)| r.id)) else {
        return Err(format!("no run of its {} workflows {looked}", workflows.len()));
    };
    let mut says = match state {
        MainState::Green => {
            let names: Vec<&str> = found.iter().map(|(.., name)| name.as_str()).collect();
            format!("the newest run of {}", names.join(" and "))
        }
        _ => says.clone(),
    };
    if !without.is_empty() {
        says.push_str(&format!("; no run of {} {looked}", without.join(" and ")));
    }
    if !off.is_empty() {
        let off: Vec<String> = off.into_iter().map(|w| w.file).collect();
        says.push_str(&format!("; switched off: {}", off.join(" and ")));
    }
    if own.is_some() {
        says.push_str("; the run that made this page is not counted");
    }
    Ok(shown(at, *state, run, says))
}

/// How the jobs of main's newest commit ended, by their own reports: one red one is red, else one that still runs is running. A report doesn't
/// say for which branch its run was, so every run of the commit counts, and the words speak of the commit. The commit is green when every job
/// that a push starts has reported, in each run of its workflow. Which of them a condition or a matrix leaves out or renames is not worked out
/// here: then it is not known.
fn each_report(client: &mut Client<'_>, at: &str) -> Seen<Main> {
    let head = newest(client)?;
    let reports = client.reports(&head)?;
    let stopped = |r: &&Report| r.state == "failure" && r.says.starts_with("Canceled");
    let is = |state: &'static str| reports.iter().find(move |r| r.state == state && !stopped(r));
    for (state, found, does) in [
        (MainState::Red, is("failure").or_else(|| is("error")), "is red"),
        (MainState::Running, is("pending"), "still runs"),
    ] {
        if let Some(r) = found {
            return Ok(reported(at, state, r, format!("a run of this commit {does}: {}", r.name)));
        }
    }
    if let Some(r) = reports.iter().find(stopped) {
        return Err(format!("{} of run {} of its newest commit was stopped", r.name, r.run));
    }
    if let Some(r) = reports.iter().find(|r| !matches!(r.state.as_str(), "success" | "skipped")) {
        return Err(format!(
            "{} ended with {:?}, and nobody here knows what that means",
            r.name, r.state
        ));
    }
    let mut missing = Vec::new();
    for (file, text) in client.workflow_texts(&head)? {
        let started = started_by_a_push(&file, &text)?;
        let runs: BTreeSet<u64> = reports.iter().filter(|r| started.contains(&r.name)).map(|r| r.run).collect();
        if runs.is_empty() {
            missing.extend(started);
            continue;
        }
        for name in &started {
            let without = runs.iter().filter(|run| !reports.iter().any(|r| r.run == **run && r.name == *name));
            missing.extend(without.map(|run| format!("{name} of run {run}")));
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "no check of its newest commit failed, and one has not reported: {}",
            missing.join(", ")
        ));
    }
    let last = reports
        .iter()
        .filter(|r| r.state == "success")
        .max_by_key(|r| ts(&r.at).map(|ms| ms as i64));
    let last = last.ok_or("no check of its newest commit ran")?;
    Ok(reported(
        at,
        MainState::Green,
        last,
        format!("all {} checks of its newest commit", reports.len()),
    ))
}

/// The names under which the jobs of a workflow report when a push starts it.
fn started_by_a_push(file: &str, text: &str) -> Seen<Vec<String>> {
    let doc = paddock_ci_config::yaml::parse(text).map_err(|e| format!("its workflow {file} cannot be read: {e}"))?;
    let on = doc
        .get("on")
        .ok_or_else(|| format!("its workflow {file} does not say what starts it"))?;
    let push = |t: Option<&str>| t == Some("push");
    if !push(on.text()) && !on.items().iter().any(|i| push(i.text())) && on.get("push").is_none() {
        return Ok(Vec::new());
    }
    let workflow = doc.get_text("name").unwrap_or(file);
    let jobs = doc.get("jobs").map(|j| j.entries()).unwrap_or_default();
    let name = |(id, job): &(String, _)| {
        format!(
            "{workflow} / {} (push)",
            paddock_ci_config::yaml::Node::get_text(job, "name").unwrap_or(id)
        )
    };
    Ok(jobs.iter().map(name).collect())
}

fn reported(at: &str, state: MainState, by: &Report, says: String) -> Main {
    Main {
        state,
        says,
        run: Some(Run {
            name: format!("run {}", by.run),
            address: format!("{at}/actions/runs/{}/jobs/{}", by.run, by.job),
        }),
        at: ts(&by.at).map(|ms| (ms / 1000.0) as i64),
    }
}

/// The newest runs that `query` names, the newest first. `asked` says whether one is what was asked for: a server that ignores the question
/// must not be believed.
fn runs_of(client: &mut Client<'_>, query: &str, asked: impl Fn(&RunInfo) -> bool) -> Seen<Vec<RunInfo>> {
    let page = client.runs_page_where(1, query)?;
    let (mut runs, all) = (page.runs, page.total);
    if runs.len() as u64 != all.min(RUNS_A_PAGE as u64) {
        return Err(format!("the server's list of runs names {} of {all}", runs.len()));
    }
    if let Some(other) = runs.iter().find(|r| !asked(r)) {
        return Err(format!(
            "asked for the runs with {query}, the server gave run {}, which is none of them",
            other.id
        ));
    }
    runs.sort_by_key(|r| Reverse(r.id));
    Ok(runs)
}

/// How a run that has ended counts.
fn ended(run: &RunInfo) -> Seen<MainState> {
    match run.conclusion.as_str() {
        "success" => Ok(MainState::Green),
        "failure" => Ok(MainState::Red),
        other => Err(format!(
            "run {} ended with {other:?}, and nobody here knows what that means",
            run.id
        )),
    }
}

/// The last one of `runs` (the newest first) that has ended, in words.
fn last(runs: &[&RunInfo]) -> Seen<String> {
    let before = runs.iter().find(|r| r.finished() && !passed_over(&r.conclusion));
    Ok(match before {
        None => "none before it has ended".into(),
        Some(r) => format!(
            "the last one that ended, run {}, was {}",
            r.id,
            if ended(r)? == MainState::Green { "green" } else { "red" }
        ),
    })
}

fn shown(at: &str, state: MainState, run: &RunInfo, says: String) -> Main {
    let when = if state == MainState::Running {
        &run.created_at
    } else {
        &run.completed_at
    };
    Main {
        state,
        says,
        run: Some(Run {
            name: format!("run {}", run.id),
            address: format!("{at}/actions/runs/{}", run.id),
        }),
        // A moment of the server fits: it is milliseconds since 1970.
        at: ts(when).map(|ms| (ms / 1000.0) as i64),
    }
}

#[cfg(test)]
#[path = "main_state_tests.rs"]
mod tests;
