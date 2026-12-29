//! The page of one run, drawn from its [`Report`](super::report::Report) alone: a file for each block, and here what they share.
//!
//! What is not known stands in its own place with its reason, through [`not_known`] only. A text from outside is a
//! [`Shown`] and gets onto the page through [`said`] only.

pub mod failure;
pub mod not_measured;
#[cfg(test)]
pub(super) mod sample;
pub mod summary;

use super::model::Micros;
use super::report::{Outcome, Report};
use crate::shown::{Known, Shown, count, moment, safe, said};
use devkit_roadmap::{Attribute, Frame, Html};
use paddock_run::mask::Secrets;

/// The mark of every value that is not known; the head of the page can count it.
pub const NOT_KNOWN: &str = "<span class=\"mark c-unknown\">not known</span>";

const FRAME: Frame = Frame {
    mark: "<!doctype html><!-- the page of a CI run -->",
    title: "A CI run",
    look: "",
    script: None,
};

/// The whole file.
pub fn page(report: &Report) -> String {
    let main = [failure::section(report), not_measured::section(report)].into();
    FRAME.page(&Html::element("h1", &[], said(&sentence(report))), &main, &Html::new())
}

/// How the run ended, in one sentence: the head of the page and the job's summary say the same.
pub fn sentence(report: &Report) -> Shown {
    let of = |wanted: &Outcome| report.jobs.iter().filter(|j| j.outcome == *wanted).count();
    let (all, passed, failed) = (report.jobs.len(), of(&Outcome::Passed), of(&Outcome::Failed));
    let words = format!(
        "Run {}: {passed} of {} passed, {failed} failed, and {} ended in another way or not yet.",
        report.run.id,
        count(all, "job", "jobs"),
        all - passed - failed
    );
    safe(&Secrets::default(), &words)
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

/// A moment by the clock, `10:01:00`, which is UTC, with the whole of it for a program.
fn clock(at: Micros) -> Html {
    let whole = moment(at);
    let time = whole.get(11..19).unwrap_or(&whole).to_string();
    Html::element("time", &[(Attribute::DateTime, &whole)], words(time))
}
