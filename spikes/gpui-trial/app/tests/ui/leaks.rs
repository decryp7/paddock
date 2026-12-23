//! Nothing of a closed dialog or pop-out stays in memory. Only with `--features leak-detection`: without it GPUI's check exists but
//! sees nothing, so these tests would pass whatever happens.

use crate::page::{Folder, TestApp};
use gpui::{AppContext, TestAppContext};
use std::collections::{BTreeMap, BTreeSet};

fn leaves_nothing(app: &TestApp, rounds: usize, round: impl Fn()) {
    // The first round makes what stays on purpose (caches of the dock).
    round();
    let before = app.cx.update(|cx| cx.leak_detector_snapshot());
    (0..rounds).for_each(|_| round());
    app.cx.update(|cx| cx.assert_no_new_leaks(&before));
}

#[gpui::test]
fn dialogs_leave_nothing_behind(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    leaves_nothing(&app, 5, || {
        app.command("view.rename");
        app.dialog().shows("rename");
        app.dialog().press("escape");
        app.main().shows("panel-overview");
    });
}

/// How many entities of each type are alive. The last thing done with an app: the check panics in the middle of an update.
fn alive(app: &TestApp) -> BTreeMap<String, usize> {
    let all = std::panic::AssertUnwindSafe(|| app.cx.update(|cx| cx.assert_no_new_leaks(&Default::default())));
    let found = std::panic::catch_unwind(all).expect_err("the check sees nothing alive");
    let found = found.downcast_ref::<String>().cloned().unwrap_or_default();
    // "Leaked handle for entity <type> (EntityId(..)): ..", one line for each handle.
    let entities: BTreeSet<_> = found
        .lines()
        .filter_map(|l| l.strip_prefix("Leaked handle for entity ")?.split_once("): "))
        .map(|(entity, _)| entity)
        .collect();
    let mut count = BTreeMap::new();
    for e in entities {
        *count.entry(e.split(" (EntityId").next().unwrap_or(e).to_string()).or_default() += 1;
    }
    count
}

/// Counted, not compared by id: the button of the docked view is a new one after each round, and the Kit keeps the focus of each
/// button on the screen in an entity.
#[gpui::test]
fn pop_outs_leave_nothing_behind(cx: &mut TestAppContext) {
    let after = |rounds: usize| {
        let data = Folder::new();
        let app = TestApp::start(cx, &data.0);
        for _ in 0..rounds {
            app.command("view.pop-out:live");
            app.popped("live").shows("panel-live");
            app.popped("live").click("panel-dock");
            app.main().shows("panel-live");
        }
        alive(&app)
    };
    let (never, often) = (after(0), after(20));
    assert!(never.values().sum::<usize>() > 20, "{never:?}");
    assert_eq!(never, often);
}

#[gpui::test]
fn closing_to_the_tray_leaves_nothing_behind(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start_with(cx, &data.0, Default::default(), true);
    let round = || {
        app.click_tray_menu("Show Paddock trial");
        app.main().shows("panel-overview");
        app.main().click_close();
    };
    leaves_nothing(&app, 5, round);
}

/// The check sees a leak: an entity that is kept on purpose.
#[gpui::test]
#[should_panic(expected = "leak")]
fn a_kept_entity_is_found(cx: &mut TestAppContext) {
    let before = cx.update(|cx| cx.leak_detector_snapshot());
    let kept = cx.new(|_| 0u32);
    cx.update(|cx| cx.assert_no_new_leaks(&before));
    drop(kept);
}

/// The menu bar in the window, which Windows always has.
#[gpui::test]
fn closing_a_window_with_its_own_menu_bar_leaves_nothing_behind(cx: &mut TestAppContext) {
    let data = Folder::new();
    let app = TestApp::start(cx, &data.0);
    app.command("view.in-window-menu");
    app.main().click("File").press("escape").click_close();
    let round = || {
        app.click_tray_menu("Show Paddock trial");
        app.main().shows("panel-overview");
        app.main().click_close();
    };
    leaves_nothing(&app, 5, round);
}
