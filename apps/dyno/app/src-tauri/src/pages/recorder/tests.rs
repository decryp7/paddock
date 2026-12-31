//! Made-up captures, and the page in a window in memory with a real agent on a made-up computer.

use super::{Capture, Captures};
use crate::app::tests::Stage;
use crate::data::Asked;
use crate::dto::CommandError;
use dyno_core::protocol::{Reply, Request};
use dyno_core::recorder::{CaptureReason, RecorderProcess, RecorderSample, RecorderSnapshot, RecorderSnapshotInfo, SCHEMA_VERSION};
use dyno_core::time::Timestamp;
use gpui::number::Region;
use gpui::test_support::Page;
use gpui::TestAppContext;

/// The milliseconds of a second in the made-up captures.
pub(super) fn second(n: i64) -> i64 {
    1_700_000_000_000 + n * 1_000
}

pub(super) fn sample_at(n: i64, cpu: f32) -> RecorderSample {
    RecorderSample {
        at: Timestamp(second(n)),
        cpu_total: cpu,
        cpu_cores: vec![cpu, cpu],
        memory_used: 8 << 30,
        memory_total: 16 << 30,
        disk_read_bps: Some(1_048_576.0),
        disk_write_bps: Some(2_097_152.0),
        net_rx_bps: Some(3_072.0),
        net_tx_bps: Some(4_096.0),
        top: vec![RecorderProcess {
            name: format!("program-{n}"),
            cpu,
            memory: 1 << 20,
        }],
    }
}

fn info(id: u64) -> RecorderSnapshotInfo {
    RecorderSnapshotInfo {
        id,
        at: Timestamp(second(100 * id as i64)),
        reason: if id == 1 {
            CaptureReason::Manual
        } else {
            CaptureReason::Alarm {
                alarm_id: 4,
                title: "Processor busy".into(),
            }
        },
        bytes: 2_000,
        samples: 20,
    }
}

/// Twenty seconds; the busiest is the sixth, and the eleventh has no programs.
fn capture() -> RecorderSnapshot {
    let mut samples: Vec<_> = (0..20).map(|n| sample_at(n, if n == 5 { 90.0 } else { 10.0 })).collect();
    samples[10].top.clear();
    RecorderSnapshot {
        version: SCHEMA_VERSION,
        at: Timestamp(second(20)),
        reason: CaptureReason::Manual,
        samples,
    }
}

fn page(cx: &TestAppContext) -> (Stage, Page) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.resize(1300.0, 1600.0);
    main.click("recorder");
    stage.until("the captures are known", || main.shows("no-captures"));
    (stage, main)
}

/// The page with two made-up captures, the newer one open.
fn filled(cx: &TestAppContext) -> (Stage, Page, gpui::Entity<super::Recorder>) {
    let stage = Stage::new(cx);
    let (main, view) = stage.alone("recorder-test", |_, cx| super::Recorder::new(cx));
    main.resize(1300.0, 1600.0);
    stage.until("the captures are known", || main.shows("no-captures"));
    answers_captures(&stage, Ok(vec![info(1), info(2)]));
    let open = view.clone();
    // The agent of this test has no such capture and has said so; then the made-up one comes.
    stage.until("the capture was asked for", || {
        stage.cx.read(|cx| {
            let capture = open.read(cx).capture.read(cx);
            capture.chosen() == Some(&Capture(2)) && !capture.is_asking()
        })
    });
    answers(&stage, &view);
    // They stand above the captures, and what is below moves when they come. A test that asks for two places would see two pictures.
    stage.until("the settings are known", || {
        main.shows("record") && stage.cx.read(crate::pages::told::at_rest)
    });
    (stage, main, view)
}

fn answers(stage: &Stage, view: &gpui::Entity<super::Recorder>) {
    stage.cx.update(|cx| {
        let read = view.read(cx).capture.clone();
        read.update(cx, |read, cx| read.answer(Ok(capture()), cx));
    });
    stage.cx.run_until_parked();
}

