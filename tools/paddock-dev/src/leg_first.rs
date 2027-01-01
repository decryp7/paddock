//! `dev ci failed-first`: the tests of a CI leg that failed in an earlier run, before everything else that the leg does (roadmap 1994). The plan
//! names them ([`crate::plan_first`]). When one fails again the job ends here; after a pass the leg does all that it does anyway, these tests
//! included, so this step proves nothing that the leg doesn't.
//!
//! Only a test that failed at both tries ends the job. With one that passed at its second try, or when nextest's report doesn't tell, this step
//! is red (ER-12) and the leg goes on whole: a grade of a flaky test rests on all that the leg does. What can't be asked (the tests don't
//! compile, the list can't be read) is said, and the leg goes on too: its own steps meet the same fault and name it.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_nextest_exit::TEST_RUN_FAILED;
use crate::ci_run::contract;
use crate::ci_runs::results::{Line, Outcome, Tool};
use crate::ci_runs::results_adapt::{KeepArgs, adapt, keep};
use crate::ci_runs::step::{self, StepArgs};
use crate::ci_tool::{Output, ToolCall};
use crate::job_end::ABORTED;
use crate::log_text::oline;
use crate::nextest_list::Listing;
use crate::plan_since::{FIRST_STEP, FailedTest, FilterAtom, filterset, filterset_atoms};
use paddock_cli::Report;
use paddock_run::programs::Work;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// What starts the tests of an app that opens windows, as in `.gitea/actions/app-gates`.
const DISPLAY: [&str; 5] = [
    "xvfb-run",
    "--auto-servernum",
    "--server-args=-screen 0 1280x1024x24",
    "dbus-run-session",
    "--",
];

/// The most that a listing of nextest is read.
const LISTING: usize = 64 << 20;

/// `dev ci failed-first`.
#[derive(clap::Args, Debug)]
pub struct FirstArgs {
    /// The Cargo workspace folder, relative to the repository root: its contract names the build flags of its tests.
    #[arg(long)]
    pub workspace: String,
    /// The tests, as the plan wrote them into the leg's field `first`.
    #[arg(long)]
    pub first: String,
    /// The packages that the leg tests, separated by spaces; empty: all of the workspace.
    #[arg(long, default_value = "")]
    pub packages: String,
    /// The filterset of the leg: a test that it leaves out does not go first. Empty: none.
    #[arg(long, default_value = "")]
    pub filter: String,
    /// As `./dev ci step --must-look`.
    #[arg(long)]
    pub must_look: bool,
    /// As `./dev ci step --obey-file-rights`.
    #[arg(long)]
    pub obey_file_rights: bool,
    /// On Linux the tests run under a virtual display and a session bus, as an app's do.
    #[arg(long)]
    pub display: bool,
    /// More arguments of nextest (`--locked`).
    #[arg(last = true)]
    pub more: Vec<String>,
}

/// The words of a nextest command over the leg's packages, and over `tests` alone when they are given.
fn nextest(a: &FirstArgs, flags: &[String], how: &[&str], tests: Option<&str>) -> Vec<String> {
    let mut words: Vec<String> = ["cargo", "nextest"].iter().chain(how).map(|w| (*w).to_string()).collect();
    if a.packages.trim().is_empty() {
        words.push("--workspace".into());
    }
    for package in a.packages.split_whitespace() {
        words.extend(["-p".into(), package.into()]);
    }
    words.extend(flags.iter().chain(&a.more).cloned());
    words.extend(tests.into_iter().flat_map(|t| ["-E".into(), t.into()]));
    words
}

/// The tests of `first` that the listing holds, as a filterset (`None`: not one), and those that it doesn't.
fn there(first: &str, listing: &Listing) -> Result<(Option<String>, Vec<FilterAtom>), String> {
    let tests: BTreeSet<(&str, &str)> = listing.taken().collect();
    let (here, gone): (Vec<_>, Vec<_>) = filterset_atoms(first)?.into_iter().partition(|atom| match &atom.test {
        Some(test) => tests.contains(&(atom.binary.as_str(), test.as_str())),
        None => tests.iter().any(|(binary, _)| *binary == atom.binary),
    });
    let (named, whole): (Vec<_>, Vec<_>) = here.into_iter().partition(|atom| atom.test.is_some());
    let named: Vec<FailedTest> = named
        .into_iter()
        .filter_map(|FilterAtom { binary, test }| Some(FailedTest { binary, test: test? }))
        .collect();
    let whole = whole.iter().map(|atom| format!("binary_id(={})", atom.binary));
    let here: Vec<String> = filterset(&named).into_iter().chain(whole).collect();
    Ok(((!here.is_empty()).then(|| here.join(" | ")), gone))
}

