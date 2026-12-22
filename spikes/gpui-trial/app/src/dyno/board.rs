//! The board: Dyno's layout engine decides every place; this draws the answer and turns the pointer and the keys into the
//! engine's gestures.

use super::controls::{Look, STRONG, button, icon};
use super::data::TileState;
use super::widgets::{Body, GAP, ROW};
use super::{Dashboard, Sheet, has_options, same_metric};
use crate::theme::Pd;
use dyno_engine::widgets::{DashboardCatalogue, DashboardKind, DashboardWidget, Metric};
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, PathBuilder, Pixels, Point, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div, point,
    prelude::FluentBuilder, px, relative,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, h_flex, v_flex};
use paddock_widgets::{Block, Catalogue, Dir, Edit, GridGesture, Kind, Moves, Placed, PlacementId, Rect, Widget, builtin_presets, view};
use std::time::Duration;

/// The pointer moves this far before a press becomes a drag.
const SLOP: f32 = 4.0;
/// A drag this near to the top or bottom edge scrolls the page.
const EDGE: f32 = 48.0;
const FRAME: Duration = Duration::from_millis(16);

pub fn kind_info(kind: DashboardKind) -> Option<&'static Kind<DashboardCatalogue>> {
    DashboardCatalogue::kinds().iter().find(|k| k.kind == kind)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Frame,
    Right,
    Bottom,
    Corner,
}

/// A widget under the pointer.
pub struct Drag {
    id: PlacementId,
    part: Part,
    start: Rect,
    /// The pointer at the press, and now, in the window.
    from: Point<Pixels>,
    at: Point<Pixels>,
    /// From the frame's corner (its top left, or the bottom right when it is resized) to the pointer.
    grab: (f32, f32),
    moved: bool,
    target: Rect,
    /// The engine's answer for the target: every widget's place.
    preview: Option<Vec<Placed>>,
}

/// The cells of the board in px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cells {
    pub column: f32,
    pub columns: u8,
}

impl Cells {
    pub fn new(width: f32, columns: u8) -> Self {
        let n = f32::from(columns);
        Self {
            column: (width - (n - 1.0) * GAP) / n,
            columns,
        }
    }

    /// Left, top, width and height of a rectangle of cells.
    pub fn frame(&self, r: Rect) -> (f32, f32, f32, f32) {
        let (w, h) = (f32::from(r.w), f32::from(r.h));
        let (x, y) = (f32::from(r.x) * (self.column + GAP), f32::from(r.y) * (ROW + GAP));
        (x, y, w * self.column + (w - 1.0) * GAP, h * ROW + (h - 1.0) * GAP)
    }

    /// The cells nearest to a frame moved to `x`, `y`.
    pub fn moved(&self, r: Rect, x: f32, y: f32) -> Rect {
        let right = f32::from(self.columns.saturating_sub(r.w));
        Rect {
            x: (x / (self.column + GAP)).round().clamp(0.0, right) as u8,
            y: (y / (ROW + GAP)).round().clamp(0.0, 500.0) as u16,
            ..r
        }
    }

    /// The cells nearest to a frame that is `width` by `height` px.
    pub fn resized(&self, r: Rect, width: f32, height: f32) -> Rect {
        let most = f32::from(self.columns.saturating_sub(r.x).max(1));
        let w = ((width + GAP) / (self.column + GAP)).round().clamp(1.0, most) as u8;
        Rect {
            w,
            h: ((height + GAP) / (ROW + GAP)).round().clamp(1.0, 200.0) as u8,
            ..r
        }
    }
}

/// The ten moves of a widget: the menu's words, the key, the engine's gesture and its flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Nudge(Dir),
    First,
    Last,
    Grow(Dir),
}

impl Step {
    const ALL: [Step; 10] = [
        Step::Nudge(Dir::Left),
        Step::Nudge(Dir::Right),
        Step::Nudge(Dir::Up),
        Step::Nudge(Dir::Down),
        Step::First,
        Step::Last,
        Step::Grow(Dir::Right),
        Step::Grow(Dir::Left),
        Step::Grow(Dir::Down),
        Step::Grow(Dir::Up),
    ];

    fn of_key(key: &str, shift: bool) -> Option<Step> {
        let dir = match key {
            "left" => Dir::Left,
            "right" => Dir::Right,
            "up" => Dir::Up,
            "down" => Dir::Down,
            "home" if !shift => return Some(Step::First),
            "end" if !shift => return Some(Step::Last),
            _ => return None,
        };
        Some(if shift { Step::Grow(dir) } else { Step::Nudge(dir) })
    }

