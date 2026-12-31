//! The page in a window in memory, with an agent that measures a computer that isn't there.

use super::facts::{Found, Topic};
use super::view::Dashboard;
use crate::app::tests::Stage;
use crate::data;
use dyno_core::history::HistoryRange;
use dyno_core::protocol::{History, Reply};
use dyno_core::time::Timestamp;
use dyno_core::widgets::{DashboardKind, DashboardWidget, DynoSurface, Metric, SurfaceEdit, SurfaceView};
use gpui::test_support::Page;
use gpui::{AppContext, Entity, Modifiers, TestAppContext, WindowOptions};
use jiff::tz::TimeZone;
use paddock_desktop::windows;
use paddock_widgets::{Edit, PlacementId};
use std::cell::RefCell;
use std::rc::Rc;

/// The dashboard in a window of its own.
struct Shown {
    page: Page,
    dashboard: Entity<Dashboard>,
}

fn shown(stage: &Stage, name: &'static str) -> Shown {
    // The main window's own dashboard would be a second one.
    stage.main().click("alarms");
    let made: Rc<RefCell<Option<Entity<Dashboard>>>> = Rc::default();
    let keeps = made.clone();
    drop(stage.cx.update(|cx| {
        windows::show(name, WindowOptions::default(), cx, move |window, cx| {
            let dashboard = cx.new(|cx| Dashboard::in_zone(TimeZone::UTC, window, cx));
            *keeps.borrow_mut() = Some(dashboard.clone());
            dashboard
        })
    }));
    let page = stage.window(name);
    page.resize(1300.0, 2600.0);
    let dashboard = made.take().unwrap();
    let shown = Shown { page, dashboard };
    stage.until("the widgets are there", || shown.has("health"));
    shown
}

fn id(name: &str) -> PlacementId {
    PlacementId::new(name).unwrap()
}

impl Shown {
    fn has(&self, name: &str) -> bool {
        self.page.shows(&format!("board-widget-{name}"))
    }

    fn edit(&self, stage: &Stage, edit: Edit<DashboardWidget>) {
        let board = stage.cx.read(|cx| self.dashboard.read(cx).board().clone());
        stage.cx.update(|cx| board.update(cx, |board, cx| board.edit(edit, cx)));
    }

    fn removes(&self, stage: &Stage, name: &str) {
        self.edit(stage, Edit::Remove { id: id(name) });
    }
}

/// The names of the widgets that the agent has.
fn at_the_agent(stage: &Stage) -> Vec<String> {
    let commands = stage.cx.read(|cx| crate::data::link(cx).read(cx).commands().clone());
    match commands.layout(DynoSurface::Dashboard) {
        Ok(Reply::WidgetLayout(view)) => match *view {
            SurfaceView::Dashboard(view) => view.layout.placements.iter().map(|p| p.id.to_string()).collect(),
            _ => panic!("the dashboard"),
        },
        other => panic!("{other:?}"),
    }
}

#[gpui::test]
fn the_page_shows_what_the_agent_measures(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    stage.until("its values are there", || {
        dash.page.shows("CPU: 5 %") && dash.page.shows("Memory: 50 %")
    });
    // Each widget has something to say, or says why not.
    stage.until("nothing waits", || !dash.page.shows("board-waiting"));
}

/// The graphics card of this computer tells nothing.
#[gpui::test]
fn a_widget_that_can_measure_nothing_says_so_in_its_place(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    let widget = DashboardWidget::new(DashboardKind::BigNumber, Metric::GpuLoad);
    dash.edit(
        &stage,
        Edit::Add {
            widget,
            span: None,
            at: None,
        },
    );
    stage.until("it says so", || {
        dash.page.shows("Not available on this computer. No GPU load is reported here.")
    });
}

#[gpui::test]
fn a_layout_change_survives_a_restart(cx: &mut TestAppContext) {
    use crate::link::ports::Launcher;
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    dash.removes(&stage, "cpu");
    stage.until("it is gone", || !dash.has("cpu") && dash.has("health"));
    let before = stage.link().connection().unwrap();
    stage.agent.finish(std::time::Duration::ZERO);
    let another = || stage.link().connection().is_some_and(|now| now.agent != before.agent);
    stage.until("another agent answers", another);
    let now = at_the_agent(&stage);
    assert!(!now.contains(&"cpu".to_owned()) && now.contains(&"health".to_owned()), "{now:?}");
}

/// Both windows show the same arrangement, and each changes it before it hears of the other one's change.
#[gpui::test]
fn two_windows_changing_the_layout_lose_nothing(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (one, two) = (shown(&stage, "one"), shown(&stage, "two"));
    one.removes(&stage, "cpu");
    two.removes(&stage, "events");
    let both = |dash: &Shown| !dash.has("cpu") && !dash.has("events") && dash.has("health");
    stage.until("both have both changes", || both(&one) && both(&two));
    let now = at_the_agent(&stage);
    assert!(!now.iter().any(|name| name == "cpu" || name == "events"), "{now:?}");
}

