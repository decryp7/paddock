//! The page in a window in memory, with made-up answers and with a real agent on a made-up computer.

use super::model::tests::{episode, overview};
use super::{Slowdowns, EACH};
use crate::app::tests::Stage;
use crate::data::Asked;
use crate::dto::CommandError;
use dyno_core::metrics::Reading;
use dyno_core::throttle::{Tells, ThrottleCause, ThrottleOverview, Verdict};
use gpui::test_support::Page;
use gpui::TestAppContext;

fn page(cx: &TestAppContext) -> (Stage, Page) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.resize(1200.0, 1400.0);
    main.click("throttling");
    stage.until("the agent has answered", || main.shows("Last 30 days"));
    (stage, main)
}

fn answers(stage: &Stage, answer: Result<ThrottleOverview, CommandError>) {
    stage.cx.update(|cx| {
        let asked = Asked::<Slowdowns>::kept(cx);
        asked.update(cx, |asked, cx| asked.answer(answer, cx));
    });
    stage.cx.run_until_parked();
}

const SLOWED: Verdict = Verdict::Throttled {
    cause: ThrottleCause::Thermal,
    lost_percent: 35.0,
};

#[gpui::test]
fn it_says_what_it_found_how_sure_it_is_and_by_what(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    answers(&stage, Ok(overview(Verdict::Fine, vec![], None)));
    for part in ["What it found", "Confidence: high", "Load", "93%", "no-slowdown"] {
        assert!(main.shows(part), "{part}");
    }
    let mut now = episode(4, ThrottleCause::Thermal);
    now.end = None;
    answers(&stage, Ok(overview(SLOWED, vec![], Some(now.clone()))));
    let since = {
        use crate::pages::words::moment;
        let standing = stage.cx.read(|cx| crate::data::standing(cx).time());
        let zone = jiff::tz::TimeZone::system();
        stage
            .cx
            .read(|cx| moment(now.start, standing, &zone, gpui::number::Region::get(cx)))
    };
    assert!(main.shows(&format!("Slowed for 4\u{a0}min, since {since}.")));
    assert!(
        !main.shows("no-slowdown") && !main.shows("row-0"),
        "the running one is no earlier one"
    );
}

/// The newest stands first, and one click turns them round. The next answer changes nothing for the person.
#[gpui::test]
fn the_last_days_are_a_table_that_is_sorted_by_its_columns(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    let all = || {
        let mut all = vec![
            episode(10, ThrottleCause::Thermal),
            episode(50, ThrottleCause::Power),
            episode(90, ThrottleCause::Unexplained),
        ];
        all[1].peak_temperature_c = None;
        Ok(overview(Verdict::Fine, all, None))
    };
    answers(&stage, all());
    let causes = || {
        let mut at: Vec<_> = ["Heat", "Power limit", "Unknown cause"]
            .into_iter()
            .map(|cause| (main.bounds(cause).unwrap().top(), cause))
            .collect();
        at.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        at.into_iter().map(|(_, cause)| cause).collect::<Vec<_>>()
    };
    let sum = "The processor was slowed down for 4\u{a0}min 30\u{a0}s in all.";
    assert!(main.shows(sum) && main.shows("not-known"), "one has no temperature");
    assert_eq!(causes(), ["Heat", "Power limit", "Unknown cause"]);
    main.click("title-started");
    assert_eq!(causes(), ["Unknown cause", "Power limit", "Heat"]);
    answers(&stage, all());
    assert_eq!(causes(), ["Unknown cause", "Power limit", "Heat"]);
}

#[gpui::test]
fn where_nothing_would_be_noticed_the_page_does_not_say_that_nothing_was(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    let mut blind = overview(Verdict::CannotTell, vec![], None);
    blind.tells = Tells::No;
    answers(&stage, Ok(blind.clone()));
    assert!(main.shows("would-not-tell") && !main.shows("no-slowdown") && !main.shows("Confidence: high"));
    for part in ["Temperature", "Not reported", "Nothing reports it."] {
        assert!(main.shows(part), "{part} is open at once");
    }
    main.click("inputs");
    assert!(!main.shows("Nothing reports it."));
    answers(&stage, Ok(blind.clone()));
    assert!(!main.shows("Nothing reports it."), "the person folded it");
    blind.past = Reading::unavailable("It is locked.");
    answers(&stage, Ok(blind));
    assert!(main.shows("past-not-known") && !main.shows("would-not-tell"));
    let mut idle = overview(Verdict::NotBusy, vec![], None);
    idle.tells = Tells::NotLookedYet;
    answers(&stage, Ok(idle));
    assert!(main.shows("not-looked-yet") && !main.shows("would-not-tell") && !main.shows("no-slowdown"));
}

#[gpui::test]
fn what_the_computer_reports_is_folded_while_the_page_can_tell(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    answers(&stage, Ok(overview(Verdict::Fine, vec![], None)));
    assert!(main.shows("What this computer reports") && !main.shows("Nothing reports it."));
    main.click("inputs");
    assert!(main.shows("Nothing reports it."));
}

#[gpui::test]
fn a_failed_question_says_why_and_is_asked_again(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    answers(&stage, Err(CommandError::internal("The agent is busy with itself.")));
    assert!(
        main.shows("The agent is busy with itself.") && main.shows("Last 30 days"),
        "the last answer stays"
    );
    main.click("throttling-shows-again");
    stage.until("it has answered", || !main.shows("The agent is busy with itself."));
}

/// The table follows what the agent finds while the page is open, and a closed page asks nothing.
#[gpui::test]
fn it_asks_again_every_fifteen_seconds_while_it_is_open(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    let store = |minutes: i64| {
        let shared = stage.agent.shared();
        let core = shared.core.lock().unwrap();
        let mut one = episode(0, ThrottleCause::Power);
        let start = dyno_agent::agent::now().minus(minutes * 60_000_i64);
        (one.start, one.end) = (start, Some(start.plus(30_000)));
        one.id = format!("made-{minutes}");
        core.store.put_throttle_episode(&one).unwrap();
    };
    store(20);
    assert!(!main.shows("row-0"));
    stage.cx.executor().advance_clock(EACH);
    stage.until("the new one is there", || main.shows("row-0") && !main.shows("row-1"));
    main.click("dashboard");
    let asked = || stage.cx.update(|cx| Asked::<Slowdowns>::kept(cx).read(cx).is_asking());
    assert!(!asked());
    stage.cx.executor().advance_clock(EACH * 2);
    stage.cx.run_until_parked();
    assert!(!asked());
    store(40);
    main.click("throttling");
    stage.until("it asks when it is opened again", || main.shows("row-1"));
}