#[gpui::test]
fn a_capture_opens_at_its_busiest_second(cx: &mut TestAppContext) {
    let (_stage, main, _) = filled(cx);
    let top = |id: &str| main.bounds(id).unwrap().top();
    assert!(top("captured-2") < top("captured-1"), "the newest stands on top");
    assert!(main.shows("Captured by you") && main.shows("Alarm: Processor busy"));
    assert!(main.shows("program-5"), "who was busiest then");
}

/// A moment is chosen by a click and stays when the pointer goes; one button leads back.
#[gpui::test]
fn the_moment_stays_when_the_pointer_leaves(cx: &mut TestAppContext) {
    let (stage, main, view) = filled(cx);
    let chosen = || stage.cx.read(|cx| view.read(cx).axis.read(cx).chosen());
    main.click_at(stage_point(&main));
    let at = chosen().unwrap();
    assert_ne!(at, second(5));
    main.point_at("Who was busiest", 0.0, 0.0);
    assert_eq!(chosen(), Some(at));
    let n = (at - second(0)) / 1_000;
    assert!(n == 10 || main.shows(&format!("program-{n}")), "{n}");
    main.click("to-peak");
    assert_eq!(chosen(), Some(second(5)));
    assert!(main.shows("program-5"));
}

/// The settings are known only while the button is down, and the switch that comes with them stands above it.
#[gpui::test]
fn a_click_reaches_the_button_when_the_settings_come_under_it(cx: &mut TestAppContext) {
    let (stage, main, view) = filled(cx);
    let chosen = || stage.cx.read(|cx| view.read(cx).axis.read(cx).chosen());
    let top = || main.bounds("to-peak").unwrap().top();
    main.click_at(stage_point(&main));
    assert_ne!(chosen(), Some(second(5)));
    let told = stage.cx.read(|cx| view.read(cx).settings.clone());
    let puts = |live| {
        stage.cx.update(|cx| {
            told.update(cx, |told, cx| {
                cx.notify();
                std::mem::replace(&mut told.live, live)
            })
        })
    };
    let settings = puts(crate::data::Live::told());
    assert!(!main.shows("record"));
    let before = top();
    main.hold("to-peak", 0.0, 0.0);
    puts(settings);
    assert_eq!(top(), before, "nothing moves under the pointer");
    main.release();
    assert_eq!(chosen(), Some(second(5)));
    assert!(main.shows("record") && top() != before, "the switch has its room now");
}

/// A place in the first chart, right of its middle. The charts have one name, so the head of the first one leads to it.
fn stage_point(main: &Page) -> gpui::Point<gpui::Pixels> {
    let head = main.bounds("Processor").unwrap();
    head.center() + gpui::point(gpui::px(600.0), gpui::px(70.0))
}

#[gpui::test]
fn a_second_without_programs_says_so(cx: &mut TestAppContext) {
    let (stage, main, view) = filled(cx);
    let chooses = |at: i64| {
        stage.cx.update(|cx| {
            let axis = view.read(cx).axis.clone();
            axis.update(cx, |axis, cx| {
                axis.choose(Some(at));
                cx.notify();
            });
        });
        stage.cx.run_until_parked();
    };
    chooses(second(10));
    assert!(main.shows("No program was recorded for this second."));
    chooses(second(11));
    assert!(main.shows("program-11"));
}

/// The chosen moment goes along when another part is shown.
#[gpui::test]
fn another_part_takes_the_moment_along(cx: &mut TestAppContext) {
    let (stage, main, view) = filled(cx);
    stage.cx.update(|cx| {
        let axis = view.read(cx).axis.clone();
        axis.update(cx, |axis, cx| {
            axis.show(second(8) as f64, second(18) as f64);
            cx.notify();
        });
    });
    stage.cx.run_until_parked();
    assert_eq!(stage.cx.read(|cx| view.read(cx).axis.read(cx).chosen()), Some(second(8)));
    assert!(main.shows("program-8"));
}

/// The person's choice stays when the list comes again, and another capture opens at its own busiest second.
#[gpui::test]
fn another_capture_is_chosen_and_stays_chosen(cx: &mut TestAppContext) {
    let (stage, main, view) = filled(cx);
    main.click("captured-1");
    let open = || stage.cx.read(|cx| view.read(cx).capture.read(cx).chosen().cloned());
    assert_eq!(open(), Some(Capture(1)));
    answers_captures(&stage, Ok(vec![info(1), info(2), info(3)]));
    assert_eq!(open(), Some(Capture(1)));
}