/// A newer Dyno was here. Its arrangement is not understood, and stays as it is.
#[gpui::test]
fn an_unknown_widget_stays_in_the_file(cx: &mut TestAppContext) {
    let newer = serde_json::json!({
        "version": 99,
        "placements": [{"id": "orbit", "x": 0, "y": 0, "w": 4, "h": 5, "widget": {"kind": "orbit"}}],
    });
    let stage = Stage::with_settings(cx, &serde_json::json!({ "dashboardGrid": newer }));
    let dash = shown(&stage, "dash");
    dash.removes(&stage, "cpu");
    // A change of the popup writes the whole file.
    let commands = stage.cx.read(|cx| crate::data::link(cx).read(cx).commands().clone());
    let Ok(Reply::WidgetLayout(popup)) = commands.layout(DynoSurface::Popover) else {
        panic!("the popup")
    };
    let SurfaceView::Popover(popup) = *popup else { panic!("the popup") };
    let remove = Edit::Remove {
        id: popup.layout.placements[0].id.clone(),
    };
    commands.edit_layout(SurfaceEdit::Popover(remove), None).unwrap();
    stage.cx.run_until_parked();
    assert!(dash.has("cpu"));
    let file = std::fs::read(stage.settings_file()).unwrap();
    let file: serde_json::Value = serde_json::from_slice(&file).unwrap();
    assert_eq!(file["dashboardGrid"], newer);
}

fn history(to: i64) -> History {
    let point = |at| dyno_core::history::point_from(&dyno_platform::fake::quiet_sample(Timestamp(at)));
    History {
        range: HistoryRange::Day,
        from: Timestamp(to - 1_000_000),
        to: Timestamp(to),
        resolution_ms: 1000,
        points: (0..1000).rev().map(|n| point(to - n * 1000)).collect(),
        events: Vec::new(),
        top_consumers: Vec::new(),
        disk_trends: Vec::new(),
        boots: Vec::new(),
        crashes: Vec::new(),
        core_points: Vec::new(),
    }
}

#[gpui::test]
fn zoom_keeps_the_time_under_the_cursor(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    // Only one chart, and no later answer of the agent between those of the test.
    dash.removes(&stage, "disk-trend");
    let (source, charts) = stage.cx.read(|cx| {
        let page = dash.dashboard.read(cx);
        (page.source().clone(), page.charts.clone())
    });
    stage.until("the agent's own answer is there", || {
        let asks = stage.cx.read(|cx| {
            let known = &source.read(cx).known;
            matches!(known.history().shows(&Default::default()), data::Shows::Unasked) || known.is_asking(Topic::History)
        });
        !dash.has("disk-trend") && !asks
    });
    let answer = |to| {
        let answer = Ok(Found::History(Box::new(history(to))));
        stage
            .cx
            .update(|cx| source.update(cx, |s, cx| s.answer(Topic::History, answer, cx)));
        stage.cx.run_until_parked();
    };
    answer(2_000_000);
    let chart = charts.borrow()[&id("history")].clone();
    let axis = stage.cx.read(|cx| chart.read(cx).chart().read(cx).axis().clone());
    let seen = || stage.cx.read(|cx| axis.read(cx).seen());
    let under = || stage.cx.read(|cx| axis.read(cx).cursor()).unwrap();
    dash.page.point_at("chart-plot", -100.0, 0.0);
    let before = (under(), seen());
    dash.page.scroll_here(0.0, 100.0, Modifiers::default());
    // The pointer has to move for the cursor to be read again.
    dash.page.point_at("chart-plot", -99.0, 0.0);
    let after = (under(), seen());
    assert_ne!(after.1, before.1, "it is zoomed");
    assert!((after.0 - before.0).abs() <= 3_000, "{before:?} {after:?}");
    // The history comes again each minute, and the part that is seen stays.
    answer(2_060_000);
    assert_eq!(seen(), after.1);
}

#[gpui::test]
fn a_choice_about_the_processor_stays(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    stage.until("it is there", || dash.page.shows("cpu-each"));
    assert!(!dash.page.shows("cores-Cores"));
    dash.page.click("cpu-each");
    assert!(dash.page.shows("cores-Cores"));
    dash.page.vanish();
    let again = shown(&stage, "again");
    stage.until("as before", || again.page.shows("cores-Cores"));
}

#[gpui::test]
fn a_check_begins_when_the_person_wants_it(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    stage.until("it can be asked", || dash.page.shows("Check now"));
    dash.page.click("Check now");
    stage.until("it has an answer", || {
        dash.page.shows("Check again") && dash.page.shows("See the evidence")
    });
}
