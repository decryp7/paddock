use super::*;
use crate::app::tests::Stage;
use crate::data::tests::{answer, catch_jobs, tell};
use crate::dto::{AgentState, AgentStatus, CommandError};
use crate::front::Push;
use dyno_core::helper::HelperHost;
use dyno_core::helper_requests::ToolKind;
use dyno_core::helper_wire::{AuditEntry, AuditVerdict, HelperAction, HelperState, HelperStatus};
use dyno_core::intel_lists::IntelEdit;
use dyno_core::jobs::JobSpec;
use dyno_core::protocol::{PluginInfo, PluginState};
use dyno_core::tool_offer::{smartmontools_offer, PinFacts};
use dyno_core::widgets::popover_values::Navigate;
use gpui::test_support::Page;
use gpui::TestAppContext;
use paddock_desktop::dialogs;

fn at_the_agent(stage: &Stage) -> Settings {
    match stage.link().call(Request::Settings).unwrap() {
        Reply::Settings(settings) => *settings,
        other => panic!("{other:?}"),
    }
}

/// The settings window at this section, with the values of the agent.
pub(crate) fn page(stage: &Stage, section: &'static str) -> Page {
    stage.until("the first answer is there", || {
        stage.cx.read(|cx| cx.global::<This>().0.read(cx).live.last_known().is_some())
    });
    stage.cx.update(|cx| {
        show(None, cx);
        drop(settings::show_at(section, cx));
    });
    let page = stage.window("settings");
    let window = stage.cx.read(|cx| paddock_desktop::windows::get("settings", cx)).unwrap();
    stage.cx.update(|cx| window.update(cx, |_, w, _| w.activate_window())).unwrap();
    page.resize(900.0, 1400.0);
    // The rows push what is below them down, and a click would miss it.
    // They may be there from before. An answer that is still on its way would take the place of what the test does next.
    stage.until("the settings are there, and no question waits", || {
        stage.cx.read(|cx| {
            let known = cx.global::<This>().0.read(cx);
            known.waits.is_none() && known.live.current(&data::standing(cx)).is_ok()
        })
    });
    page
}

/// What another program does: it asks the agent itself, so no window hears of it.
fn another_program(stage: &Stage, change: impl FnOnce(&mut Settings)) {
    let mut settings = at_the_agent(stage);
    change(&mut settings);
    let base_revision = Some(settings.revision);
    let settings = Box::new(settings);
    stage.link().call(Request::SaveSettings { settings, base_revision }).unwrap();
}

fn write(page: &Page, field: &str, text: &str) {
    page.click(field).press("secondary-a backspace").type_text(text).press("enter");
}

#[gpui::test]
fn what_the_person_changes_is_with_the_agent(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "energy");
    stage.until("the settings are there", || page.shows("energy.power.energy.enabled"));
    page.click("energy.power.energy.enabled");
    stage.until("it is saved", || !at_the_agent(&stage).power.energy.enabled);
    write(&page, "energy.power.energy.wattsOn", "12.5");
    stage.until("it is saved", || at_the_agent(&stage).power.energy.watts_on == Some(12.5));
    stage.until("the page says so", || !page.shows("unsaved-energy"));
    write(&page, "energy.power.energy.wattsOn", "a lot");
    stage.until("it says what is allowed", || page.shows("energy.power.energy.wattsOn-wrong"));
    assert!(page.shows("unsaved-energy") && !page.shows("again-energy.power.energy.wattsOn"));
    assert_eq!(at_the_agent(&stage).power.energy.watts_on, Some(12.5));
}

/// The menu of the icon and the pages save settings too.
#[gpui::test]
fn a_change_from_elsewhere_shows(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "alerts");
    let row = "reset-alerts.alerts.lowDiskPercent";
    stage.until("the settings are there", || page.shows("alerts.alerts.lowDiskPercent"));
    assert!(!page.shows(row));
    let commands = stage.cx.read(|cx| data::link(cx).read(cx).commands().clone());
    saved::change_with(&commands, |s| {
        s.alerts.low_disk_percent = 20.0;
        Ok(())
    })
    .unwrap();
    stage.until("the window shows it", || page.shows(row));
    // That of another program is seen when the window is opened again.
    another_program(&stage, |s| s.alerts.low_disk_percent = Settings::default().alerts.low_disk_percent);
    std::thread::sleep(std::time::Duration::from_secs(2));
    stage.cx.run_until_parked();
    stage.cx.run_until_parked();
    assert!(page.shows(row));
    stage.cx.update(|cx| show(None, cx));
    stage.until("it was read again", || !page.shows(row));
}

