//! Draws what the widgets show.

use super::charts::{Of, Past};
use super::facts::{measures, Known, Topic};
use super::model::{self, Act, App as Row, Entry, Heat, Number, Processor, Score, Shown, Tone, Verdict, PARTS, RANGES};
use super::source::{again, Source};
use crate::data;
use crate::pages::cores::{Core, Cores};
use crate::pages::parts::{self, column, row, text};
use crate::pages::source::source as whence;
use crate::pages::{self, causes};
use dyno_core::protocol::History;
use dyno_core::widgets::{DashboardCatalogue, DashboardKind, DashboardWidget, Metric};
use gpui::button::{Button, IconButton, Kind};
use gpui::chart::{Bar, Bars, Ring, Scale, Sparkline};
use gpui::component::scroll::ScrollableElement;
use gpui::component::{Icon, IconName};
use gpui::number::Region;
use gpui::prelude::FluentBuilder;
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, relative, uniform_list, AnyElement, App, AppContext, Context, Div, Entity, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, UniformListScrollHandle, Window,
};
use jiff::tz::TimeZone;
use paddock_desktop::board::{more_below, moves_first, Board, Tiles};
use paddock_desktop::layout;
use paddock_widgets::{PlacementId, WidgetState};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// More charts than widgets fit on a dashboard: those of removed widgets go then.
const CHARTS: usize = 64;
/// The height of an event: two lines and their distance.
const EVENT: f32 = 48.0;
/// Where the choice between the whole processor and each core is kept.
pub(super) const CPU_VIEW: &str = "dashboard-cpu";

/// What the board needs of the dashboard.
pub(super) struct DynoTiles {
    pub source: Entity<Source>,
    zone: TimeZone,
    /// A chart keeps its zoom while its widget is out of view.
    charts: Charts,
}

/// The charts by the widgets that they are in.
pub(super) type Charts = Rc<RefCell<HashMap<PlacementId, Entity<Past>>>>;

impl DynoTiles {
    pub fn new(source: Entity<Source>, zone: TimeZone, charts: Charts) -> Self {
        Self { source, zone, charts }
    }

    pub fn chart(&self, id: &PlacementId, of: Of, cx: &mut App) -> Entity<Past> {
        let known = self.charts.borrow().get(id).cloned();
        known.unwrap_or_else(|| {
            let chart = cx.new(|cx| Past::new(of, &self.zone, &self.source, cx));
            let mut charts = self.charts.borrow_mut();
            if charts.len() >= CHARTS {
                charts.clear();
            }
            charts.insert(id.clone(), chart.clone());
            chart
        })
    }
}

impl Tiles for DynoTiles {
    type Catalogue = DashboardCatalogue;
    type Value = Shown;
    type Action = Act;

    fn icon(&self, kind: DashboardKind) -> IconName {
        match kind {
            DashboardKind::Graph | DashboardKind::History => IconName::GalleryVerticalEnd,
            DashboardKind::BigNumber => IconName::CaseSensitive,
            DashboardKind::Bars | DashboardKind::Consumers => IconName::SortDescending,
            DashboardKind::Ring => IconName::ChartPie,
            DashboardKind::Heatmap | DashboardKind::Cpu => IconName::Cpu,
            DashboardKind::TopProcesses => IconName::SquareTerminal,
            DashboardKind::Issues => IconName::TriangleAlert,
            DashboardKind::Health => IconName::Heart,
            DashboardKind::Diagnosis => IconName::Search,
            DashboardKind::Events => IconName::Bell,
            DashboardKind::DiskTrend => IconName::HardDrive,
        }
    }

    fn title(&self, widget: &DashboardWidget, usual: &str) -> SharedString {
        model::title(widget, usual).into()
    }

    fn state(&self, _: &PlacementId, widget: &DashboardWidget, cx: &App) -> Option<WidgetState<Shown, Act>> {
        model::state(
            widget,
            &self.source.read(cx).known,
            &data::standing(cx),
            &self.zone,
            Region::get(cx),
        )
    }

