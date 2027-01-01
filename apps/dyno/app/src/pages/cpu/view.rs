use super::model::{height, past, says, summary, Past};
use crate::data::{self, Asked, Came, Counts, From, How, Live, Question, Shows};
use crate::pages;
use crate::pages::cores::kinds;
use crate::pages::parts::{card, column, heading, row, said, text, title};
use crate::pages::words::{self, Short};
use dyno_core::grouping::AppGroup;
use dyno_core::history::{CoreStat, HistoryRange};
use dyno_core::metrics::{CoreKind, CpuSample};
use dyno_core::protocol::{History, LiveDetail, Reply, Request};
use gpui::button::{Button, IconButton, Kind};
use gpui::chart::{Axis, Chart, Data, Line, Measure, Reading as Point, Scale};
use gpui::component::IconName;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, relative, AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
};
use paddock_desktop::state::Instead;
use std::time::Duration;

const RANGES: [(HistoryRange, &str, &str); 4] = [
    (HistoryRange::Hour, "range-hour", "Hour"),
    (HistoryRange::Day, "range-day", "Day"),
    (HistoryRange::Week, "range-week", "Week"),
    (HistoryRange::Month, "range-month", "Month"),
];
/// The agent adds a minute to the past at a time.
const AGAIN: Duration = Duration::from_secs(60);
/// How many of the hottest apps are listed.
const HOT: usize = 8;

/// How was the load of each core in this range?
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Loads(pub HistoryRange);

impl Question for Loads {
    type Answer = History;
    const COUNTS: Counts = Counts::For(AGAIN.saturating_mul(3));

