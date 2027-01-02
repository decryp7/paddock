//! The words and the form without a window, and the page in a window in memory with a real agent on a made-up computer.

use super::model::{also, change, sentence, value, waits, wrong_note, At, Clock, Draft};
use super::{asks, details, history, list, rule_window};
use crate::app::tests::Stage;
use crate::data::Asked;
use crate::dto::CommandError;
use crate::pages::sizes;
use dyno_agent::agent::lock;
use dyno_core::alarms::custom::{CustomAlertRule, CustomMetric, CustomOp};
use dyno_core::alarms::names::of_key as rule;
use dyno_core::alarms::{Alarm, AlarmChange, AlarmEvent, AlarmFilter, AlarmState, ChangeKind, Shelf};
use dyno_core::health::Severity;
use dyno_core::protocol::{Reply, Request};
use dyno_core::settings::Settings;
use dyno_core::time::Timestamp;
use dyno_core::widgets::Metric;
use gpui::number::Region;
use gpui::table::Rows;
use gpui::test_support::Page;
use gpui::{px, AppContext, Context, Entity, TestAppContext, Window};
use jiff::tz::TimeZone;

const NOON: i64 = 1_798_718_400_000;
const HOUR: i64 = 3_600_000;

fn alarm() -> Alarm {
    Alarm {
        id: 1,
        rule: "alert:lowDisk".into(),
        key: "alert:lowDisk:/".into(),
        severity: Severity::Warning,
        state: AlarmState::Active,
        title: "The disk is nearly full".into(),
        detail: "4 % are free".into(),
        first_seen: Timestamp(NOON),
        last_seen: Timestamp(NOON),
        repeat_count: 1,
        times_begun: 1,
        current_value: Some(4.0),
        metric: Some(Metric::DiskFree),
        notes: Vec::new(),
        acknowledged_at: None,
        cleared_at: None,
        shelved: None,
        muted: false,
        chattering: false,
        expires_at: None,
        not_known_since: None,
        shelved_at: None,
    }
}

fn own() -> CustomAlertRule {
    CustomAlertRule {
        id: "busy".into(),
        name: "Busy".into(),
        metric: CustomMetric::CpuTotal,
        op: CustomOp::Above,
        limit: 90.0,
        for_secs: 120,
        severity: Severity::Warning,
        enabled: true,
    }
}

#[test]
fn what_else_is_so_stands_behind_the_alarm() {
    let region = Region::new("en-US").unwrap();
    let clock = Clock {
        now: Timestamp(NOON),
        zone: TimeZone::UTC,
        region: &region,
    };
    let at = |t| clock.at(Timestamp(t));
    let says = |changes: fn(&mut Alarm), short| {
        let mut alarm = alarm();
        changes(&mut alarm);
        also(&alarm, short, &clock)
    };
    assert_eq!(says(|_| {}, false), "");
    let until = format!("Shelved until {}", at(NOON + HOUR));
    assert_eq!(says(|a| a.shelved = Some(Shelf::Until(Timestamp(NOON + HOUR))), false), until);
    assert_eq!(
        says(|a| a.shelved = Some(Shelf::Until(Timestamp(NOON - 1))), false),
        "",
        "a shelf that is over"
    );
    assert_eq!(
        says(|a| a.shelved = Some(Shelf::UntilReboot), false),
        "Shelved until the computer restarts"
    );
    let all = |a: &mut Alarm| {
        a.shelved = Some(Shelf::UntilReboot);
        (a.muted, a.chattering) = (true, true);
        a.not_known_since = Some(Timestamp(NOON - HOUR));
    };
    let since = format!("Not known since {}", at(NOON - HOUR));
    assert_eq!(says(all, true), format!("{since} · Shelved · Muted · Chattering"));
}

#[test]
fn a_rule_has_a_name_that_people_can_read() {
    for (key, name) in [
        ("threshold:gpu-load", "GPU load"),
        ("alert:longHighCpu", "Long high CPU"),
        ("alert:lowDisk", "Low disk"),
        ("alert:ssd-wear", "SSD wear"),
        ("crashLoop", "Crash loop"),
        ("network:newRemoteHost", "New remote host"),
        ("threshold:my_rule 2", "My rule 2"),
        ("überhitzung", "Überhitzung"),
        ("threshold:", "threshold:"),
        ("", ""),
    ] {
        assert_eq!(rule(key), name, "{key:?}");
    }
}

#[test]
fn a_rule_is_a_sentence() {
    let says = |changes: fn(&mut CustomAlertRule)| {
        let mut rule = own();
        changes(&mut rule);
        sentence(&rule, &Region::new("en-US").unwrap())
    };
    assert_eq!(says(|_| {}), "CPU is above 90\u{a0}% for 2 min");
    assert_eq!(says(|r| r.for_secs = 0), "CPU is above 90\u{a0}%");
    assert_eq!(says(|r| (r.limit, r.for_secs) = (7.25, 0)), "CPU is above 7.25\u{a0}%");
    assert_eq!(says(|r| r.for_secs = 45), "CPU is above 90\u{a0}% for 45 sec");
    let cold = |r: &mut CustomAlertRule| {
        (r.metric, r.op, r.limit, r.for_secs) = (CustomMetric::Temperature, CustomOp::Below, -2.5, 90);
    };
    assert_eq!(says(cold), "Temperature is below -2.5\u{a0}°C for 1 min 30 sec");
}

#[test]
fn a_value_has_the_unit_of_its_reading() {
    let region = Region::new("en-US").unwrap();
    assert_eq!(value(93.0, Some(&Metric::CpuTotal), &region).unwrap(), "93\u{a0}%");
    assert_eq!(value(71.5, Some(&Metric::Temperature), &region).unwrap(), "71.5\u{a0}°C");
    assert_eq!(value(1.2, None, &region), None, "1.2 of what?");
}

#[test]
fn a_change_of_the_mute_says_which_way() {
    let of = |kind, muted| {
        change(&AlarmChange {
            kind,
            alarm: Alarm { muted, ..alarm() },
            notify: false,
            at: Timestamp(NOON),
            ticket: 0,
        })
    };
    assert_eq!(of(ChangeKind::Muted, true), "Rule muted");
    assert_eq!(of(ChangeKind::Muted, false), "Rule unmuted");
    for (kind, words) in [
        (ChangeKind::Raised, "Raised"),
        (ChangeKind::Repeated, "Repeated"),
        (ChangeKind::Returned, "Returned to normal"),
        (ChangeKind::NotKnown, "Not known any more"),
        (ChangeKind::Acknowledged, "Acknowledged"),
        (ChangeKind::Shelved, "Shelved"),
        (ChangeKind::Unshelved, "Unshelved"),
        (ChangeKind::Noted, "Note added"),
        (ChangeKind::Chattering, "Started chattering"),
        (ChangeKind::Pruned, "Removed"),
    ] {
        assert_eq!(of(kind, true), words);
    }
}

#[test]
fn a_new_rule_begins_with_a_busy_processor() {
    let named = Draft {
        name: " Busy ".into(),
        ..Draft::new()
    };
    assert_eq!(named.rule(&[]), Ok(own()));
}

/// The form of a rule and back is the same rule.
#[test]
fn a_rule_that_is_only_opened_stays_as_it_is() {
    for (limit, for_secs) in [(90.0, 120), (12.5, 0), (0.0, 45), (100.0, 100), (7.25, 3600)] {
        let rule = CustomAlertRule { limit, for_secs, ..own() };
        assert_eq!(Draft::of(&rule).rule(std::slice::from_ref(&rule)), Ok(rule));
    }
}

#[test]
fn a_limit_and_a_hold_keep_their_value_in_another_unit() {
    for (typed, minutes, wanted) in [
        ("2", true, "120"),
        ("1.5", true, "90"),
        ("90", false, "1.5"),
        ("60", false, "1"),
        ("0", true, "0"),
        ("soon", true, "soon"),
    ] {
        let mut draft = Draft {
            hold: typed.into(),
            minutes,
            ..Draft::new()
        };
        draft.counts_in(minutes);
        assert_eq!(draft.hold, typed, "the unit is the same");
        draft.counts_in(!minutes);
        assert_eq!((draft.hold.as_str(), draft.minutes), (wanted, !minutes), "{typed}");
    }
    // Every whole second comes back from minutes as itself.
    for secs in 0..=3600 {
        let rule = CustomAlertRule { for_secs: secs, ..own() };
        let mut draft = Draft::of(&rule);
        draft.counts_in(false);
        draft.counts_in(true);
        assert_eq!(draft.rule(&[]).unwrap().for_secs, secs);
    }
}

