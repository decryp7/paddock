use super::asks::Objects;
use super::model::*;
use crate::app::tests::Stage;
use crate::data::{self, From, Question};
use crate::link::ports::Launcher;
use crate::pages::saved;

use dyno_core::counters::{CounterKind, CounterObjectList, CounterSeries, CounterSettings, CounterUnit};
use dyno_core::ports::PlatformError;
use dyno_core::protocol::{Reply, Request, TimelineEvent, TimelineEventKind};
use dyno_core::read_at::{Newer, ReadAt};
use dyno_core::time::Timestamp;
use dyno_core::widgets::{DashboardKind, DashboardWidget, DynoSurface, Metric, SurfaceEdit};
use dyno_platform::counters::Entry;
use gpui::number::Region;
use gpui::test_support::Page;
use gpui::TestAppContext;
use paddock_widgets::Edit;
use std::time::Duration;

fn british() -> Region {
    Region::new("en-GB").unwrap()
}

fn many(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("\\Memory\\Counter {i}")).collect()
}

#[test]
fn a_counter_is_named_by_what_it_counts() {
    for (path, is_title, is_object) in [
        ("\\Memory\\Pages/sec", "Pages/sec", "Memory"),
        (
            "\\Network Interface(Intel(R) (2))\\Bytes/sec",
            "Bytes/sec (Intel(R) (2))",
            "Network Interface",
        ),
        ("no path", "no path", ""),
    ] {
        assert_eq!((title(path), object(path)), (is_title.into(), is_object.into()));
    }
    let paths = ["\\Disk(0)\\Reads", "\\File(0)\\Reads", "\\Disk(1)\\Reads"].map(String::from);
    assert_eq!(names(&paths), ["Disk: Reads (0)", "File: Reads (0)", "Reads (1)"]);
    assert_eq!(path("Disk", Some("0"), "Reads").as_deref(), Some("\\Disk(0)\\Reads"));
    assert_eq!(path("Disk", None, "*"), None);
}

#[test]
fn a_value_reads_with_its_unit() {
    for (of, unit, reads) in [
        (35.0, CounterUnit::Percent, "35\u{a0}%"),
        (1_572_864.0, CounterUnit::Bytes, "1.5\u{a0}MB"),
        (1234.0, CounterUnit::PerSec, "1,234/s"),
        (12.54, CounterUnit::Milliseconds, "12.5\u{a0}ms"),
        (0.126, CounterUnit::Seconds, "0.13\u{a0}s"),
        (7.0, CounterUnit::Count, "7"),
        (250.4, CounterUnit::Number, "250"),
    ] {
        assert_eq!(value(of, unit, &british()), reads);
    }
}

/// The limit of the counters that can be charted at a time is said, and what is charted stays.
#[test]
fn the_limit_of_charted_counters_is_said() {
    let mut charted = Charted::of(many(40));
    assert_eq!(charted.paths().len(), 32);
    let more = charted.turn("\\Memory\\One more");
    assert_eq!(more, Err("You can chart up to 32 counters. Stop charting one first.".into()));
    assert_eq!(charted.paths(), &many(32)[..]);
    // One that is charted can always go.
    assert_eq!(charted.turn("\\Memory\\Counter 0"), Ok(()));
    assert_eq!(charted.turn("\\Memory\\One more"), Ok(()));
    assert_eq!(Charted::of(["a", "a", "b"].map(String::from)).paths(), ["a", "b"]);
}

#[test]
fn two_kinds_of_unit_are_drawn() {
    let of = |unit| CounterSeries {
        path: format!("{unit:?}"),
        unit,
        points: Vec::new(),
    };
    let series = [CounterUnit::Bytes, CounterUnit::Percent, CounterUnit::Count, CounterUnit::Bytes].map(of);
    let (groups, not_drawn) = drawn(&series);
    let lens: Vec<_> = groups.iter().map(|(unit, s)| (*unit, s.len())).collect();
    assert_eq!((lens, not_drawn), (vec![(CounterUnit::Bytes, 2), (CounterUnit::Percent, 1)], 1));
    assert_eq!(left_out(0, &british()), None);
    assert!(left_out(1, &british())
        .unwrap()
        .contains("1\u{a0}counter is listed below but not drawn"));
    assert!(left_out(3, &british()).unwrap().contains("3\u{a0}counters are listed"));
}

