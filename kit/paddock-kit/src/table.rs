//! A table of any length: 50 million rows scroll like 50. Only the rows in view are made. The rows stay the program's: it says how many there
//! are, what stands in them and in which order; the table scrolls, selects, copies, folds and lets the person choose the columns.

mod columns;
mod scroll;

pub use columns::{Column, Order, PAD, Width, fit, side_by_side};
pub use scroll::{Scroll, THUMB};

use crate::button::{Button, Kind, focus_ring};
use crate::menu::{self, At, Entry};
use crate::number::Region;
use crate::press::{Clicks, counts};
use crate::text::t;
use crate::theme::{Contrast, TextSize, Theme};
use crate::tip::{tip, whole};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AvailableSpace, Axis, Bounds, ClickEvent, ClipboardItem, Context, Div, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, Point, Render, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point, px, size,
};
use gpui_kit::component::{Icon, IconName, input};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::ops::{Range, RangeInclusive};
use std::rc::Rc;

/// The most rows that are copied at once: about what another program still takes in one piece.
pub const COPY_MOST: u64 = 10_000;
/// The height of the titles.
const HEAD: f32 = 28.0;
/// The width of the scroll bar.
const BAR: f32 = 12.0;
/// The room for the button that opens a row's menu, and for the one that chooses the columns.
const MORE: f32 = 28.0;

/// Where a row stands in a tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Branch {
    /// How deep: 0 for the top.
    pub level: usize,
    /// Whether its children show; `None` when it has none.
    pub open: Option<bool>,
    /// It is a heading: its first cell takes the whole row, and it has no menu.
    pub heading: bool,
}

/// What a table sorts by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    /// The column.
    pub column: &'static str,
    /// The order.
    pub order: Order,
}

/// The rows of a table, in the order in which they show. A row is asked for whenever it comes into view, so an answer has to be quick.
pub trait Rows: Sized + 'static {
    /// What a row is known by, wherever it moves to.
    type Key: Clone + PartialEq + 'static;
    /// Whether a row can have a menu.
    const MENU: bool = false;

    /// How many there are.
    fn count(&self) -> u64;
    /// The row at a place.
    fn key(&self, place: u64) -> Option<Self::Key>;
    /// Where a row is now.
    fn place(&self, key: &Self::Key) -> Option<u64>;
    /// What stands in a cell; this is also what is copied.
    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString;
    /// A cell that is more than its text.
    fn cell(&self, _place: u64, _column: &'static str, _window: &mut Window, _cx: &mut App) -> Option<AnyElement> {
        None
    }
    /// The person chose an order.
    fn sort(&mut self, _by: Sort, _cx: &mut App) {}
    /// The row's place in a tree, when the rows are one.
    fn branch(&self, _place: u64) -> Option<Branch> {
        None
    }
    /// The person opens or folds a row.
    fn toggle(&mut self, _place: u64, _cx: &mut App) {}
    /// What can be done with a row. A menu without entries doesn't open. It stays open while the rows change, so an entry keeps the key and
    /// never a place.
    fn menu(&self, _key: &Self::Key, _cx: &App) -> Vec<Entry> {
        Vec::new()
    }
}

/// What the program may want to know.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<K> {
    /// Another row has the selection.
    Selected(K),
    /// A row was double-clicked, or Enter or Space was pressed on it.
    Opened(K),
    /// Another order was chosen; the rows know it already.
    Sorted(Sort),
    /// Columns were hidden or shown: [`Table::hidden`] says which, to be kept.
    Columns,
    /// "Try again" was clicked.
    Retry,
}

/// What a table shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum State {
    /// Its rows.
    #[default]
    Ready,
    /// That the rows are on their way.
    Loading,
    /// Why there are none, and "Try again".
    Failed(SharedString),
}

/// The table.
pub struct Table<R: Rows> {
    rows: R,
    columns: Vec<Column>,
    /// What the person chose, once they did.
    hidden: Option<BTreeSet<&'static str>>,
    sort: Option<Sort>,
    state: State,
    empty: SharedString,
    row: Option<Pixels>,
    ranges: bool,
    follows: bool,
    following: bool,
    holds: bool,
    scroll: Scroll,
    /// It can be wider than its view.
    sideways: bool,
    /// The place across: the columns are one piece, as long as they are wide together.
    across: Scroll,
    /// The selected row goes to the middle as soon as the height of the view is known.
    centres: bool,
    /// Where the selection began, and the row with the focus.
    selected: Option<(R::Key, R::Key)>,
    /// Shown below the rows until the next thing the person does.
    said: Option<SharedString>,
    /// The thumb that is held, and the pointer's distance from its beginning.
    thumb: Option<(Axis, f64)>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    menu: menu::Open,
    focus: FocusHandle,
    /// The rows in view, each with a number that it keeps while it is there, wherever it moves to.
    known: RefCell<Known<R::Key>>,
}

impl<R: Rows> EventEmitter<Event<R::Key>> for Table<R> {}

struct Known<K> {
    rows: Vec<(K, u64)>,
    next: u64,
}

