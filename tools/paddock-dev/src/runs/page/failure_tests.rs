use super::super::super::machines::{Machines, RedTest};
use super::super::super::report::{Cause, Chain, LastLine, Link, Machine};
use super::super::sample::{drawn, job as one_job, read, report};
use super::*;
use crate::ci_runs::infra::{CHECKOUT_LOST_WHAT, DISK_ACCESS_WHAT};
use crate::ci_runs::logfind;
use crate::ci_runs::step_log::first_error;
use crate::nextest_log;
use crate::runs::model::Micros;
use crate::runs::seen::{self, Failure as Failed};

const S: Micros = 1_000_000;

fn red(id: u64) -> RedJob {
    RedJob {
        id,
        name: "tests".into(),
        ending: Ending::Failed,
        blinds: None,
        url: String::new(),
        step: Some("Tests".into()),
        error: Ok(FirstError::Cause("error: it broke".into())),
        script: None,
        seen_before: Ok(seen(&[])),
        failed: Vec::new(),
        flaky: Vec::new(),
        red_at: Vec::new(),
        said: nextest_log::Panics::default(),
        tests_cut: None,
        nothing_found: false,
        round: None,
        programs: Ok(Vec::new()),
        ended: None,
        fault: Ok(Fault::Real),
    }
}

/// What the reader says of a failure that these earlier runs had too.
fn seen(runs: &[u64]) -> String {
    let same = Failed {
        error: "x".into(),
        ..Failed::default()
    };
    let before = |run: &u64| seen::Before {
        run: *run,
        job: "tests",
        failure: Some(&same),
    };
    seen::text(&same, &runs.iter().map(before).collect::<Vec<_>>())
}

/// The section with its times in UTC.
fn section(report: &Report) -> Html {
    super::section(report, Clock::UTC)
}

/// The log of a run of tests that ends in the middle, with what its reader says.
fn cut() -> Option<String> {
    logfind::read_so_far("    Starting 2 tests across 1 binary\n        PASS [   0.100s] (1/2) shop::it a").broken
}

/// The same job with these failed tests, each at a time of its own.
fn with_tests(names: &[String]) -> RedJob {
    let at = |i: usize| (i as Micros * 10 * S, i as Micros * 10 * S + S);
    let red_at = |(i, t): (usize, &String)| RedTest {
        test: t.clone(),
        ran: at(i),
    };
    let said = |t: &String| (t.clone(), vec![format!("src/a.rs:1:1 of {t}")]);
    RedJob {
        failed: names.to_vec(),
        red_at: names.iter().enumerate().map(red_at).collect(),
        said: nextest_log::Panics(names.iter().map(said).collect()),
        ..red(1)
    }
}

fn names(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("shop::it cart::test_{i:04}")).collect()
}

fn run(red: Vec<RedJob>) -> RedRun {
    RedRun {
        kept: Ok(vec!["run-test-results".into()]),
        jobs: red.len(),
        cancelled: 0,
        going: 0,
        callers: Vec::new(),
        red,
    }
}

/// The failures of one job, in a report of that job alone.
fn failures(j: RedJob, machines: &Result<Vec<Vec<AtRed>>, String>) -> Report {
    let ending = match &j.ending {
        Ending::Failed => Outcome::Failed,
        Ending::NotMeasured => Outcome::NotMeasured,
        Ending::NotKnown(_) => Outcome::NotKnown("the server calls it \"odd\"".into()),
    };
    let mut report = report(vec![one_job("tests", ending)]);
    report.failures = of(&run(vec![j]), machines, |_| Some(JobAt(0)), &Secrets::default());
    report
}

fn not_asked() -> Result<Vec<Vec<AtRed>>, String> {
    Err("the records were not read".into())
}

#[test]
fn a_red_job_that_the_report_does_not_have_is_not_left_out() {
    let red = run(vec![red(1), red(2)]);
    let found = of(&red, &not_asked(), |id| (id == 1).then_some(JobAt(0)), &Secrets::default());
    let why = found.unwrap_err();
    assert_eq!(why.as_str(), "the job tests failed and is not in the list of the run's jobs");
    let mut report = report(vec![one_job("tests", Outcome::Failed)]);
    report.failures = Err(why);
    assert!(read(&section(&report)).starts_with("Why jobs of this run failed is not known: the job tests"));
}