#[gpui::test]
fn no_row_can_be_changed_without_the_agent(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "alerts");
    let row = "alerts.alerts.enabled";
    stage.until("the settings are there", || page.shows(row));
    assert!(page.shows(row));
    tell(&stage, Push::Agent(AgentStatus::new(AgentState::Restarting, None)));
    assert!(page.shows(&format!("seen-{row}")) && !page.shows(row));
    let number = || stage.link().connection().map(|c| c.number);
    let before = number();
    page.click("elsewhere-again");
    stage.until("a new connection is made", || number() > before);
    stage.until("it is there again", || page.shows(row));
}

/// The agent is there, but it did not give its settings.
#[gpui::test]
fn settings_that_did_not_come_are_asked_for_again(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "alerts");
    let row = "alerts.alerts.enabled";
    stage.until("the settings are there", || page.shows(row));
    stage.cx.update(|cx| {
        let failed = data::said(Err(crate::dto::CommandError::internal("The disk is full.")), cx);
        cx.global::<This>().0.clone().update(cx, |known, cx| known.came(failed, cx));
    });
    std::thread::sleep(std::time::Duration::from_secs(2));
    stage.cx.run_until_parked();
    assert!(!page.shows(row));
    page.click("elsewhere-again");
    stage.until("they are there again", || page.shows(row));
}

/// Answers can overtake each other on their way. What the agent said before a change never takes the place of what it said after it.
#[gpui::test]
fn an_older_answer_that_comes_last_changes_nothing(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "energy");
    let known = stage.cx.read(|cx| cx.global::<This>().0.clone());
    let read = |reply| match reply {
        Reply::Settings(settings) => Some(*settings),
        _ => None,
    };
    let asks = || stage.cx.update(|cx| known.read(cx).asker.ask(Request::Settings, read, cx));
    let (told, late) = (at_the_agent(&stage), answer(&stage, asks()));
    let saved = answer(&stage, stage.cx.update(|cx| data::act(Request::Settings, read, cx)));
    another_program(&stage, |s| s.power.energy.watts_on = Some(12.5));
    let new = answer(&stage, asks());
    let holds = |who: &str| {
        let watts = |s: &Settings| s.power.energy.watts_on;
        let now = stage.cx.read(|cx| known.read(cx).live.last_known().and_then(watts));
        assert_eq!(now, Some(12.5), "{who}");
        assert!(page.shows("reset-energy.power.energy.wattsOn"), "{who}");
    };
    stage.cx.update(|cx| known.update(cx, |known, cx| known.came(new, cx)));
    holds("the newest answer");
    tell(&stage, Push::Settings(Box::new(told)));
    holds("older news");
    stage.cx.update(|cx| known.update(cx, |known, cx| known.came(late, cx)));
    holds("an older answer to a question");
    stage.cx.update(|cx| known.update(cx, |known, cx| known.takes(saved, cx)));
    holds("an older answer to a change");
}

/// Another program set the same. Then nothing has to be saved, and the window still shows it.
#[gpui::test]
fn a_change_that_was_made_already_shows(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "energy");
    stage.until("the settings are there", || page.shows("energy.power.energy.wattsOn"));
    another_program(&stage, |s| s.power.energy.watts_on = Some(12.5));
    std::thread::sleep(std::time::Duration::from_secs(2));
    stage.cx.run_until_parked();
    assert!(!page.shows("reset-energy.power.energy.wattsOn"));
    write(&page, "energy.power.energy.wattsOn", "12.5");
    let known = || {
        let watts = |s: &Settings| s.power.energy.watts_on;
        stage.cx.read(|cx| cx.global::<This>().0.read(cx).live.last_known().and_then(watts))
    };
    stage.until("the window has it", || known() == Some(12.5));
    stage.cx.run_until_parked();
    assert!(!page.shows("energy.power.energy.wattsOn-wrong"), "both want the same");
}