/// What starts the programs, so that a test sees each command.
pub trait Runs {
    /// Runs a command of a step, whose output the job's log shows: its exit code.
    fn step(&mut self, args: &StepArgs) -> i32;
    /// What `words` print.
    fn text(&mut self, words: &[String]) -> Result<String, String>;
    /// Whether nextest's report of the step that just ended has a test that failed at every try.
    fn failed(&mut self) -> Result<bool, String>;
}

/// The programs of the job.
pub struct Real;

/// Gives nextest's report a name of its own: the leg's own tests write theirs to the same place.
fn put_aside() -> Result<Report, String> {
    let label = "first".into();
    let profile = "ci".into();
    keep(&KeepArgs {
        label,
        profile,
        dirs: Vec::new(),
    })
    .map_err(|e| e.text())
}

impl Runs for Real {
    fn step(&mut self, args: &StepArgs) -> i32 {
        if args.kind == Work::Test {
            // An earlier run's report must not speak for this one.
            if let Err(why) = put_aside() {
                oline(&format!("::warning::failed-first: {why}"));
            }
        }
        step::run_and_return(args)
    }

    fn failed(&mut self) -> Result<bool, String> {
        let kept = put_aside()?;
        oline(kept.text.trim_end());
        failed_in(&kept.data["kept"])
    }

    fn text(&mut self, words: &[String]) -> Result<String, String> {
        let env: HashMap<String, String> = crate::process_env::vars().collect();
        let (program, args) = words.split_first().ok_or("no command")?;
        let call = ToolCall::new(program.as_str())
            .args(args.iter().cloned())
            // cargo builds anew when a variable that a build script reads is not there: it gets all that the step before had.
            .pass(env.keys().cloned())
            .builds()
            .output(Output::Capture)
            .max_output(LISTING);
        let ran = call.run(&env, &mut std::io::stderr())?;
        if !ran.success {
            return Err(format!(
                "{}: {}",
                ran.how,
                ran.stderr
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("it printed nothing")
            ));
        }
        ran.stdout
    }
}

/// Whether one of the nextest reports `kept` has a test that failed at every try.
fn failed_in(kept: &serde_json::Value) -> Result<bool, String> {
    let files = kept.as_array().filter(|k| !k.is_empty()).ok_or("nextest left no report")?;
    let mut failed = false;
    for file in files.iter().filter_map(serde_json::Value::as_str) {
        let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
        for line in adapt(Tool::Nextest, &text) {
            match line {
                Line::Problem { why, .. } => return Err(format!("{file}: {why}")),
                Line::Test { outcome, .. } => failed |= outcome == Outcome::Failed,
                Line::Step { .. } | Line::Plan { .. } | Line::End { .. } => {}
            }
        }
    }
    Ok(failed)
}

/// What the step came to.
#[derive(Debug, PartialEq, Eq)]
pub enum First {
    /// The tests passed, or none of them is here: the leg goes on.
    GoOn(String),
    /// They could not be asked (why): the leg goes on.
    NotKnown(String),
    /// One failed again, at both tries: this command and its code. The job ends.
    Red(i32, String),
    /// Red as well, but the leg goes on (why): one passed at its second try, or how they ended is not known.
    RedGoesOn(i32, String, String),
}

