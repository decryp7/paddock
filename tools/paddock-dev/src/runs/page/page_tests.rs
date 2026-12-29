use super::super::report::*;
use super::sample::{job, read, report};
use super::*;
use crate::ci_runs::role::Role;

const S: Micros = 1_000_000;
/// 30 December 2026, 10:00:00.
const TEN: Micros = 1_798_624_800 * S;

/// A job of the machine `on` from `from` to `to`, in seconds after ten.
fn ran(name: &'static str, on: &'static str, from: i64, to: i64) -> Job {
    let machine = Machine {
        name: on.into(),
        labels: vec![on.into()],
    };
    Job {
        machine: Ok(Some(machine)),
        created: Ok(TEN),
        started: Ok(Some(TEN + from * S)),
        ended: Ok(Some(TEN + to * S)),
        ..job(name, Outcome::Passed)
    }
}

/// Two jobs behind each other, and one beside the second.
fn green() -> Report {
    let mut test = ran("tests", "windows", 70, 600);
    test.needs = Ok(vec![JobAt(0)]);
    test.waits = Ok(vec![Wait {
        from: TEN + 100 * S,
        to: Ok(TEN + 160 * S),
        on: WaitedFor::Other(OtherWork {
            what: "building our tool".into(),
            held_by: Ok(Holder::Job(JobAt(2))),
        }),
    }]);
    let mut beside = ran("lint", "linux", 60, 90);
    beside.needs = Ok(vec![JobAt(0)]);
    let mut r = report(vec![ran("plan", "linux", 0, 60), test, beside]);
    r.run.created = Ok(TEN);
    r.run.as_of = TEN + 900 * S;
    r.chain = Ok(Chain {
        links: vec![
            Link {
                job: JobAt(0),
                cause: Cause::First,
            },
            Link {
                job: JobAt(1),
                cause: Cause::Needed(JobAt(0)),
            },
        ],
        ran_on: 0,
    });
    r.time = Ok(Time {
        length: 600 * S,
        parts: vec![TimePart {
            kind: Kind::Work("test".into()),
            took: 600 * S,
            longest_step: None,
        }],
    });
    r
}

fn whole(r: &Report) -> String {
    let page = page(r);
    let (_, body) = page.split_once("<body>").unwrap();
    body.into()
}

#[test]
fn the_sentence_says_how_it_ended_after_how_long_and_who_decided_it() {
    let said = |r: &Report| sentence(r).as_str().to_string();
    assert_eq!(said(&green()), "Finished in 10.0 min, all passed. tests decided the end.");

    let mut red = green();
    red.jobs[1].outcome = Outcome::Failed;
    assert_eq!(said(&red), "Failed after 10.0 min. tests failed.");
    red.jobs[2].outcome = Outcome::Failed;
    assert_eq!(said(&red), "Failed after 10.0 min. tests failed first, 2 jobs in all.");

    let mut open = green();
    open.jobs[2].outcome = Outcome::Open;
    assert_eq!(said(&open), "Not over yet.");

    let mut lost = green();
    lost.jobs[2].outcome = Outcome::NotKnown("the server says nothing".into());
    assert_eq!(said(&lost), "Finished in 10.0 min. How it ended is not known.");

    let mut cut = green();
    cut.jobs[2].outcome = Outcome::Cancelled;
    assert_eq!(said(&cut), "Cancelled after 10.0 min.");

    let mut unread = green();
    unread.run.created = Err("the server gave no time".into());
    assert_eq!(
        said(&unread),
        "Finished, and how long it took is not known, all passed. tests decided the end."
    );
}

#[test]
fn a_landing_counts_from_its_first_step_until_main_moved() {
    let mut r = green();
    let step = Step {
        name: "merge main".into(),
        outcome: Outcome::Passed,
        started: Ok(Some(TEN - 60 * S)),
        ended: Ok(Some(TEN - 30 * S)),
    };
    r.here = Here::Landing {
        end: LandingEnd::Landed(TEN + 660 * S),
        steps: vec![step],
        gaps: Vec::new(),
    };
    assert_eq!(sentence(&r).as_str(), "Landed in 12.0 min, all passed. tests decided the end.");
    let body = whole(&r);
    assert!(body.contains("This machine") && body.contains("merge main"), "{body}");
    assert!(!body.contains("that took under"), "a long step stands open: {body}");
    let Here::Landing { steps, .. } = &mut r.here else { unreachable!() };
    let mut fetch = steps[0].clone();
    fetch.ended = Ok(Some(TEN - 59 * S));
    let mut red = fetch.clone();
    red.outcome = Outcome::Failed;
    steps.extend([fetch, red]);
    assert!(
        whole(&r).contains("1 step that took under 3 s each"),
        "a short one that failed stands open"
    );

    r.here = Here::Landing {
        end: LandingEnd::DidNotLand("main had moved".into()),
        steps: Vec::new(),
        gaps: Vec::new(),
    };
    let body = whole(&r);
    assert!(
        body.contains("Finished in 10.0 min") && body.contains("It did not land: <bdi>main had moved</bdi>"),
        "{body}"
    );
}

