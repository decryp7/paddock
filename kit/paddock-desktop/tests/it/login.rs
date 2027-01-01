//! Start at login and "Prepare removal" in the settings, with an entry in memory.

use crate::Page;
use gpui::TestAppContext;
use gpui::test_support::start;
use gpui::theme::{Accent, Look};
use paddock_desktop::login::{self, Memory, State};
use paddock_desktop::removal::{self, Step};
use paddock_desktop::settings::store::Settings;
use paddock_desktop::{dialogs, settings, windows};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

struct App {
    cx: TestAppContext,
    entry: Memory,
    page: Page,
}

impl App {
    /// The settings at this section.
    fn at(cx: &TestAppContext, section: &str, entry: Memory, steps: Vec<Step>) -> Self {
        let given = entry.clone();
        let cx = start(cx, Look::new(Accent::GRAPHITE), move |cx| {
            let all = Settings::in_memory();
            for section in [login::section(), removal::section("Sample")] {
                all.register(Arc::new(section)).unwrap();
            }
            settings::start(Arc::new(all), |_| {}, cx);
            login::start("Sample", given, cx);
            removal::start("Sample", steps, cx);
            drop(settings::show(cx));
        });
        cx.run_until_parked();
        let window = cx.read(|cx| windows::get("settings", cx)).unwrap();
        cx.update(|cx| window.update(cx, |_, w, _| w.activate_window())).unwrap();
        let page = Page::new("settings", window, &cx);
        page.click(section);
        cx.run_until_parked();
        Self { cx, entry, page }
    }

    fn login(cx: &TestAppContext, entry: Memory) -> Self {
        Self::at(cx, login::SECTION, entry, Vec::new())
    }

    fn dialog(&self) -> Option<Page> {
        self.cx.run_until_parked();
        let dialog = self.cx.read(|cx| dialogs::blocking(self.page.window().window_id(), cx));
        dialog.map(|d| Page::new("dialog", d, &self.cx))
    }

    fn press(&self, name: &str) {
        self.page.click(name);
        self.cx.run_until_parked();
    }