#[gpui::test]
fn what_another_program_changed_is_not_overwritten_unseen(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "alerts");
    let row = "alerts.alerts.lowDiskPercent";
    let holds = || {
        let alerts = at_the_agent(&stage).alerts;
        (alerts.low_disk_percent, alerts.long_high_cpu_minutes)
    };
    stage.until("the settings are there", || page.shows(row));
    let (_, minutes) = holds();
    another_program(&stage, |s| s.alerts.low_disk_percent = 20.0);
    write(&page, row, "15");
    let again = format!("again-{row}");
    stage.until("it was refused", || page.shows(&again));
    assert_eq!(holds(), (20.0, minutes));
    assert!(page.shows("unsaved-alerts"), "what was typed stays");
    // Whoever goes on to another field hasn't agreed. The next change waits for the one before, so nothing is on its way after it.
    page.click("alerts.alerts.enabled");
    let on = Settings::default().alerts.enabled;
    stage.until("the other one is saved", || at_the_agent(&stage).alerts.enabled != on);
    assert_eq!(holds(), (20.0, minutes));
    // The person knows of it.
    page.click(&again);
    stage.until("it is saved", || holds() == (15.0, minutes));
    stage.until("the page says so", || !page.shows(&again) && !page.shows("unsaved-alerts"));
    // Another setting is no reason to stop.
    another_program(&stage, |s| s.alerts.long_high_cpu_minutes = minutes + 1);
    write(&page, row, "12");
    stage.until("both are there", || holds() == (12.0, minutes + 1));
}

/// Nobody knows then what the agent has: a save without an answer may have been made.
#[gpui::test]
fn after_a_save_that_failed_the_settings_are_read_again(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "alerts");
    let row = "alerts.alerts.lowDiskPercent";
    stage.until("the settings are there", || page.shows(row));
    another_program(&stage, |s| s.alerts.enabled = !s.alerts.enabled);
    std::thread::sleep(std::time::Duration::from_secs(2));
    stage.cx.run_until_parked();
    assert!(!page.shows("reset-alerts.alerts.enabled"));
    // No system writes a file over a folder with something in it.
    let file = stage.settings_file();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("in the way"), "").unwrap();
    write(&page, row, "15");
    stage.until("it was refused", || page.shows(&format!("again-{row}")));
    stage.until("the page shows what holds", || page.shows("reset-alerts.alerts.enabled"));
}

#[gpui::test]
fn history_is_kept_for_a_shorter_time_only_after_a_question(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "measuring");
    let row = "measuring.retention.minuteDays";
    stage.until("the settings are there", || page.shows(row));
    let days = || at_the_agent(&stage).retention.minute_days;
    let window = page.window().window_id();
    let dialog = || stage.cx.read(|cx| dialogs::blocking(window, cx));
    let asks = || {
        stage.until("it asks", || dialog().is_some());
        Page::new("dialog", dialog().unwrap(), &stage.cx)
    };
    assert_eq!(days(), 14);
    write(&page, row, "3");
    asks().press("escape");
    stage.until("the kept value is back", || !page.shows("unsaved-measuring"));
    assert!(!page.shows(&format!("{row}-wrong")));
    assert_eq!(days(), 14);
    write(&page, row, "3");
    asks().click("delete-older");
    stage.until("it is saved", || days() == 3);
    // Nothing is lost by a longer time.
    write(&page, row, "5");
    stage.until("it is saved", || days() == 5);
    assert!(dialog().is_none());
}

#[gpui::test]
fn whoever_is_sent_to_the_settings_gets_there(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.shell().navigate(Navigate::Settings(SettingsSection::General));
    stage.cx.run_until_parked();
    assert!(stage.window("settings").shows("measuring"));
}

/// "Customize widgets" of the popup leads to its list.
#[gpui::test]
fn the_popup_leads_to_its_own_section(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.shell().navigate(Navigate::Settings(SettingsSection::PopupWidgets));
    stage.cx.run_until_parked();
    let page = stage.window("settings");
    page.resize(900.0, 3000.0);
    stage.until("the list of the popup is there", || page.shows("add-network"));
}

fn helper(state: HelperState) -> HelperStatus {
    HelperStatus {
        state,
        message: "How it is.".into(),
        version: None,
        prompt: "The system asks for your password.".into(),
        recent: vec![AuditEntry {
            at: 1000,
            peer: None,
            what: "Read the fans".into(),
            verdict: AuditVerdict::Refused,
            detail: "Another account asked.".into(),
        }],
        readings: vec!["Fan speeds".into()],
        detail: Some("exit status 5".into()),
        error: None,
    }
}

/// The engine of a test has no helper, and says why.
const NO_HELPER: &str = "Not available here";

