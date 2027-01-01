//! What the tests of the tabs share, and the page in a window in memory with a real agent on a made-up computer. Nothing of this computer
//! is held awake, put to sleep or woken: the agent's power, clock events and network are stand-ins.

use crate::app::tests::{ended, plans, Stage};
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

/// Where a made-up state is told, as soon as no question to the real agent is on its way that could replace it.
fn told(stage: &Stage) -> std::sync::Arc<crate::shell::Shell> {
    stage.until("no question is on its way", || stage.cx.read(crate::pages::told::at_rest));
    stage.shell()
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
    main.click_off("begin-until");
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
    main.click("busy-network").click("begin-busy");
    stage.until("while the network is busy", || {
        matches!(holds(&stage), Some((_, AwakeUntil::WhileBusy { conds, .. }))
            if conds == [BusyCond::Network { above_bytes_per_s: 512_000 }])
    });
    stage.until("nothing is on its way", || stage.cx.read(crate::pages::told::at_rest));
    main.click("busy-network").click("busy-disk").click("begin-busy");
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
    stage.until("the state is known", || main.shows("for-30"));
    main.click("for-30").click("begin-length");
    stage.until("it holds", || main.shows("stop-awake"));
    let began = holds(&stage).unwrap();
    main.click("stop-awake");
    stage.until("it holds no more", || holds(&stage).is_none() && !main.shows("stop-awake"));
    let awake = AwakeView::Ended {
        why: "The system ended it".into(),
        at: Timestamp(1),
    };
    told(&stage).power_changed(PowerView { awake, ..has(&stage) });
    stage.until("why it ended", || main.shows("Keep awake ended: The system ended it"));
    assert!(!main.shows("stop-awake"));
    main.click("again");
    stage.until("it holds again", || main.shows("stop-awake"));
    assert_eq!(holds(&stage), Some(began), "the same one");
}

/// One tab in a window of its own.
fn alone<V: gpui::Render>(
    stage: &Stage,
    make: impl FnOnce(&mut gpui::Window, &mut gpui::Context<V>) -> V + 'static,
) -> (Page, gpui::Entity<V>) {
    let (page, view) = stage.alone("alone", make);
    page.resize(1200.0, 1600.0);
    (page, view)
}

/// What the agent refuses is said in its words, and what was there stays.
#[gpui::test]
fn a_refused_start_says_why_and_the_hold_goes_on(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (page, tab) = alone(&stage, super::awake::Awake::new);
    stage.until("the state is known", || page.shows("for-30"));
    page.click("for-30").click("begin-length");
    stage.until("it holds", || page.shows("stop-awake"));
    let before = holds(&stage);
    let nothing = super::awake_model::spec(AwakeUntil::For { minutes: 0 }, false);
    // Nothing is asked as long as the start before has not come back.
    stage.until("the next one can begin", || page.is_on("stop-awake"));
    stage.cx.update(|cx| tab.update(cx, |tab, cx| tab.starts(nothing, cx)));
    stage.until("the reason", || page.shows("problem"));
    assert_eq!(holds(&stage), before);
    assert!(page.shows("stop-awake"));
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
    main.click_off("begin-length");
    stage.cx.run_until_parked();
    assert!(holds(&stage).is_none() && !main.shows("problem"));
}