#[test]
fn the_events_beside_the_lines_are_counted() {
    let of = |kind| TimelineEvent {
        at: Timestamp(0),
        kind,
        label: String::new(),
    };
    assert_eq!(events(&[], &british()), "No alerts, restarts or network changes in this window.");
    let some = [TimelineEventKind::Alert, TimelineEventKind::Network, TimelineEventKind::Alert].map(of);
    assert_eq!(
        events(&some, &british()),
        "In this window: 2\u{a0}alerts and 1\u{a0}network change."
    );
}

#[test]
fn an_object_opens_with_all_its_instances_together() {
    let of = |names: &[&str]| first_instance(&names.iter().map(|n| (*n).to_string()).collect::<Vec<_>>()).cloned();
    assert_eq!(of(&["0", "_Total"]).as_deref(), Some("_Total"));
    assert_eq!(of(&["en0", "en1"]).as_deref(), Some("en0"));
    assert_eq!(of(&[]), None);
}

#[test]
fn pins_and_sets_have_limits_and_say_them() {
    let mut kept = CounterSettings::default();
    for p in many(16) {
        pin(&mut kept, &p, true).unwrap();
    }
    assert_eq!(
        pin(&mut kept, "x", true).unwrap_err(),
        "You can pin up to 16 counters. Unpin one first."
    );
    pin(&mut kept, "\\Memory\\Counter 3", true).unwrap();
    assert_eq!(kept.pinned.len(), 16, "it was pinned already");
    pin(&mut kept, "\\Memory\\Counter 3", false).unwrap();
    assert_eq!(kept.pinned.len(), 15);
    for i in 0..12 {
        save_set(&mut kept, &format!("Set {i}"), &many(2)).unwrap();
    }
    assert_eq!(
        save_set(&mut kept, "One more", &many(2)).unwrap_err(),
        "You can keep up to 12 sets. Delete one first."
    );
    save_set(&mut kept, " Set 3 ", &many(5)).unwrap();
    assert_eq!(
        (kept.sets.len(), kept.sets[3].paths.len()),
        (12, 5),
        "the set of that name is replaced"
    );
    let mut wrong = |name: &str, n| save_set(&mut kept, name, &many(n)).unwrap_err();
    assert!(wrong(" ", 1).contains("needs a name"));
    assert!(wrong("x", 0).contains("at least one counter"));
    assert!(wrong(&"x".repeat(49), 1).contains("up to 48 characters"));
    assert!(wrong("x", 17).contains("up to 16 counters"));
    assert_eq!(kept.clone().normalised(), kept, "the engine keeps what the page lets through");
}

fn opened(stage: &Stage) -> Page {
    let main = stage.main();
    main.click("counters");
    stage.until("the objects came", || main.shows("open Memory"));
    main.click("open Memory");
    stage.until("its counters came", || main.shows("chart \\Memory\\Free"));
    main
}

/// An object, its counters, the chart and the table, all from what the agent answers.
#[gpui::test]
fn a_counter_is_found_and_charted(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    assert!(main.shows("nothing-charted"));
    main.click("chart \\Memory\\Free");
    stage.until("its value came", || main.shows("5\u{a0}B"));
    stage.until("its past came", || {
        main.shows("No alerts, restarts or network changes in this window.")
    });
    assert!(main.shows("1 of 32"));
    // It is read again and again while the page is there.
    let before = main.shows("7\u{a0}B");
    main.click("chart \\Memory\\Used");
    stage.until("the other came", || main.shows("7\u{a0}B"));
    assert!(!before && main.shows("2 of 32"));
    // What is charted stays when the person looks at another page.
    main.click("lifespan");
    main.click("counters");
    stage.until("both are still charted", || main.shows("2 of 32"));
    main.click("chart-none");
    assert!(main.shows("nothing-charted"));
}