#[gpui::test]
fn the_helper_is_turned_on_and_a_failure_is_said(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "helper");
    stage.until("the engine said how the helper is", || page.shows(NO_HELPER));
    let turn_on = "Turn on administrator readings";
    assert!(!page.shows(turn_on) && !page.shows("helper-again"));
    stage.cx.update(|cx| helper::answers(helper(HelperState::Off), cx));
    assert!(page.shows("Turning it on adds:") && page.shows("•  Fan speeds"));
    assert!(!page.shows("Turn off administrator readings"));
    page.click(turn_on);
    stage.until("it says why it did not work", || page.shows("helper-ended"));
    // What is shown is what the engine says afterwards.
    stage.until("it was read again", || page.shows(NO_HELPER));
}

#[gpui::test]
fn each_button_of_the_helper_asks_for_its_own_action(cx: &mut TestAppContext) {
    use HelperAction::{Repair, TurnOff, TurnOn, Update};
    let stage = Stage::new(cx);
    let page = page(&stage, "helper");
    stage.until("the engine said how the helper is", || page.shows(NO_HELPER));
    assert!(catch_jobs(&stage).is_empty());
    for (state, button, action) in [
        (HelperState::Off, "Turn on administrator readings", TurnOn),
        (HelperState::Missing, "Repair the helper", Repair),
        (HelperState::Outdated, "Update the helper", Update),
        (HelperState::Ready, "Turn off administrator readings", TurnOff),
    ] {
        stage.cx.update(|cx| helper::answers(helper(state), cx));
        page.click(button);
        assert_eq!(catch_jobs(&stage), [JobSpec::Helper { action }], "{button}");
        // It ended, and the engine is asked how the helper is.
        stage.until("it was read again", || page.shows(NO_HELPER));
    }
}

#[gpui::test]
fn what_the_helper_did_and_its_details_are_folded_in(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "helper");
    stage.until("the engine said how the helper is", || page.shows(NO_HELPER));
    stage.cx.update(|cx| helper::answers(helper(HelperState::Ready), cx));
    assert!(page.shows("Dyno also shows:") && page.shows("Turn off administrator readings"));
    for (fold, inside) in [("helper-past", "Another account asked."), ("helper-details", "exit status 5")] {
        assert!(!page.shows(inside), "{fold}");
        page.click(fold);
        assert!(page.shows(inside), "{fold}");
        page.click(fold);
        assert!(!page.shows(inside), "{fold}");
    }
}

/// Nobody tells the window when the helper is up.
#[gpui::test]
fn a_helper_on_its_way_is_asked_again_by_itself(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "helper");
    stage.until("the engine said how the helper is", || page.shows(NO_HELPER));
    stage.cx.update(|cx| helper::answers(helper(HelperState::Starting), cx));
    assert!(page.shows("Starting") && !page.shows("Repair the helper"));
    stage.cx.executor().advance_clock(std::time::Duration::from_secs(3));
    stage.until("it was asked again", || page.shows(NO_HELPER));
}

#[gpui::test]
fn the_tool_is_offered_with_its_publisher(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "disk-tool");
    stage.until("the engine said what there is", || page.shows("tool-again"));
    let pin = PinFacts {
        version: "7.5".into(),
        size: 1_500_000,
        from: "example.org".into(),
        licence: "GPL-2.0-or-later".into(),
        source_url: "https://example.org/key".into(),
    };
    let offer = smartmontools_offer(HelperHost::Windows, Some(pin), true, None);
    stage.cx.update(|cx| tool::answers(offer, cx));
    assert!(page.shows("Not installed") && page.shows("tool-install"));
    page.click("tool-source");
    stage.until("the browser has it", || stage.opened().is_some());
    assert_eq!(stage.opened().as_deref(), Some("https://example.org/key"));
    assert!(catch_jobs(&stage).is_empty());
    page.click("tool-install");
    let tool = ToolKind::Smartmontools;
    assert_eq!(catch_jobs(&stage), [JobSpec::InstallTool { tool }]);
    // An installation is over, however it ended: the engine is asked again, and it has nothing to offer here.
    stage.cx.update(tool::is_over);
    stage.until("it was asked again", || page.shows("tool-again") && !page.shows("tool-install"));
}