    fn draw(&self, id: &PlacementId, _: &DashboardWidget, value: &Shown, window: &mut Window, cx: &mut App) -> AnyElement {
        self.drawn(id, value, window, cx)
    }

    fn act(&mut self, Act::Ask(topics): Act, _: &mut Window, cx: &mut Context<Board<Self>>) {
        again(&self.source, topics, cx);
    }

    fn fresh(&self, kind: DashboardKind) -> DashboardWidget {
        // The first metric that the kind takes. Each takes one of them.
        let metric = Metric::CHOICES.into_iter().find(|m| kind.accepts(m)).unwrap_or(Metric::CpuTotal);
        DashboardWidget::new(kind, metric)
    }

    fn has_options(&self, kind: DashboardKind) -> bool {
        measures(kind) || kind == DashboardKind::TopProcesses
    }
}

/// The widget that is drawn.
struct Place<'a> {
    id: String,
    source: &'a Entity<Source>,
    /// The person arranges the widgets: its buttons do nothing.
    off: bool,
}

fn muted(words: impl Into<SharedString>, cx: &App) -> Div {
    let t = Theme::get(cx);
    parts::said(t.text.label, words).text_color(t.colors.text_muted)
}

impl From<Tone> for parts::Tone {
    fn from(tone: Tone) -> Self {
        match tone {
            Tone::Good => Self::Good,
            Tone::Quiet | Tone::Info => Self::Info,
            Tone::Warning => Self::Warning,
            Tone::Danger => Self::Danger,
        }
    }
}

pub(super) fn ink(tone: Tone, t: &Theme) -> Hsla {
    match tone {
        Tone::Good => t.colors.success,
        Tone::Quiet => t.colors.neutral,
        Tone::Info => t.colors.info,
        Tone::Warning => t.colors.warning,
        Tone::Danger => t.colors.danger,
    }
}

fn wash(tone: Tone, t: &Theme) -> Hsla {
    match tone {
        Tone::Good => t.colors.success_tint,
        Tone::Quiet => t.colors.neutral_tint,
        Tone::Info => t.colors.info_tint,
        Tone::Warning => t.colors.warning_tint,
        Tone::Danger => t.colors.danger_tint,
    }
}

pub(super) fn sign(tone: Tone) -> IconName {
    match tone {
        Tone::Good => IconName::CircleCheck,
        Tone::Quiet | Tone::Info => IconName::Info,
        Tone::Warning => IconName::TriangleAlert,
        Tone::Danger => IconName::CircleX,
    }
}

/// A state: its word and its icon, and its colour only beside them.
fn status(tone: Tone, word: impl Into<SharedString>, cx: &App) -> Div {
    let t = Theme::get(cx);
    row(t.space.s1)
        .flex_none()
        .px(t.space.s2)
        .rounded(t.radius.pill)
        .bg(wash(tone, t))
        .text_color(ink(tone, t))
        .child(Icon::new(sign(tone)).size(px(12.0)))
        .child(text(t.text.label).font_weight(FontWeight::MEDIUM).child(word.into()))
}