#[test]
fn a_step_stays_inside_what_makes_sense() {
    let step = |metric, limit: &str, up| {
        let mut draft = Draft {
            metric,
            limit: limit.into(),
            ..Draft::new()
        };
        draft.steps(up);
        draft.limit
    };
    assert_eq!(step(CustomMetric::CpuTotal, "90", true), "95");
    assert_eq!(step(CustomMetric::CpuTotal, "98", true), "100");
    assert_eq!(step(CustomMetric::CpuTotal, "2", false), "0");
    assert_eq!(step(CustomMetric::Temperature, "80", true), "81");
    assert_eq!(step(CustomMetric::Temperature, "-50", false), "-50");
    assert_eq!(step(CustomMetric::Temperature, "150", true), "150");
    assert_eq!(step(CustomMetric::Temperature, "x", false), "-1");
    assert_eq!(step(CustomMetric::CpuTotal, "x", true), "5");
    assert_eq!(step(CustomMetric::CpuTotal, "64.1", false), "59.1");
    assert_eq!(step(CustomMetric::CpuTotal, "12,3", false), "7.3");
}

#[test]
fn what_is_wrong_stands_at_its_field() {
    let wrong = |changes: fn(&mut Draft)| {
        let mut draft = Draft {
            name: "Busy".into(),
            ..Draft::new()
        };
        changes(&mut draft);
        draft.rule(&[]).map(|_| ()).map_err(|(at, _)| at)
    };
    assert_eq!(wrong(|d| d.limit = "12,5".into()), Ok(()), "a comma counts");
    assert_eq!(wrong(|d| d.name = "  ".into()), Err(At::Name));
    assert_eq!(wrong(|d| d.name = "é".repeat(60)), Ok(()));
    assert_eq!(wrong(|d| d.name = "é".repeat(61)), Err(At::Name));
    for bad in ["", "x", "101", "-1", "nan", "inf", "1e1", "1.2.3"] {
        let draft = Draft {
            name: "Busy".into(),
            limit: bad.into(),
            ..Draft::new()
        };
        assert_eq!(draft.rule(&[]).unwrap_err().0, At::Limit, "{bad:?}");
    }
    assert_eq!(wrong(|d| d.limit = "-20".into()), Err(At::Limit));
    let cold = |d: &mut Draft| (d.metric, d.limit) = (CustomMetric::Temperature, "-20".into());
    assert_eq!(wrong(cold), Ok(()));
    assert_eq!(wrong(|d| d.hold = "60".into()), Ok(()));
    assert_eq!(wrong(|d| d.hold = "61".into()), Err(At::Hold));
    assert_eq!(wrong(|d| d.hold = "-1".into()), Err(At::Hold));
    assert_eq!(wrong(|d| (d.hold, d.minutes) = ("1.5".into(), false)), Err(At::Hold));
}

#[test]
fn a_new_rule_never_takes_the_place_of_another_one() {
    let id = |name: &str, taken: &[&str]| {
        let taken: Vec<_> = taken.iter().map(|id| CustomAlertRule { id: (*id).into(), ..own() }).collect();
        let draft = Draft {
            name: name.into(),
            ..Draft::new()
        };
        draft.rule(&taken).unwrap().id
    };
    assert_eq!(id("GPU load!", &[]), "gpu-load");
    assert_eq!(id("GPU load", &["gpu-load"]), "gpu-load-2");
    assert_eq!(id("GPU load", &["gpu-load", "gpu-load-2"]), "gpu-load-3");
    assert_eq!(id("Ünïcode name", &[]), "unicode-name");
    assert_eq!(id("過熱", &[]), "rule");
    assert_eq!(id(&"a".repeat(60), &[]), "a".repeat(40));
}

#[test]
fn a_note_has_a_length() {
    assert_eq!(wrong_note(&"é".repeat(200)), None);
    assert!(wrong_note(&"é".repeat(201)).is_some());
}

// From here on in a window.

fn page(cx: &TestAppContext, tab: &str) -> (Stage, Page) {
    let stage = Stage::new(cx);
    let main = shows(&stage, tab);
    (stage, main)
}

fn shows(stage: &Stage, tab: &str) -> Page {
    let main = stage.main();
    main.resize(1400.0, 1600.0);
    main.click("alarms").click(tab);
    main
}

/// Something happens in the agent, and it tells the windows.
fn happens(stage: &Stage, event: AlarmEvent) {
    let shared = stage.agent.shared();
    let changes = {
        let mut core = lock(&shared.core);
        let core = &mut *core;
        core.alarms.try_apply(&core.store, event).unwrap()
    };
    for change in &changes {
        shared.broadcast_alarm(change);
    }
}

/// The messages about the alarms leave the corner. Until then three of them lie over the lower rows of a small window.
fn corner_is_free(stage: &Stage) {
    stage
        .cx
        .update(|cx| paddock_desktop::notices::resolve_kind(crate::pages::messages::ALARMS, None, cx));
    stage.cx.run_until_parked();
}

fn raise(name: &str, severity: Severity, at: i64) -> AlarmEvent {
    AlarmEvent::Raise {
        rule: format!("alert:{name}"),
        key: format!("alert:{name}"),
        severity,
        title: format!("Title {name}"),
        detail: format!("Detail {name}"),
        value: Some(93.0),
        metric: Some(Metric::CpuTotal),
        ttl_ms: None,
        at: Timestamp(at),
    }
}

/// Some minutes ago.
fn ago(minutes: i64) -> i64 {
    jiff::Timestamp::now().as_millisecond() - minutes * 60_000
}

fn alarms(stage: &Stage) -> Vec<Alarm> {
    let filter = AlarmFilter {
        include_shelved: true,
        limit: 200,
        ..AlarmFilter::default()
    };
    match stage.link().call(Request::Alarms { filter }).unwrap() {
        Reply::AlarmList(list) => list.alarms,
        other => panic!("{other:?}"),
    }
}

fn the(stage: &Stage, name: &str) -> Alarm {
    let key = format!("alert:{name}");
    alarms(stage).into_iter().find(|a| a.key == key).unwrap()
}

fn settings(stage: &Stage) -> Settings {
    match stage.link().call(Request::Settings).unwrap() {
        Reply::Settings(settings) => *settings,
        other => panic!("{other:?}"),
    }
}

fn muted(stage: &Stage) -> Vec<String> {
    match stage.link().call(Request::AlarmStats).unwrap() {
        Reply::AlarmStats(stats) => stats.muted,
        other => panic!("{other:?}"),
    }
}

/// The dialog that the main window waits for.
fn dialog(stage: &Stage, main: &Page) -> Page {
    let of = main.window().window_id();
    let open = || stage.cx.read(|cx| paddock_desktop::dialogs::blocking(of, cx));
    stage.until("the dialog is open", || open().is_some());
    Page::new("dialog", open().unwrap(), &stage.cx)
}

fn is_closed(stage: &Stage, main: &Page) {
    let of = main.window().window_id();
    stage.until("the dialog is closed", || {
        stage.cx.read(|cx| paddock_desktop::dialogs::blocking(of, cx)).is_none()
    });
}

fn replaces(page: &Page, field: &str, text: &str) {
    page.click(field).press("secondary-a").type_text(text);
}

/// The alarms of [`three`], in the order in which they are raised.
const LOW: &str = "alarm-1";
const MID: &str = "alarm-2";
const HIGH: &str = "alarm-3";

/// The alarms in the list, from the first row on.
fn rows(main: &Page) -> Vec<&'static str> {
    let mut there: Vec<_> = [LOW, MID, HIGH]
        .into_iter()
        .filter_map(|n| main.bounds(n).map(|b| (b.origin.y, n)))
        .collect();
    there.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    there.into_iter().map(|(_, n)| n).collect()
}

/// Three alarms, `high` seen last.
fn three(stage: &Stage) {
    happens(stage, raise("low", Severity::Info, ago(30)));
    happens(stage, raise("mid", Severity::Warning, ago(20)));
    happens(stage, raise("high", Severity::Critical, ago(10)));
}

fn filled(cx: &TestAppContext) -> (Stage, Page) {
    let (stage, main) = page(cx, "tab-active");
    three(&stage);
    stage.until("the alarms are there", || main.shows("3 open · 3 not acknowledged"));
    (stage, main)
}