#[gpui::test]
fn what_goes_online_is_switched_off_one_by_one(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "online-data");
    let switches = || match stage.link().call(Request::IntelStatus).unwrap() {
        Reply::Intel(status) => status.geo.switches,
        other => panic!("{other:?}"),
    };
    stage.until("the switches are there", || page.shows("online-own-location"));
    // Another program turns the other one, and no window hears of it.
    let mut theirs = switches();
    theirs.location_databases = !theirs.location_databases;
    let edit = IntelEdit::SetSwitches { switches: theirs };
    stage.link().call(Request::IntelEdit { edit }).unwrap();
    let before = switches();
    page.click("online-own-location");
    stage.until("it is saved", || switches().own_location != before.own_location);
    assert_eq!(switches().location_databases, before.location_databases);
    assert!(switches().first_run_note_seen, "whoever changes one has read what goes online");
    let before = switches();
    stage.until("it takes the next one", || {
        page.click("online-databases");
        switches().location_databases != before.location_databases
    });
    assert_eq!(switches().own_location, before.own_location);
}

#[gpui::test]
fn without_plugins_the_page_says_what_they_are(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "plugins");
    stage.until("it says so", || page.shows("No plugins installed"));
}

#[gpui::test]
fn each_plugin_says_how_it_is(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "plugins");
    stage.until("the engine has answered", || page.shows("No plugins installed"));
    let plugin = |name: &str, state, error: Option<&str>, contributes: &[&str]| PluginInfo {
        id: name.to_lowercase(),
        name: name.into(),
        version: format!("{name} 1.4"),
        state,
        error: error.map(Into::into),
        contributes: contributes.iter().map(|c| (*c).into()).collect(),
    };
    let all = vec![
        plugin("Fans", PluginState::Running, None, &["sensors", "alarms"]),
        plugin("Pumps", PluginState::Stopped, None, &[]),
        plugin("Lights", PluginState::Failed, Some("It ended with 3."), &["sensors"]),
        plugin("Doors", PluginState::Quarantined, Some("It ended 5 times."), &[]),
    ];
    stage.cx.update(|cx| plugins::answers(Ok(all), cx));
    let rows = [
        ["Fans", "Fans 1.4", "Running", "sensors, alarms"],
        ["Pumps", "Pumps 1.4", "Stopped", "Nothing contributed yet"],
        ["Lights", "Lights 1.4", "Failed", "It ended with 3."],
        ["Doors", "Doors 1.4", "Paused after failures", "It ended 5 times."],
    ];
    for words in rows.as_flattened() {
        assert!(page.shows(words), "{words}");
    }
    assert!(!page.shows("No plugins installed"));
}

#[gpui::test]
fn plugins_that_cannot_be_read_are_not_taken_for_none(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "plugins");
    let why = "The folder can't be read.";
    stage.until("the engine has answered", || page.shows("No plugins installed"));
    stage.cx.update(|cx| plugins::answers(Err(CommandError::internal(why)), cx));
    assert!(page.shows(why));
    page.click("Try again");
    stage.until("it is read again", || !page.shows(why) && page.shows("No plugins installed"));
}

#[gpui::test]
fn the_lookup_site_is_tested_in_the_browser(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "ip-lookup");
    page.click("test-lookup");
    stage.until("the browser has it", || stage.opened().is_some_and(|url| url.contains("8.8.8.8")));
    // Once the address is there nothing is clicked any more: that click would open one more.
    let clicked = |got: &std::sync::Mutex<Vec<String>>| {
        let came = !got.lock().unwrap().is_empty();
        if !came {
            page.click("test-lookup");
        }
        came
    };
    // The browser is the answer, or the dialog with the address: the page says nothing beside it.
    for fails in [None, Some("no browser was found")] {
        let got = stage.cx.update(|cx| paddock_desktop::browser::pretend(fails, cx));
        // The button is off until the click before is over.
        stage.until("it was clicked again", || clicked(&got));
        assert!(!page.shows("press-ended"));
        let over = || stage.cx.read(|cx| dialogs::blocking(page.window().window_id(), cx));
        stage.until("the dialog is there when it has to be", || over().is_some() == fails.is_some());
        if let Some(dialog) = over() {
            Page::new("dialog", dialog, &stage.cx).press("escape");
        }
    }
    // Over is the last one only when the button works again.
    let got = stage.cx.update(|cx| paddock_desktop::browser::pretend(None, cx));
    stage.until("the last click is over", || {
        assert!(!page.shows("press-ended"), "it says something beside the dialog");
        clicked(&got)
    });
}

#[gpui::test]
fn saved_maps_are_forgotten_only_after_a_question(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "disk-map");
    let dialog = || {
        page.click("forget-maps");
        stage.cx.run_until_parked();
        let asks = stage.cx.read(|cx| dialogs::blocking(page.window().window_id(), cx));
        Page::new("dialog", asks.expect("it asks"), &stage.cx)
    };
    dialog().press("escape");
    stage.cx.run_until_parked();
    assert!(!page.shows("press-ended"));
    dialog().click("forget-maps");
    stage.until("it says that they are gone", || page.shows("The saved disk maps are forgotten."));
}

