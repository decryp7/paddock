// ci-runs-reader: `ci run-test --new`, what the earlier runs of the branch did on each system, never a verdict on a commit
//! What `ci run-test --new` has to start on each system.
//!
//! The macOS runner is the user's own Mac. The user allows each new or changed test of a branch once there, and again only when it was red
//! there or was changed since it last ran there (29 December 2026). What ran there is read from the server: the branch's runs of
//! `run-test.yml` and their results. When one of them can't be read, nobody knows what the Mac has run, and nothing is started there. A test
//! of code that deletes or ends things never starts there ([`CLEAN_UP`]).
//!
//! With `--mac`, Linux and Windows start only what has no whole result on this very commit yet.
use super::new::{Cell, Did, NewTest, Outcome, added_tests, filter_for};
use super::{CouldNotLook, Os, RunReport, RunTestArgs, Unlisted, WORKFLOW, read};
use crate::ci_runs::client::{Client, RunInfo, TimedJob};
use crate::git::Git;
use crate::job_outcome::JobOutcome;
use crate::nextest_list::Place;
use paddock_cli::CliError;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// The most pages of runs that are read of one branch (50 runs each).
const PAGES: u32 = 20;

/// A test as nextest names it: the binary id and the path.
pub type Id = (String, String);

// ---- which tests may run on the Mac ----

/// The words that mark code that deletes folders or ends programs. Its tests never run on the user's own Mac: one that goes wrong deletes or
/// ends something real there. A test counts when a folder, a file or a module on its path holds one of these words, so in doubt it counts, and
/// `tests/it/worktree/ops.rs` counts like `src/worktree/ops.rs`. Linux and Windows run them.
const CLEAN_UP: [&str; 18] = [
    "clean",
    "disk",
    "env_health",
    "guardian",
    "isolation",
    "kept",
    "kill",
    "leftover",
    "prune",
    "reap",
    "remove",
    "retire",
    "sleeper",
    "slot",
    "stop_signal",
    "supervised",
    "sweep",
    "worktree",
];
/// The same, for words that count only as a whole name: inside a longer one they mean something else (`full_tree`).
const CLEAN_UP_NAMES: [&str; 5] = ["ci_host", "paddock-proc", "process", "scope", "tree"];

/// Whether `t` tests code that deletes or ends things.
fn is_clean_up(t: &NewTest) -> bool {
    let modules = t.path.rsplit_once("::").map_or("", |(modules, _)| modules);
    let names = t.file.trim_end_matches(".rs").split('/').chain(modules.split("::"));
    names
        .filter(|n| !n.is_empty())
        .any(|n| CLEAN_UP_NAMES.contains(&n) || CLEAN_UP.iter().any(|word| n.contains(word)))
}

/// Whether `t` may start on the user's Mac at all.
fn may_run_on_mac(t: &NewTest) -> bool {
    t.is_for(Os::Macos) && !is_clean_up(t)
}

// ---- what one system did before, and what is left ----

/// What one earlier run did on one system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Before {
    /// The run.
    pub run: u64,
    /// The commit it tested.
    pub head: String,
    /// What it did with its tests.
    pub did: Did,
    /// The tests that were red.
    pub red: BTreeSet<Id>,
    /// How often each test passed.
    pub passed: BTreeMap<Id, u32>,
}

impl Before {
    /// Whether the run answers for `t`: it ran, or that system doesn't build it or ignores it.
    fn answers(&self, t: &NewTest) -> bool {
        self.did.ran.contains(&t.id())
            || self.did.built.as_ref().is_ok_and(|l| match l.place(&t.binary, &t.path) {
                Place::NotBuilt => true,
                Place::Built(case) => case.ignored,
                // Another workspace's run says nothing about this program.
                Place::NoProgram | Place::NotAsked => false,
            })
    }

    /// The run as far as it stands for a new one with `stress` repeats of the commit `head`: without the tests that passed less often or could
    /// not look. A red one stays, so that an older green run can't stand for it. `None`: nothing of it does.
    pub fn stands_for(mut self, head: &str, stress: u32) -> Option<Before> {
        if self.head != head || !self.did.asked || self.did.built.is_err() {
            return None;
        }
        let whole = |id: &Id| self.red.contains(id) || (self.passed.get(id).is_some_and(|n| *n >= stress) && !self.did.is_blind(id));
        let ran = self.did.ran.iter().filter(|id| whole(id)).cloned().collect();
        self.did.ran = ran;
        Some(self)
    }
}

