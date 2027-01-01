//! A menu: the one of a row, of a field with a few entries, of a button and of the menu bar in a window.
//!
//! It takes the keyboard while it is open and gives it back before the chosen entry acts. A press outside closes it and does nothing else.
//! Whoever opens it holds it ([`Open`]) and draws it with its own children.

use crate::font::SANS;
use crate::press::Clicks;
use crate::theme::Theme;
use crate::{focus, keys};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Bounds, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement,
    IntoElement, Keystroke, MouseMoveEvent, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString, Size,
    StatefulInteractiveElement, Styled, Subscription, TextRun, Window, accesskit, anchored, deferred, div, font, point, px, size,
};
use gpui_kit::component::{Icon, IconName};
use std::rc::Rc;

/// The heights of an entry, of a line between groups and of a text over a group.
const HEIGHTS: (Pixels, Pixels, Pixels) = (px(28.0), px(9.0), px(24.0));
/// Its padding with its edge of one pixel.
const PAD: Pixels = px(5.0);
/// The padding of an entry, and the room of a tick or an arrow.
const ENTRY: (Pixels, Pixels) = (px(8.0), px(20.0));
/// The least and the greatest width.
const WIDTH: (Pixels, Pixels) = (px(160.0), px(420.0));
/// What stays free to the edges of the window, and to the field above it.
const FREE: (Pixels, Pixels) = (px(8.0), px(4.0));

type Work = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
enum Does {
    Work(Work),
    Submenu(Rc<[Entry]>),
    Caption,
    Line,
}

/// One line of a menu.
#[derive(Clone)]
pub struct Entry {
    id: SharedString,
    label: SharedString,
    keys: SharedString,
    checked: Option<bool>,
    off: bool,
    does: Does,
}

impl Entry {
    fn of(label: impl Into<SharedString>, does: Does) -> Self {
        // It is one line.
        let label = label.into();
        let label: SharedString = if label.contains(['\n', '\r']) {
            label.replace(['\n', '\r'], " ").into()
        } else {
            label
        };
        Self {
            id: label.clone(),
            label,
            keys: SharedString::default(),
            checked: None,
            off: false,
            does,
        }
    }

    /// An entry that does something. The work runs when the menu is closed and the keyboard is back where it was.
    pub fn new(label: impl Into<SharedString>, work: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self::of(label, Does::Work(Rc::new(work)))
    }

    /// A menu in the menu.
    pub fn submenu(label: impl Into<SharedString>, entries: impl IntoIterator<Item = Entry>) -> Self {
        Self::of(label, Does::Submenu(entries.into_iter().collect()))
    }

    /// A text over the entries below it.
    pub fn caption(text: impl Into<SharedString>) -> Self {
        Self::of(text, Does::Caption)
    }

    /// A line between groups.
    pub fn line() -> Self {
        Self::of("", Does::Line)
    }

    /// Its name for tests, when that isn't its label.
    pub fn id(mut self, id: impl Into<SharedString>) -> Self {
        self.id = id.into();
        self
    }

    /// The keys that do the same, as the person reads them.
    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = keys.into();
        self
    }

    /// It switches something, and this is how that stands now.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// It can't be done now.
    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    /// Whether it can be chosen.
    fn on(&self) -> bool {
        let does = match &self.does {
            Does::Work(_) => true,
            Does::Submenu(entries) => !entries.is_empty(),
            Does::Caption | Does::Line => false,
        };
        does && !self.off
    }

    fn height(&self) -> Pixels {
        match self.does {
            Does::Work(_) | Does::Submenu(_) => HEIGHTS.0,
            Does::Line => HEIGHTS.1,
            Does::Caption => HEIGHTS.2,
        }
    }
}

/// Where a menu opens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum At {
    /// At the pointer.
    Point(Point<Pixels>),
    /// Under a field or a button, and at least as wide.
    Under(Bounds<Pixels>),
    /// Beside its entry in the menu before.
    Beside(Bounds<Pixels>),
}