    fn words(self, title: &str) -> String {
        match self {
            Step::Nudge(d) => format!("Move {title} {}", format!("{d:?}").to_lowercase()),
            Step::First => format!("Move {title} to first place"),
            Step::Last => format!("Move {title} to the end"),
            Step::Grow(d) => {
                let how = match d {
                    Dir::Right => "wider",
                    Dir::Left => "narrower",
                    Dir::Down => "taller",
                    Dir::Up => "shorter",
                };
                format!("Make {title} {how}")
            }
        }
    }

    fn gesture(self, id: PlacementId) -> GridGesture {
        match self {
            Step::Nudge(dir) => GridGesture::Nudge { id, dir },
            Step::First => GridGesture::ToFirst { id },
            Step::Last => GridGesture::ToLast { id },
            Step::Grow(dir) => GridGesture::Grow { id, dir },
        }
    }

    fn works(self, m: &Moves) -> bool {
        match self {
            Step::Nudge(Dir::Left) => m.left,
            Step::Nudge(Dir::Right) => m.right,
            Step::Nudge(Dir::Up) => m.up,
            Step::Nudge(Dir::Down) => m.down,
            Step::First => m.first,
            Step::Last => m.last,
            Step::Grow(Dir::Right) => m.wider,
            Step::Grow(Dir::Left) => m.narrower,
            Step::Grow(Dir::Down) => m.taller,
            Step::Grow(Dir::Up) => m.shorter,
        }
    }

    /// Why it does not work.
    fn cannot(self, title: &str) -> String {
        match self {
            Step::First => format!("{title} is already first."),
            Step::Last => format!("{title} is already last."),
            Step::Nudge(d) => {
                let side = match d {
                    Dir::Left => "left",
                    Dir::Right => "right",
                    Dir::Up => "top",
                    Dir::Down => "bottom",
                };
                format!("{title} is already at the {side} edge.")
            }
            Step::Grow(Dir::Right | Dir::Down) => format!("{title} can't get any larger."),
            Step::Grow(_) => format!("{title} can't get any smaller."),
        }
    }
}

impl Dashboard {
    /// The arrangement for a board this wide: its columns and every widget's place.
    pub fn places(&self, width: f32) -> (u8, Vec<Placed>) {
        let all = view(&self.layout).arrangements;
        let fits = all.iter().find(|a| width >= f32::from(a.min_width)).or(all.last());
        fits.map_or((1, Vec::new()), |a| (a.columns, a.placements.clone()))
    }

    fn place(&self, id: &PlacementId) -> Option<Rect> {
        self.layout.layout().placements.iter().find(|p| p.id == *id).map(|p| p.place.rect)
    }

    fn widget(&self, id: &PlacementId) -> Option<&DashboardWidget> {
        self.layout.layout().placements.iter().find(|p| p.id == *id).map(|p| &p.widget)
    }

    fn cells_now(&self) -> Cells {
        Cells::new(self.grid.get().size.width.into(), DashboardCatalogue::SURFACE.columns)
    }

    fn press(&mut self, id: &PlacementId, part: Part, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(start) = self.place(id) else { return };
        let (x, y, w, h) = self.cells_now().frame(start);
        let p = e.position - self.grid.get().origin;
        let corner = if part == Part::Frame { (x, y) } else { (x + w, y + h) };
        let grab = (f32::from(p.x) - corner.0, f32::from(p.y) - corner.1);
        let (id, from) = (id.clone(), e.position);
        if let Some(f) = self.cells.get(&id) {
            f.focus(window, cx);
        }
        self.drag = Some(Drag {
            id,
            part,
            start,
            from,
            at: from,
            grab,
            moved: false,
            target: start,
            preview: None,
        });
        self.said = None;
        cx.stop_propagation();
        cx.notify();
    }

    /// Where the widget under the pointer is drawn, in px of the board.
    fn held(&self, d: &Drag) -> (f32, f32, f32, f32) {
        let p = d.at - self.grid.get().origin;
        let (px, py) = (f32::from(p.x) - d.grab.0, f32::from(p.y) - d.grab.1);
        let (x, y, w, h) = self.cells_now().frame(d.start);
        let least = |v: f32| v.max(40.0);
        match d.part {
            Part::Frame => (px, py, w, h),
            Part::Right => (x, y, least(px - x), h),
            Part::Bottom => (x, y, w, least(py - y)),
            Part::Corner => (x, y, least(px - x), least(py - y)),
        }
    }

