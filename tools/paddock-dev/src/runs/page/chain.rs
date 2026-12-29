//! What decided when the run ended: its jobs in their order, as one strip and as a list.

use super::super::model::Micros;
use super::super::report::{Cause, Chain, Here, Holder, LandingEnd, Link, OtherWork, Outcome, Report, RunOutcome, WaitedFor, look};
use super::head::name_of;
use super::timeline::{Piece, begin, pieces, short, used_again, waits_of};
use super::{known, not_known, paragraph, with, words};
use crate::shown::{Known, Shown, count, length, said};
use devkit_roadmap::{Attribute, Html};

/// So many jobs are shown, the last ones: those before them are counted.
const MOST_LINKS: usize = 25;

/// The section.
pub fn section(report: &Report) -> Html {
    let failed = report.outcome() == RunOutcome::Other(Outcome::Failed);
    let title = if failed {
        "What led to the failure"
    } else {
        "What decided the end time"
    };
    let inner = match &report.chain {
        _ if report.is_open() => paragraph(words("The run is not over yet, so nothing has decided its end.")),
        Ok(chain) if chain.links.is_empty() => paragraph(words("No job of this run has ended.")),
        Ok(chain) => drawn(report, chain),
        Err(why) => paragraph([words("Which jobs decided it is "), not_known(why)]),
    };
    let several = !report.is_open() && report.chain.as_ref().is_ok_and(|c| c.links.len() > 1);
    let quiet = match several {
        true => "Each job had to wait for the one before it, and its time counts from the end of that one.",
        false => "",
    };
    let quiet = with("span", look::QUIET, words(quiet));
    let head = with("div", look::SECTION_HEAD, [Html::element("h2", &[], words(title)), quiet]);
    [Html::element("section", &[], [head, inner]), Html::fixed("\n")].into()
}

fn drawn(report: &Report, chain: &Chain) -> Html {
    let mut strip = Html::new();
    let mut lines = Html::new();
    let mut before = None;
    let left = chain.links.len().saturating_sub(MOST_LINKS);
    for (at, link) in chain.links.iter().enumerate().skip(left) {
        let Some(job) = report.jobs.get(link.job.0) else { continue };
        let number = with("span", "no", words((at + 1).to_string()));
        // A time that nobody knows makes no part of the strip, and the line below says why
        let from = before.or(job.created.as_ref().ok().copied());
        let to = job.ended.as_ref().ok().copied().flatten();
        let parts = match (from, to) {
            (Some(from), Some(to)) => pieces(from, to, &waits_of(job, from)),
            _ => Vec::new(),
        };
        let all = parts.iter().map(Piece::long).sum::<Micros>();
        let waited = parts.iter().filter(|p| p.waits).map(Piece::long).sum::<Micros>();
        let bars = parts.iter().map(|p| {
            let grow = format!("flex-grow:{}", p.long() / 1000);
            let class = if p.waits { "w" } else { "k" };
            Html::element("i", &[(Attribute::Class, class), (Attribute::Style, &grow)], Html::new())
        });
        if !parts.is_empty() {
            let grow = format!("flex-grow:{}", all / 1000);
            let class = format!("part {}", job.outcome.look());
            let inner = [bars.collect::<Html>(), number.clone()];
            strip.push(Html::element(
                "div",
                &[(Attribute::Class, &class), (Attribute::Style, &grow)],
                inner,
            ));
        }
        let mut took = match parts.is_empty() {
            true => [words(" · how long it took is "), not_known(&"one of its times is missing".into())].into(),
            false => words(format!(" · {}", short(all))),
        };
        if waited > 0 {
            took.push(words(format!(" ({} waiting)", short(waited))));
        }
        let name = Html::element("b", &[], said(&name_of(job)));
        let why = with("small", look::QUIET, cause(report, link));
        lines.push(Html::element("li", &[], [number, Html::element("div", &[], [name, took, why])]));
        before = to;
    }
    let earlier = (left > 0).then(|| paragraph(words(format!("{} came before these.", count(left, "more job", "more jobs")))));
    let mut out = earlier.unwrap_or_default();
    out.push(Html::element(
        "div",
        &[
            (Attribute::Class, "strip"),
            (Attribute::AriaLabel, "The jobs that decided it, by their length"),
        ],
        strip,
    ));
    out.push(with("ol", "steps", lines));
    if chain.ran_on > 0 {
        let more = format!("The run went on for {} after that.", length(chain.ran_on));
        out.push(paragraph(words(more)));
    }
    out.push(landing(report));
    out
}