#[gpui::test]
fn without_an_alarm_the_page_says_what_will_come(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, "tab-active");
    stage.until("there is none", || main.shows("no-alarms"));
    assert!(!main.shows("acknowledge-all") && !main.shows("alarms-unread"));
}

fn unread_alarms(stage: &Stage) {
    let stats = dyno_core::alarms::AlarmStats {
        not_read: vec!["The alarms of the last run could not be read.".into()],
        ..Default::default()
    };
    stage.cx.update(|cx| {
        let asked = Asked::<asks::Stats>::kept(cx);
        asked.update(cx, |asked, cx| asked.answer(Ok(stats), cx));
    });
    stage.cx.run_until_parked();
}

/// "None" is said only when everything was read.
#[gpui::test]
fn alarms_that_could_not_be_read_are_not_none(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, "tab-active");
    stage.until("there is none", || main.shows("no-alarms"));
    unread_alarms(&stage);
    assert!(main.shows("alarms-unread") && main.shows("The alarms of the last run could not be read."));
    assert!(main.shows("no-readable-alarms") && !main.shows("no-alarms"));
}

#[gpui::test]
fn the_last_one_seen_stands_first_and_a_click_on_the_head_sorts(cx: &mut TestAppContext) {
    let (_stage, main) = filled(cx);
    assert_eq!(rows(&main), [HIGH, MID, LOW]);
    main.click("title-severity");
    assert_eq!(rows(&main), [HIGH, MID, LOW]);
    main.click("title-severity");
    assert_eq!(rows(&main), [LOW, MID, HIGH]);
    main.click("title-alarm");
    assert_eq!(rows(&main), [HIGH, LOW, MID]);
}

/// One request with all of them: with one for each, the second would find the first still on its way.
#[gpui::test]
fn acknowledge_all_is_one_request(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    assert!(main.shows("Acknowledge all (3)"));
    main.click("acknowledge-all");
    stage.until("all are acknowledged", || main.shows("3 open · 0 not acknowledged"));
    assert!(alarms(&stage).iter().all(|a| a.state == AlarmState::Acknowledged));
    assert!(!main.shows("acknowledge-all") && !main.shows("alarms-problem"));
}

/// The details take their place where rows stood, and the buttons in the rows move. A double click on an alarm presses none of them.
#[gpui::test]
fn a_double_click_on_an_alarm_only_shows_it(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, "tab-active");
    for n in 0..30 {
        happens(&stage, raise(&format!("n{n}"), Severity::Warning, ago(60 - n)));
    }
    let left = |n: usize| format!("30 open · {n} not acknowledged");
    stage.until("the alarms are there", || main.shows(&left(30)));
    corner_is_free(&stage);
    main.resize(1280.0, 800.0);
    // A button of the details, and the one in the row itself.
    for (row, button, after) in [("row-6", "details-acknowledge", 29), ("row-0", "acknowledge-30", 28)] {
        let before = main.bounds(row).unwrap();
        main.click(row);
        let both = main.bounds(button).unwrap().intersect(&before);
        assert!(
            both.size.width > px(4.0) && both.size.height > px(4.0),
            "{button} comes to where the row was"
        );
        main.click("close-details");
        let at = both.center();
        main.click_at(at).click_again_at(at);
        assert!(main.shows("details-acknowledge"), "the first click shows the alarm of {row}");
        stage.until("nothing is on its way", || stage.cx.read(crate::pages::told::at_rest));
        let waiting = alarms(&stage).iter().filter(|a| waits(a)).count();
        assert_eq!(waiting, after + 1, "the second click presses {button}");
        // A click of its own does.
        main.click_at(at);
        stage.until("this one is acknowledged", || main.shows(&left(after)));
        main.click("close-details");
    }
}

#[gpui::test]
fn a_cleared_alarm_goes_from_the_list(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    let id = the(&stage, "mid").id;
    main.click(&format!("acknowledge-{id}"));
    stage.until("it is acknowledged", || main.shows("3 open · 2 not acknowledged"));
    assert!(!main.shows("details-acknowledge"), "the button of a row opens nothing");
    main.click(MID);
    assert!(main.shows("details-acknowledge"));
    happens(
        &stage,
        AlarmEvent::Return {
            key: "alert:mid".into(),
            at: Timestamp(ago(1)),
        },
    );
    stage.until("it is gone", || main.shows("2 open · 2 not acknowledged"));
    assert_eq!(rows(&main), [HIGH, LOW]);
    assert!(main.shows("alarm-over") && !main.shows("details-acknowledge"));
}

#[gpui::test]
fn the_menu_acts_on_its_alarm_after_the_list_moved(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    main.click_other(HIGH);
    // Another alarm comes and stands above it now.
    happens(&stage, raise("low", Severity::Info, ago(0)));
    stage.until("the list moved", || rows(&main).first() == Some(&LOW));
    main.click("shelve-restart");
    stage.until("it is shelved", || the(&stage, "high").shelved == Some(Shelf::UntilReboot));
    assert!(alarms(&stage).iter().all(|a| a.shelved.is_none() || a.key == "alert:high"));
    stage.until("the row says so", || main.shows("Shelved"));
}

/// Unshelving stands in the menu only where it does something.
#[gpui::test]
fn a_shelved_alarm_can_be_brought_back(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    let id = the(&stage, "mid").id;
    main.click_other(MID);
    assert!(main.shows("shelve-hour") && !main.shows("unshelve"));
    main.press("escape");
    main.click(&format!("shelve-{id}"));
    stage.until("it is shelved", || the(&stage, "mid").shelved.is_some());
    let shelved = the(&stage, "mid");
    let hour = shelved.shelved_at.map(|at| Shelf::Until(at.plus(HOUR)));
    assert_eq!(shelved.shelved, hour, "its button says one hour");
    stage.until("the row says so", || main.shows("Shelved"));
    main.click_other(MID).click("unshelve");
    stage.until("it is back", || the(&stage, "mid").shelved.is_none());
}

#[gpui::test]
fn escape_closes_the_details_and_the_list_has_the_keyboard(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    main.click(MID);
    assert!(main.shows("details-acknowledge") && main.shows("Detail mid"));
    main.click("note").press("escape");
    stage.rests();
    assert!(!main.shows("details-acknowledge"));
    main.press("down");
    stage.until("the next row is open", || {
        main.shows("Detail low") && main.shows("details-acknowledge")
    });
}

#[gpui::test]
fn the_details_show_the_changes_and_act(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    main.click(HIGH);
    stage.until("the changes are read", || main.shows("Raised"));
    main.click("details-shelve-tomorrow");
    stage.until("the change is there", || main.shows("details-unshelve"));
    main.click("details-acknowledge");
    stage.until("it is acknowledged", || the(&stage, "high").state == AlarmState::Acknowledged);
    main.click("details-unshelve");
    stage.until("it is back", || the(&stage, "high").shelved.is_none());
    main.click("details-mute");
    stage.until("it is muted", || muted(&stage) == ["alert:high"]);
    stage.until("the button says so", || main.shows("Unmute rule"));
    main.click("details-mute");
    stage.until("it is not muted", || muted(&stage).is_empty());
    main.click("close-details");
    assert!(!main.shows("details-acknowledge") && !main.shows("close-details"));
    main.click(HIGH).click("details-recorder");
    stage.until("the recorder is open", || main.shows("no-captures"));
}

/// "Add note…" puts the cursor into the field, and Enter adds what was typed.
#[gpui::test]
fn a_note_is_added_and_the_field_is_empty_then(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    main.click_other(LOW).click("note");
    main.type_text("Seen it").press("enter");
    stage.until("the agent has it", || the(&stage, "low").notes.iter().any(|n| n.text == "Seen it"));
    stage.until("it stands there", || main.shows("Seen it"));
    main.press("enter");
    stage.rests();
    assert_eq!(the(&stage, "low").notes.len(), 1, "an empty note is none");
    stage.until("the change is there", || main.shows("Note added"));
    // Another alarm shows only what happened to itself.
    main.click(MID);
    stage.until("its changes are read", || main.shows("Raised"));
    assert!(!main.shows("Seen it") && !main.shows("Note added"));
}

/// A part of the page in a window of its own, so that a test can reach into it.
fn alone<V: gpui::Render>(
    stage: &Stage,
    make: impl FnOnce(&mut gpui::Window, &mut gpui::Context<V>) -> V + 'static,
) -> (Page, gpui::Entity<V>) {
    let (page, view) = stage.alone("alone", make);
    page.resize(500.0, 1400.0);
    (page, view)
}

