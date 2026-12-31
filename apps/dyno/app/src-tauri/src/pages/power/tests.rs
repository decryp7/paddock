//! What the tests of the tabs share, and the page in a window in memory with a real agent on a made-up computer. Nothing of this computer
//! is held awake, put to sleep or woken: the agent's power, clock events and network are stand-ins.

use crate::app::tests::Stage;
use crate::link::Sink;
use dyno_core::power::awake::{AwakeScope, AwakeUntil, AwakeView, BusyCond};
use dyno_core::power::{Capability, PowerCaps, PowerView};
use dyno_core::protocol::{Reply, Request};
use dyno_core::time::Timestamp;
use gpui::number::Region;
use gpui::test_support::Page;
use gpui::TestAppContext;

pub(super) fn british() -> Region {
    Region::new("en-GB").unwrap()
}

/// With ordinary spaces.
pub(super) fn plain(text: &str) -> String {
    text.replace(['\u{a0}', '\u{202f}'], " ")
}

pub(super) fn said(facts: &[(&'static str, String)]) -> Vec<String> {
    facts.iter().map(|(name, says)| format!("{name}: {}", plain(says))).collect()
}

/// The page with one of its tabs.
fn power(cx: &TestAppContext, tab: &str) -> (Stage, Page) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.resize(1200.0, 1600.0);
    main.click("power").click(tab);
    (stage, main)
}

/// What the agent has now.
fn has(stage: &Stage) -> PowerView {
    match stage.link().call(Request::PowerState).unwrap() {
        Reply::Power(view) => *view,
        other => panic!("{other:?}"),
    }
}

fn holds(stage: &Stage) -> Option<(AwakeScope, AwakeUntil)> {
    match has(stage).awake {
        AwakeView::Holding { spec, .. } => Some((spec.scope, spec.until)),
        _ => None,
    }
}

#[gpui::test]
fn a_hold_begins_with_the_chosen_length_and_ends_with_its_button(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-awake");
    stage.until("the state is known", || main.shows("Not keeping your computer awake"));
    assert!(holds(&stage).is_none(), "nothing begins by itself");
    main.click("for-120").click("display-too").click("begin-length");
    stage.until("it holds", || main.shows("stop-awake"));
    assert_eq!(
        holds(&stage),
        Some((AwakeScope::SystemAndDisplay, AwakeUntil::For { minutes: 120 }))
    );
    assert!(main.shows("Computer and display") && main.shows("You, for 2 hours"));
    main.click("stop-awake");
    stage.until("it has ended", || main.shows("Not keeping your computer awake"));
    assert!(holds(&stage).is_none());
}

/// A button that is off says beside it what is missing.
#[gpui::test]
fn each_way_begins_what_it_says_once_it_has_what_it_needs(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-awake");
    stage.until("the programs are known", || main.shows("begin-program"));
    let missing = "Write a time first, such as 18:30.";
    main.click("begin-until");
    assert!(main.shows(missing) && holds(&stage).is_none());
    main.click("until").type_text("6:05");
    assert!(!main.shows(missing));
    main.click("begin-until");
    stage.until("until a time", || {
        matches!(holds(&stage), Some((_, AwakeUntil::At { minute_of_day: 365 })))
    });

    let missing = "Turn on at least one of them first.";
    main.click("busy-processor");
    assert!(main.shows(missing));
    main.click("busy-disk").click("begin-busy");
    stage.until("while busy", || {
        matches!(holds(&stage), Some((_, AwakeUntil::WhileBusy { conds, grace_secs: 120 }))
            if conds == [BusyCond::Disk { above_bytes_per_s: 5_242_880 }])
    });

    assert!(main.shows("Choose a program first."));
    main.click("program").press("down enter");
    assert!(!main.shows("Choose a program first."));
    main.click("begin-program");
    stage.until(
        "while a program runs",
        || matches!(holds(&stage), Some((_, AwakeUntil::WhileProcess { process })) if process.pid == 100 && process.started.is_some()),
    );
    stage.until("the page says so", || main.shows("Keeping awake while the program you chose runs"));
}

/// Whoever comes from the menu bar or the command line finds the conditions of what runs.
#[gpui::test]
fn the_form_shows_the_conditions_of_a_hold_that_began_elsewhere(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-awake");
    stage.until("the state is known", || main.shows("begin-busy"));
    let spec = super::awake_model::spec(
        AwakeUntil::WhileBusy {
            conds: vec![BusyCond::Cpu { above_pct: 30.0 }],
            grace_secs: 45,
        },
        false,
    );
    stage.link().call(Request::PowerKeepAwake { spec }).unwrap();
    stage.until("the limit is its own", || main.shows("Processor above 30\u{a0}%"));
    assert!(main.shows("Dyno lets go when none of these has held for 45 seconds. The limits are in Dyno's settings."));
}

#[gpui::test]
fn a_hold_that_ended_says_why_and_can_begin_again(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-awake");
    main.click("for-30").click("begin-length");
    stage.until("it holds", || main.shows("stop-awake"));
    let shows = |awake| {
        stage.shell().power_changed(PowerView { awake, ..has(&stage) });
    };
    shows(AwakeView::Ended {
        why: "The system ended it".into(),
        at: Timestamp(1),
    });
    stage.until("why it ended", || main.shows("Keep awake ended: The system ended it"));
    assert!(main.shows("again") && !main.shows("stop-awake"));
}

/// Turned off in the settings, every button is off, with the reason and the way there. The agent would refuse it as well.
#[gpui::test]
fn turned_off_in_the_settings_nothing_can_begin(cx: &mut TestAppContext) {
    let off = serde_json::json!({ "power": { "keepAwake": { "enabled": false } } });
    let stage = Stage::with_settings(cx, &off);
    let main = stage.main();
    main.resize(1200.0, 1600.0);
    main.click("power");
    stage.until("the reason", || main.shows("off-in-settings") && main.shows("open-settings"));
    main.click("begin-length");
    stage.cx.run_until_parked();
    assert!(holds(&stage).is_none() && !main.shows("problem"));
}

#[gpui::test]
fn where_the_system_cannot_the_page_says_so_and_has_no_buttons(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-awake");
    stage.until("the state is known", || main.shows("begin-length"));
    stage.shell().power_changed(PowerView {
        caps: PowerCaps {
            keep_awake: Capability::CantTell {
                reason: "no logind".into(),
            },
            ..PowerCaps::default()
        },
        ..PowerView::default()
    });
    stage.until("it says so", || main.shows("no-awake"));
    assert!(!main.shows("begin-length"));
}

/// The settings as the agent has them.
fn settings(stage: &Stage) -> dyno_core::settings::Settings {
    match stage.link().call(Request::Settings).unwrap() {
        Reply::Settings(settings) => *settings,
        other => panic!("{other:?}"),
    }
}

#[gpui::test]
fn no_power_action_is_on_by_itself(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("The idle rule is off"));
    main.click("act-when-idle");
    replaces(&main, "idle-after", "15");
    let power = settings(&stage).power;
    assert!(!power.idle.enabled && !power.timed.enabled && power.idle.after_secs == 1800);
    main.click("save-rule");
    stage.until("the rule is on", || settings(&stage).power.idle.enabled);
    assert_eq!(settings(&stage).power.idle.after_secs, 900);
}

