//! What each kind of widget draws inside its frame. Only content: the frame (title, menu, handles, states) is the board's.

use super::Dashboard;
use super::controls::{Look, STRONG, badge, button, icon, icon_button, segments, tip_of};
use super::data::{Data, KEPT, Range, Severity, own_colour};
use super::format;
use crate::axis::nice;
use crate::draw::{self, Anchor, Scale};
use crate::theme::Pd;
use dyno_engine::metrics::CoreKind;
use dyno_engine::widgets::dashboard::ValueTone;
use dyno_engine::widgets::{DashboardKind, DashboardWidget, Metric, MetricReading};
use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    canvas, div, point, prelude::FluentBuilder, px, relative, size,
};
use gpui_kit::component::{h_flex, v_flex};
use paddock_widgets::Rect;

/// The first width, in columns, at which the health widget shows its reasons.
const HERO_MIN_WIDTH: u8 = 4;

pub const ROW: f32 = 24.0;
pub const GAP: f32 = 16.0;

/// The height a widget's body has inside its frame.
pub fn available(rows: u8) -> f32 {
    let rows = f32::from(rows);
    rows * ROW + (rows - 1.0) * GAP - 22.0 - 24.0 - 16.0
}

pub struct Body<'a, 'b> {
    pub page: &'a Dashboard,
    pub data: &'a Data,
    pub t: Pd,
    pub cx: &'a Context<'b, Dashboard>,
    pub id: SharedString,
    pub rect: Rect,
    pub widget: &'a DashboardWidget,
}

fn small(colour: Hsla) -> Div {
    div().text_size(px(11.0)).text_color(colour)
}

/// The number large, its unit beside it.
fn hero(text: &str, unit: &str, colour: Hsla, t: &Pd) -> Div {
    h_flex()
        .items_baseline()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(28.0))
                .line_height(px(30.0))
                .font_weight(STRONG)
                .text_color(colour)
                .child(text.to_string()),
        )
        .child(div().text_size(px(13.0)).text_color(t.text_subtle).child(unit.to_string()))
}

impl Body<'_, '_> {
    fn tone(&self, tone: ValueTone, plain: Hsla) -> Hsla {
        match tone {
            ValueTone::Ok => plain,
            ValueTone::Warn => self.t.warning,
            ValueTone::Bad => self.t.danger,
        }
    }

    fn reading(&self) -> MetricReading {
        self.data.reading(&self.widget.metric, &self.widget.thresholds)
    }

    fn hero(&self, r: &MetricReading) -> Div {
        hero(&r.text, &r.unit, self.tone(r.tone, self.t.text), &self.t)
    }

    fn accent(&self) -> Hsla {
        own_colour(&self.widget.options).unwrap_or(self.t.accent_fill)
    }

    fn why(&self, r: &MetricReading) -> Option<Div> {
        r.reason
            .as_ref()
            .map(|why| small(self.t.text_subtle).child(format!("Not available. {why}")))
    }

    pub fn draw(&self) -> AnyElement {
        use DashboardKind as K;
        match self.widget.kind {
            K::Graph => self.graph(),
            K::BigNumber => {
                let r = self.reading();
                v_flex().gap(px(6.0)).child(self.hero(&r)).children(self.why(&r)).into_any_element()
            }
            K::Bars => self.bars(),
            K::Ring => self.ring(),
            K::Heatmap => self.heatmap(),
            K::TopProcesses => self.top_apps(),
            K::Issues => self.issues(),
            K::Health => self.health(),
            K::Cpu => self.cpu(),
            K::Diagnosis => self.diagnosis(),
            K::Events => self.events(),
            K::History => self.page.history.clone().into_any_element(),
            K::Consumers => self.consumers(),
            K::DiskTrend => self.disk_trend(),
        }
    }