#[gpui::test]
fn a_note_that_failed_stays_in_the_field(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (page, view) = alone(&stage, |window, cx| details::Details::new(alarm(), window, cx));
    page.click("note").type_text("Keep me");
    stage.agent_goes();
    page.click("add-note");
    stage.until("it says why", || page.shows("note-wrong"));
    assert_eq!(stage.cx.read(|cx| view.read(cx).typed.read(cx).value()), "Keep me");
}

/// A change log that can't be read is not an alarm to which nothing happened.
#[gpui::test]
fn changes_that_cant_be_read_are_not_no_changes(cx: &mut TestAppContext) {
    const NONE: &str = "No changes are kept of this alarm.";
    let stage = Stage::new(cx);
    let (page, view) = alone(&stage, |window, cx| details::Details::new(alarm(), window, cx));
    stage.until("there are none", || page.shows(NONE));
    let answers = |said| {
        stage.cx.update(|cx| {
            let asked = view.read(cx).changes.read(cx).asked.clone();
            asked.update(cx, |asked, cx| {
                *asked = Asked::new(cx);
                asked.answer(said, cx);
            });
        });
        stage.cx.run_until_parked();
    };
    answers(Err(CommandError::internal("The history is damaged.")));
    assert!(page.shows("The history is damaged.") && !page.shows(NONE));
    answers(Ok(Vec::new()));
    assert!(page.shows(NONE));
}

/// The agent's own answer is the list, so a change that was sent and asked for as well is there once.
#[gpui::test]
fn a_pushed_change_is_there_once_and_the_newest_stands_first(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (page, view) = alone(&stage, |_, cx| history::History::new(cx));
    let says = |place| {
        stage.cx.read(|cx| {
            let table = view.read(cx).table.read(cx);
            ["change", "alarm", "rule"].map(|column| table.rows().text(place, column, cx).to_string())
        })
    };
    stage.until("there is none", || page.shows("no-history"));
    happens(&stage, raise("mid", Severity::Warning, ago(5)));
    stage.until("it is there", || page.shows("row-0"));
    stage.later(std::time::Duration::from_secs(31));
    // The second answer is in.
    stage.rests();
    assert!(!page.shows("row-1"));
    let of = |change: &str| [change, "Title mid", "Mid"].map(String::from);
    assert_eq!(says(0), of("Raised"));
    let ids = vec![the(&stage, "mid").id];
    happens(
        &stage,
        AlarmEvent::Acknowledge {
            ids,
            at: Timestamp(ago(1)),
        },
    );
    stage.until("the next one is there", || page.shows("row-1"));
    assert_eq!([says(0), says(1)], [of("Acknowledged"), of("Raised")]);
}

/// News can get lost: the page asks by itself as well.
#[gpui::test]
fn an_alarm_whose_news_was_lost_comes_with_the_next_question(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, "tab-active");
    stage.until("there is none", || main.shows("no-alarms"));
    let shared = stage.agent.shared();
    let mut core = lock(&shared.core);
    let core_now = &mut *core;
    core_now
        .alarms
        .try_apply(&core_now.store, raise("mid", Severity::Warning, ago(1)))
        .unwrap();
    drop(core);
    stage.rests();
    assert!(main.shows("no-alarms"));
    stage.later(std::time::Duration::from_secs(31));
    stage.until("it is there", || main.shows(LOW));
}

/// 1.1.0 knew that a rule was muted only from its open alarms.
#[gpui::test]
fn a_muted_rule_without_an_open_alarm_can_be_unmuted(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, "tab-rules");
    let rule = "alert:longHighCpu".to_owned();
    stage.link().call(Request::MuteRule { rule, muted: true }).unwrap();
    stage.later(std::time::Duration::from_secs(31));
    stage.until("it is listed", || main.shows("unmute-alert:longHighCpu"));
    assert!(main.shows("Long high CPU") && !main.shows("row-0"));
    main.click("unmute-alert:longHighCpu");
    stage.until("it is not muted", || muted(&stage).is_empty());
    stage.until("the page knows", || !main.shows("Muted rules"));
}

#[gpui::test]
fn a_noisy_rule_can_be_muted(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, "tab-rules");
    stage.until("none fired", || main.shows("No rule has fired lately."));
    assert!(main.shows("Nothing to adjust.") && main.shows("No alarm has been acknowledged yet."));
    three(&stage);
    stage.until("it is listed", || main.shows("mute-alert:mid"));
    main.click("mute-alert:mid");
    stage.until("it is muted", || muted(&stage) == ["alert:mid"]);
    stage.until("the page knows", || main.shows("Muted rules") && main.shows("unmute-alert:mid"));
    assert!(!main.shows("mute-alert:mid"));
}

#[gpui::test]
fn a_rule_is_made_changed_turned_off_and_deleted(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("add-rule"));
    main.click("add-rule");
    let form = dialog(&stage, &main);
    assert!(form.shows("Cancel") && form.shows("Add rule"));
    form.click("rule-name").type_text("Busy").press("enter");
    is_closed(&stage, &main);
    assert_eq!(settings(&stage).custom_alerts, [own()]);
    stage.until("it is listed", || main.shows("Busy: CPU is above 90\u{a0}% for 2 min"));

    main.click("edit-rule-busy");
    let form = dialog(&stage, &main);
    form.click("below");
    replaces(&form, "rule-limit", "75,5");
    form.press("enter");
    is_closed(&stage, &main);
    let changed = CustomAlertRule {
        limit: 75.5,
        op: CustomOp::Below,
        ..own()
    };
    assert_eq!(settings(&stage).custom_alerts, std::slice::from_ref(&changed));

    stage.until("the change is listed", || main.shows("Busy: CPU is below 75.5\u{a0}% for 2 min"));
    main.click("rule-busy");
    stage.until("it is off", || !settings(&stage).custom_alerts[0].enabled);
    assert_eq!(settings(&stage).custom_alerts, [CustomAlertRule { enabled: false, ..changed }]);

    stage.until("the page is ready", || main.shows("delete-rule-busy"));
    main.click("delete-rule-busy");
    let asks = dialog(&stage, &main);
    assert!(asks.shows("Delete “Busy”?"));
    asks.press("escape");
    is_closed(&stage, &main);
    assert_eq!(settings(&stage).custom_alerts.len(), 1);
    main.click("delete-rule-busy");
    dialog(&stage, &main).click("delete");
    stage.until("it is gone", || settings(&stage).custom_alerts.is_empty());
    stage.until("the page knows", || !main.shows("delete-rule-busy"));
    stage.rests();
    assert!(!main.shows("rules-problem"));
}

#[gpui::test]
fn a_refused_rule_stays_in_its_window(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("add-rule"));
    main.click("add-rule");
    let form = dialog(&stage, &main);
    form.click("rule-name").press("enter");
    assert!(form.shows("rule-name-wrong"), "nothing was sent");
    form.click("rule-name").type_text("Keep me");
    assert!(!form.shows("rule-name-wrong"));
    stage.agent_goes();
    form.press("enter");
    stage.until("it says why", || form.shows("rule-problem"));
    assert!(!saved(&stage));
    stage.next_agent();
    form.press("enter");
    is_closed(&stage, &main);
    assert!(saved(&stage), "the second try");
}

fn saved(stage: &Stage) -> bool {
    std::fs::read_to_string(stage.settings_file()).unwrap().contains("Keep me")
}

/// The form with its buttons, in a window that can be as high as it needs.
struct Whole {
    form: Entity<rule_window::Form>,
    _changes: gpui::Subscription,
}

fn whole_form(draft: Draft, window: &mut Window, cx: &mut Context<Whole>) -> Whole {
    let form = cx.new(|cx| rule_window::Form::new(draft, window, cx));
    Whole {
        _changes: cx.observe(&form, |_, _, cx| cx.notify()),
        form,
    }
}

impl gpui::Render for Whole {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        use gpui::{IntoElement, ParentElement};
        use paddock_desktop::dialogs::OwnButtons;
        let inside = self.form.update(cx, |form, cx| form.inside(window, cx).into_any_element());
        let buttons = self.form.update(cx, |form, cx| form.buttons(window, cx).into_any_element());
        crate::pages::parts::column(gpui::px(12.0)).child(inside).child(buttons)
    }
}

