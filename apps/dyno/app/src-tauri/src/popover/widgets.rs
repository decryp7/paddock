//! Draws the popup's widgets from their values, for the popup and for its preview in the settings.

use super::words;
use crate::pages::parts::{self, badge, column, note, row, said, Tone};
use crate::pages::words as say;
use dyno_core::time::Timestamp;
use dyno_core::widgets::dashboard::ValueTone;
use dyno_core::widgets::popover_values::{
    AlarmRow, AppRow, CounterRow, IssueValue, Page, PopoverNoticeKind, PopoverSurfaceValues, PopoverValue, VolumeRow, WidgetActionId,
    MINUTE_SAMPLES,
};
use dyno_core::widgets::PopoverWidget;
use gpui::button::{Button, Kind};
use gpui::chart::{Scale, Sparkline};
use gpui::component::scroll::ScrollableElement;
use gpui::component::{Icon, IconName};
use gpui::number::Region;
use gpui::prelude::FluentBuilder;
use gpui::press::{Clicks, Still};
use gpui::theme::Theme;
use gpui::{
    div, px, relative, uniform_list, AnyElement, App, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, UniformListScrollHandle, Window,
};
use jiff::tz::TimeZone;
use paddock_desktop::board::{more_below, moves_first};
use paddock_widgets::{Placement, PlacementId, WidgetAction, WidgetState};
use std::rc::Rc;

/// The height of an alarm: its level and age, below them its title.
const ALARM: Pixels = px(44.0);
/// So high the list of the alarms gets, and then it scrolls.
const ALARMS: f32 = 208.0;
/// The same for the volumes.
const VOLUMES: Pixels = px(132.0);

/// What a button of a widget does.
pub(crate) type Does = Rc<dyn Fn(&WidgetActionId, &mut Window, &mut App)>;

type State = WidgetState<PopoverValue, WidgetActionId>;

/// What all widgets are drawn with.
pub(crate) struct Drawing<'a> {
    pub values: &'a PopoverSurfaceValues,
    pub now: Timestamp,
    pub zone: &'a TimeZone,
    /// `None`: it is a preview, and its buttons do nothing.
    pub does: Option<Does>,
}

/// The notice and the widgets, from top to bottom in the person's order.
pub(crate) fn widgets(placements: &[Placement<PopoverWidget>], of: &Drawing, cx: &App) -> Div {
    let t = Theme::get(cx);
    let notice = of.values.notice.as_ref().map(|n| {
        let tone = match n.tone {
            paddock_widgets::Tone::Info => Tone::Info,
            paddock_widgets::Tone::Warning => Tone::Warning,
            paddock_widgets::Tone::Danger => Tone::Danger,
        };
        note("popup-notice", tone, format!("{}. {}.", n.title, n.detail), cx)
            .children(n.action.as_ref().map(|a| of.button("notice-act", a)))
    });
    let empty = placements.is_empty().then(|| {
        let choose = WidgetAction {
            action: WidgetActionId::CustomizeWidgets,
            label: "Choose widgets".into(),
        };
        column(t.space.s2)
            .items_start()
            .child(said(t.text.body, "The popup shows nothing yet.").text_color(t.colors.text_muted))
            .child(of.button("choose-widgets", &choose))
    });
    let known = |id: &PlacementId| of.values.placements.iter().find(|p| p.id == *id).map(|p| &p.state);
    // What comes by itself moves no button away between press and release.
    let still = |id: &str, inside: Div| Still::new(format!("popup-still-{id}"), inside);
    let list = column(t.space.s2)
        .children(empty)
        .children(placements.iter().map(|p| still(p.id.as_str(), of.widget(p, known(&p.id), cx))));
    let notice = div().children(notice.map(|notice| notice.mb(t.space.s2)));
    column(px(0.0)).child(still("notice", notice)).child(list)
}

fn muted(words: impl Into<SharedString>, cx: &App) -> Div {
    let t = Theme::get(cx);
    said(t.text.label, words).text_color(t.colors.text_muted)
}