/// The number in its ring, how it changed, its reasons, and what was not checked. `id` begins the names of its parts.
pub(crate) fn draw_score(id: &str, score: &Score, cx: &App) -> Div {
    let name = |part: &str| SharedString::from(format!("{id}-{part}"));
    let t = Theme::get(cx);
    let ring = Ring::new(name("ring"), score.said.clone(), Some(f64::from(score.score) / 100.0)).color(ink(score.tone, t));
    let middle = column(px(0.0))
        .items_center()
        .child(parts::said(t.text.display, score.score.to_string()).font_weight(FontWeight::SEMIBOLD))
        .child(muted("of 100", cx));
    let who = column(t.space.s1)
        .flex_1()
        .min_w(px(120.0))
        .child(div().flex().child(status(score.tone, score.grade, cx)))
        .children(score.trend.clone().map(|trend| muted(trend, cx)));
    let head = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(t.space.s4)
        .child(div().size(px(104.0)).flex_none().child(ring.child(middle)))
        .child(who);
    let heading = |words: &'static str| muted(words, cx).font_weight(FontWeight::MEDIUM);
    let reason = |(n, r): (usize, &super::model::Reason)| {
        let costs = r.costs.as_ref().map(|(short, long)| {
            muted(short.clone(), cx)
                .id(name(&format!("costs-{n}")))
                .flex_none()
                .tooltip(tip(long.clone()))
        });
        let title = div().flex().flex_wrap().gap(t.space.s2).child(status(r.tone, r.severity, cx));
        row(t.space.s3)
            .items_start()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(title.child(parts::said(t.text.body, r.title.clone()).max_w_full()))
                    .child(muted(r.detail.clone(), cx)),
            )
            .children(costs)
    };
    let calm = score.calm.map(|(tone, words)| {
        row(t.space.s2)
            .child(Icon::new(sign(tone)).size(px(16.0)).text_color(ink(tone, t)))
            .child(words)
    });
    let gap = |(what, why): &(String, String)| div().child(parts::said(t.text.body, what.clone())).child(muted(why.clone(), cx));
    let gaps = (!score.gaps.is_empty()).then(|| {
        column(t.space.s1)
            .child(heading("Not checked"))
            .children(score.gaps.iter().map(gap))
    });
    let reasons = column(t.space.s2)
        .child(heading("What holds it back"))
        .children(calm)
        .children(score.reasons.iter().enumerate().map(reason));
    column(t.space.s4)
        .child(head)
        .child(reasons)
        .children(gaps)
        .children(score.cover.clone().map(|cover| muted(cover, cx)))
}

/// A value with its name and unit, as it is said.
fn said(number: &Number) -> String {
    format!("{}: {} {}", number.name, number.text, number.unit).trim_end().to_owned()
}

/// The one number of a widget, with its unit smaller beside it.
fn hero(number: &Number, cx: &App) -> Div {
    let t = Theme::get(cx);
    let said = said(number);
    let part = |part: &str| format!("{}, its {part}", number.name);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(t.space.s2)
        .child(
            div()
                .debug_selector(move || said)
                .flex()
                // In a narrow widget the unit goes below its number.
                .flex_wrap()
                .min_w(px(0.0))
                .items_baseline()
                .gap_x(t.space.s1)
                .child(
                    text(t.text.display)
                        .debug_selector(|| part("number"))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(number.text.clone()),
                )
                .child(
                    text(t.text.body)
                        .debug_selector(|| part("unit"))
                        .text_color(t.colors.text_muted)
                        .child(number.unit.clone()),
                ),
        )
        .children(number.more.map(|more| muted(more, cx)))
        .children(number.tone.map(|(tone, word)| status(tone, word, cx)))
}

/// How much of a whole there is.
fn bar(part: f64, color: Hsla, height: gpui::Pixels, cx: &App) -> Div {
    let t = Theme::get(cx);
    let part = part.clamp(0.0, 1.0) as f32;
    div()
        .w_full()
        .h(height)
        .rounded(t.radius.pill)
        .bg(t.colors.pressed)
        .child(div().h_full().w(relative(part)).rounded(t.radius.pill).bg(color))
}

/// Something that has happened or was found: what, more about it, and when.
fn event(e: &Entry, short: bool, cx: &App) -> Div {
    let t = Theme::get(cx);
    let icon = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.0))
        .rounded(t.radius.control)
        .bg(wash(e.tone, t))
        .child(Icon::new(e.icon.clone()).size(px(16.0)).text_color(ink(e.tone, t)));
    let detail = muted(e.detail.clone(), cx);
    let words = div()
        .flex_1()
        .min_w(px(0.0))
        .child(div().debug_selector(|| e.title.clone()).truncate().child(e.title.clone()))
        .child(if short { detail.truncate() } else { detail })
        .children(e.kind.map(|kind| muted(format!("{kind}, since {}", e.ago), cx)));
    let when = e.kind.is_none().then(|| muted(e.ago.clone(), cx).flex_none());
    div()
        .flex()
        .gap(t.space.s3)
        .map(|d| if short { d.items_center() } else { d.items_start() })
        .child(icon)
        .child(words)
        .children(when)
}

