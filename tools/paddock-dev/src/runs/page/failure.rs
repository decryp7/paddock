//! The failure box: for each red job what failed, what to do, and what is known of the cause.

use super::super::log::{BadEnd, Ending, RedJob, RedRun};
use super::super::machines::AtRed;
use super::super::report::{Error, FailedTest, Failure, Job, JobAt, MachineFault, Moment, Outcome, Report, Round, Tests, ToDo, look};
use super::{Clock, breakable, folded, known, list, not_known, paragraph, with, words};
use crate::ci_runs::dispatch::{self, RunnerClass};
use crate::ci_runs::infra::Fault;
use crate::ci_runs::step_log::{FirstError, is_rustc_error};
use crate::shown::{Known, Shown, count, log_text, safe, said};
use devkit_roadmap::{Attribute, Html};
use paddock_run::mask::Secrets;

/// The box takes at most this many bytes of the page while a smaller form of it is left ([`FORMS`]).
const MOST: usize = 160 << 10;
/// The words of so many failed tests of a job are kept and shown; of the others the name says enough.
const WHOLE: usize = 20;
/// So many times at which tests failed are shown with their machines.
const TIMES: usize = 3;
/// So many files that the run kept are named.
const KEPT: usize = 5;

/// Why each red job of `red` is red. `machines` is how the machines were, for each of these jobs in their order, and `at` finds a job in the
/// report. A red job that the report does not have makes the whole answer unknown: it must not be left out without a word.
pub fn of(
    red: &RedRun,
    machines: &Result<Vec<Vec<AtRed>>, String>,
    at: impl Fn(u64) -> Option<JobAt>,
    secrets: &Secrets,
) -> Known<Vec<Failure>> {
    let one = |(i, j): (usize, &RedJob)| {
        let job = at(j.id).ok_or_else(|| {
            let what = format!("the job {} failed and is not in the list of the run's jobs", j.name);
            safe(secrets, &what)
        })?;
        let machines = match machines {
            Ok(all) => all.get(i).map(Vec::as_slice).ok_or("nobody looked at them for this job"),
            Err(why) => Err(why.as_str()),
        };
        Ok(failure(j, job, machines, &red.kept, secrets))
    };
    red.red.iter().enumerate().map(one).collect()
}

fn failure(j: &RedJob, job: JobAt, machines: Result<&[AtRed], &str>, kept: &Result<Vec<String>, String>, secrets: &Secrets) -> Failure {
    let line = |text: &str| log_text(secrets, text);
    let error = match &j.error {
        Ok(FirstError::Cause(text)) => Ok(Error::Why(line(text))),
        Ok(FirstError::Failed(text)) => Ok(Error::Only(line(text))),
        Ok(FirstError::NotFound(why)) | Err(why) => Err(line(why)),
    };
    // Without the log its error is the reason why there is none.
    let read = j.error.as_ref().map(|_| ()).map_err(|why| line(why));
    let no_test = j.failed.is_empty() && j.flaky.is_empty();
    let round = match (j.round, &j.tests_cut) {
        (Some((nth, Some(of))), _) => Ok(Some(Round { nth, of })),
        (Some((nth, None)), _) => Err(line(&format!("it was round {nth}, and its log does not say of how many"))),
        (None, Some(why)) if no_test => Err(line(why)),
        (None, _) => Ok(None),
    };
    Failure {
        job,
        step: j
            .step
            .as_deref()
            .map(|s| safe(secrets, s))
            .ok_or("the server lists no failed step".into()),
        error,
        tests: read.clone().map(|()| tests(j, secrets)),
        round: read.clone().and(round),
        seen_before: j.seen_before.as_ref().map(|seen| line(seen)).map_err(|why| line(why)),
        programs: match &j.programs {
            Ok(lines) => Ok(lines.iter().map(|l| line(l)).collect()),
            Err(why) => Err(line(why)),
        },
        machines: read.and_then(|()| match machines {
            _ if no_test => Ok(Vec::new()),
            _ if j.red_at.is_empty() => Err("its log does not say when its tests ran".into()),
            Ok(at) => Ok(at.iter().map(|a| moment(a, secrets)).collect()),
            Err(why) => Err(line(why)),
        }),
        machine_fault: match &j.fault {
            Ok(Fault::Real) => Ok(None),
            Ok(fault @ (Fault::RunnerNotKnown(_) | Fault::LogNotRead)) => Err(line(&fault.to_string())),
            Ok(fault) => {
                let said = fault.to_string();
                Ok(fault.way_out().map(|next| MachineFault {
                    what: line(said.strip_prefix("infra: ").unwrap_or(&said)),
                    next: line(next),
                }))
            }
            Err(why) => Err(line(why)),
        },
        kept: match kept {
            _ if j.error.is_ok() && j.tests_cut.is_none() => Ok(Vec::new()),
            Ok(names) => Ok(names.iter().map(|n| safe(secrets, n)).collect()),
            Err(why) => Err(line(why)),
        },
        todo: todo(j),
    }
}