    fn graph(&self) -> AnyElement {
        let r = self.reading();
        let body = v_flex().gap(px(2.0)).child(self.hero(&r));
        if r.reason.is_some() {
            return body.children(self.why(&r)).into_any_element();
        }
        let Some(values) = self.data.series(&self.widget.metric) else {
            return body
                .child(small(self.t.text_subtle).child("No live history is kept for this metric."))
                .into_any_element();
        };
        let level = matches!(self.widget.metric, Metric::Memory | Metric::GpuLoad);
        let scale = match r.percent {
            Some(_) if level => Scale::Zoom(100.0),
            Some(_) => Scale::Zero(Some(100.0)),
            None => Scale::Zero(None),
        };
        body.child(draw::sparkline(values, scale, KEPT, self.widget.options.fill, self.accent()).h(px(48.0)))
            .into_any_element()
    }

    fn bars(&self) -> AnyElement {
        let r = self.reading();
        let colour = self.tone(r.tone, self.accent());
        v_flex()
            .gap(px(6.0))
            .child(self.hero(&r))
            .child(self.bar(r.percent.unwrap_or_default(), 6.0, colour))
            .children(self.why(&r))
            .into_any_element()
    }

    fn bar(&self, percent: f32, high: f32, colour: Hsla) -> Div {
        div()
            .w_full()
            .h(px(high))
            .rounded(px(high / 2.0))
            .bg(self.t.pressed)
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .rounded(px(high / 2.0))
                    .bg(colour)
                    .w(relative((percent / 100.0).clamp(0.0, 1.0))),
            )
    }

    fn gauge(&self, value: f32, d: f32, colour: Hsla) -> Div {
        div()
            .relative()
            .size(px(d))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(draw::ring(value, d, self.t.pressed, colour))
    }

    fn ring(&self) -> AnyElement {
        let r = self.reading();
        let middle = h_flex()
            .items_baseline()
            .gap(px(4.0))
            .child(div().text_size(px(18.0)).font_weight(STRONG).child(r.text.clone()))
            .child(div().text_size(px(12.0)).text_color(self.t.text_subtle).child(r.unit.clone()));
        let word = (self.widget.metric == Metric::Battery).then(|| self.data.battery_word()).flatten();
        h_flex()
            .gap(px(16.0))
            .child(
                self.gauge(r.percent.unwrap_or_default(), 84.0, self.tone(r.tone, self.accent()))
                    .child(middle),
            )
            .children(word.map(|w| small(self.t.text_subtle).child(w)))
            .children(self.why(&r))
            .into_any_element()
    }

    /// Calm at rest, the accent at full load.
    fn heat(&self, load: f32) -> Hsla {
        draw::mix(self.t.accent, self.t.text_subtle, 0.25 + load.clamp(0.0, 100.0) * 0.0075)
    }

    fn cores(&self, high: f32, round: f32) -> Div {
        h_flex()
            .w_full()
            .gap(px(2.0))
            .children(self.data.live.system.cpu.per_core.iter().enumerate().map(|(i, v)| {
                div()
                    .id(("core", i))
                    .flex_1()
                    .h(px(high))
                    .rounded(px(round))
                    .bg(self.heat(*v))
                    .tooltip(tip_of(format!("Core {}: {}", i + 1, format::percent(f64::from(*v)))))
            }))
    }

    fn busiest(&self) -> String {
        format::percent(f64::from(self.data.live.system.cpu.per_core.iter().copied().fold(0.0, f32::max)))
    }

    fn heatmap(&self) -> AnyElement {
        let n = self.data.live.system.cpu.per_core.len();
        v_flex()
            .gap(px(6.0))
            .child(self.cores(36.0, 3.0))
            .child(small(self.t.text_subtle).child(format!("{n} cores · busiest {}", self.busiest())))
            .into_any_element()
    }

    fn top_apps(&self) -> AnyElement {
        let memory = self.widget.metric == Metric::Memory;
        let live = &self.data.live;
        let apps = if memory { &live.top_memory } else { &live.top_cpu };
        v_flex()
            .text_size(px(12.0))
            .gap(px(2.0))
            .children(apps.iter().take(5).map(|a| {
                let value = if memory {
                    format::bytes(a.memory.value)
                } else {
                    format::percent(a.cpu.value)
                };
                h_flex()
                    .justify_between()
                    .gap(px(8.0))
                    .py(px(4.0))
                    .line_height(px(17.4))
                    .border_b_1()
                    .border_color(self.t.hairline)
                    .child(div().min_w_0().truncate().child(a.name.clone()))
                    .child(value)
            }))
            .into_any_element()
    }

    fn tile_icon(&self, name: &str, square: f32, colour: Hsla, tint: Hsla) -> Div {
        let high = if square < 28.0 { 16.0 } else { 15.0 };
        div()
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .size(px(square))
            .rounded(px(5.0))
            .bg(tint)
            .child(icon(name, high, colour))
    }

    fn issues(&self) -> AnyElement {
        let rows = self.data.sample.anomalies.iter().map(|a| {
            let (label, name) = match a.kind.as_str() {
                "memoryGrowth" => ("Memory growth", "trend"),
                "periodicSpike" => ("Periodic spikes", "bolt"),
                _ => ("Restart loop", "refresh"),
            };
            h_flex()
                .gap(px(12.0))
                .child(self.tile_icon(name, 26.0, self.t.warning, self.t.warning_tint))
                .child(
                    v_flex()
                        .min_w_0()
                        .line_height(relative(1.3))
                        .child(div().font_weight(STRONG).line_clamp(2).child(a.title.clone()))
                        .child(small(self.t.text_subtle).truncate().child(format!("{label} · {}", a.app))),
                )
        });
        v_flex().gap(px(8.0)).children(rows).into_any_element()
    }

    fn health(&self) -> AnyElement {
        let h = &self.data.sample.health;
        let (grade, colour) = match h.grade.as_str() {
            "good" => ("Good", self.t.success),
            "fair" => ("Fair", self.t.warning),
            _ => ("Poor", self.t.danger),
        };
        let score = format!("{:.0}", h.score);
        if self.rect.w < HERO_MIN_WIDTH {
            return h_flex()
                .gap(px(16.0))
                .child(
                    self.gauge(h.score as f32, 84.0, colour)
                        .child(div().text_size(px(18.0)).font_weight(STRONG).child(score)),
                )
                .child(div().text_size(px(15.0)).font_weight(STRONG).text_color(colour).child(grade))
                .into_any_element();
        }
        let shown = if self.rect.h >= 11 { 3 } else { 2 };
        let mut reasons: Vec<_> = h.reasons.iter().collect();
        reasons.sort_by(|a, b| b.impact.total_cmp(&a.impact));
        let t = &self.t;
        let rows = reasons.into_iter().take(shown).map(|r| {
            let (word, colour, tint) = match r.severity {
                Severity::Info => ("Info", t.info, t.info_tint),
                Severity::Warning => ("Warning", t.warning, t.warning_tint),
                Severity::Critical => ("Critical", t.danger, t.danger_tint),
            };
            h_flex()
                .gap(px(12.0))
                .py(px(8.0))
                .px(px(4.0))
                .border_b_1()
                .border_color(t.hairline)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(h_flex().gap(px(8.0)).child(badge(word, colour, tint)).child(r.title.clone()))
                        .child(small(t.text_subtle).line_clamp(2).child(r.detail.clone())),
                )
                .child(div().text_size(px(12.0)).text_color(t.text_subtle).child(format::signed(-r.impact)))
        });
        let unread: Vec<_> = h.not_checked.iter().flat_map(|n| n.what.iter().map(|w| w.to_lowercase())).collect();
        v_flex()
            .gap(px(16.0))
            .child(
                h_flex()
                    .gap(px(16.0))
                    .child(
                        self.gauge(h.score as f32, 104.0, colour)
                            .child(div().text_size(px(24.0)).line_height(px(24.0)).font_weight(STRONG).child(score))
                            .child(small(t.text_subtle).mt(px(2.0)).child("of 100")),
                    )
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(28.0))
                                    .line_height(px(31.0))
                                    .font_weight(STRONG)
                                    .text_color(colour)
                                    .child(grade),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(t.text_muted)
                                    .child(format!("{} vs last week", format::signed(self.data.sample.weekly.score_change))),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(8.0))
                    .child(div().text_size(px(12.0)).text_color(t.text_subtle).child("What holds it back"))
                    .child(v_flex().gap(px(4.0)).children(rows))
                    .when(!unread.is_empty(), |b| {
                        b.child(small(t.text_subtle).child(format!("Dyno does not check {} on this OS.", unread.join(", "))))
                    }),
            )
            .into_any_element()
    }

    fn cpu(&self) -> AnyElement {
        let cpu = &self.data.live.system.cpu;
        let t = &self.t;
        let page = self.cx.entity();
        let head = h_flex()
            .gap(px(4.0))
            .child(hero(&format!("{:.0}", cpu.total), "%", t.text, t))
            .child(div().flex_1())
            .child(segments(
                "cpu-view",
                ["Overall", "Per core"],
                usize::from(self.page.per_core),
                t,
                move |i, _, _, cx| page.update(cx, |p, cx| p.set_per_core(i == 1, cx)),
            ))
            .child(icon_button("cpu-details", "arrow-right", "CPU details", t));
        let body = v_flex().gap(px(12.0)).child(head);
        if self.page.per_core {
            let groups = [
                (CoreKind::Efficiency, "Efficiency cores", "E"),
                (CoreKind::Performance, "Performance cores", "P"),
            ];
            return body
                .children(groups.into_iter().filter_map(|(kind, title, letter)| {
                    let cores: Vec<_> = cpu
                        .core_kinds
                        .iter()
                        .zip(&cpu.per_core)
                        .filter(|(k, _)| **k == kind)
                        .map(|(_, v)| *v)
                        .collect();
                    if cores.is_empty() {
                        return None;
                    }
                    let half = |odd: usize| {
                        v_flex()
                            .flex_1()
                            .gap(px(3.0))
                            .children(cores.iter().enumerate().filter(|(i, _)| i % 2 == odd).map(|(i, v)| {
                                small(t.text)
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().w(px(22.0)).text_color(t.text_subtle).child(format!("{letter}{}", i + 1)))
                                    .child(div().flex_1().child(self.bar(*v, 4.0, self.accent())))
                                    .child(div().w(px(38.0)).text_right().child(format::percent(f64::from(*v))))
                            }))
                    };
                    Some(
                        v_flex()
                            .gap(px(4.0))
                            .child(small(t.text_subtle).font_weight(STRONG).child(title))
                            .child(h_flex().items_start().gap(px(16.0)).child(half(0)).child(half(1))),
                    )
                }))
                .into_any_element();
        }
        let fact = |name: &'static str, value: String| {
            h_flex()
                .justify_between()
                .text_size(px(12.0))
                .text_color(t.text_muted)
                .child(div().text_color(t.text_subtle).child(name))
                .child(value)
        };
        let values = self.data.series(&Metric::CpuTotal).unwrap_or_default();
        body.child(draw::sparkline(values, Scale::Zero(Some(100.0)), KEPT, true, t.accent_fill).h(px(32.0)))
            .child(self.cores(12.0, 2.0))
            .child(
                v_flex()
                    .gap(px(2.0))
                    .child(fact(
                        "Frequency",
                        format!("{} · base {}", format::ghz(cpu.frequency_mhz), format::ghz(cpu.base_frequency_mhz)),
                    ))
                    .child(fact(
                        "Cores",
                        format!("{} logical · busiest {}", cpu.per_core.len(), self.busiest()),
                    )),
            )
            .into_any_element()
    }

    fn diagnosis(&self) -> AnyElement {
        let t = &self.t;
        let cx = self.cx;
        let sample = &self.data.sample.diagnosis;
        let asked = self.page.diagnosed;
        let look = |kind: &str| match kind {
            "cpuHog" => "cpu",
            "diskQueue" | "lowDiskSpace" => "disk",
            "antivirusScan" => "shield",
            _ => "alert",
        };
        let sure = |c: f64| format!("{:.0}%", c * 100.0);
        let tools = h_flex()
            .justify_end()
            .gap(px(8.0))
            .when(asked, |r| {
                r.child(button("see-evidence", Look::Text, true, t).child("See the evidence"))
            })
            .child(
                button("check-now", Look::Filled, true, t)
                    .child(icon("why", 16.0, t.on_accent))
                    .child(if asked { "Check again" } else { "Check now" })
                    .on_click(cx.listener(|p, _, _, cx| p.diagnose(cx))),
            );
        let body = v_flex().gap(px(12.0));
        let body = match sample.causes.split_first().filter(|_| asked) {
            None => body.child(div().text_color(t.text_muted).child(
                "Dyno looks at CPU, memory, disk, heat and background work together and names the likeliest cause, with the evidence. This card only reads.",
            )),
            Some((first, others)) => {
                let facts: Vec<_> = first.evidence.iter().map(|e| format!("{} {}", e.label, e.value)).collect();
                body.child(div().text_size(px(15.0)).line_height(relative(1.3)).font_weight(STRONG).child(sample.headline.clone()))
                    .child(
                        h_flex()
                            .items_start()
                            .gap(px(12.0))
                            .child(self.tile_icon(look(&first.kind), 28.0, t.text_muted, gpui::transparent_black()))
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .gap(px(8.0))
                                    .text_size(px(12.0))
                                    .child(div().text_size(px(13.0)).font_weight(STRONG).child(first.title.clone()))
                                    .child(div().text_color(t.text_muted).child(first.explanation.clone()))
                                    .child(div().text_color(t.text_subtle).child(format!(
                                        "{} · Confidence {}",
                                        facts.join(" · "),
                                        sure(first.confidence)
                                    ))),
                            ),
                    )
                    .child(h_flex().flex_wrap().gap(px(8.0)).pt(px(4.0)).children(first.hints.iter().enumerate().map(|(i, h)| {
                        if h.link.is_some() {
                            button(format!("hint-{i}"), Look::Outlined, true, t).child(h.text.clone()).into_any_element()
                        } else {
                            div().text_size(px(12.0)).text_color(t.text_subtle).child(h.text.clone()).into_any_element()
                        }
                    })))
                    .child({
                        let more = self.page.other_causes;
                        let words = match others.len() {
                            1 => "1 other possible cause".to_string(),
                            n => format!("{n} other possible causes"),
                        };
                        h_flex().child(
                            button("other-causes", Look::Text, true, t)
                                .child(format!("{} {words}", if more { "Hide" } else { "Show" }))
                                .on_click(cx.listener(|p, _, _, cx| {
                                    p.other_causes = !p.other_causes;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(self.page.other_causes, |b| {
                        b.child(v_flex().gap(px(4.0)).text_size(px(12.0)).children(others.iter().map(|c| {
                            h_flex()
                                .gap(px(8.0))
                                .child(icon(look(&c.kind), 14.0, t.text_subtle))
                                .child(div().flex_1().child(c.title.clone()))
                                .child(div().text_color(t.text_subtle).child(sure(c.confidence)))
                        })))
                    })
            }
        };
        let s = &self.data.live.system;
        let memory = s.memory.used as f64 / s.memory.total.max(1) as f64 * 100.0;
        let busiest = self.data.live.top_cpu.first().map_or("—".into(), |a| a.name.clone());
        let facts = [
            ("CPU", format!("{:.0}%", s.cpu.total), None),
            ("Memory", format!("{memory:.0}%"), None),
            ("Disk", format::rate(s.disk_io.read_bps + s.disk_io.write_bps), Some("read + write")),
            ("Busiest", busiest, None),
        ];
        body.when(true, |b| {
            let row = h_flex()
                .items_start()
                .gap(px(12.0))
                .pt(px(12.0))
                .border_t_1()
                .border_color(t.hairline);
            v_flex()
                .gap(px(12.0))
                .child(tools)
                .child(b)
                .child(row.children(facts.into_iter().map(|(name, value, note)| {
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(12.0)).text_color(t.text_subtle).child(name))
                        .child(
                            div()
                                .mt(px(2.0))
                                .text_size(px(14.0))
                                .line_height(relative(1.3))
                                .font_weight(STRONG)
                                .truncate()
                                .child(value),
                        )
                        .children(note.map(|n| {
                            div()
                                .text_size(px(12.0))
                                .line_height(relative(1.3))
                                .text_color(t.text_subtle)
                                .child(n)
                        }))
                })))
        })
        .into_any_element()
    }

    fn events(&self) -> AnyElement {
        let now = self.data.live.system.at.0;
        let t = &self.t;
        v_flex()
            .children(self.data.feed().into_iter().enumerate().map(|(i, (e, name))| {
                let (colour, tint) = match e.severity {
                    _ if e.kind == "system" => (t.text_muted, t.pressed),
                    Severity::Info => (t.info, t.info_tint),
                    Severity::Warning => (t.warning, t.warning_tint),
                    Severity::Critical => (t.danger, t.danger_tint),
                };
                h_flex()
                    .id(("event", i))
                    .debug_selector(move || format!("event-{i}"))
                    .h(px(48.0))
                    .flex_none()
                    .gap(px(12.0))
                    .px(px(4.0))
                    .rounded(px(6.0))
                    .hover(|s| s.bg(t.hover))
                    .tooltip(tip_of(e.detail.clone()))
                    .child(self.tile_icon(name, 28.0, colour, tint))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(e.title.clone()))
                            .child(small(t.text_subtle).truncate().child(e.detail.clone())),
                    )
                    .child(small(t.text_subtle).child(format::ago(e.at, now)))
            }))
            .into_any_element()
    }

    fn consumers(&self) -> AnyElement {
        let t = &self.t;
        let page = self.cx.entity();
        let range = self.page.range;
        let label = Range::ALL.iter().find(|r| r.0 == range).map_or("24h", |r| r.1);
        let tools = h_flex().justify_end().child(segments(
            "consumers",
            ["Now", label],
            usize::from(!self.page.consumers_now),
            t,
            move |i, _, _, cx| {
                page.update(cx, |p, cx| {
                    p.consumers_now = i == 0;
                    cx.notify();
                })
            },
        ));
        let body = v_flex().gap(px(8.0)).child(tools);
        if self.page.consumers_now {
            return body
                .child(
                    v_flex()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .children(self.data.live.top_cpu.iter().take(6).map(|a| {
                            h_flex()
                                .gap(px(12.0))
                                .child(div().flex_1().min_w_0().truncate().child(a.name.clone()))
                                .child(div().w(px(90.0)).child(self.bar(a.cpu.value as f32, 5.0, t.accent_fill)))
                                .child(div().w(px(52.0)).text_right().child(format::percent(a.cpu.value)))
                        })),
                )
                .into_any_element();
        }
        let mut top = self.data.history(range).top_consumers.clone();
        top.sort_by(|a, b| b.cpu_avg.total_cmp(&a.cpu_avg));
        top.truncate(6);
        let t = *t;
        let high = available(self.rect.h) - 44.0;
        body.child(
            canvas(
                |_, _, _| {},
                move |b, _, window, cx| {
                    let row = (b.size.height - px(33.0)) / top.len().max(1) as f32;
                    // As wide as the longest name, so every name ends where the bars begin.
                    let names = 107.0;
                    let left = b.left() + px(4.0 + names + 8.0);
                    let room = b.right() - px(48.0) - left;
                    let most = top.iter().map(|c| c.cpu_avg).fold(0.0, f64::max) * 1.15;
                    for (i, c) in top.iter().enumerate() {
                        let y = b.top() + px(6.0) + row * (i as f32 + 0.5);
                        draw::text(
                            c.app.clone(),
                            point(left - px(8.0), y),
                            12.0,
                            t.text_muted,
                            Anchor::Right,
                            window,
                            cx,
                        );
                        let wide = room * (c.cpu_avg / most) as f32;
                        let bar = gpui::Bounds::new(point(left, y - px(5.0)), size(wide, px(10.0)));
                        window.paint_quad(gpui::fill(bar, t.chart_1).corner_radii(px(3.0)));
                        let at = point(left + wide + px(5.0), y);
                        draw::text(format::percent(c.cpu_avg), at, 11.0, t.text_muted, Anchor::Left, window, cx);
                    }
                },
            )
            .w_full()
            .h(px(high)),
        )
        .into_any_element()
    }

    fn disk_trend(&self) -> AnyElement {
        let t = self.t;
        let Some(trend) = self.data.history(self.page.range).disk_trends.first() else {
            return div().text_color(t.text_subtle).child("No drives measured").into_any_element();
        };
        let points: Vec<_> = trend.points.iter().map(|p| (p.at, p.free)).collect();
        let (Some(first), Some(last)) = (points.first().copied(), points.last().copied()) else {
            return div().text_color(t.text_subtle).child("No history yet").into_any_element();
        };
        let full = trend.full_in();
        let words = full.map_or("Not filling up".into(), |d| format!("Full in ~{d:.0} days"));
        let (colour, tint) = if full.is_some() {
            (t.warning, t.warning_tint)
        } else {
            (t.success, t.success_tint)
        };
        const DAY: i64 = 86_400_000;
        let end = full.map_or(last.0, |d| last.0 + (d * DAY as f64) as i64);
        let foot = format!("{} free of {}", format::storage(last.1), format::storage(trend.total));
        let most = points.iter().map(|p| p.1).fold(0.0, f64::max);
        let high = available(self.rect.h) - 70.0;
        v_flex()
            .gap(px(8.0))
            .child(h_flex().justify_end().h(px(20.0)).child(badge(words, colour, tint)))
            .child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window, cx| {
                        // Three marks (zero, the middle, the top): five would crowd in so little height.
                        let unit = 1000f64.powf((most.max(1.0).log10() / 3.0).floor().min(4.0));
                        let (max, step) = nice(most, unit);
                        let half = step * (max / step / 2.0).ceil();
                        let left = b.left() + px(56.0);
                        let (right, top, floor) = (b.right() - px(14.0), b.top() + px(12.0), b.bottom() - px(41.0));
                        let x = |at: i64| left + (right - left) * ((at - first.0) as f64 / (end - first.0).max(1) as f64) as f32;
                        let y = |v: f64| floor - (floor - top) * (v / (half * 2.0)) as f32;
                        for v in [0.0, half, half * 2.0] {
                            draw::text(
                                format::storage(v),
                                point(left - px(8.0), y(v)),
                                11.0,
                                t.text_subtle,
                                Anchor::Right,
                                window,
                                cx,
                            );
                            let line = gpui::Bounds::new(point(left, y(v).round()), size(right - left, px(1.0)));
                            draw::rule(line, if v == 0.0 { t.hairline } else { t.chart_grid }, window);
                        }
                        let tick = (((end - first.0) as f64 / 5.0 / DAY as f64).round() as i64).max(1) * DAY;
                        let mut at = first.0;
                        while at <= end {
                            draw::text(
                                format::date(at),
                                point(x(at), floor + px(14.0)),
                                11.0,
                                t.text_subtle,
                                Anchor::Middle,
                                window,
                                cx,
                            );
                            at += tick;
                        }
                        let line: Vec<_> = points.iter().map(|p| point(x(p.0), y(p.1))).collect();
                        draw::area(&line, floor, t.chart_3.opacity(0.1), window);
                        draw::paint(draw::line(&line, draw::round_stroke(2.0)), t.chart_3, window);
                        if full.is_some() {
                            let to = point(x(end), y(0.0));
                            draw::dashed(point(x(last.0), y(last.1)), to, 2.0, [8.0, 4.0], t.danger, window);
                            draw::dot(to, 8.0, t.danger, None, window);
                        }
                    },
                )
                .w_full()
                .h(px(high)),
            )
            .child(small(t.text_subtle).child(foot))
            .into_any_element()
    }
}
