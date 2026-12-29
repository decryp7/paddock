use super::super::sample::{drawn, job, read, report};
use super::*;
use crate::runs::report::{BusyShare, CacheUse, JobAt, Outcome, Quiet};
use crate::shown::Known;

const S: i64 = 1_000_000;

fn a_curve() -> Curve {
    Curve {
        machine: "runner-1".into(),
        from: 0,
        to: 40 * S,
        every: 10 * S,
        busy: vec![Some(400), None, Some(800), Some(0)],
        most: 790,
        all: Ok(800),
    }
}

fn a_did() -> Used {
    Used {
        own: Ok(Some(390)),
        busy: Ok(Some(BusyShare { all: 1250, seen: 90 * S })),
        least_free: Ok(Some(8 << 30)),
        quiet: Ok(Some(Quiet {
            long: 90 * S,
            step: "Tests".into(),
        })),
        programs: Ok(vec![
            Program {
                name: "rustc".into(),
                count: 1200,
                took: Ok(600 * S),
            },
            Program {
                name: "node".into(),
                count: 1,
                took: Ok(5 * S),
            },
            Program {
                name: "other".into(),
                count: 62,
                took: Err("reading failed".into()),
            },
        ]),
        cache: Ok(Some(CacheUse {
            hits: 98,
            misses: 2,
            refused: Some(5),
        })),
        killed: None,
    }
}

fn said_of(did: Known<Used>) -> Vec<String> {
    lines(&JobLoad { job: JobAt(0), did }).iter().map(read).collect()
}

fn load(did: Vec<Known<Used>>) -> Load {
    Load {
        machines: Ok(Vec::new()),
        jobs: did.into_iter().enumerate().map(|(n, did)| JobLoad { job: JobAt(n), did }).collect(),
        warnings: Vec::new(),
        in_code: 0,
        in_code_by: Vec::new(),
    }
}

fn a_run(load: Load) -> Report {
    let names = ["a", "b", "c", "d", "e", "f"];
    let mut r = report(names.map(|n| job(n, Outcome::Passed)).into());
    r.load = Ok(load);
    r
}

#[test]
fn the_curve_is_as_high_as_the_machine_is_busy() {
    let html = drawn(&curve(&a_curve(), "left:0%;width:50%"));
    let points = "polygon(0% 100%,0.00% 100%,0.00% 50%,25.00% 50%,25.00% 100%,50.00% 100%,50.00% 0%,75.00% 0%,75.00% 100%,100.00% 100%,100.00% 100%)";
    assert_eq!(
        html.trim(),
        format!("<i class=\"bar busy\" style=\"left:0%;width:50%;clip-path:{points}\"></i>")
    );
    assert_eq!(read(&most(&a_curve())), "up to 7.9 of 8");
    // The last value stands for less time than the others
    let short = Curve { to: 35 * S, ..a_curve() };
    assert!(
        drawn(&curve(&short, "")).contains(",85.71% 100%,100.00% 100%,"),
        "{}",
        drawn(&curve(&short, ""))
    );
    let nobody = Curve {
        all: Err("not said".into()),
        ..a_curve()
    };
    assert_eq!(read(&most(&nobody)), "up to 7.9; how many it has is not known: not said");
}

#[test]
fn a_job_says_what_its_programs_did() {
    assert_eq!(
        said_of(Ok(a_did())),
        [
            "Its programs used 3.9 processors on average.",
            "With everything on it, the machine had 12 busy. This was looked at for 1.5 min.",
            "At least 8.0 GiB of memory stayed free.",
            "For 1.5 min nothing moved in the step Tests: no output, no processor time, nothing read or written.",
            "The most processor time, with what they started: rustc (1,200 times) 10.0 min, node (1 time) 5 s. Without a time: programs of other names (62 times, reading failed).",
            "98 of 100 compiler results came from the cache. 5 more can&#39;t be kept in a cache.",
        ]
    );
    assert_eq!(said_of(Err("lost".into())), ["What its programs did is not known: lost"]);
}

