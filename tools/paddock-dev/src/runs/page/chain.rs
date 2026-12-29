//! What decided when the run ended: its jobs in their order, as one strip and as a list.

use super::super::model::Micros;
use super::super::report::{Cause, Chain, Holder, Link, Outcome, Report, WaitedFor, look};
use super::timeline::{Piece, pieces, short, waits_of};
use super::{known, not_known, paragraph, with, words};
use crate::shown::{Shown, count, length, said};
use devkit_roadmap::{Attribute, Html};

/// So many jobs are shown, the last ones: those before them are counted.
const MOST_LINKS: usize = 25;

/// The section.
pub fn section(report: &Report) -> Html {
    let failed = matches!(report.outcome(), super::super::report::RunOutcome::Other(Outcome::Failed));
    let title = if failed {
        "What led to the failure"
    } else {
        "What decided the end time"
    };
    let inner = match &report.chain {
        Ok(chain) if chain.links.is_empty() => paragraph(words("No job of this run has ended.")),
        Ok(chain) => drawn(report, chain),
        Err(why) => paragraph([words("Which jobs decided it is "), not_known(why)]),
    };
    let quiet = with("span", look::QUIET, words("Each job had to wait for the one before it."));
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
        let name = Html::element("b", &[], said(&job.name));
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
    out
}

/// Why the job did not begin earlier, and what it waited for while it ran.
fn cause(report: &Report, link: &Link) -> Html {
    let name = |at: usize| {
        report
            .jobs
            .get(at)
            .map_or_else(|| "a job that this page does not have".into(), |j| j.name.clone())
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
                out.push(words(" It waited "));
                out.push(known(&w.to, |to| words(length(to - w.from))));
                let WaitedFor::Other(work) = &w.on else {
                    out.push(words(format!(" {ROOM}.")));
                    continue;
                };
                out.push(words(" while "));
                out.push(match &work.held_by {
                    Ok(h) => holder(h, &name),
                    Err(why) => [words("another job, which is "), not_known(why), words(",")].into(),
                });
                out.push(words(" was "));
                out.push(said(&work.what));
                out.push(words("."));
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
