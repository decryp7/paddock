//! A board: widgets that the person arranges, such as a program's dashboard.
//!
//! `paddock-widgets` decides everything about the arrangement: sizes, what moves out of the way, undo, presets, narrow forms, damaged files.
//! The board draws it and turns the pointer and the keyboard into its edits. A [`Keeper`] keeps the result.
//!
//! Only what is in view is drawn. [`InView`] says which widgets that are, so that a program fetches nothing for the others.

mod bar;
mod grid;
mod inside;
mod keeper;
mod menus;
mod pointer;
mod tile;
mod words;

pub use inside::{more_below, moves_first};
pub use keeper::Keeper;

use crate::state::Instead;
use crate::{drag, layout};
use futures::channel::oneshot;
use gpui::button::{Button, Kind};
use gpui::component::IconName;
use gpui::component::scroll::ScrollableElement;
use gpui::menu;
use gpui::prelude::FluentBuilder;
use gpui::press::steady;
use gpui::text::t;
use gpui::theme::Theme;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, EventEmitter, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Pixels, Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Task, Window, canvas, div, point,
    px, size,
};
use grid::Grid;
use jiff::tz::TimeZone;
use keeper::InLayout;
use paddock_widgets::{Catalogue, Cells, Edit, GridGesture, LayoutView, PlacementId, Rect, Stored, Widget, WidgetError, WidgetState};
use pointer::Drag;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tile::spot;
use words::Move;

/// Empty rows below the last widget while one is dragged.
const SPARE: u16 = 4;

/// What a [`Keeper`] gives: the arrangement with everything that can be done with it.
pub type View<C> = LayoutView<<C as Catalogue>::SurfaceId, <C as Catalogue>::Widget, <C as Catalogue>::Place, KindIn<C>>;

/// The kinds of a catalogue.
pub type KindIn<C> = <<C as Catalogue>::Widget as Widget>::Kind;

/// A widget with its options, as the catalogue of these tiles has it.
pub type WidgetOf<T> = <<T as Tiles>::Catalogue as Catalogue>::Widget;

/// The kind of such a widget.
pub type KindOf<T> = KindIn<<T as Tiles>::Catalogue>;

/// What the program brings: its catalogue, and what is in its widgets.
///
/// Call `notify` on the board when a value has changed.
pub trait Tiles: Sized + 'static {
    /// The kinds, their sizes and the arrangement at the start.
    type Catalogue: Catalogue<Place = Cells>;
    /// The value of a widget.
    type Value: Clone + 'static;
    /// What a button in a widget does.
    type Action: Clone + 'static;

    /// The icon of a kind.
    fn icon(&self, kind: KindOf<Self>) -> IconName;

    /// The title of this widget; `usual` is the title of its kind.
    fn title(&self, widget: &WidgetOf<Self>, usual: &str) -> SharedString {
        let _ = widget;
        usual.to_owned().into()
    }

    /// How this widget is now, `None` while nothing is known yet. Only asked for a widget in view.
    fn state(&self, id: &PlacementId, widget: &WidgetOf<Self>, cx: &App) -> Option<WidgetState<Self::Value, Self::Action>>;

    /// Draws the value of this widget. Give buttons with its state ([`WidgetState`]): one that is drawn here can be pressed by key while the
    /// person arranges the widgets.
    fn draw(&self, id: &PlacementId, widget: &WidgetOf<Self>, value: &Self::Value, window: &mut Window, cx: &mut App) -> AnyElement;

    /// Does what a button in a widget stands for.
    fn act(&mut self, action: Self::Action, window: &mut Window, cx: &mut Context<Board<Self>>);

    /// A new widget of this kind, with its usual options.
    fn fresh(&self, kind: KindOf<Self>) -> WidgetOf<Self>;

    /// Whether the person can choose something about a widget of this kind. Its menu then has "Options…", and the board emits [`Options`].
    fn has_options(&self, kind: KindOf<Self>) -> bool {
        let _ = kind;
        false
    }
}