/// Without its log nothing of a job's tests is known: "0 failed" would be a lie.
#[test]
fn a_job_without_a_log_has_no_number_of_failed_tests() {
    let gone = "the server has no log of it";
    let j = RedJob {
        error: Err(gone.into()),
        tests_cut: Some(gone.into()),
        fault: Err(gone.into()),
        programs: Err("it sent no record".into()),
        ..red(1)
    };
    let report = failures(j, &not_asked());
    let f = &report.failures.as_ref().unwrap()[0];
    let why = Shown::from(gone);
    assert_eq!((&f.tests, &f.error), (&Err(why.clone()), &Err(why.clone())));
    assert_eq!((&f.round, &f.machines), (&Err(why.clone()), &Err(why.clone())));
    assert_eq!((&f.machine_fault, f.todo), (&Err(why), ToDo::NotKnown));
    let text = read(&section(&report));
    assert!(text.contains(&format!("Which tests failed is not known: {gone}")), "{text}");
    assert!(text.contains("What its programs did is not known: it sent no record"), "{text}");
    assert!(!text.contains("0 tests"), "{text}");
}

/// "test run failed" says nothing beside the tests, and a test that passed at its second try is not to be run once more.
#[test]
fn the_words_fit_the_tests_that_failed() {
    let of = |failed: usize, flaky: usize| {
        let j = RedJob {
            flaky: names(flaky),
            error: Ok(FirstError::Failed("error: test run failed".into())),
            seen_before: Ok(seen(&[5])),
            ..with_tests(&names(failed))
        };
        read(&section(&failures(j, &not_asked())))
    };
    let (none, one, two, flaky) = (of(0, 0), of(1, 0), of(2, 0), of(0, 1));
    assert!(none.contains("This line says only that something failed."), "{none}");
    for text in [&one, &two, &flaky] {
        assert!(!text.contains("test run failed"), "{text}");
        assert!(text.contains("\nSeen before, in the one earlier failure"), "{text}");
        assert!(!text.contains("Whether it was seen before"), "{text}");
    }
    assert!(one.contains("Run this one test"), "{one}");
    assert!(two.contains("Run these tests"), "{two}");
    assert!(flaky.contains("A test here does not always pass."), "{flaky}");
}

#[test]
fn the_next_step_follows_the_surest_sign() {
    let ended = |work: &str, judged| Some(BadEnd { work: work.into(), judged });
    let with = |change: &dyn Fn(&mut RedJob)| {
        let mut j = red(1);
        change(&mut j);
        j
    };
    let test = || vec!["shop::it a".to_string()];
    let rustc = "error[E0433]: no such type";
    let table = [
        (with(&|_| ()), ToDo::NotKnown),
        (with(&|j| j.failed = test()), ToDo::Test),
        (with(&|j| j.flaky = test()), ToDo::Test),
        (with(&|j| j.error = Ok(FirstError::Cause(rustc.into()))), ToDo::Build),
        (with(&|j| j.ended = ended("compile", false)), ToDo::Build),
        (with(&|j| j.ended = ended("check", false)), ToDo::Lint),
        (with(&|j| j.ended = ended("test", false)), ToDo::NotKnown),
        (with(&|j| (j.ended, j.failed) = (ended("test", true), test())), ToDo::Hung),
        (
            with(&|j| (j.fault, j.failed) = (Ok(Fault::Infra(CHECKOUT_LOST_WHAT)), test())),
            ToDo::Network,
        ),
        (
            with(&|j| (j.fault, j.failed) = (Ok(Fault::Infra(DISK_ACCESS_WHAT)), test())),
            ToDo::Machine,
        ),
        (with(&|j| j.fault = Ok(Fault::RunnerLost("box".into()))), ToDo::Machine),
        (with(&|j| j.fault = Ok(Fault::RunnerNotKnown("no answer".into()))), ToDo::NotKnown),
        (
            with(&|j| (j.ending, j.ended) = (Ending::NotMeasured, ended("check", false))),
            ToDo::NotKnown,
        ),
    ];
    for (j, expected) in table {
        assert_eq!(todo(&j), expected, "{j:?}");
    }
}