#[gpui::test]
fn the_unit_and_the_steps_change_the_numbers_in_the_form(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, "tab-rules");
    stage.until("the rules are known", || main.shows("add-rule"));
    main.click("add-rule");
    let form = dialog(&stage, &main);
    form.click("in-seconds").click("limit-up");
    form.click("rule-name").type_text("Busy").press("enter");
    is_closed(&stage, &main);
    let first = CustomAlertRule { limit: 95.0, ..own() };
    assert_eq!(settings(&stage).custom_alerts, std::slice::from_ref(&first));

    // A second one of the same name is another rule. The form alone: its lower choices are below the edge of a test's display.
    stage.until("the page knows the first one", || main.shows("edit-rule-busy"));
    let (form, _) = alone(&stage, |window, cx| whole_form(Draft::new(), window, cx));
    form.click("critical").click("in-minutes").click("limit-down");
    form.click("rule-name").type_text("Busy").click("save-rule");
    stage.until("it is saved", || settings(&stage).custom_alerts.len() == 2);
    let second = CustomAlertRule {
        id: "busy-2".into(),
        limit: 85.0,
        severity: Severity::Critical,
        ..own()
    };
    assert_eq!(settings(&stage).custom_alerts, [first, second]);
}

#[gpui::test]
fn each_switch_changes_only_its_own_setting(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, "tab-rules");
    stage.until("the settings are known", || main.shows("notifications"));
    let mut wanted = settings(&stage);
    assert!(wanted.notifications && !wanted.alarms.quiet.enabled);
    assert!(!wanted.network_alerts.new_exposed_listener && !wanted.network_alerts.new_remote_host);
    type Change = fn(&mut Settings);
    let steps: [(&str, Change); 4] = [
        ("notifications", |s| s.notifications = false),
        ("quiet", |s| s.alarms.quiet.enabled = true),
        ("new-listener", |s| s.network_alerts.new_exposed_listener = true),
        ("new-host", |s| s.network_alerts.new_remote_host = true),
    ];
    for (name, change) in steps {
        main.click(name);
        change(&mut wanted);
        stage.until(name, || settings(&stage).revision > wanted.revision);
        wanted.revision = settings(&stage).revision;
        assert_eq!(settings(&stage), wanted, "{name}");
        // The switches are off until the page heard that it is saved.
        stage.rests();
        stage.until("the page is at rest", || stage.cx.read(crate::pages::told::at_rest));
    }
    assert!(!main.shows("settings-problem"));
}

/// The page shows the old value until it has read the new one, and an end without an answer leads back, too.
#[gpui::test]
fn on_the_rules_only_what_was_clicked_waits(cx: &mut TestAppContext) {
    let stage = Stage::with_settings(cx, &serde_json::json!({ "customAlerts": [own()] }));
    let main = shows(&stage, "tab-rules");
    stage.until("the rules are known", || main.shows("rule-busy"));
    let all = ["rule-busy", "notifications", "new-listener", "new-host"];
    let are_on = || all.map(|one| main.is_on(one));
    assert_eq!(are_on(), [true; 4]);
    let held = stage.cx.update(crate::data::asked::hold::<Settings>);
    main.click("rule-busy");
    assert_eq!(are_on(), [false, true, true, true]);
    main.click("notifications");
    assert_eq!(are_on(), [false, false, true, true]);
    drop(held);
    stage.until("both can be used again", || are_on() == [true; 4]);
    let now = settings(&stage);
    assert!(!now.custom_alerts[0].enabled && !now.notifications);
    stage.agent_goes();
    main.click("notifications").click("rule-busy");
    stage.until("it says why", || main.shows("settings-problem") && main.shows("rules-problem"));
    stage.next_agent();
    stage.until("they can be used with the next agent", || are_on() == [true; 4]);
}

#[gpui::test]
fn quiet_hours_are_saved_when_the_time_is_whole(cx: &mut TestAppContext) {
    let on = serde_json::json!({ "alarms": { "quiet": { "enabled": true } } });
    let stage = Stage::with_settings(cx, &on);
    let main = shows(&stage, "tab-rules");
    stage.until("the hours are there", || main.shows("quiet-from"));
    let hours = || {
        let quiet = settings(&stage).alarms.quiet;
        (quiet.start_minute, quiet.end_minute)
    };
    assert_eq!(hours(), (22 * 60, 7 * 60));
    replaces(&main, "quiet-from", "21:");
    assert!(main.shows("quiet-wrong"));
    main.type_text("30");
    stage.until("it is saved", || hours() == (21 * 60 + 30, 7 * 60));
    assert!(!main.shows("quiet-wrong"));
    replaces(&main, "quiet-until", "21:30");
    assert!(main.shows("quiet-wrong"), "from and until are the same");
    replaces(&main, "quiet-until", "06:15");
    stage.until("it is saved", || hours() == (21 * 60 + 30, 6 * 60 + 15));
}

/// The columns that every width shows are always there.
#[test]
fn the_alarm_and_what_can_be_done_with_it_stand_at_every_width() {
    let ids: Vec<_> = list::columns().iter().map(|c| c.id).collect();
    assert_eq!(
        ids,
        ["severity", "alarm", "detail", "rule", "state", "first", "last", "count", "do"]
    );
}

#[gpui::test]
fn on_a_small_window_the_details_stand_below_and_the_list_stays(cx: &mut TestAppContext) {
    let (_stage, main) = filled(cx);
    main.resize(900.0, 700.0);
    main.click(HIGH);
    let bottom = |name| main.bounds(name).unwrap().bottom();
    assert!(main.shows(HIGH) && main.shows("close-details"));
    assert!(main.bounds("close-details").unwrap().origin.y > bottom("row-0"));
    sizes::fits_everywhere(&main);
}

/// Usual titles, and the longest state. The letters of a window in memory are wider than the real ones, each 7.8 px, so 34 of them here
/// stand for about 45.
#[gpui::test]
fn titles_and_states_stand_whole_in_a_usual_window(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, "tab-active");
    main.resize(1280.0, 800.0);
    let titles = [
        "GPU load is over its limit",
        "node is listening on TCP port 3000",
        "VirtualBox service keeps restarting",
    ];
    for (n, title) in titles.into_iter().enumerate() {
        let mut event = raise(&n.to_string(), Severity::Warning, ago(5));
        let AlarmEvent::Raise { title: words, .. } = &mut event else {
            unreachable!()
        };
        *words = title.into();
        happens(&stage, event);
    }
    let (key, at) = ("alert:0".into(), Timestamp(ago(1)));
    happens(&stage, AlarmEvent::Return { key, at });
    let returned = "Returned, not acknowledged";
    stage.until("they are there", || main.shows("row-2") && main.shows(returned));
    // By a name of its own, because the notice in the corner says the title too.
    let names = titles.map(|title| format!("title {title}"));
    let at = |id: &str| main.bounds(id).unwrap_or_else(|| panic!("{id}"));
    let cell = at("title-alarm");
    // Words that are cut off take all the room of their cell, up to the free 6 px at its side.
    for name in &names {
        let room = f32::from(cell.right() - at(name).right());
        assert!(room > 6.6, "{name}: {room} px to the end of its column");
    }
    // In these letters the longest state is cut off. In IBM Plex Sans, by the widths in its file, it takes 167.9 px.
    let state = f32::from(at(returned).size.width);
    assert!(state >= 167.9, "{returned}: room for {state} px");
    assert!(f32::from(at("title-state").size.width) <= 200.0);
    // Beside a second word a title is cut off earlier: then it is wider in a wide window.
    let wide = || names.each_ref().map(|name| f32::from(at(name).size.width));
    let usual = wide();
    main.resize(2400.0, 800.0);
    assert_eq!(usual, wide(), "{titles:?}");
}

#[gpui::test]
fn the_command_for_a_new_rule_shows_the_rules_and_the_form(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (main, page) = alone(&stage, super::Alarms::new);
    stage.until("it is there", || main.shows("tab-rules"));
    main.window()
        .update(&mut stage.cx.clone(), |_, window, cx| {
            page.update(cx, |page, cx| page.adds_rule(window, cx))
        })
        .unwrap();
    let form = dialog(&stage, &main);
    stage.until("the rules are known", || main.shows("add-rule"));
    assert!(form.shows("rule-name"));
    form.press("escape");
    is_closed(&stage, &main);
}