/// Why a test starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    /// It never ran there on this branch.
    First,
    /// It was red there, in this run.
    Red(u64),
    /// It was changed since this run.
    Changed(u64),
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Why::First => write!(f, "never ran there on this branch"),
            Why::Red(run) => write!(f, "red there in run {run}"),
            Why::Changed(run) => write!(f, "changed since run {run} there"),
        }
    }
}

/// What one system has to do, by what it did before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// The tests to start, each with its reason.
    pub start: Vec<(NewTest, Why)>,
    /// The tests that an earlier run answers for: not started again. Each with that run.
    pub done: Vec<(NewTest, Before)>,
    /// The newest earlier run that had one of the tests, with its commit.
    pub last: Option<(u64, String)>,
}

/// Decides for each of `tests` by the last run that answers for it. `before` gives the runs newest first and is asked only as long as a test
/// is open; `changed` names the tests that differ between a commit and the branch head.
///
/// # Errors
/// A run or a commit can't be read, so that what the system has run is not known.
pub fn plan(
    tests: &[NewTest],
    mut before: impl Iterator<Item = Result<Before, String>>,
    mut changed: impl FnMut(&str) -> Result<BTreeSet<Id>, String>,
) -> Result<Plan, String> {
    let mut out = Plan::default();
    let mut open: Vec<NewTest> = tests.to_vec();
    while !open.is_empty() {
        let Some(run) = before.next().transpose()? else {
            break;
        };
        let (here, rest): (Vec<_>, Vec<_>) = open.into_iter().partition(|t| run.answers(t));
        open = rest;
        if here.is_empty() {
            continue;
        }
        // per-item: one comparison of two commits for each run that decides something
        let differs = changed(&run.head)?;
        out.last.get_or_insert_with(|| (run.run, run.head.clone()));
        for t in here {
            if run.red.contains(&t.id()) {
                out.start.push((t, Why::Red(run.run)));
            } else if differs.contains(&t.id()) {
                out.start.push((t, Why::Changed(run.run)));
            } else {
                out.done.push((t, run.clone()));
            }
        }
    }
    out.start.extend(open.into_iter().map(|t| (t, Why::First)));
    out.start.sort();
    Ok(out)
}

/// [`plan`] for the user's Mac, over the tests that may run there.
///
/// # Errors
/// As [`plan`].
pub fn plan_mac(
    tests: &[NewTest],
    before: impl Iterator<Item = Result<Before, String>>,
    changed: impl FnMut(&str) -> Result<BTreeSet<Id>, String>,
) -> Result<Plan, String> {
    let allowed: Vec<NewTest> = tests.iter().filter(|t| may_run_on_mac(t)).cloned().collect();
    plan(&allowed, before, changed)
}

impl Plan {
    /// Every test of `tests`, as if none had run.
    pub fn whole(tests: &[NewTest]) -> Plan {
        Plan {
            start: tests.iter().map(|t| (t.clone(), Why::First)).collect(),
            ..Plan::default()
        }
    }

    /// The tests to start, by their reason.
    fn reasons(&self) -> Vec<String> {
        let mut by: BTreeMap<Why, Vec<&str>> = BTreeMap::new();
        for (t, why) in &self.start {
            by.entry(*why).or_default().push(&t.path);
        }
        by.iter().map(|(why, t)| format!("{} {why}: {}", t.len(), t.join(", "))).collect()
    }
}

/// What the systems did before, as far as the command asks.
pub struct Past {
    /// Linux and Windows. One that is missing starts every test.
    pub ci: BTreeMap<&'static str, Plan>,
    /// The Mac ([`plan_mac`]), or why that is not known.
    pub mac: Result<Plan, String>,
}

// ---- what starts ----

/// One run to start: tests of one workspace, how often each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The tests, at least one.
    pub tests: Vec<NewTest>,
    /// The filterset that names exactly them.
    pub filter: String,
    /// How often each test runs.
    pub stress: u32,
}

/// What one system has to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Work {
    /// The system.
    pub os: Os,
    /// The runs to start, one after the other.
    pub runs: Vec<Run>,
    /// What needs no run.
    pub cells: Vec<Cell>,
    /// For the Mac, why each test starts there.
    pub why: Vec<String>,
}