/// What the landing took beside the run, so that the length in the page's first sentence can be added up.
fn landing(report: &Report) -> Html {
    let Here::Landing {
        end: LandingEnd::Landed(at),
        ..
    } = &report.here
    else {
        return Html::new();
    };
    let around = || -> Known<(Micros, Micros)> { Ok((report.run.created.clone()?, report.ended()?)) };
    let (created, ended) = match around() {
        Ok(times) => times,
        Err(why) => return paragraph([words("How long the landing took beside the run is "), not_known(&why)]),
    };
    if let Some(began) = used_again(report) {
        return paragraph(words(format!(
            "The landing began {} after this run had ended, and used it because it was green. It took {}, to check the results and to put the \
             branch on main.",
            length(began - ended),
            length(at - began)
        )));
    }
    let before = begin(report).map_or(0, |b| created - b).max(0);
    let after = (at - ended).max(0);
    // Less than a second reads "0 s"
    let first = if before < 1_000_000 {
        String::new()
    } else {
        format!("{} before the run was made, and ", length(before))
    };
    paragraph(words(format!(
        "The landing took {} more: {first}{} after its end, to check the results and to put the branch on main.",
        length(before + after),
        length(after)
    )))
}

/// Why the job did not begin earlier, and what it waited for while it ran.
fn cause(report: &Report, link: &Link) -> Html {
    let name = |at: usize| {
        report
            .jobs
            .get(at)
            .map_or_else(|| "a job that this page does not have".into(), name_of)
    };
    let mut out = match &link.cause {
        Cause::First => words("The first one."),
        Cause::StartedAgain => words("Somebody started it again; what it needs had ended long before."),
        Cause::NotKnown(why) => [words("Why it did not begin earlier is "), not_known(why)].into(),
        Cause::Needed(job) => [words("It needs "), said(&name(job.0)), words(".")].into(),
        Cause::Place { waited, held_by } => {
            let held = known(held_by, |h| holder(h, &name));
            [
                words(format!("It waited {} for a place on its machine, which had ", length(*waited))),
                held,
                words("."),
            ]
            .into()
        }
    };
    let waits = report.jobs.get(link.job.0).map(|j| &j.waits);
    match waits {
        Some(Ok(waits)) => {
            for w in waits {
                // The words of a wait whose end nobody knows say so behind them
                let long = w.to.as_ref().map(|to| format!("{} ", length(to - w.from))).unwrap_or_default();
                out.push(words(format!(" It waited {long}")));
                match &w.on {
                    WaitedFor::Room => out.push(words(ROOM)),
                    WaitedFor::Other(work) => {
                        let who = match &work.held_by {
                            Ok(h) => holder(h, &name),
                            Err(_) => words("another job"),
                        };
                        out.push([words("while "), who, words(" was "), said(&work.what)]);
                    }
                }
                out.push(words("."));
                if let WaitedFor::Other(OtherWork { held_by: Err(why), .. }) = &w.on {
                    out.push([words(" Which job that was is "), not_known(why), words(".")]);
                }
                if let Err(why) = &w.to {
                    out.push([words(" How long is "), not_known(why), words(".")]);
                }
            }
        }
        Some(Err(why)) => out.push([words(" Whether it waited for another job is "), not_known(why)]),
        None => {}
    }
    out
}

/// What a step looks for before it begins.
pub const ROOM: &str = "for room on its machine";

fn holder(of: &Holder, name: &impl Fn(usize) -> Shown) -> Html {
    match of {
        Holder::Job(job) => said(&name(job.0)),
        Holder::OtherRun { run, job } => [said(job), words(format!(" of run {run}"))].into(),
    }
}