/// These widgets are in view now, from the top. Fetch values for them and for no others.
///
/// It comes from drawing: while the page with the board isn't shown, nothing says so. The program knows that itself and stops fetching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InView(pub Vec<PlacementId>);

/// The person wants to choose the options of this widget. Send what they chose with [`Board::edit`] and [`Edit::Replace`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options(pub PlacementId);

/// On its way to another place.
#[derive(Clone, Copy)]
struct Spot {
    from: Point<Pixels>,
    to: Point<Pixels>,
    since: Instant,
}

impl Spot {
    /// Where it is now, and whether it has arrived.
    fn now(&self, now: Instant, takes: Duration) -> (Point<Pixels>, bool) {
        let part = now.saturating_duration_since(self.since).as_secs_f32() / takes.as_secs_f32();
        if self.from == self.to || part.is_nan() || part >= 1.0 {
            return (self.to, true);
        }
        // Fast at first, then slower.
        let left = (1.0 - part).powi(3);
        (self.to + (self.from - self.to) * left, false)
    }
}

/// What the board remembers of one widget while it is open.
struct Part {
    focus: FocusHandle,
    scroll: ScrollHandle,
    spot: Option<Spot>,
}

#[derive(Clone)]
struct Said {
    text: SharedString,
    /// Something was refused or went wrong.
    bad: bool,
}

/// Widgets that the person arranges.
pub struct Board<T: Tiles> {
    /// What the program brought.
    pub tiles: T,
    keeper: Rc<dyn Keeper<T::Catalogue>>,
    zone: TimeZone,
    view: Option<View<T::Catalogue>>,
    /// Why there is no view.
    trouble: Option<SharedString>,
    /// The number of the last question to the keeper. An answer to an earlier one doesn't count.
    asked: u64,
    /// An edit is on its way.
    busy: bool,
    /// Somebody else changed the arrangement in that time. The answer to the edit may be older than that, so it is asked for again.
    missed: bool,
    /// Who waits for what becomes of it.
    tells: Option<oneshot::Sender<Result<(), SharedString>>>,
    editing: bool,
    /// The window has room for the arrangement that can be changed.
    wide: bool,
    said: Option<Said>,
    /// How it will be when the person lets go, and until the keeper has answered.
    preview: Option<View<T::Catalogue>>,
    drag: Option<Drag>,
    menu: menu::Open,
    focus: FocusHandle,
    edit_focus: FocusHandle,
    parts: HashMap<PlacementId, Part>,
    scroll: ScrollHandle,
    body: Bounds<Pixels>,
    grid: Option<Grid>,
    /// The widget that the keyboard is in.
    entered: Option<PlacementId>,
    reveal: Option<PlacementId>,
    go_to: Option<PlacementId>,
    in_view: Vec<PlacementId>,
    /// The program draws the button "Edit layout" itself.
    edit_outside: bool,
}

impl<T: Tiles> EventEmitter<InView> for Board<T> {}
impl<T: Tiles> EventEmitter<Options> for Board<T> {}