/// The one place that says what starts where and how often: Linux and Windows always, `stress` times; the Mac only with `mac`, each test
/// once, never one that may not run there, and nothing when what ran there is not known.
pub fn works(tests: &[NewTest], stress: u32, mac: bool, past: &Past) -> Vec<Work> {
    let ci = [Os::Linux, Os::Windows].into_iter().map(|os| {
        let all = Plan::whole(tests);
        Work::of(os, stress, past.ci.get(os.input()).unwrap_or(&all))
    });
    ci.chain(mac.then(|| on_mac(tests, &past.mac))).collect()
}

fn on_mac(tests: &[NewTest], past: &Result<Plan, String>) -> Work {
    let (allowed, not): (Vec<NewTest>, Vec<NewTest>) = tests.iter().cloned().partition(may_run_on_mac);
    let mut out = match past {
        Ok(plan) => {
            // The one place that starts anything there, so it looks itself and doesn't rely on who made the plan.
            let mut plan = plan.clone();
            plan.start.retain(|(t, _)| may_run_on_mac(t));
            Work::of(Os::Macos, 1, &plan)
        }
        Err(why) => {
            let why = format!(
                "what ran there before is not known, so nothing was started there: {why}. Next: repair that and start it again; when it can't \
                 be repaired, ask the user whether these tests may run on their Mac"
            );
            let mut out = Work::of(Os::Macos, 1, &Plan::default());
            out.cells = unknown(Os::Macos, &allowed, &why);
            out
        }
    };
    out.why = past.iter().flat_map(Plan::reasons).map(|r| format!("macos starts {r}")).collect();
    let (clean_up, not_for): (Vec<_>, Vec<_>) = not.into_iter().partition(|t| t.is_for(Os::Macos));
    out.cells.extend(cells(Os::Macos, &clean_up, &Outcome::KeptOff));
    out.cells.extend(cells(Os::Macos, &not_for, &Outcome::NotForSystem));
    out
}

impl Work {
    fn of(os: Os, stress: u32, plan: &Plan) -> Work {
        let mut out = Work {
            os,
            runs: Vec::new(),
            cells: Vec::new(),
            why: Vec::new(),
        };
        let start: Vec<NewTest> = plan.start.iter().map(|(t, _)| t.clone()).collect();
        for here in by_workspace(&start) {
            // The filter names the tests that are not for this system too, so that nextest's list says whether that is so.
            if here.iter().any(|t| t.is_for(os)) {
                out.runs.extend(parts(&here, super::MAX_FILTER).into_iter().map(|tests| Run {
                    filter: filter_for(&tests),
                    tests,
                    stress,
                }));
            } else {
                out.cells.push(Cell::of(os, here, Outcome::NotForSystem));
            }
        }
        let mut done: BTreeMap<u64, (&Before, Vec<NewTest>)> = BTreeMap::new();
        for (t, before) in &plan.done {
            done.entry(before.run).or_insert_with(|| (before, Vec::new())).1.push(t.clone());
        }
        for (before, tests) in done.into_values() {
            out.cells.extend(cells(os, &tests, &Outcome::Before(Box::new(before.clone()))));
        }
        out
    }
}

/// What a run without `--mac` says of the Mac at its end; `command` starts it there.
pub fn mac_line(mac: &Result<Plan, String>, command: &str) -> String {
    let next = format!("When the review has cleared this head: {command}");
    let plan = match mac {
        Ok(plan) => plan,
        Err(why) => return format!("macOS: not part of this run, and what ran there before is not known: {why}"),
    };
    match &plan.last {
        None if plan.start.is_empty() => "macOS: none of these tests runs there".to_string(),
        None => format!("macOS: not run yet. {next}"),
        Some((run, head)) => {
            let ran = format!("macOS: last run there {run} at {}", crate::git::short(head));
            if plan.start.is_empty() {
                format!("{ran}, and no test is left for it")
            } else {
                format!("{ran}; left for it: {}. {next}", plan.reasons().join("; "))
            }
        }
    }
}

/// `tests` in as few parts as the length of one filterset allows, each test in exactly one, in order.
fn parts(tests: &[NewTest], most: usize) -> Vec<Vec<NewTest>> {
    let mut out: Vec<Vec<NewTest>> = Vec::new();
    for t in tests {
        if let Some(last) = out.last_mut() {
            last.push(t.clone());
            if filter_for(last).len() <= most {
                continue;
            }
            last.pop();
        }
        out.push(vec![t.clone()]);
    }
    out
}

fn by_workspace(tests: &[NewTest]) -> Vec<Vec<NewTest>> {
    let mut out: BTreeMap<&str, Vec<NewTest>> = BTreeMap::new();
    for t in tests {
        out.entry(&t.ws).or_default().push(t.clone());
    }
    out.into_values().collect()
}

