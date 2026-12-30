//! The page of one run, drawn from its [`Report`](super::report::Report) alone: a file for each block, and here what they share.
//!
//! What is not known stands in its own place with its reason, through [`not_known`] only. A text from outside is a
//! [`Shown`] and gets onto the page through [`said`] only.

mod advice;
mod chain;
pub mod failure;
mod head;
mod load;
pub mod not_measured;
mod repeat;
#[cfg(test)]
pub(super) mod sample;
pub mod summary;
mod time;
mod timeline;
mod usual;

pub use head::sentence;

use super::model::Micros;
use super::report::{Report, look};
use crate::shown::{Known, Shown, moment, said};
use devkit_roadmap::{Attribute, Frame, Html, Script};
use jiff::tz::{Offset, TimeZone};

/// The mark of every value that is not known; the head of the page can count it.
pub const NOT_KNOWN: &str = "<span class=\"mark c-unknown\">not known</span>";

/// The page takes at most this many bytes.
const MOST: usize = 400 << 10;
/// Of them, what the look, the head and the foot need.
const AROUND: usize = 40 << 10;

/// The first line of every page of a run, by which a file is known to be one.
pub const MARK: &str = "<!doctype html><!-- the page of a CI run -->";

const FRAME: Frame = Frame {
    mark: MARK,
    title: "A CI run",
    look: include_str!("../page.css"),
    script: Some(Script {
        text: include_str!("../page.js"),
        sha256: "WV1u+lgAV+NBa9fuUm0piAe/uplRlmAa2V/yaRUP6C4=",
    }),
};

/// The whole file. Each block is a file of its own; another one is another line here.
pub fn page(report: &Report, clock: Clock) -> String {
    let above: Html = [
        failure::section(report, clock),
        chain::section(report),
        time::section(report),
        usual::section(report),
    ]
    .into();
    let left = not_measured::section(report);
    // Only what is about the ending, the time and the failures; the rest says it in its own place.
    let not_known = above.count(NOT_KNOWN) + left.count(NOT_KNOWN);
    // An advice whose saving is not known is no gap in what the run did, so it does not count above.
    let above: Html = [above, advice::section(report)].into();
    let under: Html = [load::warnings(report), repeat::section(report), left].into();
    // The others have limits of their own, and the timeline takes what they leave.
    let room = MOST.saturating_sub(AROUND + above.len() + under.len());
    let below: Html = [above, timeline::section(report, clock, room), under].into();
    let main = [head::section(report, not_known), head::tiles(report, clock), below].into();
    FRAME.page(&head::top(report, clock), &main, &head::foot(report, clock))
}

/// The signs of the endings, one look each. The word stands beside each of them.
fn icon(of: &'static str) -> Html {
    Html::fixed(match of {
        look::PASSED => "<svg viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"6.5\"/><path d=\"m5 8.2 2 2 4-4.4\"/></svg>",
        look::FAILED => {
            "<svg viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"6.5\"/><path d=\"m5.7 5.7 4.6 4.6m0-4.6-4.6 4.6\"/></svg>"
        }
        look::SKIPPED => "<svg viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"6.5\"/><path d=\"M5 8h6\"/></svg>",
        look::CANCELLED => "<svg viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"6.5\"/><path d=\"M6 6h4v4H6z\"/></svg>",
        look::OPEN => "<svg viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"6.5\"/><path d=\"M8 4.5V8l2.5 1.5\"/></svg>",
        look::NOT_MEASURED => "<svg viewBox=\"0 0 16 16\"><path d=\"M8 2 14.5 13.5h-13zM8 6.5v3.2m0 1.6v.4\"/></svg>",
        _ => {
            "<svg viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"6.5\"/><path d=\"M6.2 6.4a1.8 1.8 0 1 1 2.6 1.6c-.6.3-.8.6-.8 1.2m0 2v.4\"/></svg>"
        }
    })
}

/// Words and numbers of ours.
fn words(text: impl AsRef<str>) -> Html {
    Html::text(text.as_ref())
}

