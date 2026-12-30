//! What nobody looked at, and what could not be read. It never gets shorter without a word: what does not fit is counted.

use super::super::report::{Before, Blind, BlindTest, Gap, JobAt, NotMeasured, Places, Report, Share, could_not_check, look};
use super::{breakable, folded, known, list, not_known, paragraph, with, words};
use crate::shown::{count, number, said};
use devkit_roadmap::Html;

/// The section takes at most this many bytes of the page while a smaller form of it is left.
const MOST: usize = 60 << 10;
/// So many lines of a list are shown, from the largest form to the smallest.
const LINES: [usize; 4] = [60, 20, 5, 0];

/// The section. It is always there: that nothing is missing is said too.
pub fn section(report: &Report) -> Html {
    let inner = match &report.not_measured {
        Ok(of) => {
            let [first @ .., last] = LINES;
            let fits = first.into_iter().map(|lines| body(report, of, lines)).find(|h| h.len() <= MOST);
            fits.unwrap_or_else(|| body(report, of, last))
        }
        Err(why) => paragraph([words("What nobody could look at is "), not_known(why)]),
    };
    let head = with("div", look::SECTION_HEAD, Html::fixed("<h2>Not measured</h2>"));
    [with("section", look::BOX_LIST, [head, inner]), Html::fixed("\n")].into()
}

fn body(report: &Report, of: &NotMeasured, lines: usize) -> Html {
    // Without `..`: a new field does not compile until it is shown here.
    let NotMeasured {
        blind,
        left_out,
        gaps,
        logs,
        records,
        unrecorded,
    } = of;
    let name = |job: JobAt| {
        report
            .jobs
            .get(job.0)
            .map_or_else(|| words("a job that this page does not have"), |j| said(&super::head::name_of(j)))
    };
    let mut out: Html = blind.iter().map(|b| blind_job(name(b.job), b, lines)).collect();
    let counted = |l: &super::super::report::LeftOut| -> Html {
        let tests = known(&l.tests, |t| {
            let left_out = usize::try_from(t.left_out).unwrap_or(usize::MAX);
            let ran = usize::try_from(t.ran).unwrap_or(usize::MAX);
            words(format!("{} left out, {} ran", count(left_out, "test", "tests"), number(ran)))
        });
        [name(l.job), words(": "), tests].into()
    };
    out.push(some(left_out.iter().map(counted).collect(), "Tests that a job left out", lines));
    out.push(some(gaps.iter().map(gap).collect(), "What else is missing on this page", lines));
    out.push(share(logs, "The log", ["that ran"; 2]));
    out.push(share(
        records,
        "The list of its steps and programs",
        ["that sends one", "that send one"],
    ));
    out.push(match &unrecorded[..] {
        [one] => paragraph([name(*one), words(" sends no such list.")]),
        all => some(all.iter().map(|j| name(*j)).collect(), "Jobs that send no such list", lines),
    });
    let whole = |s: &Share| s.read == s.of;
    if blind.is_empty() && left_out.is_empty() && gaps.is_empty() && whole(logs) && whole(records) {
        // says-none: every log and every record was read, and the numbers above say of how many jobs
        out.push(paragraph(words(
            "Every test that ran could check what it is for, and nothing is missing.",
        )));
    }
    out
}

fn blind_job(name: Html, b: &Blind, lines: usize) -> Html {
    let mut out = Html::new();
    if !b.tests.is_empty() {
        out.push(paragraph([
            name.clone(),
            words(format!(
                ": {}. {} as passed there.",
                could_not_check(b.tests.len()),
                if b.tests.len() == 1 { "It counts" } else { "They count" }
            )),
        ]));
        out.push(some(b.tests.iter().map(blind_test).collect(), "Which, and why", lines));
    }
    let more = |why| paragraph([name.clone(), words(": there may be more of these tests: "), said(why)]);
    out.push(b.maybe_more.iter().map(more).collect::<Html>());
    out
}

fn blind_test(t: &BlindTest) -> Html {
    let before = match &t.before {
        Ok(Before::Also(run)) => words(format!(" (It could not in run {run} either.)")),
        Ok(Before::Better((run, there))) => {
            let places = |p: &Places| format!("could look in {} and could not in {}", places(p.looked), number(p.blind));
            words(format!(" (Here it {}. In run {run} it {}.)", places(&t.places), places(there)))
        }
        Ok(Before::OtherReason((run, why))) => [
            words(format!(" (In run {run} it could not either, for another reason: ")),
            said(why),
            words(")"),
        ]
        .into(),
        Ok(Before::NotNamed(run)) => words(format!(" (Run {run} does not name it.)")),
        // Without the mark of a missing answer: the head counts those, and says this one itself
        Err(why) => [words(" (Whether it could before nobody knows: "), said(why), words(".)")].into(),
    };
    [breakable(&t.what), words(": "), said(&t.why), before].into()
}

/// Steps on the same system that did the test.
fn places(n: usize) -> String {
    count(n, "step", "steps")
}

fn gap(g: &Gap) -> Html {
    [breakable(&g.what), words(": "), said(&g.why)].into()
}

/// The first `lines` of `all`, folded, and how many more there are.
fn some(all: Vec<Html>, head: &str, lines: usize) -> Html {
    let n = all.len();
    if n == 0 {
        return Html::new();
    }
    let mut inner = list(all.into_iter().take(lines));
    if n > lines {
        inner.push(paragraph(words(format!("{} more are not shown here.", number(n - lines)))));
    }
    folded(format!("{head} ({})", number(n)), inner)
}

fn share(s: &Share, what: &str, [one, many]: [&str; 2]) -> Html {
    let text = match (s.read, s.of) {
        (_, 0) => return Html::new(),
        (read, of) if read == of => format!("{what} was read for every job {one} ({}).", number(of)),
        (read, of) => format!("{what} was read for {} of {} jobs {many}.", number(read), number(of)),
    };
    paragraph(words(text))
}

#[cfg(test)]
#[path = "not_measured_tests.rs"]
mod tests;
