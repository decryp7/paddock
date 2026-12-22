//! Dyno's dashboard: its header, the "Is this normal?" card and the board of widgets, on fixed data.

pub mod board;
pub mod controls;
pub mod data;
pub mod format;
pub mod history;
pub mod widgets;

use self::board::Drag;
use self::controls::{Look, STRONG, button, icon, icon_button};
use self::data::{Answer, Data, Range, Source, TileState};
use self::history::{HistoryView, Wanted};
use crate::theme::{Pd, dyno};
use crate::{dialogs, shell};
use dyno_engine::widgets::{DashboardCatalogue, DashboardKind, DashboardWidget, Metric};
use gpui::{
    AnyWindowHandle, AppContext, Bounds, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px, relative,
};
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use paddock_widgets::{Edit, PlacementId, Stored};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

/// The key of the page's state in the store.
const KEY: &str = "dyno";
const SIDEBAR: f32 = 216.0;
const SIDEBAR_SMALL: f32 = 48.0;
const PAD: f32 = 24.0;
const WIDEST: f32 = 1440.0;
/// How long a repeated request takes here.
const ANSWER_TIME: Duration = Duration::from_millis(400);

pub type Layout = Stored<DashboardCatalogue>;

#[derive(Clone, PartialEq)]
pub enum Sheet {
    Add,
    Options(PlacementId),
}

pub struct Dashboard {
    pub data: Entity<Data>,
    pub history: Entity<HistoryView>,
    pub layout: Layout,
    pub range: Range,
    pub per_core: bool,
    pub diagnosed: bool,
    pub other_causes: bool,
    pub consumers_now: bool,
    pub editing: bool,
    pub sheet: Option<Sheet>,
    /// What the last edit did or why it did not work, and whether it is bad news.
    pub said: Option<(SharedString, bool)>,
    drag: Option<Drag>,
    /// Where the board was drawn last, in the window.
    grid: Rc<Cell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    cells: HashMap<PlacementId, FocusHandle>,
    focus: FocusHandle,
    small_sidebar: bool,
    window: AnyWindowHandle,
    _clock: Task<()>,
    _wanted: Subscription,
}