    fn drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(d) = &mut self.drag else { return };
        d.at = at;
        let started = !d.moved && ((at.x - d.from.x).abs() > px(SLOP) || (at.y - d.from.y).abs() > px(SLOP));
        d.moved |= started;
        if started {
            self.scroll_at_the_edge(cx);
        }
        self.aim();
        cx.notify();
    }

    /// Finds the cells under the held frame and asks the engine what a drop there gives.
    fn aim(&mut self) {
        let Some(d) = self.drag.as_ref().filter(|d| d.moved) else { return };
        let ((x, y, w, h), cells) = (self.held(d), self.cells_now());
        let target = if d.part == Part::Frame {
            cells.moved(d.start, x, y)
        } else {
            cells.resized(d.start, w, h)
        };
        if target == d.target {
            return;
        }
        let gesture = GridGesture::Place {
            id: d.id.clone(),
            rect: target,
        };
        // The place it has already is no change: then everything lies as it did.
        let answer = self.layout.preview(self.layout.revision(), gesture).ok();
        let places = answer.and_then(|v| v.arrangements.into_iter().next()).map(|a| a.placements);
        if let Some(d) = &mut self.drag {
            (d.target, d.preview) = (target, places);
        }
    }

    /// While a widget is held near the top or bottom edge the page scrolls under it.
    fn scroll_at_the_edge(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |page, cx| {
            loop {
                cx.background_executor().timer(FRAME).await;
                let holds = page.update(cx, |p, cx| {
                    let Some(d) = &p.drag else { return false };
                    let main = p.scroll.bounds();
                    let over = f32::from(main.top() + px(EDGE) - d.at.y).max(0.0) - f32::from(d.at.y - main.bottom() + px(EDGE)).max(0.0);
                    let old = p.scroll.offset();
                    let y = (old.y + px(over.clamp(-EDGE, EDGE) * 0.3)).clamp(-p.scroll.max_offset().y, px(0.0));
                    if y != old.y {
                        p.scroll.set_offset(point(old.x, y));
                        // The board's own place follows with the next frame; the aim uses it then.
                        p.aim();
                        cx.notify();
                    }
                    true
                });
                if !matches!(holds, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn drop_it(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.drag.take() else { return };
        cx.notify();
        if d.moved && d.target != d.start {
            self.edit(
                Edit::Arrange {
                    gesture: GridGesture::Place { id: d.id, rect: d.target },
                },
                cx,
            );
        }
    }

    pub fn step(&mut self, id: &PlacementId, step: Step, cx: &mut Context<Self>) {
        let title = self.widget(id).map(|w| self.title_of(w, cx)).unwrap_or_default();
        let works = view(&self.layout)
            .moves
            .iter()
            .find(|m| m.id == *id)
            .is_some_and(|m| step.works(&m.moves));
        if !works {
            self.say(step.cannot(&title), true);
            return cx.notify();
        }
        self.edit(
            Edit::Arrange {
                gesture: step.gesture(id.clone()),
            },
            cx,
        );
    }

    fn remove(&mut self, id: &PlacementId, cx: &mut Context<Self>) {
        let title = self.widget(id).map(|w| self.title_of(w, cx)).unwrap_or_default();
        if self.edit(Edit::Remove { id: id.clone() }, cx) {
            self.cells.remove(id);
            self.say(format!("{title} removed. Undo brings it back."), false);
        }
    }

    fn cell_key(&mut self, id: &PlacementId, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if m.secondary(cx) || m.alt || m.control {
            return;
        }
        match key {
            "escape" if self.drag.take().is_none() => self.editing = false,
            "escape" => {}
            "delete" | "backspace" => self.remove(id, cx),
            _ => match Step::of_key(key, m.shift) {
                Some(s) => self.step(id, s, cx),
                None => return,
            },
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn cell_menu(&self, id: &PlacementId, menu: PopupMenu, cx: &Context<Self>) -> PopupMenu {
        let Some(w) = self.widget(id) else { return menu };
        let title = self.title_of(w, cx);
        let moves = view(&self.layout)
            .moves
            .into_iter()
            .find(|m| m.id == *id)
            .map(|m| m.moves)
            .unwrap_or_default();
        let page = cx.entity();
        let mut menu = menu.scrollable(true);
        for s in Step::ALL {
            let (page, id) = (page.clone(), id.clone());
            menu = menu.item(
                PopupMenuItem::new(s.words(&title))
                    .disabled(!s.works(&moves))
                    .on_click(move |_, _, cx| page.update(cx, |p, cx| p.step(&id, s, cx))),
            );
            if matches!(s, Step::Nudge(Dir::Down) | Step::Last | Step::Grow(Dir::Up)) {
                menu = menu.separator();
            }
        }
        if has_options(self.data.read(cx), w.kind) {
            let (page, id) = (page.clone(), id.clone());
            let item = PopupMenuItem::new(format!("Options for {title}...")).on_click(move |_, _, cx| {
                page.update(cx, |p, cx| {
                    p.sheet = Some(Sheet::Options(id.clone()));
                    cx.notify();
                })
            });
            menu = menu.item(item).separator();
        }
        let id = id.clone();
        menu.item(PopupMenuItem::new(format!("Remove {title}")).on_click(move |_, _, cx| page.update(cx, |p, cx| p.remove(&id, cx))))
    }

    fn more_menu(&self, menu: PopupMenu, cx: &Context<Self>) -> PopupMenu {
        let page = cx.entity();
        let own = self.layout.layout().presets.iter().map(|p| (p.id.clone(), p.name.clone()));
        let mut menu = menu.label("Presets");
        for (id, name) in builtin_presets::<DashboardCatalogue>()
            .into_iter()
            .map(|p| (p.id, p.name))
            .chain(own)
        {
            let page = page.clone();
            menu = menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
                page.update(cx, |p, cx| {
                    p.edit(Edit::ApplyPreset { id: id.clone() }, cx);
                })
            }));
        }
        let save = page.clone();
        menu.separator()
            .item(PopupMenuItem::new("Save as preset...").on_click(move |_, _, cx| save.update(cx, |p, cx| p.save_preset(cx))))
            .separator()
            .item(PopupMenuItem::new("Reset to defaults").on_click(move |_, _, cx| {
                page.update(cx, |p, cx| {
                    if p.edit(Edit::ResetToDefaults, cx) {
                        p.say("The layout is back to its defaults.", false);
                    }
                })
            }))
    }

    fn bar(&self, t: &Pd, wide: bool, cx: &Context<Self>) -> Div {
        let row = h_flex().justify_end().flex_wrap().gap(px(8.0)).mb(px(12.0));
        if !self.editing {
            let edit = button("edit-layout", Look::Outlined, wide, t)
                .child(icon("edit", 16.0, t.text))
                .child("Edit layout");
            // In a narrow window `board` ends the editing at once.
            let edit = edit.on_click(cx.listener(|p, _, _, cx| {
                p.editing = true;
                p.said = None;
                cx.notify();
            }));
            return row.child(edit).when(!wide, |r| {
                r.child(
                    div()
                        .w_full()
                        .text_size(px(12.0))
                        .text_color(t.text_muted)
                        .child("Arranging needs a wider dashboard. Make the window wider or collapse the sidebar."),
                )
            });
        }
        let layout = self.layout.layout();
        let text = |id: &'static str, name: &'static str, on: bool, edit: Edit<DashboardWidget>| {
            button(id, Look::Text, on, t).child(name).when(on, |b| {
                b.on_click(cx.listener(move |p, _, _, cx| {
                    p.edit(edit.clone(), cx);
                }))
            })
        };
        let page = cx.weak_entity();
        row.py(px(8.0))
            .px(px(12.0))
            .rounded(px(10.0))
            .bg(t.surface_2)
            .child(v_flex().flex_1().min_w_0().child(div().font_weight(STRONG).child("Editing layout")).child(
                div().text_size(px(12.0)).line_height(px(16.0)).text_color(t.text_muted).child(
                    "Drag to move. Drag an edge or the corner to resize. Arrow keys move the focused widget; Shift with arrow keys resizes.",
                ),
            ))
            .child(text("undo", "Undo", layout.can_undo(), Edit::Undo))
            .child(text("redo", "Redo", layout.can_redo(), Edit::Redo))
            .child(button("add-widget", Look::Outlined, true, t).child("Add widget").on_click(cx.listener(|p, _, _, cx| {
                p.sheet = Some(Sheet::Add);
                cx.notify();
            })))
            .child(
                Button::new("layout-more")
                    .ghost()
                    .icon(Icon::empty().path("dyno/more.svg"))
                    .tooltip("More layout actions")
                    .dropdown_menu(move |menu, _, cx| match page.upgrade() {
                        Some(p) => p.update(cx, |p, cx| p.more_menu(menu, cx)),
                        None => menu,
                    }),
            )
            .child(button("done", Look::Filled, true, t).child("Done").on_click(cx.listener(|p, _, _, cx| {
                p.editing = false;
                p.said = None;
                cx.notify();
            })))
    }

    pub(super) fn board(&mut self, width: f32, t: &Pd, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (columns, at_rest) = self.places(width);
        let wide = columns == DashboardCatalogue::SURFACE.columns;
        self.editing &= wide;
        let cells = Cells::new(width, columns);
        let drag = self.drag.as_ref().filter(|d| d.moved);
        let places = drag.and_then(|d| d.preview.clone()).unwrap_or(at_rest);
        let rows = places.iter().map(|p| p.rect.bottom()).max().unwrap_or(0);
        for p in &places {
            self.cells.entry(p.id.clone()).or_insert_with(|| cx.focus_handle());
        }
        let history = self
            .layout
            .layout()
            .placements
            .iter()
            .find(|p| p.widget.kind == DashboardKind::History);
        if let Some(p) = history.and_then(|h| places.iter().find(|p| p.id == h.id)) {
            let height = super::widgets::available(p.rect.h) - 96.0;
            self.history.update(cx, |h, _| h.height = height.max(48.0));
        }
        let hold = self.drag.is_some().then(|| self.follow_pointer(cx));
        let grid = self.grid.clone();
        let mut frames: Vec<AnyElement> = Vec::new();
        let mut above: Option<AnyElement> = None;
        if let Some((d, p)) = self
            .drag
            .as_ref()
            .filter(|d| d.moved)
            .and_then(|d| Some((d, places.iter().find(|p| p.id == d.id)?)))
        {
            let (x, y, w, h) = cells.frame(p.rect);
            let limit = match self.layout.preview(
                self.layout.revision(),
                GridGesture::Place {
                    id: d.id.clone(),
                    rect: d.target,
                },
            ) {
                Ok(v) if d.part != Part::Frame => v.outcome.and_then(|o| o.limit),
                _ => None,
            };
            let words = match limit {
                Some(Block::Largest) => "Largest size".to_string(),
                Some(Block::Smallest) => "Smallest size".to_string(),
                _ => format!("{} × {}", p.rect.w, p.rect.h),
            };
            frames.push(
                placed(x, y, w, h)
                    .debug_selector(|| "placeholder".into())
                    .rounded(px(10.0))
                    .bg(t.accent_tint())
                    .border_1()
                    .border_dashed()
                    .border_color(t.accent)
                    .into_any_element(),
            );
            frames.push(
                div()
                    .absolute()
                    .top(px(y + h + 6.0))
                    .left(px(x))
                    .w(px(w))
                    .flex()
                    .justify_end()
                    .child(div().px(px(8.0)).rounded(px(4.0)).bg(t.surface_3).text_size(px(12.0)).child(words))
                    .into_any_element(),
            );
        }
        for p in &places {
            let held = self.drag.as_ref().filter(|d| d.moved && d.id == p.id);
            let frame = held.map_or_else(|| cells.frame(p.rect), |d| self.held(d));
            let Some(w) = self.widget(&p.id) else { continue };
            let cell = self.cell(&p.id, w, p.rect, frame, held.is_some(), t, window, cx);
            if held.is_some() { above = Some(cell) } else { frames.push(cell) }
        }
        let high = rows as f32 * (ROW + GAP) - GAP;
        v_flex()
            .child(self.bar(t, wide, cx))
            .children(self.said.as_ref().map(|(words, bad)| {
                h_flex()
                    .debug_selector(|| "said".into())
                    .gap(px(8.0))
                    .mb(px(12.0))
                    .text_size(px(12.0))
                    .text_color(if *bad { t.text } else { t.text_muted })
                    .child(icon(
                        if *bad { "alert" } else { "info" },
                        16.0,
                        if *bad { t.warning } else { t.info },
                    ))
                    .child(words.clone())
            }))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(high.max(0.0)))
                    .child(canvas(move |b, _, _| grid.set(b), |_, _, _, _| {}).absolute().inset_0())
                    .children(frames)
                    .children(above)
                    .children(hold),
            )
            .into_any_element()
    }

    /// While a button is down the pointer's moves come from the whole window, and from outside it.
    fn follow_pointer(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let page = cx.entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let up = page.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        page.update(cx, |p, cx| {
                            if e.pressed_button.is_some() {
                                p.drag_to(e.position, cx)
                            } else {
                                p.drop_it(cx)
                            }
                        });
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() {
                        up.update(cx, |p, cx| p.drop_it(cx));
                    }
                });
            },
        )
        .absolute()
    }

    #[allow(clippy::too_many_arguments)]
    fn cell(
        &self,
        id: &PlacementId,
        w: &DashboardWidget,
        rect: Rect,
        (x, y, width, height): (f32, f32, f32, f32),
        held: bool,
        t: &Pd,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let info = kind_info(w.kind);
        let name = SharedString::from(format!("widget-{id}"));
        let data = self.data.read(cx);
        let body = match data.state(w.kind) {
            TileState::Ready => Body {
                page: self,
                data,
                t: *t,
                cx,
                id: name.clone(),
                rect,
                widget: w,
            }
            .draw(),
            TileState::Loading => loading(&name, t),
            TileState::Empty { title, detail } => notice("info", t.info, title, detail, t).into_any_element(),
            TileState::Error { title, cause, retry } => notice("alert", t.danger, title, cause, t)
                .child(
                    h_flex().ml(px(12.0)).child(
                        button(format!("retry-{id}"), Look::Text, true, t)
                            .text_color(t.accent)
                            .child(icon("refresh", 16.0, t.accent))
                            .child("Retry")
                            .on_click(cx.listener(move |p, _, _, cx| p.retry(retry, cx))),
                    ),
                )
                .into_any_element(),
        };
        let head = h_flex()
            .h(px(16.0))
            .flex_none()
            .gap(px(6.0))
            .text_size(px(12.0))
            .text_color(t.text_muted)
            .child(icon(format!("w-{}", info.map_or("graph", |k| k.icon)), 14.0, t.text_muted))
            .child(div().min_w_0().truncate().child(self.title_of(w, cx)));
        let scroll = SharedString::from(format!("body-{id}"));
        let frame = placed(x, y, width, height)
            .id(name.clone())
            .debug_selector(move || name.to_string())
            .rounded(px(10.0))
            .bg(t.surface_2)
            .child(
                v_flex()
                    .size_full()
                    .pt(px(12.0))
                    .px(px(12.0))
                    .pb(px(28.0))
                    .gap(px(6.0))
                    .overflow_hidden()
                    .child(head)
                    .child(
                        div()
                            .id(scroll.clone())
                            .debug_selector(move || scroll.to_string())
                            .flex_1()
                            .min_h_0()
                            .when(!self.editing, |b| b.overflow_y_scroll())
                            .when(self.editing, |b| b.overflow_hidden())
                            .child(body),
                    ),
            );
        if !self.editing {
            return frame.into_any_element();
        }
        let focus = &self.cells[id];
        let grab = |part: Part| {
            let id = id.clone();
            cx.listener(move |p: &mut Self, e: &MouseDownEvent, window, cx| p.press(&id, part, e, window, cx))
        };
        let group = SharedString::from(format!("cell-{id}"));
        let handle = |part: Part| {
            let id = SharedString::from(format!("{}-{id}", format!("{part:?}").to_lowercase()));
            div()
                .id(id.clone())
                .debug_selector(move || id.to_string())
                .absolute()
                .on_mouse_down(MouseButton::Left, grab(part))
        };
        let lines = |t: Pd, long: bool| {
            canvas(
                |_, _, _| {},
                move |b, _, window, _| {
                    let at = |x: f32, y: f32| b.origin + point(px(x), px(y));
                    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                    let mut p = PathBuilder::stroke(px(1.5));
                    let pairs = if !long {
                        [[(16.0, 20.0), (20.0, 16.0)], [(10.0, 20.0), (20.0, 10.0)]]
                    } else if w < h {
                        [
                            [(1.5, h / 2.0 - 8.0), (1.5, h / 2.0 + 8.0)],
                            [(6.5, h / 2.0 - 8.0), (6.5, h / 2.0 + 8.0)],
                        ]
                    } else {
                        [
                            [(w / 2.0 - 8.0, 1.5), (w / 2.0 + 8.0, 1.5)],
                            [(w / 2.0 - 8.0, 6.5), (w / 2.0 + 8.0, 6.5)],
                        ]
                    };
                    for [a, b] in pairs {
                        p.move_to(at(a.0, a.1));
                        p.line_to(at(b.0, b.1));
                    }
                    crate::draw::paint(p, t.text_muted, window);
                },
            )
            .size_full()
        };
        let shown = |d: Stateful<Div>| d.invisible().group_hover(group.clone(), |s| s.visible());
        let page = cx.weak_entity();
        let (key_id, menu_id) = (id.clone(), id.clone());
        let more = SharedString::from(format!("more-{id}"));
        let focused = focus.is_focused(window);
        let more_menu = Button::new(more)
            .ghost()
            .compact()
            .size(px(24.0))
            .icon(Icon::empty().path("dyno/more.svg"))
            .dropdown_menu(move |menu, _, cx| match page.upgrade() {
                Some(p) => p.update(cx, |p, cx| p.cell_menu(&menu_id, menu, cx)),
                None => menu,
            });
        // A layer over the content: while the layout is edited nothing in a widget works. The handles are in it, because it hides
        // the pointer from the frame below.
        let layer = div()
            .absolute()
            .inset_0()
            .group(group.clone())
            .occlude()
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, grab(Part::Frame))
            .child(
                shown(handle(Part::Right))
                    .top(px(24.0))
                    .bottom(px(24.0))
                    .right(px(4.0))
                    .w(px(8.0))
                    .cursor_ew_resize()
                    .child(lines(*t, true)),
            )
            .child(
                shown(handle(Part::Bottom))
                    .left(px(24.0))
                    .right(px(24.0))
                    .bottom(px(4.0))
                    .h(px(8.0))
                    .cursor_ns_resize()
                    .child(lines(*t, true)),
            )
            .child(
                handle(Part::Corner)
                    .right(px(4.0))
                    .bottom(px(4.0))
                    .size(px(24.0))
                    .cursor_nwse_resize()
                    .child(lines(*t, false)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(1.0))
                    .right(px(4.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(more_menu),
            );
        frame
            .track_focus(focus)
            .when(focused, |f| f.border_2().border_color(t.accent))
            .when(held, |f| f.shadow_lg())
            .on_key_down(cx.listener(move |p, e, _, cx| p.cell_key(&key_id, e, cx)))
            .child(layer.when(held, |l| l.cursor_grabbing()))
            .into_any_element()
    }

    /// The sheet at the right: the kinds to add, or what a widget measures.
    pub(super) fn sheet_view(&self, t: &Pd, cx: &Context<Self>) -> Option<AnyElement> {
        let sheet = self.sheet.clone()?;
        let list = v_flex()
            .rounded(px(10.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.surface_1)
            .overflow_hidden();
        let (title, list) = match &sheet {
            Sheet::Add => {
                let on_board = |k: DashboardKind| self.layout.layout().placements.iter().any(|p| p.widget.kind() == k);
                let rows = DashboardCatalogue::kinds().iter().enumerate().map(|(i, k)| {
                    let kind = k.kind;
                    h_flex()
                        .min_h(px(48.0))
                        .gap(px(8.0))
                        .py(px(6.0))
                        .pl(px(12.0))
                        .pr(px(8.0))
                        .when(i > 0, |r| r.border_t_1().border_color(t.hairline))
                        .child(icon(format!("w-{}", k.icon), 16.0, t.text_muted))
                        .child(
                            v_flex().flex_1().min_w_0().child(k.title).child(
                                div()
                                    .text_size(px(12.0))
                                    .line_height(px(16.0))
                                    .text_color(t.text_muted)
                                    .child(k.summary),
                            ),
                        )
                        .child(
                            button(format!("add-{}", k.icon), Look::Outlined, true, t)
                                .child(icon("plus", 16.0, t.text))
                                .child(if on_board(kind) { "Add another" } else { "Add" })
                                .on_click(cx.listener(move |p, _, _, cx| p.add(kind, cx))),
                        )
                });
                ("Add a widget".to_string(), list.children(rows))
            }
            Sheet::Options(id) => {
                let w = self.widget(id)?;
                let rows = self.data.read(cx).metrics_of(w.kind).iter().enumerate().map(|(i, m)| {
                    let on = same_metric(&m.metric, &w.metric);
                    let (id, metric) = (id.clone(), m.metric.clone());
                    let name = SharedString::from(format!("metric-{}", m.title));
                    h_flex()
                        .id(name.clone())
                        .debug_selector(move || name.to_string())
                        .h(px(32.0))
                        .px(px(12.0))
                        .when(i > 0, |r| r.border_t_1().border_color(t.hairline))
                        .when(on, |r| r.bg(t.accent_tint()))
                        .hover(|s| s.bg(t.hover))
                        .child(div().flex_1().child(m.title.clone()))
                        .when(on, |r| r.child(icon("check", 16.0, t.accent)))
                        .on_click(cx.listener(move |p, _, _, cx| p.set_metric(&id, metric.clone(), cx)))
                });
                (format!("{}: what it shows", self.title_of(w, cx)), list.children(rows))
            }
        };
        let close = button("sheet-done", Look::Filled, true, t)
            .child("Done")
            .on_click(cx.listener(|p, _, _, cx| {
                p.sheet = None;
                cx.notify();
            }));
        Some(
            v_flex()
                .id("sheet")
                .debug_selector(|| "sheet".into())
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .w(px(420.0))
                .max_w(relative(1.0))
                .p(px(16.0))
                .gap(px(6.0))
                .overflow_y_scroll()
                .occlude()
                .bg(t.surface_3)
                .shadow_lg()
                .child(div().text_size(px(12.0)).text_color(t.text_muted).child(title))
                .child(list.flex_none())
                .child(h_flex().justify_end().mt(px(6.0)).child(close))
                .into_any_element(),
        )
    }

    fn add(&mut self, kind: DashboardKind, cx: &mut Context<Self>) {
        let metric = self
            .data
            .read(cx)
            .metrics_of(kind)
            .first()
            .map_or(Metric::CpuTotal, |m| m.metric.clone());
        self.edit(
            Edit::Add {
                widget: DashboardWidget::new(kind, metric),
                span: None,
                at: None,
            },
            cx,
        );
    }

    fn set_metric(&mut self, id: &PlacementId, metric: Metric, cx: &mut Context<Self>) {
        let Some(w) = self.widget(id).cloned() else { return };
        self.edit(
            Edit::Replace {
                id: id.clone(),
                widget: DashboardWidget { metric, ..w },
            },
            cx,
        );
    }
}

fn placed(x: f32, y: f32, w: f32, h: f32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h))
}