fn color(tone: ValueTone, t: &Theme) -> Hsla {
    match tone {
        ValueTone::Ok => t.accent.text,
        ValueTone::Warn => t.colors.warning,
        ValueTone::Bad => t.colors.danger,
    }
}

/// How much of a whole there is. `None`: that isn't known, and an empty bar would say "nothing".
fn meter(percent: Option<f32>, color: Hsla, cx: &App) -> Option<Div> {
    let t = Theme::get(cx);
    let part = (percent? / 100.0).clamp(0.0, 1.0);
    let bar = div().h_full().w(relative(part)).rounded(t.radius.pill).bg(color);
    Some(div().w_full().h(px(4.0)).rounded(t.radius.pill).bg(t.colors.pressed).child(bar))
}

/// A name that is cut when it is too long, and what belongs to it.
fn line(name: impl Into<SharedString>, cx: &App) -> Div {
    let t = Theme::get(cx);
    row(t.space.s2).child(said(t.text.body, name).flex_1().min_w(px(0.0)).truncate())
}

fn whole(percent: f32, region: &Region) -> String {
    say::percent(f64::from(percent).round(), region)
}

fn minute(id: SharedString, name: &'static str, values: &[f32]) -> Sparkline {
    let values = values.iter().map(|v| Some(f64::from(*v))).collect();
    Sparkline::new(id, name, values, MINUTE_SAMPLES)
}

/// Draws the rows of a list: with the place it is scrolled to, and with the same place for what stands around it.
type Rows = Box<dyn FnOnce(&UniformListScrollHandle, &ScrollHandle) -> AnyElement>;

/// A list that scrolls by itself, with the wheel and with the keys.
#[derive(IntoElement)]
struct Long {
    id: SharedString,
    /// What a screen reader calls it.
    name: &'static str,
    list: Rows,
}

impl RenderOnce for Long {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let place = window.use_keyed_state(self.id.clone(), cx, |_, _| UniformListScrollHandle::new());
        let place = place.read(cx).clone();
        let moved = place.0.borrow().base_handle.clone();
        let list = (self.list)(&place, &moved);
        let ground = Theme::get(cx).colors.surface_2;
        moves_first(SharedString::from(format!("{}-keys", self.id)), self.name, &moved, window, cx)
            .child(list)
            .child(more_below(self.id, &moved, ground))
            .vertical_scrollbar(&moved)
    }
}