impl<K> Default for Known<K> {
    fn default() -> Self {
        Self { rows: Vec::new(), next: 0 }
    }
}

impl<K: Clone + PartialEq> Known<K> {
    /// The numbers of the rows in view. What stands in a row is known by them, and so is a press on it.
    fn number(&mut self, now: impl Iterator<Item = Option<K>>) -> Vec<Option<u64>> {
        let mut rows = Vec::new();
        let mut number = |key: K| {
            let known = self.rows.iter().find(|(k, _)| *k == key).map(|(_, number)| *number);
            let number = known.unwrap_or_else(|| {
                self.next += 1;
                self.next
            });
            rows.push((key, number));
            number
        };
        let numbers = now.map(|key| key.map(&mut number)).collect();
        self.rows = rows;
        numbers
    }
}

impl<R: Rows> Focusable for Table<R> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<R: Rows> Table<R> {
    /// A table of these rows. It fills the room that it gets.
    pub fn new(rows: R, columns: Vec<Column>, cx: &mut Context<Self>) -> Self {
        Self {
            rows,
            columns,
            hidden: None,
            sort: None,
            state: State::Ready,
            empty: t("table-empty"),
            row: None,
            ranges: false,
            follows: false,
            following: false,
            holds: false,
            scroll: Scroll::new(1.0),
            sideways: false,
            across: Scroll {
                count: 1,
                ..Scroll::new(1.0)
            },
            selected: None,
            centres: false,
            said: None,
            thumb: None,
            bounds: Rc::default(),
            menu: None,
            focus: cx.focus_handle().tab_stop(true),
            known: RefCell::default(),
        }
    }

    /// Several rows can be selected and copied. For rows that keep their order: others move in and out of what is selected.
    pub fn ranges(mut self) -> Self {
        self.ranges = true;
        self
    }

    /// The view stays at the last row while new ones come, until the person scrolls away from it.
    pub fn follow(mut self) -> Self {
        (self.follows, self.following) = (true, true);
        self
    }

    /// The rows in view stay where they are when others come or go above them. For rows that keep their order, such as the lines of a log: in
    /// a list that sorts itself again the view would run after one row. At the top new rows come into view, unless the table follows its
    /// last row.
    pub fn hold(mut self) -> Self {
        self.holds = true;
        self
    }

    /// Every column keeps its width. When they don't all fit, the table scrolls sideways, and none goes away.
    pub fn sideways(mut self) -> Self {
        self.sideways = true;
        self
    }

    /// Rows of this height, whatever the density is.
    pub fn row_height(mut self, height: Pixels) -> Self {
        self.row = Some(height);
        self
    }

    /// What it says without rows.
    pub fn empty(mut self, text: impl Into<SharedString>) -> Self {
        self.empty = text.into();
        self
    }

    /// The order in which the rows are; the title of the column shows it.
    pub fn sorted(mut self, by: Sort) -> Self {
        self.sort = Some(by);
        self
    }

    /// The columns that the person hid at another time.
    pub fn with_hidden(mut self, ids: &[String]) -> Self {
        self.hidden = Some(self.columns.iter().map(|c| c.id).filter(|id| ids.iter().any(|i| i == id)).collect());
        self
    }

