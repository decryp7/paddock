use super::*;
use crate::app::tests::Stage;
use crate::data::tests::tell;
use crate::dto::{AgentState, AgentStatus};
use crate::front::Push;
use dyno_core::widgets::popover_values::Navigate;
use gpui::test_support::Page;
use gpui::TestAppContext;

fn at_the_agent(stage: &Stage) -> Settings {
    match stage.link().call(Request::Settings).unwrap() {
        Reply::Settings(settings) => *settings,
        other => panic!("{other:?}"),
    }
}

/// The settings window at this section, with the values of the agent.
fn page(stage: &Stage, section: &'static str) -> Page {
    stage.cx.update(|cx| {
        show(None, cx);
        drop(settings::show_at(section, cx));
    });
    let page = stage.window("settings");
    let window = stage.cx.read(|cx| paddock_desktop::windows::get("settings", cx)).unwrap();
    stage.cx.update(|cx| window.update(cx, |_, w, _| w.activate_window())).unwrap();
    page.resize(900.0, 1400.0);
    page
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
    // One that asks the agent itself, such as the command line, is seen when the window is opened again.
    let mut settings = at_the_agent(&stage);
    settings.alerts.low_disk_percent = Settings::default().alerts.low_disk_percent;
    let base_revision = Some(settings.revision);
    let settings = Box::new(settings);
    stage.link().call(Request::SaveSettings { settings, base_revision }).unwrap();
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
    page.click("elsewhere-again");
    stage.until("it is there again", || page.shows(row));
}

#[gpui::test]
fn whoever_is_sent_to_the_settings_gets_there(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.shell().navigate(Navigate::Settings(SettingsSection::General));
    stage.cx.run_until_parked();
    assert!(stage.window("settings").shows("measuring"));
}
