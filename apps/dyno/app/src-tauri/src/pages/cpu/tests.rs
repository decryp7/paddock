use super::view::Loads;
use crate::app::tests::Stage;
use crate::data;
use crate::pages;
use dyno_core::history::HistoryRange;
use dyno_core::metrics::CoreKind::{Efficiency as E, Performance as P};
use dyno_core::time::Timestamp;
use dyno_platform::fake::{process, quiet_sample};
use gpui::TestAppContext;

/// From the computer through the agent into the page, and back to the dashboard.
#[gpui::test]
fn the_cores_the_apps_and_the_past_come_from_the_agent(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let mut sample = quiet_sample(Timestamp(1));
    sample.cpu.per_core = vec![70.0, 20.0, 10.0];
    sample.cpu.core_kinds = vec![E, P, P];
    sample.cpu.core_frequency_mhz = vec![2_000, 3_420, 0];
    stage.agent.fake.push_sample(sample);
    stage.agent.fake.with(|s| s.processes = vec![process(10, "editor", 30.0)]);
    let main = stage.main();
    stage.cx.update(|cx| pages::go("cpu", cx));
    stage.until("the cores are there", || main.shows("E1: 70\u{a0}%"));
    assert!(main.shows("P1: 20\u{a0}%") && main.shows("P2: 10\u{a0}%"));
    assert!(main.shows("Performance cores") && main.shows("Efficiency cores"));
    stage.until("the apps are there", || main.shows("hot-Editor"));
    assert!(main.shows("speed-2"), "the speed of the third core is not known");
    // The agent has no minute of the past yet, or its first.
    stage.until("the past is there", || {
        main.shows("past-nothing") || main.shows("Load of each core")
    });
    main.click("range-week").click("cpu-back");
    assert!(main.shows("page-dashboard"));
    stage.cx.update(|cx| pages::go("cpu", cx));
    stage.cx.run_until_parked();
    let past = stage.cx.update(data::Asked::<Loads>::kept);
    assert!(stage.cx.read(|cx| past.read(cx).chosen() == Some(&Loads(HistoryRange::Week))));
}

/// Old numbers stand only where their time and the reason are, and another agent is asked for the past without a click.
#[gpui::test]
fn without_the_agent_the_page_is_old_and_the_next_one_fills_it(cx: &mut TestAppContext) {
    const SUMMARY: &str = "5\u{a0}% overall, 2.40\u{a0}GHz, 2\u{a0}logical cores";
    let stage = Stage::new(cx);
    let mut sample = quiet_sample(Timestamp(1));
    sample.cpu.per_core = vec![70.0, 20.0];
    stage.agent.fake.push_sample(sample);
    let main = stage.main();
    stage.cx.update(|cx| pages::go("cpu", cx));
    let is_now = || {
        let past = main.shows("past-nothing") || main.shows("Load of each core");
        main.shows("1: 70\u{a0}%") && main.shows(SUMMARY) && past && !main.shows("cpu-now-above") && !main.shows("past-above")
    };
    stage.until("the page is there", is_now);
    stage.agent_goes();
    assert!(main.shows("cpu-now-above") && main.shows("past-above") && main.shows("1: 70\u{a0}%"));
    assert!(!main.shows(SUMMARY));
    // The past of the day doesn't stand for the one of the week.
    assert!(!main.shows("past-time"));
    main.click("range-week");
    stage.until("it says of what the picture is", || main.shows("past-time"));
    stage.next_agent();
    stage.until("the page is of the next agent", is_now);
}