#[gpui::test]
fn where_the_system_cannot_the_page_says_so_and_has_no_buttons(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-awake");
    stage.until("the state is known", || main.shows("begin-length"));
    told(&stage).power_changed(PowerView {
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

/// Each part of the rule changes what its words say, and nothing beside it. Then the whole of it is what the agent has.
#[gpui::test]
fn each_part_of_the_rule_changes_its_own_value(cx: &mut TestAppContext) {
    use dyno_core::power::idle::{IdleAction, IdleSettings};
    type Change = fn(&mut IdleSettings);
    let stage = Stage::new(cx);
    let (page, tab) = alone(&stage, super::sleep::Sleep::new);
    stage.until("the rules are known", || page.shows("save-rule"));
    let form = || stage.cx.read(|cx| tab.read(cx).rule(cx).unwrap());
    let before = settings(&stage).power.idle;

    let pressed: [(&str, Change); 7] = [
        ("act-when-idle", |r| r.enabled = true),
        ("ac-only", |r| r.ac_only = false),
        ("not-audio", |r| r.exceptions.audio = false),
        ("not-full-screen", |r| r.exceptions.full_screen = false),
        ("not-stay-awake", |r| r.exceptions.other_stay_awake = false),
        ("idle-action-1", |r| r.action = IdleAction::Hibernate),
        ("idle-action-2", |r| r.action = IdleAction::ShutDown),
    ];
    let typed: [(&str, &str, Change); 6] = [
        ("idle-after", "15", |r| r.after_secs = 900),
        ("idle-warn", "45", |r| r.countdown_secs = 45),
        ("not-processor", "20", |r| r.exceptions.cpu_pct = Some(20.0)),
        ("not-disk", "3", |r| r.exceptions.disk_bytes_per_s = Some(3_145_728)),
        ("not-network", "70", |r| r.exceptions.net_bytes_per_s = Some(71_680)),
        ("not-programs", "player.exe", |r| r.exceptions.programs = vec!["player.exe".into()]),
    ];
    let changed = |change: Change| {
        let mut rule = before.clone();
        change(&mut rule);
        rule
    };
    for (id, change) in pressed {
        page.click(id);
        assert_eq!(form(), changed(change), "{id}");
        page.click("discard-rule");
        assert_eq!(form(), before, "{id} is taken back");
    }
    for (id, text, change) in typed {
        replaces(&page, id, text);
        assert_eq!(form(), changed(change), "{id}");
        page.click("discard-rule");
        assert_eq!(form(), before, "{id} is taken back");
    }

    let mut wanted = before.clone();
    for (id, change) in pressed {
        page.click(id);
        change(&mut wanted);
    }
    for (id, text, change) in typed {
        replaces(&page, id, text);
        change(&mut wanted);
    }
    assert_eq!(settings(&stage).power.idle, before, "nothing is sent before it is saved");
    page.click("save-rule");
    stage.until("the agent has the rule", || settings(&stage).power.idle == wanted);
}

/// A timed action is the one that was chosen, as often as it was chosen.
#[gpui::test]
fn a_timed_action_is_what_was_chosen(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    use dyno_core::power::timed::Repeat;
    let (stage, main) = power(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("add-timed"));
    let cases = [
        ("timed-action-2", "entry-once", IdleAction::ShutDown, Repeat::Once),
        ("timed-action-0", "entry-weekend", IdleAction::Sleep, Repeat::Weekdays(0b110_0000)),
        (
            "timed-action-1",
            "entry-weekdays",
            IdleAction::Hibernate,
            Repeat::Weekdays(0b001_1111),
        ),
        ("timed-action-2", "entry-daily", IdleAction::ShutDown, Repeat::Daily),
    ];
    for (n, (action, often, wanted, repeat)) in cases.into_iter().enumerate() {
        let minute = 1_380 + n as u16;
        replaces(&main, "timed-at", &format!("23:0{n}"));
        main.click(action).click("timed-repeat").click(often);
        let new = || settings(&stage).power.timed.entries.get(n).cloned();
        // The button is off until the one before is saved. A second click that takes would add the same one again.
        stage.until("the button is on", || stage.cx.read(crate::pages::told::at_rest));
        main.click("add-timed");
        stage.until("it is added", || new().is_some());
        let new = new().unwrap();
        assert_eq!((new.action, new.at_minute, new.repeat), (wanted, minute, repeat));
    }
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
    main.click_off("save-rule");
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
    told(&stage).power_changed(PowerView {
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

/// "Cancel" stops a planned shutdown in the agent, not only on the page.
#[gpui::test]
fn a_planned_shutdown_is_stopped_on_the_page(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    use dyno_core::power::timed::TimedEnd;
    let (stage, main) = power(cx, "tab-rules");
    let shared = plans(&stage, IdleAction::ShutDown);
    stage.until("it counts", || main.shows("cancel-idle"));
    main.click("cancel-idle");
    stage.until("the agent has stopped it", || ended(&shared) == Some(TimedEnd::Cancelled));
}

#[gpui::test]
fn a_planned_shutdown_that_was_put_off_is_stopped_on_the_page(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    use dyno_core::power::timed::TimedEnd;
    let (stage, main) = power(cx, "tab-rules");
    let shared = plans(&stage, IdleAction::ShutDown);
    stage.until("it counts", || main.shows("snooze"));
    main.click("snooze");
    stage.until("it is put off", || main.shows("cancel-snoozed"));
    assert_eq!(ended(&shared), Some(TimedEnd::Began));
    main.click("cancel-snoozed");
    stage.until("the agent has stopped it", || ended(&shared) == Some(TimedEnd::Cancelled));
    assert_eq!(shared.power.view().timed.snoozed, None);
}

#[gpui::test]
fn a_timed_action_is_added_with_its_button_and_removed(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("add-timed"));
    let entries = || settings(&stage).power.timed.entries;
    main.click_off("add-timed");
    stage.cx.run_until_parked();
    assert!(entries().is_empty(), "without a time nothing is added");
    main.click("timed-at").type_text("23:30").click("add-timed");
    stage.until("it is there", || main.shows("remove-timed-1"));
    assert_eq!(entries().len(), 1);
    assert!(!settings(&stage).power.timed.enabled, "it doesn't run yet");
    main.click("run-timed");
    stage.until("it runs", || settings(&stage).power.timed.enabled);
    stage.until("the button is on", || stage.cx.read(crate::pages::told::at_rest));
    main.click("remove-timed-1");
    stage.until("it is gone", || entries().is_empty());
}

/// A shutdown that was put off for half an hour must not come without a way to stop it.
#[gpui::test]
fn a_snoozed_action_and_one_that_cannot_begin_are_said(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    use dyno_core::power::timed::{Repeat, TimedAction, TimedEnd, TimedRun, TimedSnooze, TimedView, TimedWait};
    let (stage, main) = power(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("save-rule"));
    let soon = Timestamp(jiff::Timestamp::now().as_millisecond() + 600_000);
    let says = |timed: TimedView| {
        told(&stage).power_changed(PowerView { timed, ..has(&stage) });
        stage.cx.run_until_parked();
    };
    says(TimedView {
        snoozed: Some(TimedSnooze {
            action: IdleAction::ShutDown,
            until: soon,
        }),
        ..TimedView::default()
    });
    assert!(main.shows("Cancel shut down"));
    main.click("cancel-snoozed");
    stage.until("the agent has it", || !main.shows("problem"));

    says(TimedView {
        entries: vec![TimedAction {
            next_at: Some(soon),
            last_run: Some(TimedRun {
                at: soon.minus(1_200_000),
                end: TimedEnd::NotShown,
                words: "The warning was not shown.".into(),
            }),
            ..TimedAction::new(1, IdleAction::ShutDown, 60, Repeat::Daily)
        }],
        waiting: Some(TimedWait {
            action: IdleAction::ShutDown,
            why: "The disk is full.".into(),
            until: soon,
        }),
        ..TimedView::default()
    });
    assert!(!main.shows("cancel-snoozed") && main.shows("timed-state"));
    assert!(main.shows("Remove Shut down at 01:00"));
}

/// Nothing comes when Dyno isn't running, and the page says so before.
#[gpui::test]
fn each_action_says_that_dyno_has_to_be_running(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    let (stage, main) = power(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("add-timed"));
    let [sleep, shut_down] = [IdleAction::Sleep, IdleAction::ShutDown].map(|a| super::sleep_model::needs_dyno(a, Some(false)));
    assert!(main.shows(sleep) && !main.shows(shut_down));
    main.click("timed-action-2");
    assert!(main.shows(shut_down));
    // With a service it goes on, and the page says that instead.
    main.click("timed-action-0");
    stage.shell().set_keeps_measuring(true);
    stage.cx.update(|cx| cx.refresh_windows());
    assert!(main.shows(super::sleep_model::needs_dyno(IdleAction::Sleep, Some(true))) && !main.shows(sleep));
}

/// Turns the log on or off and gives the numbers, as the settings window does.
fn energy_numbers(stage: &Stage, enabled: bool, watts: Option<f32>) {
    let commands = stage.cx.read(|cx| crate::data::link(cx).read(cx).commands().clone());
    let saved = crate::pages::saved::change_with(&commands, |s| {
        (s.power.energy.enabled, s.power.energy.watts_on) = (enabled, watts);
        Ok(())
    });
    saved.unwrap();
}

/// What the agent of the test has recorded depends on how long it runs: after a second it has seen the computer. So these look for the
/// button that both reports have.
#[gpui::test]
fn the_energy_tab_follows_the_settings(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-energy");
    let on = || main.shows("read-energy") && !main.shows("off-in-settings");
    stage.until("the report is there", on);
    energy_numbers(&stage, false, None);
    stage.until("it is off", || main.shows("off-in-settings") && !main.shows("read-energy"));
    energy_numbers(&stage, true, Some(66.0));
    stage.until("it is on again", on);
}

#[gpui::test]
fn the_energy_tab_shows_what_dyno_saw_and_other_ranges(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-energy");
    stage.until("the report is there", || main.shows("read-energy"));
    let own = dyno_core::power::energy::EnergySettings {
        watts_on: Some(66.0),
        ..Default::default()
    };
    let mut two_days = super::energy_model::tests::two_days(&own);
    let via = "The helper reads the processor's energy";
    two_days.cpu_via = dyno_core::read_via::ReadVia::needs_admin(via);
    let mut nothing = two_days.clone();
    nothing.tracking_since = None;
    // The real agent's answer would take the place of the made-up one.
    told(&stage);
    let read = stage.cx.update(crate::data::Asked::<super::energy::Days>::kept);
    let comes = |report| {
        stage.until("the days are not asked for", || !stage.cx.read(|cx| read.read(cx).is_asking()));
        stage.cx.update(|cx| read.update(cx, |read, cx| read.answer(Ok(report), cx)));
    };
    comes(nothing);
    assert!(main.shows("no-energy") && !main.shows("By day"));
    comes(two_days);
    assert!(main.shows("By day") && main.shows("Hours per day") && !main.shows("no-energy"));
    let via = format!("{via}.");
    assert!(main.shows(&via) && main.shows("energy-source-step"));
    main.click("7 days");
    stage.until("the other range is asked for", || !main.shows(&via));
}

/// The dialog that the main window waits for.
fn dialog(stage: &Stage, main: &Page) -> Page {
    let of = main.window().window_id();
    let open = || stage.cx.read(|cx| paddock_desktop::dialogs::blocking(of, cx));
    stage.until("the dialog is open", || open().is_some());
    Page::new("dialog", open().unwrap(), &stage.cx)
}

fn closed(stage: &Stage, main: &Page) {
    let of = main.window().window_id();
    stage.until("the dialog is closed", || {
        stage.cx.read(|cx| paddock_desktop::dialogs::blocking(of, cx)).is_none()
    });
}

fn devices(stage: &Stage) -> Vec<dyno_core::wol::WolDevice> {
    match stage.link().call(Request::WolDevices).unwrap() {
        Reply::Wol(view) => view.devices,
        other => panic!("{other:?}"),
    }
}

/// With its password, through the form.
fn adds_attic(stage: &Stage, main: &Page) {
    stage.until("the computers are known", || main.shows("no-devices"));
    main.click("add-device");
    let form = dialog(stage, main);
    form.click("device-name").type_text("Attic");
    form.click("device-mac").type_text("00:11:22:33:44:55");
    form.click("device-ip").type_text("192.0.2.7");
    form.click("device-password").type_text("01:02:03:04");
    form.click("save-device");
    closed(stage, main);
    stage.until("it is in the list", || main.shows("wake-1"));
}

#[gpui::test]
fn a_password_is_never_shown_and_stays_when_not_touched(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-devices");
    adds_attic(&stage, &main);
    main.click("change-device-1");
    let form = dialog(&stage, &main);
    replaces(&form, "device-name", "Cellar");
    // The buttons are below the edge: the main window of a test is higher than its display, and the dialog scrolls then.
    form.press("enter");
    closed(&stage, &main);
    let saved = devices(&stage).remove(0);
    assert_eq!((saved.name.as_str(), saved.secure_on), ("Cellar", true));
    assert_eq!(saved.last_ip.as_deref(), Some("192.0.2.7"));

    stage.until("the page has the new name", || main.shows("Cellar"));
    main.click("change-device-1");
    dialog(&stage, &main).click("remove-password").click("device-name").press("enter");
    closed(&stage, &main);
    assert!(!devices(&stage)[0].secure_on);
}

/// What is wrong stands at its field, and what was typed stays.
#[gpui::test]
fn a_refused_computer_keeps_what_was_typed(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-devices");
    stage.until("the computers are known", || main.shows("no-devices"));
    main.click("add-device");
    let form = dialog(&stage, &main);
    form.click("device-name").type_text("Attic").click("save-device");
    assert!(form.shows("device-mac-wrong") && !form.shows("device-name-wrong"));
    // The keyboard is in the field that is wrong.
    form.type_text("00:11:22:33:44:55");
    assert!(!form.shows("device-mac-wrong"));
    form.click("save-device");
    closed(&stage, &main);
    assert_eq!(devices(&stage)[0].name, "Attic");
}

/// The packets go to a stand-in: nothing leaves this computer.
#[gpui::test]
fn a_wake_says_what_was_sent_and_a_test_whether_somebody_answered(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-devices");
    adds_attic(&stage, &main);
    main.click("wake-1");
    stage.until("what was sent", || main.shows("Through en0 to 192.0.2.255: 3 of 3 sent"));
    main.click("test-wake-1");
    stage.until("the test has ended", || {
        devices(&stage)[0].last_wake.as_ref().is_some_and(|last| last.tested && !last.ok)
    });
    stage.until("what to check stands there", || {
        main.shows("No answer in 120 s: it may be off at the wall, have Wake-on-LAN off, or block ping.")
    });
    stage.until("it can be woken again", || main.shows("run"));
    main.click("remove-device-1");
    dialog(&stage, &main).click("Remove computer");
    stage.until("it is gone", || main.shows("no-devices"));
    assert!(devices(&stage).is_empty());
}

/// While a wake is on its way, the buttons of its computer are off.
#[gpui::test]
fn one_computer_is_never_woken_twice_at_once(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-devices");
    adds_attic(&stage, &main);
    let device = devices(&stage).remove(0);
    let (page, tab) = alone(&stage, |_, cx| super::devices::Devices::new(cx));
    stage.until("the computer is there", || page.shows("wake-1"));
    stage.cx.update(|cx| tab.update(cx, |tab, cx| tab.waits_for(&device, cx)));
    page.click_off("wake-1").click_off("test-wake-1").click_off("remove-device-1");
    stage.cx.run_until_parked();
    assert_eq!(devices(&stage), [device], "nothing was sent and nothing removed");
}

#[gpui::test]
fn a_computer_from_the_network_fills_the_form(cx: &mut TestAppContext) {
    use super::devices::Near;
    let (stage, main) = power(cx, "tab-devices");
    stage.until("the computers are known", || main.shows("look-near"));
    assert!(!main.shows("nobody-near"), "nobody has looked yet");
    main.click("look-near");
    stage.until("nobody is there", || main.shows("nobody-near"));
    let near = dyno_core::wol::Neighbour {
        mac: dyno_core::wol::Mac([0, 0x11, 0x22, 0x33, 0x44, 0x66]),
        ip: "192.0.2.9".into(),
        interface: "en0".into(),
        state: dyno_core::wol::NeighbourState::Reachable,
        name: dyno_core::metrics::Reading::Available(Some("nas".into())),
    };
    let hears = |entries, left_out: Option<&str>| {
        let near = dyno_core::wol::Neighbours {
            entries,
            left_out: left_out.map(Into::into),
        };
        stage.cx.update(|cx| {
            let read = crate::data::Asked::<Near>::kept(cx);
            read.update(cx, |read, cx| read.answer(Ok(near), cx));
        });
    };
    hears(vec![], Some("Computers with an IPv4 address are missing."));
    stage.until("it says what is missing", || main.shows("near-left-out"));
    assert!(!main.shows("nobody-near"), "half a look is not nobody");
    hears(vec![near], None);
    main.click("add-near-00:11:22:33:44:66-192.0.2.9");
    dialog(&stage, &main).click("save-device");
    closed(&stage, &main);
    let saved = devices(&stage).remove(0);
    assert_eq!((saved.name.as_str(), saved.last_ip.as_deref()), ("nas", Some("192.0.2.9")));
}

#[gpui::test]
fn turned_off_no_computer_can_be_woken(cx: &mut TestAppContext) {
    let off = serde_json::json!({ "power": { "wol": { "enabled": false } } });
    let stage = Stage::with_settings(cx, &off);
    let main = stage.main();
    main.resize(1200.0, 1600.0);
    main.click("power").click("tab-devices");
    stage.until("the reason", || main.shows("off-in-settings"));
    assert!(!main.shows("add-device") && !main.shows("look-near"));
}

#[gpui::test]
fn without_a_network_card_the_page_says_why_nothing_can_be_sent(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-devices");
    adds_attic(&stage, &main);
    told(&stage).wol_changed(dyno_core::wol::WolView {
        enabled: true,
        devices: devices(&stage),
        can_send: Capability::CantTell {
            reason: "No network card with an IPv4 address is connected.".into(),
        },
    });
    stage.until("it says so", || main.shows("cannot-send"));
    main.click_off("wake-1");
    stage.cx.run_until_parked();
    assert!(devices(&stage)[0].last_wake.is_none());
}

/// What the system doesn't tell is never "fine".
#[gpui::test]
fn each_setting_of_this_computer_has_its_verdict(cx: &mut TestAppContext) {
    use dyno_core::wol::{readiness::firmware_item, ThisPcWol};
    let (stage, main) = power(cx, "tab-devices");
    stage.until("the settings were asked for", || main.shows("nothing-found"));
    stage.cx.update(|cx| {
        let read = crate::data::Asked::<super::devices::ThisOne>::kept(cx);
        let ready = ThisPcWol {
            items: vec![firmware_item()],
        };
        read.update(cx, |read, cx| read.answer(Ok(ready), cx));
    });
    assert!(main.shows("BIOS or UEFI setting") && main.shows("Not known") && !main.shows("Fine"));
}

fn schedules(stage: &Stage) -> Vec<dyno_core::power::schedule::WakeSchedule> {
    match stage.link().call(Request::PowerWakes).unwrap() {
        Reply::PowerWakes(view) => view.rows.into_iter().map(|row| row.entry).collect(),
        other => panic!("{other:?}"),
    }
}

fn wakes(
    route: dyno_core::power::schedule::WakeRouteState,
    state: dyno_core::power::schedule::RowState,
) -> dyno_core::power::schedule::WakesView {
    dyno_core::power::schedule::WakesView {
        rows: vec![dyno_core::power::schedule::WakeRow {
            entry: dyno_core::power::schedule::WakeSchedule {
                id: 1,
                name: "Morning".into(),
                stay_awake_minutes: Some(30),
                ..Default::default()
            },
            state,
        }],
        route,
    }
}

#[gpui::test]
fn a_schedule_is_added_on_chosen_days_changed_and_removed(cx: &mut TestAppContext) {
    use dyno_core::power::schedule::Repeat;
    let (stage, main) = power(cx, "tab-schedule");
    stage.until("the schedules are known", || main.shows("no-schedules"));
    main.click("turn-on");
    stage.until("scheduled wake is on", || !main.shows("wake-off"));
    main.click("add-schedule");
    let form = dialog(&stage, &main);
    form.click("schedule-name").type_text("Morning");
    replaces(&form, "schedule-at", "6:75");
    form.click("schedule-name").press("enter");
    assert!(form.shows("schedule-at-wrong"));
    // The keyboard is in the field that is wrong.
    form.press("secondary-a").type_text("6:30").press("enter");
    closed(&stage, &main);
    let saved = schedules(&stage).remove(0);
    assert_eq!(
        (saved.minute_of_day, saved.repeat, saved.stay_awake_minutes),
        (390, Repeat::Daily, Some(30))
    );

    let changed = dyno_core::power::schedule::WakeInput {
        repeat: Repeat::Days { mask: 0 },
        ..super::schedule_model::of(&saved)
    };
    stage.cx.update(|cx| {
        cx.defer(move |cx| {
            let window = main_window(cx);
            window
                .update(cx, |_, window, cx| super::schedule_form::show(changed, window, cx))
                .unwrap();
        });
    });
    let form = dialog(&stage, &main);
    form.click("schedule-name").press("enter");
    assert!(form.shows("schedule-repeat-wrong"), "no day is chosen");
    form.click("workdays").click("day-0");
    form.click("schedule-stays").press("secondary-a backspace enter");
    assert!(form.shows("schedule-stays-wrong"), "nothing would happen after the wake");
    replaces(&form, "schedule-stays", "30");
    form.press("enter");
    closed(&stage, &main);
    assert_eq!(schedules(&stage)[0].repeat, Repeat::Days { mask: 0b001_1110 });

    main.click("remove-schedule-1");
    dialog(&stage, &main).click("Remove schedule");
    stage.until("it is gone", || main.shows("no-schedules"));
    assert!(schedules(&stage).is_empty());
}

/// Each choice of the form is seen in what the agent keeps, and the list opens the form with it.
#[gpui::test]
fn a_schedule_keeps_whom_it_wakes_how_often_its_job_and_whether_it_is_on(cx: &mut TestAppContext) {
    use dyno_core::power::schedule::{DynoJob, Repeat};
    use dyno_core::wol::{SecureOnEdit, WolDeviceInput};
    let (stage, main) = power(cx, "tab-schedule");
    for (name, mac) in [("Attic", "02:00:5e:10:00:01"), ("Cellar", "02:00:5e:10:00:02")] {
        let device = WolDeviceInput {
            id: None,
            name: name.into(),
            mac: mac.into(),
            last_ip: None,
            interface: None,
            secure_on: SecureOnEdit::Keep,
        };
        stage.link().call(Request::WolSave { device }).unwrap();
    }
    stage.until("the schedules are known", || main.shows("no-schedules"));
    main.click("turn-on");
    stage.until("scheduled wake is on", || !main.shows("wake-off"));
    main.click("add-schedule");
    let form = dialog(&stage, &main);
    form.click("schedule-name").type_text("Morning");
    replaces(&form, "schedule-at", "6:30");
    form.click("schedule-repeat").click("entry-once");
    // The rest is below the edge.
    form.scroll("schedule-stays", 0.0, -1000.0);
    form.click("wakes-2").click("schedule-job").click("save-schedule");
    closed(&stage, &main);
    let kept = |stage: &Stage| {
        let saved = schedules(stage).remove(0);
        (saved.repeat, saved.wake_devices, saved.job, saved.enabled)
    };
    let job = Some(DynoJob::SoftwareInventory);
    assert_eq!(kept(&stage), (Repeat::Once, vec![2], job, true));

    stage.until("it is in the list", || main.shows("change-schedule-1"));
    main.click("change-schedule-1");
    let form = dialog(&stage, &main);
    form.scroll("schedule-stays", 0.0, -1000.0);
    form.click("wakes-1").click("wakes-2").click("schedule-on").click("save-schedule");
    closed(&stage, &main);
    assert_eq!(kept(&stage), (Repeat::Once, vec![1], job, false), "the rest stays");
}

/// What was not saved is said, and what the person typed or chose stays.
#[gpui::test]
fn a_rule_or_a_timed_action_that_was_not_saved_says_why(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("save-rule"));
    let before = settings(&stage).power;
    let restored = stage.settings_cannot_be_written();
    replaces(&main, "idle-after", "15");
    main.click("save-rule");
    stage.until("why the rule was not saved", || main.shows("rule-problem"));
    main.click("timed-at").type_text("23:30").click("add-timed");
    stage.until("why the action was not saved", || main.shows("timed-problem"));
    let now = settings(&stage).power;
    assert_eq!((now.idle, now.timed), (before.idle, before.timed));
    restored();
    main.click("save-rule");
    stage.until("the rule that was typed is saved", || settings(&stage).power.idle.after_secs == 900);
    main.click("add-timed");
    stage.until("the action is there", || settings(&stage).power.timed.entries.len() == 1);
    stage.until("nothing is said any more", || {
        !main.shows("rule-problem") && !main.shows("timed-problem")
    });
}

/// The part was turned off in the settings while its form was open: the form says so and keeps what was typed.
#[gpui::test]
fn a_form_that_was_not_saved_says_why_and_stays(cx: &mut TestAppContext) {
    let on = serde_json::json!({ "power": { "wake": { "enabled": true } } });
    let stage = Stage::with_settings(cx, &on);
    let main = stage.main();
    main.resize(1200.0, 1600.0);
    main.click("power");
    let commands = stage.cx.read(|cx| crate::data::link(cx).read(cx).commands().clone());
    let turns = |on: bool| {
        let change = |s: &mut dyno_core::settings::Settings| {
            (s.power.wol.enabled, s.power.wake.enabled) = (on, on);
            Ok(())
        };
        crate::pages::saved::change_with(&commands, change).unwrap();
    };
    let forms = [
        ("tab-devices", "add-device", "device-name", "device-problem"),
        ("tab-schedule", "add-schedule", "schedule-name", "schedule-problem"),
    ];
    for (tab, add, name, problem) in forms {
        main.click(tab);
        stage.until("something can be added", || main.shows(add));
        // The button is off until the state is known.
        stage.until("no question is on its way", || stage.cx.read(crate::pages::told::at_rest));
        main.click(add);
        let form = dialog(&stage, &main);
        form.click(name).type_text("Attic");
        if tab == "tab-devices" {
            form.click("device-mac").type_text("00:11:22:33:44:55");
        }
        turns(false);
        form.press("enter");
        stage.until("why it was not saved", || form.shows(problem));
        turns(true);
        form.press("enter");
        closed(&stage, &main);
    }
    assert_eq!(devices(&stage)[0].name, "Attic");
    assert_eq!(schedules(&stage)[0].name, "Attic");
}

/// What this system can't do is off, with its reason, in the rule and among the timed actions.
#[gpui::test]
fn an_action_that_the_system_cannot_do_is_off_and_says_why(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    let stage = Stage::new(cx);
    let (page, tab) = alone(&stage, super::sleep::Sleep::new);
    stage.until("the rules are known", || page.shows("save-rule"));
    // One is chosen while the system still can.
    page.click("timed-action-1");
    replaces(&page, "timed-at", "23:00");
    let view = has(&stage);
    let caps = PowerCaps {
        hibernate: Capability::CantTell {
            reason: "the disk has no room for it".into(),
        },
        ..view.caps.clone()
    };
    told(&stage).power_changed(PowerView { caps, ..view });
    let why = "Hibernate is not available here: the disk has no room for it";
    stage.until("it says why", || page.shows(why));
    page.click_off("add-timed");
    stage.until("nothing is on its way", || stage.cx.read(crate::pages::told::at_rest));
    assert!(settings(&stage).power.timed.entries.is_empty(), "it can't be added");
    let chosen = || stage.cx.read(|cx| tab.read(cx).chosen());
    page.click("timed-action-0").click_off("idle-action-1").click_off("timed-action-1");
    assert_eq!(chosen(), [IdleAction::Sleep; 2], "it can't be chosen");
    page.click("idle-action-2").click("timed-action-2");
    assert_eq!(chosen(), [IdleAction::ShutDown; 2]);
}

/// Each tab says at the top what it is for.
#[gpui::test]
fn each_tab_says_what_it_is_for(cx: &mut TestAppContext) {
    let (_stage, main) = power(cx, "tab-awake");
    let says = [
        ("tab-awake", "Keep your computer awake when you ask."),
        ("tab-rules", "Sleep, hibernate or shut down when you are away,"),
        ("tab-energy", "How long this computer was on and asleep,"),
        ("tab-devices", "Wake computers on your network that are asleep or off,"),
        ("tab-schedule", "Wake this computer at a time you choose,"),
    ];
    for (tab, words) in says {
        main.click(tab);
        let whole = super::ABOUT.iter().find(|about| about.starts_with(words)).unwrap();
        assert!(main.shows(whole), "{tab}");
        assert_eq!(super::ABOUT.iter().filter(|about| main.shows(about)).count(), 1, "{tab}");
    }
}

fn main_window(cx: &gpui::App) -> gpui::AnyWindowHandle {
    paddock_desktop::windows::get("main", cx).unwrap()
}

/// Turned off, nothing can be added, and one button turns it on.
#[gpui::test]
fn turned_off_a_schedule_is_paused(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-schedule");
    stage.until("it says so", || main.shows("wake-off"));
    main.click_off("add-schedule");
    stage.cx.run_until_parked();
    assert!(stage
        .cx
        .read(|cx| paddock_desktop::dialogs::blocking(main.window().window_id(), cx))
        .is_none());
}

#[gpui::test]
fn a_wake_that_is_not_set_says_why_and_how_to_go_on(cx: &mut TestAppContext) {
    use dyno_core::power::schedule::{RowState, WakeRouteState};
    let on = serde_json::json!({ "power": { "wake": { "enabled": true } } });
    let stage = Stage::with_settings(cx, &on);
    let main = stage.main();
    main.resize(1200.0, 1600.0);
    main.click("power").click("tab-schedule");
    stage.until("the schedules are known", || main.shows("no-schedules"));
    let sent = |route, state| {
        told(&stage).wakes_changed(wakes(route, state));
        stage.cx.run_until_parked();
    };
    let failed = || RowState::Failed {
        why: "It was refused.".into(),
    };
    sent(WakeRouteState::HelperReady, failed());
    assert!(main.shows("Not set") && main.shows("not-set") && main.shows("set-again-1"));
    main.click("set-again-1");
    // The agent of this test has no such schedule, and what it says stands on the page.
    stage.until("the agent was asked", || main.shows("problem"));
    let reason = || "No helper.".to_owned();
    sent(WakeRouteState::NeedsHelper { reason: reason() }, RowState::NeedsHelper);
    assert!(main.shows("Needs the helper") && main.shows("open-helper") && !main.shows("set-again-1"));
    // Where nothing can set a wake, trying again changes nothing.
    sent(WakeRouteState::Unavailable { reason: reason() }, failed());
    assert!(main.shows("route") && !main.shows("set-again-1") && !main.shows("open-helper"));
    main.click_off("add-schedule");
    stage.cx.run_until_parked();
    assert!(stage
        .cx
        .read(|cx| paddock_desktop::dialogs::blocking(main.window().window_id(), cx))
        .is_none());
    let agent = WakeRouteState::Agent {
        note: "Windows wakes it.".into(),
        cant_tell: vec!["Dyno can't tell about wake timers.".into()],
    };
    sent(agent, RowState::Paused);
    assert!(main.shows("Dyno can't tell about wake timers.") && main.shows("Paused"));
}

/// What the page asked for didn't come: the reason stands there, and "Try again" asks the real agent.
#[gpui::test]
fn what_could_not_be_read_says_why_and_can_be_asked_for_again(cx: &mut TestAppContext) {
    use crate::data::{Asked, Question};
    fn fails<Q: Question>(stage: &Stage) {
        told(stage);
        let read = stage.cx.update(Asked::<Q>::kept);
        stage.until("no question is on its way", || !stage.cx.read(|cx| read.read(cx).is_asking()));
        let why = crate::dto::CommandError::internal("The helper is busy.");
        stage.cx.update(|cx| read.update(cx, |read, cx| read.answer(Err(why), cx)));
    }
    let (stage, main) = power(cx, "tab-energy");
    let asks_again = |button: &str| {
        stage.until("the reason", || main.shows("The helper is busy."));
        main.click(button);
        stage.until("it has answered", || !main.shows("The helper is busy."));
    };
    fails::<super::energy::Days>(&stage);
    asks_again("energy-again");
    main.click("tab-devices");
    stage.until("the computers are known", || main.shows("look-near"));
    fails::<super::devices::ThisOne>(&stage);
    asks_again("this-computer-again");
    main.click("look-near");
    stage.until("nobody is there", || main.shows("nobody-near"));
    fails::<super::devices::Near>(&stage);
    asks_again("near-again");
}

/// A wake that the agent refuses says why, and the next computer can still be woken.
#[gpui::test]
fn a_refused_wake_says_why_and_holds_no_other_up(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-devices");
    adds_attic(&stage, &main);
    let mut known = devices(&stage);
    known.push(dyno_core::wol::WolDevice {
        id: 99,
        name: "Cellar".into(),
        ..known[0].clone()
    });
    told(&stage).wol_changed(dyno_core::wol::WolView {
        enabled: true,
        devices: known,
        can_send: Capability::Known,
    });
    stage.until("both are there", || main.shows("wake-99"));
    main.click("wake-99");
    stage.until("the reason", || main.shows("wake-result-again"));
    assert!(devices(&stage)[0].last_wake.is_none());
    main.click("wake-1");
    stage.until("what was sent", || main.shows("Through en0 to 192.0.2.255: 3 of 3 sent"));
}

#[gpui::test]
fn a_test_wake_is_cancelled_with_its_button_and_says_so(cx: &mut TestAppContext) {
    let (stage, main) = power(cx, "tab-devices");
    adds_attic(&stage, &main);
    // Else the wake has ended before the button is there.
    let _held = stage.agent.fake.hold_wakes();
    main.click("test-wake-1");
    let cancel = || (1..50).map(|id| format!("job-cancel-{id}")).find(|button| main.shows(button));
    stage.until("it runs", || cancel().is_some());
    main.click(&cancel().unwrap());
    stage.until("it says so", || main.shows("Testing Attic: cancelled"));
}