/// Dyno keeps a number of them. When the one that is open goes, another one doesn't stand in its place without a word.
#[gpui::test]
fn a_capture_that_is_no_longer_kept_is_said(cx: &mut TestAppContext) {
    let (stage, main, view) = filled(cx);
    assert!(main.shows("Dyno keeps the last 20. An older one goes when a new one comes."));
    main.click("captured-1");
    answers_captures(&stage, Ok(vec![info(1), info(2)]));
    assert!(!main.shows("capture-gone"));
    answers_captures(&stage, Ok(vec![info(2), info(3)]));
    assert!(main.shows("capture-gone"));
    let open = || stage.cx.read(|cx| view.read(cx).capture.read(cx).chosen().cloned());
    assert_eq!(open(), Some(Capture(3)));
    main.click("captured-2");
    assert!(!main.shows("capture-gone"));
}

fn answers_captures(stage: &Stage, answer: Result<Vec<RecorderSnapshotInfo>, CommandError>) {
    stage.cx.update(|cx| {
        let captures = Asked::<Captures>::kept(cx);
        captures.update(cx, |captures, cx| captures.answer(answer, cx));
    });
    stage.cx.run_until_parked();
}

/// The heads of the charts read out the chosen moment, with units.
#[gpui::test]
fn the_heads_of_the_charts_say_the_values_of_the_moment(cx: &mut TestAppContext) {
    let (_stage, main, _) = filled(cx);
    let region = Region::new("en-GB").unwrap();
    for (of, name) in super::CHARTS {
        assert!(main.shows(name), "{name}");
        let value = super::read(of, &sample_at(5, 90.0), &region);
        assert!(main.shows(&value), "{name}: {value}");
    }
}

/// The arrows walk through the seconds after a click in a chart, and Enter chooses the one they are at.
#[gpui::test]
fn the_keys_choose_a_moment(cx: &mut TestAppContext) {
    let (stage, main, view) = filled(cx);
    main.click_at(stage_point(&main));
    let chosen = || stage.cx.read(|cx| view.read(cx).axis.read(cx).chosen()).unwrap();
    let at = chosen();
    main.press("left");
    assert_eq!(chosen(), at, "looking at a second chooses nothing");
    main.press("enter");
    assert_eq!(chosen(), at - 1_000);
}

/// Without an answer the reason and "Try again" are there, and what was known stays.
#[gpui::test]
fn a_list_that_did_not_come_says_why_and_can_be_asked_for_again(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    answers_captures(&stage, Err(CommandError::internal("The recorder is not answering.")));
    assert!(main.shows("The recorder is not answering."));
    main.click("captures-again");
    stage.until("it has answered", || !main.shows("The recorder is not answering."));
    assert!(main.shows("no-captures"));
}

/// What comes or grows above a button while the person presses it doesn't take the click away.
#[gpui::test]
fn a_click_arrives_while_the_page_above_it_changes(cx: &mut TestAppContext) {
    use crate::data::Live;
    use crate::pages::told::{at_rest, Told};
    use dyno_core::settings::Settings;
    let (stage, main) = page(cx);
    let told = stage.cx.update(Told::<Settings>::kept);
    for (is_known, recorder) in [(false, true), (true, false)] {
        stage.until("no question is on its way", || stage.cx.read(at_rest));
        if !is_known {
            stage.cx.update(|cx| {
                told.update(cx, |told, cx| {
                    told.live = Live::told();
                    told.live.asks();
                    cx.notify();
                });
            });
        }
        answers_captures(&stage, Err(CommandError::internal("The recorder is not answering.")));
        let at = main.bounds("captures-again");
        main.hold("captures-again", 0.0, 0.0);
        stage.shell().settings_saved(&Settings {
            flight_recorder: recorder,
            ..Settings::default()
        });
        stage.cx.run_until_parked();
        assert_eq!(main.bounds("captures-again"), at, "it moved, known: {is_known}");
        main.release();
        stage.until("it has answered", || !main.shows("The recorder is not answering."));
    }
}

