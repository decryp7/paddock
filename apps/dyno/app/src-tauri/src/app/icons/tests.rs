//! The icons, their menu and their popup in a whole Dyno, on icons in memory.

use crate::app::tests::{ends, Stage};
use crate::tray_hint;
use dyno_core::health::HealthReport;
use dyno_core::protocol::{Reply, Request};
use dyno_core::widgets::popover_values::Page as To;
use gpui::test_support::Page;
use gpui::theme::Theme;
use gpui::{App, Task, TestAppContext, Window};
use paddock_desktop::notices;
use paddock_desktop::tray::{Event, Place, Rect};
use paddock_desktop::windows::{self, By, Step};
use std::cell::Cell;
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
    stage.later(Duration::from_secs(2));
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
        stage.later(Duration::from_secs(2));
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

/// The person's own order, from the top. With none left, the popup says how to get some.
#[gpui::test]
fn the_popup_shows_the_widgets_in_their_order_or_offers_to_choose(cx: &mut TestAppContext) {
    use dyno_core::widgets::SurfaceEdit;
    use paddock_widgets::{Edit, PlacementId};
    let stage = Stage::new(cx);
    let page = settled(&stage);
    let widgets = ["active-alarms", "disk-space", "cpu-memory"];
    let tops = || widgets.map(|id| page.bounds(&format!("popup-{id}")).map(|b| f32::from(b.origin.y)));
    let first = tops();
    assert!(first[0].is_some() && first[0] < first[1] && first[1] < first[2], "{first:?}");
    let edit = |edit| {
        let edit = SurfaceEdit::Popover(edit);
        let request = Request::EditWidgetLayout { edit, base_revision: None };
        stage.link().call(request).unwrap();
    };
    let id = |id: &str| PlacementId::new(id).unwrap();
    edit(Edit::Move {
        id: id("cpu-memory"),
        to: 0,
    });
    stage.until("the popup follows", || tops()[2] < tops()[0]);
    for widget in widgets {
        edit(Edit::Remove { id: id(widget) });
    }
    stage.until("nothing is left", || page.shows("Choose widgets"));
    page.click("Choose widgets");
    stage.until("the settings are open", || {
        stage.cx.read(|cx| windows::get("settings", cx)).is_some()
    });
}

/// "Memory, 88.8 of 99.9 GB" is not cut. Its letters are 135.02 px wide at 12 px in the font's own file; a window in memory has other letters.
#[gpui::test]
fn the_words_for_the_memory_fit_beside_the_cpu(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = settled(&stage);
    let half = page.bounds("half-CPU").expect("both halves have one width");
    assert!(f32::from(half.size.width) > 135.02, "{half:?}");
    assert_eq!(stage.cx.read(|cx| f32::from(Theme::get(cx).text.label.size)), 12.0);
}

/// The two last entries both end Dyno. Only the last one stops an agent for good, whoever keeps it.
#[gpui::test]
fn the_menu_of_the_popup_customizes_and_quits(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    settled(&stage).click("popup-more").click("Customize widgets…");
    stage.until("the settings are open", || {
        stage.cx.read(|cx| windows::get("settings", cx)).is_some()
    });
    stage.shell().set_keeps_measuring(true);
    let page = settled(&stage);
    page.click("popup-more");
    assert!(page.shows("Quit Dyno (keeps measuring)"));
    drop(stage);
    for (entry, is_noted) in [("Quit Dyno (stops measuring)", false), ("Quit and stop measuring", true)] {
        let stage = Stage::new(cx);
        let (root, ends) = (stage.link().dirs.root().to_path_buf(), ends(&stage));
        stage.shell().set_keeps_measuring(false);
        settled(&stage).click("popup-more").click(entry);
        stage.until("Dyno quits", || *ends.lock().unwrap() == 1);
        stage.until("the agent has ended", || !stage.agent.runs());
        assert_eq!(crate::quit::peek_marker(&root).is_some(), is_noted, "{entry}");
    }
}