/// What the list says in this column, from the first row on.
fn column(stage: &Stage, tab: &gpui::Entity<super::active::Active>, column: &'static str) -> Vec<String> {
    stage.cx.read(|cx| {
        let table = tab.read(cx).table.read(cx);
        let rows = table.rows();
        (0..rows.count()).map(|place| rows.text(place, column, cx).to_string()).collect()
    })
}

#[gpui::test]
fn a_row_says_what_is_known_of_its_alarm(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (page, tab) = alone(&stage, super::active::Active::new);
    page.resize(1600.0, 900.0);
    three(&stage);
    for (name, more) in [("low", 9), ("mid", 8)] {
        for _ in 0..more {
            happens(&stage, raise(name, Severity::Info, ago(0)));
        }
    }
    let ids = vec![the(&stage, "high").id];
    happens(
        &stage,
        AlarmEvent::Acknowledge {
            ids,
            at: Timestamp(ago(0)),
        },
    );
    let (key, at) = ("alert:mid".to_owned(), Timestamp(ago(0)));
    happens(&stage, AlarmEvent::Return { key, at });
    let says = |of| column(&stage, &tab, of);
    stage.until("all of it came", || says("state").iter().any(|s| s == "Returned, not acknowledged"));
    page.click("title-count");
    // By the number, not by its first digit.
    assert_eq!(says("count"), ["×10", "×9", "×1"]);
    assert_eq!(says("alarm"), ["Title low", "Title mid", "Title high"]);
    assert_eq!(says("detail"), ["Detail low", "Detail mid", "Detail high"]);
    assert_eq!(says("rule"), ["Low", "Mid", "High"]);
    assert_eq!(says("state"), ["Active", "Returned, not acknowledged", "Acknowledged"]);
    assert_eq!(says("severity"), ["Info", "Warning", "Critical"]);
    assert!(page.shows("waits-0") && page.shows("waits-1") && !page.shows("waits-2"));
}

#[gpui::test]
fn the_menu_of_an_alarm_has_everything_that_can_be_done(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    main.click_other(HIGH);
    for id in [
        "acknowledge",
        "shelve-hour",
        "shelve-tomorrow",
        "shelve-restart",
        "note",
        "mute",
        "changes",
    ] {
        assert!(main.shows(id), "{id}");
    }
    main.click("mute");
    stage.until("it is muted", || muted(&stage) == ["alert:high"]);
    stage.until("the row says so", || main.shows("Muted"));
    main.click_other(HIGH);
    main.click("mute");
    stage.until("it is not muted", || muted(&stage).is_empty());
    stage.until("the row says so", || !main.shows("Muted"));
    main.click_other(HIGH).click("acknowledge");
    stage.until("it is acknowledged", || the(&stage, "high").state == AlarmState::Acknowledged);
    main.click_other(HIGH).click("changes");
    stage.until("its changes are there", || main.shows("Rule unmuted") && main.shows("Raised"));
}

/// An answer that never came is no empty list. Each tab says why, and offers to ask again.
#[gpui::test]
fn each_tab_says_what_it_could_not_read(cx: &mut TestAppContext) {
    fn fails<Q: crate::data::Question>(stage: &Stage, question: Q) {
        stage.cx.update(|cx| {
            let asked = Asked::<Q>::kept(cx);
            asked.update(cx, |asked, cx| {
                *asked = Asked::new(cx);
                asked.ask(question, cx);
                asked.answer(Err(CommandError::internal("The store is damaged.")), cx);
            });
        });
        stage.cx.run_until_parked();
    }
    let stage = Stage::new(cx);
    for (tab, none, again, breaks) in [
        ("tab-active", "no-alarms", "alarms-again", (|s| fails(s, asks::Open)) as fn(&Stage)),
        ("tab-active", "no-alarms", "alarms-again", |s| fails(s, asks::Stats)),
        ("tab-history", "no-history", "alarm-history-again", |s| {
            fails(s, asks::Changes(None))
        }),
        ("tab-rules", "add-rule", "alarm-rules-again", |s| fails(s, asks::Stats)),
    ] {
        let main = shows(&stage, tab);
        stage.until("it is read", || main.shows(none));
        breaks(&stage);
        assert!(main.shows("The store is damaged.") && !main.shows(none), "{tab}");
        main.click(again);
        stage.until("it is read again", || main.shows(none) && !main.shows("The store is damaged."));
    }
}

/// Without the settings nobody knows which rules there are. That is not "no rules", and nothing can be added.
#[gpui::test]
fn the_rules_tab_says_that_the_settings_could_not_be_read(cx: &mut TestAppContext) {
    use crate::pages::told::{at_rest, Told};
    let (stage, main) = page(cx, "tab-rules");
    let told = stage.cx.update(Told::<Settings>::kept);
    stage.until("the rules are known", || main.shows("add-rule") && stage.cx.read(at_rest));
    stage.cx.update(|cx| {
        told.update(cx, |told, cx| {
            told.live = crate::data::Live::told();
            told.live
                .came(crate::data::said(Err(CommandError::internal("The settings are damaged.")), cx));
            cx.notify();
        });
    });
    assert!(main.shows("The settings are damaged.") && !main.shows("add-rule"));
    main.click("alarm-rules-again");
    stage.until("they are read again", || {
        main.shows("add-rule") && !main.shows("The settings are damaged.")
    });
}

#[gpui::test]
fn the_rules_tab_says_how_the_rules_behave(cx: &mut TestAppContext) {
    use dyno_core::alarms::stats::{RuleCount, Suggestion, SuggestionKind};
    let rule = || CustomAlertRule {
        severity: Severity::Critical,
        ..own()
    };
    let stage = Stage::with_settings(cx, &serde_json::json!({ "customAlerts": [rule()] }));
    let main = shows(&stage, "tab-rules");
    stage.until("the rules are known", || main.shows("edit-rule-busy"));
    assert!(main.shows("Critical"));
    let stats = dyno_core::alarms::AlarmStats {
        mean_time_to_acknowledge_ms: Some(18 * 60_000),
        median_time_to_acknowledge_ms: Some(11 * 60_000),
        noisiest: vec![RuleCount {
            rule: "threshold:busy".into(),
            occurrences: 1_400,
        }],
        suggestions: vec![Suggestion {
            rule: "threshold:busy".into(),
            kind: SuggestionKind::Tune,
            message: "“Busy” fired 14 times in a day.".into(),
        }],
        not_read: vec!["Which rules are muted could not be read.".into()],
        ..Default::default()
    };
    stage.cx.update(|cx| {
        let asked = Asked::<asks::Stats>::kept(cx);
        asked.update(cx, |asked, cx| asked.answer(Ok(stats), cx));
    });
    stage.cx.run_until_parked();
    assert!(main.shows("Time until acknowledged: 18\u{a0}min on average, 11\u{a0}min in the middle."));
    assert!(main.shows("Busy") && main.shows("×1,400") && main.shows("mute-threshold:busy"));
    assert!(main.shows("“Busy” fired 14 times in a day."));
    assert!(main.shows("alarms-unread") && main.shows("Which rules are muted could not be read."));
}

/// What failed changes nothing, and the page says why.
#[gpui::test]
fn a_change_that_failed_is_said_and_not_shown_as_done(cx: &mut TestAppContext) {
    let stage = Stage::with_settings(cx, &serde_json::json!({ "customAlerts": [own()] }));
    let main = shows(&stage, "tab-rules");
    stage.until("the rules are known", || main.shows("edit-rule-busy"));
    main.click("delete-rule-busy");
    let asks = dialog(&stage, &main);
    stage.agent_goes();
    asks.click("delete");
    stage.until("it says why", || main.shows("rules-problem"));
    main.click("notifications");
    stage.until("it says why", || main.shows("settings-problem"));
    stage.next_agent();
    let now = settings(&stage);
    assert_eq!((now.custom_alerts, now.notifications), (vec![own()], true));
    // The tab is made of two answers. Between the first one and the second one of another agent it shows neither.
    stage.until("the tab is of the next agent", || {
        main.shows("edit-rule-busy") && !main.shows("alarm-rules-above")
    });
}

#[gpui::test]
fn the_form_of_a_rule_that_is_there_saves_changes(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (form, _) = alone(&stage, |window, cx| whole_form(Draft::of(&own()), window, cx));
    form.resize(480.0, 900.0);
    assert!(form.shows("Save changes") && !form.shows("Add rule"));
}

