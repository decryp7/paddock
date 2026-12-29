//! The page of one run, drawn from its [`Report`](super::report::Report) alone: a file for each block, and here what they share.
//!
//! What is not known stands in its own place with its reason, through [`not_known`] only. A text from outside is a
//! [`Shown`] and gets onto the page through [`said`] only.

mod chain;
pub mod failure;
mod head;
pub mod not_measured;
mod repeat;
#[cfg(test)]
pub(super) mod sample;
pub mod summary;
mod time;
mod timeline;

pub use head::sentence;

use super::model::Micros;
use super::report::{Report, look};
use crate::shown::{Known, Shown, moment, said};
use devkit_roadmap::{Attribute, Frame, Html};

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
    script: None,
};

/// The whole file. Each block is a file of its own; another one is another line here.
pub fn page(report: &Report) -> String {
    let above: Html = [failure::section(report), chain::section(report), time::section(report)].into();
    let under: Html = [repeat::section(report), not_measured::section(report)].into();
    // The others have limits of their own, and the timeline takes what they leave.
    let room = MOST.saturating_sub(AROUND + above.len() + under.len());
    let below: Html = [above, timeline::section(report, room), under].into();
    let main = [head::section(report, &below), head::tiles(report), below].into();
    FRAME.page(&head::top(report), &main, &head::foot(report))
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

/// A moment by the clock, `10:01:00`, which is UTC, with the whole of it for a program.
fn clock(at: Micros) -> Html {
    let whole = moment(at);
    let time = whole.get(11..19).unwrap_or(&whole).to_string();
    Html::element("time", &[(Attribute::DateTime, &whole)], words(time))
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