#[test]
fn a_run_with_tests_that_could_not_look_has_the_sign_of_a_warning() {
    let mut r = green();
    let test = Gap {
        what: "a_test".into(),
        why: "no server".into(),
    };
    r.not_measured.as_mut().unwrap().blind.push(Blind {
        job: JobAt(1),
        tests: vec![test],
        maybe_more: Vec::new(),
    });
    let body = whole(&r);
    assert!(
        body.contains("Finished in 10.0 min. Passed, 1 test could not look. tests decided the end."),
        "{body}"
    );
    assert!(
        body.contains("class=\"big c-notmeasured\"") && !body.contains("big c-passed"),
        "{body}"
    );
}

#[test]
fn the_chain_says_why_each_job_began_when_it_did_and_what_it_waited_for() {
    let text = read(&chain::section(&green()));
    assert_eq!(
        text,
        "What decided the end time\nEach job had to wait for the one before it.\n1\n2\n1\nplan · 1:00The first one.\n2\n\
         tests · 9:00 (1:10 waiting)It needs plan. It waited 1.0 min while lint was building our tool."
    );
    let html = super::sample::drawn(&chain::section(&green()));
    // 60 s; then 10 s for the machine, 30 s work, 60 s wait, 440 s work.
    let grows: Vec<&str> = html.split("flex-grow:").skip(1).map(|t| t.split('"').next().unwrap()).collect();
    assert_eq!(grows, ["60000", "60000", "540000", "10000", "30000", "60000", "440000"]);
}

#[test]
fn parts_that_do_not_add_up_are_said() {
    let mut r = green();
    assert!(!read(&time::section(&r)).contains("The parts are"));
    r.time.as_mut().unwrap().parts[0].took = 590 * S;
    let text = read(&time::section(&r));
    assert!(text.contains("The parts are 10 s shorter than the whole"), "{text}");
    r.time.as_mut().unwrap().parts[0].took = 610 * S;
    let text = read(&time::section(&r));
    assert!(text.contains("The parts are 10 s longer than the whole"), "{text}");
}

/// Each section stands there with its reason when nobody could read it, and the head counts the marks.
#[test]
fn a_section_that_could_not_be_read_says_so_in_its_place() {
    let mut r = green();
    r.chain = Err("no-chain".into());
    r.time = Err("no-time".into());
    r.failures = Err("no-failures".into());
    r.not_measured = Err("no-list".into());
    r.repeat = Err("no-repeat".into());
    r.jobs[2].started = Err("no-start".into());
    let body = whole(&r);
    for why in ["no-chain", "no-time", "no-failures", "no-list", "no-repeat", "no-start"] {
        assert!(body.contains(&format!("{NOT_KNOWN}: <bdi>{why}</bdi>")), "{why}: {body}");
    }
    let main = body.split_once("<main>").unwrap().1;
    let marks = main.matches(NOT_KNOWN).count();
    let missing = r.not_measured.is_err() && marks > 6;
    assert!(
        missing && body.contains(&format!("{marks} places on this page say that something is not known")),
        "{marks}: {body}"
    );

    r.run.created = Err("no-creation".into());
    let body = whole(&r);
    assert!(body.contains("So nothing has a place in the time."), "{body}");
}

#[test]
fn a_text_from_outside_is_no_markup_anywhere() {
    let mut r = green();
    let evil = "</head><script>alert(1)</script>";
    r.jobs[1].name = evil.into();
    r.jobs[1].url = "javascript:alert(1)".into();
    r.jobs[1].steps.push(Step {
        name: evil.into(),
        outcome: Outcome::Passed,
        started: Ok(Some(TEN + 200 * S)),
        ended: Ok(Some(TEN + 210 * S)),
    });
    r.run.title = Ok(evil.into());
    r.run.git_ref = Ok(evil.into());
    r.run.role = Role::Landing;
    let page = page(&r);
    assert!(!page.contains("<script") && !page.contains("href=\"javascript"), "{page}");
    assert_eq!(page.matches("</head>").count(), 1);
}

/// The largest run that anybody can have still makes a page that a phone opens.
#[test]
fn a_page_never_gets_longer_than_its_limit() {
    const LONG: &str = "a name as long as a name can be, which is what a matrix with many values makes of it, again and again and again";
    let step = |n: i64| Step {
        name: LONG.into(),
        outcome: Outcome::Passed,
        started: Ok(Some(TEN + n * S)),
        ended: Ok(Some(TEN + (n + 1) * S)),
    };
    let jobs = (0..1000).map(|_| {
        let mut j = ran(LONG, "linux", 0, 600);
        j.steps = (0..60).map(step).collect();
        j
    });
    let mut r = green();
    r.jobs = jobs.collect();
    r.chain = Ok(Chain {
        links: (0..1000)
            .map(|n| Link {
                job: JobAt(n),
                cause: Cause::First,
            })
            .collect(),
        ran_on: 0,
    });
    let page = page(&r);
    assert!(page.len() < MOST, "{} bytes", page.len());
    assert!(page.contains("more jobs are not shown"), "the page says what it left out");
    assert!(page.contains("975 more jobs"), "the chain too");
}