/// 1830's lines are longer than any other text, and their end is what counts. After the first times nobody works the machines out, and the
/// page says that.
#[test]
fn the_machines_stand_there_whole_and_what_is_left_out_is_counted() {
    let long = format!("linux (this job): {}; full (processors) at 6 of 22 readings", "x".repeat(300));
    let at = |i: Micros, machines| AtRed {
        ran: (i * S, (i + 1) * S),
        tests: vec![format!("shop::it t{i}")],
        machines,
    };
    let shown = |sentence: Option<&str>| -> Option<Machines> {
        Some(crate::runs::machines::sample(&[&long], &["docs: it sent no record"], sentence))
    };
    let all = vec![
        at(1, shown(Some("This machine was full at some of its readings."))),
        at(3, shown(None)),
        at(5, shown(None)),
        at(7, None),
        at(9, None),
    ];
    let report = failures(with_tests(&names(5)), &Ok(vec![all]));
    let moments = report.failures.as_ref().unwrap()[0].machines.as_ref().unwrap();
    assert_eq!(moments.len(), 5);
    assert_eq!(moments[0].machines[0].as_str(), long);
    let later = moments[4].sentence.as_ref().unwrap();
    assert!(
        moments[4].machines.is_empty() && later.as_str().starts_with("Nobody worked out"),
        "{later}"
    );
    let text = read(&section(&report));
    let want = format!(
        "How the machines were while its tests failed\nFrom 00:00:01 to 00:00:02 UTC, while 1 test ran that failed\n\
         This machine was full at some of its readings.\n{long}\nnot known of the job docs: it sent no record\nFrom 00:00:03"
    );
    assert!(text.contains(&want), "{text}");
    let more = "Tests failed at 2 more times; the machines are not shown for them.";
    assert!(text.contains(more), "{text}");
}

#[test]
fn how_the_machines_were_is_unknown_only_when_a_test_failed() {
    let machines = |j| failures(j, &not_asked()).failures.unwrap().remove(0).machines;
    assert_eq!(machines(red(1)), Ok(Vec::new()));
    assert_eq!(machines(with_tests(&names(1))), Err("the records were not read".into()));
    let no_time = RedJob {
        red_at: Vec::new(),
        ..with_tests(&names(1))
    };
    assert_eq!(machines(no_time), Err("its log does not say when its tests ran".into()));
}

#[test]
fn a_round_without_a_known_number_of_rounds_is_said_so() {
    let round = |round| {
        let j = RedJob {
            round,
            ..with_tests(&names(1))
        };
        read(&section(&failures(j, &not_asked())))
    };
    assert!(round(Some((3, Some(20)))).contains("The first one failed in round 3 of 20."));
    let open = "In which round the first one failed is not known: it was round 3, and its log does not say of how many";
    assert!(round(Some((3, None))).contains(open));
    assert!(!round(None).contains("round"));
}

/// The first 20 failed tests in full, then names only, then a number.
#[test]
fn the_first_tests_are_whole_then_come_names_and_then_a_number() {
    let text = read(&section(&failures(with_tests(&names(5840)), &not_asked())));
    let whole = text.matches("src/a.rs:1:1 of shop::it").count();
    let named = text.lines().filter(|l| l.starts_with("shop::it cart::test_")).count();
    assert_eq!((whole, named), (20, 220));
    assert!(text.contains("5,840 tests failed."), "{text}");
    assert!(text.contains("5,620 tests are only in the log."), "{text}");
    let one = read(&section(&failures(with_tests(&names(1)), &not_asked())));
    let want = "1 test failed.\nshop::it cart::test_0001\nsrc/a.rs:1:1";
    assert!(one.contains(want) && !one.contains("more"), "{one}");
}

