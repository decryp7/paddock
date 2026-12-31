use super::checks;
use crate::app::tests::Stage;
use crate::data::Shows;
use crate::dto::{CommandError, ErrorCode};
use dyno_core::anomaly::Evidence;
use dyno_core::diagnosis::{Cause, CauseKind, Diagnosis, Hint, HintLink, Involved, NOT_MEASURED_YET};
use dyno_core::time::Timestamp;
use gpui::TestAppContext;

/// It checks once by itself, keeps the results while the program runs, and leads to the pages that show more.
#[gpui::test]
fn a_check_of_the_agent_shows_and_stays(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.click("why-slow");
    let count = || {
        stage.cx.read(|cx| {
            let checks = cx.global::<checks::Kept>().0.read(cx);
            (checks.known().map_or(0, |all| all.all().count()), checks.is_asking())
        })
    };
    stage.until("the first check ended", || count() == (1, false));
    let headline = stage
        .cx
        .read(|cx| cx.global::<checks::Kept>().0.read(cx).known().unwrap().newest().headline.clone());
    assert!(main.shows(&headline) && !main.shows("why-latest") && !main.shows("Earlier in this session"));
    main.click("dashboard").click("why-slow");
    assert_eq!(count(), (1, false), "it has a result, so it doesn't check again");
    main.click("why-run");
    stage.until("the second check ended", || count() == (2, false));
    assert!(main.shows("Earlier in this session"));
    stage.cx.update(|cx| {
        cx.global::<checks::Kept>().0.clone().update(cx, |c, cx| {
            let second = c.known().unwrap().all().nth(1).cloned();
            c.choose(second.as_ref(), cx);
        })
    });
    stage.cx.run_until_parked();
    assert!(main.shows("This is an earlier result."));
    main.click("why-latest");
    assert!(!main.shows("This is an earlier result."));
    main.click("why-copy");
    let copied = stage.cx.read(|cx| cx.read_from_clipboard()).and_then(|c| c.text()).unwrap();
    assert!(copied.starts_with(&headline), "{copied}");
}

/// Each cause with how sure it is, what was measured, the apps, and what to do or where to look.
#[gpui::test]
fn a_cause_shows_its_numbers_and_leads_on(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.click("why-slow");
    let kept = || stage.cx.read(|cx| cx.global::<checks::Kept>().0.clone());
    let count = || {
        let kept = kept();
        stage.cx.read(|cx| kept.read(cx).known().map_or(0, |all| all.all().count()))
    };
    let came = |found| {
        let kept = kept();
        stage.cx.update(|cx| {
            let found = crate::data::said(found, cx);
            kept.update(cx, |checks, cx| checks.came(found, cx));
        });
        stage.cx.run_until_parked();
    };
    stage.until("the first check ended", || count() == 1);
    let hint = |text: &str, link| Hint { text: text.into(), link };
    came(Ok(Diagnosis {
        at: Timestamp(1),
        window_secs: 55,
        headline: "A build is busy".into(),
        causes: vec![Cause {
            kind: CauseKind::CpuHog,
            title: "Compiler keeps the processor busy".into(),
            explanation: "It compiles.".into(),
            confidence: 0.86,
            evidence: vec![Evidence {
                label: "Load".into(),
                value: "90 %".into(),
            }],
            hints: vec![
                hint("See what runs", Some(HintLink::TaskManager)),
                hint("Wait for the build to end.", None),
                hint("See what starts", Some(HintLink::Startup)),
            ],
            involved: vec![Involved {
                id: "cc".into(),
                name: "Compiler".into(),
                share: "63 % CPU".into(),
            }],
        }],
    }));
    for words in [
        "A build is busy",
        "Measured over the last 55 seconds.",
        "Compiler keeps the processor busy",
        "86\u{a0}% confident",
        "Load: 90 %",
        "Compiler: 63 % CPU",
        "Wait for the build to end.",
    ] {
        assert!(main.shows(words), "{words}");
    }
    came(Err(CommandError::new(ErrorCode::Internal, "No answer.")));
    assert_eq!(count(), 2, "a failure takes no result away");
    assert!(main.shows("A build is busy") && main.shows("why-above"));
    main.click("why-0-hint-0");
    assert!(main.shows("page-processes"));
    main.click("why-slow").click("why-0-hint-2");
    assert!(main.shows("page-health"));
    main.click("why-slow").click("why-0-recorder");
    assert!(main.shows("page-recorder"));
}

