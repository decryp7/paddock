//! What the time on the way to the end went into.

use super::super::report::{Kind, Report, Time, look};
use super::{NOT_KNOWN, not_known, paragraph, with, words};
use crate::shown::{length, said};
use devkit_roadmap::{Attribute, Html};

/// The section.
pub fn section(report: &Report) -> Html {
    let inner = match &report.time {
        Ok(time) => drawn(time),
        Err(why) => paragraph([words("What the time went into is "), not_known(why)]),
    };
    let quiet = with("span", look::QUIET, words("Only of the jobs that decided the end."));
    let head = with("div", look::SECTION_HEAD, [Html::fixed("<h2>Where the time went</h2>"), quiet]);
    [Html::element("section", &[], [head, inner]), Html::fixed("\n")].into()
}

fn drawn(time: &Time) -> Html {
    let whole = time.length.max(1);
    let line = |part: &super::super::report::TimePart| -> Html {
        let share = (part.took * 100 + whole / 2) / whole;
        let wide = format!("width:{}%", share.clamp(0, 100));
        let waits = matches!(part.kind, Kind::WaitedForMachine | Kind::WaitedForJob | Kind::EarlierTry);
        let class = if waits { "bar w" } else { "bar" };
        let bar = Html::element("i", &[(Attribute::Class, class), (Attribute::Style, &wide)], Html::new());
        let longest = part
            .longest_step
            .as_ref()
            .map(|s| -> Html { with("small", look::QUIET, [words("longest step: "), said(s)]) });
        let name = Html::element("span", &[], [kind(&part.kind), longest.unwrap_or_default()]);
        let took = with("span", "r", words(length(part.took)));
        let share = with("span", "r mut", words(format!("{share} %")));
        Html::element("li", &[], [name, with("span", "lane", bar), took, share])
    };
    let mut out = with("ul", "times", time.parts.iter().map(line).collect::<Html>());
    let left = time.left_over();
    if left != 0 {
        let text = match left {
            // The whole is what was measured; the parts are what explains it.
            l if l > 0 => format!(
                "The parts are {} shorter than the whole: nobody knows what that time went into.",
                length(l)
            ),
            l => format!(
                "The parts are {} longer than the whole, so at least one of them is wrong.",
                length(-l)
            ),
        };
        out.push(with("p", look::BOX_NOT_KNOWN, words(text)));
    }
    out
}

fn kind(of: &Kind) -> Html {
    match of {
        Kind::WaitedForMachine => words("waited for a machine"),
        Kind::WaitedForJob => words("waited for another job"),
        Kind::EarlierTry => words("an earlier try, and the time after it"),
        Kind::Work(name) => said(name),
        Kind::Other => words("other work"),
        Kind::NotKnown => Html::fixed(NOT_KNOWN),
    }
}
