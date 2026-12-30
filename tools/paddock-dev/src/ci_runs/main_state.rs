// ci-runs-reader: says for a person whether main is green; no landing and no tag reads it
//! Is the main branch of a repository green? The one answer to that question for a page: green, red or still running, each with its run, or
//! why it is not known.
//!
//! The project whose landings `./dev land` makes is judged as they are: by the counting run of main's newest commit ([`Judged::AsLandings`]). A newer
//! run of something else, such as a mutation run, says nothing about it. Every other repository is judged by the newest run of each workflow
//! that its main branch still has ([`Judged::ByWorkflows`]).

use super::client::{Client, RunInfo, encode_path};
use super::dispatch_guards::passed_over;
use super::green::{self, Touched};
use super::time::ts;
use super::verdict::{self, Verdict};
use crate::plan_since::workflow_file;
use devkit_roadmap::{Main, MainState, Run, Seen};
use std::cmp::Reverse;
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
}

/// Whether main of the repository that `client` reads is green. `at` is the [`address`] of the repository.
pub fn main_state(client: &mut Client<'_>, at: &str, by: Judged<'_>) -> Seen<Main> {
    match by {
        Judged::AsLandings { workflow, root } => counting_run(client, at, workflow, &mut |client, sha| {
            for_a_person(client, workflow, sha, &mut |c, s| green::landing_touched_in(c, workflow, root, s))
        }),
        Judged::ByWorkflows { own } => each_workflow(client, at, own),
    }
}

/// The verdict that a landing reads, without its caution. A test that failed once and passed at the second try is red only in code that the
/// change reaches. When nobody can tell what the change reaches, a landing takes everything; a person is told that it is not known.
fn for_a_person(
    client: &mut Client<'_>,
    workflow: &str,
    sha: &str,
    touched: &mut dyn FnMut(&mut Client<'_>, &str) -> Option<Touched>,
) -> Verdict {
    let mut doubt = None;
    let (verdict, _) = verdict::landing_verdict_with(client, workflow, sha, None, &mut |c, s| {
        let touched = touched(c, s);
        doubt = touched.as_ref().filter(|t| t.unbounded).map(|t| t.measured.clone());
        touched
    });
    match (verdict, doubt) {
        (Verdict::Red { run: Some(run), .. }, Some(why)) => {
            Verdict::NotMeasured(format!("run {run} had a test that passed only at the second try, and {why}"))
        }
        (verdict, _) => verdict,
    }
}

/// How the counting run of `workflow` on main's newest commit ended. `grade` is the reader that landings use, asked about that commit.
fn counting_run(client: &mut Client<'_>, at: &str, workflow: &str, grade: &mut dyn FnMut(&mut Client<'_>, &str) -> Verdict) -> Seen<Main> {
    let head = client.branch_head(MAIN)?;
    let head = head.ok_or("the server shows no branch main here: a wrong repository name, or a token without access to it")?;
    let what = "the counting run of its newest commit";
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
        Verdict::Red { run: Some(run), .. } => (MainState::Red, run, what.to_string()),
        // Only smaller runs: they say nothing of the whole.
        Verdict::Red { run: None, reason } => return Err(reason),
        Verdict::NotMeasured(why) => {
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
    Ok(shown(at, state, &info, says))
}

/// How the newest run of each workflow of main ended: one red one is red, else one that still runs is running.
fn each_workflow(client: &mut Client<'_>, at: &str, own: Option<u64>) -> Seen<Main> {
    let workflows = client.workflows()?;
    let mut runs = runs_of(client, &format!("branch={}", encode_path(MAIN)), |r| r.head_branch == MAIN)?;
    runs.retain(|r| Some(r.id) != own);
    let mut found: Vec<(MainState, &RunInfo, String)> = Vec::new();
    let mut without = Vec::new();
    for file in &workflows {
        let of: Vec<&RunInfo> = runs.iter().filter(|r| workflow_file(&r.path) == *file).collect();
        match of.iter().find(|r| !r.finished() || !passed_over(&r.conclusion)) {
            None => without.push(file.as_str()),
            Some(r) if r.finished() => found.push((ended(r)?, r, file.clone())),
            Some(r) => found.push((MainState::Running, r, format!("{file}; {}", last(&of)?))),
        }
    }
    let looked = format!("among the newest {} runs of main", runs.len());
    let worst = |state| found.iter().find(|(s, ..)| *s == state);
    let first = worst(MainState::Red).or_else(|| worst(MainState::Running));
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
    if own.is_some() {
        says.push_str("; the run that made this page is not counted");
    }
    Ok(shown(at, *state, run, says))
}

/// The newest runs that `query` names, the newest first. `asked` says whether one is what was asked for: a server that ignores the question
/// must not be believed.
fn runs_of(client: &mut Client<'_>, query: &str, asked: impl Fn(&RunInfo) -> bool) -> Seen<Vec<RunInfo>> {
    let mut runs = client.runs_page_where(1, query)?.runs;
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