impl<T: Tiles> Board<T> {
    /// A board whose arrangement is stored under this name with the windows and panels of the program. Only one board of a name may be open:
    /// of two, the one that closes last would store its own over the other's.
    pub fn kept(name: &str, tiles: T, cx: &mut Context<Self>) -> Self {
        let key = format!("board:{name}");
        let was = layout::get(&key, cx);
        let stored = match was.clone().map(serde_json::from_value::<Stored<T::Catalogue>>) {
            Some(Ok(stored)) => stored,
            Some(Err(e)) => {
                log::error!("{key}: {e}");
                Stored::default()
            }
            None => Stored::default(),
        };
        for note in stored.notes() {
            log::warn!("{key}: {}", note.message);
        }
        let first = stored.revision();
        let stored = Rc::new(RefCell::new(stored));
        let (weak, read, name) = (cx.weak_entity(), stored.clone(), key.clone());
        let now = move || {
            let stored = read.borrow();
            // Until the person changes something the file keeps what it had: another version may know a widget that this one doesn't.
            if stored.revision() == first {
                return was.clone();
            }
            serde_json::to_value(&*stored)
                .inspect_err(|e| log::error!("{name}: the arrangement can't be stored: {e}"))
                // conformance: dropped-error — said in the log above; without a value the file keeps what it had
                .ok()
        };
        let last = now.clone();
        layout::keep(&key, Rc::new(move |_| weak.upgrade().and_then(|_| now())), cx);
        cx.on_release(move |_, cx| {
            if let Some(value) = last() {
                layout::store(&key, value, cx);
            }
        })
        .detach();
        Self::new(InLayout(stored), tiles, cx)
    }

    /// A board whose arrangement the program keeps itself.
    pub fn new(keeper: impl Keeper<T::Catalogue>, tiles: T, cx: &mut Context<Self>) -> Self {
        let mut board = Self {
            tiles,
            keeper: Rc::new(keeper),
            zone: TimeZone::system(),
            view: None,
            trouble: None,
            asked: 0,
            busy: false,
            missed: false,
            tells: None,
            editing: false,
            wide: true,
            said: None,
            preview: None,
            drag: None,
            menu: None,
            focus: cx.focus_handle(),
            edit_focus: cx.focus_handle().tab_stop(true),
            parts: HashMap::new(),
            scroll: ScrollHandle::new(),
            body: Bounds::default(),
            grid: None,
            entered: None,
            reveal: None,
            go_to: None,
            in_view: Vec::new(),
            edit_outside: false,
        };
        board.reload(cx);
        board
    }

    /// Shows times in this time zone, not in the computer's.
    pub fn in_zone(mut self, zone: TimeZone) -> Self {
        self.zone = zone;
        self
    }

    /// The button "Edit layout" stands where the program puts [`Board::edit_button`], such as beside the title of the page.
    pub fn with_edit_outside(mut self) -> Self {
        self.edit_outside = true;
        self
    }

    /// Whether the person arranges the widgets now.
    pub fn is_editing(&self) -> bool {
        self.editing
    }

    /// The widget with this id.
    pub fn widget(&self, id: &PlacementId) -> Option<&WidgetOf<T>> {
        let placements = &self.view.as_ref()?.layout.placements;
        placements.iter().find(|p| &p.id == id).map(|p| &p.widget)
    }