    /// The columns that the person hid, once they chose any.
    pub fn hidden(&self) -> Option<Vec<&'static str>> {
        self.hidden.as_ref().map(|h| h.iter().copied().collect())
    }

    /// The rows.
    pub fn rows(&self) -> &R {
        &self.rows
    }

    /// Changes the rows. A view that follows goes to the last one, one that holds keeps its rows, any other keeps its distance from the top.
    pub fn change<T>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut R) -> T) -> T {
        let held = self.held();
        let result = f(&mut self.rows);
        self.keep(&held);
        self.settle();
        cx.notify();
        result
    }

    /// Shows the rows, that they are on their way, or why there are none.
    pub fn set_state(&mut self, state: State, cx: &mut Context<Self>) {
        self.state = state;
        cx.notify();
    }

    /// The row with the selection; the last one that was chosen, if there are several.
    pub fn selected(&self) -> Option<&R::Key> {
        self.selected.as_ref().map(|s| &s.1)
    }

    /// The places of the selected rows, when both ends are among the rows now.
    pub fn range(&self) -> Option<RangeInclusive<u64>> {
        let (from, to) = self.selected.as_ref()?;
        let (from, to) = (self.rows.place(from)?, self.rows.place(to)?);
        Some(from.min(to)..=from.max(to))
    }

    /// Selects a row and shows it in the middle, or nothing.
    pub fn select(&mut self, key: Option<R::Key>, cx: &mut Context<Self>) {
        if let Some(place) = key.as_ref().and_then(|k| self.rows.place(k)) {
            self.settle();
            self.scroll.centre(place);
            self.moved(cx);
            self.centres = self.scroll.view == 0.0;
        }
        self.selected = key.map(|k| (k.clone(), k));
        cx.notify();
    }

    /// Goes to the last row; a table that follows does so again.
    pub fn to_end(&mut self, cx: &mut Context<Self>) {
        self.scroll.to(self.scroll.most());
        self.moved(cx);
    }

    /// Whether the view stays at the last row.
    pub fn is_following(&self) -> bool {
        self.following
    }

    /// The height that shows all rows, for a table on a page that scrolls itself.
    pub fn whole_height(&self, cx: &App) -> Pixels {
        px(HEAD + self.below()) + self.row_pixels(cx) * self.rows.count().max(1) as f32
    }

    fn row_pixels(&self, cx: &App) -> Pixels {
        self.row.unwrap_or(Theme::get(cx).density.row_height)
    }

    /// The rows in view that are to stay there, with their places.
    fn held(&self) -> Vec<(u64, R::Key)> {
        let at_top = self.scroll.top == 0.0 && !self.follows;
        if !self.holds || self.following || at_top {
            return Vec::new();
        }
        self.scroll
            .visible()
            .filter_map(|place| Some((place, self.rows.key(place)?)))
            .collect()
    }

    /// Moves the view with the first of these rows that is still there.
    fn keep(&mut self, held: &[(u64, R::Key)]) {
        if let Some((before, now)) = held.iter().find_map(|(before, key)| Some((*before, self.rows.place(key)?))) {
            self.scroll.top += (now as f64 - before as f64) * self.scroll.row;
        }
    }

    /// After the rows or the view changed.
    fn settle(&mut self) {
        self.scroll.count = self.rows.count();
        self.scroll.to(if self.following { self.scroll.most() } else { self.scroll.top });
    }

    /// After the person moved the view.
    fn moved(&mut self, cx: &mut Context<Self>) {
        self.following = self.follows && self.scroll.at_end();
        self.said = None;
        cx.notify();
    }

    /// Selects the row at a place, or with `extend` all from where the selection began to it.
    fn choose(&mut self, place: u64, extend: bool, cx: &mut Context<Self>) {
        let Some(key) = self.rows.key(place) else { return };
        let from = self.selected.take().filter(|_| extend && self.ranges).map_or(key.clone(), |s| s.0);
        self.selected = Some((from, key.clone()));
        self.said = None;
        cx.emit(Event::Selected(key));
        cx.notify();
    }

    fn wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let delta = e.delta.pixel_delta(window.line_height());
        let (x, y) = (f64::from(f32::from(delta.x)), f64::from(f32::from(delta.y)));
        // A hand on a trackpad never moves quite straight: only the larger part counts. A mouse has one wheel, and Shift turns it.
        let is_across = self.sideways && (x.abs() > y.abs() || e.modifiers.shift);
        let (scroll, by) = match is_across {
            true => (&mut self.across, if x == 0.0 { y } else { x }),
            false => (&mut self.scroll, y),
        };
        let before = scroll.top;
        scroll.by(-by);
        // At its end the wheel moves the page around it.
        if scroll.top != before {
            self.moved(cx);
            cx.stop_propagation();
        }
    }

    /// Shows the next column whole that is cut off or hidden on this side.
    fn next_column(&mut self, is_right: bool) {
        let mut edges = Vec::new();
        let mut from = 0.0;
        for (_, width) in self.fitted() {
            edges.push((from, from + f64::from(width)));
            from += f64::from(width);
        }
        let (left, right) = (self.across.top, self.across.top + self.across.view);
        if is_right {
            if let Some((from, to)) = edges.iter().find(|(_, to)| *to > right + 0.5) {
                // One that is wider than the view begins at its left edge. A second time it goes on to its end.
                self.across.to(if *from > left + 0.5 {
                    from.min(to - self.across.view)
                } else {
                    to - self.across.view
                });
            }
        } else if let Some((from, _)) = edges.iter().rev().find(|(from, _)| *from < left - 0.5) {
            self.across.to(*from);
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) || self.state != State::Ready || self.rows.count() == 0 {
            return;
        }
        let last = self.rows.count() - 1;
        let page = ((self.scroll.view / self.scroll.row) as u64).saturating_sub(1).max(1);
        let now = self.selected().and_then(|k| self.rows.place(k));
        // Without a selection a key counts from what is in view.
        let first = self.scroll.visible().start;
        let branch = now.and_then(|p| self.rows.branch(p));
        let (key, held) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        let command = held.secondary(cx);
        let to = match (key, now) {
            ("c", _) if command => return self.copy(cx),
            ("a", _) if command && self.ranges => {
                self.selected = self.rows.key(0).zip(self.rows.key(last));
                self.said = None;
                if let Some(key) = self.rows.key(last) {
                    cx.emit(Event::Selected(key));
                }
                return cx.notify();
            }
            _ if command || held.alt => return,
            ("down", now) => now.map_or(first, |p| p + 1),
            ("up", now) => now.map_or(first, |p| p.saturating_sub(1)),
            ("pagedown", now) => now.unwrap_or(first) + page,
            ("pageup", now) => now.unwrap_or(first).saturating_sub(page),
            ("home", _) => 0,
            ("end", _) => last,
            ("enter" | "space", Some(place)) => {
                if let Some(key) = self.rows.key(place) {
                    cx.emit(Event::Opened(key));
                }
                return cx.stop_propagation();
            }
            ("f10", Some(place)) if held.shift => {
                self.scroll.reveal(place);
                let y = HEAD + self.scroll.y(place + 1);
                return self.open_row_menu(place, self.bounds.get().origin + point(px(PAD), px(y)), window, cx);
            }
            ("left" | "right", _) if self.sideways && (held.shift || branch.is_none()) => {
                self.next_column(key == "right");
                self.moved(cx);
                return cx.stop_propagation();
            }
            ("right", Some(place)) => match branch.and_then(|b| b.open) {
                Some(false) => return self.fold(place, cx),
                Some(true) => place + 1,
                None => return,
            },
            ("left", Some(place)) => match branch {
                Some(Branch { open: Some(true), .. }) => return self.fold(place, cx),
                Some(b) if b.level > 0 => match (0..place).rev().find(|p| self.rows.branch(*p).is_some_and(|a| a.level < b.level)) {
                    Some(parent) => parent,
                    None => return,
                },
                _ => return,
            },
            _ => return,
        }
        .min(last);
        self.choose(to, held.shift, cx);
        self.scroll.reveal(to);
        self.moved(cx);
        cx.stop_propagation();
    }

    fn fold(&mut self, place: u64, cx: &mut Context<Self>) {
        self.rows.toggle(place, cx);
        self.settle();
        cx.notify();
        cx.stop_propagation();
    }

    /// Copies the selected rows with the columns that are shown, a tab between two cells.
    fn copy(&mut self, cx: &mut Context<Self>) {
        // Nobody sees the rows while they load or after a failure.
        let Some(range) = self.range().filter(|_| self.state == State::Ready) else {
            return;
        };
        let count = range.end() - range.start() + 1;
        if count > COPY_MOST {
            let number = |n: u64| Region::get(cx).number(n as f64, 0);
            let text = t("table-too-many")
                .replace("{most}", &number(COPY_MOST))
                .replace("{count}", &number(count));
            self.said = Some(text.into());
        } else {
            let shown = self.fitted();
            let line = |place| {
                let cells: Vec<_> = shown.iter().map(|(i, _)| self.text(place, self.columns[*i].id, cx)).collect();
                cells.join("\t")
            };
            cx.write_to_clipboard(ClipboardItem::new_string(range.map(line).collect::<Vec<_>>().join("\n")));
        }
        cx.notify();
        cx.stop_propagation();
    }

    /// The text of a cell on one line: a line break or a tab in it would tear the row, on the screen and in what is copied.
    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let text = self.rows.text(place, column, cx);
        if text.contains(char::is_control) {
            text.replace(char::is_control, " ").into()
        } else {
            text
        }
    }

    /// Whether this column is wanted.
    fn wanted(&self, column: &Column) -> bool {
        self.hidden.as_ref().map_or(!column.off, |h| !h.contains(column.id))
    }

    /// The columns that are shown, with their widths.
    fn fitted(&self) -> Vec<(usize, f32)> {
        let room = f32::from(self.bounds.get().size.width) - self.more() - BAR - PAD;
        let (wanted, room) = (|c: &Column| self.wanted(c), room.max(1.0));
        if self.sideways {
            side_by_side(&self.columns, wanted, room)
        } else {
            fit(&self.columns, wanted, room)
        }
    }

    /// The height of the scroll bar below the rows, when there is one.
    fn below(&self) -> f32 {
        if self.sideways && self.across.most() > 0.0 { BAR } else { 0.0 }
    }

    /// Which of these columns are in view, those that are cut included, and where the first of them begins in it.
    fn in_view(&self, shown: &[(usize, f32)]) -> (Range<usize>, f32) {
        if !self.sideways {
            return (0..shown.len(), 0.0);
        }
        let (left, right) = (self.across.top, self.across.top + self.across.view);
        let (mut first, mut begins, mut from) = (shown.len(), 0.0, 0.0);
        for (at, (_, width)) in shown.iter().enumerate() {
            let to = from + f64::from(*width);
            if to > left && first > at {
                (first, begins) = (at, (from - left) as f32);
            }
            if to >= right {
                return (first..at + 1, begins);
            }
            from = to;
        }
        (first..shown.len(), begins)
    }

    /// The cells of a row or the titles, in a table that scrolls sideways moved by this much and cut off at its edges.
    fn row_of(&self, cells: Vec<AnyElement>, begins: f32) -> Vec<AnyElement> {
        if !self.sideways {
            return cells;
        }
        let all = div().flex().items_center().h_full().ml(px(begins)).children(cells);
        vec![
            div()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .overflow_hidden()
                .child(all)
                .into_any_element(),
        ]
    }

    /// The room at the end of a row for the buttons that open a menu.
    fn more(&self) -> f32 {
        if R::MENU || self.columns.iter().any(|c| c.optional) {
            MORE
        } else {
            0.0
        }
    }

    fn open_menu(&mut self, entries: Vec<Entry>, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // The keys of the table act again after the menu, wherever the keyboard was before.
        self.focus.focus(window, cx);
        menu::open(entries, At::Point(at), None, |table: &mut Self| &mut table.menu, self, window, cx);
        cx.stop_propagation();
    }

    fn open_row_menu(&mut self, place: u64, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !R::MENU || self.rows.branch(place).is_some_and(|b| b.heading) {
            return;
        }
        let Some(key) = self.rows.key(place) else { return };
        if !self.range().is_some_and(|r| r.contains(&place)) {
            self.choose(place, false, cx);
        }
        self.open_menu(self.rows.menu(&key, cx), at, window, cx);
    }

    fn open_column_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let table = cx.weak_entity();
        let entries = self.columns.iter().filter(|c| c.optional).map(|c| {
            let (table, id) = (table.clone(), c.id);
            // A table that is gone has no columns to choose.
            Entry::new(c.title.clone(), move |_, cx| drop(table.update(cx, |t, cx| t.turn_column(id, cx)))).checked(self.wanted(c))
        });
        self.open_menu(entries.collect(), at, window, cx);
    }

    fn turn_column(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let mut hidden: BTreeSet<_> = self.columns.iter().filter(|c| !self.wanted(c)).map(|c| c.id).collect();
        if !hidden.remove(id) {
            hidden.insert(id);
        }
        self.hidden = Some(hidden);
        self.said = None;
        cx.emit(Event::Columns);
        cx.notify();
    }

    fn sort_by(&mut self, column: &'static str, first: Order, cx: &mut Context<Self>) {
        let order = self.sort.filter(|s| s.column == column).map_or(first, |s| s.order.turned());
        let by = Sort { column, order };
        self.sort = Some(by);
        self.said = None;
        self.change(cx, |_| {});
        self.rows.sort(by, cx);
        cx.emit(Event::Sorted(by));
    }

    /// Where the pointer is on a scroll bar.
    fn on_bar(&self, axis: Axis, at: Point<Pixels>) -> f64 {
        let from = self.bounds.get().origin;
        f64::from(match axis {
            Axis::Vertical => f32::from(at.y - from.y) - HEAD,
            Axis::Horizontal => f32::from(at.x - from.x) - PAD,
        })
    }

    fn along(&mut self, axis: Axis) -> &mut Scroll {
        match axis {
            Axis::Vertical => &mut self.scroll,
            Axis::Horizontal => &mut self.across,
        }
    }

    fn drag_thumb(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some((axis, held)) = self.thumb {
            let to = self.on_bar(axis, at) - held;
            self.along(axis).thumb_to(to);
            self.moved(cx);
        }
    }
}

