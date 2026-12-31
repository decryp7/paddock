//! The icons, their menu and their popup in a whole Dyno, on icons in memory.

use crate::app::tests::Stage;
use crate::tray_hint;
use dyno_core::health::HealthReport;
use dyno_core::protocol::{Reply, Request};
use dyno_core::widgets::popover_values::{Navigate, Page as To};
use gpui::test_support::Page;
use gpui::TestAppContext;
use paddock_desktop::tray::{Event, Place, Rect};
use paddock_desktop::{notices, windows};
use std::time::Duration;

/// The items stand beside each other at the upper edge.
fn places(stage: &Stage) -> Vec<String> {
    let display = stage.cx.read(|cx| cx.primary_display()).unwrap().id();
    let ids: Vec<_> = stage.icon.items.borrow().iter().map(|i| i.id.clone()).collect();
    let mut at = stage.icon.places.borrow_mut();
    for (n, id) in ids.iter().enumerate() {
        let rect = Rect {
            x: 300.0 + 200.0 * n as f64,
            y: 0.0,
            w: 40.0,
            h: 24.0,
        };
        at.insert(id.clone(), Place { rect, display });
    }
    drop(at);
    ids
}

fn popup(stage: &Stage) -> Option<Page> {
    stage.cx.run_until_parked();
    let window = stage.cx.read(|cx| windows::get("tray", cx))?;
    Some(Page::new("popup", window, &stage.cx))
}

/// The person clicks the first item, some time after the popup was closed.
fn opens(stage: &Stage) -> Page {
    stage.cx.executor().advance_clock(Duration::from_secs(2));
    let id = places(stage).remove(0);
    stage.icon.send(Event::ClickOn(id));
    popup(stage).expect("the popup is open")
}

/// The same when all its values are there. The buttons stand below them, so each value that comes may move them.
fn settled(stage: &Stage) -> Page {
    let page = opens(stage);
    let waits = ["active-alarms-waits", "disk-space-waits"];
    stage.until("its values are there", || waits.iter().all(|w| !page.shows(w)));
    page
}

fn score(stage: &Stage) -> String {
    match stage.link().call(Request::Health).unwrap() {
        Reply::Health(report) => {
            let HealthReport { score, grade, .. } = *report;
            format!("Health {score}, {}", crate::pages::dashboard::grade(grade).1)
        }
        other => panic!("{other:?}"),
    }
}

#[gpui::test]
fn the_popup_opens_at_the_item_that_was_clicked(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let left = |n: usize| {
        let ids = places(&stage);
        stage.icon.send(Event::ClickOn(ids[n].clone()));
        let left = f32::from(popup(&stage).expect("the popup is open").frame().origin.x);
        stage.cx.update(paddock_desktop::tray::close_popover);
        stage.cx.executor().advance_clock(Duration::from_secs(2));
        left
    };
    let (first, third) = (left(0), left(2));
    assert!((third - first - 400.0).abs() < 1.0, "{first} and {third}");
}

#[gpui::test]
fn the_popup_has_values_at_once_and_none_are_asked_after_it_closed(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    assert!(!stage.shell().popover_wants_values());
    let page = opens(&stage);
    assert!(page.shows("popup-cpu-memory") && page.shows("5\u{a0}%") && page.shows("50\u{a0}%"));
    assert!(stage.shell().popover_wants_values());
    let score = score(&stage);
    stage.until("the score is there", || page.shows(&score));
    assert!(page.shows("Monitoring"));
    stage.cx.update(paddock_desktop::tray::close_popover);
    assert!(popup(&stage).is_none());
    assert!(!stage.shell().popover_wants_values());
}

#[gpui::test]
fn with_the_agent_away_the_popup_says_so_and_shows_no_score(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = opens(&stage);
    let score = score(&stage);
    stage.until("the score is there", || page.shows(&score));
    stage.agent_goes();
    stage.until("the popup says it", || page.shows("Agent stopped"));
    assert!(!page.shows(&score) && !page.shows("Monitoring"));
    assert!(!page.shows("No active alarms"), "nobody knows that now");
    stage.next_agent();
    stage.until("it is as before", || page.shows("Monitoring") && !page.shows("popup-notice"));
}