/// A folder stands in the place of the file. Windows lets nobody take an open database away, so it isn't tried there.
#[cfg(unix)]
#[gpui::test]
fn maps_that_could_not_be_deleted_are_not_called_forgotten(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "disk-map");
    let cache = stage.agent.shared().disk.cache().unwrap();
    std::fs::remove_file(cache.path()).unwrap();
    std::fs::create_dir(cache.path()).unwrap();
    page.click("forget-maps");
    stage.cx.run_until_parked();
    let asks = stage.cx.read(|cx| dialogs::blocking(page.window().window_id(), cx));
    Page::new("dialog", asks.expect("it asks"), &stage.cx).click("forget-maps");
    stage.until("it says how it went", || page.shows("press-ended"));
    assert!(!page.shows("The saved disk maps are forgotten."));
    // Switching the saving off forgets them too. It is off then, and what stayed is told among the activities.
    let is_on = || at_the_agent(&stage).disk.saved_maps.enabled;
    assert!(is_on());
    page.click("disk-map.disk.savedMaps.enabled");
    stage.until("it is off", || !is_on());
    stage.until("it is told", || {
        let Reply::Activities(all) = stage.link().call(Request::Activity { limit: 50 }).unwrap() else {
            panic!("the activities")
        };
        all.iter().any(|a| a.title == "Saved disk maps are still there")
    });
}

/// What goes where stands beside the switches, and whose database it is.
#[gpui::test]
fn the_online_page_says_what_goes_where_and_whose_data_it_is(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "online-data");
    let Reply::Intel(status) = stage.link().call(Request::IntelStatus).unwrap() else {
        panic!("the online data")
    };
    stage.until("the switches are there", || page.shows("online-own-location"));
    for words in [&status.first_run_note, &status.geo.attribution] {
        assert!(!words.is_empty() && page.shows(words), "{words}");
    }
}

#[gpui::test]
fn a_test_of_the_lookup_that_fails_says_why(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "ip-lookup");
    let shared = stage.agent.shared();
    shared.core.lock().unwrap().settings.ip_lookup.ip_template = "http://example.org/{ip}".into();
    page.click("test-lookup");
    stage.until("it says how it went", || page.shows("press-ended"));
    assert!(page.shows("The lookup address must start with https://."));
    assert_eq!(stage.opened(), None);
}

#[gpui::test]
fn check_again_asks_the_engine(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "helper");
    stage.until("the engine said how the helper is", || page.shows(NO_HELPER));
    stage.cx.update(|cx| helper::answers(helper(HelperState::Ready), cx));
    assert!(!page.shows(NO_HELPER));
    page.click("helper-again");
    stage.until("it was asked again", || page.shows(NO_HELPER));
    let page = self::page(&stage, "disk-tool");
    stage.until("the engine said what there is", || page.shows("tool-again"));
    let pin = PinFacts {
        version: "7.5".into(),
        size: 1_500_000,
        from: "example.org".into(),
        licence: "GPL-2.0-or-later".into(),
        source_url: "https://example.org/key".into(),
    };
    let offer = smartmontools_offer(HelperHost::Windows, Some(pin), true, None);
    stage.cx.update(|cx| tool::answers(offer, cx));
    assert!(page.shows("tool-install"));
    page.click("tool-again");
    stage.until("it was asked again", || page.shows("tool-again") && !page.shows("tool-install"));
}

/// In the usual window and in the smallest one.
#[gpui::test]
fn every_section_fits_into_its_window(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = page(&stage, "energy");
    let own = stage.cx.read(|cx| settings::get(cx).expect("there are some").overview().sections);
    let all = own.into_iter().chain(super::table::sections(&Settings::default()).unwrap());
    let (mut faults, mut looked) = (Vec::new(), 0);
    for id in all.map(|s| s.section.id) {
        page.click(&id);
        for (width, height) in [(900.0, 640.0), (560.0, 400.0)] {
            page.resize(width, height);
            looked += 1;
            faults.extend(page.cut_off().into_iter().map(|what| format!("{id} at {width}: {what}")));
        }
        page.resize(900.0, 1400.0);
    }
    assert!(looked >= 30, "{looked}");
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
}