#[gpui::test]
fn the_popup_restarts_an_agent_that_stopped(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = settled(&stage);
    stage.agent_goes();
    stage.until("the popup says it", || page.shows("Agent stopped"));
    stage.agent.refuses.store(false, std::sync::atomic::Ordering::SeqCst);
    page.click("Restart agent");
    stage.until("it is as before", || page.shows("Monitoring") && !page.shows("popup-notice"));
}

/// Between press and release the message above takes no room, so the click reaches what the person pressed.
#[gpui::test]
fn a_message_moves_nothing_away_under_a_press(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = settled(&stage);
    let top = || page.bounds("popup-disk-space").unwrap().top();
    let before = top();
    page.hold("popup-disk-space", 0.0, 0.0);
    stage.agent_goes();
    stage.until("the popup knows it", || page.shows("Agent stopped"));
    assert_eq!(top(), before);
    page.release();
    stage.until("the message has its room", || top() > before);
}

// clock: data — the windows' clock stands still until the test moves it
/// It stays connected and says nothing: no window is open, and the icons and the popup don't take the last reading for the present.
#[gpui::test]
fn an_agent_that_says_nothing_is_not_monitoring(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.main().vanish();
    let held = stage.agent.fake.hold_samples();
    stage.until_later(Duration::from_secs(1), "the icons say it", || {
        stage
            .icon
            .items
            .borrow()
            .iter()
            .all(|i| i.tooltip.ends_with("the agent sends nothing new"))
    });
    // It opens after that.
    let page = opens(&stage);
    stage.rests();
    assert!(page.shows("Nothing new") && page.shows("popup-notice"));
    assert!(stage.link().connected() && !page.shows("Monitoring"));
    let tips = || stage.icon.items.borrow().iter().map(|i| i.tooltip.clone()).collect::<Vec<_>>();
    stage.until("the icons say it", || {
        tips().iter().all(|t| t.ends_with("the agent sends nothing new"))
    });
    // The way out makes a new connection. On it the agent sends its newest reading once more, and that is still nothing new.
    let before = stage.link().connection();
    page.click("Try again");
    stage.until("a new connection is there", || {
        stage.link().connection().is_some_and(|now| before.as_ref() != Some(&now))
    });
    stage.rests();
    assert!(page.shows("popup-notice") && !page.shows("Monitoring"));
    drop(held);
    stage.until("it is as before", || page.shows("Monitoring") && !page.shows("popup-notice"));
    stage.until("the icons show readings", || tips().iter().all(|t| !t.contains("nothing new")));
}

#[gpui::test]
fn a_button_of_the_popup_leads_to_its_window_and_closes_it(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.main().vanish();
    stage.cx.update(windows::steps);
    // The popup takes the keyboard without making Dyno the active program, so its button has to do that.
    let by = By::Popover;
    settled(&stage).click("Open Dyno");
    assert!(popup(&stage).is_none());
    stage.main();
    assert_eq!(stage.cx.update(windows::steps), [Step::Asked(by), Step::Ahead(by)]);
    let page = settled(&stage);
    page.click("popup-more").click("Settings…");
    stage.until("the settings are open", || {
        stage.cx.read(|cx| windows::get("settings", cx)).is_some()
    });
    assert!(popup(&stage).is_none());
}

#[gpui::test]
fn the_settings_of_the_popup_stand_in_front_of_the_main_window(cx: &mut TestAppContext) {
    let (stage, by) = (Stage::new(cx), By::Popover);
    stage.cx.update(|cx| crate::engine_settings::show(None, cx));
    stage.rests();
    // Both are open, and the main window stands in front.
    let window = |name| stage.cx.read(|cx| windows::get(name, cx));
    let in_front = || stage.cx.read(|cx| cx.active_window());
    stage.cx.update(|cx| windows::to_front("main", cx));
    stage.rests();
    assert_eq!(in_front(), window("main"));
    let page = settled(&stage);
    stage.cx.update(windows::steps);
    page.click("popup-more").click("Settings…");
    let brought = Cell::new(0);
    stage.until("both were brought to the front", || {
        let steps = stage.cx.update(windows::steps);
        brought.set(brought.get() + steps.iter().filter(|step| **step == Step::Ahead(by)).count());
        brought.get() == 2
    });
    assert_eq!(in_front(), window("settings"), "the main window comes first, and then the settings");
}