impl Dashboard {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let data = cx.new(|_| Data::new());
        let history = cx.new(|cx| HistoryView::new(data.clone(), cx));
        let saved = shell::stored(KEY, cx).unwrap_or_default();
        let first = data.read(cx).first_layout();
        let layout = saved.get("layout").unwrap_or(first).clone();
        // Paddock's reader never fails: what is damaged becomes the defaults and a note.
        let layout: Layout = serde_json::from_value(layout).unwrap_or_default();
        for n in layout.notes() {
            log::warn!("the dashboard's layout: {}", n.message);
        }
        let clock = cx.spawn(async move |page, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let gone = page.update(cx, |p: &mut Self, cx| {
                    p.data.update(cx, |d, _| d.tick());
                    cx.notify();
                });
                if gone.is_err() {
                    break;
                }
            }
        });
        let wanted = cx.subscribe(&history, |p, _, Wanted(range), cx| p.set_range(*range, cx));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            data,
            history,
            layout,
            range: Range::Day,
            per_core: saved.get("perCore").and_then(|v| v.as_bool()).unwrap_or(false),
            diagnosed: true,
            other_causes: false,
            consumers_now: false,
            editing: false,
            sheet: None,
            said: None,
            drag: None,
            grid: Rc::default(),
            scroll: ScrollHandle::new(),
            cells: HashMap::new(),
            focus,
            small_sidebar: false,
            window: window.window_handle(),
            _clock: clock,
            _wanted: wanted,
        }
    }

    fn save(&self, cx: &mut Context<Self>) {
        let mut state = serde_json::Map::new();
        match serde_json::to_value(&self.layout) {
            Ok(v) => state.insert("layout".into(), v),
            Err(e) => return log::error!("the dashboard's layout was not saved: {e}"),
        };
        state.insert("perCore".into(), self.per_core.into());
        shell::store(KEY, state, cx);
    }

    pub fn set_per_core(&mut self, on: bool, cx: &mut Context<Self>) {
        self.per_core = on;
        self.save(cx);
        cx.notify();
    }

    fn set_range(&mut self, range: Range, cx: &mut Context<Self>) {
        self.range = range;
        self.history.update(cx, |h, cx| h.show(range, cx));
        cx.notify();
    }

    /// Applies an edit with Dyno's engine, saves the layout and says what went wrong.
    pub fn edit(&mut self, edit: Edit<DashboardWidget>, cx: &mut Context<Self>) -> bool {
        let result = self.layout.edit(edit);
        cx.notify();
        match result {
            Ok(_) => {
                self.said = None;
                self.save(cx);
                true
            }
            Err(e) => {
                self.said = Some((e.to_string().into(), true));
                false
            }
        }
    }

    pub fn say(&mut self, words: impl Into<SharedString>, bad: bool) {
        self.said = Some((words.into(), bad));
    }

    /// "Check again": the same answer after a moment.
    pub fn diagnose(&mut self, cx: &mut Context<Self>) {
        self.diagnosed = true;
        self.retry(Source::Diagnosis, cx);
    }

    /// Asks once more: the tile waits, then has its answer.
    pub fn retry(&mut self, source: Source, cx: &mut Context<Self>) {
        self.answer(&[source], Answer::Waiting, cx);
        cx.spawn(async move |page, cx| {
            cx.background_executor().timer(ANSWER_TIME).await;
            // The page may have closed meanwhile.
            let _ = page.update(cx, |p, cx| p.answer(&[source], Answer::Ready, cx));
        })
        .detach();
    }

    /// Sets how requests stand: the trial's menu and the tests show each state of a tile with it.
    pub fn answer(&mut self, sources: &[Source], a: Answer, cx: &mut Context<Self>) {
        self.data.update(cx, |d, _| sources.iter().for_each(|s| d.set_answer(*s, a)));
        cx.notify();
    }

    fn save_preset(&mut self, cx: &mut Context<Self>) {
        let question = dialogs::Question {
            title: "Save as preset".into(),
            message: "The name of this arrangement:".into(),
            input: Some(String::new()),
            buttons: vec![("save", "Save preset")],
            cancel: Some("Cancel"),
        };
        let (page, window) = (cx.weak_entity(), self.window);
        cx.defer(move |cx| {
            dialogs::ask(window, question, cx, move |answer, cx| {
                let Some(answer) = answer else { return };
                // The page may have closed meanwhile.
                let _ = page.update(cx, |p, cx| {
                    let name = answer.text.trim().to_string();
                    if p.edit(Edit::SavePreset { name: name.clone() }, cx) {
                        p.say(format!("Saved as {name}."), false);
                    }
                });
            });
        });
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if key == "escape" && self.sheet.take().is_some() {
            cx.stop_propagation();
            cx.notify();
        } else if self.editing && m.secondary(cx) && key == "z" {
            cx.stop_propagation();
            self.edit(if m.shift { Edit::Redo } else { Edit::Undo }, cx);
        }
    }

    /// The width the board gets in a window of this width.
    pub fn board_width(&self, window: f32) -> f32 {
        let sidebar = if self.small_sidebar { SIDEBAR_SMALL } else { SIDEBAR };
        (window - sidebar).min(WIDEST) - 2.0 * PAD
    }

    fn sidebar(&self, t: &Pd, cx: &Context<Self>) -> impl IntoElement + use<> {
        const PAGES: [(&str, &str); 21] = [
            ("Dashboard", "dashboard"),
            ("Processes", "processes"),
            ("Why slow", "why"),
            ("Throttling", "temperature"),
            ("Issues", "alert"),
            ("Inventory", "memory"),
            ("Disk map", "disk"),
            ("Network", "network"),
            ("Connections map", "globe"),
            ("IP lists", "shield"),
            ("Firewall", "lock"),
            ("Counters", "trend"),
            ("Benchmarks", "gauge"),
            ("Alarms", "bell"),
            ("Reports", "reports"),
            ("Flight recorder", "camera"),
            ("Health", "health"),
            ("Power", "power"),
            ("Extras", "layers"),
            ("Lifespan", "battery"),
            ("Diagnostics", "file"),
        ];
        let small = self.small_sidebar;
        v_flex()
            .id("dyno-sidebar")
            .w(px(if small { SIDEBAR_SMALL } else { SIDEBAR }))
            .h_full()
            .flex_none()
            .px(px(8.0))
            .pt(px(8.0))
            .gap(px(2.0))
            .overflow_y_scroll()
            .bg(t.surface_1)
            .border_r_1()
            .border_color(t.hairline)
            .children(PAGES.iter().enumerate().map(|(i, (name, glyph))| {
                let on = i == 0;
                h_flex()
                    .id(*name)
                    .relative()
                    .h(px(32.0))
                    .flex_none()
                    .pl(px(9.0))
                    .gap(px(14.0))
                    .rounded(px(6.0))
                    .text_color(t.text_muted)
                    .overflow_hidden()
                    .when(on, |s| {
                        s.bg(t.accent_tint())
                            .child(div().absolute().left_0().top_0().bottom_0().w(px(2.0)).bg(t.accent))
                    })
                    .when(!on, |s| s.hover(|s| s.bg(t.hover)))
                    .child(icon(glyph, 16.0, if on { t.accent } else { t.text_muted }))
                    .when(!small, |s| s.child(*name))
                    .on_click(cx.listener(move |p, _, _, cx| {
                        if !on {
                            p.say(format!("{name} is not part of this trial."), false);
                            cx.notify();
                        }
                    }))
            }))
    }

    fn head(&self, t: &Pd, cx: &Context<Self>) -> impl IntoElement + use<> {
        let up = format::duration(self.data.read(cx).live.system.uptime_secs);
        h_flex()
            .mb(px(16.0))
            .child(
                v_flex()
                    .flex_1()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(18.0))
                            .line_height(relative(1.2))
                            .font_weight(STRONG)
                            .child("Dashboard"),
                    )
                    .child(div().text_size(px(12.0)).text_color(t.text_subtle).child(format!("up {up}"))),
            )
            .child(
                button("open-processes", Look::Outlined, true, t)
                    .child(icon("processes", 16.0, t.text))
                    .child("Open Processes"),
            )
    }

    /// "Is this normal?": what is unusual for this time of the week; one quiet line when nothing is.
    fn normal(&self, t: &Pd, cx: &Context<Self>) -> impl IntoElement + use<> {
        let data = self.data.read(cx);
        let rows = data.unusual().into_iter().enumerate().map(|(i, (b, strong))| {
            let name = if b.subject == "System" {
                b.label.clone()
            } else {
                format!("{} {}", b.subject, b.label)
            };
            h_flex()
                .h(px(36.0))
                .gap(px(12.0))
                .text_size(px(12.0))
                .when(i > 0, |r| r.border_t_1().border_color(t.hairline))
                .child(
                    div()
                        .size(px(8.0))
                        .flex_none()
                        .rounded(px(4.0))
                        .bg(if strong { t.warning } else { t.accent_fill }),
                )
                .child(div().flex_1().min_w_0().child(format!("{name}: {}", b.judgement.phrase)))
                .child(
                    div()
                        .text_color(t.text_subtle)
                        .child(format!("{} now · usually {}", b.current, b.judgement.usual)),
                )
        });
        let rows: Vec<_> = rows.collect();
        let calm = rows.is_empty();
        v_flex()
            .mb(px(12.0))
            .px(px(16.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.surface_1)
            .child(
                h_flex()
                    .h(px(44.0))
                    .gap(px(12.0))
                    .child(icon("trend", 18.0, t.text_subtle))
                    .child(div().font_weight(STRONG).child("Is this normal?"))
                    .when(calm, |r| {
                        r.child(
                            div()
                                .text_color(t.text_subtle)
                                .child("Everything looks usual for this time of the week"),
                        )
                    }),
            )
            .when(!calm, |c| {
                c.child(v_flex().pb(px(8.0)).border_t_1().border_color(t.hairline).children(rows))
            })
    }

    fn status(&self, t: &Pd) -> impl IntoElement + use<> {
        h_flex()
            .h(px(25.0))
            .flex_none()
            .justify_end()
            .gap(px(6.0))
            .px(px(8.0))
            .bg(t.surface_1)
            .border_t_1()
            .border_color(t.hairline)
            .text_size(px(12.0))
            .text_color(t.text_muted)
            .child(icon("list", 13.0, t.text_muted))
            .child(div().mr(px(8.0)).text_color(t.text).child("Jobs"))
            .child(icon("bell", 13.0, t.text_muted))
            .child(div().size(px(8.0)).rounded(px(4.0)).bg(t.success))
            .child("Monitoring")
    }

    pub fn title_of(&self, w: &DashboardWidget, cx: &gpui::App) -> String {
        use DashboardKind::*;
        let name = self.data.read(cx).metric_title(&w.metric);
        match w.kind {
            Graph | BigNumber | Bars | Ring | Heatmap => name,
            TopProcesses => {
                let acronym = name.chars().take_while(|c| c.is_ascii_uppercase()).count() >= 2;
                format!("Top apps by {}", if acronym { name } else { name.to_lowercase() })
            }
            kind => board::kind_info(kind).map_or(String::new(), |k| k.title.to_string()),
        }
    }

    /// The state of every tile, by its place in the layout: what a test and the picture test read.
    pub fn states(&self, cx: &gpui::App) -> Vec<(PlacementId, TileState)> {
        let data = self.data.read(cx);
        self.layout
            .layout()
            .placements
            .iter()
            .map(|p| (p.id.clone(), data.state(p.widget.kind)))
            .collect()
    }
}