/// The charted counters are read again while the page is there. A value that can't be read any more never looks like a new one.
#[gpui::test]
fn a_value_that_is_not_read_any_more_says_so(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    main.click("chart \\Memory\\Free");
    stage.until("its value came", || main.shows("5\u{a0}B"));
    assert!(!main.shows("counters-values-above"));
    if std::env::var("NEXTEST_STRESS_CURRENT").as_deref() == Ok("3") {
        stage.rests();
        let reads = stage.agent.fake.counters.reads();
        stage.cx.executor().advance_clock(Duration::from_secs(2));
        stage.cx.run_until_parked();
        stage.until_elsewhere("it is read again", || stage.agent.fake.counters.reads() > reads);
        stage.link().quit();
        stage.cx.executor().advance_clock(Duration::from_secs(1));
        stage.cx.run_until_parked();
        stage.until("PLANT: one step of the clock while it asks", || main.shows("counters-values-above"));
    }
    stage.link().quit();
    stage.later(Duration::from_secs(3));
    stage.until("the page says that the value is old", || main.shows("counters-values-above"));
    assert!(main.shows("5\u{a0}B"));
}

/// A counter that the computer doesn't offer any more has a sign with the reason, and no value.
#[gpui::test]
fn a_counter_that_can_not_be_read_says_why(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    main.click("chart \\Memory\\Free");
    stage.until("its value came", || main.shows("5\u{a0}B"));
    stage.agent.fake.counters.set(Vec::new());
    let why = "Free: \\Memory\\Free is not available on this computer (it may have been removed or renamed).";
    stage.until_later(Duration::from_secs(3), "the reason stands at its sign", || main.shows(why));
    assert!(!main.shows("5\u{a0}B"));
}

/// Words are looked for when the person stopped typing.
#[gpui::test]
fn a_search_finds_a_counter_by_its_name(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.click("counters");
    let look = |words: &str| {
        main.click("counter-search");
        main.press("secondary-a").type_text(words);
        stage.later(Duration::from_millis(250));
    };
    look("used");
    stage.until("it is found", || main.shows("1\u{a0}match") && main.shows("Used"));
    main.click("chart \\Memory\\Used");
    stage.until("its value came", || main.shows("1 of 32") && main.shows("7\u{a0}B"));
    let held = stage.agent.fake.counters.hold();
    look("nothing like it");
    assert!(!main.shows("1\u{a0}match"), "what was found for other words is no answer to these");
    drop(held);
    stage.until("nothing is found", || main.shows("no-counter"));
    // Without words the objects are there again.
    main.click("clear-search");
    stage.later(Duration::from_millis(250));
    stage.until("the objects are back", || main.shows("open Memory"));
    assert!(!main.shows("no-counter"));
}

/// When the computer refuses the list, the page says why and offers to try again, for the objects and for a search.
#[gpui::test]
fn a_list_that_fails_can_be_asked_again(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let refuses = |why: &str| stage.agent.fake.counters.fail_catalog(Some(PlatformError::Failed(why.into())));
    refuses("The made-up list is shut.");
    let main = stage.main();
    main.click("counters");
    stage.until("the page offers to try again", || main.shows("counter-all-again"));
    assert!(!main.shows("open Memory"));
    main.click("counter-search").type_text("used");
    stage.later(Duration::from_millis(250));
    stage.until("the search says it too", || main.shows("counter-found-again"));
    assert!(!main.shows("no-counter"), "a search that failed found not nothing");
    stage.agent.fake.counters.fail_catalog(None);
    main.click("counter-found-again");
    stage.until("it is found", || main.shows("1\u{a0}match"));
    main.click("clear-search");
    stage.later(Duration::from_millis(250));
    main.click("counter-all-again");
    stage.until("the objects came", || main.shows("open Memory"));
}