    fn how(&self) -> How<History> {
        let request = Request::History { range: self.0, end: None };
        How::Ask(request, |reply| match reply {
            Reply::History(h) => Some(*h),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        let name = RANGES.iter().find(|r| r.0 == self.0).map_or("", |r| r.2);
        format!("the last {}", name.to_lowercase())
    }

    fn from(_: &History) -> From {
        From::Asked
    }
}

#[derive(Debug, Clone)]
struct Now {
    cpu: CpuSample,
    hot: Vec<AppGroup>,
}

/// The processor.
pub struct Processor {
    now: Live<Now>,
    /// The range that was chosen last stays for as long as the program runs.
    past: Entity<Asked<Loads>>,
    /// The past is drawn with these kinds of cores.
    drawn_with: Vec<CoreKind>,
    axis: Entity<Axis>,
    chart: Entity<Chart>,
    _again: Task<()>,
    _hears: [Subscription; 2],
}

impl Processor {
    /// It watches the processor as long as it is there.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let past = Asked::<Loads>::kept(cx);
        past.update(cx, |past, cx| {
            past.first(Loads(HistoryRange::Day), cx);
            past.again_quietly(cx);
        });
        let axis = cx.new(|_| Axis::new(0, 1));
        let chart = cx.new(|cx| {
            Chart::new("Load of each core", axis.clone(), cx)
                .heat()
                .scale(Scale::Zero(Some(100.0)))
                .measure(Measure::percent())
        });
        let again = cx.spawn(async move |page, cx| loop {
            cx.background_executor().timer(AGAIN).await;
            // It fails when the page is gone.
            let there = page.update(cx, |page: &mut Self, cx| page.past.update(cx, Asked::again_quietly));
            if there.is_err() {
                return;
            }
        });
        let mut page = Self {
            now: Live::new(
                LiveDetail::Summary,
                cx,
                |page: &mut Self| &mut page.now,
                |update| {
                    Some(Now {
                        cpu: update.system.cpu.clone(),
                        hot: update.top_cpu.iter().take(HOT).cloned().collect(),
                    })
                },
                |_, _| {},
            ),
            drawn_with: Vec::new(),
            axis,
            chart,
            _again: again,
            _hears: [
                cx.observe(&past, |_, _, cx| cx.notify()),
                cx.subscribe(&past, |page: &mut Self, _, _: &Came, cx| page.show(cx)),
            ],
            past,
        };
        page.show(cx);
        page
    }

    fn pick(&mut self, range: HistoryRange, cx: &mut Context<Self>) {
        if self.past.read(cx).chosen() != Some(&Loads(range)) {
            self.past.update(cx, |past, cx| past.ask(Loads(range), cx));
        }
    }

    fn known_kinds(&self, cx: &App) -> Vec<CoreKind> {
        // Which kind a core is of doesn't get old.
        let now = data::all(&self.now).shows(&data::standing(cx)).however_old();
        now.map_or_else(Vec::new, |now| now.cpu.core_kinds.clone())
    }

    /// Hands the past to the picture.
    fn show(&mut self, cx: &mut Context<Self>) {
        self.drawn_with = self.known_kinds(cx);
        // The picture stands only where `draw` says from when it is.
        let kept = self.past.read(cx);
        let Some(history) = data::all(kept).shows(&data::standing(cx)).however_old() else {
            return;
        };
        let apart = history.resolution_ms.max(1);
        let lines = past(history, &self.drawn_with).into_iter().map(|core| line(core, apart)).collect();
        let whole = (history.from.millis(), history.to.millis());
        self.axis.update(cx, |axis, cx| {
            axis.set_whole(whole.0, whole.1);
            cx.notify();
        });
        self.chart.update(cx, |chart, cx| chart.set(Data::Lines(lines), cx));
    }

    fn past(&self, cx: &Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let past = self.past.read(cx);
        let draw = |history: &History| {
            let cores = history.core_points.iter().map(|b| b.cores.len()).max().unwrap_or(0);
            if cores == 0 {
                let more = "The agent records the load of each core, and the picture fills as time passes.";
                return div()
                    .h(px(height(0)))
                    .child(Instead::nothing("past-nothing", "No per-core history yet", more))
                    .into_any_element();
            }
            let scale = "The stronger the colour, the busier the core. Point at a place to read its numbers.";
            column(t.space.s1)
                .child(said(t.text.label, scale).text_color(t.colors.text_muted))
                .child(div().w_full().h(px(height(cores))).child(self.chart.clone()))
                .into_any_element()
        };
        let ranges = RANGES.map(|(range, id, label)| {
            Button::new(id, Kind::Ordinary, label)
                .chosen(past.chosen() == Some(&Loads(range)))
                .on_click(cx.listener(move |page, _, _, cx| page.pick(range, cx)))
        });
        let is_there = is_there(&data::all(past).shows(&data::standing(cx)));
        let body = div().w_full().child(data::all(past).draw("past", draw, cx));
        let body = if is_there { body } else { body.h(px(height(0))) };
        card(cx)
            .child(
                row(t.space.s2)
                    .flex_wrap()
                    .child(title("Load per core over time", cx).flex_1())
                    .child(row(t.space.s1).children(ranges)),
            )
            .child(body)
            .into_any_element()
    }
}

/// Whether a value is in sight, old or new.
fn is_there<V>(shows: &Shows<V>) -> bool {
    !matches!(shows, Shows::Unasked | Shows::Waiting | Shows::Unknown(_))
}

fn line(core: Past, apart: i64) -> Line {
    let stats: Vec<(i64, CoreStat)> = core
        .readings
        .iter()
        .filter_map(|(at, stat)| Some((at.millis(), (*stat)?)))
        .collect();
    let points = core
        .readings
        .iter()
        .map(|(at, stat)| Point::new(at.millis(), stat.map(|s| s.avg.into())))
        .collect();
    Line::new(core.label, points)
        // One reading may come late; two that are missing are a gap.
        .gap_after(apart.saturating_mul(2))
        .says(move |point, region| {
            let found = stats.binary_search_by_key(&point.at, |s| s.0);
            found.map_or_else(|_| "not known".into(), |n| says(&stats[n].1, region).into())
        })
}

const NOT_GIVEN: &str = "The system did not give it for this core.";

fn cores(cpu: &CpuSample, cx: &App) -> impl IntoElement + use<> {
    let t = *Theme::get(cx);
    let region = Region::get(cx);
    let (muted, bar) = (t.colors.text_muted, t.accent.text);
    let groups = kinds(&cpu.core_kinds, cpu.per_core.len()).into_iter().map(|kind| {
        let lines = kind.cores.into_iter().map(|core| {
            let load = cpu.per_core.get(core.at).copied();
            let percent = Short::or(load.map(|load| words::percent(load.into(), region)), NOT_GIVEN);
            // Without any the system gives none, and the column stays empty.
            let speed = (!cpu.core_frequency_mhz.is_empty()).then(|| {
                let speed = cpu.core_frequency_mhz.get(core.at).copied().filter(|mhz| *mhz > 0);
                Short::or(speed.map(|mhz| words::frequency(mhz, region)), NOT_GIVEN)
            });
            let named = SharedString::from(format!("{}: {}", core.label, percent.text()));
            let full = div()
                .h_full()
                .w(relative((load.unwrap_or_default() / 100.0).clamp(0.0, 1.0)))
                .rounded(t.radius.pill)
                .bg(bar);
            row(t.space.s2)
                .debug_selector(move || named.to_string())
                .w(px(270.0))
                .child(div().w(px(28.0)).flex_none().text_color(muted).child(core.label))
                .child(div().flex_1().h(px(6.0)).rounded(t.radius.pill).bg(t.colors.hairline).child(full))
                .child(
                    div()
                        .w(px(44.0))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .child(percent.draw(format!("load-{}", core.at), cx)),
                )
                .child(
                    div()
                        .w(px(70.0))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .text_color(muted)
                        .children(speed.map(|s| s.draw(format!("speed-{}", core.at), cx))),
                )
        });
        column(t.space.s2)
            .child(said(t.text.label, kind.title).text_color(muted).font_weight(FontWeight::MEDIUM))
            .child(
                text(t.text.label)
                    .flex()
                    .flex_wrap()
                    .gap_x(t.space.s6)
                    .gap_y(t.space.s1)
                    .children(lines),
            )
    });
    column(t.space.s4).children(groups)
}

fn hottest(apps: &[AppGroup], cx: &App) -> impl IntoElement + use<> {
    let t = *Theme::get(cx);
    let region = Region::get(cx);
    let lines = apps.iter().enumerate().map(|(n, app)| {
        let used = Short::measured(&app.cpu, |v| words::percent((*v).into(), region));
        let name = SharedString::from(app.name.clone());
        let named = name.clone();
        row(t.space.s3)
            .child(
                div()
                    .id(("hot", n))
                    .debug_selector(move || format!("hot-{named}"))
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .tooltip(tip(name.clone()))
                    .child(name),
            )
            .child(div().flex_none().child(used.draw(format!("used-{n}"), cx)))
    });
    let none = apps
        .is_empty()
        .then(|| said(t.text.body, "The agent names no app yet.").text_color(t.colors.text_muted));
    column(t.space.s2).children(lines).children(none)
}

impl Render for Processor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The kinds of the cores may be known only after the past came.
        if self.known_kinds(cx) != self.drawn_with {
            self.show(cx);
        }
        let cx = &*cx;
        let t = *Theme::get(cx);
        let shows = data::all(&self.now).shows(&data::standing(cx));
        let is_there = is_there(&shows);
        // Old numbers stand only where their time and the reason are.
        let line = match shows {
            Shows::Now(now) => summary(&now.cpu, Region::get(cx)),
            Shows::Unasked | Shows::Waiting => "Reading the processor...".into(),
            _ => String::new(),
        };
        let now = |now: &Now| {
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(t.density.card_gap)
                .child(
                    card(cx)
                        .flex_grow(1.0)
                        .w(px(560.0))
                        .child(title("Cores", cx))
                        .child(cores(&now.cpu, cx)),
                )
                .child(
                    card(cx)
                        .flex_grow(1.0)
                        .w(px(280.0))
                        .child(title("Hottest apps", cx))
                        .child(hottest(&now.hot, cx)),
                )
        };
        let now = div().flex_none().w_full().child(self.now.draw("cpu-now", now, cx));
        let now = if is_there { now } else { now.h(px(240.0)) };
        let back = IconButton::new("cpu-back", IconName::ChevronLeft, "Back to the dashboard");
        div().id("cpu-page").size_full().overflow_y_scroll().child(
            column(t.space.s4)
                .p(t.space.s6)
                .child(
                    row(t.space.s2)
                        .flex_none()
                        .child(back.on_click(|_, _, cx| pages::go("dashboard", cx)))
                        .child(heading("Processor", line, cx)),
                )
                .child(now)
                .child(div().flex_none().child(self.past(cx))),
        )
    }
}