/// The place of a menu that wants this size, in a window of that size. It never leaves the window; what is higher scrolls.
pub(crate) fn place(at: At, wants: Size<Pixels>, window: Size<Pixels>) -> Bounds<Pixels> {
    let (left, top) = (FREE.0, FREE.0);
    let (right, bottom) = (window.width - FREE.0, window.height - FREE.0);
    let mut size = size(
        wants.width.min(right - left).max(px(0.0)),
        wants.height.min(bottom - top).max(px(0.0)),
    );
    let (x, y) = match at {
        At::Point(p) => (
            if p.x + size.width <= right { p.x } else { p.x - size.width },
            if p.y + size.height <= bottom { p.y } else { p.y - size.height },
        ),
        At::Under(field) => {
            let (below, above) = (bottom - field.bottom() - FREE.1, field.top() - FREE.1 - top);
            let y = if size.height <= below || below >= above {
                size.height = size.height.min(below.max(px(0.0)));
                field.bottom() + FREE.1
            } else {
                size.height = size.height.min(above);
                field.top() - FREE.1 - size.height
            };
            (field.left(), y)
        }
        At::Beside(entry) => {
            let after = entry.right() - FREE.1;
            let x = if after + size.width <= right {
                after
            } else {
                entry.left() + FREE.1 - size.width
            };
            (x, entry.top() - PAD)
        }
    };
    // The upper left corner counts most: there the entries begin.
    let x = x.min(right - size.width).max(left);
    let y = y.min(bottom - size.height).max(top);
    Bounds { origin: point(x, y), size }
}

/// One of the menus that are open: the first, and the submenus.
struct Level {
    entries: Rc<[Entry]>,
    bounds: Bounds<Pixels>,
    now: Option<usize>,
    scroll: ScrollHandle,
}

impl Level {
    fn new(entries: Rc<[Entry]>, at: At, now: Option<usize>, window: &Window, cx: &App) -> Self {
        let text_size = Theme::get(cx).text.body.size;
        let wide = |text: &SharedString| {
            let run = TextRun {
                len: text.len(),
                font: gpui::Font {
                    weight: FontWeight::MEDIUM,
                    ..font(SANS)
                },
                ..TextRun::default()
            };
            window.text_system().shape_line(text.clone(), text_size, &[run], None).width()
        };
        let needs = entries.iter().map(|e| {
            let keys = if e.keys.is_empty() { px(0.0) } else { px(24.0) + wide(&e.keys) };
            let arrow = if matches!(e.does, Does::Submenu(_)) { ENTRY.1 } else { px(0.0) };
            wide(&e.label) + keys + arrow
        });
        let ticks = if ticked(&entries) { ENTRY.1 } else { px(0.0) };
        // What a line needs is rounded up, or its last letters would be cut.
        let needs = needs.fold(px(0.0), Pixels::max).ceil() + ticks + (ENTRY.0 + PAD) * 2.0 + px(1.0);
        let least = if let At::Under(field) = at {
            field.size.width.max(WIDTH.0)
        } else {
            WIDTH.0
        };
        let height = entries.iter().map(Entry::height).fold(PAD * 2.0, |all, one| all + one);
        let bounds = place(at, size(needs.min(WIDTH.1).max(least), height), window.viewport_size());
        let scroll = ScrollHandle::new();
        if let Some(now) = now {
            scroll.scroll_to_item(now);
        }
        Self {
            entries,
            bounds,
            now,
            scroll,
        }
    }

    /// Where the entry stands in the window.
    fn entry(&self, i: usize) -> Bounds<Pixels> {
        let above = self.entries[..i].iter().map(Entry::height).fold(PAD, |all, one| all + one);
        Bounds {
            origin: self.bounds.origin + point(px(0.0), above + self.scroll.offset().y),
            size: size(self.bounds.size.width, self.entries[i].height()),
        }
    }

    /// The next entry that can be chosen, on from the present one and around, for which `is` says yes.
    fn next(&self, back: bool, is: impl Fn(&Entry) -> bool) -> Option<usize> {
        let many = self.entries.len();
        let step = if back { many - 1 } else { 1 };
        let first = self.now.unwrap_or(if back { 0 } else { many.checked_sub(1)? });
        let mut places = (1..=many).map(|n| (first + n * step) % many);
        places.find(|i| self.entries[*i].on() && is(&self.entries[*i]))
    }
}

/// What the row of a list is called in a test. One that is off says so; `Page::is_on` and `Page::click` read it.
pub fn said(id: &str, off: bool) -> String {
    if off { format!("{id} (off)") } else { id.into() }
}

/// Marks the row that the keyboard or the pointer is on. Not by its fill alone: that is hard to see. The row is `relative`.
pub fn chosen<E: Styled + ParentElement>(row: E, look: &Theme) -> E {
    let line = div().absolute().left_0().top(px(4.0)).bottom(px(4.0)).w(px(2.0));
    row.bg(look.accent.tint).child(line.rounded(look.radius.pill).bg(look.accent.text))
}

fn ticked(entries: &[Entry]) -> bool {
    entries.iter().any(|e| e.checked.is_some())
}