    fn come_back(&self) {
        let mut visual = gpui::VisualTestContext::from_window(self.page.window(), &self.cx);
        visual.deactivate_window();
        self.cx
            .update(|cx| self.page.window().update(cx, |_, w, _| w.activate_window()))
            .unwrap();
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn the_switch_changes_the_entry_of_the_system(cx: &mut TestAppContext) {
    let app = App::login(cx, Memory::default());
    app.press("login-switch");
    assert_eq!(app.entry.now().state, Ok(State::On));
    app.press("login-switch");
    assert_eq!(app.entry.now().state, Ok(State::Off));
}

#[gpui::test]
fn what_is_not_known_is_said_and_can_be_asked_again(cx: &mut TestAppContext) {
    let entry = Memory::default();
    entry.now().state = Err("the file could not be read".into());
    let app = App::login(cx, entry);
    assert!(app.page.shows("the file could not be read"));
    // A switch that shows nothing true changes nothing.
    app.page.click_off("login-switch");
    assert!(app.entry.now().state.is_err());
    app.entry.now().state = Ok(State::On);
    app.press("login-again");
    assert!(!app.page.shows("login-again"));
    app.press("login-switch");
    assert_eq!(app.entry.now().state, Ok(State::Off));
}

#[gpui::test]
fn why_a_change_was_refused_stays_until_the_next_one(cx: &mut TestAppContext) {
    let app = App::login(cx, Memory::default());
    app.entry.now().refused = Some("move it to the Applications folder".into());
    app.press("login-switch");
    assert!(app.page.shows("move it to the Applications folder"));
    app.come_back();
    assert!(app.page.shows("move it to the Applications folder"));
    app.entry.now().refused = None;
    app.press("login-switch");
    assert!(!app.page.shows("move it to the Applications folder"));
    // The system says yes and does nothing.
    app.press("login-switch");
    app.entry.now().made = State::Off;
    app.press("login-switch");
    assert!(app.page.shows(&gpui::text::t("login-not-taken")));
}

#[gpui::test]
fn the_person_allows_it_in_the_system(cx: &mut TestAppContext) {
    let entry = Memory::default();
    entry.now().made = State::Waits;
    let app = App::login(cx, entry);
    app.press("login-switch");
    app.press("login-allow");
    assert_eq!(app.entry.now().opened, 1);
    app.entry.now().state = Ok(State::On);
    assert!(app.page.shows("login-allow"));
    app.come_back();
    assert!(!app.page.shows("login-allow"));
}

/// Windows keeps the Task Manager's "disabled" apart from the entry, so the switch alone changes nothing, and says where it does.
#[gpui::test]
fn what_the_task_manager_switched_off_is_said(cx: &mut TestAppContext) {
    let entry = Memory::default();
    {
        let mut now = entry.now();
        (now.state, now.made) = (Ok(State::SwitchedOff), State::SwitchedOff);
    }
    let app = App::login(cx, entry);
    let says = || app.page.shows(&gpui::text::t("login-switched-off"));
    assert!(says());
    app.press("login-switch");
    assert!(says() && !app.page.shows(&gpui::text::t("login-not-taken")));
    app.entry.now().state = Ok(State::On);
    app.come_back();
    assert!(!says());
}

#[gpui::test]
fn prepare_removal_leaves_no_entry(cx: &mut TestAppContext) {
    let entry = Memory::default();
    entry.now().state = Ok(State::On);
    let (helper, left) = (Arc::new(Mutex::new(Some("it is busy"))), Arc::new(AtomicUsize::new(0)));
    let (busy, other) = (helper.clone(), left.clone());
    let steps = vec![
        Step::new("The helper", move || busy.lock().unwrap().map_or(Ok(()), |why| Err(why.to_owned()))),
        Step::new("The service", move || {
            other.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }),
    ];
    let app = App::at(cx, removal::SECTION, entry, steps);
    // Nothing happens before the person says so.
    app.press("removal-prepare");
    app.dialog().unwrap().press("escape");
    app.cx.run_until_parked();
    assert_eq!((app.entry.now().state.clone(), left.load(Ordering::SeqCst)), (Ok(State::On), 0));
    app.press("removal-prepare");
    app.dialog().unwrap().click("prepare");
    app.cx.run_until_parked();
    assert_eq!(app.entry.now().state, Ok(State::Off));
    // One that fails doesn't keep the others, and is said.
    assert_eq!(left.load(Ordering::SeqCst), 1);
    assert!(app.page.shows("The helper: it is busy") && !app.page.shows("removal-quit"));
    *helper.lock().unwrap() = None;
    app.press("removal-prepare");
    app.dialog().unwrap().click("prepare");
    app.cx.run_until_parked();
    assert!(app.page.shows("removal-quit"));
}

/// The switch asked the system when the person came back from the question, and that was before the work.
#[gpui::test]
fn after_the_removal_the_switch_is_off(cx: &mut TestAppContext) {
    let entry = Memory::default();
    entry.now().state = Ok(State::On);
    let app = App::login(cx, entry);
    app.press(removal::SECTION);
    app.press("removal-prepare");
    app.dialog().unwrap().click("prepare");
    app.cx.run_until_parked();
    assert!(app.page.shows("removal-quit"));
    app.press(login::SECTION);
    app.press("login-switch");
    assert_eq!(app.entry.now().state, Ok(State::On), "a press on a switch that is off");
}

/// What the others need stays until they are through, and then it is the only one that is tried again.
#[gpui::test]
fn a_step_that_goes_last_waits_for_the_others(cx: &mut TestAppContext) {
    let (helper, agent) = (Arc::new(Mutex::new(Err("it is busy"))), Arc::new(Mutex::new(Err("it hangs"))));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let step = |what: &'static str, answer: &Arc<Mutex<Result<(), &'static str>>>| {
        let (answer, asked) = (answer.clone(), asked.clone());
        Step::new(what, move || {
            asked.lock().unwrap().push(what);
            answer.lock().unwrap().map_err(str::to_owned)
        })
    };
    let steps = vec![step("The agent", &agent).goes_last(), step("The helper", &helper)];
    let app = App::at(cx, removal::SECTION, Memory::default(), steps);
    let prepare = || {
        app.press("removal-prepare");
        app.dialog().unwrap().click("prepare");
        app.cx.run_until_parked();
        std::mem::take(&mut *asked.lock().unwrap())
    };
    assert_eq!(prepare(), ["The helper"]);
    let waits = format!("The helper: it is busy\nThe agent: {}", gpui::text::t("removal-waits"));
    assert!(app.page.shows(&waits));
    *helper.lock().unwrap() = Ok(());
    assert_eq!(prepare(), ["The helper", "The agent"]);
    assert!(app.page.shows("The agent: it hangs") && !app.page.shows("removal-quit"));
    // Without the agent the helper could no longer say that it is gone.
    *helper.lock().unwrap() = Err("the agent is not there");
    *agent.lock().unwrap() = Ok(());
    assert_eq!(prepare(), ["The agent"]);
    assert!(app.page.shows("removal-quit"));
}

/// The agent that the system starts at login has to answer the step of the helper, so it may not end before.
#[gpui::test]
fn the_programs_own_steps_come_before_start_at_login(cx: &mut TestAppContext) {
    let entry = Memory::default();
    entry.now().state = Ok(State::On);
    let (seen, looks) = (Arc::new(Mutex::new(None)), entry.clone());
    let sees = seen.clone();
    let step = Step::new("The helper", move || {
        *sees.lock().unwrap() = Some(looks.now().state.clone());
        Ok(())
    });
    let app = App::at(cx, removal::SECTION, entry, vec![step]);
    app.press("removal-prepare");
    app.dialog().unwrap().click("prepare");
    app.cx.run_until_parked();
    assert_eq!(*seen.lock().unwrap(), Some(Ok(State::On)));
    assert_eq!(app.entry.now().state, Ok(State::Off));
}

/// What is gone can't be asked again, so the way to the end is still there when the settings were closed.
#[gpui::test]
fn how_far_the_removal_is_outlives_the_settings(cx: &mut TestAppContext) {
    let agent = Arc::new(Mutex::new(Err("it hangs")));
    let asked = Arc::new(AtomicUsize::new(0));
    let (says, counts) = (agent.clone(), asked.clone());
    let steps = vec![
        Step::new("The agent", move || says.lock().unwrap().map_err(str::to_owned)).goes_last(),
        Step::new("The helper", move || {
            counts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }),
    ];
    let mut app = App::at(cx, removal::SECTION, Memory::default(), steps);
    app.press("removal-prepare");
    app.dialog().unwrap().click("prepare");
    app.cx.run_until_parked();
    let opens_anew = |app: &mut App| {
        app.cx
            .update(|cx| app.page.window().update(cx, |_, w, _| w.remove_window()))
            .unwrap();
        app.cx.run_until_parked();
        app.cx.update(|cx| drop(settings::show(cx)));
        app.cx.run_until_parked();
        let window = app.cx.read(|cx| windows::get("settings", cx)).unwrap();
        app.page = Page::new("settings", window, &app.cx);
        app.press(removal::SECTION);
    };
    opens_anew(&mut app);
    assert!(app.page.shows("The agent: it hangs"));
    *agent.lock().unwrap() = Ok(());
    app.press("removal-prepare");
    app.dialog().unwrap().click("prepare");
    app.cx.run_until_parked();
    assert_eq!(asked.load(Ordering::SeqCst), 1, "the helper is gone, and nobody could say so now");
    opens_anew(&mut app);
    assert!(app.page.shows("removal-quit"));
}
