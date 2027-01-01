//! The page in a window in memory, with an agent that measures a computer that isn't there.

use super::facts::{Found, Known, Topic};
use super::options;
use super::source::Source;
use super::view::Dashboard;
use crate::app::tests::Stage;
use crate::data;
use crate::data::tests::{shut, tell};
use crate::dto::CommandError;
use crate::front::Push;
use crate::pages::commands::Act;
use crate::testrig::live;
use dyno_core::baseline::{BaselineItem, BaselineMetric, BaselineOverview, Judgement, Learning, State, Strength};
use dyno_core::diagnosis::Diagnosis;
use dyno_core::hardware::Confidence;
use dyno_core::history::HistoryRange;
use dyno_core::metrics::Reading;
use dyno_core::process::{Measured, UnavailableReason};
use dyno_core::protocol::{History, Reply};
use dyno_core::read_via::ReadVia;
use dyno_core::time::Timestamp;
use dyno_core::widgets::wire::DashboardView;
use dyno_core::widgets::{DashboardKind, DashboardWidget, DynoSurface, Metric, SurfaceEdit, SurfaceView};
use gpui::test_support::Page;
use gpui::theme::Theme;
use gpui::{AnyView, AppContext, Entity, Modifiers, TestAppContext, WindowOptions};
use jiff::tz::TimeZone;
use paddock_desktop::{dialogs, windows};
use paddock_widgets::{Edit, KindSize, PlacementId, StepsInfo, Stored};
use std::cell::RefCell;
use std::rc::Rc;

/// The dashboard in a window of its own.
struct Shown {
    page: Page,
    dashboard: Entity<Dashboard>,
}

fn shown(stage: &Stage, name: &'static str) -> Shown {
    shown_with(stage, name, "health")
}

/// The dashboard, once it has this widget.
fn shown_with(stage: &Stage, name: &'static str, widget: &str) -> Shown {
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
    stage.until("the widgets are there", || shown.has(widget));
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

    fn source(&self, stage: &Stage) -> Entity<Source> {
        stage.cx.read(|cx| self.dashboard.read(cx).source().clone())
    }

    fn known<R>(&self, stage: &Stage, look: impl FnOnce(&Known, &data::Standing) -> R) -> R {
        let source = self.source(stage);
        stage.cx.read(|cx| look(&source.read(cx).known, &data::standing(cx)))
    }

    /// No later answer of the agent about the history comes between those of the test.
    fn has_one_chart(&self, stage: &Stage) {
        self.removes(stage, "disk-trend");
        stage.until("the agent's own answer is there", || {
            let asks = self.known(stage, |known, _| known.is_asking(Topic::History));
            let is_there = self.known(stage, |known, s| data::all(known.history()).shows(s).however_old().is_some());
            !self.has("disk-trend") && !asks && is_there
        });
    }

    fn answers(&self, stage: &Stage, history: Result<Found, CommandError>) {
        let source = self.source(stage);
        stage
            .cx
            .update(|cx| source.update(cx, |s, cx| s.answer(Topic::History, history, cx)));
        stage.cx.run_until_parked();
    }

    /// A history with two drives, once the agent's own answer has come: a later one would take its place.
    fn gets_two_drives(&self, stage: &Stage) {
        let trend = |disk: &str| dyno_core::forecast::DiskTrend {
            disk: disk.into(),
            total: 4_000_000_000_000,
            forecast: dyno_core::forecast::Forecast::NotFilling,
            points: vec![dyno_core::forecast::DiskTrendPoint {
                at: Timestamp(1_500_000),
                free: 640_000_000_000,
            }],
        };
        let mut found = history(2_000_000);
        found.disk_trends = vec![trend("Archive"), trend("System")];
        stage.until("the agent's own answer is there", || {
            self.known(stage, |known, s| {
                data::all(known.history()).shows(s).however_old().is_some() && !known.is_asking(Topic::History)
            })
        });
        let source = self.source(stage);
        stage.cx.update(|cx| source.update(cx, |s, cx| s.happens(&[Topic::History], cx)));
        self.answers(stage, Ok(Found::History(Box::new(found))));
        std::thread::sleep(std::time::Duration::from_secs(2));
        stage.cx.run_until_parked();
    }

    fn removes(&self, stage: &Stage, name: &str) {
        self.edit(stage, Edit::Remove { id: id(name) });
    }
}

/// The arrangement that the agent has.
fn layout_at_the_agent(stage: &Stage) -> DashboardView {
    let commands = stage.cx.read(|cx| crate::data::link(cx).read(cx).commands().clone());
    match commands.layout(DynoSurface::Dashboard) {
        Ok(Reply::WidgetLayout(view)) => match *view {
            SurfaceView::Dashboard(view) => view,
            _ => panic!("the dashboard"),
        },
        other => panic!("{other:?}"),
    }
}

