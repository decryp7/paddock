//! The head of the page: how the run ended, in a sentence, and its numbers.

use super::super::model::Micros;
use super::super::report::{Asked, Before, Here, Job, LandingEnd, NotMeasured, Outcome, Report, RunOutcome, look};
use super::timeline::{begin, used_again};
use super::{Clock, icon, known, not_known, paragraph, with, words};
use crate::ci_runs::role::Role;
use crate::shown::{Known, Shown, count, length, number, safe, said};
use devkit_roadmap::Html;
use paddock_run::mask::Secrets;
use std::collections::BTreeMap;

/// A job's name as people know it. That of a job which never became its variants still has the workflow's own words for them in it.
pub fn name_of(job: &Job) -> Shown {
    match job.name.as_str().split_once("${{") {
        Some((name, _)) if !name.trim_matches(['(', ' ']).is_empty() => {
            let name = name.trim_end_matches(['(', ' ']);
            // It was masked when it was read
            safe(&Secrets::default(), &format!("{name} (all its variants)"))
        }
        _ => job.name.clone(),
    }
}

/// What the run is, how it ended and why, in one or two sentences. The summary of its job and the page say the same.
pub fn sentence(report: &Report) -> Shown {
    let outcome = report.outcome();
    let to_the_end = || -> Known<Micros> { Ok(report.ended()? - report.run.created.clone()?) };
    let took = match &outcome {
        // In a failed run the chain ends at the first failure, and so does its time.
        RunOutcome::Other(Outcome::Failed) => report.time.as_ref().map(|t| t.length).map_err(Clone::clone),
        _ => to_the_end(),
    };
    let after = |verb: &str, how: &str| match &took {
        Ok(took) => format!("{verb} {how} {}", length(*took)),
        // The first number below the sentence, or the section of the time, holds the reason
        Err(_) => format!("{verb}, and how long it took is not known"),
    };
    let ended = match landed(report) {
        Some(took) if used_again(report).is_some() => format!("Landed in {} with a run that was green already", length(took)),
        Some(took) => format!("Landed in {}", length(took)),
        None => after("Finished", "in"),
    };
    let ended_so = match &outcome {
        // "All" would hide the tests that never can check what they are for; "Not measured" names them.
        RunOutcome::Passed
            if report
                .not_measured
                .as_ref()
                .is_ok_and(|n| n.blind.iter().any(|b| !b.tests.is_empty())) =>
        {
            format!("{ended}. Passed.")
        }
        RunOutcome::Passed => format!("{ended}, all passed."),
        RunOutcome::PassedBut { .. } => format!("{ended}. {}.", outcome.words()),
        RunOutcome::Other(Outcome::Failed) => after("Failed", "after") + ".",
        RunOutcome::Other(Outcome::Cancelled) => after("Cancelled", "after") + ".",
        RunOutcome::Other(Outcome::Open) => {
            let real = || report.jobs.iter().filter(|j| !j.calls);
            let done = real().filter(|j| j.outcome != Outcome::Open).count();
            let so_far = match &report.run.created {
                Ok(created) => format!("Running for {}", length(report.run.as_of - created)),
                // The number below the sentence has the reason
                Err(_) => "Running".into(),
            };
            format!("{so_far}, {} of {} done.", number(done), count(real().count(), "job", "jobs"))
        }
        RunOutcome::Other(Outcome::DidNotRun(_)) => "Nothing ran.".into(),
        RunOutcome::Other(Outcome::NotMeasured) => format!("{ended}. A job could not check what it is for."),
        RunOutcome::Other(Outcome::NotKnown(_) | Outcome::Passed) => format!("{ended}. How it ended is not known."),
    };
    let whole = [Some(ended_so), who(report, &outcome)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    // Every text in it was masked when it was read.
    safe(&Secrets::default(), &whole)
}

/// Which job decided it.
fn who(report: &Report, outcome: &RunOutcome) -> Option<String> {
    let failed = |j: &&Job| j.outcome == Outcome::Failed && j.optional != Ok(true);
    // The section of the chain says why nobody knows it
    let links = report.chain.as_ref().ok().map(|c| c.links.as_slice()).unwrap_or_default();
    let last = links.last().and_then(|l| report.jobs.get(l.job.0)).map(name_of);
    match outcome {
        RunOutcome::Passed | RunOutcome::PassedBut { .. } => last.map(|name| format!("{name} decided the end.")),
        RunOutcome::Other(Outcome::Failed) => {
            let red: Vec<&Job> = report.jobs.iter().filter(failed).collect();
            match (red.as_slice(), last) {
                ([one], _) => Some(format!("{} failed.", name_of(one))),
                (all, Some(first)) => Some(format!("{first} failed first, {} in all.", count(all.len(), "job", "jobs"))),
                (all, None) => Some(format!("{} failed.", count(all.len(), "job", "jobs"))),
            }
        }
        RunOutcome::Other(_) => None,
    }
}

/// How long it took from the first step on this machine, or from the run's beginning, until main moved. When the landing took a run that was
/// over, the time before its own first step is nobody's work.
fn landed(report: &Report) -> Option<Micros> {
    match &report.here {
        Here::Landing {
            end: LandingEnd::Landed(at),
            ..
        } => Some(at - used_again(report).or_else(|| begin(report))?),
        _ => None,
    }
}

/// What is known of the time before about the tests that make a passed run no good one.
fn news(report: &Report) -> Html {
    let mut runs: BTreeMap<(u64, &str), usize> = BTreeMap::new();
    let mut unknown: BTreeMap<&str, (usize, &Shown)> = BTreeMap::new();
    // A section that is not there has its reason in the sentence
    for test in report.not_measured.iter().flat_map(NotMeasured::news) {
        let there = match &test.before {
            // Of one or of several: the words fit both
            Ok(Before::Also(run) | Before::NotNamed(run)) => (*run, "could, or did not run there"),
            Ok(Before::Better((run, _))) => (*run, "could look in more places, or could not in fewer"),
            Ok(Before::OtherReason((run, _))) => (*run, "could not for another reason"),
            Err(why) => {
                unknown.entry(why.as_str()).or_insert((0, why)).0 += 1;
                continue;
            }
        };
        *runs.entry(there).or_default() += 1;
    }
    let could = |((run, what), n): ((u64, &str), usize)| {
        let of = count(n, "of these tests", "of these tests");
        paragraph(words(format!("In run {run}, {of} {what}.")))
    };
    let not = |(n, why): (usize, &Shown)| {
        let what = format!("Whether {} could before is ", count(n, "of these tests", "of these tests"));
        paragraph([words(what), not_known(why)])
    };
    runs.into_iter().map(could).chain(unknown.into_values().map(not)).collect()
}

/// The colour and the sentence, and how many answers of the page are `missing`.
pub fn section(report: &Report, missing: usize) -> Html {
    let outcome = report.outcome();
    let mut out = Html::element("h1", &[], said(&sentence(report)));
    match &outcome {
        RunOutcome::Other(Outcome::NotKnown(why)) => out.push(paragraph([words("How it ended is "), not_known(why)])),
        RunOutcome::PassedBut { maybe_more, .. } => {
            out.push(news(report));
            if let Some(why) = maybe_more {
                out.push(paragraph([words("There may be more of these tests: "), said(why)]));
            }
        }
        _ => {}
    }
    match report.run.asked {
        Asked::Whole => {}
        Asked::FailedOf(run) => out.push(paragraph(words(format!("It ran only what had failed in run {run}.")))),
        Asked::Part => out.push(paragraph(words("It was started for a part of the work only."))),
    }
    match &report.here {
        Here::Landing { end, .. } => match end {
            LandingEnd::Landed(_) => {}
            LandingEnd::DidNotLand(how) => out.push(paragraph([words("It did not land: "), said(how)])),
            LandingEnd::WentOn(run) => out.push(paragraph(words(format!("The landing went on with run {run}. That one counts.")))),
            LandingEnd::Goes => out.push(paragraph(words("Its landing still goes on."))),
            LandingEnd::NotKnown(why) => out.push(paragraph([words("Whether it landed is "), not_known(why)])),
        },
        Here::NotKnown(why) => out.push(paragraph([
            words("Whether a landing on this machine waited for it is "),
            not_known(why),
        ])),
        Here::NotAsked | Here::NoLanding => {}
    }
    if missing > 0 {
        let are = if missing == 1 { "is" } else { "are" };
        out.push(paragraph(words(format!(
            "{} of the answers about the ending, the time and the failures {are} not known. The reason stands at each.",
            number(missing)
        ))));
    }
    let big = with("span", &format!("big {}", outcome.look()), icon(outcome.look()));
    [with("div", "ans", [big, Html::element("div", &[], out)]), Html::fixed("\n")].into()
}

/// The numbers below the sentence. Another one is another entry here.
pub fn tiles(report: &Report, clock: Clock) -> Html {
    let real: Vec<&Job> = report.jobs.iter().filter(|j| !j.calls).collect();
    let open = report.is_open();
    let ended = || if open { Ok(report.run.as_of) } else { report.ended() };
    let span = report.run.created.clone().and_then(|from| Ok((from, ended()?)));
    let long = known(&span, |(from, to)| words(length(to - from)));
    let when = match &span {
        Ok((from, _)) if open => [words("so far, since "), clock.minutes(*from), words(format!(" {}", clock.name()))].into(),
        Ok((from, to)) => [
            words("the CI run, from "),
            clock.minutes(*from),
            words(" to "),
            clock.minutes(*to),
            words(format!(" {}", clock.name())),
        ]
        .into(),
        // The number above it says why
        Err(_) => words("the CI run, from its beginning to its end"),
    };
    let jobs = words(number(real.len()));
    let mut tiles = vec![(long, when), (jobs, words(format!("jobs: {}", tally(real))))];
    tiles.extend(super::load::reused(report));
    let one = |(value, label): (Html, Html)| -> Html {
        let pair: Html = [Html::element("dt", &[], label), Html::element("dd", &[], value)].into();
        Html::element("div", &[], pair)
    };
    [with("dl", "nums", tiles.into_iter().map(one).collect::<Html>()), Html::fixed("\n")].into()
}

/// How they ended, each ending with its number: `17 passed, 1 failed`.
pub fn tally<'r>(jobs: impl IntoIterator<Item = &'r Job>) -> String {
    let mut sums: Vec<(&'static str, usize)> = Vec::new();
    for job in jobs {
        let word = job.outcome.word();
        match sums.iter_mut().find(|(w, _)| *w == word) {
            Some((_, n)) => *n += 1,
            None => sums.push((word, 1)),
        }
    }
    let said: Vec<String> = sums.iter().map(|(w, n)| format!("{} {}", number(*n), w.to_lowercase())).collect();
    said.join(", ")
}

/// Which run it is, in the line at the top.
pub fn top(report: &Report, clock: Clock) -> Html {
    let run = &report.run;
    let title = known(&run.title, |t| Html::element("b", &[], said(t)));
    let branch = known(&run.git_ref, said);
    let day = known(&run.created, |at| words(clock.day(*at)));
    let mut line: Html = [title, words(" · "), branch, words(" · "), day, words(" · ")].into();
    line.push(Html::link(run.url.as_str(), words(format!("CI run {}", run.id))));
    line.push(words(" · "));
    line.push(words(match run.role {
        Role::Landing => "run for a landing, ",
        Role::Trial => "trial before a landing, ",
        Role::Rule54 => "run for the installers, ",
        Role::Main => "run on main, ",
        Role::Scheduled => "run by the clock, ",
        Role::Other => "",
    }));
    line.push(said(&run.workflow));
    if run.attempt > 1 {
        line.push(words(format!(" · try {}", run.attempt)));
    }
    with("p", look::QUIET, line)
}

/// What the page is made from, and what is not in it.
pub fn foot(report: &Report, clock: Clock) -> Html {
    let mut out = paragraph([
        words(
            "The numbered jobs are worked out from the times: each is joined to the one that kept it from beginning earlier. Read from the server at ",
        ),
        clock.seconds(report.run.as_of),
        words(format!(" {}.", clock.name())),
    ]);
    match &report.here {
        Here::NotAsked => out.push(paragraph(words(format!(
            "What a landing did on the developer's machine is not in this report: the run can't see it. There, ./dev runs open {} shows it.",
            report.run.id
        )))),
        Here::NoLanding => out.push(paragraph(words("No landing on this machine waited for this run."))),
        Here::Landing { .. } | Here::NotKnown(_) => {}
    }
    out
}