/// How the table is drawn.
impl<R: Rows> Table<R> {
    /// All of the table in this room.
    fn draw(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.bounds.set(bounds);
        let row = f64::from(f32::from(self.row_pixels(cx)));
        // Another density keeps the same row at the top.
        self.scroll.top *= row / self.scroll.row;
        self.scroll.row = row;
        let (shown, below) = (self.fitted(), self.below());
        // A wider view or a column less can leave less to scroll.
        self.across.row = shown.iter().map(|(_, width)| f64::from(*width)).sum();
        // At least one pixel, as for the widths: without any, no column would be in view.
        self.across.view = f64::from((f32::from(bounds.size.width) - self.more() - BAR - PAD).max(1.0));
        self.across.to(self.across.top);
        if self.below() != below {
            // The page that gives it its whole height asked for that before this was known.
            let table = cx.weak_entity();
            window.defer(cx, move |_, cx| crate::if_there(table.update(cx, |_, cx| cx.notify())));
        }
        self.scroll.view = f64::from((f32::from(bounds.size.height) - HEAD - self.below()).max(0.0));
        self.settle();
        if self.centres && self.scroll.view > 0.0 {
            self.centres = false;
            if let Some(place) = self.selected().and_then(|key| self.rows.place(key)) {
                self.scroll.centre(place);
                self.following = self.follows && self.scroll.at_end();
            }
        }
        let body = match &self.state {
            State::Ready if self.scroll.count == 0 => self.in_the_middle(self.empty.clone(), None, cx),
            State::Ready => self.draw_rows(&shown, window, cx),
            State::Loading => self.draw_loading(&shown, cx),
            State::Failed(why) => {
                let again =
                    Button::new("table-retry", Kind::Ordinary, t("table-retry")).on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Retry)));
                self.in_the_middle(why.clone(), Some(again), cx)
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.draw_head(&shown, cx))
            .child(div().relative().flex_1().min_h(px(0.0)).w_full().overflow_hidden().child(body))
            .children((self.below() > 0.0).then(|| {
                let bar = self.draw_bar(Axis::Horizontal, cx);
                div().relative().flex_none().h(px(BAR)).w_full().children(bar)
            }))
            .into_any_element()
    }

    fn draw_head(&self, shown: &[(usize, f32)], cx: &Context<Self>) -> impl IntoElement + use<R> {
        let theme = Theme::get(cx);
        let c = theme.colors;
        let (seen, begins) = self.in_view(shown);
        let titles = shown[seen].iter().map(|(i, width)| {
            let column = &self.columns[*i];
            let (id, first) = (column.id, column.sorts);
            let order = self.sort.filter(|s| s.column == id).map(|s| s.order);
            let arrow = first.map(|first| {
                let icon = if order.unwrap_or(first) == Order::Up {
                    IconName::ArrowUp
                } else {
                    IconName::ArrowDown
                };
                // Room for the arrow stays free, so that a title doesn't move when it is chosen. In a number column the room is before the
                // title, which ends where its numbers end.
                div()
                    .flex_none()
                    .invisible()
                    .when(order.is_some(), |d| d.visible().debug_selector(move || format!("sorted-{id}")))
                    .child(Icon::new(icon).size(px(12.0)))
            });
            let (before, behind) = if column.number { (arrow, None) } else { (None, arrow) };
            cell(*width, column.number)
                .id(id)
                .debug_selector(move || format!("title-{id}"))
                .h_full()
                .gap(px(2.0))
                .when(order.is_some(), |d| d.text_color(c.text))
                .children(before)
                .child(div().min_w(px(0.0)).truncate().child(column.title.clone()))
                .children(behind)
                .when_some(first, |d, first| {
                    let sorts = cx.listener(move |table: &mut Self, _: &ClickEvent, _, cx| table.sort_by(id, first, cx));
                    d.cursor_pointer()
                        .hover(|s| s.text_color(c.text))
                        .clicks(format!("{order:?}"), sorts)
                })
                .when_some(column.about.clone(), |d, about| d.tooltip(tip(about)))
                .into_any_element()
        });
        let titles = self.row_of(titles.collect(), begins);
        let choose = self.columns.iter().any(|c| c.optional).then(|| {
            let opens = cx.listener(|table: &mut Self, e: &ClickEvent, window, cx| table.open_column_menu(e.position(), window, cx));
            more("table-columns", theme)
                .tooltip(tip(t("table-columns")))
                .clicks("columns", opens)
        });
        text(theme.text.label)
            .id("table-head")
            .debug_selector(|| "table-head".into())
            .flex()
            .flex_none()
            .items_center()
            .h(px(HEAD))
            .w_full()
            .pl(px(PAD))
            .pr(px(BAR))
            .bg(c.surface_2)
            // Inside the frame around a table, which doesn't cut its corners.
            .rounded_t(theme.radius.card - px(1.0))
            .border_b_1()
            .border_color(c.hairline)
            .text_color(c.text_muted)
            .font_weight(FontWeight::MEDIUM)
            .children(titles)
            .when(!self.sideways, |d| d.child(div().flex_1()))
            .children(choose)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|table, e: &MouseDownEvent, window, cx| table.open_column_menu(e.position, window, cx)),
            )
    }

    fn draw_rows(&self, shown: &[(usize, f32)], window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = *Theme::get(cx);
        let range = self.range();
        let head = self.selected().and_then(|k| self.rows.place(k));
        let numbers = self
            .known
            .borrow_mut()
            .number(self.scroll.visible().map(|place| self.rows.key(place)));
        let rows: Vec<_> = self
            .scroll
            .visible()
            .zip(numbers)
            .map(|(place, number)| {
                // Without a name it is known by its place only.
                let id = number.map_or(("place", place), |number| ("row", number));
                let on = range.as_ref().is_some_and(|r| r.contains(&place));
                self.draw_row((place, id), on, head == Some(place), shown, window, cx)
            })
            .collect();
        let said = self.said.clone().map(|said| {
            text(theme.text.label)
                .debug_selector(|| "table-said".into())
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .px(px(2.0 * PAD))
                .py(theme.space.s1)
                .bg(theme.colors.surface_3)
                .when(theme.look.contrast == Contrast::More, |d| {
                    d.border_t_1().border_color(theme.colors.border_strong)
                })
                .text_color(theme.colors.text)
                .child(said)
        });
        div()
            .id("table-rows")
            .debug_selector(|| "table-rows".into())
            .size_full()
            .on_scroll(cx.listener(Self::wheel))
            .children(rows)
            .children(said)
            .children(self.draw_bar(Axis::Vertical, cx))
            .into_any_element()
    }

    fn draw_row(
        &self,
        (place, id): (u64, (&'static str, u64)),
        on: bool,
        head: bool,
        shown: &[(usize, f32)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *Theme::get(cx);
        let c = theme.colors;
        let branch = self.rows.branch(place);
        let heading = branch.is_some_and(|b| b.heading);
        let row = self.row_pixels(cx);
        let (seen, begins) = self.in_view(shown);
        let mut cells = Vec::with_capacity(seen.len());
        for (at, (i, width)) in shown.iter().enumerate() {
            // A heading stays where it is.
            if !heading && !seen.contains(&at) {
                continue;
            }
            let column = &self.columns[*i];
            let weight = if at == 0 { FontWeight::MEDIUM } else { FontWeight::NORMAL };
            let lead = branch.filter(|_| at == 0);
            let before = lead.map_or(0.0, |b| f32::from(theme.layout.tree_indent) * (b.level + 1) as f32);
            let content = self.rows.cell(place, column.id, window, cx).unwrap_or_else(|| {
                let text = self.text(place, column.id, cx);
                let room = if heading { f32::INFINITY } else { width - 2.0 * PAD - before };
                words(("cell", *i), text, weight, room, &theme, window)
            });
            let sign = lead.map(|b| {
                let folds = cx.listener(move |table: &mut Self, _: &ClickEvent, _, cx| table.fold(place, cx));
                div()
                    .id("fold")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_end()
                    .h_full()
                    .w(px(before))
                    .pr(px(2.0))
                    .text_color(c.text_muted)
                    .when_some(b.open, |d, open| {
                        d.debug_selector(move || format!("fold-{place}"))
                            .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(14.0)))
                            // The row must not take it as its own click.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .clicks(format!("{:?}", b.open), folds)
                    })
            });
            cells.push(
                // The row and the column name what stands in the cell: two cells may draw the same sign, each with its own tooltip.
                cell(*width, column.number)
                    .id(column.id)
                    .when(heading, |d| d.w_auto().flex_1().min_w(px(0.0)))
                    .font_weight(weight)
                    .children(sign)
                    .child(content)
                    .into_any_element(),
            );
            if heading {
                break;
            }
        }
        let cells = if heading { cells } else { self.row_of(cells, begins) };
        let more = (R::MENU && !heading).then(|| {
            let opens =
                cx.listener(move |table: &mut Self, e: &ClickEvent, window, cx| table.open_row_menu(place, e.position(), window, cx));
            more("more", &theme)
                .debug_selector(move || format!("more-{place}"))
                // The row would select itself alone. The menu selects it, when it isn't selected yet.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .clicks("more", opens)
        });
        div()
            .id(id)
            .debug_selector(move || format!("row-{place}"))
            .absolute()
            .left_0()
            .right_0()
            .top(px(self.scroll.y(place)))
            .h(row)
            .flex()
            .items_center()
            .pl(px(PAD))
            .pr(px(BAR))
            .border_b_1()
            .border_color(c.hairline)
            .map(|d| if on { d.bg(theme.accent.tint) } else { d.hover(|s| s.bg(c.hover)) })
            .children(cells)
            .when(!heading && !self.sideways, |d| d.child(div().flex_1()))
            .children(more)
            .when(on, |d| {
                d.child(div().absolute().left_0().top_0().bottom_0().w(px(2.0)).bg(theme.accent.text))
            })
            .children(head.then(|| focus_ring(&self.focus, px(0.0), window, cx)).flatten())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |table, e: &MouseDownEvent, window, cx| {
                    // A row that has come under the pointer since the first click is neither chosen nor opened.
                    let row = format!("{} {id:?}", cx.entity_id());
                    if !counts(e, row, window, cx) {
                        return;
                    }
                    table.focus.focus(window, cx);
                    table.choose(place, e.modifiers.shift, cx);
                    if let Some(key) = table.rows.key(place).filter(|_| e.click_count == 2) {
                        cx.emit(Event::Opened(key));
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |table, e: &MouseDownEvent, window, cx| table.open_row_menu(place, e.position, window, cx)),
            )
            .into_any_element()
    }

    /// Grey bars where the rows will be.
    fn draw_loading(&self, shown: &[(usize, f32)], cx: &App) -> AnyElement {
        let theme = Theme::get(cx);
        let row = self.row_pixels(cx);
        let count = (self.scroll.view / self.scroll.row).ceil() as u64;
        let (seen, begins) = self.in_view(shown);
        let bars = (0..count).map(|place| {
            let cells = shown[seen.clone()].iter().map(|(i, width)| {
                // Not all of one length, so that it doesn't look like a grid.
                let part = [0.8, 0.55, 0.7][(place as usize + i) % 3];
                let bar = div().h(px(8.0)).w(px((width - 2.0 * PAD) * part)).rounded(theme.radius.tag);
                cell(*width, self.columns[*i].number)
                    .child(bar.bg(theme.colors.surface_2))
                    .into_any_element()
            });
            let cells = self.row_of(cells.collect(), begins);
            div().flex().items_center().h(row).pl(px(PAD)).children(cells)
        });
        div()
            .debug_selector(|| "table-loading".into())
            .size_full()
            .children(bars)
            .into_any_element()
    }

    fn in_the_middle(&self, words: SharedString, button: Option<Button>, cx: &App) -> AnyElement {
        let theme = Theme::get(cx);
        text(theme.text.body)
            .debug_selector(|| "table-message".into())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme.space.s3)
            .p(theme.space.s4)
            .text_color(theme.colors.text_muted)
            .child(words)
            .children(button)
            .into_any_element()
    }

    /// The scroll bar of one direction. It fills the edge of what holds it.
    fn draw_bar(&self, axis: Axis, cx: &Context<Self>) -> Option<impl IntoElement + use<R>> {
        let (scroll, name, thumb) = match axis {
            Axis::Vertical => (&self.scroll, "table-bar", "table-thumb"),
            Axis::Horizontal => (&self.across, "table-bar-below", "table-thumb-below"),
        };
        let (from, long) = scroll.thumb()?;
        let (from, long) = (px(from as f32), px(long as f32));
        let held = self.thumb.is_some_and(|(held, _)| held == axis);
        let table = cx.entity();
        // While the thumb is held, the pointer may leave the bar and the window.
        let hold = held.then(|| {
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let up = table.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase.capture() {
                            table.update(cx, |table, cx| match e.pressed_button {
                                Some(_) => table.drag_thumb(e.position, cx),
                                // The button was let go outside the window.
                                None => {
                                    table.thumb = None;
                                    cx.notify();
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase.capture() {
                            up.update(cx, |table, cx| {
                                table.thumb = None;
                                cx.notify();
                            });
                        }
                    });
                },
            )
            .absolute()
        });
        let quiet = Theme::get(cx).colors.text_subtle;
        let color = if held { quiet } else { quiet.opacity(0.45) };
        let mark = div()
            .debug_selector(move || thumb.into())
            .absolute()
            .rounded(px(3.0))
            .bg(color)
            .map(|d| match axis {
                Axis::Vertical => d.left(px(3.0)).right(px(3.0)).top(from).h(long),
                Axis::Horizontal => d.top(px(3.0)).bottom(px(3.0)).left(from).w(long),
            });
        Some(
            div()
                .id(name)
                .debug_selector(move || name.into())
                .absolute()
                .bottom_0()
                .map(|d| match axis {
                    Axis::Vertical => d.top_0().right_0().w(px(BAR)),
                    Axis::Horizontal => d.h_full().left(px(PAD)).w(px(scroll.view as f32)),
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |table, e: &MouseDownEvent, window, cx| {
                        table.focus.focus(window, cx);
                        let at = table.on_bar(axis, e.position);
                        let (from, long) = table.along(axis).thumb().unwrap_or_default();
                        // On the thumb it is held where it was taken; beside it the thumb comes under the pointer.
                        table.thumb = Some((axis, if (from..from + long).contains(&at) { at - from } else { long / 2.0 }));
                        table.drag_thumb(e.position, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(mark)
                .children(hold),
        )
    }
}

fn text(size: TextSize) -> Div {
    div().text_size(size.size).line_height(size.line)
}

/// A cell of this width.
fn cell(width: f32, number: bool) -> Div {
    div()
        .w(px(width))
        .flex()
        .flex_none()
        .items_center()
        .px(px(PAD))
        .overflow_hidden()
        .when(number, |d| d.justify_end())
}

/// The button with three points that opens a menu.
fn more(id: impl Into<gpui::ElementId>, theme: &Theme) -> gpui::Stateful<Div> {
    let c = theme.colors;
    let id = id.into();
    let name = id.to_string();
    div()
        .id(id)
        .debug_selector(move || name)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(MORE - 4.0))
        .rounded(theme.radius.control)
        .text_color(c.text_subtle)
        .hover(|s| s.bg(c.surface_3).text_color(c.text))
        .child(Icon::new(IconName::Ellipsis).size(px(14.0)))
}

/// The words of a cell. When they are cut, the tooltip has all of them.
fn words(id: impl Into<gpui::ElementId>, text: SharedString, weight: FontWeight, room: f32, theme: &Theme, window: &Window) -> AnyElement {
    let mut style = window.text_style();
    style.font_weight = weight;
    let line = window
        .text_system()
        .shape_line(text.clone(), theme.text.body.size, &[style.to_run(text.len())], None);
    let cut = f32::from(line.width()) > room;
    div()
        .id(id)
        .min_w(px(0.0))
        .truncate()
        .child(text.clone())
        .when(cut, |d| d.tooltip(whole(text)))
        .into_any_element()
}

impl<R: Rows> Render for Table<R> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let table = cx.entity();
        text(theme.text.body)
            .id("table")
            .debug_selector(|| "table".into())
            .size_full()
            .text_color(theme.colors.text)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|table, _: &input::Copy, _, cx| table.copy(cx)))
            .child(
                // The table is made here, where its size is known: which rows are in view depends on it.
                canvas(
                    move |bounds, window, cx| {
                        let mut all = table.update(cx, |table, cx| table.draw(bounds, window, cx));
                        let room = size(
                            AvailableSpace::Definite(bounds.size.width),
                            AvailableSpace::Definite(bounds.size.height),
                        );
                        all.prepaint_as_root(bounds.origin, room, window, cx);
                        all
                    },
                    |_, mut all, window, cx| all.paint(window, cx),
                )
                .size_full(),
            )
            .children(menu::shown(&self.menu))
    }
}