/// The names of the widgets that the agent has.
fn at_the_agent(stage: &Stage) -> Vec<String> {
    let view = layout_at_the_agent(stage);
    view.layout.placements.iter().map(|p| p.id.to_string()).collect()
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

// clock: data — the windows' clock stands still until the test moves it
/// The stand-in's list of processes doesn't hold Dyno, so what it needs is not known, and that is no 0.
#[gpui::test]
fn what_dyno_needs_is_not_called_nothing_when_nobody_measured_it(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    stage.until("the page is there", || main.shows("own-cost"));
    let line = main.bounds("own-cost").unwrap();
    // Each of the two says why, one after the other and back again.
    for sign in ["own-cpu", "own-memory", "own-cpu"] {
        assert!(line.contains(&main.bounds(sign).unwrap().center()), "{sign}");
        main.point_at(sign, 0.0, 0.0);
        stage.later(std::time::Duration::from_secs(1));
        stage.cx.run_until_parked();
        assert!(main.shows("tip"), "{sign} says why");
        main.point_at("own-cost", 0.0, 300.0);
        stage.later(std::time::Duration::from_secs(1));
        stage.cx.run_until_parked();
        assert!(!main.shows("tip"), "{sign} is left");
    }
}

// clock: data — the windows' clock stands still until the test moves it
/// "On for 0 s" would say that the computer was started just now.
#[gpui::test]
fn how_long_the_computer_is_on_is_a_sign_with_its_reason_when_the_system_does_not_say_it(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    shut(&stage);
    tell(&stage, Push::Live(Box::new(live(5.0))));
    assert!(main.shows("on-since") && !main.shows("on-for"));
    let mut update = live(5.0);
    update.system.uptime_secs = Reading::unavailable("no answer");
    tell(&stage, Push::Live(Box::new(update)));
    let line = main.bounds("on-since").unwrap();
    assert!(line.contains(&main.bounds("on-for").unwrap().center()));
    main.point_at("on-for", 0.0, 0.0);
    stage.later(std::time::Duration::from_secs(1));
    stage.cx.run_until_parked();
    assert!(main.shows("tip"), "it says why");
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
        crashes: dyno_core::metrics::Reading::Available(dyno_core::issues::Counted::all(Vec::new())),
        core_points: Vec::new(),
    }
}