/// The shapes of a reading that is not there yet.
fn loading(name: &SharedString, t: &Pd) -> AnyElement {
    let name = SharedString::from(format!("loading-{name}"));
    let block = |w: f32, h: f32| div().w(px(w)).h(px(h)).rounded(px(4.0)).bg(t.skeleton);
    v_flex()
        .debug_selector(move || name.to_string())
        .gap(px(8.0))
        .child(block(58.0, 26.0))
        .child(block(112.0, 17.0))
        .child(block(66.0, 17.0))
        .into_any_element()
}

/// An empty or failed tile: what is so, and what to know about it.
fn notice(glyph: &str, colour: gpui::Hsla, title: &'static str, detail: &'static str, t: &Pd) -> Div {
    v_flex().child(
        h_flex()
            .items_start()
            .gap(px(8.0))
            .child(div().mt(px(2.0)).child(icon(glyph, 16.0, colour)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(STRONG).child(title))
                    .child(div().text_size(px(12.0)).text_color(t.text_muted).child(detail)),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_become_cells_as_in_dyno() {
        let c = Cells::new(1176.0, 12);
        let r = Rect::new(6, 0, 6, 12);
        assert_eq!(c.frame(r), (596.0, 0.0, 580.0, 464.0));
        assert_eq!(c.moved(r, 40.0, 58.0), Rect::new(0, 1, 6, 12));
        assert_eq!(c.moved(r, 5000.0, -90.0), Rect::new(6, 0, 6, 12));
        assert_eq!(c.resized(r, 300.0, 100.0), Rect::new(6, 0, 3, 3));
        assert_eq!(c.resized(r, 9000.0, 0.0), Rect::new(6, 0, 6, 1));
    }

    #[test]
    fn keys_are_the_engines_gestures() {
        assert_eq!(Step::of_key("left", false), Some(Step::Nudge(Dir::Left)));
        assert_eq!(Step::of_key("up", true), Some(Step::Grow(Dir::Up)));
        assert_eq!((Step::of_key("home", true), Step::of_key("a", false)), (None, None));
        assert_eq!(Step::Grow(Dir::Up).words("CPU"), "Make CPU shorter");
    }
}