/// One cell with `outcome` for each workspace of `tests`.
fn cells(os: Os, tests: &[NewTest], outcome: &Outcome) -> Vec<Cell> {
    by_workspace(tests).into_iter().map(|t| Cell::of(os, t, outcome.clone())).collect()
}

/// One cell for each workspace of `tests`: nothing is known of them on `os`.
pub fn unknown(os: Os, tests: &[NewTest], why: &str) -> Vec<Cell> {
    cells(os, tests, &Outcome::NotMeasured(why.to_string()))
}

// ---- what the server knows ----

/// The runs of `run-test.yml` on `branch`, newest first.
///
/// # Errors
/// The list can't be read to its end, or one of the runs is still going on macOS.
pub fn runs_of(client: &mut Client, branch: &str) -> Result<Vec<RunInfo>, String> {
    let query = format!("event=workflow_dispatch&branch={}", crate::ci_runs::client::encode_path(branch));
    let mut runs: Vec<RunInfo> = Vec::new();
    let mut page = 1;
    loop {
        if page > PAGES {
            return Err(format!("{branch} has more than {} runs", PAGES * 50));
        }
        // per-item: one request for each page of the branch's runs, at most PAGES
        let got = client.runs_page_where(page, &query)?.runs;
        let last = got.len() < 50;
        runs.extend(got.into_iter().filter(|r| r.workflow() == WORKFLOW && r.head_branch == branch));
        if last {
            break;
        }
        page += 1;
    }
    runs.sort_by_key(|r| std::cmp::Reverse(r.id));
    // per-item: the job list of each run that isn't over, one or two at most
    for going in runs.iter().filter(|r| !r.finished()) {
        let jobs = client.all_jobs(going.id)?.unwrap_or_default();
        if jobs.is_empty() || jobs.iter().any(|j| is_on(j, Os::Macos)) {
            return Err(format!("run {} is still going, and may be on macOS", going.id));
        }
    }
    Ok(runs)
}

/// Whether `job` is run-test.yml's on `os`: its name holds the runner's label.
fn is_on(job: &TimedJob, os: Os) -> bool {
    job.name.contains(match os {
        Os::Linux => "ubuntu",
        Os::Macos => "macos",
        Os::Windows => "windows",
    })
}

/// What the finished run `run` did on `os`; `None`: it was a run of another system, or no test started in it.
///
/// # Errors
/// It ran there, and what it ran is not known.
pub fn before(client: &mut Client, run: &RunInfo, os: Os) -> Result<Option<Before>, String> {
    let jobs = client
        .all_jobs(run.id)?
        .ok_or_else(|| format!("the server has no job list for run {}", run.id))?;
    let Some(job) = jobs.iter().find(|j| is_on(j, os)) else {
        return Ok(None);
    };
    // Ended before the step that starts the tests.
    if job.never_ran() || job.skipped_steps.iter().any(|s| s == super::TESTS_STEP) {
        return Ok(None);
    }
    let unknown = |why: &str| Err(format!("which tests run {} ran on {} is not known: {why}", run.id, os.input()));
    let report = read(client, run.id, 1)?;
    if let Err(why) = &report.ran {
        // The step makes the list first and ends when that fails, for example because the tests don't compile.
        let no_list = matches!(report.built, Err(Unlisted::Broken(_)));
        return if job.outcome == JobOutcome::Failed && no_list {
            Ok(None)
        } else {
            unknown(why)
        };
    }
    let did = Did::of(&report);
    let lost = did.built.iter().flat_map(|l| l.taken()).find_map(|(b, t)| {
        let id = (b.to_string(), t.to_string());
        (!did.ran.contains(&id)).then_some(id)
    });
    if let Some((binary, test)) = lost {
        return unknown(&format!("it took {binary} {test}, and the results file does not hold it"));
    }
    let tests = &report.stress.tests;
    Ok(Some(Before {
        run: run.id,
        head: run.head_sha.clone(),
        did,
        red: tests.iter().filter(|(_, r)| r.failed() > 0).map(|(id, _)| id.clone()).collect(),
        passed: tests.iter().map(|(id, r)| (id.clone(), r.passed)).collect(),
    }))
}