/// The colour of a core: the stronger, the busier.
fn load_color(load: f64, t: &Theme) -> Hsla {
    let part = (load / 100.0).clamp(0.0, 1.0) as f32;
    t.accent.text.opacity(0.12 + 0.88 * part)
}

impl Place<'_> {
    fn name(&self, part: &str) -> SharedString {
        format!("{}-{part}", self.id).into()
    }

    fn button(&self, part: &str, kind: Kind, label: impl Into<SharedString>) -> Button {
        Button::new(self.name(part), kind, label).off(self.off)
    }

    /// A button that changes what the person chose on the page.
    fn chooses(&self, part: &str, label: impl Into<SharedString>, chosen: bool, change: impl Fn(&mut Known) + 'static) -> Button {
        let source = self.source.clone();
        self.button(part, Kind::Quiet, label)
            .chosen(chosen)
            .on_click(move |_, _, cx| source.update(cx, |source, cx| source.choose(&change, cx)))
    }

    fn leads(&self, part: &str, label: impl Into<SharedString>, page: &'static str) -> Button {
        self.button(part, Kind::Quiet, label).on_click(move |_, _, cx| pages::go(page, cx))
    }

    /// Why there is no newer value.
    fn why(&self, why: SharedString, topics: &'static [Topic], cx: &App) -> Div {
        let source = self.source.clone();
        let t = Theme::get(cx);
        let button = self
            .button("again", Kind::Quiet, "Try again")
            .on_click(move |_, _, cx| again(&source, topics, cx));
        row(t.space.s2)
            .flex_none()
            .flex_wrap()
            .debug_selector(|| "why-old".into())
            .child(muted(why, cx).flex_1().min_w(px(120.0)))
            .child(button)
    }

    fn graph(&self, number: &Number, line: &[Option<f64>], scale: Scale, name: String, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let line = if line.iter().any(Option::is_some) {
            let line = Sparkline::new(self.name("line"), name, line.to_vec(), PARTS).scale(scale).area();
            div().flex_1().min_h(px(32.0)).child(line)
        } else {
            muted("No past values are kept of this one.", cx)
        };
        column(t.space.s2)
            .size_full()
            .child(hero(number, cx))
            .child(line)
            .into_any_element()
    }

    fn ring(&self, number: &Number, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let mut ring = Ring::new(self.name("ring"), number.name.clone(), number.part);
        if let Some((tone, _)) = number.tone {
            ring = ring.color(ink(tone, t));
        }
        let said = said(number);
        let place = self.name("place");
        let middle = div()
            .debug_selector(move || said)
            .flex()
            .items_baseline()
            .gap(px(2.0))
            .child(text(t.text.title).font_weight(FontWeight::SEMIBOLD).child(number.text.clone()))
            .child(muted(number.unit.clone(), cx));
        div()
            .size_full()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(t.space.s3)
            // As high as the widget, so that the smallest one shows it whole.
            .child(
                div()
                    .debug_selector(move || place.to_string())
                    .w(px(108.0))
                    .h_full()
                    .max_h(px(108.0))
                    .child(ring.child(middle)),
            )
            .children(number.more.map(|more| muted(more, cx)))
            .children(number.tone.map(|(tone, word)| status(tone, word, cx)))
            .into_any_element()
    }

    fn cells(&self, heat: &Heat, height: gpui::Pixels, cx: &App) -> Div {
        let t = Theme::get(cx);
        let cell = |(n, (load, said)): (usize, &(f64, String))| {
            div()
                .id(self.name(&format!("core-{n}")))
                .flex_1()
                .min_w(px(4.0))
                .h_full()
                .rounded(px(2.0))
                .bg(load_color(*load, t))
                // One that does nothing has hardly a colour of its own.
                .border_1()
                .border_color(t.colors.border_control)
                .tooltip(tip(said.clone()))
        };
        div()
            .flex()
            .h(height)
            .gap(px(2.0))
            .children(heat.cores.iter().enumerate().map(cell))
    }

    fn heat(&self, heat: &Heat, height: gpui::Pixels, cx: &App) -> AnyElement {
        column(Theme::get(cx).space.s2)
            .child(self.cells(heat, height, cx))
            .child(muted(heat.line.clone(), cx))
            .into_any_element()
    }

    fn apps(&self, apps: &[Row], none: &'static str, cx: &App) -> AnyElement {
        if apps.is_empty() {
            return muted(none, cx).into_any_element();
        }
        let read = apps
            .iter()
            .filter_map(|a| {
                let bar = Bar::new(a.name.clone(), a.value?, a.says.clone());
                Some(match a.more.clone() {
                    Some(more) => bar.more(more),
                    None => bar,
                })
            })
            .collect();
        let t = Theme::get(cx);
        // A value that was not read says why.
        let missing = apps.iter().filter(|a| a.value.is_none()).map(|a| {
            row(t.space.s2)
                .flex_wrap()
                .child(div().w(px(130.0)).flex_none().child(a.name.clone()))
                .child(muted(a.says.clone(), cx).debug_selector(|| a.says.clone()).flex_1().min_w(px(80.0)))
        });
        column(t.space.s2)
            .child(Bars::new(self.name("bars"), read))
            .children(missing)
            .into_any_element()
    }

    fn cpu(&self, cpu: &Processor, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let view = |part, label, each: bool| {
            let source = self.source.clone();
            self.button(part, Kind::Quiet, label)
                .chosen(cpu.each == each)
                .on_click(move |_, _, cx| {
                    source.update(cx, |source, cx| source.choose(|known| known.chosen.each_core = each, cx));
                    let kept = serde_json::Map::from_iter([("each".to_owned(), each.into())]);
                    layout::remember(CPU_VIEW, kept, cx);
                })
        };
        let details = IconButton::new(self.name("details"), IconName::ArrowRight, "Open CPU")
            .off(self.off)
            .on_click(|_, _, cx| pages::go("cpu", cx));
        let head = row(t.space.s1)
            .flex_wrap()
            .child(hero(&cpu.load, cx).flex_1())
            .when(cpu.heat.is_some(), |d| {
                d.child(view("overall", "Overall", false)).child(view("each", "Per core", true))
            })
            .child(details);
        let body = if let Some(heat) = cpu.heat.as_ref().filter(|_| cpu.each) {
            column(t.space.s3).children(cpu.kinds.iter().map(|kind| each_core(kind, heat, cx)))
        } else {
            let line = Sparkline::new(self.name("line"), "CPU, the last 5 min", cpu.line.clone(), PARTS)
                .scale(Scale::Zero(Some(100.0)))
                .area();
            let fact = |name: &'static str, value: AnyElement| row(t.space.s2).child(muted(name, cx).w(px(80.0)).flex_none()).child(value);
            column(t.space.s3)
                .child(div().h(px(48.0)).child(line))
                .children(cpu.heat.as_ref().map(|heat| self.cells(heat, px(12.0), cx)))
                .child(
                    column(t.space.s1)
                        .child(fact("Frequency", cpu.speed.draw("cpu-speed", cx)))
                        .children(cpu.heat.as_ref().map(|heat| fact("Cores", heat.line.clone().into_any_element()))),
                )
        };
        column(t.space.s3).child(head).child(body).into_any_element()
    }

    fn diagnosis(&self, verdict: Option<&Verdict>, figures: &[(&'static str, String)], cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let source = self.source.clone();
        let asking = source.read(cx).known.is_asking(Topic::Diagnosis);
        // now: what the button does.
        let label = if verdict.is_some() { "Check again" } else { "Check now" };
        let check = self
            .button("check", Kind::Ordinary, label)
            .off(self.off || asking)
            .on_click(move |_, _, cx| again(&source, &[Topic::Diagnosis], cx));
        let evidence = verdict.map(|_| self.leads("evidence", "See the evidence", "why-slow"));
        let checked = verdict.map(|v| {
            let words = v.checked.clone();
            muted(words.clone(), cx).debug_selector(move || words.clone())
        });
        let body = match verdict {
            None => div().text_color(t.colors.text_muted).child(
                "Dyno looks at CPU, memory, disk, heat and background work together and names the likeliest cause, with the evidence. It changes nothing.",
            ),
            Some(verdict) => self.verdict(verdict, cx),
        };
        let figure = |(name, value): &(&'static str, String)| {
            div().flex_1().min_w(px(110.0)).child(muted(*name, cx)).child(
                div()
                    .debug_selector(|| format!("figure-{name}"))
                    .font_weight(FontWeight::MEDIUM)
                    .child(value.clone()),
            )
        };
        let figures = div()
            .flex()
            .flex_wrap()
            .gap(t.space.s3)
            .pt(t.space.s2)
            .border_t_1()
            .border_color(t.colors.hairline)
            .children(figures.iter().map(figure));
        column(t.space.s3)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(t.space.s2)
                    .child(check)
                    .children(evidence)
                    .children(checked),
            )
            .child(body)
            .child(figures)
            .into_any_element()
    }

    fn verdict(&self, verdict: &Verdict, cx: &App) -> Div {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let icon = |kind| Icon::new(causes::icon(kind)).flex_none().text_color(t.colors.text_muted);
        let cause = verdict.cause.as_ref().map(|c| {
            let evidence = c.evidence.iter().map(|e| format!("{} {}", e.label, e.value));
            let facts = evidence.chain([format!("Confidence {}", causes::sure(c, region))]);
            let words = column(t.space.s1)
                .flex_1()
                .min_w(px(0.0))
                .child(div().font_weight(FontWeight::MEDIUM).child(c.title.clone()))
                .child(c.explanation.clone())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(t.space.s4)
                        .children(facts.map(|fact| muted(fact.clone(), cx).debug_selector(|| fact))),
                );
            row(t.space.s3).items_start().child(icon(c.kind).size(px(20.0))).child(words)
        });
        let hints = verdict.cause.iter().flat_map(|c| &c.hints).enumerate();
        let hints = hints.map(|(n, hint)| match causes::leads_to(hint) {
            Some(page) => div().flex().child(self.leads(&format!("hint-{n}"), hint.text.clone(), page)),
            None => muted(hint.text.clone(), cx),
        });
        let all = verdict.all;
        let others = (!verdict.others.is_empty()).then(|| {
            let verb = if all { "Hide" } else { "Show" };
            let what = match verdict.others.len() {
                1 => "1 other possible cause".to_owned(),
                n => format!("{n} other possible causes"),
            };
            let button = self.chooses("others", format!("{verb} {what}"), false, move |known| {
                known.chosen.other_causes = !all;
            });
            div().flex().child(button)
        });
        let other = |c: &dyno_core::diagnosis::Cause| {
            row(t.space.s2)
                .debug_selector(|| format!("cause-{}", c.title))
                .child(icon(c.kind).size(px(16.0)))
                .child(div().flex_1().min_w(px(0.0)).child(c.title.clone()))
                .child(muted(causes::sure(c, region), cx))
        };
        column(t.space.s2)
            .child(text(t.text.body).font_weight(FontWeight::SEMIBOLD).child(verdict.headline.clone()))
            .children(cause)
            .children(hints)
            .children(others)
            .children(verdict.others.iter().filter(|_| all).map(other))
    }

    /// Up to some hundreds: only those in view are drawn.
    fn events(&self, all: &Rc<Vec<Entry>>, full: bool, window: &mut Window, cx: &mut App) -> AnyElement {
        let place = window.use_keyed_state(self.name("place"), cx, |_, _| UniformListScrollHandle::new());
        let place = place.read(cx).clone();
        let (count, entries) = (all.len(), all.clone());
        let list = uniform_list(self.name("list"), count, move |range, _, cx| {
            let one = |n: usize| {
                let e = &entries[n];
                let whole = [e.title.as_str(), e.detail.as_str()].join("\n");
                event(e, true, cx)
                    .id(n)
                    .h(px(EVENT))
                    .w_full()
                    .tooltip(tip(whole.trim_end().to_owned()))
            };
            range.map(one).collect::<Vec<_>>()
        });
        let t = *Theme::get(cx);
        let (gap, note) = (t.space.s1, full.then(|| muted(format!("The latest {count} events."), cx)));
        let moved = place.0.borrow().base_handle.clone();
        let list = moves_first(self.name("keys"), "Recent events", &moved, window, cx)
            .flex_1()
            .min_h(px(EVENT))
            .child(list.size_full().track_scroll(&place))
            .child(more_below("recent-events", &moved, t.colors.surface_1))
            .vertical_scrollbar(&place);
        column(gap).size_full().child(list).children(note).into_any_element()
    }

    /// What needs the history of the chosen range. Around it stand the buttons that also work without it.
    fn past<E: IntoElement>(&self, draw: impl FnOnce(&Rc<History>) -> E, cx: &App) -> AnyElement {
        let source = self.source.clone();
        let click = move |_: &_, _: &mut Window, cx: &mut App| again(&source, &[Topic::History], cx);
        data::all(self.source.read(cx).known.history()).draw_or("past", click, draw, cx)
    }

    fn history(&self, chart: Entity<Past>, cx: &App) -> AnyElement {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let known = &self.source.read(cx).known;
        let ranges = RANGES.map(|(each, short, _)| {
            self.chooses(&format!("range-{short}"), short, each == known.chosen.range, move |known| {
                known.chosen.range = each
            })
        });
        let source = self.source.clone();
        let renew = IconButton::new(self.name("renew"), IconName::RefreshCw, "Renew the history")
            .off(self.off || known.is_asking(Topic::History))
            .on_click(move |_, _, cx| again(&source, &[Topic::History], cx));
        let body = |history: &Rc<History>| {
            column(t.space.s2)
                .size_full()
                .child(div().flex_1().min_h(px(160.0)).child(chart))
                .child(muted(model::happened(history, region), cx))
        };
        column(t.space.s2)
            .size_full()
            .child(row(t.space.s1).flex_wrap().children(ranges).child(renew))
            .child(div().flex_1().min_h(px(0.0)).child(self.past(body, cx)))
            .into_any_element()
    }

    /// `now`: the apps of now, else those of the chosen range.
    fn consumers(&self, now: Option<&[Row]>, range: &'static str, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let choice = row(t.space.s1)
            // now: the name of a choice. The widget around it says when it is old.
            .child(self.chooses("now", "Now", now.is_some(), |known| known.chosen.busiest_now = true))
            .child(self.chooses("then", range, now.is_none(), |known| known.chosen.busiest_now = false));
        let apps = match now {
            Some(apps) => self.apps(apps, "Waiting for the first reading of the apps.", cx),
            None => self.past(|h| self.apps(&model::consumers(h, Region::get(cx)), "Nothing to rank yet.", cx), cx),
        };
        column(t.space.s3)
            .size_full()
            .child(choice)
            .child(div().flex_1().min_h(px(0.0)).child(apps))
            .into_any_element()
    }

    fn trend(&self, chart: Entity<Past>, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let known = &self.source.read(cx).known;
        let chosen = known
            .chosen
            .drive
            .as_ref()
            .filter(|name| known.drives.contains(name))
            .or(known.drives.first());
        let several = known.drives.len() > 1;
        let drives = known.drives.iter().enumerate().filter(|_| several).map(|(n, name)| {
            let drive = name.clone();
            self.chooses(&format!("drive-{n}"), name.clone(), Some(name) == chosen, move |known| {
                known.chosen.drive = Some(drive.clone())
            })
        });
        let body = |history: &Rc<History>| {
            let Some(trend) = model::chosen_drive(history, known.chosen.drive.as_deref()) else {
                let more = "Free space is recorded once the agent has run for a while.";
                return column(t.space.s1).child("No drives measured").child(muted(more, cx));
            };
            let drive = model::drive(trend, Region::get(cx));
            column(t.space.s2)
                .size_full()
                .child(
                    row(t.space.s2)
                        .flex_wrap()
                        .child(status(drive.tone, drive.forecast, cx))
                        .child(muted(drive.free, cx).debug_selector(|| "drive-free".into())),
                )
                .child(div().flex_1().min_h(px(110.0)).debug_selector(|| "drive-chart".into()).child(chart))
        };
        column(t.space.s2)
            .size_full()
            .children(several.then(|| row(t.space.s1).flex_wrap().children(drives)))
            .child(div().flex_1().min_h(px(0.0)).child(self.past(body, cx)))
            .into_any_element()
    }
}