/// Why something isn't known is a sentence. It stays inside the card and beside the name.
#[gpui::test]
fn a_long_reason_takes_more_lines(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.resize(900.0, 900.0);
    main.click("why-slow");
    let kept = stage.cx.read(|cx| cx.global::<checks::Kept>().0.clone());
    stage.until("the first check ended", || stage.cx.read(|cx| kept.read(cx).known().is_some()));
    let long = format!("not known ({})", "This machine does not report it. ".repeat(6));
    let found = Diagnosis {
        at: Timestamp(1),
        window_secs: 55,
        headline: "Found nothing".into(),
        causes: vec![Cause {
            kind: CauseKind::NothingWrong,
            title: "Found nothing".into(),
            explanation: "CPU has room.".into(),
            confidence: 0.83,
            evidence: vec![Evidence::new("Disk", "3%"), Evidence::new("Graphics card", long.as_str())],
            hints: vec![],
            involved: vec![],
        }],
    };
    stage.cx.update(|cx| {
        let found = crate::data::said(Ok(found), cx);
        kept.update(cx, |checks, cx| checks.came(found, cx));
    });
    stage.cx.run_until_parked();
    let (short, long) = (
        main.bounds("Disk: 3%").unwrap(),
        main.bounds(&format!("Graphics card: {long}")).unwrap(),
    );
    assert_eq!((short.left(), short.right()), (long.left(), long.right()));
    assert!(long.size.height > short.size.height * 1.5, "{short:?} {long:?}");
    let name = main.bounds("Graphics card").unwrap();
    assert!(
        name.size.width > long.size.width * 0.25,
        "the name keeps its room: {name:?} of {long:?}"
    );
}

/// An agent that is gone gives a reason, and never "nothing is wrong".
#[gpui::test]
fn a_check_that_failed_says_why(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    stage.link().quit();
    main.click("why-slow");
    stage.until("the reason is there", || main.shows("why-again"));
}

/// Nothing measured is not nothing found. It checks until the first sample is there, and promises nothing when none comes.
#[gpui::test]
fn before_the_first_sample_nothing_is_known(cx: &mut TestAppContext) {
    const NOTHING_FOUND: &str = "Found nothing that slows your computer down";
    let stage = Stage::new(cx);
    let main = stage.main();
    stage.agent_goes();
    let held = stage.agent.fake.hold_samples();
    stage.next_agent_without_a_sample();
    main.click("why-slow");
    stage.until("it checks", || main.shows("Checking..."));
    assert!(!main.shows("why-again") && !main.shows(NOT_MEASURED_YET) && !main.shows(NOTHING_FOUND));
    let waited = std::cell::Cell::new(0);
    stage.until("it gave up", || {
        let gave_up = main.shows(checks::NEVER_MEASURED);
        if !gave_up {
            stage.cx.executor().advance_clock(checks::SOON);
            waited.set(waited.get() + 1);
        }
        gave_up
    });
    assert!(waited.get() >= checks::TIMES - 1, "it waited {} times", waited.get());
    assert!(main.shows("Run again") && !main.shows(NOTHING_FOUND));
    main.click("why-again");
    stage.until("it checks again", || main.shows("Checking..."));
    drop(held);
    stage.has_measured();
    stage.until("the result came", || {
        stage.cx.executor().advance_clock(checks::SOON);
        main.shows(NOTHING_FOUND)
    });
}

/// Without the agent the page says that it is old, and another agent checks again.
#[gpui::test]
fn a_result_without_its_agent_is_old_and_the_next_one_checks_again(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.click("why-slow");
    let known = || {
        stage.cx.read(|cx| {
            let checks = cx.global::<checks::Kept>().0.read(cx);
            let results = checks.known().map_or(0, |all| all.all().count());
            (results, checks.is_asking(), matches!(checks.shows(cx), Shows::Then(..)))
        })
    };
    stage.until("the first check ended", || known() == (1, false, true));
    assert!(!main.shows("why-above"));
    stage.agent_goes();
    assert!(main.shows("why-above") && main.shows("why-reason"));
    assert_eq!(known(), (1, false, false), "nobody is there to check");
    stage.next_agent();
    stage.until("the next agent checked", || known() == (2, false, true));
    assert!(!main.shows("why-above") && main.shows("Earlier in this session"));
}
