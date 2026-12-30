//! The run's times beside those of earlier runs.

use super::super::compare::{Against, BACK, Comparison, Held, LEAST, Pair, Said};
use super::super::report::{Report, look};
use super::{folded, list, paragraph, with, words};
use crate::shown::{Shown, count, length, said};
use devkit_roadmap::Html;

/// The section; nothing while the run goes on.
pub fn section(report: &Report) -> Html {
    if report.is_open() {
        return Html::new();
    }
    let (quiet, inner) = match &report.beside {
        Ok(c) => (runs(c), drawn(c)),
        // It is no gap in what was read, so it has not the mark of one.
        Err(why) => (String::new(), sentence("There is no fair comparison, because ", why)),
    };
    let quiet = with("span", look::QUIET, words(quiet));
    let head = with(
        "div",
        look::SECTION_HEAD,
        [Html::fixed("<h2>Longer or shorter than usual</h2>"), quiet],
    );
    [Html::element("section", &[], [head, inner]), Html::fixed("\n")].into()
}

fn sentence(begin: &str, why: &Shown) -> Html {
    paragraph([words(begin), said(why), words(".")])
}

fn runs(c: &Comparison) -> String {
    let (first, last) = (c.runs.last(), c.runs.first());
    let span = first
        .zip(last)
        .map_or_else(String::new, |(first, last)| format!(", {first} to {last}"));
    format!(
        "Beside {}{span}. Each time stands beside {LEAST} to {BACK} of the same work.",
        count(c.runs.len(), "earlier green run", "earlier green runs")
    )
}

fn drawn(c: &Comparison) -> Html {
    let mut out = match &c.run {
        Ok(held) => paragraph([words("The whole run took "), held_to(held)]),
        Err(why) => sentence("The whole run is compared with none, because ", why),
    };
    if let Ok(Held { unsure: Some(why), .. }) = &c.run {
        out.push(sentence("Whether that is long or short for the same work nobody can say: ", why));
    }
    let line = |p: &Pair| -> Html {
        // No job has more tests than this machine can count.
        let ran = p.tests.map(|n| usize::try_from(n).unwrap_or(usize::MAX));
        let tests = ran.map(|n| format!(" ({})", count(n, "test", "tests"))).unwrap_or_default();
        [
            Html::element("b", &[], said(&p.job)),
            words(format!("{tests} took ")),
            held_to(&p.held),
        ]
        .into()
    };
    let (odd, rest): (Vec<&Pair>, Vec<&Pair>) = c.jobs.iter().partition(|p| p.held.is_odd());
    let (unsure, usual): (Vec<&Pair>, Vec<&Pair>) = rest.into_iter().partition(|p| p.held.unsure.is_some());
    out.push(match odd.is_empty() {
        true => paragraph(words("No job that can be compared was clearly longer or shorter than usual.")),
        false => list(odd.into_iter().map(line)),
    });
    if !usual.is_empty() {
        let head = format!("{} as long as usual", count(usual.len(), "job", "jobs"));
        out.push(folded(head, list(usual.into_iter().map(line))));
    }
    if !unsure.is_empty() {
        let head = format!("{} whose work nothing counts", count(unsure.len(), "job", "jobs"));
        let why = words("Nobody knows whether they did as much as before, so none is called longer or shorter.");
        out.push(folded(head, [paragraph(why), list(unsure.into_iter().map(line))]));
    }
    if !c.not.is_empty() {
        let head = format!("{} compared with none", count(c.not.len(), "job", "jobs"));
        let why = |(job, why): &(Shown, Shown)| -> Html { [Html::element("b", &[], said(job)), words(": "), said(why)].into() };
        out.push(folded(head, list(c.not.iter().map(why))));
    }
    out
}

/// `22.0 min, 10.0 min longer than usual: … It waited …`
fn held_to(held: &Held) -> Html {
    let beside = match held.said() {
        Some(_) => against(&held.took),
        None => range(&held.took),
    };
    let text = format!("{}, {beside}.", length(held.took.here));
    match &held.waited {
        // A wait of the usual length explains nothing.
        Ok(w) if w.said() == Said::AsUsual => words(text),
        Ok(w) => words(format!("{text} It waited {} for a machine, {}.", length(w.here), against(w))),
        Err(why) => [
            words(text),
            words(" How long it waited for a machine is compared with none, because "),
            said(why),
            words("."),
        ]
        .into(),
    }
}

fn range(a: &Against) -> String {
    format!("{} to {} in {} earlier runs", length(a.least), length(a.most), a.of)
}

fn against(a: &Against) -> String {
    let range = range(a);
    match a.said() {
        Said::AsUsual => format!("as usual: {range}"),
        Said::Slower => format!("{} longer than usual: {range}", length(a.longer())),
        Said::Faster => format!("{} shorter than usual: {range}", length(-a.longer())),
    }
}

#[cfg(test)]
mod tests {
    use super::super::sample;
    use super::*;
    use crate::runs::report::Outcome;

    const M: i64 = 60_000_000;

    fn against(here: i64) -> Against {
        Against {
            here: here * M,
            least: 10 * M,
            middle: 12 * M,
            most: 14 * M,
            of: 5,
        }
    }