fn tests(j: &RedJob, secrets: &Secrets) -> Tests {
    let one = |(i, t): (usize, &String)| {
        let said = j.said_of(t).iter().map(|l| log_text(secrets, l));
        FailedTest {
            name: safe(secrets, t),
            said: if i < WHOLE {
                said.collect()
            } else {
                vec!["What it said is only in the log.".into()]
            },
        }
    };
    let mut all: Vec<FailedTest> = j.failed.iter().chain(&j.flaky).enumerate().map(one).collect();
    let flaky = all.split_off(j.failed.len());
    Tests {
        failed: all,
        flaky,
        more: j.tests_cut.as_deref().map(|why| log_text(secrets, why)),
    }
}

fn moment(at: &AtRed, secrets: &Secrets) -> Moment {
    let lines = |of: &[String]| of.iter().map(|l| log_text(secrets, l)).collect();
    let (machines, not_known, sentence) = match &at.machines {
        Some(m) => (
            lines(&m.lines),
            lines(&m.unread),
            m.sentence.as_deref().map(|s| log_text(secrets, s)),
        ),
        None => (
            Vec::new(),
            Vec::new(),
            Some("Nobody worked out how the machines were then: that is done only for the first times.".into()),
        ),
    };
    Moment {
        from: at.ran.0,
        to: at.ran.1,
        tests: at.tests.iter().map(|t| safe(secrets, t)).collect(),
        machines,
        not_known,
        sentence,
    }
}

/// What kind of failure it is. The surest sign comes first: a fault of the machines explains a failed test, not the other way round.
fn todo(j: &RedJob) -> ToDo {
    // Whether the machines were at fault, or what the log says, has a reason of its own in the box
    let (fault, error) = (j.fault.as_ref().ok(), j.error.as_ref().ok());
    let rustc = matches!(error, Some(FirstError::Cause(text)) if is_rustc_error(text));
    match (&j.ending, fault, &j.ended) {
        (Ending::NotMeasured | Ending::NotKnown(_), ..) => ToDo::NotKnown,
        (_, Some(fault), _) if fault.is_network() => ToDo::Network,
        (_, Some(fault), _) if fault.is_infra() => ToDo::Machine,
        (_, _, Some(BadEnd { judged: true, .. })) => ToDo::Hung,
        _ if !j.failed.is_empty() || !j.flaky.is_empty() => ToDo::Test,
        _ if rustc => ToDo::Build,
        (_, _, Some(BadEnd { work, .. })) if work == "compile" => ToDo::Build,
        (_, _, Some(BadEnd { work, .. })) if work == "check" => ToDo::Lint,
        _ => ToDo::NotKnown,
    }
}