/// The cores of one kind, each with its load.
fn each_core(kind: &Cores, heat: &Heat, cx: &App) -> Div {
    let t = Theme::get(cx);
    let core = |core: &Core| {
        let (load, said) = heat.cores.get(core.at).cloned().unwrap_or_default();
        let value = said.split_once(": ").map_or(String::new(), |(_, value)| value.to_owned());
        row(t.space.s2)
            .min_w(px(150.0))
            .flex_1()
            .child(muted(core.label.clone(), cx).w(px(24.0)).flex_none())
            .child(div().flex_1().child(bar(load / 100.0, t.accent.text, px(4.0), cx)))
            .child(text(t.text.label).w(px(44.0)).flex_none().text_right().child(value))
    };
    let cores = div()
        .flex()
        .flex_wrap()
        .gap_x(t.space.s4)
        .gap_y(t.space.s1)
        .children(kind.cores.iter().map(core));
    let title = kind.title;
    column(t.space.s1)
        .debug_selector(move || format!("cores-{title}"))
        .child(muted(title, cx).font_weight(FontWeight::MEDIUM))
        .child(cores)
}

impl DynoTiles {
    /// A value that came another way, or is old, holds the value itself.
    fn drawn(&self, id: &PlacementId, value: &Shown, window: &mut Window, cx: &mut App) -> AnyElement {
        let arranging = self.source.read(cx).known.arranging;
        let at = Place {
            id: id.to_string(),
            source: &self.source,
            off: arranging,
        };
        match value {
            Shown::Number(number) => hero(number, cx).into_any_element(),
            Shown::Graph(number, line, scale, millis) => {
                let over = crate::pages::words::duration((*millis / 1000) as u64);
                at.graph(number, line, *scale, format!("{}, the last {over}", number.name), cx)
            }
            Shown::Bars(number) => {
                let t = Theme::get(cx);
                let color = number.tone.map_or(t.accent.text, |(tone, _)| ink(tone, t));
                let level = number.part.map(|part| bar(part, color, px(6.0), cx));
                column(t.space.s3).child(hero(number, cx)).children(level).into_any_element()
            }
            Shown::Ring(number) => at.ring(number, cx),
            Shown::Heat(heat) => at.heat(heat, px(28.0), cx),
            Shown::Apps(apps) => at.apps(apps, "Waiting for the first reading of the apps.", cx),
            Shown::Anomalies(found) => {
                let gap = Theme::get(cx).space.s3;
                column(gap).children(found.iter().map(|e| event(e, false, cx))).into_any_element()
            }
            Shown::Health(score) => draw_score(&at.id, score, cx).into_any_element(),
            Shown::Cpu(cpu) => at.cpu(cpu, cx),
            Shown::Diagnosis(verdict, figures) => at.diagnosis(verdict.as_deref(), figures, cx),
            Shown::Events(all, full) => at.events(all, *full, window, cx),
            Shown::History => at.history(self.chart(id, Of::Load, cx), cx),
            Shown::Consumers(now, range) => at.consumers(now.as_deref(), range, cx),
            Shown::Trend => at.trend(self.chart(id, Of::Free, cx), cx),
            Shown::Via(value, via) => {
                let gap = Theme::get(cx).space.s2;
                let whence = whence("whence", via, None, |cx| data::ask_helper_again(cx), cx);
                let value = value.as_ref().map(|value| self.drawn(id, value, window, cx));
                column(gap).size_full().children(whence).children(value).into_any_element()
            }
            Shown::Old(value, why, topics) => {
                let line = at.why(why.clone(), topics, cx);
                let (gap, value) = (Theme::get(cx).space.s2, self.drawn(id, value, window, cx));
                let value = div().flex_1().min_h(px(0.0)).child(value);
                column(gap).size_full().child(line).child(value).into_any_element()
            }
        }
    }
}
