//! What would have made the run shorter, and what it did more than once.

use super::super::advice::{Advice, Tip, What};
use super::super::report::{Report, Share, look};
use super::head::name_of;
use super::{list, not_known, paragraph, with, words};
use crate::shown::{Shown, count, length, number, said};
use devkit_roadmap::Html;

/// So many are named of each.
const MOST: usize = 10;

/// The section.
pub fn section(report: &Report) -> Html {
    let head = |title: &str, quiet: &str| {
        let quiet = with("span", look::QUIET, words(quiet));
        with("div", look::SECTION_HEAD, [Html::element("h2", &[], words(title)), quiet])
    };
    let mut out = Html::new();
    match &report.advice {
        // says-none: the head of the page says that the run still goes
        _ if report.is_open() => return out,
        Ok(advice) => {
            if let Some(faster) = &advice.faster {
                let each = "Each for itself, worked out from the times of this run.";
                let inner = match faster {
                    Ok(tips) => tips_of(report, advice, tips),
                    Err(why) => paragraph([words("What would have made it shorter is "), not_known(why)]),
                };
                out.push(Html::element("section", &[], [head("To be faster next time", each), inner]));
                out.push(Html::fixed("\n"));
            }
            let same = "The same step or result, from the same input.";
            out.push(Html::element("section", &[], [head("Done more than once", same), again(advice)]));
        }
        Err(why) => {
            let inner = paragraph([words("What would have made it shorter is "), not_known(why)]);
            out.push(Html::element("section", &[], [head("To be faster next time", ""), inner]));
        }
    }
    out.push(Html::fixed("\n"));
    out
}

fn tips_of(report: &Report, advice: &Advice, tips: &[Tip]) -> Html {
    let looked = looked("Logs looked at", advice.logs);
    if tips.is_empty() {
        let nothing = "Nothing was found that would have saved a minute or more: no build before the run, and no more jobs at a time on a machine with room.";
        // says-none: the next sentence says how many logs were read for it
        return paragraph(words(format!("{nothing} {looked}")));
    }
    let line = |t: &Tip| -> Html {
        let of = count(t.jobs.len(), "job", "jobs");
        let first = t.jobs.first().and_then(|j| report.jobs.get(j.0)).map(name_of).unwrap_or_default();
        let who: Html = match t.jobs.len() {
            1 => said(&first),
            _ => words(of),
        };
        let how_much: Html = match &t.saves {
            // Whether it is a tip at all is not known, and this is why
            Err(why) if matches!(t.what, What::PlaceNotKnown(_)) => [not_known(why), words(".")].into(),
            Ok(s) => words(format!("the run would have ended {}.", s.words())),
            Err(why) => [words("how much earlier the run would have ended is "), not_known(why), words(".")].into(),
        };
        match &t.what {
            What::Before(work) => [
                words("Had "),
                said(work),
                words(" been over before the run began, "),
                how_much,
                words(" "),
                who,
                words(" did it or waited for it."),
            ]
            .into(),
            What::Place(machine) => [
                words("With one more job at a time on "),
                said(machine),
                words(", "),
                how_much,
                words(" "),
                who,
                words(" waited for a place there, and the machine had room all that time."),
            ]
            .into(),
            What::PlaceNotKnown(machine) => [
                who,
                words(" waited for a place on "),
                said(machine),
                words(". Whether it had room for one more job all that time is "),
                how_much,
            ]
            .into(),
        }
    };
    let mut out = list(tips.iter().take(MOST).map(line));
    out.push(more(tips.len()));
    out.push(with("p", look::QUIET, words(looked)));
    out
}

fn again(advice: &Advice) -> Html {
    if advice.records.read == 0 {
        let why: Shown = match advice.records.of {
            0 => "no job of this run kept a record".into(),
            _ => "none of the jobs' records could be read".into(),
        };
        return paragraph([words("Whether something was done more than once is "), not_known(&why)]);
    }
    let looked = looked("Records compared", advice.records);
    if advice.again.is_empty() {
        // says-none: the next sentence says how many records were read for it
        return paragraph(words(format!("Nothing was found. {looked}")));
    }
    let mut out = list(advice.again.iter().take(MOST).map(|a| -> Html {
        let mut line: Html = [said(&a.what), words(", in ")].into();
        for (i, job) in a.jobs.iter().enumerate() {
            line.push(words(if i == 0 { "" } else { ", " }));
            line.push(said(job));
        }
        line.push(words(". All but the longest took together: "));
        line.push(match &a.cost {
            Ok(cost) => words(length(*cost)),
            Err(why) => not_known(why),
        });
        line.push(words("."));
        line
    }));
    out.push(more(advice.again.len()));
    out.push(with("p", look::QUIET, words(looked)));
    out
}