    /// Asks the keeper for the arrangement again: call it when somebody else has changed it.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.missed = self.busy;
        if !self.busy {
            let read = self.keeper.clone().read(cx);
            self.ask(read, Self::got, cx);
        }
    }

    /// Changes the arrangement. While an earlier change is on its way this does nothing.
    pub fn edit(&mut self, edit: Edit<WidgetOf<T>>, cx: &mut Context<Self>) {
        if !self.busy {
            self.send(edit, false, cx);
        }
    }

    /// The same, and says what became of it: `Err` holds the reason in words. A dialog asks so and stays open until the change is stored.
    pub fn edit_or_why(&mut self, edit: Edit<WidgetOf<T>>, cx: &mut Context<Self>) -> Task<Result<(), SharedString>> {
        if self.busy || self.view.is_none() {
            return Task::ready(Err(self.trouble.clone().unwrap_or_else(|| t("board-busy"))));
        }
        let (tells, told) = oneshot::channel();
        self.tells = Some(tells);
        self.send(edit, false, cx);
        // Without an answer the board itself is gone, and the arrangement with it.
        cx.foreground_executor()
            .spawn(async move { told.await.unwrap_or_else(|_| Err(t("board-busy"))) })
    }

    /// The edit has ended.
    fn ended(&mut self, how: Result<(), SharedString>) {
        self.busy = false;
        if let Some(tells) = self.tells.take()
            && tells.send(how).is_err()
        {
            log::debug!("the dialog was closed before its change was stored");
        }
    }

    fn ask(
        &mut self,
        job: Task<Result<View<T::Catalogue>, WidgetError>>,
        then: impl FnOnce(&mut Self, Result<View<T::Catalogue>, WidgetError>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.asked += 1;
        let asked = self.asked;
        cx.spawn(async move |board, cx| {
            let answer = job.await;
            let told = board.update(cx, |board, cx| {
                if board.asked == asked {
                    then(board, answer, cx);
                    if board.missed && !board.busy {
                        board.reload(cx);
                    }
                    cx.notify();
                }
            });
            if told.is_err() {
                log::debug!("the board went before its keeper answered");
            }
        })
        .detach();
    }

    fn got(&mut self, answer: Result<View<T::Catalogue>, WidgetError>, _: &mut Context<Self>) {
        match answer {
            Ok(view) => {
                // What is dragged was looked up in the old arrangement.
                if self.view.as_ref().is_none_or(|old| old.revision != view.revision) {
                    self.cancel();
                }
                self.trouble = None;
                self.put(view);
            }
            Err(e) if self.view.is_some() => self.say(words::refused(&e, ""), true),
            Err(e) => self.trouble = Some(words::refused(&e, "")),
        }
    }

    fn send(&mut self, edit: Edit<WidgetOf<T>>, again: bool, cx: &mut Context<Self>) {
        let Some(view) = &self.view else { return };
        self.busy = true;
        let job = self.keeper.clone().edit(edit.clone(), view.revision, cx);
        self.ask(job, move |board, answer, cx| board.edited(edit, again, answer, cx), cx);
    }

    fn edited(&mut self, edit: Edit<WidgetOf<T>>, again: bool, answer: Result<View<T::Catalogue>, WidgetError>, cx: &mut Context<Self>) {
        self.preview = None;
        match answer {
            Ok(view) => {
                self.ended(Ok(()));
                self.cancel();
                let Some(old) = self.put(view) else { return };
                self.after(&edit, &old);
            }
            // Somebody else changed it. The person meant this widget, so it is tried once on the new arrangement.
            Err(WidgetError::Stale) if !again => {
                let read = self.keeper.clone().read(cx);
                let then = move |board: &mut Self, answer: Result<_, _>, cx: &mut Context<Self>| match answer {
                    Ok(view) => {
                        board.put(view);
                        board.send(edit, true, cx);
                    }
                    Err(e) => {
                        let why = words::refused(&e, "");
                        board.ended(Err(why.clone()));
                        board.say(why, true);
                    }
                };
                self.ask(read, then, cx);
            }
            Err(e) => {
                let title = about(&edit).map(|id| self.title(id)).unwrap_or_default();
                let why = words::refused(&e, &title);
                self.ended(Err(why.clone()));
                self.say(why, true);
                if e == WidgetError::Stale {
                    self.reload(cx);
                }
            }
        }
    }

    /// Says what an edit did and leads the keyboard there.
    fn after(&mut self, edit: &Edit<WidgetOf<T>>, old: &View<T::Catalogue>) {
        let Some(new) = &self.view else { return };
        let title = |id: &PlacementId| title(&self.tiles, new, id);
        let ids = |v: &View<T::Catalogue>| v.layout.placements.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        let preset = |id| new.builtin_presets.iter().chain(&new.layout.presets).find(|p| &p.id == id);
        let mut added = None;
        let said = match edit {
            Edit::Arrange { gesture } => {
                if !matches!(gesture, GridGesture::Place { .. }) {
                    self.reveal = Some(gesture.id().clone());
                }
                let before = rect_of(old, gesture.id());
                new.outcome.as_ref().map(|o| words::done(o, before, title))
            }
            Edit::Add { .. } => {
                let known = ids(old);
                added = ids(new).into_iter().find(|id| !known.contains(id));
                added.as_ref().map(|id| words::with(&t("board-added"), &title(id)))
            }
            Edit::Remove { id } => Some(words::with(&t("board-removed"), &self::title(&self.tiles, old, id))),
            Edit::Undo => Some(t("board-undone")),
            Edit::Redo => Some(t("board-redone")),
            Edit::ApplyPreset { id } => preset(id).map(|p| words::with(&t("board-applied"), &p.name)),
            Edit::SavePreset { name } => Some(words::with(&t("board-saved"), name.trim())),
            Edit::DeletePreset { id } => {
                let was = old.layout.presets.iter().find(|p| &p.id == id);
                was.map(|p| words::with(&t("board-preset-deleted"), &p.name))
            }
            Edit::ResetToDefaults => Some(t("board-reset-done")),
            _ => None,
        };
        self.said = said.map(|text| Said { text, bad: false });
        if let Some(id) = added {
            self.reveal = Some(id.clone());
            self.go_to = Some(id);
        }
    }

    /// Shows this arrangement from now on, and gives the one before.
    fn put(&mut self, view: View<T::Catalogue>) -> Option<View<T::Catalogue>> {
        let old = self.view.replace(view)?;
        self.follow(&old);
        Some(old)
    }

    /// Leads the keyboard on when the widget that it was in is gone: to the one that stood behind it, or the last.
    fn follow(&mut self, old: &View<T::Catalogue>) {
        let (Some(id), Some(new)) = (&self.entered, &self.view) else {
            return;
        };
        let (was, now) = (&old.layout.placements, &new.layout.placements);
        let there = |id: &PlacementId| now.iter().any(|p| &p.id == id);
        if there(id) {
            return;
        }
        let behind = was.iter().skip_while(|p| &p.id != id).skip(1);
        let next = behind.chain(now.last()).map(|p| &p.id).find(|id| there(id)).cloned();
        self.reveal.clone_from(&next);
        // Without a next one the board itself gets the keyboard: `gpui::focus`.
        self.go_to = next;
        self.entered = None;
    }

    fn say(&mut self, text: SharedString, bad: bool) {
        self.said = Some(Said { text, bad });
    }

    fn title(&self, id: &PlacementId) -> SharedString {
        self.view.as_ref().map(|view| title(&self.tiles, view, id)).unwrap_or_default()
    }

    fn can_edit(&self) -> bool {
        self.wide && self.view.as_ref().is_some_and(|v| v.editable && !v.arrangements.is_empty())
    }

    fn set_editing(&mut self, editing: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel();
        self.editing = editing && self.can_edit();
        self.said = None;
        if self.editing {
            // The button that was pressed is gone.
            self.go_to = self.placed(0).first().map(|(id, _)| id.clone());
        } else {
            self.edit_focus.focus(window, cx);
        }
        cx.notify();
    }

    /// The widgets of one arrangement as it is stored, from the top.
    fn placed(&self, arrangement: usize) -> Vec<(PlacementId, Rect)> {
        let found = self.view.as_ref().and_then(|v| v.arrangements.get(arrangement));
        found
            .map(|a| a.placements.iter().map(|p| (p.id.clone(), p.rect)).collect())
            .unwrap_or_default()
    }

    // The keyboard.

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, held) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        if !self.editing {
            return;
        }
        if key == "escape" {
            if self.drag.is_some() {
                self.cancel();
                cx.notify();
            } else {
                self.set_editing(false, window, cx);
            }
            return cx.stop_propagation();
        }
        if key == "z" && held.secondary(cx) {
            self.edit(if held.shift { Edit::Redo } else { Edit::Undo }, cx);
            return cx.stop_propagation();
        }
        // In a widget's own parts the keys are theirs.
        let Some(id) = self
            .parts
            .iter()
            .find(|(_, p)| p.focus.is_focused(window))
            .map(|(id, _)| id.clone())
        else {
            return;
        };
        if held.secondary(cx) || held.alt || held.control || self.drag.is_some() {
            return;
        }
        if matches!(key, "delete" | "backspace") {
            self.edit(Edit::Remove { id }, cx);
        } else if let Some(does) = Move::of_key(key, held.shift) {
            self.go(does, id, cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }

    fn go(&mut self, does: Move, id: PlacementId, cx: &mut Context<Self>) {
        let gesture = does.gesture(id.clone());
        if !self.works(does, &id)
            && let Some(Err(why)) = self.would(gesture.clone())
        {
            self.say(does.refused(&why, &self.title(&id)), true);
            return cx.notify();
        }
        self.edit(Edit::Arrange { gesture }, cx);
    }

    fn works(&self, does: Move, id: &PlacementId) -> bool {
        let moves = self.view.as_ref().and_then(|v| v.moves.iter().find(|m| &m.id == id));
        moves.is_some_and(|m| does.works(&m.moves))
    }

    // Drawing.

    /// The widgets, once the room for them is known: which arrangement fits and what is in view depends on it.
    fn draw(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.body = bounds;
        let theme = *Theme::get(cx);
        let wide = self
            .view
            .as_ref()
            .and_then(|v| v.arrangements.first())
            .is_some_and(|a| px(a.min_width.into()) <= bounds.size.width);
        if wide != self.wide {
            self.wide = wide;
            if !wide {
                self.cancel();
                (self.editing, self.said) = (false, None);
            }
            // The bar is drawn already.
            let board = cx.entity();
            window.defer(cx, move |_, cx| board.update(cx, |_, cx| cx.notify()));
        }
        let Some(view) = &self.view else { return div().into_any_element() };
        let fits = view.arrangements.iter().position(|a| px(a.min_width.into()) <= bounds.size.width);
        let which = fits.unwrap_or(view.arrangements.len().saturating_sub(1));
        let columns = view.arrangements.get(which).map_or(1, |a| a.columns);
        let grid = Grid {
            width: bounds.size.width,
            row: theme.layout.widget_row,
            gap: theme.density.card_gap,
            columns,
        };
        if self.grid.replace(grid) != Some(grid) {
            // Everything has another place: nothing glides.
            self.parts.values_mut().for_each(|p| p.spot = None);
        }
        let placements = &view.layout.placements;
        self.parts.retain(|id, _| placements.iter().any(|p| &p.id == id));

        self.pull(window, cx);
        let shown = self.preview.as_ref().and_then(|preview| preview.arrangements.get(which));
        let placed = match shown {
            Some(a) => a.placements.iter().map(|p| (p.id.clone(), p.rect)).collect(),
            None => self.placed(which),
        };
        let rows = placed.iter().map(|(_, r)| r.bottom()).max().unwrap_or(0) + if self.drag.is_some() { SPARE.into() } else { 0 };
        let high = (grid.row + grid.gap) * rows as f32 - if rows > 0 { grid.gap } else { px(0.0) };
        let scrolled = self.scroll_for(&grid, &placed, high, window, cx);

        let now = cx.background_executor().now();
        let takes = if cx.reduce_motion() { Duration::ZERO } else { theme.motion.normal };
        let pointer = self
            .drag
            .as_ref()
            .filter(|d| d.active)
            .map(|d| (d.id.clone(), d.shown(self.on_board(d.at), &grid)));
        let (mut tiles, mut lifted, mut in_view, mut on_the_way) = (Vec::new(), None, Vec::new(), false);
        let of = placed.len();
        for (n, (id, rect)) in placed.iter().enumerate() {
            let part = self.parts.entry(id.clone()).or_insert_with(|| Part {
                focus: cx.focus_handle().tab_stop(true),
                scroll: ScrollHandle::new(),
                spot: None,
            });
            let mut place = grid.place(*rect);
            let held = pointer.as_ref().filter(|(i, _)| i == id).map(|(_, b)| *b);
            if let Some(held) = held {
                place = held;
                // It glides to its cells from here.
                part.spot = Some(Spot {
                    from: held.origin,
                    to: held.origin,
                    since: now,
                });
            } else {
                let to = place.origin;
                let spot = match part.spot {
                    None => Spot { from: to, to, since: now },
                    Some(spot) if spot.to == to => spot,
                    Some(spot) => Spot {
                        from: spot.now(now, takes).0,
                        to,
                        since: now,
                    },
                };
                let (at, arrived) = spot.now(now, takes);
                (part.spot, place.origin) = (Some(spot), at);
                on_the_way |= !arrived;
            }
            let seen = place.bottom() > scrolled && place.top() < scrolled + bounds.size.height;
            if seen {
                in_view.push(id.clone());
            }
            let tile = self.tile(id, (n + 1, of), *rect, place, seen, held.is_some(), window, cx);
            if held.is_some() {
                lifted = Some((tile, *rect));
            } else {
                tiles.push(tile);
            }
        }
        if on_the_way {
            window.request_animation_frame();
        }
        self.tell(in_view, window, cx);
        let (lifted, goal) = lifted.map_or((None, None), |(tile, rect)| (Some(tile), Some(grid.place(rect))));
        let goal = goal.map(|at| {
            spot(div(), at)
                .debug_selector(|| "board-goal".into())
                .rounded(theme.radius.card)
                .bg(theme.accent.tint)
                .border_dashed()
                .border_2()
                .border_color(theme.accent.text)
        });
        div()
            .id("board-scroll")
            .debug_selector(|| "board-scroll".into())
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(div().relative().w_full().h(high).children(goal).children(tiles).children(lifted))
            .into_any_element()
    }

    /// Scrolls to what the keyboard has reached, and never beyond the ends. Gives how far the board is scrolled now.
    fn scroll_for(&mut self, grid: &Grid, placed: &[(PlacementId, Rect)], high: Pixels, window: &Window, cx: &App) -> Pixels {
        let view = self.body.size.height;
        let entered = placed
            .iter()
            .map(|(id, _)| id)
            .find(|id| self.parts.get(*id).is_some_and(|p| p.focus.contains_focused(window, cx)));
        if entered != self.entered.as_ref() {
            if window.last_input_was_keyboard() && self.reveal.is_none() {
                self.reveal = entered.cloned();
            }
            self.entered = entered.cloned();
        }
        let mut scrolled = -self.scroll.offset().y;
        if let Some(id) = self.reveal.take()
            && let Some((_, rect)) = placed.iter().find(|(i, _)| *i == id)
        {
            let place = grid.place(*rect);
            scrolled = grid::reveal(place.top(), place.bottom(), scrolled, view);
        }
        scrolled = scrolled.min(high - view).max(px(0.0));
        self.scroll.set_offset(point(px(0.0), -scrolled));
        scrolled
    }

    fn tell(&mut self, in_view: Vec<PlacementId>, window: &Window, cx: &mut Context<Self>) {
        if in_view != self.in_view {
            self.in_view.clone_from(&in_view);
            let board = cx.entity();
            window.defer(cx, move |_, cx| board.update(cx, |_, cx| cx.emit(InView(in_view))));
        }
    }
}

