use super::super::super::report::{Counted, LeftOut, Outcome};
use super::super::sample::{job, read, report};
use super::*;
use crate::shown::{Known, Shown};

const NOTHING: &str = "Every test that ran could check what it is for, and nothing is missing.";

fn two_jobs() -> Report {
    report(vec![job("one", Outcome::Passed), job("two", Outcome::Passed)])
}

fn after(change: impl FnOnce(&mut NotMeasured)) -> String {
    let mut report = two_jobs();
    change(report.not_measured.as_mut().unwrap());
    read(&section(&report))
}

fn blinds(n: usize) -> Vec<BlindTest> {
    let better = Places { looked: 1, blind: 1 };
    let befores = [
        Ok(Before::Also(6)),
        Ok(Before::NotNamed(6)),
        Err("no page".into()),
        Ok(Before::Better((6, better))),
        Ok(Before::OtherReason((6, "no colour".into()))),
    ];
    let test = |before: &Known<Before>| BlindTest {
        what: "a test".into(),
        why: "no display".into(),
        places: Places { looked: 0, blind: 2 },
        before: before.clone(),
    };
    befores.iter().cycle().take(n).map(test).collect()
}

fn gaps(n: usize) -> Vec<Gap> {
    let gap = || Gap {
        what: "a test".into(),
        why: "no display".into(),
    };
    (0..n).map(|_| gap()).collect()
}

#[test]
fn that_nothing_is_missing_is_said_only_when_it_is_so() {
    let whole = "Not measured\nThe log was read for every job that ran (2).\nThe list of its steps and programs was read for every job that sends one (2).";
    assert_eq!(after(|_| ()), format!("{whole}\n{NOTHING}"));
    let job = JobAt(1);
    let blind = |tests, why: &[&'static str]| {
        vec![Blind {
            job,
            tests,
            maybe_more: why.iter().map(|w| Shown::from(*w)).collect(),
        }]
    };
    let left_out = |tests| vec![LeftOut { job, tests }];
    let counted = Counted { ran: 1200, left_out: 3 };
    let said = [
        (
            after(|m| m.gaps = gaps(1)),
            "What else is missing on this page (1)\na test: no display",
        ),
        (
            after(|m| m.blind = blind(blinds(5), &[])),
            "two: 5 tests could not check what they are for. They count as passed there.\nWhich, and why (5)\na test: no display (It could not in run 6 either.)\n\
             a test: no display (Run 6 does not name it.)\na test: no display (Whether it could before nobody knows: no page.)\n\
             a test: no display (Here it could look in 0 steps and could not in 2. In run 6 it could look in 1 step and could not in 1.)\n\
             a test: no display (In run 6 it could not either, for another reason: no colour)",
        ),
        (
            after(|m| m.blind = blind(Vec::new(), &["its log was cut"])),
            "two: there may be more of these tests: its log was cut",
        ),
        (
            after(|m| m.left_out = left_out(Ok(counted))),
            "Tests that a job left out (1)\ntwo: 3 tests left out, 1,200 ran",
        ),
        (
            after(|m| m.left_out = left_out(Err("its log was cut".into()))),
            "two: not known: its log was cut",
        ),
        (after(|m| m.logs.read = 1), "The log was read for 1 of 2 jobs that ran."),
        (
            after(|m| m.records.read = 0),
            "The list of its steps and programs was read for 0 of 2 jobs that send one.",
        ),
    ];
    for (text, want) in said {
        assert!(text.contains(want) && !text.contains(NOTHING), "{want}\n{text}");
    }
    // A job that never keeps a record misses none: that is a fact.
    let one = after(|m| m.unrecorded = vec![JobAt(1)]);
    assert!(
        one.contains("every job that sends one (2).\ntwo sends no such list.\n") && one.contains(NOTHING),
        "{one}"
    );
    let both = after(|m| m.unrecorded = vec![JobAt(0), JobAt(1)]);
    assert!(
        both.contains("Jobs that send no such list (2)\none\ntwo") && both.contains(NOTHING),
        "{both}"
    );
    let mut not = two_jobs();
    not.not_measured = Err("nobody looked".into());
    assert_eq!(
        read(&section(&not)),
        "Not measured\nWhat nobody could look at is not known: nobody looked"
    );
}

#[test]
fn a_long_list_is_counted_and_the_section_stays_small() {
    let text = after(|m| m.gaps = gaps(1000));
    assert!(text.contains("(1,000)") && text.contains("940 more are not shown here."), "{text}");
    let mut wide = two_jobs();
    let one = |i: usize| Blind {
        job: JobAt(i % 2),
        tests: blinds(500),
        maybe_more: Vec::new(),
    };
    wide.not_measured.as_mut().unwrap().blind = (0..100).map(one).collect();
    let html = section(&wide);
    assert!(html.len() <= MOST, "{}", html.len());
    assert_eq!(read(&html).matches("500 tests could not check").count(), 100);
}
