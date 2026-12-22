//! A live table of 50 million rows: follow and stop following, a filter that looks at every row, a jump, a selected range and the
//! details of a row. Only the rows in the view are made and drawn.

pub mod matches;
pub mod rows;
pub mod scroll;

use crate::dyno::controls::{Look, STRONG, button, check};
use crate::theme::{MONO, Pd, pd};
use gpui::{
    AnyElement, AppContext, Bounds, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, ScrollEvent, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, canvas, div, prelude::FluentBuilder, px, relative,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use matches::{Filter, Matches};
use rows::{Level, PER_SECOND, Row, STORED, row};
use scroll::Scroll;
use std::cell::Cell;
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const ROW: f32 = 24.0;
const TICK: Duration = Duration::from_millis(100);
const BAR: f32 = 12.0;
const DETAILS: f32 = 340.0;
/// What stands above and below the rows: title bar, toolbar, column names, status bar.
const AROUND: f32 = 41.0 + 44.0 + 28.0 + 25.0;
/// Rows that one step of the filter looks at; a Cancel waits for one step at the most.
const STEP: u64 = 250_000;

pub struct Events {
    /// All rows there are.
    pub total: u64,
    /// The rows a filter keeps; `None` shows all.
    pub matches: Option<Matches>,
    pub scroll: Scroll,
    /// New rows arrive.
    pub live: bool,
    /// The view stays at the newest row.
    pub follow: bool,
    /// How many rows there were when the view stopped following.
    left_at: u64,
    /// The selected rows by number: where the range began, and the row with the focus.
    pub selected: Option<(u64, u64)>,
    pub said: Option<SharedString>,
    filter: Filter,
    pub filter_input: Entity<InputState>,
    pub jump_input: Entity<InputState>,
    scan: Option<Task<()>>,
    /// The pointer's distance from the thumb's top while it is dragged.
    thumb: Option<f64>,
    track: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    _ticks: Task<()>,
    _inputs: [Subscription; 2],
}

/// `50,000,000`.
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// How many parts of a filter run at once: a third of the processors, so that the rest of the machine stays quick.
fn side_by_side() -> u64 {
    std::thread::available_parallelism().map_or(1, |n| n.get() as u64 / 3).clamp(1, 8)
}

impl Events {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |hint: &str| cx.new(|cx| InputState::new(window, cx).placeholder(hint.to_string()));
        let (filter_input, jump_input) = (input("Filter: all words must match"), input("Go to row"));
        let on_filter = cx.subscribe(&filter_input, |p, input, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                let text = input.read(cx).value();
                p.set_filter(&text, cx);
            }
        });
        let on_jump = cx.subscribe(&jump_input, |p, input, e: &InputEvent, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) {
                let text = input.read(cx).value();
                p.jump(&text, cx);
            }
        });
        let ticks = cx.spawn(async move |page, cx| {
            let mut last = cx.background_executor().now();
            // Parts of a row that a tick was too short for.
            let mut owed = 0.0;
            loop {
                cx.background_executor().timer(TICK).await;
                let now = cx.background_executor().now();
                owed += (now - last).as_secs_f64() * PER_SECOND as f64;
                last = now;
                let rows = owed as u64;
                owed -= rows as f64;
                if page
                    .update(cx, |p, cx| {
                        if p.live {
                            p.arrive(rows, cx)
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            total: 0,
            matches: None,
            scroll: Scroll::new(ROW.into()),
            live: true,
            follow: true,
            left_at: 0,
            selected: None,
            said: None,
            filter: Filter::default(),
            filter_input,
            jump_input,
            scan: None,
            thumb: None,
            track: Rc::default(),
            focus,
            _ticks: ticks,
            _inputs: [on_filter, on_jump],
        };
        this.set_rows(STORED);
        this
    }

    /// Starts over with this many rows.
    pub fn set_rows(&mut self, total: u64) {
        (self.total, self.left_at) = (total, total);
        self.settle();
    }

    /// The rows the list has now.
    pub fn count(&self) -> u64 {
        self.matches.as_ref().map_or(self.total, |m| m.count)
    }

    /// The row at a place of the list.
    pub fn at(&self, place: u64) -> Option<Row> {
        match &self.matches {
            None => (place < self.total).then(|| row(place)),
            Some(m) => m.row_at(place).map(row),
        }
    }

    /// The place of a row, or of the next one the filter keeps.
    fn place_of(&self, number: u64) -> u64 {
        self.matches
            .as_ref()
            .map_or(number, |m| m.place_of(number))
            .min(self.count().saturating_sub(1))
    }

    /// After the rows changed: a view that follows goes to the newest, any other one stays on its rows.
    fn settle(&mut self) {
        self.scroll.count = self.count();
        let top = if self.follow { self.scroll.most() } else { self.scroll.top };
        self.scroll.to(top);
    }

    /// After the user moved the view: at the newest row it follows, anywhere else it does not.
    fn moved(&mut self, cx: &mut Context<Self>) {
        let follow = self.scroll.at_end();
        if self.follow && !follow {
            self.left_at = self.total;
        }
        self.follow = follow;
        cx.notify();
    }

    fn arrive(&mut self, rows: u64, cx: &mut Context<Self>) {
        let from = self.total;
        self.total += rows;
        // A filter that still looks at older rows comes to these by itself.
        if let Some(m) = self.matches.as_mut().filter(|m| m.seen == from) {
            m.add(&self.filter.scan(from..from + rows));
        }
        self.settle();
        cx.notify();
    }

    /// The part of the rows the filter has looked at, while it is not done.
    pub fn progress(&self) -> Option<f64> {
        self.scan.as_ref()?;
        self.matches.as_ref().map(|m| m.seen as f64 / self.total.max(1) as f64)
    }

    pub fn set_filter(&mut self, text: &str, cx: &mut Context<Self>) {
        let filter = Filter::parse(text);
        if filter == self.filter {
            return;
        }
        self.filter = filter.clone();
        self.scan = None;
        self.matches = (!filter.is_empty()).then(Matches::default);
        if !self.follow {
            self.scroll.top = 0.0;
        }
        self.settle();
        cx.notify();
        if filter.is_empty() {
            return;
        }
        let started = Instant::now();
        self.scan = Some(cx.spawn(async move |page, cx| {
            loop {
                let Ok((seen, total)) = page.read_with(cx, |p, _| (p.matches.as_ref().map_or(p.total, |m| m.seen), p.total)) else {
                    return;
                };
                if seen >= total {
                    break;
                }
                let parts: Vec<_> = (0..side_by_side())
                    .map(|i| seen + i * STEP)
                    .take_while(|from| *from < total)
                    .map(|from| {
                        let filter = filter.clone();
                        cx.background_spawn(async move { filter.scan(from..(from + STEP).min(total)) })
                    })
                    .collect();
                for part in parts {
                    let kept = part.await;
                    let there = page.update(cx, |p, cx| {
                        if let Some(m) = &mut p.matches {
                            m.add(&kept);
                        }
                        p.settle();
                        cx.notify();
                    });
                    if there.is_err() {
                        return;
                    }
                }
            }
            // The page may have closed meanwhile.
            let _ = page.update(cx, |p, cx| {
                p.scan = None;
                log::info!("filter: {} of {} rows in {:?}", p.count(), p.total, started.elapsed());
                cx.notify();
            });
        }));
    }

    /// Stops the filter: all rows show again.
    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.set_filter("", cx);
    }

    /// Goes to a row by its number, counted from 1.
    pub fn jump(&mut self, text: &str, cx: &mut Context<Self>) {
        let digits: String = text.chars().filter(|c| !matches!(c, ',' | ' ' | '.')).collect();
        match digits.parse::<u64>().ok().filter(|n| (1..=self.total).contains(n)) {
            Some(n) if self.count() > 0 => {
                let place = self.place_of(n - 1);
                let found = self.at(place).map_or(n - 1, |r| r.number);
                self.selected = Some((found, found));
                self.scroll.centre(place);
                self.said = (found + 1 != n).then(|| format!("Row {} is hidden by the filter; this is the next one.", thousands(n)).into());
                self.moved(cx);
            }
            _ => {
                self.said = Some(format!("There is no row {text}. Rows go from 1 to {}.", thousands(self.total)).into());
                cx.notify();
            }
        }
    }

    pub fn newest(&mut self, cx: &mut Context<Self>) {
        self.scroll.to(self.scroll.most());
        self.moved(cx);
    }

    /// The selected rows, by number.
    pub fn range(&self) -> Option<RangeInclusive<u64>> {
        self.selected.map(|(a, b)| a.min(b)..=a.max(b))
    }

    /// Selects a row, or with `extend` everything from the first selected one to it.
    fn select(&mut self, number: u64, extend: bool, cx: &mut Context<Self>) {
        let from = self.selected.filter(|_| extend).map_or(number, |s| s.0);
        self.selected = Some((from, number));
        self.said = None;
        cx.notify();
    }

    fn wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.scroll.by(-f64::from(f32::from(e.delta.pixel_delta(window.line_height()).y)));
        self.moved(cx);
        cx.stop_propagation();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A key in one of the fields is the field's.
        if !self.focus.is_focused(window) || self.count() == 0 {
            return;
        }
        let page = ((self.scroll.view / self.scroll.row) as u64).saturating_sub(1).max(1);
        let last = self.count() - 1;
        let now = self.selected.map_or(self.scroll.visible().start, |s| self.place_of(s.1));
        let to = match e.keystroke.key.as_str() {
            "down" => now + 1,
            "up" => now.saturating_sub(1),
            "pagedown" => now + page,
            "pageup" => now.saturating_sub(page),
            "home" => 0,
            "end" => last,
            "escape" => {
                self.selected = None;
                return cx.notify();
            }
            _ => return,
        };
        let to = to.min(last);
        if let Some(r) = self.at(to) {
            self.select(r.number, e.keystroke.modifiers.shift, cx);
        }
        self.scroll.reveal(to);
        self.moved(cx);
        cx.stop_propagation();
    }

    fn row_view(&self, place: u64, r: &Row, t: &Pd, cx: &Context<Self>) -> Stateful<Div> {
        let number = r.number;
        let on = self.range().is_some_and(|s| s.contains(&number));
        let head = self.selected.is_some_and(|s| s.1 == number);
        let (word, colour) = match r.level {
            Level::Debug => ("Debug", t.text_subtle),
            Level::Info => ("Info", t.text_muted),
            Level::Warning => ("Warning", t.warning),
            Level::Error => ("Error", t.danger),
        };
        h_flex()
            .id(("row", number as usize))
            .debug_selector(move || format!("row-{number}"))
            .absolute()
            .left_0()
            .right_0()
            .top(px(self.scroll.y(place)))
            .h(px(ROW))
            .border_b_1()
            .border_color(t.hairline)
            .when(on, |d| d.bg(t.accent_tint()))
            .when(!on, |d| d.hover(|s| s.bg(t.hover)))
            .child(div().w(px(3.0)).h_full().when(head, |d| d.bg(t.accent)))
            .child(cell(110.0).font_family(MONO).text_color(t.text_subtle).child(thousands(number + 1)))
            .child(cell(190.0).font_family(MONO).text_color(t.text_muted).child(r.time()))
            .child(cell(80.0).text_color(colour).child(word))
            .child(cell(270.0).text_color(t.text_muted).child(r.instance))
            .child(div().flex_1().min_w_0().truncate().child(r.message()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, e: &MouseDownEvent, window, cx| {
                    p.focus.focus(window, cx);
                    p.select(number, e.modifiers.shift, cx);
                }),
            )
    }

    fn bar(&self, t: &Pd, cx: &Context<Self>) -> Option<AnyElement> {
        let (top, high) = self.scroll.thumb()?;
        let (track, page) = (self.track.clone(), cx.entity());
        let held = self.thumb.is_some();
        let hold = held.then(|| {
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let up = page.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase.capture() {
                            page.update(cx, |p, cx| {
                                if e.pressed_button.is_some() {
                                    p.drag_thumb(e.position.y, cx)
                                } else {
                                    p.thumb = None
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase.capture() {
                            up.update(cx, |p, cx| {
                                p.thumb = None;
                                cx.notify();
                            });
                        }
                    });
                },
            )
            .absolute()
        });
        Some(
            div()
                .id("events-bar")
                .debug_selector(|| "events-bar".into())
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(BAR))
                .bg(t.surface_1)
                .child(canvas(move |b, _, _| track.set(b), |_, _, _, _| {}).absolute().inset_0())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|p, e: &MouseDownEvent, _, cx| {
                        let y = f64::from(f32::from(e.position.y - p.track.get().top()));
                        let (top, high) = p.scroll.thumb().unwrap_or_default();
                        // On the thumb it is held where it was taken, beside it the thumb comes under the pointer.
                        p.thumb = Some(if (top..top + high).contains(&y) { y - top } else { high / 2.0 });
                        p.drag_thumb(e.position.y, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .debug_selector(|| "events-thumb".into())
                        .absolute()
                        .left(px(2.0))
                        .right(px(2.0))
                        .top(px(top as f32))
                        .h(px(high as f32))
                        .rounded(px(4.0))
                        .bg(if held { t.text_subtle } else { t.border_control }),
                )
                .children(hold)
                .into_any_element(),
        )
    }

    fn drag_thumb(&mut self, y: Pixels, cx: &mut Context<Self>) {
        if let Some(held) = self.thumb {
            self.scroll.thumb_to(f64::from(f32::from(y - self.track.get().top())) - held);
            self.moved(cx);
        }
    }

    fn details(&self, r: &Row, t: &Pd) -> impl IntoElement + use<> {
        let line = |name: &'static str, value: String| {
            v_flex()
                .child(div().text_size(px(12.0)).text_color(t.text_subtle).child(name))
                .child(div().child(value))
        };
        let range = self.range().map(|s| s.end() - s.start() + 1).filter(|n| *n > 1);
        v_flex()
            .debug_selector(|| "events-details".into())
            .w(px(DETAILS))
            .h_full()
            .flex_none()
            .overflow_hidden()
            .p(px(16.0))
            .gap(px(12.0))
            .bg(t.surface_1)
            .border_l_1()
            .border_color(t.hairline)
            .child(div().font_weight(STRONG).child(format!("Row {}", thousands(r.number + 1))))
            .child(line("Time", r.time()))
            .child(line("Level", format!("{:?}", r.level)))
            .child(line("Instance", r.instance.into()))
            .child(line("Message", r.message()))
            .children(range.map(|n| line("Selected", format!("{} rows, hidden ones included", thousands(n)))))
    }

    fn toolbar(&self, t: &Pd, cx: &Context<Self>) -> impl IntoElement + use<> {
        let new = self.total - self.left_at;
        h_flex()
            .h(px(44.0))
            .flex_none()
            .px(px(12.0))
            .gap(px(8.0))
            .border_b_1()
            .border_color(t.hairline)
            .child(
                div()
                    .debug_selector(|| "filter".into())
                    .w(px(420.0))
                    .child(Input::new(&self.filter_input).cleanable(true)),
            )
            .child(
                div()
                    .debug_selector(|| "jump".into())
                    .w(px(170.0))
                    .child(Input::new(&self.jump_input)),
            )
            .children(self.said.clone().map(|s| div().min_w_0().truncate().text_color(t.warning).child(s)))
            .child(div().flex_1())
            .when(!self.follow, |r| {
                r.child(
                    button("newest", Look::Filled, true, t)
                        .child(if new > 0 {
                            format!("{} new rows", thousands(new))
                        } else {
                            "Go to the newest".into()
                        })
                        .on_click(cx.listener(|p, _, _, cx| p.newest(cx))),
                )
            })
            .child(
                button("live", Look::Text, true, t)
                    .child(check(self.live, t))
                    .child("New rows arrive")
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.live = !p.live;
                        cx.notify();
                    })),
            )
    }

    fn status(&self, t: &Pd, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mut words = match &self.matches {
            None => format!("{} rows", thousands(self.total)),
            Some(m) => format!("{} of {} rows", thousands(m.count), thousands(self.total)),
        };
        let part = self.progress();
        if let Some(part) = part {
            words += &format!(" · looking at the rest, {:.0}%", (part * 100.0).floor());
        }
        h_flex()
            .h(px(25.0))
            .flex_none()
            .px(px(12.0))
            .gap(px(12.0))
            .bg(t.surface_1)
            .border_t_1()
            .border_color(t.hairline)
            .text_size(px(12.0))
            .text_color(t.text_muted)
            .child(words)
            .when(part.is_some(), |s| {
                s.child(
                    button("cancel-filter", Look::Text, true, t)
                        .h(px(20.0))
                        .child("Cancel")
                        .on_click(cx.listener(|p, _, w, cx| p.cancel(w, cx))),
                )
            })
            .child(div().flex_1())
            .child(if self.follow { "Following the newest row" } else { "Not following" })
    }
}