/// A run can have any number of failures. Each red job stays, with its error and its log, and the box stays small.
#[test]
fn no_red_job_is_left_out_and_the_box_stays_small() {
    for (jobs, shorter) in [(3, false), (30, true), (100, true)] {
        let mut wordy = with_tests(&names(300));
        wordy.error = Ok(FirstError::Cause(format!("error: {}", "é".repeat(3900))));
        for said in wordy.said.0.values_mut() {
            *said = vec!["y".repeat(if shorter { 3900 } else { 100 }); 4];
        }
        let all: Vec<RedJob> = (0..jobs).map(|id| RedJob { id, ..wordy.clone() }).collect();
        let mut report = report((0..jobs).map(|_| one_job("tests", Outcome::Failed)).collect());
        let at = |id| Some(JobAt(usize::try_from(id).unwrap()));
        report.failures = of(&run(all), &not_asked(), at, &Secrets::default());
        let html = section(&report);
        assert!(html.len() <= MOST, "{jobs} jobs: {} bytes", html.len());
        let text = drawn(&html);
        let count = |what: &str| text.matches(what).count() as u64;
        assert_eq!((count("Open the log"), count("300 tests failed.")), (jobs, jobs));
        assert_eq!(count("so many failures"), if shorter { jobs } else { 0 });
        assert!(count("error: é") >= jobs);
    }
}

#[test]
fn what_a_log_says_is_masked_and_never_a_tag() {
    let secrets = Secrets::of([("MY_PASSWORD", "correct horse")]);
    let j = RedJob {
        step: Some("<b>Tests</b>".into()),
        error: Ok(FirstError::Failed("error: correct horse <script>".into())),
        ..red(1)
    };
    let mut report = report(vec![one_job("tests", Outcome::Failed)]);
    report.failures = of(&run(vec![j]), &not_asked(), |_| Some(JobAt(0)), &secrets);
    let html = drawn(&section(&report));
    assert!(
        html.contains("error: *** &lt;script&gt;") && html.contains("&lt;b&gt;Tests"),
        "{html}"
    );
    assert!(html.contains("This line says only that something failed."), "{html}");
    assert!(!html.contains("horse") && !html.contains("<script"), "{html}");
}

#[test]
fn a_job_that_could_not_look_is_not_called_failed() {
    let not = |ending| read(&section(&failures(RedJob { ending, ..red(1) }, &not_asked())));
    assert!(not(Ending::NotMeasured).starts_with("tests could not check what it is for\n"));
    let odd = not(Ending::NotKnown("odd".into()));
    assert!(odd.starts_with("tests: how it ended is not known: the server calls it"), "{odd}");
    assert!(not(Ending::Failed).starts_with("tests failed\n"));
}

#[test]
fn the_job_that_decided_comes_first_and_the_others_by_their_end() {
    let ends = [
        ("late", Ok(Some(9))),
        ("unknown", Err("no".into())),
        ("early", Ok(Some(2))),
        ("decided", Ok(Some(5))),
    ];
    let jobs = ends.map(|(name, ended)| Job {
        ended,
        ..one_job(name, Outcome::Failed)
    });
    let mut report = report(jobs.into());
    let at = |id| Some(JobAt(usize::try_from(id).unwrap()));
    report.failures = of(&run((0..4).map(red).collect()), &not_asked(), at, &Secrets::default());
    let order = |report: &Report| {
        let text = read(&section(report));
        let mut found = headings(&text);
        found.sort_unstable();
        found.map(|(_, name)| name)
    };
    assert_eq!(order(&report), ["early", "decided", "late", "unknown"], "without the chain");
    report.chain = Ok(Chain {
        links: vec![Link {
            job: JobAt(3),
            cause: Cause::First,
        }],
        ran_on: 4,
    });
    assert_eq!(order(&report), ["decided", "early", "late", "unknown"]);
}