/// The next step for each kind.
fn next(f: &Failure, job: &Job) -> Html {
    let (failed, flaky) = f.tests.as_ref().map_or((0, 0), |t| (t.failed.len(), t.flaky.len()));
    // Without its machine the page can't name another system; the job's own line says why.
    let labels = job.machine.as_ref().ok().and_then(Option::as_ref).map_or(&[][..], |m| &m.labels);
    let linux = |l: &Shown| ["ubuntu", "linux"].iter().any(|name| l.as_str().contains(name));
    // Where, and how to do it on one of ours. The Mac that takes jobs is somebody's own computer, so it is not named.
    let (on, ours) = match labels.iter().find_map(|l| dispatch::class_of(l.as_str())) {
        Some(RunnerClass::Windows) => ("on a Windows machine", " (./dev ci run-test --os windows does it on ours)"),
        Some(RunnerClass::Macos) => ("on a Mac", ""),
        None if labels.iter().any(linux) => ("on a Linux machine", " (./dev ci run-test --os linux does it on ours)"),
        None => ("on your own machine", ""),
    };
    let fault = f.machine_fault.as_ref().ok().and_then(Option::as_ref);
    // conformance: dropped-error — why the first error is not known stands in the box above this sentence
    let cut = f.tests.as_ref().map_or(true, |t| t.more.is_some()) && !matches!(f.error, Ok(Error::Why(_)));
    match (f.todo, fault) {
        (ToDo::Test, _) if failed == 0 && flaky > 0 => {
            words("A test here does not always pass. Find out why, remove that cause, then push once.")
        }
        (ToDo::Test, _) => {
            let which = if failed > 1 { "these tests" } else { "this one test" };
            words(format!("Run {which} {on}{ours}, fix what you find, then push once."))
        }
        (ToDo::Build, _) => words(format!("Build it {on}, fix the first error, then push once.")),
        (ToDo::Lint, _) => words(format!("Run the same check {on} and fix what it lists, then push once.")),
        (ToDo::Hung, _) => words("Nothing moved any more, or a limit was reached. Find out what it did last before you run it again."),
        (ToDo::Network | ToDo::Machine, Some(fault)) => {
            [words("Your change is not the cause. Next step: "), said(&fault.next), words(".")].into()
        }
        (ToDo::Network | ToDo::Machine, None) => words("Your change is not the cause. Look at the machine, then run the job again."),
        (ToDo::NotKnown, _) if job.outcome == Outcome::NotMeasured => words("Make possible what it names above, then run it again."),
        (ToDo::NotKnown, _) if cut => [words("The log does not hold it. "), kept(&f.kept)].into(),
        (ToDo::NotKnown, _) => words("Open the log and read the first error."),
    }
}

/// Where else to look when the log does not say it.
fn kept(files: &Known<Vec<Shown>>) -> Html {
    match files {
        Ok(files) if files.is_empty() => words("The run kept no other file, so run the job again."),
        Ok(files) => {
            let mut out: Html = words("Look into what else the run kept: ");
            for (i, name) in files.iter().take(KEPT).enumerate() {
                out.push(words(if i > 0 { ", " } else { "" }));
                out.push(said(name));
            }
            if files.len() > KEPT {
                out.push(words(format!(" and {} more", files.len() - KEPT)));
            }
            out.push(words(
                ". They stand below the jobs on the run's own page. If they don't say it either, run the job again.",
            ));
            out
        }
        Err(why) => [words("Run the job again. What else the run kept is "), not_known(why)].into(),
    }
}

/// How much of each red job is shown.
#[derive(Debug, Clone, Copy)]
struct Form {
    /// So many tests with what they said.
    whole: usize,
    /// So many more by their names.
    names: usize,
    /// The machines, the programs and the earlier runs too.
    rest: bool,
}

/// From the largest to the smallest. The first one that is small enough is taken. The last one is taken in any case: it has each red job with
/// its step, its error and its log, so none is ever left out.
const FORMS: [Form; 4] = [
    Form {
        whole: WHOLE,
        names: 200,
        rest: true,
    },
    Form {
        whole: 5,
        names: 50,
        rest: true,
    },
    Form {
        whole: 1,
        names: 10,
        rest: false,
    },
    Form {
        whole: 0,
        names: 0,
        rest: false,
    },
];

/// The box of every red job; nothing when no job is red.
pub fn section(report: &Report, clock: Clock) -> Html {
    let failures = match &report.failures {
        Ok(failures) => failures,
        Err(why) => {
            let text = [words("Why jobs of this run failed is "), not_known(why)];
            return with("section", look::BOX_NOT_KNOWN, paragraph(text));
        }
    };
    let ordered = in_order(report, failures);
    let drawn = |form: Form| -> Html { ordered.iter().map(|f| job_box(report, clock, f, form)).collect() };
    let [first @ .., last] = FORMS;
    let fits = first.into_iter().map(drawn).find(|html| html.len() <= MOST);
    fits.unwrap_or_else(|| drawn(last))
}

/// The job that decided the run comes first, as the head of the page names it, and the others behind it by their end. Those without a known
/// end stand last.
fn in_order<'a>(report: &Report, failures: &'a [Failure]) -> Vec<&'a Failure> {
    // Without the chain nobody knows which one decided; its own section says why.
    let decided = report.chain.as_ref().ok().and_then(|c| c.links.last()).map(|l| l.job);
    let end = |f: &Failure| {
        let ended = report.jobs.get(f.job.0).and_then(|j| j.ended.as_ref().ok().copied().flatten());
        (decided != Some(f.job), ended.is_none(), ended)
    };
    let mut all: Vec<&Failure> = failures.iter().collect();
    all.sort_by_key(|f| end(f));
    all
}