impl<T: Tiles> Render for Board<T> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let (c, space, text) = (theme.colors, theme.space, theme.text);
        if let Some(id) = self.go_to.take() {
            // One that is new has no focus before it was drawn.
            let part = self.parts.entry(id).or_insert_with(|| Part {
                focus: cx.focus_handle().tab_stop(true),
                scroll: ScrollHandle::new(),
                spot: None,
            });
            let focus = part.focus.clone();
            window.defer(cx, move |window, cx| focus.focus(window, cx));
        }
        let bar = self.bar(cx);
        let said = self.said.clone().filter(|_| !self.editing);
        let notes = self.view.iter().flat_map(|v| &v.notes);
        let notes: Vec<_> = notes.map(|n| SharedString::from(n.message.clone())).collect();
        let (said, notes) = steady("board-lines", (said, notes), window, cx);
        let said = said.map(|s| self.line("board-said", s.text, s.bad, cx).flex_none().pb(space.s3));
        let notes = notes
            .into_iter()
            .map(|n| self.line("board-note", n, true, cx).flex_none().pb(space.s3));
        let notes: Vec<_> = notes.collect();
        let empty = self.view.as_ref().is_some_and(|v| v.layout.placements.is_empty());
        let body = match (&self.view, &self.trouble) {
            (Some(_), _) if !empty => {
                let board = cx.entity();
                canvas(
                    move |bounds, window, cx| {
                        let mut all = board.update(cx, |board, cx| board.draw(bounds, window, cx));
                        let room = size(
                            AvailableSpace::Definite(bounds.size.width),
                            AvailableSpace::Definite(bounds.size.height),
                        );
                        all.prepaint_as_root(bounds.origin, room, window, cx);
                        all
                    },
                    |_, mut all, window, cx| all.paint(window, cx),
                )
                .size_full()
                .into_any_element()
            }
            (Some(view), _) => {
                let title = words::with(&t("board-empty"), &view.catalogue.surface.noun);
                Instead::nothing("board-empty", title, t("board-empty-hint"))
                    .button((!self.editing).then(|| self.add_button(cx)))
                    .into_any_element()
            }
            (None, Some(why)) => {
                let again = Button::new("board-again", Kind::Ordinary, t("state-again")).on_click(cx.listener(|board, _, _, cx| {
                    board.trouble = None;
                    board.reload(cx);
                    cx.notify();
                }));
                Instead::failed("board-trouble", t("board-trouble"), why.clone())
                    .button(again)
                    .into_any_element()
            }
            (None, None) => self.waiting(cx),
        };
        if empty || self.view.is_none() {
            self.tell(Vec::new(), window, cx);
        }
        let dragged = self
            .drag
            .is_some()
            .then(|| drag::follow(cx.entity(), |b, at, _, cx| b.drag_to(at, cx), |b, _, cx| b.drop(cx)));
        let scrolls = !empty && self.view.is_some();
        div()
            .id("board")
            .debug_selector(|| "board".into())
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .text_size(text.body.size)
            .line_height(text.body.line)
            .text_color(c.text)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .children(bar)
            .children(notes)
            .children(said)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(body)
                    .when(scrolls, |d| d.vertical_scrollbar(&self.scroll)),
            )
            .children(dragged)
            .children(menu::shown(&self.menu))
    }
}

/// The widget that an edit is about.
fn about<W>(edit: &Edit<W>) -> Option<&PlacementId> {
    match edit {
        Edit::Arrange { gesture } => Some(gesture.id()),
        Edit::Remove { id } | Edit::Replace { id, .. } => Some(id),
        _ => None,
    }
}

fn title<T: Tiles>(tiles: &T, view: &View<T::Catalogue>, id: &PlacementId) -> SharedString {
    let Some(placed) = view.layout.placements.iter().find(|p| &p.id == id) else {
        return SharedString::default();
    };
    let kind = placed.widget.kind();
    let usual = view
        .catalogue
        .kinds
        .iter()
        .find(|k| k.kind == kind)
        .map_or("", |k| k.title.as_str());
    tiles.title(&placed.widget, usual)
}

/// The cells of a widget in the arrangement that can be changed.
fn rect_of<S, W, K>(view: &LayoutView<S, W, Cells, K>, id: &PlacementId) -> Option<Rect> {
    view.arrangements.first()?.placements.iter().find(|p| &p.id == id).map(|p| p.rect)
}