/// A cell of a row with a fixed width.
fn cell(width: f32) -> Div {
    div().w(px(width)).flex_none().px(px(8.0)).truncate()
}

impl Render for Events {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = pd(cx);
        let view = f64::from((f32::from(window.viewport_size().height) - AROUND).max(0.0));
        if view != self.scroll.view {
            self.scroll.view = view;
            self.settle();
        }
        let rows: Vec<_> = self.scroll.visible().filter_map(|p| Some((p, self.at(p)?))).collect();
        let details = self.selected.map(|s| row(s.1));
        v_flex()
            .id("events")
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
                    .child(div().font_weight(STRONG).child("Events")),
            )
            .child(self.toolbar(&t, cx))
            .child(
                h_flex()
                    .h(px(28.0))
                    .flex_none()
                    .pl(px(3.0))
                    .bg(t.surface_1)
                    .border_b_1()
                    .border_color(t.hairline)
                    .text_size(px(12.0))
                    .text_color(t.text_subtle)
                    .child(cell(110.0).child("Row"))
                    .child(cell(190.0).child("Time"))
                    .child(cell(80.0).child("Level"))
                    .child(cell(270.0).child("Instance"))
                    .child("Message"),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(
                        div()
                            .id("events-list")
                            .debug_selector(|| "events-list".into())
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_hidden()
                            .on_scroll(cx.listener(Self::wheel))
                            .children(rows.iter().map(|(place, r)| self.row_view(*place, r, &t, cx)))
                            .when(rows.is_empty(), |d| {
                                let words = if self.scan.is_some() {
                                    "No match yet"
                                } else {
                                    "No row has all of these words"
                                };
                                d.child(div().p(px(16.0)).text_color(t.text_muted).child(words))
                            })
                            .children(self.bar(&t, cx)),
                    )
                    .children(details.map(|r| self.details(&r, &t))),
            )
            .child(self.status(&t, cx))
    }
}