/// Where the heading of each job stands in `text`.
fn headings(text: &str) -> [(usize, &'static str); 4] {
    ["late", "unknown", "early", "decided"].map(|name| (text.find(&format!("{name} failed\n")).unwrap(), name))
}

/// Run 13712: nothing but tests that passed at their second try, and the page gave no reason at all.
#[test]
fn a_test_that_passed_at_its_second_try_says_what_it_said_at_the_first() {
    let j = with_tests(&names(1));
    let j = RedJob {
        flaky: j.failed.clone(),
        failed: Vec::new(),
        ..j
    };
    let said = j.said.0.values().next().unwrap()[0].clone();
    let text = read(&section(&failures(j, &not_asked())));
    assert!(text.contains("(passed at a second try; at the first it said this)"), "{text}");
    assert!(text.contains(&said), "{text}");
}

/// Runs 13705 and 13687: the log ends in the middle of a test, so there is no first error to read in it.
#[test]
fn a_cut_or_missing_log_sends_nobody_to_the_log() {
    let of = |j: RedJob| read(&section(&failures(j, &not_asked())));
    let cut = RedJob {
        error: Ok(first_error(None, None)),
        tests_cut: cut(),
        ..red(1)
    };
    let gone = RedJob {
        error: Err("the server has no log of it".into()),
        ..red(1)
    };
    for text in [of(cut.clone()), of(gone)] {
        assert!(
            text.contains("What to do: The log does not hold it. Look into what else the run kept: run-test-results."),
            "{text}"
        );
        assert!(!text.contains("read the first error"), "{text}");
    }
    assert!(of(red(1)).contains("Open the log and read the first error."));
    let could_not = RedJob {
        ending: Ending::NotMeasured,
        ..red(1)
    };
    assert!(of(could_not).contains("Make possible what it names above"));
    // What the run kept is not known, or is nothing.
    let mut report = report(vec![one_job("tests", Outcome::Failed)]);
    for (kept, words) in [
        (Err("no answer".into()), "What else the run kept is not known: no answer"),
        (Ok(Vec::new()), "The run kept no other file, so run the job again."),
        (Ok(names(7)), " and 2 more."),
    ] {
        let run = RedRun {
            kept,
            ..run(vec![cut.clone()])
        };
        report.failures = of_run(&run);
        let text = read(&section(&report));
        assert!(text.contains(words), "{text}");
    }
}

#[test]
fn a_log_that_is_not_whole_shows_how_far_it_goes() {
    let mut report = failures(red(1), &not_asked());
    let mut with = |cut: Option<&'static str>| {
        report.jobs[0].last_line = Ok(Some(LastLine {
            at: Ok(59 * S),
            text: "    running 1 test".into(),
            cut: cut.map(Into::into),
        }));
        read(&section(&report))
    };
    let text = with(Some("why"));
    assert!(
        text.contains("Its log is not whole. The last line in it, at 00:00:59 UTC:"),
        "{text}"
    );
    assert!(text.contains("running 1 test"), "{text}");
    assert!(!with(None).contains("running 1 test"));
}

fn of_run(run: &RedRun) -> Known<Vec<Failure>> {
    super::of(run, &not_asked(), |_| Some(JobAt(0)), &Secrets::default())
}

/// A job that only reports another's failure needs that one again, and a healthy machine needs nobody to look at it.
#[test]
fn a_fault_of_the_machines_has_the_step_of_that_fault() {
    let step = |fault| {
        let j = RedJob {
            fault: Ok(fault),
            ..red(1)
        };
        read(&section(&failures(j, &not_asked())))
    };
    let disk = step(Fault::Infra(DISK_ACCESS_WHAT));
    assert!(
        disk.contains("disk access (docs/dev-setup.md, Mac CI runner), then rerun that job alone"),
        "{disk}"
    );
    let follows = step(Fault::Infra(crate::ci_runs::infra::FOLLOW_ON_WHAT));
    assert!(
        follows.contains("failed jobs once (`./dev ci rule54` does this itself)."),
        "{follows}"
    );
}

/// Runs 13333 and 13367 failed on Windows, and the reader's machine was a Mac.
#[test]
fn the_next_step_names_the_system_the_job_ran_on() {
    let on = |label: &'static str| {
        let mut report = failures(with_tests(&names(1)), &not_asked());
        report.jobs[0].machine = Ok(Some(Machine {
            name: "box".into(),
            labels: vec![label.into()],
        }));
        read(&section(&report))
    };
    assert!(on("windows-latest").contains("on a Windows machine (./dev ci run-test --os windows does it on ours)"));
    assert!(on("ubuntu-latest").contains("on a Linux machine (./dev ci run-test --os linux does it on ours)"));
    assert!(on("macos-latest").contains("Run this one test on a Mac, fix"));
    assert!(on("odd").contains("on your own machine"));
}

/// A step that only runs an action is called by the action, as in the drawing.
#[test]
fn the_step_that_ended_a_job_has_the_name_that_the_drawing_gives_it() {
    let mut report = failures(red(1), &not_asked());
    let Ok(all) = &mut report.failures else { panic!("the job failed") };
    all[0].step = Ok("Run ./.gitea/actions/app-gates".into());
    let text = read(&section(&report));
    assert!(text.contains("The step that ended it: app-gates\n"), "{text}");
}