fn job_box(report: &Report, clock: Clock, f: &Failure, form: Form) -> Html {
    let Some(job) = report.jobs.get(f.job.0) else {
        // The types can't rule it out. The box stays, so that no failure is lost.
        return with(
            "section",
            look::BOX_NOT_KNOWN,
            paragraph(words("A job failed that this page does not have.")),
        );
    };
    let short = !form.rest;
    let frame = if matches!(job.outcome, Outcome::NotKnown(_)) {
        look::BOX_NOT_KNOWN
    } else {
        look::BOX_FAILED
    };
    let mut out = with("div", look::BOX_HEAD, Html::element("h2", &[], heading(job)));
    out.push(paragraph([words("The step that ended it: "), known(&f.step, super::time::step)]));
    out.push(error(f, short));
    out.push(cut_off(job, clock));
    if let Ok(Some(fault)) = &f.machine_fault {
        out.push(paragraph([words("The machines were at fault: "), said(&fault.what)]));
    }
    out.push(with("p", look::TO_DO, [Html::fixed("<b>What to do:</b> "), next(f, job)]));
    out.push(tests_of(f, form));
    if form.rest {
        out.push(machines_of(&f.machines, clock));
        // The sentence begins with these words itself, in either case.
        out.push(paragraph(match &f.seen_before {
            Ok(sentence) => said(sentence),
            Err(why) => [words("Whether it was seen before is "), not_known(why)].into(),
        }));
        if let Err(why) = &f.machine_fault {
            out.push(paragraph([words("Whether the machines were at fault is "), not_known(why)]));
        }
        out.push(programs(&f.programs));
    } else {
        out.push(paragraph(words(
            "This run has so many failures that the page shows them shorter. The log has all of it.",
        )));
    }
    let log = Html::link(job.url.as_str(), words("Open the log"));
    out.push(with("p", look::ACTIONS, log));
    let label = format!("Why {} is red", job.name);
    let attributes = [(Attribute::Class, frame), (Attribute::AriaLabel, label.as_str())];
    [Html::element("section", &attributes, out), Html::fixed("\n")].into()
}

/// How far the log goes, when it is not whole. Why it is not stands with the tests.
fn cut_off(job: &Job, clock: Clock) -> Html {
    // Without the log its error stands above
    let Some(last) = job.last_line.as_ref().ok().and_then(Option::as_ref).filter(|l| l.cut.is_some()) else {
        return Html::new();
    };
    let line = Html::element("code", &[(Attribute::TabIndex, "0")], words(last.text.to_string()));
    paragraph([
        words("Its log is not whole. The last line in it, at "),
        known(&last.at, |at| [clock.seconds(*at), words(" "), clock.name()].into()),
        words(": "),
        line,
    ])
}

fn heading(job: &Job) -> Html {
    let name = said(&super::head::name_of(job));
    match &job.outcome {
        Outcome::NotMeasured => [name, words(" could not check what it is for")].into(),
        Outcome::NotKnown(why) => [name, words(": how it ended is "), not_known(why)].into(),
        Outcome::Failed | Outcome::Passed | Outcome::DidNotRun(_) | Outcome::Cancelled | Outcome::Open => [name, words(" failed")].into(),
    }
}

fn error(f: &Failure, short: bool) -> Html {
    // In the short form a line of a log is cut: 100 red jobs still fit.
    let line = |text: &Shown| -> Html {
        let cut: String = text.as_str().chars().take(300).collect();
        let whole = !short || cut.len() == text.as_str().len();
        let text = if whole { text.to_string() } else { cut + "…" };
        Html::element("code", &[(Attribute::TabIndex, "0")], words(text))
    };
    let named = f.tests.as_ref().is_ok_and(|t| !t.failed.is_empty() || !t.flaky.is_empty());
    match &f.error {
        // The tests below say why.
        Ok(Error::Only(_)) if named => Html::new(),
        Ok(Error::Why(text)) => paragraph(line(text)),
        Ok(Error::Only(text)) => paragraph([line(text), words(" This line says only that something failed.")]),
        Err(why) => paragraph([words("Its first error is "), Html::fixed(super::NOT_KNOWN), words(": "), line(why)]),
    }
}