/// [`past`] from the server that `a` names.
///
/// # Errors
/// There is no token for it.
pub fn past_of(
    a: &RunTestArgs,
    max: Duration,
    git: &Git<'_>,
    branch: &str,
    head: &str,
    tests: &[NewTest],
    stress: u32,
) -> Result<Past, CliError> {
    let token = crate::ci_runs::token_from(crate::process_env::var("GITEA_TOKEN"))?;
    let mut http = crate::wait::begin(max).http;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    Ok(past(&mut client, a.mac, git, branch, head, tests, stress))
}

/// What the earlier runs of the branch did on each system. Linux and Windows are asked only with `--mac`, whose own work is the Mac's: what has
/// a whole result on this commit isn't run again there. What can't be read of them is simply run.
pub fn past(client: &mut Client, mac: bool, git: &Git<'_>, branch: &str, head: &str, tests: &[NewTest], stress: u32) -> Past {
    let mut runs = match runs_of(client, branch) {
        Ok(runs) => runs,
        Err(why) => {
            return Past {
                ci: BTreeMap::new(),
                mac: Err(why),
            };
        }
    };
    runs.retain(|r| r.finished());
    let mut ci = BTreeMap::new();
    for os in [Os::Linux, Os::Windows].into_iter().filter(|_| mac) {
        // per-item: the runs of this commit, two or three
        let here = runs.iter().filter(|r| r.head_sha == head).map(|r| before(client, r, os));
        let whole = here.filter_map(|b| b.map(|b| b.and_then(|b| b.stands_for(head, stress))).transpose());
        let done = plan(tests, whole, |_| Ok(BTreeSet::new()));
        let not_known = format!("what ran on {} is not known, so all of it runs", os.input());
        ci.extend(crate::log_text::or_warn(done, &not_known).map(|p| (os.input(), p)));
    }
    // per-item: newest first, and only until each test is decided
    let before = runs.iter().map(|r| before(client, r, Os::Macos));
    let mac = plan_mac(tests, before.filter_map(Result::transpose), |then| {
        if !git.has_commit(then)? {
            return Err(format!(
                "the commit {then} that ran there is not in this checkout (`git fetch origin {then}`)"
            ));
        }
        let changed = added_tests(git, then, head)?;
        Ok(changed.new.iter().map(NewTest::id).collect())
    });
    Past { ci, mac }
}