/// Types into a field in the place of what stands there.
fn replaces(main: &Page, field: &str, text: &str) {
    main.click(field).press("secondary-a").type_text(text);
}

/// A wrong field says so, and the other changes are not sent without it.
#[gpui::test]
fn half_a_rule_is_never_sent(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("save-rule"));
    let before = settings(&stage).power.idle;
    main.click("act-when-idle");
    replaces(&main, "idle-warn", "5");
    assert!(main.shows("idle-warn-wrong"));
    main.click("save-rule");
    stage.cx.run_until_parked();
    assert_eq!(settings(&stage).power.idle, before);
    main.click("discard-rule");
    assert!(!main.shows("idle-warn-wrong"));
}

#[gpui::test]
fn a_rule_changed_elsewhere_does_not_take_what_the_person_edits(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("save-rule"));
    replaces(&main, "idle-after", "15");
    let commands = stage.cx.read(|cx| crate::data::link(cx).read(cx).commands().clone());
    let theirs = crate::pages::saved::change_with(&commands, |s| {
        s.power.idle.after_secs = 600;
        Ok(())
    });
    theirs.unwrap();
    stage.until("the page says so", || main.shows("changed-elsewhere"));
    assert_eq!(settings(&stage).power.idle.after_secs, 600);
    main.click("save-rule");
    stage.until("theirs is replaced on purpose", || settings(&stage).power.idle.after_secs == 900);
    stage.until("nothing is said any more", || !main.shows("changed-elsewhere"));
}

/// The way out of a countdown stands on the page. The ones of the menu bar and of the command line have their own tests.
#[gpui::test]
fn a_countdown_has_its_buttons_and_the_agent_hears_them(cx: &mut TestAppContext) {
    use dyno_core::power::idle::{Cause, IdleAction, IdleView};
    let (stage, main) = power(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("save-rule"));
    stage.shell().power_changed(PowerView {
        idle: IdleView::Countdown {
            action: IdleAction::Sleep,
            deadline: Timestamp(jiff::Timestamp::now().as_millisecond() + 80_000),
            cause: Cause::Idle,
        },
        ..has(&stage)
    });
    stage.until("it counts", || main.shows("cancel-idle") && main.shows("snooze"));
    main.click("cancel-idle").click("snooze");
    stage.cx.run_until_parked();
    assert!(!main.shows("problem"));
}

#[gpui::test]
fn a_timed_action_is_added_with_its_button_and_removed(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("add-timed"));
    let entries = || settings(&stage).power.timed.entries;
    main.click("add-timed");
    stage.cx.run_until_parked();
    assert!(entries().is_empty(), "without a time nothing is added");
    main.click("timed-at").type_text("23:30").click("add-timed");
    stage.until("it is there", || main.shows("remove-timed-1"));
    assert_eq!(entries().len(), 1);
    assert!(!settings(&stage).power.timed.enabled, "it doesn't run yet");
    main.click("run-timed");
    stage.until("it runs", || settings(&stage).power.timed.enabled);
    stage.until("it is gone", || {
        main.click("remove-timed-1");
        entries().is_empty()
    });
}