#[gpui::test]
fn a_button_of_the_popup_leads_to_its_window_and_closes_it(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.main().vanish();
    settled(&stage).click("Open Dyno");
    assert!(popup(&stage).is_none());
    stage.main();
    let page = settled(&stage);
    page.click("popup-more").click("Settings…");
    stage.until("the settings are open", || {
        stage.cx.read(|cx| windows::get("settings", cx)).is_some()
    });
    assert!(popup(&stage).is_none());
}

/// On a small screen not all widgets fit. The head and the buttons stay, and the keys lead to the last widget and back.
#[gpui::test]
fn on_a_small_screen_the_popup_scrolls_by_keyboard(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = settled(&stage);
    page.resize(360.0, 400.0);
    stage.cx.run_until_parked();
    let foot = page.bounds("popup-more").expect("the buttons are there");
    assert!(foot.bottom() <= page.frame().size.height);
    let top = || f32::from(page.bounds("popup-cpu-memory").unwrap().origin.y);
    let before = top();
    page.press("tab end");
    let at_end = top();
    assert!(at_end < before - 20.0, "{before} and {at_end}");
    page.press("home");
    assert_eq!(top(), before);
    page.press("pagedown");
    assert!(top() < before);
}

/// The menu is the system's, so it works without any window.
#[gpui::test]
fn the_menu_sends_the_main_window_to_its_page(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.main().vanish();
    stage.shell().navigate(Navigate::Page(To::Power));
    stage.icon.choose("Open Dyno");
    assert!(stage.main().shows("page-power"));
}

#[gpui::test]
fn the_hint_comes_once_for_each_new_icon(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    let told = |icons: &[&str]| {
        let icons: Vec<_> = icons.iter().map(|i| (*i).to_owned()).collect();
        stage.cx.update(|cx| tray_hint::tell(&icons, cx));
        let hint = main.shows("Drag Dyno's icons from ^ to the taskbar to keep them visible");
        stage.cx.update(|cx| notices::resolve(tray_hint::CAUSE, cx));
        hint
    };
    assert_eq!(
        [told(&["a"]), told(&["a"]), told(&["a", "b"]), told(&["b"])],
        [true, false, true, false]
    );
}

/// The menu's deepest place. The number of a process is given again, so its start time goes with it.
#[gpui::test]
fn a_program_in_the_menu_is_known_by_its_start_time(cx: &mut TestAppContext) {
    use dyno_core::power::awake::{AwakeUntil, AwakeView};
    use paddock_desktop::tray::TrayEntry;
    fn has(menu: &[TrayEntry], wanted: &str) -> bool {
        menu.iter().any(|e| match e {
            TrayEntry::Item { text, .. } => text == wanted,
            TrayEntry::Submenu { items, .. } => has(items, wanted),
            _ => false,
        })
    }
    let on = serde_json::json!({ "power": { "keepAwake": { "enabled": true, "trayItem": true } } });
    let stage = Stage::with_settings(cx, &on);
    stage.until("the program is in the menu", || {
        stage.icon.view.borrow().as_ref().is_some_and(|v| has(&v.menu, "Busy"))
    });
    stage.icon.choose("Busy");
    let holds = || match stage.link().call(Request::PowerState).unwrap() {
        Reply::Power(view) => match view.awake {
            AwakeView::Holding { spec, .. } | AwakeView::Waiting { spec, .. } => Some(spec.until),
            _ => None,
        },
        other => panic!("{other:?}"),
    };
    stage.until("the agent keeps it awake", || holds().is_some());
    let Some(AwakeUntil::WhileProcess { process }) = holds() else {
        panic!("{:?}", holds())
    };
    assert!(process.pid == 100 && process.started.is_some(), "{process:?}");
}