impl Did {
    /// What a finished run did with its tests, from its results file and its list.
    pub fn of(report: &RunReport) -> Did {
        let pair = |n: &String| n.split_once(' ').map(|(b, t)| (b.to_string(), t.to_string()));
        Did {
            ran: report.ran.iter().flatten().filter_map(pair).collect(),
            built: report.built.clone().map_err(|e| e.to_string()),
            blind: report.not_measured.tests().into_iter().cloned().collect(),
            asked: matches!(&report.not_measured, CouldNotLook::Asked(read) if read.unreadable == 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::new::tests::{BOTH, blind_record, listing, new_test};
    use super::*;

    const ALL: [&str; 3] = ["linux", "windows", "macos"];

    fn ids(paths: &[&str]) -> BTreeSet<Id> {
        paths.iter().map(|p| ("a".to_string(), p.to_string())).collect()
    }

    /// Run `run` of the commit `head-<run>`: it built `built` (`name!`: ignored), and each of `ran` passed twice but for the red ones.
    fn earlier(run: u64, built: &[&str], ran: &[&str], red: &[&str]) -> Before {
        Before {
            run,
            head: format!("head-{run}"),
            did: Did {
                ran: ids(ran),
                built: Ok(listing(built)),
                blind: Vec::new(),
                asked: true,
            },
            red: ids(red),
            passed: ids(ran).difference(&ids(red)).map(|id| (id.clone(), 2)).collect(),
        }
    }

    fn started(p: &Plan) -> Vec<(&str, Why)> {
        p.start.iter().map(|(t, w)| (t.path.as_str(), *w)).collect()
    }

    fn at(file: &str, path: &str) -> NewTest {
        let mut t = new_test("a", path, &ALL);
        t.file = file.into();
        t
    }

    /// The modules whose tests never run on the user's Mac, each in the shapes that its tests have, and ordinary ones beside them.
    #[test]
    fn a_test_of_code_that_deletes_or_ends_things_is_known_by_its_place() {
        for file in [
            "tools/paddock-dev/src/safe_remove.rs",
            "tools/paddock-dev/src/safe_remove/leftover/tests.rs",
            "tools/paddock-dev/tests/it/safe_remove_lint.rs",
            "tools/paddock-dev/src/disk/clean.rs",
            "tools/paddock-dev/src/worktree/ops.rs",
            "tools/paddock-dev/tests/it/worktree/landed.rs",
            "tools/paddock-dev/src/env_health/tests.rs",
            "tools/paddock-dev/src/ci_isolation/tmpdir.rs",
            "tools/paddock-dev/tests/it/ci_isolation.rs",
            "tools/paddock-dev/src/release_isolation/setup.rs",
            "tools/paddock-dev/src/kept_folders/register_tests.rs",
            "tools/paddock-dev/src/ci_host/cleanup.rs",
            "tools/paddock-dev/src/ci_host/phase.rs",
            "tools/paddock-dev/src/land/slot/tests.rs",
            "crates/paddock-proc/src/supervised.rs",
            "crates/paddock-proc/src/tree.rs",
            "crates/paddock-proc/tests/it/scope.rs",
            "crates/paddock-proc/src/identity.rs",
            "crates/other/src/supervised.rs",
            "crates/other/src/tree.rs",
            "crates/other/src/scope.rs",
            "crates/devkit-build-sweep/src/unused.rs",
            "crates/paddock-testkit/tests/it/process.rs",
        ] {
            assert!(is_clean_up(&at(file, "tests::x")), "{file}");
        }
        assert!(is_clean_up(&at("a/src/lib.rs", "worktree::tests::x")), "a module inside a file");
        for (file, path) in [
            (
                "tools/paddock-dev/src/ci_runs/run_test/new.rs",
                "ci_runs::run_test::new::tests::a_clean_disk",
            ),
            ("tools/paddock-dev/src/plan_whole_tree.rs", "plan_whole_tree::tests::x"),
            ("tools/paddock-dev/src/process_env.rs", "process_env::tests::x"),
            (
                "tools/paddock-dev/src/merge_check/undone_work.rs",
                "merge_check::undone_work::tests::x",
            ),
            ("tools/paddock-dev/src/trailers.rs", "x"),
        ] {
            assert!(!is_clean_up(&at(file, path)), "{file}");
        }
    }

    /// The user's rule: once, and again only when it was red there or was changed since it last ran there.
    #[test]
    fn a_test_starts_on_the_mac_once_and_again_only_when_red_there_or_changed_since() {
        let names = ["green", "red", "changed", "red_then_green", "ignored", "ignored_no_more"];
        let tests = names.map(|n| new_test("a", n, &ALL));
        let built = ["green", "changed", "red_then_green", "ignored!", "ignored_no_more!"];
        let mut runs = [
            earlier(9, &[], &["red", "red_then_green"], &["red"]),
            earlier(8, &built, &["green", "changed", "red_then_green"], &["red_then_green"]),
        ];
        // Without its list a run answers only for the tests that it ran.
        runs[0].did.built = Err("a run from before the list".into());
        // `red` is unchanged and its product code was repaired: red there is enough. `red_then_green` counts by its last run.
        let changed = |head: &str| {
            Ok(match head {
                "head-8" => ids(&["changed", "ignored_no_more", "elsewhere"]),
                _ => ids(&["ignored", "ignored_no_more"]),
            })
        };
        let p = plan(&tests, runs.iter().cloned().map(Ok), changed).unwrap();
        assert_eq!(
            started(&p),
            [
                ("changed", Why::Changed(8)),
                ("ignored_no_more", Why::Changed(8)),
                ("red", Why::Red(9)),
            ]
        );
        let done: Vec<(&str, u64)> = p.done.iter().map(|(t, b)| (t.path.as_str(), b.run)).collect();
        assert_eq!(done, [("red_then_green", 9), ("green", 8), ("ignored", 8)]);
        assert_eq!(p.last, Some((9, "head-9".into())));
        // The run of another workspace says nothing about a program that it doesn't know.
        let other = [new_test("other", "first", &ALL)];
        let p = plan(&other, runs.into_iter().map(Ok), changed).unwrap();
        assert_eq!((started(&p), &p.last), (vec![("first", Why::First)], &None));
        // No run yet: each of them once.
        let p = plan(&tests, std::iter::empty(), |_| unreachable!()).unwrap();
        assert!(p.start.len() == tests.len() && p.done.is_empty() && p.start.iter().all(|(_, w)| *w == Why::First));
    }

    /// Nobody knows what the Mac has run: no plan, so nothing starts. A run behind the one that decides everything isn't asked.
    #[test]
    fn a_run_or_a_commit_that_can_not_be_read_gives_no_plan() {
        let new = [new_test("a", "green", &ALL)];
        let gone = || "gone".to_string();
        let green = earlier(9, &["green"], &["green"], &[]);
        assert_eq!(plan(&new, [Err(gone())].into_iter(), |_| Ok(ids(&[]))), Err(gone()));
        assert_eq!(plan(&new, [Ok(green.clone())].into_iter(), |_| Err(gone())), Err(gone()));
        let p = plan(&new, [Ok(green), Err(gone())].into_iter(), |_| Ok(ids(&[]))).unwrap();
        assert_eq!(p.done.len(), 1);
    }

    /// On Linux and Windows an earlier run stands for a new one only on the same commit, and for each test that has a whole result.
    #[test]
    fn an_earlier_run_stands_only_for_the_same_commit_and_whole_results() {
        let run = || earlier(9, &["green", "red", "blind"], &["green", "red", "blind"], &["red"]);
        let mut with_blind = run();
        with_blind.did.blind = vec![blind_record("blind")];
        let ran = |b: Option<Before>| b.map(|b| b.did.ran);
        assert_eq!(ran(with_blind.clone().stands_for("head-9", 2)), Some(ids(&["green", "red"])));
        assert_eq!(
            ran(with_blind.stands_for("head-9", 3)),
            Some(ids(&["red"])),
            "each passed twice only"
        );
        assert_eq!(ran(run().stands_for("another", 1)), None);
        let mut unasked = run();
        unasked.did.asked = false;
        assert_eq!(ran(unasked.stands_for("head-9", 1)), None);
        let mut unlisted = run();
        unlisted.did.built = Err("cut".into());
        assert_eq!(ran(unlisted.stands_for("head-9", 1)), None);
    }

    /// The table of what starts: system, tests, how often.
    #[test]
    fn what_starts_where_and_how_often() {
        let (x, y) = (new_test("a", "t::x", &ALL), new_test("a", "t::y", &ALL));
        let (win, mut other) = (new_test("a", "t::win", &["windows"]), new_test("b", "t::o", &ALL));
        other.ws = "other".into();
        let del = at("ws/a/src/disk/clean.rs", "disk::clean::x");
        let tests = [x.clone(), y.clone(), win, other.clone(), del];
        let past = |mac: Result<Plan, String>| Past { ci: BTreeMap::new(), mac };
        let first = || plan_mac(&tests, std::iter::empty(), |_| unreachable!());
        let table = |mac: bool, past: &Past| -> Vec<(&str, Vec<String>, u32)> {
            let paths = |r: &Run| r.tests.iter().map(|t| t.path.clone()).collect();
            let mut out = Vec::new();
            for w in works(&tests, 20, mac, past) {
                out.extend(w.runs.iter().map(|r| (w.os.input(), paths(r), r.stress)));
            }
            out
        };
        let names = |n: &[&str]| n.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let here = names(&["t::x", "t::y", "t::win", "disk::clean::x"]);
        let ci = [
            ("linux", names(&["t::o"]), 20),
            ("linux", here.clone(), 20),
            ("windows", names(&["t::o"]), 20),
            ("windows", here, 20),
        ];
        // Without `--mac` nothing starts on the Mac, whatever is left for it.
        assert_eq!(table(false, &past(first())), ci);
        // With it each test that may run there starts once: neither the one for Windows nor the one that deletes.
        let mut with = ci.to_vec();
        with.extend([("macos", names(&["t::o"]), 1), ("macos", names(&["t::x", "t::y"]), 1)]);
        assert_eq!(table(true, &past(first())), with);
        // A plan that names the others too starts them just as little.
        assert_eq!(table(true, &past(Ok(Plan::whole(&tests)))), with);
        let cells = |past: Result<Plan, String>| -> Vec<(Vec<String>, String)> {
            let kind = |o: &Outcome| match o {
                Outcome::NotMeasured(why) if why.contains("ask the user") => "unknown".to_string(),
                Outcome::Before(b) => format!("run {}", b.run),
                other => format!("{other:?}"),
            };
            let paths = |c: &Cell| c.named.iter().map(|t| t.path.clone()).collect();
            let work = on_mac(&tests, &past);
            work.cells.iter().map(|c| (paths(c), kind(&c.outcome))).collect()
        };
        let kept = [
            (names(&["disk::clean::x"]), "KeptOff".to_string()),
            (names(&["t::win"]), "NotForSystem".to_string()),
        ];
        assert_eq!(cells(first()), kept);
        // Not known: nothing starts there, and each test that may run there has a cell that says so.
        assert_eq!(table(true, &past(Err("gone".into()))), ci);
        let mut unknown = vec![
            (names(&["t::o"]), "unknown".to_string()),
            (names(&["t::x", "t::y"]), "unknown".to_string()),
        ];
        unknown.extend(kept.clone());
        assert_eq!(cells(Err("gone".into())), unknown);
        // A second time: only what the plan gives it, with the reason; the rest has a cell.
        let second = Plan {
            start: vec![(y, Why::Red(7))],
            done: vec![
                (x, earlier(7, &["t::x"], &["t::x"], &[])),
                (other, earlier(6, &["t::o"], &["t::o"], &[])),
            ],
            last: None,
        };
        assert_eq!(table(true, &past(Ok(second.clone())))[4..], [("macos", names(&["t::y"]), 1)]);
        assert_eq!(on_mac(&tests, &Ok(second.clone())).why, ["macos starts 1 red there in run 7: t::y"]);
        let mut done = vec![(names(&["t::o"]), "run 6".to_string()), (names(&["t::x"]), "run 7".to_string())];
        done.extend(kept);
        assert_eq!(cells(Ok(second)), done);
        // Linux has its results on this commit already, so only Windows starts.
        let ci_done = Past {
            ci: [("linux", Plan::default())].into(),
            mac: Err(String::new()),
        };
        assert_eq!(table(false, &ci_done), ci[2..]);
    }

    /// As many tests as a branch has: 1855 had 222. One filter holds them, and a shorter one gives parts with each test exactly once.
    #[test]
    fn a_large_branch_is_run_in_parts_that_hold_each_test_once() {
        let name = |i: usize| format!("module_{}::tests::{}_{i}", i % 7, "x".repeat(50));
        let binary = |i: usize| if i < 150 { "a" } else { "a::it" };
        let tests: Vec<NewTest> = (0..222).map(|i| new_test(binary(i), &name(i), &BOTH)).collect();
        assert!(filter_for(&tests).len() > 14_000, "{}", filter_for(&tests).len());
        assert_eq!(parts(&tests, super::super::MAX_FILTER), std::slice::from_ref(&tests));
        let several = parts(&tests, 2_000);
        assert!(
            several.len() > 7 && several.iter().all(|p| filter_for(p).len() <= 2_000),
            "{}",
            several.len()
        );
        assert_eq!(several.concat(), tests);
        // The longest filter that a part may have passes the run's own check, and one byte more doesn't.
        let filter = |n: usize| super::super::filter(&"x".repeat(n));
        assert!(filter(super::super::MAX_FILTER).is_ok() && filter(super::super::MAX_FILTER + 1).is_err());
        // The runs are made of these parts.
        let many: Vec<NewTest> = (0..600).map(|i| new_test("a", &name(i), &BOTH)).collect();
        let runs = Work::of(Os::Linux, 1, &Plan::whole(&many)).runs;
        assert_eq!(runs.len(), 2);
        for r in &runs {
            assert!(filter_for(&r.tests) == r.filter && r.filter.len() <= super::super::MAX_FILTER);
        }
    }

    #[test]
    fn the_last_line_says_what_is_true_of_the_mac() {
        let (x, y) = (new_test("a", "t::x", &ALL), new_test("a", "t::y", &ALL));
        let plan = |start: &[(&NewTest, Why)], ran: bool| {
            Ok(Plan {
                start: start.iter().map(|(t, w)| ((*t).clone(), *w)).collect(),
                done: Vec::new(),
                last: ran.then(|| (7, "0123456789abcdef".to_string())),
            })
        };
        for (mac, want) in [
            (
                Err("gone".to_string()),
                "macOS: not part of this run, and what ran there before is not known: gone",
            ),
            (plan(&[], false), "macOS: none of these tests runs there"),
            (
                plan(&[(&x, Why::First), (&y, Why::First)], false),
                "macOS: not run yet. When the review has cleared this head: CMD",
            ),
            (plan(&[], true), "macOS: last run there 7 at 012345678, and no test is left for it"),
            (
                plan(&[(&x, Why::First), (&y, Why::Red(7))], true),
                "macOS: last run there 7 at 012345678; left for it: 1 never ran there on this branch: t::x; 1 red there in run 7: t::y. When the \
                 review has cleared this head: CMD",
            ),
        ] {
            assert_eq!(mac_line(&mac, "CMD"), want);
        }
    }
}