/// What a menu tells whoever opened it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// It is closed.
    Closed,
    /// The arrow to the right or to the left led out of it, for the menu beside it in a menu bar.
    Beside {
        /// To the left.
        back: bool,
    },
}

/// An open menu. It is made with [`open`].
pub struct Menu {
    levels: Vec<Level>,
    focus: FocusHandle,
    /// None after it closed.
    open: Option<focus::Held>,
    _heard: [Subscription; 3],
}

/// Where a view holds its open menu. It draws it with `.children(menu::shown(&self.menu))`.
pub type Open = Option<(Entity<Menu>, Subscription)>;

/// Opens a menu in the place that `held` names in the view, instead of one that is open there. `now` is the entry chosen at first. A menu
/// without entries doesn't open.
pub fn open<V: 'static>(
    entries: impl IntoIterator<Item = Entry>,
    at: At,
    now: Option<usize>,
    held: fn(&mut V) -> &mut Open,
    view: &mut V,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let entries: Rc<[Entry]> = entries.into_iter().collect();
    if entries.is_empty() {
        return;
    }
    if let Some((menu, _)) = held(view) {
        // The keyboard goes back to where it was before the first one.
        if let Some(first) = menu.clone().update(cx, |menu, _| menu.open.take()) {
            first.close(window, cx);
        }
    }
    let now = now.filter(|i| entries.get(*i).is_some_and(Entry::on));
    let room = window.viewport_size();
    let menu = cx.new(|cx| {
        let focus = cx.focus_handle();
        Menu {
            levels: vec![Level::new(entries, at, now, window, cx)],
            _heard: [
                keys::first(&focus, window, cx, Menu::key),
                // Another part took the keyboard, or another window.
                cx.on_focus_out(&focus, window, |menu: &mut Menu, _, window, cx| menu.close(window, cx)),
                // A window that only moved, or came to another screen, keeps it.
                cx.observe_window_bounds(window, move |menu, window, cx| {
                    if window.viewport_size() != room {
                        menu.close(window, cx);
                    }
                }),
            ],
            open: Some(focus::enter(None, &focus, &focus, window, cx)),
            focus,
        }
    });
    let closed = cx.subscribe(&menu, move |view, _, event, cx| {
        if *event == Event::Closed {
            *held(view) = None;
            cx.notify();
        }
    });
    *held(view) = Some((menu, closed));
    cx.notify();
}

/// The menu that is open, to draw it.
pub fn shown(open: &Open) -> Option<Entity<Menu>> {
    open.as_ref().map(|(menu, _)| menu.clone())
}

impl EventEmitter<Event> for Menu {}

