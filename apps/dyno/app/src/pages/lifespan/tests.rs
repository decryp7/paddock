use super::model::{confidence, explanation, picture, restarted, tone, Picture};
use super::view::all;
use crate::app::tests::Stage;
use crate::pages::parts::Tone;
use dyno_core::anomaly::Evidence;
use dyno_core::hardware::Confidence;
use dyno_core::lifespan::{unavailable, LifeForecast, LifeOutcome, LifeSubject, LifespanOverview};
use dyno_core::time::{Timestamp, DAY};
use gpui::number::Region;
use gpui::test_support::Page;
use gpui::{Context, IntoElement, Render, TestAppContext, Window};
use jiff::tz::TimeZone;
use std::time::Duration;

fn british() -> Region {
    Region::new("en-GB").unwrap()
}

fn drawn(outcome: &LifeOutcome) -> Picture {
    match picture(outcome, &british()) {
        Picture::History { part, says } => Picture::History {
            part,
            says: says.replace('\u{a0}', " "),
        },
        other => other,
    }
}

#[test]
fn each_outcome_has_its_picture_and_its_tone() {
    let remaining = |low_days, mid_days, high_days| LifeOutcome::Remaining {
        low_days,
        mid_days,
        high_days,
    };
    let range = |soonest, expected, says: [&str; 3]| Picture::Range {
        soonest,
        expected,
        says: says.map(String::from),
    };
    let little = |have_days, need_days| LifeOutcome::TooLittleHistory { have_days, need_days };
    let history = |part, says: &str| Picture::History { part, says: says.into() };
    let never = LifeOutcome::Unavailable { reason: "Why.".into() };
    let soon = "less than a day";
    let none = [format!("Soonest {soon}"), format!("Expected {soon}"), format!("Latest {soon}")];
    for (outcome, is_drawn, has_tone) in [
        (
            remaining(100.0, 200.0, 400.0),
            range(0.25, 0.5, ["Soonest 3 months", "Expected 7 months", "Latest 13 months"]),
            Tone::Info,
        ),
        // Nothing divides by zero.
        (
            remaining(0.0, 0.0, 0.0),
            range(0.0, 0.0, none.each_ref().map(String::as_str)),
            Tone::Info,
        ),
        // What is beyond an end stands at that end.
        (
            remaining(-5.0, 500.0, 400.0),
            range(0.0, 1.0, [&none[0], "Expected 16 months", "Latest 13 months"]),
            Tone::Info,
        ),
        (little(40.0, 28.0), history(1.0, "40 of 28 days of readings (100 %)"), Tone::Info),
        (little(7.0, 28.0), history(0.25, "7 of 28 days of readings (25 %)"), Tone::Info),
        (little(3.0, 0.0), history(1.0, "3 of 0 days of readings (100 %)"), Tone::Info),
        (never, Picture::Never("Why.".into()), Tone::Info),
        (LifeOutcome::NoWearDetected, Picture::None, Tone::Good),
        (LifeOutcome::BeyondHorizon, Picture::None, Tone::Good),
        (LifeOutcome::AlreadyPastLimit, Picture::None, Tone::Warning),
    ] {
        assert_eq!((drawn(&outcome), tone(&outcome)), (is_drawn, has_tone), "{outcome:?}");
    }
}

#[test]
fn a_reason_stands_once_and_a_guess_is_called_one() {
    let mut f: LifeForecast = unavailable(LifeSubject::Battery, "Battery", "No battery here.");
    f.explanation = "No battery here.".into();
    assert_eq!(explanation(&f), None);
    f.explanation = "Something else.".into();
    assert_eq!(explanation(&f), Some("Something else."));
    assert_eq!(
        restarted(&f, Timestamp(0), &TimeZone::UTC, &british()),
        None,
        "nothing was replaced"
    );
    f.restarted_at = Some(Timestamp(0));
    let words = restarted(&f, Timestamp(40 * DAY), &TimeZone::UTC, &british()).unwrap();
    assert_eq!(
        words,
        "A different battery was detected (1 Jan 1970, 00:00); only readings since then are used."
    );
    assert!(confidence(Confidence::Low).contains("a rough guide"));
}

/// An agent that has just started has read nothing yet. The page doesn't stay at that: it asks again until the agent knows.
#[gpui::test]
fn the_page_tells_what_the_agent_forecasts(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.click("lifespan");
    stage.until("the first answer came", || main.shows("Disk life cannot be estimated"));
    stage.until("the agent has looked", || {
        stage.cx.executor().advance_clock(Duration::from_secs(60));
        main.shows("The fake machine has no SSD wear.")
    });
    assert!(main.shows("Battery life cannot be estimated"));
    assert!(main.shows("The fake machine has no battery."), "the reason of the agent");
}

/// An agent that is gone gives a reason and a way to ask again.
#[gpui::test]
fn without_an_agent_it_can_be_asked_again(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    stage.link().quit();
    main.click("lifespan");
    stage.until("the reason is there", || main.shows("lifespan-again"));
}

/// The forecasts alone in a window in memory.
struct Forecasts(Vec<LifeForecast>);

impl Render for Forecasts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (at, forecasts) = (Timestamp(0), self.0.clone());
        all(&LifespanOverview { at, forecasts }, cx)
    }
}

/// A desktop has no battery, and the page says nothing about one. A computer without a disk that reports its wear says so.
#[gpui::test]
fn only_what_is_there_has_a_forecast(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shows = |forecasts| {
        let mut cx = stage.cx.clone();
        let window = cx.add_window(|_, _| Forecasts(forecasts));
        stage.cx.run_until_parked();
        Page::new("forecasts", window.into(), &stage.cx)
    };
    let mut disk = unavailable(LifeSubject::Ssd, "System", "The made-up disk is new.");
    disk.headline = "About 2 years left".into();
    disk.confidence = Confidence::Low;
    disk.explanation = "It wears evenly.".into();
    disk.basis = vec![Evidence {
        label: "Written so far".into(),
        value: "12 TB".into(),
    }];
    disk.restarted_at = Some(Timestamp(0));
    let restarted = restarted(&disk, Timestamp(0), &TimeZone::system(), &british()).unwrap();
    let one = shows(vec![disk]);
    assert!(one.shows("System") && one.shows("About 2 years left") && !one.shows("lifespan-none"));
    assert!(one.shows("Confidence: low (a rough guide)") && one.shows("It wears evenly."));
    assert!(one.shows("Written so far: 12 TB") && one.shows(&restarted));
    assert!(shows(Vec::new()).shows("lifespan-none"));
}
