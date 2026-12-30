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

/// The page with its times in UTC.
fn page(report: &Report) -> String {
    super::page(report, Clock::UTC)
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
            longest_took: Ok(None),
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
    assert_eq!(said(&open), "Running for 15.0 min, 2 of 3 jobs done.");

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
        name: crate::land::Step::MergeMain.name().into(),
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
    assert!(
        read(&chain::section(&r)).ends_with(
            "The landing took 2.0 min more: 1.0 min before the run was made, and 1.0 min after its end, to check the results and to put the \
             branch on main."
        ),
        "10 min of the run and 2 of the landing are the 12 of the sentence"
    );
    let mut late = r.clone();
    late.here = Here::Landing {
        end: LandingEnd::Landed(TEN + 660 * S),
        steps: Vec::new(),
        gaps: Vec::new(),
    };
    let text = read(&chain::section(&late));
    assert!(
        text.contains("The landing took 1.0 min more: 1.0 min after its end, to check"),
        "{text}"
    );
    let body = whole(&r);
    assert!(
        body.contains("This machine") && body.contains("Merge main into the branch"),
        "{body}"
    );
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
fn a_run_has_the_sign_of_a_warning_only_for_tests_that_are_news() {
    let page_of = |all: &[Known<Before>]| {
        let mut r = green();
        let test = |before: &Known<Before>| BlindTest {
            what: "a_test".into(),
            why: "no server".into(),
            places: Places { looked: 0, blind: 1 },
            before: before.clone(),
        };
        r.not_measured.as_mut().unwrap().blind.push(Blind {
            job: JobAt(1),
            tests: all.iter().map(test).collect(),
            maybe_more: Vec::new(),
        });
        let body = whole(&r);
        assert!(body.contains("no server"), "each is named below: {body}");
        let warns = body.contains("class=\"big c-notmeasured\"");
        assert_ne!(warns, body.contains("big c-passed"), "{body}");
        (warns, read(&head::section(&r, 0)))
    };
    let (also, new) = (|| Ok(Before::Also(6)), || Ok(Before::NotNamed(6)));
    let unknown = || Err("no earlier run has a page yet".into());
    let passed = "Finished in 10.0 min. Passed. tests decided the end.".to_string();
    assert_eq!(page_of(&[also(), also()]), (false, passed));
    let head = "Finished in 10.0 min. Passed, ";
    let of = "could not check what they are for. tests decided the end.";
    assert_eq!(
        page_of(&[also(), new()]),
        (
            true,
            format!(
                "{head}1 test could not check what it is for. tests decided the end.\nIn run 6, 1 of these tests could, or did not run there."
            )
        )
    );
    let there = Places { looked: 1, blind: 1 };
    let less = Ok(Before::Better((6, there)));
    let other = Ok(Before::OtherReason((6, "no colour".into())));
    assert_eq!(
        page_of(&[less.clone(), other, less]),
        (
            true,
            format!(
                "{head}3 tests {of}\nIn run 6, 2 of these tests could look in more places, or could not in fewer.\n\
                 In run 6, 1 of these tests could not for another reason."
            )
        )
    );
    assert_eq!(
        page_of(&[new(), unknown(), unknown(), unknown()]),
        (
            true,
            format!(
                "{head}4 tests {of}\nIn run 6, 1 of these tests could, or did not run there.\n\
                 Whether 3 of these tests could before is not known: no earlier run has a page yet"
            )
        )
    );
}

#[test]
fn the_chain_says_why_each_job_began_when_it_did_and_what_it_waited_for() {
    let text = read(&chain::section(&green()));
    assert_eq!(
        text,
        "What decided the end time\nEach job had to wait for the one before it, and its time counts from the end of that one.\n1\n2\n1\nplan · 1:00The first one.\n2\n\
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

/// Each section stands there with its reason when nobody could read it. The head counts those about the ending, the time and the failures.
#[test]
fn a_section_that_could_not_be_read_says_so_in_its_place() {
    let mut r = green();
    let counted = |r: &Report| {
        let body = whole(r);
        let (_, after) = body.split_once("<main>").unwrap();
        after
            .split_once(" of the answers")
            .map(|(before, _)| before.rsplit_once('>').unwrap().1.to_string())
    };
    r.repeat = Err("no-repeat".into());
    r.jobs[2].started = Err("no-start".into());
    assert_eq!(counted(&r), None, "how to repeat it, and one job beside the way to the end");
    r.chain = Err("no-chain".into());
    assert_eq!(counted(&r).as_deref(), Some("1"));
    r.time = Err("no-time".into());
    r.failures = Err("no-failures".into());
    r.not_measured = Err("no-list".into());
    assert_eq!(counted(&r).as_deref(), Some("4"));
    let body = whole(&r);
    for why in ["no-chain", "no-time", "no-failures", "no-list", "no-repeat", "no-start"] {
        assert!(body.contains(&format!("{NOT_KNOWN}: <bdi>{why}</bdi>")), "{why}: {body}");
    }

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
    assert_eq!(page.matches("<script").count(), 1, "the page's own: {page}");
    assert!(!page.contains("href=\"javascript"), "{page}");
    assert_eq!(page.matches("</head>").count(), 1);
}

/// The browser runs the script only when its text and this number fit together, and a page without its tools looks whole.
#[test]
fn the_script_is_the_one_that_the_page_allows_and_finds_what_it_looks_for() {
    use sha2::Digest as _;
    let script = super::FRAME.script.unwrap();
    let real = crate::ci_old_versions::base64(&sha2::Sha256::digest(script.text));
    assert_eq!(
        script.sha256, real,
        "src/runs/page.js was changed: try find, the filters and zoom by hand in a browser, for no test does that; then write this number into page/mod.rs"
    );
    for never in ["innerHTML", "eval", "http", "fetch", "</", "<!--"] {
        assert!(!script.text.contains(never), "{never}");
    }
    let mut r = green();
    r.jobs[1].outcome = Outcome::Failed;
    r.jobs[1].steps.push(Step {
        name: "Build it".into(),
        outcome: Outcome::Passed,
        started: Ok(Some(TEN + 200 * S)),
        ended: Ok(Some(TEN + 210 * S)),
    });
    let body = whole(&r);
    for class in [
        "zone", "chart", "lanes", "row", "step", "x", "ico", "no", "axis", "lay", "trk", "bar",
    ] {
        assert!(script.text.contains(&format!(".{class}")), "the script reads {class}");
        let there = body
            .split("class=\"")
            .skip(1)
            .any(|t| t.split('"').next().unwrap().split(' ').any(|c| c == class));
        assert!(there, "the page has no {class}");
    }
    assert!(body.contains("data-of=\"1798624800000 1798625400000\""), "{body}");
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

/// The row that `name` stands in, up to the next one.
fn row_of(html: &str, name: &str) -> String {
    let at = html.find(name).unwrap_or_else(|| panic!("no {name} in {html}"));
    let from = html[..at].rfind("ln").unwrap_or(0);
    let ends = ["\"ln", "\"key"].map(|end| html[at..].find(end));
    let to = ends.into_iter().flatten().min().map_or(html.len(), |n| at + n);
    html[from..to].to_string()
}

fn chart(r: &Report) -> String {
    super::sample::drawn(&timeline::section(r, Clock::UTC, MOST))
}

#[test]
fn a_run_that_still_goes_is_drawn_up_to_now_with_an_open_end() {
    let mut r = green();
    let step = Step {
        name: "Build it".into(),
        outcome: Outcome::Open,
        started: Ok(Some(TEN + 700 * S)),
        ended: Ok(None),
    };
    let open = &mut r.jobs[1];
    (open.outcome, open.ended, open.steps) = (Outcome::Open, Ok(None), vec![step]);
    let html = chart(&r);
    // The clock goes to 900 s, when the page was made: the step has the last 200 of them.
    let row = row_of(&html, "Build it");
    assert!(row.contains("left:77.77%;width:22.23%") && row.contains("bar o"), "{row}");
    assert!(row_of(&html, ">tests<").contains(" o "), "{html}");
    assert!(
        html.contains("still goes on") && !chart(&green()).contains("still goes on"),
        "the key says it when it is there"
    );
    let body = whole(&r);
    assert!(body.contains("<dt>so far, since <time"), "{body}");
    assert!(body.contains("The run is not over yet, so nothing has decided its end."), "{body}");
    let marks = |body: &str| body.matches(NOT_KNOWN).count();
    assert_eq!(marks(&body), marks(&whole(&green())), "what comes later is no gap: {body}");
}

#[test]
fn a_wait_without_an_end_leaves_only_a_most_for_the_work() {
    let mut r = green();
    r.jobs[1].waits.as_mut().unwrap()[0].to = Err("no line says when it ended".into());
    let html = chart(&r);
    let row = row_of(&html, ">tests<");
    assert!(row.contains("at most 8:50") && row.contains(NOT_KNOWN), "{row}");
    // From 100 s to 600 s of the 600 that the clock has
    assert!(row.contains("bar u\" style=\"left:16.66%;width:83.34%"), "{row}");
    assert!(html.contains("not known which"), "{html}");
    r.jobs[1].waits = Err("no log".into());
    let html = chart(&r);
    let row = row_of(&html, ">tests<");
    assert!(
        row.contains("at most 8:50") && row.contains(NOT_KNOWN) && !row.contains("bar u"),
        "{row}"
    );
}

#[test]
fn the_landings_wait_for_the_run_is_drawn_as_a_wait() {
    let mut r = green();
    let step = |of: crate::land::Step, from: i64, to: i64| Step {
        name: of.name().into(),
        outcome: Outcome::Passed,
        started: Ok(Some(TEN + from * S)),
        ended: Ok(Some(TEN + to * S)),
    };
    r.here = Here::Landing {
        end: LandingEnd::Landed(TEN + 660 * S),
        steps: vec![step(crate::land::Step::Wait, 0, 620), step(crate::land::Step::PushMain, 620, 660)],
        gaps: Vec::new(),
    };
    let html = chart(&r);
    assert_eq!(html.matches("class=\"axis\"").count(), 1, "the landing and the run on one clock");
    let (wait, push) = (row_of(&html, "Wait for the run"), row_of(&html, "Put the branch on main"));
    assert!(wait.contains("bar w") && wait.contains("10:20"), "{wait}");
    assert!(!push.contains("bar w") && push.contains("0:40"), "{push}");
}

/// Run 13718: it was over at 17:42, and the landing that used it began at 17:51. The minutes between them are nobody's work.
#[test]
fn a_landing_that_uses_a_green_run_again_counts_from_its_own_beginning() {
    let mut r = green();
    let step = |of: crate::land::Step, from: i64, to: i64| Step {
        name: of.name().into(),
        outcome: Outcome::Passed,
        started: Ok(Some(TEN + from * S)),
        ended: Ok(Some(TEN + to * S)),
    };
    r.here = Here::Landing {
        end: LandingEnd::Landed(TEN + 1410 * S),
        steps: vec![
            step(crate::land::Step::PushCheck, 1140, 1380),
            step(crate::land::Step::PushMain, 1380, 1410),
        ],
        gaps: Vec::new(),
    };
    assert_eq!(
        sentence(&r).as_str(),
        "Landed in 4.5 min with a run that was green already, all passed. tests decided the end."
    );
    let text = read(&chain::section(&r));
    assert!(
        text.ends_with(
            "The landing began 9.0 min after this run had ended, and used it because it was green. It took 4.5 min, to check the results and \
             to put the branch on main."
        ),
        "{text}"
    );
    let html = chart(&r);
    // The run keeps its ten minutes, and the landing has four and a half of its own.
    assert!(row_of(&html, ">tests<").contains("left:26.66%;width:73.34%"), "{html}");
    assert_eq!(html.matches("class=\"axis\"").count(), 2, "{html}");
    let push = row_of(&html, "Put the branch on main");
    assert!(push.contains("left:88.88%;width:11.12%"), "{push}");
    // One that began while the run went on waited for it.
    let Here::Landing { steps, .. } = &mut r.here else { unreachable!() };
    steps[0].started = Ok(Some(TEN + 599 * S));
    assert!(
        sentence(&r).as_str().starts_with("Landed in 23.5 min, all passed."),
        "{}",
        sentence(&r)
    );
}

/// Run 12891: a round of what had failed before.
#[test]
fn a_round_of_the_failed_jobs_says_that_it_was_one() {
    let mut r = green();
    r.run.asked = Asked::FailedOf(12890);
    (r.jobs[2].outcome, r.jobs[2].ended) = (Outcome::DidNotRun(Ok("left out".into())), Ok(None));
    let body = whole(&r);
    assert!(
        body.contains("Finished in 10.0 min. 2 jobs passed, 1 was left out. tests decided the end.")
            && body.contains("It ran only what had failed in run 12890.")
            && !body.contains("big c-passed"),
        "{body}"
    );
}

/// What waits for its turn is told from what hangs.
#[test]
fn a_step_that_has_not_begun_says_so() {
    let mut r = green();
    let step = Step {
        name: "Build it".into(),
        outcome: Outcome::Open,
        started: Ok(None),
        ended: Ok(None),
    };
    let open = &mut r.jobs[1];
    (open.outcome, open.ended, open.steps) = (Outcome::Open, Ok(None), vec![step]);
    let html = chart(&r);
    assert!(row_of(&html, "Build it").contains("Not begun yet"), "{html}");
    assert!(html.contains("Not over yet."), "the job itself has begun: {html}");
}

#[test]
fn a_wait_that_has_no_known_end_is_told_in_whole_sentences() {
    let mut r = green();
    let wait = &mut r.jobs[1].waits.as_mut().unwrap()[0];
    wait.to = Err("no-end".into());
    let WaitedFor::Other(work) = &mut wait.on else { unreachable!() };
    work.held_by = Err("no-name".into());
    let row = read(&timeline::section(&r, Clock::UTC, MOST));
    assert!(
        row.contains("It began to wait at 10:01:40 for another job that was building our tool. Until when is not known: no-end."),
        "{row}"
    );
    let text = read(&chain::section(&r));
    assert!(
        text.ends_with(
            "It waited while another job was building our tool. Which job that was is not known: no-name. How long is not known: no-end."
        ),
        "{text}"
    );
}

#[test]
fn one_job_alone_is_no_chain() {
    let mut r = green();
    let several = "Each job had to wait";
    assert!(read(&chain::section(&r)).contains(several));
    r.chain.as_mut().unwrap().links.truncate(1);
    assert!(!read(&chain::section(&r)).contains(several));
}

#[test]
fn a_failed_job_has_a_red_bar() {
    let mut r = green();
    r.jobs[1].outcome = Outcome::Failed;
    let html = chart(&r);
    let red = |name: &str| row_of(&html, name).contains("bar bad");
    assert_eq!([">tests<", ">plan<", ">lint<"].map(red), [true, false, false], "{html}");
}

#[test]
fn the_head_says_how_it_stands_with_the_landing() {
    let mut r = green();
    let mut said = |end| {
        let gap = Gap {
            what: "other steps of the landing".into(),
            why: crate::shown::safe(&paddock_run::mask::Secrets::default(), &crate::runs::landing_events::did_more(2)),
        };
        r.here = Here::Landing {
            end,
            steps: Vec::new(),
            gaps: vec![gap],
        };
        whole(&r)
    };
    let body = said(LandingEnd::Goes);
    assert!(body.contains("Its landing still goes on."), "{body}");
    assert!(body.contains("2 lines of its events cannot be read"), "{body}");
    let body = said(LandingEnd::NotKnown("cut-off".into()));
    assert!(
        body.contains(&format!("Whether it landed is {NOT_KNOWN}: <bdi>cut-off</bdi>")),
        "{body}"
    );
    let body = said(LandingEnd::WentOn(8));
    assert!(
        body.contains("Finished in 10.0 min") && body.contains("The landing went on with run 8"),
        "{body}"
    );
}

#[test]
fn a_run_with_too_many_steps_says_that_some_are_left_out() {
    const LEFT_OUT: &str = "some steps are left out here";
    let mut r = green();
    assert!(!whole(&r).contains(LEFT_OUT));
    let step = |n: i64| Step {
        name: "a step".into(),
        outcome: Outcome::Passed,
        started: Ok(Some(TEN + n * S)),
        ended: Ok(Some(TEN + (n + 5) * S)),
    };
    for job in &mut r.jobs {
        job.steps = (0..5000).map(step).collect();
    }
    assert!(whole(&r).contains(LEFT_OUT));
}

/// A job that never became its variants still has the workflow's own words in its name. The file for programs keeps them.
#[test]
fn a_job_without_its_variants_is_called_by_its_plain_name() {
    let of = |name: &'static str| head::name_of(&job(name, Outcome::Passed)).as_str().to_string();
    assert_eq!(of("app ${{ matrix.app }} (${{ matrix.os }})"), "app (all its variants)");
    assert_eq!(of("crate (${{ matrix.os }}${{ matrix.part_label }})"), "crate (all its variants)");
    assert_eq!(of("crate (windows-latest)"), "crate (windows-latest)");
    assert_eq!(of("${{ matrix.app }}"), "${{ matrix.app }}");
}

/// Whoever opens the page of a run on their own machine reads the times there; a program still reads the moment itself.
#[test]
fn a_page_shows_its_times_by_the_clock_it_is_given_and_says_which() {
    let mut r = green();
    r.run.created = Ok(TEN + 15 * 3600 * S);
    r.run.as_of = TEN + 15 * 3600 * S;
    let clock = |hours, minutes| Clock(Offset::from_seconds(hours * 3600 + minutes * 60).unwrap());
    let day = |clock| read(&head::top(&r, clock));
    assert!(day(Clock::UTC).contains("2026-12-31") && day(clock(-3, 0)).contains("2026-12-30"));
    let foot = |clock| read(&head::foot(&r, clock));
    for (clock, want) in [
        (Clock::UTC, "01:00:00 UTC."),
        (clock(8, 0), "09:00:00 UTC+8."),
        (clock(5, 45), "06:45:00 UTC+5:45."),
        (clock(-3, -30), "21:30:00 UTC-3:30."),
    ] {
        assert!(foot(clock).contains(want), "{want}: {}", foot(clock));
    }
    let html = super::sample::drawn(&timeline::section(&green(), clock(8, 0), MOST));
    assert!(
        html.contains("Times are <span class=\"zone\">UTC+8</span>.")
            && html.contains(r#"<time datetime="2026-12-30T10:02:00Z">18:02</time>"#),
        "{html}"
    );
    // The zone's distance at the run's beginning holds for the whole page.
    let zone = jiff::tz::TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
    assert_eq!(Clock::at(&zone, TEN), clock(1, 0));
    assert_eq!(Clock::at(&zone, TEN - 180 * 24 * 3600 * S), clock(2, 0));
}

/// How busy a machine was stands above its jobs, what a job's programs did among its own lines, and the page says what a gap means.
#[test]
fn the_page_shows_how_busy_the_machines_were_and_what_the_jobs_did() {
    let mut r = green();
    let words = [
        "Busy processors",
        "up to 7 of 8",
        "nobody looked",
        "Its steps were too short to look",
        "came from it",
        "They did not stop the run.",
    ];
    let seen = |r: &Report| words.map(|w| whole(r).contains(w));
    r.load = Ok(Load {
        machines: Ok(Vec::new()),
        jobs: Vec::new(),
        warnings: Vec::new(),
        in_code: 0,
        in_code_by: Vec::new(),
    });
    assert_eq!(seen(&r), [false; 6], "control");
    r.load = Ok(Load {
        machines: Ok(vec![Curve {
            machine: "windows".into(),
            from: TEN,
            to: TEN + 600 * S,
            every: 300 * S,
            busy: vec![Some(500), None],
            most: 700,
            all: Ok(800),
        }]),
        jobs: vec![JobLoad {
            job: JobAt(1),
            did: Ok(Used {
                own: Ok(None),
                busy: Ok(None),
                least_free: Ok(None),
                quiet: Ok(None),
                programs: Ok(Vec::new()),
                cache: Ok(Some(CacheUse {
                    hits: 3,
                    misses: 1,
                    refused: Some(0),
                })),
                killed: None,
            }),
        }],
        warnings: vec![Warned {
            text: "old image".into(),
            times: 1,
            jobs: vec![JobAt(1)],
            differs: false,
            helper: false,
        }],
        in_code: 0,
        in_code_by: Vec::new(),
    });
    assert_eq!(seen(&r), [true; 6]);
    let page = whole(&r);
    assert_eq!(page.matches("bar busy").count(), 1, "one machine has readings");
    let (before, after) = page.split_once("bar busy").unwrap();
    assert!(before.contains("windows") && after.contains("tests"), "{page}");
    let job = page.split("<details class=\"row\">").find(|row| row.contains(words[3])).unwrap();
    assert!(job.contains("tests"), "{job}");
}

/// Nobody knows why such a job did not run. Of a step that is always so, and a sign at each would hide the job.
#[test]
fn a_job_that_nobody_can_explain_has_the_sign_for_it_and_its_steps_have_not() {
    let mut r = green();
    let left_out = || Outcome::DidNotRun(Err("not said".into()));
    let signs = |r: &Report| whole(r).matches("ico c-unknown").count();
    r.jobs[1].steps.push(Step {
        name: "Build it".into(),
        outcome: left_out(),
        started: Ok(None),
        ended: Ok(None),
    });
    assert_eq!(signs(&r), 0);
    assert!(whole(&r).contains("ico c-skipped"), "control");
    r.jobs[1].outcome = left_out();
    assert_eq!(signs(&r), 1);
}