impl Focusable for Menu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Menu {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.open.take() {
            open.close(window, cx);
            cx.emit(Event::Closed);
        }
    }

    /// Chooses the entry `i` of the level. `keys`: with the keyboard, which goes on in a submenu.
    fn choose(&mut self, level: usize, i: usize, keys: bool, window: &mut Window, cx: &mut Context<Self>) {
        let entry = &self.levels[level].entries[i];
        if !entry.on() {
            return;
        }
        match &entry.does {
            Does::Work(work) => {
                let work = work.clone();
                self.close(window, cx);
                window.defer(cx, move |window, cx| work(window, cx));
            }
            Does::Submenu(entries) => {
                let (entries, at) = (entries.clone(), At::Beside(self.levels[level].entry(i)));
                self.levels.truncate(level + 1);
                self.levels[level].now = Some(i);
                let mut sub = Level::new(entries, at, None, window, cx);
                if keys {
                    sub.now = sub.next(false, |_| true);
                }
                self.levels.push(sub);
                cx.notify();
            }
            Does::Caption | Does::Line => {}
        }
    }

    /// The pointer moved over the entry `i`, or over something that is none.
    fn point(&mut self, level: usize, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let entry = &self.levels[level].entries[i];
        let (now, opens) = (entry.on().then_some(i), entry.on() && matches!(entry.does, Does::Submenu(_)));
        if self.levels[level].now == now && (self.levels.len() > level + 1) == opens {
            if let Some(sub) = self.levels.get_mut(level + 1).filter(|sub| sub.now.is_some()) {
                sub.now = None;
                cx.notify();
            }
            return;
        }
        self.levels.truncate(level + 1);
        self.levels[level].now = now;
        if opens {
            self.choose(level, i, false, window, cx);
        }
        cx.notify();
    }

    /// Nothing else hears a key while the menu is open. Only one with Ctrl, Alt or Command closes it and goes on: it is the one of a command.
    fn key(&mut self, pressed: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let held = pressed.modifiers;
        if held.control || held.alt || held.platform || held.function {
            self.close(window, cx);
            return false;
        }
        self.walk(pressed, window, cx);
        true
    }

    fn walk(&mut self, pressed: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        // Where the keyboard is: the last menu in which an entry is chosen.
        let level = self.levels.iter().rposition(|l| l.now.is_some()).unwrap_or(0);
        let here = &self.levels[level];
        let to = match pressed.key.as_str() {
            "escape" if self.levels.len() > 1 => {
                self.levels.pop();
                return cx.notify();
            }
            "escape" | "tab" => return self.close(window, cx),
            "down" => here.next(false, |_| true),
            "up" => here.next(true, |_| true),
            "home" => here.entries.iter().position(Entry::on),
            "end" => here.entries.iter().rposition(Entry::on),
            "enter" | "space" => {
                if let Some(now) = here.now {
                    self.choose(level, now, true, window, cx);
                }
                return;
            }
            "right" => {
                let sub = here.now.filter(|i| matches!(here.entries[*i].does, Does::Submenu(_)));
                return match sub {
                    Some(now) => self.choose(level, now, true, window, cx),
                    None => cx.emit(Event::Beside { back: false }),
                };
            }
            "left" if level == 0 => return cx.emit(Event::Beside { back: true }),
            "left" => {
                self.levels.truncate(level);
                return cx.notify();
            }
            _ => {
                let Some(typed) = pressed.key_char.as_deref().map(str::to_lowercase) else {
                    return;
                };
                here.next(false, |e| e.label.to_lowercase().starts_with(&typed))
            }
        };
        if let Some(to) = to {
            self.levels.truncate(level + 1);
            self.levels[level].now = Some(to);
            self.levels[level].scroll.scroll_to_item(to);
            cx.notify();
        }
    }

    fn draw_entry(&self, level: usize, i: usize, ticks: bool, cx: &Context<Self>) -> AnyElement {
        let look = Theme::get(cx);
        let c = look.colors;
        let l = &self.levels[level];
        let (entry, now) = (&l.entries[i], l.now == Some(i));
        let line = div().w_full().flex_none().h(entry.height());
        let label = |line: gpui::Div| line.flex().items_center().px(ENTRY.0);
        let point = cx.listener(move |menu, _: &MouseMoveEvent, window, cx| menu.point(level, i, window, cx));
        match entry.does {
            Does::Line => {
                let line = line.py(px(4.0)).on_mouse_move(point);
                return line.child(div().h(px(1.0)).w_full().bg(c.hairline)).into_any_element();
            }
            Does::Caption => {
                let line = label(line)
                    .text_size(look.text.label.size)
                    .text_color(c.text_muted)
                    .on_mouse_move(point);
                return line.child(div().truncate().child(entry.label.clone())).into_any_element();
            }
            Does::Work(_) | Does::Submenu(_) => {}
        }
        let (id, off, opens) = (entry.id.clone(), entry.off, matches!(entry.does, Does::Submenu(_)));
        let quiet = if entry.off { c.text_subtle.opacity(0.75) } else { c.text_muted };
        let tick = entry.checked == Some(true);
        let sign = |icon: IconName| Icon::new(icon).size(px(14.0));
        let role = if entry.checked.is_some() {
            accesskit::Role::MenuItemCheckBox
        } else {
            accesskit::Role::MenuItem
        };
        let chooses = cx.listener(move |menu: &mut Self, _: &ClickEvent, window, cx| menu.choose(level, i, false, window, cx));
        label(line)
            // An open menu doesn't change, and two entries may have the same words.
            .id(("entry", i))
            .debug_selector(move || said(&id, off))
            .role(role)
            .aria_label(entry.label.clone())
            .when_some(entry.checked, |d, on| d.aria_toggled(on.into()))
            .when(opens, |d| d.aria_expanded(self.levels.len() > level + 1 && now))
            .rounded(look.radius.tag)
            .text_color(if entry.off { quiet } else { c.text })
            .when(now, |d| chosen(d.relative(), look))
            .when(ticks, |d| {
                d.child(div().w(ENTRY.1).flex_none().children(tick.then(|| sign(IconName::Check))))
            })
            .child(div().flex_1().min_w(px(0.0)).truncate().child(entry.label.clone()))
            .when(!entry.keys.is_empty(), |d| {
                d.child(div().flex_none().pl(px(24.0)).text_color(quiet).child(entry.keys.clone()))
            })
            .when(opens, |d| {
                d.child(
                    div()
                        .w(ENTRY.1)
                        .flex_none()
                        .flex()
                        .justify_end()
                        .text_color(quiet)
                        .child(sign(IconName::ChevronRight)),
                )
            })
            .on_mouse_move(point)
            .clicks(format!("{} {:?} {}", entry.label, entry.checked, entry.off), chooses)
            .into_any_element()
    }

    fn draw_level(&self, level: usize, cx: &Context<Self>) -> AnyElement {
        let look = Theme::get(cx);
        let Level {
            entries, bounds, scroll, ..
        } = &self.levels[level];
        let ticks = ticked(entries);
        div()
            .id(("menu", level))
            .debug_selector(move || format!("menu-{level}"))
            .role(accesskit::Role::Menu)
            .absolute()
            .left(bounds.left())
            .top(bounds.top())
            .w(bounds.size.width)
            .h(bounds.size.height)
            .p(PAD - px(1.0))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .occlude()
            .rounded(look.radius.control)
            .border_1()
            .border_color(look.colors.border_strong)
            .bg(look.menu_fill())
            .shadow_lg()
            .children((0..entries.len()).map(|i| self.draw_entry(level, i, ticks, cx)))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_scroll(cx.listener(move |menu, _, _, cx| {
                // The entry of a submenu moves away from it.
                menu.levels.truncate(level + 1);
                cx.notify();
            }))
            .into_any_element()
    }
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Theme::get(cx);
        let room = window.viewport_size();
        let outside = cx.listener(|menu, _: &gpui::MouseDownEvent, window, cx| {
            menu.close(window, cx);
            cx.stop_propagation();
            // The press doesn't take the keyboard either.
            window.prevent_default();
        });
        let all = div()
            .id("menu-layer")
            .relative()
            .w(room.width)
            .h(room.height)
            .occlude()
            .track_focus(&self.focus)
            .on_any_mouse_down(outside)
            .text_size(look.text.body.size)
            .line_height(look.text.body.line)
            .font_weight(FontWeight::MEDIUM)
            .children((0..self.levels.len()).map(|level| self.draw_level(level, cx)));
        deferred(anchored().position(Point::default()).child(all)).with_priority(gpui_kit::base::POPUP_PRIORITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    #[test]
    fn a_menu_stands_inside_the_window() {
        let window = size(px(400.0), px(300.0));
        let menu = |place_at, w: f32, h: f32| place(place_at, size(px(w), px(h)), window);
        let pointer = |x: f32, y: f32| At::Point(point(px(x), px(y)));
        // It opens to the lower right, or to the other side when there is no room.
        assert_eq!(menu(pointer(50.0, 50.0), 160.0, 100.0), at(50.0, 50.0, 160.0, 100.0));
        assert_eq!(menu(pointer(350.0, 280.0), 160.0, 100.0), at(190.0, 180.0, 160.0, 100.0));
        // On neither side: it covers the pointer.
        assert_eq!(menu(pointer(200.0, 150.0), 300.0, 200.0), at(8.0, 8.0, 300.0, 200.0));
        // Too high and too wide for the window: it scrolls.
        assert_eq!(menu(pointer(200.0, 150.0), 500.0, 500.0), at(8.0, 8.0, 384.0, 284.0));
        // Under a field, over it, or as high as the better side is.
        assert_eq!(
            menu(At::Under(at(20.0, 20.0, 100.0, 40.0)), 160.0, 100.0),
            at(20.0, 64.0, 160.0, 100.0)
        );
        assert_eq!(
            menu(At::Under(at(20.0, 220.0, 100.0, 40.0)), 160.0, 100.0),
            at(20.0, 116.0, 160.0, 100.0)
        );
        assert_eq!(
            menu(At::Under(at(20.0, 100.0, 100.0, 40.0)), 160.0, 500.0),
            at(20.0, 144.0, 160.0, 148.0)
        );
        assert_eq!(
            menu(At::Under(at(20.0, 160.0, 100.0, 40.0)), 160.0, 500.0),
            at(20.0, 8.0, 160.0, 148.0)
        );
        // A submenu beside its entry, on the other side when there is no room.
        assert_eq!(
            menu(At::Beside(at(20.0, 50.0, 160.0, 28.0)), 160.0, 100.0),
            at(176.0, 45.0, 160.0, 100.0)
        );
        assert_eq!(
            menu(At::Beside(at(220.0, 250.0, 160.0, 28.0)), 160.0, 100.0),
            at(64.0, 192.0, 160.0, 100.0)
        );
        // A window that is smaller than any menu.
        let tiny = place(pointer(1.0, 1.0), size(px(160.0), px(100.0)), size(px(10.0), px(10.0)));
        assert_eq!(tiny.size, size(px(0.0), px(0.0)));
    }
}