#[gpui::test]
fn the_form_of_a_rule_stays_inside_its_window(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (form, _) = alone(&stage, |window, cx| whole_form(Draft::new(), window, cx));
    form.resize(480.0, 900.0);
    assert!(form.shows("Add rule") && !form.shows("Save changes"));
    let at = |name: &str| form.bounds(name).unwrap_or_else(|| panic!("{name}"));
    let rows: [&[&str]; 8] = [
        &["rule-name"],
        &["rule-metric"],
        &["above", "below"],
        &["rule-limit"],
        &["rule-hold"],
        &["in-seconds", "in-minutes"],
        &["info", "warning", "critical"],
        &["cancel", "save-rule"],
    ];
    let mut below = gpui::px(0.0);
    for row in rows {
        let (top, mut left) = (at(row[0]).origin.y, gpui::px(0.0));
        assert!(top >= below, "{row:?} stands under the row before");
        for name in row {
            let b = at(name);
            assert_eq!(b.origin.y, top, "{name}");
            assert!(b.origin.x >= left && b.right() <= gpui::px(480.0), "{name}");
            left = b.right();
            below = b.bottom();
        }
    }
}

/// Neither the button nor the command opens a form for a rule that there is no room for.
#[gpui::test]
fn there_is_no_form_for_one_rule_too_many(cx: &mut TestAppContext) {
    let rules: Vec<_> = (0..dyno_core::alarms::custom::MAX_RULES)
        .map(|n| CustomAlertRule {
            id: format!("r{n}"),
            ..own()
        })
        .collect();
    let stage = Stage::with_settings(cx, &serde_json::json!({ "customAlerts": rules }));
    let (main, page) = alone(&stage, super::Alarms::new);
    main.resize(900.0, 4_000.0);
    main.click("tab-rules");
    stage.until("the rules are known", || main.shows("There can be 50 rules. Delete one first."));
    main.click_off("add-rule");
    let window = main.window();
    let command = window.update(&mut stage.cx.clone(), |_, window, cx| {
        page.update(cx, |page, cx| page.adds_rule(window, cx))
    });
    command.unwrap();
    stage.rests();
    let blocks = stage.cx.read(|cx| paddock_desktop::dialogs::blocking(window.window_id(), cx));
    assert!(blocks.is_none());
}

/// Two clicks right after each other are two things that the person wants.
#[gpui::test]
fn each_click_counts_and_a_second_one_on_the_same_waits(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (page, tab) = alone(&stage, super::active::Active::new);
    three(&stage);
    stage.until("the alarms are there", || page.shows(HIGH));
    let ids = ["low", "mid", "high"].map(|name| the(&stage, name).id);
    let held = stage.cx.update(crate::data::asked::hold::<asks::Open>);
    page.click(&format!("acknowledge-{}", ids[0]))
        .click(&format!("acknowledge-{}", ids[1]));
    stage
        .cx
        .update(|cx| tab.update(cx, |tab, cx| tab.mutes("alert:high".into(), true, cx)));
    stage.until("all three are done", || muted(&stage) == ["alert:high"]);
    let states = ["low", "mid", "high"].map(|name| the(&stage, name).state);
    assert_eq!(states, [AlarmState::Acknowledged, AlarmState::Acknowledged, AlarmState::Active]);
    stage.until("the alarms are asked for", || held.asked() > 0);
    let is_on = |what: &str, id: u64| page.is_on(&format!("{what}-{id}"));
    assert!(!is_on("acknowledge", ids[0]) && !is_on("acknowledge", ids[1]));
    assert!(is_on("acknowledge", ids[2]) && is_on("shelve", ids[0]), "only what changes is off");
    page.click_other(HIGH);
    assert!(!page.is_on("mute") && page.is_on("shelve-hour"), "the menu says it, too");
    page.press("escape");
    drop(held);
    stage.until("the page heard it", || page.shows("Muted"));
    // A change that fails turns nothing off for good.
    stage.agent_goes();
    page.click(&format!("acknowledge-{}", ids[2]));
    stage.until("it says why", || page.shows("alarms-problem"));
    stage.next_agent();
    stage.until("it can be clicked again", || is_on("acknowledge", ids[2]));
}

/// Two settings of one alarm are on their way at the same time, in both orders, and a note and the mute of its rule with them.
#[gpui::test]
fn quick_changes_of_one_alarm_leave_each_other_alone(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    for (name, row, clicks) in [("mid", MID, ["acknowledge", "shelve"]), ("high", HIGH, ["shelve", "acknowledge"])] {
        let id = the(&stage, name).id;
        main.click(row).click("note").type_text("Seen it");
        let held = stage.cx.update(crate::data::asked::hold::<asks::Open>);
        for what in clicks {
            main.click(&format!("{what}-{id}"));
        }
        main.click("details-mute").click("add-note");
        let has_all = || {
            let alarm = the(&stage, name);
            alarm.state == AlarmState::Acknowledged
                && alarm.shelved.is_some()
                && alarm.notes.iter().any(|n| n.text == "Seen it")
                && muted(&stage).contains(&alarm.rule)
        };
        stage.until("the agent has all four", has_all);
        assert_eq!(the(&stage, name).notes.len(), 1);
        drop(held);
        let is_on = || main.shows("details-unshelve") && main.is_on("details-unshelve") && main.shows("Unmute rule");
        stage.until("the page shows them", is_on);
        // Taking one back leaves the others.
        main.click("details-unshelve");
        stage.until("it is back", || the(&stage, name).shelved.is_none());
        let alarm = the(&stage, name);
        assert!(alarm.state == AlarmState::Acknowledged && alarm.notes.len() == 1 && muted(&stage).contains(&alarm.rule));
    }
}

/// So many alarms that the agent doesn't answer all of them.
#[gpui::test]
fn an_alarm_that_fell_out_of_a_full_list_is_not_over(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (page, _tab) = alone(&stage, super::active::Active::new);
    page.resize(1_600.0, 900.0);
    stage.until("there is none", || page.shows("no-alarms"));
    let now = ago(0);
    let many = |from: u64| -> Vec<Alarm> {
        let one = |id| Alarm {
            id,
            last_seen: Timestamp(now + id as i64),
            state: AlarmState::Active,
            ..alarm()
        };
        (from..from + asks::MOST as u64).map(one).collect()
    };
    let answers = |alarms: Vec<Alarm>| {
        let stats = dyno_core::alarms::AlarmStats {
            open: 1_260,
            unacknowledged: 1_100,
            ..Default::default()
        };
        stage.cx.update(|cx| {
            Asked::<asks::Stats>::kept(cx).update(cx, |asked, cx| asked.answer(Ok(stats), cx));
            Asked::<asks::Open>::kept(cx).update(cx, |asked, cx| asked.answer(Ok(alarms), cx));
        });
        stage.cx.run_until_parked();
    };
    answers(many(1));
    assert!(page.shows("1,260 open · 1,100 not acknowledged") && page.shows("Acknowledge these (500)"));
    page.click("title-last").click("alarm-1");
    assert!(page.shows("details-acknowledge"));
    answers(many(2));
    let title = alarm().title;
    assert!(page.shows(&format!("“{title}” is no longer among the newest 500 open alarms.")));
    assert!(!page.shows("details-acknowledge"));
}

#[gpui::test]
fn a_long_history_says_that_it_is_cut(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (page, view) = alone(&stage, |_, cx| history::History::new(cx));
    stage.until("there is none", || page.shows("no-history"));
    let one = AlarmChange {
        kind: ChangeKind::Raised,
        alarm: alarm(),
        notify: false,
        at: Timestamp(NOON),
        ticket: 0,
    };
    stage.cx.update(|cx| {
        let asked = view.read(cx).changes.read(cx).asked.clone();
        asked.update(cx, |asked, cx| asked.answer(Ok(vec![one; asks::MOST_CHANGES]), cx));
    });
    stage.cx.run_until_parked();
    assert!(page.shows("The last 200 changes."));
}

/// News that comes while the answer is on its way may not be in it.
#[gpui::test]
fn news_during_a_question_asks_once_more(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let follows = stage.cx.update(|cx| asks::Follows::shared(asks::Open, cx));
    let is_asking = || stage.cx.read(|cx| follows.read(cx).asked.read(cx).is_asking());
    stage.until("the first answer came", || !is_asking());
    let asked = stage.cx.read(|cx| follows.read(cx).asked.clone());
    stage.cx.update(|cx| {
        follows.update(cx, asks::Follows::again);
        follows.update(cx, asks::Follows::again);
        asked.update(cx, |asked, cx| asked.answer(Ok(Vec::new()), cx));
    });
    assert!(is_asking());
}