/// Whether a kind has a metric to choose.
pub fn has_options(data: &Data, kind: DashboardKind) -> bool {
    data.metrics_of(kind).len() > 1
}

pub fn same_metric(a: &Metric, b: &Metric) -> bool {
    a == b
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = dyno(cx);
        let width = self.board_width(window.viewport_size().width.into());
        let board = self.board(width, &t, window, cx);
        v_flex()
            .id("dyno")
            .debug_selector(|| "dyno".into())
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .bg(t.bg)
            .text_color(t.text)
            .text_size(px(13.0))
            .line_height(relative(1.45))
            .on_key_down(cx.listener(Self::key))
            .child(
                TitleBar::new()
                    .h(px(41.0))
                    .bg(t.surface_1)
                    .border_b_1()
                    .border_color(t.hairline)
                    .child(
                        h_flex()
                            .gap(px(4.0))
                            .child(
                                icon_button("sidebar", "sidebar", "Show or hide the sidebar's names", &t).on_click(cx.listener(
                                    |p, _, _, cx| {
                                        p.small_sidebar = !p.small_sidebar;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(div().font_weight(STRONG).child("Dyno")),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_start()
                    .child(self.sidebar(&t, cx))
                    .child(
                        div()
                            .id("dyno-main")
                            .debug_selector(|| "dyno-main".into())
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                v_flex()
                                    .w_full()
                                    .max_w(px(WIDEST))
                                    .mx_auto()
                                    .pt(px(PAD))
                                    .px(px(PAD))
                                    .pb(px(40.0))
                                    .child(self.head(&t, cx))
                                    .child(self.normal(&t, cx))
                                    .child(board),
                            ),
                    ),
            )
            .child(self.status(&t))
            .children(self.sheet_view(&t, cx))
    }
}