fn more(all: usize) -> Html {
    match all.saturating_sub(MOST) {
        0 => Html::new(),
        left => paragraph(words(format!("And {} more.", number(left)))),
    }
}

fn looked(at: &str, all: Share) -> String {
    format!("{at}: {} of {}.", number(all.read), number(all.of))
}

#[cfg(test)]
mod tests {
    use super::super::super::advice::{Again, Saving};
    use super::super::super::report::{JobAt, Outcome};
    use super::super::sample::{job, read, report};
    use super::*;

    const MINUTE: i64 = 60_000_000;

    fn advice() -> Advice {
        Advice {
            faster: Some(Ok(vec![
                Tip {
                    what: What::Before("building a 08324d2e91".into()),
                    jobs: vec![JobAt(0), JobAt(1)],
                    saves: Ok(Saving {
                        least: 2 * MINUTE,
                        most: 4 * MINUTE,
                    }),
                },
                Tip {
                    what: What::Place("mac".into()),
                    jobs: vec![JobAt(1)],
                    saves: Err("no record".into()),
                },
            ])),
            logs: Share { read: 2, of: 3 },
            again: vec![Again {
                what: "Install".into(),
                jobs: vec!["one".into(), "two 2 times".into()],
                cost: Ok(34_000_000),
            }],
            records: Share { read: 2, of: 2 },
        }
    }

    fn page(change: impl FnOnce(&mut Advice)) -> String {
        let mut r = report(vec![job("one", Outcome::Passed), job("two", Outcome::Passed)]);
        let mut a = advice();
        change(&mut a);
        r.advice = Ok(a);
        read(&section(&r))
    }

    #[test]
    fn each_advice_says_what_who_and_how_much() {
        let expected = "To be faster next time\n\
            Each for itself, worked out from the times of this run.\n\
            Had building a 08324d2e91 been over before the run began, the run would have ended 2.0 min to 4.0 min earlier. 2 jobs did it or waited for it.\n\
            With one more job at a time on mac, how much earlier the run would have ended is not known: no record. two waited for a place there, and the machine had room all that time.\n\
            Logs looked at: 2 of 3.\n\
            Done more than once\n\
            The same step or result, from the same input.\n\
            Install, in one, two 2 times. All but the longest took together: 34 s.\n\
            Records compared: 2 of 2.";
        assert_eq!(page(|_| ()), expected);
    }

    #[test]
    fn a_machine_of_which_nobody_knows_whether_it_had_room_is_no_tip() {
        let text = page(|a| a.faster.as_mut().unwrap().as_mut().unwrap()[1].what = What::PlaceNotKnown("mac".into()));
        let expected = "two waited for a place on mac. Whether it had room for one more job all that time is not known: no record.\n";
        assert!(text.contains(expected) && !text.contains("one more job at a time"), "{text}");
    }

    #[test]
    fn nothing_found_says_what_was_looked_at_and_nothing_read_is_not_nothing_found() {
        let none = page(|a| (a.faster, a.again) = (Some(Ok(Vec::new())), Vec::new()));
        assert!(none.contains("on a machine with room. Logs looked at: 2 of 3."), "{none}");
        assert!(none.contains("Nothing was found. Records compared: 2 of 2."), "{none}");
        for (of, why) in [
            (3, "none of the jobs' records could be read"),
            (0, "no job of this run kept a record"),
        ] {
            let unread = page(|a| (a.again, a.records) = (Vec::new(), Share { read: 0, of }));
            let said = format!("Whether something was done more than once is not known: {why}");
            assert!(unread.replace("&#39;", "'").contains(&said), "{unread}");
        }
    }

    #[test]
    fn a_red_run_has_no_advice_for_its_speed_and_an_open_one_no_section() {
        let red = page(|a| a.faster = None);
        assert!(!red.contains("To be faster") && red.contains("Done more than once"), "{red}");
        let unknown = page(|a| a.faster = Some(Err("its needs are missing".into())));
        assert!(unknown.contains("What would have made it shorter is not known: its needs are missing"));
        let mut open = report(vec![job("one", Outcome::Open)]);
        open.advice = Ok(advice());
        assert_eq!(read(&section(&open)), "");
    }

    #[test]
    fn a_long_list_is_cut_and_says_how_much_is_left() {
        let long = page(|a| a.again = vec![a.again[0].clone(); MOST + 2]);
        assert_eq!(long.matches("Install, in").count(), MOST);
        assert!(long.contains("And 2 more."), "{long}");
    }
}