fn tests_of(f: &Failure, form: Form) -> Html {
    let tests = match &f.tests {
        Ok(tests) => tests,
        Err(why) => return paragraph([words("Which tests failed is "), not_known(why)]),
    };
    let mut out = Html::new();
    let all = tests.failed.len() + tests.flaky.len();
    if all > 0 {
        let mut sum = Vec::new();
        if !tests.failed.is_empty() {
            sum.push(format!("{} failed", count(tests.failed.len(), "test", "tests")));
        }
        if !tests.flaky.is_empty() {
            sum.push(format!("{} passed only at a second try", count(tests.flaky.len(), "test", "tests")));
        }
        out.push(paragraph(words(sum.join(", ") + ".")));
    }
    match &f.round {
        Ok(Some(r)) => out.push(paragraph(words(format!("The first one failed in round {} of {}.", r.nth, r.of)))),
        Err(why) if all > 0 => out.push(paragraph([words("In which round the first one failed is "), not_known(why)])),
        Ok(None) | Err(_) => {}
    }
    if let Some(why) = &tests.more {
        out.push(paragraph([words("More may have failed: "), said(why)]));
    }
    let failed = tests.failed.iter().map(|t| (&t.name, t.said.as_slice(), ""));
    let flaky = tests.flaky.iter();
    let flaky = flaky.map(|t| (&t.name, t.said.as_slice(), " (passed at a second try; at the first it said this)"));
    let mut each = failed.chain(flaky);
    let whole = |(name, lines, how): (&Shown, &[Shown], &'static str)| -> Html {
        let lines = lines
            .iter()
            .map(|l| [words(l.as_str()), Html::fixed("\n")].into())
            .collect::<Html>();
        let head = [Html::element("b", &[], breakable(name)), words(how)];
        match lines.is_empty() {
            true => head.into(),
            false => [head.into(), Html::element("pre", &[(Attribute::TabIndex, "0")], lines)].into(),
        }
    };
    let first: Vec<Html> = each.by_ref().take(form.whole).map(whole).collect();
    let names: Vec<Html> = each
        .by_ref()
        .take(form.names)
        .map(|(name, _, how)| [breakable(name), words(how)].into())
        .collect();
    let left = all - first.len() - names.len();
    let mut first = first.into_iter();
    // The first one is open to see; the others are one tap away.
    out.push(first.next().map(|t| list([t])).unwrap_or_default());
    let others = first.len() + names.len();
    if others > 0 {
        out.push(folded(count(others, "more test", "more tests"), list(first.chain(names))));
    }
    if left > 0 {
        out.push(paragraph(words(format!(
            "{} only in the log.",
            count(left, "test is", "tests are")
        ))));
    }
    out
}

fn machines_of(at: &Known<Vec<Moment>>, clock: Clock) -> Html {
    let at = match at {
        Ok(at) => at,
        Err(why) => return paragraph([words("How the machines were while its tests failed is "), not_known(why)]),
    };
    let mut out = Html::new();
    for m in at.iter().take(TIMES) {
        let from = [words("From "), clock.seconds(m.from), words(" to "), clock.seconds(m.to)];
        let what = format!(", while {} ran that failed", count(m.tests.len(), "test", "tests"));
        out.push(Html::element("h3", &[], [from.into(), words(" "), clock.name(), words(what)]));
        // What the numbers say stands first; without it, nobody can say it.
        out.push(m.sentence.as_ref().map(|s| paragraph(said(s))).unwrap_or_default());
        let unread = m.not_known.iter().map(|j| [words("not known of the job "), said(j)].into());
        let lines: Vec<Html> = m.machines.iter().map(said).chain(unread).collect();
        out.push(if lines.is_empty() { Html::new() } else { list(lines) });
    }
    if at.len() > TIMES {
        let more = count(at.len() - TIMES, "more time", "more times");
        out.push(paragraph(words(format!(
            "Tests failed at {more}; the machines are not shown for them."
        ))));
    }
    if at.is_empty() {
        out
    } else {
        folded("How the machines were while its tests failed", out)
    }
}

fn programs(of: &Known<Vec<Shown>>) -> Html {
    match of {
        Ok(lines) if lines.is_empty() => Html::new(),
        Ok(lines) => folded("Its programs that did not end well", list(lines.iter().map(said))),
        Err(why) => paragraph([words("What its programs did is "), not_known(why)]),
    }
}

#[cfg(test)]
#[path = "failure_tests.rs"]
mod tests;