impl Drawing<'_> {
    fn button(&self, id: impl Into<SharedString>, act: &WidgetAction<WidgetActionId>) -> Button {
        let button = Button::new(id.into(), Kind::Ordinary, act.label.clone()).off(self.does.is_none());
        let Some(does) = self.does.clone() else { return button };
        let action = act.action.clone();
        button.on_click(move |_, window, cx| does(&action, window, cx))
    }

    /// Something that opens a page when it is clicked.
    fn leads(&self, id: SharedString, page: Page, cx: &App) -> gpui::Stateful<Div> {
        let t = Theme::get(cx);
        let area = div().id(id).w_full().rounded(t.radius.control);
        let Some(does) = self.does.clone() else { return area };
        area.cursor_pointer()
            .tab_index(0)
            .hover(|area| area.bg(t.colors.hover))
            .focus_visible(|area| area.bg(t.colors.pressed))
            .clicks(format!("{page:?}"), move |_, window, cx| {
                does(&WidgetActionId::OpenPage(page), window, cx)
            })
    }

    fn widget(&self, placement: &Placement<PopoverWidget>, state: Option<&State>, cx: &App) -> Div {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let id = placement.id.as_str();
        let beside = match state {
            Some(WidgetState::Ready {
                stale_since: Some(since), ..
            }) => Some(words::updated(*since, self.now)),
            Some(WidgetState::Ready { value, .. }) => words::beside(value, region),
            _ => None,
        };
        let head = row(t.space.s2)
            .child(
                said(t.text.label, words::title(&placement.widget))
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .children(beside.map(|words| muted(words, cx).flex_none()));
        let body = match state {
            None => match self.values.notice_kind {
                Some(PopoverNoticeKind::AgentStopped) => muted("Not known while the agent is stopped.", cx).into_any_element(),
                Some(PopoverNoticeKind::AgentSilent) => muted("Not known while the agent sends nothing.", cx).into_any_element(),
                None => waits(id, cx),
            },
            Some(state) => self.state(id, state, cx),
        };
        let name = format!("popup-{id}");
        column(t.space.s1)
            .debug_selector(move || name)
            .p(t.space.s2)
            .rounded(t.radius.card)
            .border_1()
            .border_color(t.colors.hairline)
            .bg(t.colors.surface_2)
            .child(head)
            .child(body)
    }

    fn state(&self, id: &str, state: &State, cx: &App) -> AnyElement {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let act = |act: &Option<WidgetAction<WidgetActionId>>| act.as_ref().map(|act| self.button(format!("{id}-act"), act));
        let says = |icon: IconName, color, title: &str, more: Option<&str>| {
            let words = column(px(0.0))
                .flex_1()
                .min_w(px(0.0))
                .child(said(t.text.body, title.to_owned()))
                .children(more.map(|more| muted(more.to_owned(), cx)));
            row(t.space.s2)
                .items_start()
                .child(Icon::new(icon).flex_none().size(px(16.0)).text_color(color))
                .child(words)
        };
        match state {
            WidgetState::Ready { value, .. } => self.value(id, value, cx),
            WidgetState::Working {
                phase,
                progress,
                last,
                cancel,
                ..
            } => column(t.space.s1)
                .child(muted(format!("{phase}, {}", words::progress(progress, region)), cx))
                .children(last.as_ref().map(|value| self.value(id, value, cx)))
                .children(act(cancel).map(|b| div().flex().child(b)))
                .into_any_element(),
            WidgetState::Empty {
                title, detail, calm: true, ..
            } => says(IconName::CircleCheck, t.colors.success, title, Some(detail.as_str())).into_any_element(),
            WidgetState::Empty {
                title,
                detail,
                next,
                calm: false,
            } => column(t.space.s1)
                .child(says(IconName::Info, t.colors.text_muted, title, Some(detail.as_str())))
                .children(act(next).map(|b| div().flex().child(b)))
                .into_any_element(),
            WidgetState::Error { title, cause, next } => column(t.space.s1)
                .child(says(IconName::TriangleAlert, t.colors.warning, title, cause.as_deref()))
                .children(act(next).map(|b| div().flex().child(b)))
                .into_any_element(),
        }
    }

    fn value(&self, id: &str, value: &PopoverValue, cx: &App) -> AnyElement {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let cut = words::cut(value, region).map(|words| muted(words, cx));
        match value {
            PopoverValue::ActiveAlarms { rows, not_read, .. } => {
                let more = cut.map(|words| {
                    let open = WidgetAction {
                        action: WidgetActionId::OpenPage(Page::Alarms),
                        label: "Open alarms".into(),
                    };
                    row(t.space.s2)
                        .child(words.flex_1().min_w(px(0.0)))
                        .child(self.button(format!("{id}-all"), &open))
                });
                let why = not_read.join(" ");
                let others = (!why.is_empty()).then(|| note("others-not-read", Tone::Warning, format!("There may be others: {why}"), cx));
                column(t.space.s1)
                    .children(others)
                    .child(self.alarms(id, rows))
                    .children(more)
                    .into_any_element()
            }
            PopoverValue::DiskSpace { rows, .. } => {
                let list = column(t.space.s2).children(rows.iter().map(|v| self.volume(v, cx)));
                let inside = SharedString::from(format!("{id}-list"));
                let list = Long {
                    id: format!("{id}-place").into(),
                    name: "Volumes",
                    list: Box::new(move |_, moved| {
                        let list = div().id(inside).max_h(VOLUMES).overflow_y_scroll().track_scroll(moved).child(list);
                        list.into_any_element()
                    }),
                };
                column(t.space.s1).child(list).children(cut).into_any_element()
            }
            PopoverValue::CpuMemory {
                cpu_percent,
                cpu_tone,
                memory_used,
                memory_total,
                memory_percent,
                memory_tone,
                cpu_minute,
            } => {
                let used = words::in_use(*memory_used, *memory_total, region);
                let half = |name: String, percent, tone| {
                    let level = words::load(tone).map(|(tone, word)| badge(word, tone, cx));
                    column(t.space.s1)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(muted(name.clone(), cx).truncate().debug_selector(|| format!("half-{name}")))
                        .child(
                            row(t.space.s1)
                                .child(said(t.text.title, whole(percent, region)).font_weight(FontWeight::SEMIBOLD))
                                .children(level),
                        )
                };
                let line = minute(format!("{id}-minute").into(), "CPU, the last minute", cpu_minute);
                let line = line.scale(Scale::Zero(Some(100.0))).color(color(*cpu_tone, t)).area();
                let cpu = half("CPU".into(), *cpu_percent, *cpu_tone).child(div().h(px(24.0)).child(line));
                let memory = half(format!("Memory, {used}"), *memory_percent, *memory_tone);
                let bar = meter(Some(*memory_percent), color(*memory_tone, t), cx);
                let memory = memory.child(div().h(px(24.0)).flex().items_center().children(bar));
                let memory = memory.pl(t.space.s3).border_l_1().border_color(t.colors.hairline);
                div().flex().gap(t.space.s3).child(cpu).child(memory).into_any_element()
            }
            PopoverValue::Network {
                rx_bps,
                tx_bps,
                rx_minute,
                tx_minute,
            } => {
                let lines = [
                    ("↓", "Download", *rx_bps, rx_minute, t.colors.chart_1),
                    ("↑", "Upload", *tx_bps, tx_minute, t.colors.chart_2),
                ];
                let half = lines.map(|(arrow, name, bps, past, color)| {
                    let line = minute(format!("{id}-{name}").into(), name, past).scale(Scale::Zero(None));
                    let rate = format!("{arrow} {}", say::rate(bps, region));
                    column(t.space.s1)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(muted(name, cx))
                        .child(said(t.text.body, rate).font_weight(FontWeight::SEMIBOLD))
                        .child(div().h(px(24.0)).child(line.color(color).area()))
                });
                self.leads(format!("{id}-open").into(), Page::Network, cx)
                    .flex()
                    .gap(t.space.s3)
                    .children(half)
                    .into_any_element()
            }
            PopoverValue::LastIssue(issue) => self.issue(id, issue, cx).into_any_element(),
            PopoverValue::PinnedCounters { rows, .. } => {
                let rows = rows.iter().map(|r| counter(r, cx));
                column(t.space.s1).children(rows).into_any_element()
            }
            PopoverValue::TopApps { rows } if rows.is_empty() => muted("Not measured yet.", cx).into_any_element(),
            PopoverValue::TopApps { rows } => column(t.space.s1).children(rows.iter().map(|r| busy(r, cx))).into_any_element(),
        }
    }

    /// They can be many, so only those in view are drawn.
    fn alarms(&self, id: &str, rows: &[AlarmRow]) -> impl IntoElement + use<> {
        let height = (f32::from(ALARM) * rows.len() as f32).min(ALARMS);
        let (rows, now, does): (Rc<[AlarmRow]>, _, _) = (rows.into(), self.now, self.does.clone());
        let (zone, values) = (self.zone.clone(), self.values.clone());
        let id = id.to_owned();
        let list = SharedString::from(format!("{id}-list"));
        let place = SharedString::from(format!("{id}-place"));
        let list = uniform_list(list, rows.len(), move |seen, _, cx| {
            let of = Drawing {
                values: &values,
                now,
                zone: &zone,
                does: does.clone(),
            };
            let one = |n: usize| rows.get(n).map(|a| of.alarm(&id, a, cx));
            seen.filter_map(one).collect::<Vec<_>>()
        });
        Long {
            id: place,
            name: "Active alarms",
            list: Box::new(move |place, _| list.h(px(height)).track_scroll(place).into_any_element()),
        }
    }

    fn alarm(&self, id: &str, alarm: &AlarmRow, cx: &App) -> Div {
        let t = Theme::get(cx);
        let (tone, word) = words::level(alarm.level);
        let seen = alarm.acknowledged.then(|| muted("acknowledged", cx));
        let when = match alarm.not_known_since {
            Some(since) => format!(
                "Not known since {}",
                say::moment(Timestamp(since), self.now, self.zone, Region::get(cx))
            ),
            None => say::ago(Timestamp(alarm.since), self.now),
        };
        let head = row(t.space.s1)
            .child(badge(word, tone, cx))
            .children(seen)
            .child(div().flex_1())
            .child(muted(when, cx).min_w(px(0.0)).truncate())
            .child(Icon::new(IconName::ChevronRight).size(px(12.0)).text_color(t.colors.text_muted));
        let area = self
            .leads(format!("{id}-{}", alarm.id).into(), Page::Alarms, cx)
            .h(ALARM - t.space.s1)
            .child(head)
            .child(said(t.text.body, alarm.title.clone()).truncate());
        div().w_full().h(ALARM).child(area)
    }

    fn issue(&self, id: &str, issue: &IssueValue, cx: &App) -> impl IntoElement {
        let t = Theme::get(cx);
        let (tone, word) = words::level(issue.level);
        let head = row(t.space.s1)
            .child(badge(word, tone, cx))
            .child(div().flex_1())
            .child(muted(say::ago(Timestamp(issue.at), self.now), cx))
            .child(Icon::new(IconName::ChevronRight).size(px(12.0)).text_color(t.colors.text_muted));
        self.leads(format!("{id}-open").into(), Page::Issues, cx)
            .child(head)
            .child(said(t.text.body, issue.title.clone()).truncate())
    }

    fn volume(&self, volume: &VolumeRow, cx: &App) -> Div {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let word = words::short_of_space(volume).map(|(tone, word)| badge(word, tone, cx));
        let space = words::space(volume, self.now, self.zone, region);
        let head = line(volume.name.clone(), cx).children(word).child(muted(space, cx).flex_none());
        let color = match volume.tone {
            ValueTone::Ok => t.colors.neutral,
            tone => color(tone, t),
        };
        // The figures of a volume that doesn't answer are no picture of now.
        let bar = meter(volume.used_percent.filter(|_| volume.reachable), color, cx);
        column(t.space.s1)
            .when(words::is_grey(volume), |d| d.opacity(0.6))
            .child(head)
            .children(bar)
    }
}

fn counter(counter: &CounterRow, cx: &App) -> Div {
    let region = Region::get(cx);
    let level = words::load(counter.tone).map(|(tone, word)| badge(word, tone, cx));
    let value = match words::counter(counter, region) {
        Some(value) => said(Theme::get(cx).text.body, value),
        None => muted(words::UNAVAILABLE, cx),
    };
    line(counter.name.clone(), cx).children(level).child(value.flex_none())
}

fn busy(app: &AppRow, cx: &App) -> Div {
    let value = match app.cpu_percent {
        Some(cpu) => said(Theme::get(cx).text.body, say::percent(f64::from(cpu), Region::get(cx))),
        None => muted(words::UNAVAILABLE, cx),
    };
    line(app.name.clone(), cx).child(value.flex_none())
}

/// Its shape until the first answer comes.
fn waits(id: &str, cx: &App) -> AnyElement {
    let t = Theme::get(cx);
    let name = format!("{id}-waits");
    let block = |width| {
        div()
            .h(t.text.body.size)
            .w(relative(width))
            .rounded(t.radius.control)
            .bg(t.colors.skeleton)
    };
    parts::column(t.space.s2)
        .debug_selector(move || name)
        .child(block(0.4))
        .child(block(0.8))
        .into_any_element()
}