/// A value, or why it is not known.
fn known<T>(value: &Known<T>, show: impl FnOnce(&T) -> Html) -> Html {
    match value {
        Ok(v) => show(v),
        Err(why) => not_known(why),
    }
}

/// That something is not known, and why.
fn not_known(why: &Shown) -> Html {
    [Html::fixed(NOT_KNOWN), Html::fixed(": "), said(why)].into()
}

/// An element with a class of the look.
fn with(name: &'static str, look: &str, inner: impl Into<Html>) -> Html {
    Html::element(name, &[(Attribute::Class, look)], inner)
}

/// A name of a program's part, `some_test::of_it`, which breaks behind `::` and `_` when the line is too short for it.
pub(super) fn breakable(name: &Shown) -> Html {
    let mut out = Html::new();
    let mut rest = name.as_str();
    while let Some(end) = rest
        .find("::")
        .map(|at| at + 2)
        .into_iter()
        .chain(rest.find('_').map(|at| at + 1))
        .min()
    {
        out.push(words(&rest[..end]));
        out.push(Html::fixed("<wbr>"));
        rest = &rest[end..];
    }
    out.push(words(rest));
    Html::element("bdi", &[], out)
}

/// A paragraph.
fn paragraph(inner: impl Into<Html>) -> Html {
    [Html::element("p", &[], inner), Html::fixed("\n")].into()
}

/// A list, one line each.
fn list(lines: impl IntoIterator<Item = Html>) -> Html {
    let lines: Html = lines.into_iter().map(|l| Html::element("li", &[], l)).collect();
    [Html::element("ul", &[], lines), Html::fixed("\n")].into()
}

/// Something that opens at a tap.
fn folded(head: impl AsRef<str>, inner: impl Into<Html>) -> Html {
    let inner: [Html; 2] = [Html::element("summary", &[], words(head)), inner.into()];
    [Html::element("details", &[], inner), Html::fixed("\n")].into()
}

/// The clock that a page shows its times by: one distance from UTC for the whole page, so that no hour stands on it twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock(Offset);

impl Clock {
    /// For a page that is read on any machine.
    pub const UTC: Clock = Clock(Offset::UTC);

    /// As the clocks of `zone` stood at `at`; UTC when that is no moment.
    pub fn at(zone: &TimeZone, at: Micros) -> Clock {
        // conformance: dropped-error — a number that is no moment has no hour in any zone, and the page names the clock it uses
        jiff::Timestamp::from_microsecond(at).map_or(Clock::UTC, |t| Clock(zone.to_offset(t)))
    }

    /// Its name behind a time: `UTC`, `UTC+8`, `UTC-3:30`.
    fn name(self) -> Html {
        // The page's script puts the reader's clock there
        with("span", "zone", words(self.zone()))
    }

    fn zone(self) -> String {
        let minutes = self.0.seconds() / 60;
        let sign = if minutes < 0 { '-' } else { '+' };
        match (minutes.abs() / 60, minutes.abs() % 60) {
            (0, 0) => "UTC".into(),
            (hours, 0) => format!("UTC{sign}{hours}"),
            (hours, rest) => format!("UTC{sign}{hours}:{rest:02}"),
        }
    }

    /// The moment as this clock shows it, or as the number that is no moment.
    fn shown(self, at: Micros, how: &str) -> String {
        jiff::Timestamp::from_microsecond(at).map_or_else(|_| at.to_string(), |t| self.0.to_datetime(t).strftime(how).to_string())
    }

    fn time(self, at: Micros, how: &str) -> Html {
        Html::element("time", &[(Attribute::DateTime, &moment(at))], words(self.shown(at, how)))
    }

    /// `10:01:00`, with the whole moment for a program.
    fn seconds(self, at: Micros) -> Html {
        self.time(at, "%H:%M:%S")
    }

    /// `10:01`.
    fn minutes(self, at: Micros) -> Html {
        self.time(at, "%H:%M")
    }

    /// `2026-12-30`.
    fn day(self, at: Micros) -> Html {
        self.time(at, "%Y-%m-%d")
    }
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