    fn held(took: i64, waited: i64) -> Held {
        Held {
            took: against(took),
            unsure: None,
            waited: Ok(against(waited)),
        }
    }

    fn pair(job: &'static str, tests: Option<u64>, held: Held) -> Pair {
        Pair {
            job: job.into(),
            tests,
            held,
        }
    }

    fn shown(c: Result<Comparison, Shown>) -> String {
        let mut r = sample::report(Vec::new());
        r.beside = c;
        sample::read(&section(&r))
    }

    #[test]
    fn what_was_longer_or_shorter_stands_open_and_the_rest_folded() {
        let c = Comparison {
            runs: vec![13480, 13424, 13423],
            run: Ok(held(22, 12)),
            jobs: vec![
                pair("windows <x>", Some(1942), held(20, 30)),
                pair("mac", Some(7), held(5, 12)),
                pair("linux", Some(1), held(13, 12)),
            ],
            not: vec![("ui".into(), "it did not pass".into())],
        };
        let page = shown(Ok(c));
        for line in [
            "Beside 3 earlier green runs, 13423 to 13480. Each time stands beside 3 to 5 of the same work.",
            "The whole run took 22.0 min, 10.0 min longer than usual: 10.0 min to 14.0 min in 5 earlier runs.",
            "(1,942 tests) took 20.0 min, 8.0 min longer than usual: 10.0 min to 14.0 min in 5 earlier runs. \
             It waited 30.0 min for a machine, 18.0 min longer than usual: 10.0 min to 14.0 min in 5 earlier runs.",
            "mac (7 tests) took 5.0 min, 7.0 min shorter than usual: 10.0 min to 14.0 min in 5 earlier runs.",
            "1 job as long as usual",
            "linux (1 test) took 13.0 min, as usual: 10.0 min to 14.0 min in 5 earlier runs.",
            "1 job compared with none",
            "ui: it did not pass",
        ] {
            assert!(page.contains(line), "{line}\n{page}");
        }
    }

    #[test]
    fn a_time_of_work_that_nothing_counts_stands_beside_the_others_without_a_judgement() {
        let unsure = |took, waited, why: &'static str| Held {
            unsure: Some(why.into()),
            ..held(took, waited)
        };
        let c = Comparison {
            runs: vec![3, 2, 1],
            run: Ok(unsure(5, 12, "build took another time than usual, and nothing counts its work")),
            jobs: vec![
                pair("build", None, unsure(2, 12, "nothing counts its work")),
                pair("ui", None, unsure(2, 30, "nothing counts its work")),
            ],
            not: Vec::new(),
        };
        let page = shown(Ok(c));
        for line in [
            "The whole run took 5.0 min, 10.0 min to 14.0 min in 5 earlier runs.",
            "Whether that is long or short for the same work nobody can say: \
             build took another time than usual, and nothing counts its work.",
            "ui took 2.0 min, 10.0 min to 14.0 min in 5 earlier runs. It waited 30.0 min for a machine, 18.0 min longer than usual",
            "1 job whose work nothing counts",
            "build took 2.0 min, 10.0 min to 14.0 min in 5 earlier runs.",
        ] {
            assert!(page.contains(line), "{line}\n{page}");
        }
        assert!(
            !page.contains("shorter than usual:") && !page.contains("as long as usual"),
            "{page}"
        );
    }

    #[test]
    fn a_job_that_only_waited_longer_stands_open_too() {
        let c = Comparison {
            runs: vec![3, 2, 1],
            run: Ok(held(12, 12)),
            jobs: vec![pair("a", None, held(12, 30)), pair("b", None, held(12, 1))],
            not: Vec::new(),
        };
        let page = shown(Ok(c));
        // The one that waited less is with the others.
        assert!(page.contains("1 job as long as usual"), "{page}");
        assert!(page.contains("It waited 30.0 min for a machine, 18.0 min longer"), "{page}");
    }

    #[test]
    fn a_run_that_goes_on_has_no_section() {
        let mut r = sample::report(vec![sample::job("a", Outcome::Open)]);
        assert_eq!(sample::read(&section(&r)), "");
        r.jobs[0].outcome = Outcome::Passed;
        assert!(sample::read(&section(&r)).contains("Longer or shorter than usual"));
    }

    #[test]
    fn a_run_without_a_fair_comparison_says_why_and_shows_no_gap() {
        let page = shown(Err("it was started for a part of the work".into()));
        let says = "There is no fair comparison, because it was started for a part of the work.";
        assert!(page.contains(says) && !page.contains("not known"), "{page}");
    }

    #[test]
    fn a_wait_that_is_not_known_is_said_and_makes_no_time_of_it() {
        let mut one = held(12, 0);
        one.waited = Err("its start is missing".into());
        let c = Comparison {
            runs: vec![3, 2, 1],
            run: Err("not every job passed".into()),
            jobs: vec![pair("a", None, one)],
            not: Vec::new(),
        };
        let page = shown(Ok(c));
        for line in [
            "The whole run is compared with none, because not every job passed.",
            "No job that can be compared was clearly longer or shorter than usual.",
            "How long it waited for a machine is compared with none, because its start is missing.",
        ] {
            assert!(page.contains(line), "{line}\n{page}");
        }
    }
}