/// A note that is being written outlives a look at another alarm, and the end of its own.
#[gpui::test]
fn a_note_that_was_begun_is_not_lost(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    let id = the(&stage, "mid").id;
    main.click(MID).click("note").type_text("Half a note");
    main.click(HIGH).click("note").press("enter");
    stage.rests();
    assert!(the(&stage, "high").notes.is_empty(), "it belongs to the other alarm");
    main.click(MID).click(&format!("acknowledge-{id}"));
    stage.until("it is acknowledged", || the(&stage, "mid").state == AlarmState::Acknowledged);
    let (key, at) = ("alert:mid".to_owned(), Timestamp(ago(0)));
    happens(&stage, AlarmEvent::Return { key, at });
    stage.until("the panel says so", || main.shows("details-over"));
    assert!(!main.shows("alarm-over"));
    main.click("add-note");
    let asks = Request::AlarmHistory {
        alarm_id: Some(id),
        limit: 20,
    };
    let log = || match stage.link().call(asks.clone()).unwrap() {
        Reply::AlarmChanges(changes) => changes,
        other => panic!("{other:?}"),
    };
    let has = |c: &AlarmChange| c.alarm.notes.iter().any(|n| n.text == "Half a note");
    stage.until("the agent has it", || log().iter().any(has));
}

/// The details go with their alarm, and the arrows work on.
#[gpui::test]
fn the_list_has_the_keyboard_when_the_details_go(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    let id = the(&stage, "mid").id;
    main.click(&format!("acknowledge-{id}"));
    stage.until("it is acknowledged", || main.shows("3 open · 2 not acknowledged"));
    main.click(MID).click("note");
    let (key, at) = ("alert:mid".to_owned(), Timestamp(ago(0)));
    happens(&stage, AlarmEvent::Return { key, at });
    stage.until("the details are gone", || main.shows("alarm-over"));
    main.press("down");
    stage.until("another one is open", || main.shows("details-acknowledge"));
}

/// The alarm of a rule that the person made and called by a name with a letter that no id has.
fn of_own_rule(cx: &TestAppContext) -> Stage {
    let rule = CustomAlertRule {
        name: "Übertemperatur".into(),
        ..own()
    };
    let stage = Stage::with_settings(cx, &serde_json::json!({ "customAlerts": [rule] }));
    let mut raised = raise("busy", Severity::Warning, ago(1));
    if let AlarmEvent::Raise { rule, key, .. } = &mut raised {
        (*rule, *key) = ("threshold:busy".into(), "threshold:busy".into());
    }
    happens(&stage, raised);
    stage
}

#[gpui::test]
fn the_list_and_the_details_call_an_own_rule_as_the_person_does(cx: &mut TestAppContext) {
    let stage = of_own_rule(cx);
    let (page, tab) = alone(&stage, super::active::Active::new);
    page.resize(1_600.0, 900.0);
    stage.until("the list says it", || {
        page.shows(LOW) && column(&stage, &tab, "rule") == ["Übertemperatur"]
    });
    page.click(LOW);
    assert!(page.shows("Übertemperatur"), "in the details");
}

#[gpui::test]
fn the_history_calls_an_own_rule_as_the_person_does(cx: &mut TestAppContext) {
    let stage = of_own_rule(cx);
    let (page, tab) = alone(&stage, |_, cx| history::History::new(cx));
    let says = || {
        stage
            .cx
            .read(|cx| tab.read(cx).table.read(cx).rows().text(0, "rule", cx).to_string())
    };
    stage.until("the history says it", || page.shows("row-0") && says() == "Übertemperatur");
}

/// 606: the page stays in its window, and the last alarm can be reached, beside the details as well as above them.
#[gpui::test]
fn the_list_and_the_details_fit_the_window(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, "tab-active");
    for n in 0..60 {
        happens(&stage, raise(&format!("n{n}"), Severity::Info, ago(100 - n)));
    }
    stage.until("all of them came", || main.shows("60 open · 60 not acknowledged"));
    corner_is_free(&stage);
    for (width, height) in [(1920.0, 1080.0), (1280.0, 800.0), (900.0, 600.0)] {
        main.resize(width, height);
        let inside = |name: &str| {
            let it = main.bounds(name).unwrap_or_else(|| panic!("{name} at {width} x {height}"));
            assert!(
                it.bottom() <= gpui::px(height) && it.right() <= gpui::px(width),
                "{name} at {width} x {height}: {it:?}"
            );
            it
        };
        // Without details, and then with them: the keys choose a row, and that opens it.
        assert!(!main.shows("close-details"));
        assert!(inside("row-0").top() >= inside("title-alarm").bottom());
        main.click("row-0").press("end");
        let (last, panel) = (inside("row-59"), inside("close-details"));
        assert!(
            last.right() <= panel.left() || last.bottom() <= panel.top(),
            "the panel covers no row"
        );
        assert!(last.top() >= inside("title-alarm").bottom());
        main.press("escape");
        stage.rests();
        assert!(!main.shows("close-details"));
        inside("row-59");
        main.click("row-59").press("home").press("escape");
        stage.cx.run_until_parked();
    }
}

/// The line about an alarm that is over comes by itself. A click that has begun below it still arrives.
#[gpui::test]
fn a_line_that_comes_takes_no_click_away(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    let id = the(&stage, "high").id;
    main.click(&format!("acknowledge-{id}"));
    stage.until("it is acknowledged", || main.shows("3 open · 2 not acknowledged"));
    main.click(HIGH);
    let at = main.bounds("title-severity");
    main.hold("title-severity", 0.0, 0.0);
    let (key, at_now) = ("alert:high".to_owned(), Timestamp(ago(0)));
    happens(&stage, AlarmEvent::Return { key, at: at_now });
    stage.until("it is over", || main.shows("2 open · 2 not acknowledged"));
    assert_eq!(main.bounds("title-severity"), at);
    main.release();
    assert_eq!(rows(&main), [MID, LOW], "the most serious first");
    main.click("title-severity");
    assert_eq!(rows(&main), [LOW, MID], "the first click counted");
    assert!(main.shows("alarm-over"));
}

/// A line that comes by itself takes no click away.
#[gpui::test]
fn a_note_is_added_when_its_alarm_ends_under_the_hand(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    let id = the(&stage, "mid").id;
    main.click(MID).click(&format!("acknowledge-{id}"));
    stage.until("it is acknowledged", || the(&stage, "mid").state == AlarmState::Acknowledged);
    // The line that says it comes above the button, with the answer of the agent.
    stage.until("the page says so", || main.shows("3 open · 2 not acknowledged"));
    main.click("note").type_text("A cable was loose");
    let at = main.bounds("add-note");
    main.hold("add-note", 0.0, 0.0);
    let (key, at_now) = ("alert:mid".to_owned(), Timestamp(ago(0)));
    happens(&stage, AlarmEvent::Return { key, at: at_now });
    stage.until("it is over", || main.shows("2 open · 2 not acknowledged"));
    assert_eq!(main.bounds("add-note"), at);
    main.release();
    let asks = Request::AlarmHistory {
        alarm_id: Some(id),
        limit: 20,
    };
    let has = |c: &AlarmChange| c.alarm.notes.iter().any(|n| n.text == "A cable was loose");
    stage.until("the agent has the note", || match stage.link().call(asks.clone()) {
        Ok(Reply::AlarmChanges(changes)) => changes.iter().any(has),
        other => panic!("{other:?}"),
    });
}

/// The reason why alarms may be missing comes above the list, and the list stays under the mouse.
#[gpui::test]
fn the_line_about_unread_alarms_takes_no_click_away(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    let at = main.bounds("title-severity");
    main.hold("title-severity", 0.0, 0.0);
    unread_alarms(&stage);
    assert!(main.shows("alarms-unread"));
    assert_eq!(main.bounds("title-severity"), at);
}

/// The same line above the person's own rules.
#[gpui::test]
fn the_line_about_unread_alarms_moves_no_button_of_the_rules(cx: &mut TestAppContext) {
    let (stage, main) = filled(cx);
    main.click("tab-rules");
    stage.until("the rules are there", || main.shows("add-rule"));
    let at = main.bounds("add-rule");
    main.hold("add-rule", 0.0, 0.0);
    unread_alarms(&stage);
    assert!(main.shows("alarms-unread"));
    assert_eq!(main.bounds("add-rule"), at);
}
