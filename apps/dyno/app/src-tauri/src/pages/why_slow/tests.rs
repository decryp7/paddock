use super::checks;
use crate::app::tests::Stage;
use crate::data::Shows;
use dyno_core::diagnosis::NOT_MEASURED_YET;
use dyno_core::metrics::Reading;
use dyno_core::protocol::{Reply, Request};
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
    stage.next_agent();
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
    stage.until("the agent has a sample", || {
        matches!(stage.link().call(Request::WhySlow), Ok(Reply::Diagnosis(Reading::Available(_))))
    });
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