#[test]
fn what_nobody_knows_of_the_programs_is_said() {
    let no = || "torn".into();
    let blind = Used {
        own: Err(no()),
        busy: Err("no reading says it".into()),
        least_free: Err(no()),
        quiet: Err(no()),
        programs: Err(no()),
        cache: Ok(Some(CacheUse {
            hits: 1,
            misses: 0,
            refused: None,
        })),
        killed: Some("the system ended 2 programs of it".into()),
    };
    assert_eq!(
        said_of(Ok(blind.clone())),
        [
            "the system ended 2 programs of it",
            "How many processors it used is not known: torn",
            "How busy the machine was is not known: no reading says it",
            "How much memory stayed free is not known: torn",
            "The longest time in which nothing moved is not known: torn",
            "Which programs took the most processor time is not known: torn",
            "1 of 1 compiler results came from the cache. How many can&#39;t be kept in a cache was not counted.",
        ]
    );
    // One reason for all of it stands once.
    let nothing = Used { busy: Err(no()), ..blind };
    assert_eq!(
        said_of(Ok(nothing)),
        [
            "the system ended 2 programs of it",
            "What its programs did is not known: torn",
            "1 of 1 compiler results came from the cache. How many can&#39;t be kept in a cache was not counted.",
        ]
    );
}

#[test]
fn what_is_as_usual_takes_no_line() {
    let plain = Used {
        quiet: Ok(None),
        programs: Ok(Vec::new()),
        cache: Ok(Some(CacheUse {
            hits: 0,
            misses: 0,
            refused: Some(0),
        })),
        ..a_did()
    };
    assert_eq!(said_of(Ok(plain.clone())).len(), 3);
    let short = Used {
        own: Ok(None),
        busy: Ok(None),
        least_free: Ok(None),
        ..plain.clone()
    };
    assert_eq!(said_of(Ok(short)), ["Its steps were too short to look how busy the machine was."]);
    let refused = Used {
        cache: Ok(Some(CacheUse {
            hits: 0,
            misses: 0,
            refused: Some(7),
        })),
        quiet: Ok(Some(Quiet {
            long: QUIET - 1,
            step: "Tests".into(),
        })),
        ..plain
    };
    let said = said_of(Ok(refused));
    assert_eq!(
        said[3..],
        ["The compile cache was asked 7 times, always for something that it can&#39;t keep."]
    );
}

#[test]
fn the_head_says_how_much_came_from_the_cache() {
    let with = |hits, misses| {
        Ok(Used {
            cache: Ok(Some(CacheUse {
                hits,
                misses,
                refused: None,
            })),
            ..a_did()
        })
    };
    let said = |did| reused(&a_run(load(did))).map(|(n, of)| (read(&n), read(&of)));
    let two = said(vec![with(999, 1), with(0, 0), Err("lost".into())]);
    assert_eq!(
        two,
        Some((
            "99 %".into(),
            "of what 1 job could take from the compile cache came from it; of 1 job it is not known".into()
        ))
    );
    let lost = Used {
        cache: Err("the job kept no numbers of it".into()),
        ..a_did()
    };
    let (_, of) = said(vec![with(5, 5), Ok(lost)]).unwrap();
    assert!(of.ends_with("; of 1 job it is not known"), "{of}");
    assert_eq!(said(vec![with(0, 0)]), None, "nobody asked it");
    let mut r = a_run(load(Vec::new()));
    r.load = Err("not in this report".into());
    assert_eq!(reused(&r).map(|_| ()), None);
    assert!(read(&warnings(&r)).contains("what the jobs warned of is not known: not in this report"));
}

#[test]
fn a_helper_that_did_not_work_stands_before_the_other_warnings() {
    let warned = |text: &'static str, times, jobs: usize, helper| Warned {
        text: text.into(),
        times,
        differs: times > 1,
        jobs: (0..jobs).map(JobAt).collect(),
        helper,
    };
    let mut of = load(Vec::new());
    assert_eq!(read(&warnings(&a_run(of.clone()))), "", "nothing to say");
    of.warnings = vec![warned("the cache <b> is gone", 7, 6, true), warned("old image", 1, 1, false)];
    of.in_code = 2;
    of.in_code_by = vec![JobAt(2)];
    let run = a_run(of.clone());
    assert_eq!(
        read(&warnings(&run)),
        "Warnings\nThey did not stop the run.\nA helper that makes runs faster did not work. That makes no test wrong, only the run slower. \
         What it did stands in the job&#39;s log:\n\
         the cache &lt;b&gt; is gone (7 times, also with other numbers) · a, b, c, d and 2 more\n1 different warning\nold image · a\n\
         Our checks of the source code also gave 2 warnings about places in it. The list is in the log of c."
    );
    of.warnings = (0..MOST + 3).map(|_| warned("w", 1, 1, true)).collect();
    of.in_code = 0;
    let many = read(&warnings(&a_run(of)));
    assert_eq!(many.matches("w · a").count(), MOST);
    assert!(many.ends_with("3 warnings are not shown."), "{many}");
}