#[gpui::test]
fn zoom_keeps_the_time_under_the_cursor(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    // Only one chart, and no later answer of the agent between those of the test.
    dash.has_one_chart(&stage);
    let charts = stage.cx.read(|cx| dash.dashboard.read(cx).charts.clone());
    let answer = |to| dash.answers(&stage, Ok(Found::History(Box::new(history(to)))));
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

/// The ids of the alerts, when they are what the agent knows now.
fn alerts(known: &Known, standing: &data::Standing) -> Vec<String> {
    match data::all(&known.alerts).shows(standing) {
        data::Shows::Now(all) => all.iter().map(|a| a.id.clone()).collect(),
        _ => Vec::new(),
    }
}

/// Nothing tells the page of an alert that came while nobody was connected.
#[gpui::test]
fn after_another_agent_the_page_asks_for_everything_again(cx: &mut TestAppContext) {
    use crate::link::ports::Launcher;
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    let is_current = |known: &Known, standing: &data::Standing| matches!(data::all(&known.alerts).shows(standing), data::Shows::Now(_));
    stage.until("the alerts are there", || dash.known(&stage, is_current));
    // An old one would be tidied away when the agent starts.
    let mut new = crate::testrig::alert("meanwhile");
    new.at = dyno_agent::agent::now();
    let shared = stage.agent.shared();
    shared.core.lock().unwrap().store.put_alert(&new).unwrap();
    drop(shared);
    stage.agent.finish(std::time::Duration::ZERO);
    stage.until("the new alert is there", || {
        dash.known(&stage, |known, standing| alerts(known, standing).contains(&"meanwhile".to_owned()))
    });
}

/// Somebody else changed the arrangement, and the news of it was lost.
#[gpui::test]
fn after_lost_news_the_arrangement_is_the_agents_own(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    let shared = stage.agent.shared();
    let remove = Edit::Remove { id: id("cpu") };
    let mut core = shared.core.lock().unwrap();
    let grid: &mut Stored<_> = &mut core.settings.dashboard;
    grid.edit(remove).unwrap();
    drop(core);
    stage.cx.update(|cx| data::link(cx).clone().update(cx, |link, cx| link.misses(cx)));
    stage.until("it is gone here too", || !dash.has("cpu"));
}

/// The widget keeps its name and its place, and needs an answer that nothing asked for until now.
#[gpui::test]
fn a_widget_with_another_value_gets_it(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    let add = |metric| Edit::Add {
        widget: DashboardWidget::new(DashboardKind::BigNumber, metric),
        span: None,
        at: None,
    };
    let before = at_the_agent(&stage);
    dash.edit(&stage, add(Metric::Swap));
    let new = || at_the_agent(&stage).into_iter().find(|name| !before.contains(name));
    stage.until("it is there", || new().is_some_and(|name| dash.has(&name)));
    let counter = r"\Disk(C:)\Queue".to_owned();
    let widget = DashboardWidget::new(DashboardKind::BigNumber, Metric::PerfCounter(counter.clone()));
    dash.edit(
        &stage,
        Edit::Replace {
            id: id(&new().unwrap()),
            widget,
        },
    );
    stage.until("it is asked for", || {
        dash.known(&stage, |known, _| known.paths() == [counter.clone()])
    });
    stage.until("nothing waits", || !dash.page.shows("board-waiting"));
}

/// The buttons that choose are there in every state, else nobody could go back from a range that can't be read.
#[gpui::test]
fn what_can_be_chosen_stays_while_the_history_is_missing(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    dash.has_one_chart(&stage);
    dash.answers(&stage, Ok(Found::History(Box::new(history(2_000_000)))));
    assert!(dash.page.shows("chart-plot"));
    let source = dash.source(&stage);
    let change = |change: &dyn Fn(&mut Known)| {
        stage.cx.update(|cx| {
            source.update(cx, |source, cx| {
                change(&mut source.known);
                cx.notify();
            });
        });
        stage.cx.run_until_parked();
    };
    let buttons = || ["history-range-1 h", "history-range-30 d", "consumers-now", "consumers-then"].map(|name| dash.page.shows(name));
    // Nobody has asked for this one.
    change(&|known| known.chosen.range = HistoryRange::Month);
    assert_eq!((buttons(), dash.page.shows("chart-plot")), ([true; 4], false));
    dash.answers(&stage, Err(CommandError::internal("No answer.")));
    assert_eq!((buttons(), dash.page.shows("chart-plot")), ([true; 4], false));
    dash.page.click("history-range-24 h");
    stage.until("it is asked for again", || {
        dash.known(&stage, |known, standing| {
            matches!(data::all(known.history()).shows(standing), data::Shows::Now(_))
        })
    });
}

#[gpui::test]
fn a_command_reads_the_history_again(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    dash.has_one_chart(&stage);
    dash.answers(&stage, Err(CommandError::internal("No answer.")));
    let is_there = || {
        dash.known(&stage, |known, standing| {
            matches!(data::all(known.history()).shows(standing), data::Shows::Now(_))
        })
    };
    assert!(!is_there());
    let page = AnyView::from(dash.dashboard.clone());
    let main = stage.main();
    let does = |_, window: &mut gpui::Window, cx: &mut gpui::App| Act::RefreshHistory.on(&page, window, cx);
    stage.cx.update(|cx| main.window().update(cx, does)).unwrap();
    stage.until("it is read again", is_there);
    // The button of the widget does the same.
    dash.answers(&stage, Err(CommandError::internal("No answer.")));
    assert!(!is_there());
    dash.page.click("history-renew");
    stage.until("it is read again", is_there);
    // And so does the one beside the reason. The apps of the range say the same.
    dash.removes(&stage, "consumers");
    stage.until("it is gone", || !dash.has("consumers"));
    dash.answers(&stage, Err(CommandError::internal("No answer.")));
    dash.page.click("Try again");
    stage.until("it is read again", is_there);
}

/// The person chooses twice, and the first answer comes after the second choice.
#[gpui::test]
fn an_answer_belongs_to_the_range_that_was_asked_for(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    dash.has_one_chart(&stage);
    let source = dash.source(&stage);
    let choose = |range| {
        stage
            .cx
            .update(|cx| source.update(cx, |s, cx| s.choose(|known| known.chosen.range = range, cx)));
    };
    choose(HistoryRange::Week);
    choose(HistoryRange::Month);
    stage.until("both are answered", || {
        dash.known(&stage, |known, _| !known.is_asking(Topic::History))
    });
    for range in [HistoryRange::Week, HistoryRange::Month] {
        stage.cx.update(|cx| source.update(cx, |s, _| s.known.chosen.range = range));
        let of = dash.known(&stage, |known, standing| {
            let past = known.history();
            past.current(standing).map(|()| past.last_known().unwrap().range)
        });
        assert_eq!(of, Ok(range));
    }
}

#[gpui::test]
fn the_choices_and_the_last_check_survive_a_change_of_the_page(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    dash.page.click("history-range-7 d");
    stage.until("it can be asked", || dash.page.shows("Check now"));
    dash.page.click("Check now");
    stage.until("it has an answer", || dash.page.shows("Check again"));
    dash.page.vanish();
    drop(dash);
    let again = shown(&stage, "again");
    let chosen = again.known(&stage, |known, _| known.chosen.range);
    assert_eq!(chosen, HistoryRange::Week);
    stage.until("the last check is there", || again.page.shows("Check again"));
}

/// The figures beside the last verdict are those of now, so the verdict says from when it is.
#[gpui::test]
fn the_last_check_says_when_it_was_made(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    stage.until("it can be asked", || dash.page.shows("Check now"));
    shut(&stage);
    let nine = Timestamp(1_800_003_600_000);
    let headline = "Nothing slows it down".into();
    let verdict = Diagnosis {
        at: nine,
        window_secs: 60,
        headline,
        causes: Vec::new(),
    };
    let source = dash.source(&stage);
    let answer = Ok(Found::Diagnosis(verdict));
    stage
        .cx
        .update(|cx| source.update(cx, |s, cx| s.answer(Topic::Diagnosis, answer, cx)));
    let mut later = live(5.0);
    later.system.at = Timestamp(nine.0 + 5 * 3_600_000);
    tell(&stage, Push::Live(Box::new(later)));
    assert!(dash.page.shows("Checked at 09:00"));
}

/// What only the helper reads leads to the helper.
#[gpui::test]
fn a_temperature_leads_to_the_helper(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    let widget = DashboardWidget::new(DashboardKind::BigNumber, Metric::Temperature);
    let (span, at) = (None, None);
    dash.edit(&stage, Edit::Add { widget, span, at });
    shut(&stage);
    let mut update = live(5.0);
    update.system.temperatures = Reading::unavailable("off");
    update.via.temperatures = ReadVia::needs_admin("The sensors");
    tell(&stage, Push::Live(Box::new(update)));
    stage.until("the way to it is there", || dash.page.shows("whence-step"));
}

/// What was typed stays until the agent has stored it.
#[gpui::test]
fn the_options_stay_open_until_they_are_stored(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    let opens = || {
        stage.cx.update(|cx| {
            let board = dash.dashboard.read(cx).board().clone();
            let of = id("top-processes");
            dash.page
                .window()
                .update(cx, |_, window, cx| options::show(board, of, window, cx))
                .unwrap();
        });
        stage.cx.run_until_parked();
        let blocking = stage.cx.read(|cx| dialogs::blocking(dash.page.window().window_id(), cx));
        Page::new("options", blocking.expect("the options are open"), &stage.cx)
    };
    let is_open = || stage.cx.read(|cx| dialogs::blocking(dash.page.window().window_id(), cx)).is_some();
    let options = opens();
    options.click("Save options");
    stage.until("it is stored, and the window goes", || !is_open());
    let options = opens();
    // Somebody else removes the widget meanwhile.
    dash.removes(&stage, "top-processes");
    stage.until("it is gone", || !dash.has("top-processes"));
    options.click("Save options");
    stage.until("it says why", || options.shows("wrong"));
    assert!(is_open());
    options.vanish();
}

#[gpui::test]
fn the_button_to_arrange_stands_beside_the_one_to_the_processes(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    let middle = |name| dash.page.bounds(name).unwrap().center().y;
    assert_eq!(middle("board-edit"), middle("open-processes"));
    dash.page.click("board-edit");
    assert!(dash.page.shows("board-done") && !dash.page.shows("board-edit"));
}

/// Each kind that can be put on the dashboard, also those that it doesn't begin with.
#[gpui::test]
fn every_kind_has_something_to_show(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    dash.page.resize(1300.0, 6000.0);
    let there = |stage: &Stage| -> Vec<_> {
        let view = layout_at_the_agent(stage);
        view.layout.placements.iter().map(|p| p.widget.kind).collect()
    };
    let all: Vec<_> = layout_at_the_agent(&stage).catalogue.kinds.iter().map(|k| k.kind).collect();
    assert!(all.len() > 10, "{all:?}");
    for kind in all {
        if !there(&stage).contains(&kind) {
            let metric = Metric::CHOICES.into_iter().find(|m| kind.accepts(m)).unwrap();
            let widget = DashboardWidget::new(kind, metric);
            let (span, at) = (None, None);
            dash.edit(&stage, Edit::Add { widget, span, at });
            // The board takes no second change while one is on its way.
            stage.until("it is there", || {
                there(&stage).contains(&kind) && at_the_agent(&stage).iter().all(|id| dash.has(id))
            });
        }
    }
    let ids = at_the_agent(&stage);
    stage.until("all are drawn, and none waits", || {
        ids.iter().all(|id| dash.has(id)) && !dash.page.shows("board-waiting")
    });
}

/// The list moves first. At its end the board goes on.
#[gpui::test]
fn the_wheel_and_the_keys_move_the_events_before_the_board(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    shut(&stage);
    let one = |n: i64| {
        let mut alert = crate::testrig::alert(&n.to_string());
        (alert.at, alert.title) = (Timestamp(n), format!("Alert {n}"));
        alert
    };
    let source = dash.source(&stage);
    stage.until("no answer of the agent is on its way", || {
        dash.known(&stage, |known, _| {
            !known.is_asking(Topic::Alerts) && !known.is_asking(Topic::Activities)
        })
    });
    stage
        .cx
        .update(|cx| source.update(cx, |s, cx| s.happens(&[Topic::Alerts, Topic::Activities], cx)));
    for (topic, found) in [
        (Topic::Alerts, Found::Alerts((1..=60).map(one).collect())),
        (Topic::Activities, Found::Activities(Vec::new())),
    ] {
        stage.cx.update(|cx| source.update(cx, |s, cx| s.answer(topic, Ok(found), cx)));
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    stage.cx.run_until_parked();
    stage.cx.run_until_parked();
    let top = || dash.page.bounds("board-widget-events").unwrap().top();
    let down = f32::from(top()) - 250.0;
    dash.page.resize(1300.0, 700.0);
    dash.page.scroll("board-scroll", 0.0, -down);
    assert!(dash.page.shows("Alert 60") && !dash.page.shows("Alert 1"));
    assert!(dash.page.shows("more-below-recent-events"));
    // By key: the list is a stop, and the keys move it.
    dash.page.click("board-widget-events");
    let mut stops = 0;
    while !dash.page.shows("Alert 1") {
        dash.page.press("tab end");
        stops += 1;
        assert!(stops < 100, "the keyboard never comes to the list");
    }
    dash.page.press("home");
    assert!(dash.page.shows("Alert 60") && !dash.page.shows("Alert 1"));
    let before = top();
    dash.page.scroll("board-inside-events", 0.0, -100.0);
    assert_eq!(top(), before, "the list moved, not the board");
    // As a wheel does it: one step after the other.
    let mut steps = 0;
    while !dash.page.shows("Alert 1") {
        dash.page.scroll("board-inside-events", 0.0, -100.0);
        steps += 1;
        assert!(steps < 100, "the oldest one is never reached");
    }
    assert!(!dash.page.shows("Alert 60") && !dash.page.shows("more-below-recent-events"));
    dash.page.scroll("board-inside-events", 0.0, -100.0);
    let before = top();
    dash.page.scroll_here(0.0, -40.0, Modifiers::default());
    assert!(top() < before, "at its end the board goes on");
}

/// The likeliest cause stands there with its ways on, the others only when the person wants them.
#[gpui::test]
fn the_other_causes_come_when_they_are_wanted(cx: &mut TestAppContext) {
    use dyno_core::anomaly::Evidence;
    use dyno_core::diagnosis::{Cause, CauseKind, Hint, HintLink};
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    stage.until("it can be asked", || dash.page.shows("Check now"));
    assert!(!dash.page.shows("See the evidence"));
    shut(&stage);
    let cause = |title: &str, hints| Cause {
        kind: CauseKind::CpuHog,
        title: title.into(),
        explanation: String::new(),
        confidence: 0.8,
        evidence: vec![Evidence {
            label: format!("{title} at"),
            value: "91 %".into(),
        }],
        hints,
        involved: Vec::new(),
    };
    let hint = |text: &str, link| Hint { text: text.into(), link };
    let hints = vec![hint("Open tasks", Some(HintLink::TaskManager)), hint("Let it finish", None)];
    let verdict = Diagnosis {
        at: Timestamp(1),
        window_secs: 60,
        headline: "A build is busy".into(),
        causes: vec![
            cause("Compiler", hints),
            cause("Low memory", Vec::new()),
            cause("Full disk", Vec::new()),
        ],
    };
    let source = dash.source(&stage);
    let answer = Ok(Found::Diagnosis(verdict));
    stage
        .cx
        .update(|cx| source.update(cx, |s, cx| s.answer(Topic::Diagnosis, answer, cx)));
    stage.cx.run_until_parked();
    let seen = ["See the evidence", "Open tasks", "Let it finish"].map(|name| dash.page.shows(name));
    assert_eq!(seen, [true; 3]);
    dash.page.click("Let it finish");
    assert!(dash.page.shows("Open tasks"), "a hint without a page is only words");
    let main = stage.main();
    for (button, page) in [("See the evidence", "page-why-slow"), ("Open tasks", "page-processes")] {
        main.click("alarms");
        assert!(!main.shows(page));
        dash.page.click(button);
        assert!(main.shows(page), "{button}");
    }
    assert!(!dash.page.shows("cause-Low memory"));
    let facts = ["Compiler at 91 %", "Confidence 80\u{a0}%", "Low memory at 91 %"].map(|fact| dash.page.shows(fact));
    assert_eq!(facts, [true, true, false], "the evidence of the likeliest one");
    dash.page.click("Show 2 other possible causes");
    assert!(dash.page.shows("cause-Low memory") && dash.page.shows("cause-Full disk"));
    dash.page.click("Hide 2 other possible causes");
    assert!(!dash.page.shows("cause-Low memory"));
}

#[gpui::test]
fn the_processor_leads_to_its_page_and_shows_each_core(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    let main = stage.main();
    for (button, page) in [("open-processes", "page-processes"), ("cpu-details", "page-cpu")] {
        main.click("alarms");
        assert!(!main.shows(page));
        dash.page.click(button);
        assert!(main.shows(page), "{button}");
    }
    let each = || dash.known(&stage, |known, _| known.chosen.each_core);
    stage.until("the cores are known", || dash.page.shows("cpu-each"));
    let cores = || {
        ["Cores", "Performance cores"]
            .iter()
            .any(|kind| dash.page.shows(&format!("cores-{kind}")))
    };
    assert!(!each() && !cores());
    dash.page.click("cpu-each");
    assert!(each() && cores());
    dash.page.click("cpu-overall");
    assert!(!each() && !cores());
}

/// Each field is that of its own value, and nothing is stored before the person says so.
#[gpui::test]
fn the_options_change_what_the_widget_shows(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    let before = at_the_agent(&stage);
    let widget = DashboardWidget::new(DashboardKind::Graph, Metric::CpuTotal);
    let (span, at) = (None, None);
    dash.edit(&stage, Edit::Add { widget, span, at });
    let new = || at_the_agent(&stage).into_iter().find(|id| !before.contains(id));
    stage.until("it is there", || new().is_some_and(|id| dash.has(&id)));
    let id = new().unwrap();
    let stored = || {
        let all = layout_at_the_agent(&stage).layout.placements;
        all.into_iter().find(|p| p.id.to_string() == id).unwrap().widget
    };
    let first = stored();
    let memory = options::metrics(&first).iter().position(|m| *m == Metric::Memory).unwrap();
    dash.page.click("board-edit");
    // A window that fits on the display, so that its dialog does too.
    dash.page.resize(1300.0, 700.0);
    dash.page.scroll("board-scroll", 0.0, -5000.0);
    let blocking = || stage.cx.read(|cx| dialogs::blocking(dash.page.window().window_id(), cx));
    let opens = || {
        // The first entry of the widget's menu that can do something else than move it.
        dash.page.click(&format!("board-menu-{id}")).press("up up enter");
        stage.cx.run_until_parked();
        Page::new("options", blocking().expect("the options are open"), &stage.cx)
    };
    let fills = |options: &Page| {
        let width = options.frame().size.width;
        for field in ["metric", "length", "warning", "critical"] {
            assert!(options.bounds(field).unwrap().right() < width, "{field}");
        }
        options.click("metric").click(&format!("entry-{memory}"));
        options.click("length").click("entry-900");
        options.click("warning").type_text("70");
        options.click("critical").type_text("90");
    };
    let options = opens();
    fills(&options);
    options.click("Cancel");
    stage.cx.run_until_parked();
    assert!(blocking().is_none());
    assert_eq!(stored(), first);
    let options = opens();
    fills(&options);
    options.press("enter");
    stage.until("it is stored, and the window goes", || blocking().is_none());
    let mut wanted = first.clone();
    wanted.metric = Metric::Memory;
    wanted.options.range_secs = 900;
    (wanted.thresholds.warning, wanted.thresholds.critical) = (Some(70.0), Some(90.0));
    assert_eq!(stored(), wanted);
}

/// How narrow a window with only the dashboard is when its widgets are the narrowest: the board has just enough for twelve columns.
const NARROWEST: f32 = 888.0;

/// Puts these widgets on the dashboard, each as small as it may be, and one below the other.
fn smallest(stage: &Stage, widgets: Vec<(&str, DashboardKind, Metric)>) {
    let kinds = layout_at_the_agent(stage).catalogue.kinds;
    let mut y = 0;
    let places = widgets.into_iter().map(|(name, kind, metric)| {
        let size = |all: &StepsInfo| match all {
            StepsInfo::Range { min, .. } => *min,
            StepsInfo::Only { values } => values[0],
        };
        let KindSize::Cells { widths, heights, .. } = &kinds.iter().find(|k| k.kind == kind).unwrap().size else {
            panic!("the dashboard has a grid")
        };
        let (w, h) = (size(widths), size(heights));
        let rect = serde_json::json!({"id": name, "x": 0, "y": y, "w": w, "h": h, "widget": DashboardWidget::new(kind, metric)});
        y += h;
        rect
    });
    let places: Vec<_> = places.collect();
    let (shared, count) = (stage.agent.shared(), places.len());
    let mut core = dyno_agent::agent::lock(&shared.core);
    let mut all = serde_json::to_value(&core.settings.dashboard).unwrap();
    all["placements"] = places.into();
    core.settings.dashboard = serde_json::from_value(all).unwrap();
    assert_eq!(
        core.settings.dashboard.read.layout.placements.len(),
        count,
        "the agent takes each as it is"
    );
}

/// The dashboard with its smallest widgets and values that need much room.
fn full_and_small(stage: &Stage) -> Shown {
    use DashboardKind as K;
    smallest(
        stage,
        vec![
            ("number", K::BigNumber, Metric::NetworkDown),
            ("graph", K::Graph, Metric::NetworkUp),
            ("bar", K::Bars, Metric::Memory),
            ("ring", K::Ring, Metric::Swap),
            ("top", K::TopProcesses, Metric::Memory),
            ("why", K::Diagnosis, Metric::CpuTotal),
            ("cpu", K::Cpu, Metric::CpuTotal),
        ],
    );
    let dash = shown_with(stage, "dash", "ring");
    shut(stage);
    let long = "A program with a name of many words that no tile has room for";
    let app = |name: &str, memory| dyno_core::grouping::AppGroup {
        id: name.into(),
        name: name.into(),
        exe: None,
        pids: vec![1],
        started: None,
        cpu: Measured::Value(7.0),
        memory,
        disk_bps: Measured::Value(0.0),
        partial: false,
    };
    let refused = Measured::Unavailable {
        reason: UnavailableReason::NotPermitted,
    };
    let mut update = live(5.0);
    let measured = |bytes| Measured::Value(bytes);
    update.top_memory = vec![
        app("Mail", measured(654 << 20)),
        app(long, measured(987 << 20)),
        app("Guard", refused),
    ];
    update.top_cpu = vec![app(long, measured(1 << 20))];
    update.system.network = Reading::Available(vec![dyno_core::metrics::NetworkSample {
        name: "en0".into(),
        rx_bps: 988_700_000.0,
        tx_bps: 977_700_000.0,
    }]);
    tell(stage, Push::Live(Box::new(update)));
    dash.page.resize(NARROWEST, 6000.0);
    dash
}

/// Its box would only shrink if it were cut off, so what counts is that it goes on in the next line.
#[gpui::test]
fn why_a_value_was_not_read_goes_on_in_the_next_line(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = full_and_small(&stage);
    let one = dash.page.bounds("654\u{a0}MB").unwrap().size.height;
    let why = dash.page.bounds(crate::pages::words::why(UnavailableReason::NotPermitted)).unwrap();
    assert!(why.size.height >= one * 2.0, "{why:?}, a line is {one:?}");
}

/// A value that a widget cuts off is read as another one.
#[gpui::test]
fn the_smallest_widgets_show_each_value_whole(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = full_and_small(&stage);
    let why = crate::pages::words::why(UnavailableReason::NotPermitted);
    let values = [
        ("number", "Network down, its number"),
        ("number", "Network down, its unit"),
        ("graph", "Network up, its number"),
        ("graph", "Network up, its unit"),
        ("bar", "Memory: 50 %"),
        ("ring", "Swap: 0 %"),
        ("top", "654\u{a0}MB"),
        ("top", "987\u{a0}MB"),
        ("top", why),
        ("why", "figure-CPU"),
        ("why", "figure-Disk, read and write"),
        ("why", "figure-Busiest app"),
    ];
    // Twelve, six and one column, and usual tiles. So high that each widget is in view: a widget's size doesn't depend on it.
    let mut faults = Vec::new();
    for (width, arranges) in [
        (NARROWEST, false),
        (700.0, false),
        (500.0, false),
        (1300.0, false),
        (NARROWEST, true),
    ] {
        dash.page.resize(width, 6000.0);
        if arranges {
            dash.page.click("board-edit");
            assert!(dash.page.shows("board-done"));
        }
        let places = |name: &str| dash.page.bounds(name).unwrap_or_else(|| panic!("{name} at {width}"));
        for (widget, value) in values {
            let (all, value_at) = (places(&format!("board-inside-{widget}")), places(value));
            let is_inside = value_at.left() >= all.left() && value_at.right() <= all.right() + gpui::px(0.6);
            if !is_inside {
                faults.push(format!("{value} at {width}, arranging {arranges}: {value_at:?} in {all:?}"));
            }
        }
        // The round one is whole at any height, and a long name goes on in the next line.
        let (all, ring) = (places("board-inside-ring"), places("ring-place"));
        if ring.bottom() > all.bottom() + gpui::px(0.6) {
            faults.push(format!("the ring at {width}, arranging {arranges}: {ring:?} in {all:?}"));
        }
        let (one, more) = (places("figure-CPU"), places("figure-Busiest app"));
        if more.size.height < one.size.height * 2.0 {
            faults.push(format!("the busiest app at {width}, arranging {arranges}: {more:?}"));
        }
    }
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
}

/// The widget as Dyno puts it on a new dashboard: its free space can be read, and nothing of it is cut off.
#[gpui::test]
fn the_free_space_of_a_drive_is_in_its_widget(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown_with(&stage, "dash", "disk-trend");
    dash.gets_two_drives(&stage);
    let mut faults = Vec::new();
    for width in [NARROWEST, 700.0, 500.0, 1300.0] {
        dash.page.resize(width, 6000.0);
        let places = |name: &str| dash.page.bounds(name).unwrap_or_else(|| panic!("{name} at {width}"));
        let all = places("board-inside-disk-trend");
        for part in ["drive-free", "drive-chart"] {
            let at = places(part);
            if at.bottom() > all.bottom() + gpui::px(0.6) || at.right() > all.right() + gpui::px(0.6) {
                faults.push(format!("{part} at {width}: {at:?} in {all:?}"));
            }
        }
    }
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
}

/// The curve itself, not the box around it: a flat one is read as a value that never changes.
fn has_a_high_chart(cx: &mut TestAppContext, widget: &str, other: &str) {
    let stage = Stage::new(cx);
    let dash = shown_with(&stage, "dash", widget);
    dash.gets_two_drives(&stage);
    dash.removes(&stage, other);
    stage.until("one chart is left", || !dash.has(other));
    for width in [NARROWEST, 700.0, 500.0, 1300.0] {
        dash.page.resize(width, 6000.0);
        let plot = dash.page.bounds("chart-plot").unwrap();
        assert!(plot.size.height >= gpui::px(40.0), "{widget} at {width}: {plot:?}");
    }
}

#[gpui::test]
fn the_curve_of_the_free_space_has_its_height(cx: &mut TestAppContext) {
    has_a_high_chart(cx, "disk-trend", "history");
}

#[gpui::test]
fn the_curves_of_the_history_have_their_height(cx: &mut TestAppContext) {
    has_a_high_chart(cx, "history", "disk-trend");
}

/// What is unusual stands above the widgets, and in one column each value goes below its sentence.
#[gpui::test]
fn is_this_normal_has_room_in_every_window(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    shut(&stage);
    stage.until("no answer of the agent is on its way", || {
        dash.known(&stage, |known, _| !known.is_asking(Topic::Usual))
    });
    let item = |n: usize| BaselineItem {
        id: n.to_string(),
        subject: format!("A program with a long name, number {n}"),
        metric: BaselineMetric::Cpu,
        label: "Processor time".into(),
        current: "78.4 %".into(),
        judgement: Judgement {
            state: State::Higher(Strength::Strong),
            confidence: Confidence::High,
            phrase: "Much higher than usual at this time".into(),
            explanation: "Because.".into(),
            usual: "12 % to 19 % on a Thursday afternoon".into(),
        },
    };
    let overview = BaselineOverview {
        at: Timestamp(1),
        learning: Learning::Ready { days: 14 },
        items: (1..=4).map(item).collect(),
    };
    let (source, found) = (dash.source(&stage), Found::Usual(Box::new(overview)));
    stage.cx.update(|cx| source.update(cx, |s, cx| s.happens(&[Topic::Usual], cx)));
    stage
        .cx
        .update(|cx| source.update(cx, |s, cx| s.answer(Topic::Usual, Ok(found), cx)));
    stage.cx.run_until_parked();
    std::thread::sleep(std::time::Duration::from_secs(2));
    stage.cx.run_until_parked();
    for (width, height) in [(1300.0, 2600.0), (900.0, 600.0), (500.0, 1200.0)] {
        dash.page.resize(width, height);
        let places = |name: &str| dash.page.bounds(name).unwrap_or_else(|| panic!("{name} at {width}"));
        let all = places("is-usual");
        for n in 0..4 {
            let (one, value) = (places(&format!("unusual-{n}")), places(&format!("unusual-more-{n}")));
            assert!(
                one.left() >= all.left() && one.right() <= all.right(),
                "{n} at {width}: {one:?} in {all:?}"
            );
            assert!(
                value.left() >= one.left() && value.right() <= one.right(),
                "{n} at {width}: {value:?} in {one:?}"
            );
        }
        // The widgets keep a place that a person can scroll in.
        let board = places("board-scroll");
        assert!(
            board.size.height >= gpui::px(200.0) && board.bottom() <= gpui::px(height),
            "at {width}: {board:?}"
        );
    }
}

/// An event has two lines whatever it says, so the whole of it stands beside the pointer.
// clock: data — the windows' clock stands still until the test moves it
#[gpui::test]
fn an_event_that_is_cut_off_is_whole_beside_the_pointer(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    shut(&stage);
    stage.until("no answer of the agent is on its way", || {
        dash.known(&stage, |known, _| {
            !known.is_asking(Topic::Alerts) && !known.is_asking(Topic::Activities)
        })
    });
    let mut alert = crate::testrig::alert("1");
    (alert.title, alert.detail) = ("The disk is nearly full".into(), "Only 11 GB of 1,000 GB are free. ".repeat(6));
    let source = dash.source(&stage);
    stage
        .cx
        .update(|cx| source.update(cx, |s, cx| s.happens(&[Topic::Alerts, Topic::Activities], cx)));
    for (topic, found) in [
        (Topic::Alerts, Found::Alerts(vec![alert])),
        (Topic::Activities, Found::Activities(Vec::new())),
    ] {
        stage.cx.update(|cx| source.update(cx, |s, cx| s.answer(topic, Ok(found), cx)));
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    stage.cx.run_until_parked();
    stage.cx.run_until_parked();
    dash.page.point_at("The disk is nearly full", 0.0, 0.0);
    stage.later(std::time::Duration::from_secs(1));
    stage.cx.run_until_parked();
    let tip = dash.page.bounds("tip").expect("the whole event");
    let line = dash.page.bounds("The disk is nearly full").unwrap().size.height;
    assert!(tip.size.height > line * 2.0, "{tip:?}");
    assert!(tip.left() >= gpui::px(0.0) && tip.right() <= gpui::px(1300.0), "{tip:?}");
}

/// A page has one main button. While the widgets are arranged it is "Done", and what stands in them is fainter, because it can't be used.
#[gpui::test]
fn while_arranging_only_done_looks_like_the_main_button(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let dash = shown(&stage, "dash");
    stage.until("the choices are there", || dash.page.shows("cpu-overall"));
    // The places filled like a main button, and how strong the edge of a choice in a widget is.
    let look = || {
        let choice = dash.page.bounds("cpu-overall").unwrap();
        let window = dash.page.window();
        stage.cx.clone().update_window(window, |_, w, cx| {
            let (fill, scale) = (Theme::get(cx).accent.fill, w.scale_factor());
            let quads: Vec<_> = w.painted_quads();
            let place = |q: &gpui::Quad| q.bounds.map(|n| gpui::px(n.0 / scale));
            let is_main = |q: &&gpui::Quad| q.background.as_solid() == Some(fill) && place(q).size.height > gpui::px(20.0);
            let mut main: Vec<_> = quads.iter().filter(is_main).map(place).collect();
            // A button is painted in pieces that have one place.
            main.dedup();
            let edge = quads
                .iter()
                .filter(|q| choice.contains(&place(q).center()) && place(q).size.width > gpui::px(20.0));
            (main, edge.map(|q| q.border_color.a).fold(0.0, f32::max))
        })
    };
    let before = look().unwrap();
    assert_eq!(before, (Vec::new(), 1.0));
    dash.page.click("board-edit");
    let done = dash.page.bounds("board-done").unwrap();
    let (main, edge) = look().unwrap();
    assert_eq!(main.len(), 1, "{main:?}");
    assert!(done.contains(&main[0].center()), "{main:?} {done:?}");
    assert!(edge < 0.9, "{edge}");
    dash.page.click("board-done");
    assert_eq!(look().unwrap(), before);
}