/// The list stays usable beside a capture that is gone.
#[gpui::test]
fn a_capture_that_did_not_come_leaves_the_list(cx: &mut TestAppContext) {
    let (stage, main, view) = filled(cx);
    main.click("captured-1");
    // The agent of this test has no such capture.
    stage.until("it says why", || main.shows("timeline-again"));
    assert!(main.shows("captured-1") && main.shows("captured-2"));
    assert!(!main.shows("Who was busiest"), "nothing of another capture stands there");
    main.click("captured-2");
    answers(&stage, &view);
    assert!(main.shows("Who was busiest"));
}

#[gpui::test]
fn an_empty_capture_says_so(cx: &mut TestAppContext) {
    let (stage, main, view) = filled(cx);
    let empty = RecorderSnapshot {
        samples: Vec::new(),
        ..capture()
    };
    stage.cx.update(|cx| {
        let read = view.read(cx).capture.clone();
        read.update(cx, |read, cx| read.answer(Ok(empty), cx));
    });
    stage.cx.run_until_parked();
    assert!(main.shows("no-readings") && !main.shows("Who was busiest"));
}

#[gpui::test]
fn capture_now_opens_what_it_saved(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    stage.until("something is recorded", || {
        // The same question as the button's; the button is clicked once.
        stage.link().call(Request::Capture).is_ok()
    });
    let kept = saved(&stage).len();
    main.click("capture");
    stage.until("it is saved and open", || main.shows("Who was busiest"));
    let all = saved(&stage);
    assert_eq!(all.len(), kept + 1);
    let newest = all.iter().map(|info| info.id).max().unwrap();
    assert!(main.shows(&format!("captured-{newest}")) && !main.shows("capture-problem"));
}

/// Turned off, there is nothing to capture. The reason stands there, and the list stays.
#[gpui::test]
fn a_capture_that_is_refused_says_why_and_leaves_the_list(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    stage.until("something is recorded", || stage.link().call(Request::Capture).is_ok());
    main.click("capture");
    stage.until("it is saved and open", || main.shows("Who was busiest"));
    let before = saved(&stage);
    main.click("record");
    stage.until("it records no more", || main.shows("not-recording"));
    main.click("capture");
    stage.until("the reason is there", || main.shows("capture-problem"));
    assert_eq!(saved(&stage).len(), before.len());
    assert!(before.iter().all(|info| main.shows(&format!("captured-{}", info.id))));
    assert!(main.shows("Who was busiest"), "what was open stays open");
}

fn saved(stage: &Stage) -> Vec<RecorderSnapshotInfo> {
    match stage.link().call(Request::RecorderSnapshots).unwrap() {
        Reply::RecorderSnapshots(list) => list,
        other => panic!("{other:?}"),
    }
}

/// A second click while the first one works does nothing.
#[gpui::test]
fn two_quick_clicks_capture_once(cx: &mut TestAppContext) {
    let (stage, _main, view) = filled(cx);
    let twice = |page: &mut super::Recorder, cx: &mut gpui::Context<super::Recorder>| {
        page.captures(cx);
        page.captures(cx);
    };
    // The agent has to have recorded something, or there would be nothing to save twice.
    stage.until("something is recorded", || stage.link().call(Request::Capture).is_ok());
    let saved = || saved(&stage).len();
    let before = saved();
    stage.cx.update(|cx| view.update(cx, twice));
    stage.until("it is saved", || stage.cx.read(|cx| !view.read(cx).captures_now.now));
    assert_eq!(saved(), before + 1);
}

#[gpui::test]
fn recording_is_turned_off_and_the_page_says_what_that_means(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    stage.until("the settings are known", || main.shows("record"));
    assert!(!main.shows("not-recording"));
    main.click("record");
    stage.until("it says so", || main.shows("not-recording"));
    let on = || match stage.link().call(Request::Settings).unwrap() {
        Reply::Settings(settings) => settings.flight_recorder,
        other => panic!("{other:?}"),
    };
    assert!(!on());
    main.click("record");
    stage.until("it records again", || !main.shows("not-recording"));
    assert!(on());
}