/// Runs the tests that failed last.
pub fn first(a: &FirstArgs, flags: &[String], runs: &mut dyn Runs) -> First {
    let step = |name: &str, kind, command: Vec<String>, tests: bool| StepArgs {
        name: Some(name.to_string()),
        kind,
        made: Vec::new(),
        must_look: tests && a.must_look,
        may_not_look: Vec::new(),
        obey_file_rights: tests && a.obey_file_rights,
        beside: None,
        command,
    };
    // Built in a step of its own, whose output the log shows as it comes; the listing after it only reads. Both without the tests of the
    // earlier run: nextest refuses the whole filter when it names a program that is gone.
    let build = nextest(a, flags, &["run", "--no-run"], None);
    let leg = Some(a.filter.trim()).filter(|f| !f.is_empty());
    let code = runs.step(&step("Failed last time, the build", Work::Compile, build, false));
    if code != 0 {
        return First::NotKnown(format!("the tests could not be built (exit {code}, see above)"));
    }
    let found = runs
        .text(&nextest(a, flags, &["list", "--message-format", "json"], leg))
        .and_then(|text| Listing::parse(&text))
        .and_then(|listing| there(&a.first, &listing));
    let (here, gone) = match found {
        Ok(found) => found,
        Err(why) => return First::NotKnown(format!("which of the tests are here is not known: {why}")),
    };
    for test in &gone {
        oline(&format!(
            "::warning::failed-first: {test} failed last time and is not in this leg (renamed, removed or left out here), so it does not go first"
        ));
    }
    let Some(here) = here else {
        return First::GoOn("none of the tests that failed last time is in this leg".into());
    };
    let mut command: Vec<String> = if a.display && cfg!(target_os = "linux") {
        DISPLAY.map(String::from).into()
    } else {
        Vec::new()
    };
    command.extend(nextest(a, flags, &["run", "--profile", "ci", "--no-fail-fast"], Some(&here)));
    let shown = command.join(" ");
    let code = runs.step(&step(FIRST_STEP, Work::Test, command, true));
    // Asked after a pass too: the report gets out of the way of the leg's own. Its answer counts only when a test failed.
    let failed = runs.failed();
    match code {
        0 => First::GoOn("the tests that failed last time pass; now everything".into()),
        6 => First::NotKnown("a test that failed last time could not look at what it checks".into()),
        TEST_RUN_FAILED => match failed {
            Ok(true) => First::Red(code, shown),
            Ok(false) => First::RedGoesOn(
                code,
                shown,
                "a test that failed last time is flaky: it passed at its second try".into(),
            ),
            Err(why) => First::RedGoesOn(code, shown, format!("whether a test failed at both tries is not known: {why}")),
        },
        code => First::NotKnown(format!("the tests that failed last time could not be run (exit {code}, see above)")),
    }
}

/// `dev ci failed-first`: 0 when the leg goes on, 5 when a test failed; whether the job then ends here is in [`ABORTED`].
pub fn run(a: &FirstArgs, root: &Path) -> i32 {
    let flags = match contract::nextest_args(root, &a.workspace) {
        Ok(flags) => flags,
        Err(why) => {
            oline(&format!(
                "::warning::failed-first: the build flags of {} are not known: {why}",
                a.workspace
            ));
            return 0;
        }
    };
    let ended = first(a, &flags, &mut Real);
    let later = crate::process_env::var("GITHUB_ENV").filter(|p| !p.is_empty()).map(PathBuf::from);
    say(&ended, later.as_deref())
}

/// Says how it ended, and tells the later steps of a red job to do nothing.
fn say(ended: &First, later: Option<&Path>) -> i32 {
    match ended {
        First::GoOn(why) => oline(&format!("failed-first: {why}")),
        First::NotKnown(why) => oline(&format!("::warning::failed-first: {why}. The leg goes on and runs everything")),
        First::Red(code, command) => {
            oline(&format!("::error::failed (exit {code}): {command}"));
            let told = later.map(|file| paddock_env::append_line(file, format!("{ABORTED}=1")));
            match told {
                Some(Ok(())) => {
                    oline("failed-first: a test that failed last time fails again, so this job ends here; its other steps do not run")
                }
                Some(Err(why)) => oline(&format!(
                    "::warning::failed-first: the later steps can't be told, so they run too: {why}"
                )),
                None => {}
            }
            return 5;
        }
        First::RedGoesOn(code, command, why) => {
            oline(&format!("::error::failed (exit {code}): {command}"));
            oline(&format!(
                "::warning::failed-first: {why}. This step is red, and the leg goes on and runs everything"
            ));
            return 5;
        }
    }
    0
}

#[cfg(test)]
mod tests;