/// "Quit and stop measuring" first waits for the agent, and the wish must last that long.
#[gpui::test]
fn the_window_that_keeps_dyno_from_quitting_stands_in_front(cx: &mut TestAppContext) {
    for entry in ["Quit Dyno (stops measuring)", crate::quit::QUIT_STOP_LABEL] {
        let stage = Stage::new(cx);
        stage.shell().set_keeps_measuring(false);
        let main = stage.main().window();
        let refuse = |window: &mut Window, cx: &mut App| windows::before_close(window, cx, |_, _| Some(Task::ready(false)));
        stage.cx.update(|cx| main.update(cx, |_, window, cx| refuse(window, cx))).unwrap();
        let page = settled(&stage);
        stage.cx.update(windows::steps);
        page.click("popup-more").click(entry);
        stage.until("the main window stands in front", || {
            stage.cx.update(windows::steps).contains(&Step::Ahead(By::Popover))
        });
    }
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
    stage.shell().navigate(To::Power);
    stage.rests();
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

/// Only Windows hides new icons, so only there somebody is told about those of a first start.
#[gpui::test]
fn only_windows_gets_the_hint_at_a_first_start(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    assert!(stage.icon.view.borrow().is_some());
    assert_eq!(stage.cx.read(|cx| tray_hint::told_of(cx).is_empty()), !cfg!(windows));
    // What it remembers can be damaged.
    let damaged = serde_json::json!({ "icons": [1, "a"] }).as_object().unwrap().clone();
    stage.cx.update(|cx| paddock_desktop::layout::remember("tray-hint", damaged, cx));
    assert_eq!(stage.cx.read(tray_hint::told_of), ["a"]);
}

/// Elsewhere than on Windows there are no such settings, so its button fails, and that is said.
#[cfg(not(windows))]
#[gpui::test]
fn a_taskbar_whose_settings_do_not_open_is_said(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    stage.cx.update(|cx| tray_hint::tell(&["a".to_owned()], cx));
    main.click("Open taskbar settings");
    stage.until("it is said", || main.shows("Could not open the taskbar settings"));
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

// clock: data — the windows' clock stands still until the test moves it
/// The panel's program can go and come back at any time, and only a desktop on Linux can have none.
#[cfg(target_os = "linux")]
#[gpui::test]
fn icons_that_go_and_come_back_are_told_in_the_window(cx: &mut TestAppContext) {
    use dyno_core::tray_host::NO_HOST_SUMMARY;
    let stage = Stage::new(cx);
    let main = stage.main();
    main.resize(1400.0, 900.0);
    assert!(!main.shows("health-status"));
    let view = stage.icon.view.take();
    assert!(view.is_some());
    // Without it, the next reading would show the icon again.
    stage.icon.refused.set(true);
    stage.icon.send(Event::Gone);
    stage.cx.run_until_parked();
    stage.later(std::time::Duration::from_secs(9));
    stage.rests();
    assert!(!main.shows("health-status"), "a panel that starts anew has a moment for it");
    stage.later(std::time::Duration::from_secs(1));
    stage.until("the status bar says it", || main.shows("health-status"));
    main.click("health-status");
    assert!(main.shows(NO_HOST_SUMMARY), "and why, in what it opens");
    let settings = crate::engine_settings::tests::page(&stage, "menu-bar");
    stage.until("the settings say it", || settings.shows("no-place"));
    stage.icon.refused.set(false);
    *stage.icon.view.borrow_mut() = view;
    stage.icon.send(Event::Back);
    stage.until("the status bar is quiet again", || !main.shows("health-status"));
    stage.until("and so are the settings", || !settings.shows("no-place"));
}