/// What stands for five minutes doesn't stand for an hour.
#[gpui::test]
fn another_range_is_another_question(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let change = TimelineEvent {
        at: Timestamp(jiff::Timestamp::now().as_millisecond()).minus(40 * 60_000),
        kind: TimelineEventKind::Network,
        label: "Made-up network".into(),
    };
    stage.agent.shared().core.lock().unwrap().store.put_event(&change).unwrap();
    let main = opened(&stage);
    main.click("chart \\Memory\\Free");
    let past = "No alerts, restarts or network changes in this window.";
    stage.until("its past came", || main.shows(past));
    let held = stage.agent.fake.counters.hold();
    main.click("15 min");
    assert!(!main.shows(past), "the 15 minutes were not read yet");
    drop(held);
    stage.until("the 15 minutes came", || main.shows(past));
    main.click("1 h");
    stage.until("the hour came", || main.shows("In this window: 1\u{a0}network change."));
}

/// A charted counter becomes a widget of the dashboard.
#[gpui::test]
fn a_counter_goes_to_the_dashboard(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    main.click("chart \\Memory\\Free");
    stage.until("its value came", || main.shows("5\u{a0}B"));
    main.click_other("row-0").click("Add to the dashboard");
    stage.until("it is there", || main.shows("Added to the dashboard"));
    let commands = stage.cx.read(|cx| data::link(cx).read(cx).commands().clone());
    let layout = format!("{:?}", commands.layout(DynoSurface::Dashboard).unwrap());
    assert!(layout.contains(r#"kind: Graph, metric: PerfCounter("\\Memory\\Free")"#), "{layout}");
}

/// What the agent refuses is said, with the way out.
#[gpui::test]
fn a_dashboard_without_a_free_place_says_so(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    main.click("chart \\Memory\\Free");
    stage.until("its value came", || main.shows("5\u{a0}B"));
    let commands = stage.cx.read(|cx| data::link(cx).read(cx).commands().clone());
    let one_more = || {
        let add = Edit::Add {
            widget: DashboardWidget::new(DashboardKind::Graph, Metric::CpuTotal),
            span: None,
            at: None,
        };
        commands.edit_layout(SurfaceEdit::Dashboard(add), None)
    };
    let added = (0..40).take_while(|_| one_more().is_ok()).count();
    assert!((1..40).contains(&added), "{added}");
    main.click_other("row-0").click("Add to the dashboard");
    stage.until("it says why", || {
        main.shows("At most 32 widgets fit in the dashboard; remove one first.")
    });
    assert!(!main.shows("Added to the dashboard"));
}

/// Each entry of a counter's menu does what it says, to this counter and no other.
#[gpui::test]
fn the_menu_of_a_counter_acts_on_that_counter(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    main.click("chart \\Memory\\Free").click("chart \\Memory\\Used");
    stage.until("both values came", || main.shows("5\u{a0}B") && main.shows("7\u{a0}B"));
    let pinned = || {
        let Ok(Reply::Settings(kept)) = stage.link().call(Request::Settings) else {
            panic!("the agent has settings")
        };
        kept.counters.pinned
    };
    main.click_other("row-0").click("Pin");
    stage.until("it is pinned", || main.shows("Counter pinned"));
    main.click_other("row-1").click("Pin");
    stage.until("both are pinned", || pinned().len() == 2);
    main.click_other("row-0").click("Unpin");
    stage.until("one is pinned", || pinned() == ["\\Memory\\Used"]);
    main.click_other("row-0").click("Stop charting");
    stage.until("the other stays", || main.shows("1 of 32") && main.shows("7\u{a0}B"));
    assert!(!main.shows("5\u{a0}B"));
}

/// A pin is in the settings that the agent has, and it is seen when the counter isn't charted.
#[gpui::test]
fn a_pin_is_kept_by_the_agent(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    main.click("chart \\Memory\\Free");
    stage.until("its value came", || main.shows("5\u{a0}B"));
    main.click_other("row-0").click("Pin");
    stage.until("it is pinned", || main.shows("Counter pinned"));
    main.click("chart-none");
    stage.until("it is among the pinned", || main.shows("unpin \\Memory\\Free"));
    main.click("unpin \\Memory\\Free");
    stage.until("it isn't any more", || main.shows("Counter unpinned"));
    stage.until("it is not among the pinned", || !main.shows("unpin \\Memory\\Free"));
}

/// A set is saved under a name, and one that was deleted can come back.
#[gpui::test]
fn a_set_is_saved_and_comes_back_after_its_deletion(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    main.click("chart \\Memory\\Free").click("as-set");
    main.type_text("My disks").click("save-set");
    stage.until("it is saved", || main.shows("Saved the set “My disks”"));
    stage.until("it is counted", || main.shows("Sets (1) ▾"));
    main.click("chart-none").click("counter-sets").click("My disks (1)");
    assert!(main.shows("1 of 32"));
    main.click("counter-sets").click("Delete “My disks”");
    stage.until("it is gone", || main.shows("Deleted the set “My disks”") && main.shows("Sets ▾"));
    main.click("undo");
    stage.until("it is back", || main.shows("Restored the set “My disks”"));
    stage.until("it is counted again", || main.shows("Sets (1) ▾"));
    main.click("counter-sets");
    assert!(main.shows("My disks (1)"));
}

/// The menu of the sets asks for a name too, and "Cancel" and Escape save nothing.
#[gpui::test]
fn a_set_without_a_name_is_not_saved(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    main.click("chart \\Memory\\Free");
    for leaves in ["no-set", "escape"] {
        main.click("counter-sets").click("Save charted counters as a set…");
        main.type_text("My disks");
        assert!(main.shows("save-set"));
        if leaves == "escape" {
            main.press(leaves);
        } else {
            main.click(leaves);
        }
        assert!(!main.shows("save-set"), "{leaves}");
        let Ok(Reply::Settings(kept)) = stage.link().call(Request::Settings) else {
            panic!("the agent has settings")
        };
        assert!(kept.counters.sets.is_empty(), "{leaves}");
    }
    main.click("counter-sets");
    assert!(main.shows("Save charted counters as a set…") && !main.shows("My disks (1)"));
}

/// The charted values are asked for again when another agent answers, and what the person charted and opened stays. The list of counters may
/// be the one that the agent saved.
#[gpui::test]
fn another_agent_is_asked_for_the_counters_too(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    main.click("chart \\Memory\\Free");
    stage.until("its value came", || main.shows("5\u{a0}B"));
    let free = Entry::new("Memory", None, "Free", CounterUnit::Bytes, CounterKind::Gauge, 9.0);
    stage.agent.fake.counters.set(vec![free]);
    stage.agent.finish(Duration::ZERO);
    stage.until("the value of the other agent came", || main.shows("9\u{a0}B"));
    stage.until("the open object is shown", || main.shows("chart \\Memory\\Free"));
    assert!(!main.shows("counters-values-above") && main.shows("1 of 32"));
}

/// Nothing moves under the pointer when the past of a counter arrives: what stands in its place is as high. Here it never comes.
#[gpui::test]
fn the_table_stays_where_it_is_when_the_past_comes(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    let place = || main.bounds("chart-none").map(|b| b.origin.y);
    main.click("chart \\Memory\\Free");
    let past = "No alerts, restarts or network changes in this window.";
    stage.until("its past came", || main.shows(past));
    let with_it = place();
    main.click("chart-none");
    stage.link().quit();
    main.click("chart \\Memory\\Free");
    assert!(!main.shows(past));
    assert_eq!(place(), with_it);
}

/// The person's choice among the instances stays when the object is read again.
#[gpui::test]
fn the_chosen_instance_stays(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let reads = |drive| Entry::new("Drives", Some(drive), "Reads", CounterUnit::PerSec, CounterKind::Gauge, 1.0);
    stage.agent.fake.counters.set(vec![reads("_Total"), reads("System"), reads("Work")]);
    let main = stage.main();
    main.click("counters");
    stage.until("the objects came", || main.shows("open Drives"));
    main.click("open Drives");
    stage.until("all together first", || main.shows("chart \\Drives(_Total)\\Reads"));
    main.click("instance").press("down down enter");
    main.click("chart \\Drives(Work)\\Reads");
    assert!(main.shows("1 of 32"));
    let before = stage.link().connection().unwrap().number;
    stage.link().reconnect();
    stage.until("it is connected again", || {
        stage.link().connection().is_some_and(|now| now.number > before)
    });
    stage.until("its counters came again", || main.shows("chart \\Drives(Work)\\Reads"));
    assert!(!main.shows("chart \\Drives(_Total)\\Reads"));
    main.click("all-objects");
    assert!(main.shows("open Drives") && !main.shows("chart \\Drives(Work)\\Reads"));
}

/// One counter more is no reason to call the others old.
#[gpui::test]
fn a_counter_that_is_added_leaves_the_others_as_they_are(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    main.click("chart \\Memory\\Free");
    stage.until("its past came", || {
        main.shows("No alerts, restarts or network changes in this window.")
    });
    let held = stage.agent.fake.counters.hold();
    main.click("chart \\Memory\\Used");
    assert!(main.shows("2 of 32") && !main.shows("7\u{a0}B"), "the answer is held");
    assert!(!main.shows("counters-values-above"));
    drop(held);
    stage.until("the other came", || main.shows("7\u{a0}B"));
}

/// Somebody may have pinned counters that nobody can read now.
#[gpui::test]
fn pins_that_are_not_known_are_not_none(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    stage.link().quit();
    main.click("counters");
    stage.until("the page says why", || main.shows("Pinned"));
}

/// A pin that is made elsewhere in this program is seen at once, not only when the settings are read again.
#[gpui::test]
fn a_pin_from_elsewhere_is_seen_at_once(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    let pins = |s: &mut dyno_core::settings::Settings| {
        s.counters.pinned.push("\\Memory\\Used".into());
        Ok(())
    };
    stage.cx.update(|cx| saved::change(pins, cx)).detach();
    // No time goes by here: the clock of the windows stands.
    stage.until("it is pinned here too", || main.shows("unpin \\Memory\\Used"));
}

/// The charted counters are read as long as their page is there, and not longer.
#[gpui::test]
fn a_page_that_was_left_reads_nothing(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = opened(&stage);
    main.click("chart \\Memory\\Free");
    stage.until("its past came", || {
        main.shows("No alerts, restarts or network changes in this window.")
    });
    let commands = stage.cx.read(|cx| data::link(cx).read(cx).commands().clone());
    let reads = || stage.agent.fake.counters.reads();
    // Some seconds go by for the windows, and the agent has the time to answer.
    let goes_by = || {
        stage.later(Duration::from_secs(2));
        commands.ask(Request::Settings).unwrap();
        stage.rests();
    };
    let before = reads();
    stage.until_later(Duration::from_secs(2), "it is read again and again", || reads() >= before + 3);
    main.click("lifespan");
    let before = reads();
    for _ in 0..30 {
        goes_by();
    }
    // One may still have been on its way.
    let gone = reads() - before;
    assert!(gone <= 1, "{gone} readings after the page was left");
}

/// The list that the agent saved is asked for again until the new one is there, and "Refresh" is not needed for it.
#[test]
fn a_saved_list_is_read_again_until_the_new_one_is_there() {
    let at = Timestamp(5_000);
    let list = |newer| ReadAt::new(CounterObjectList::default(), at).with_newer(newer);
    assert!(matches!(<Objects as Question>::from(&list(Newer::IsRead)), From::ReadsAnother(then) if then == at));
    assert!(matches!(<Objects as Question>::from(&list(Newer::None)), From::Then(then) if then == at));
}
