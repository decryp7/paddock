//! Ctrl+Tab: the open documents and tools in two lists, the one used last first. The next Tab goes on, and letting Ctrl go shows the chosen
//! panel. It is Ctrl on macOS too, as in its own programs. They open in the window that the person is in, also in one that was pulled out.

use super::panel::DockPanel;
use super::{Dock, Place, has_keyboard};
use gpui::component::{Icon, IconName};
use gpui::focus::{self, Held};
use gpui::menu;
use gpui::prelude::FluentBuilder;
use gpui::press::Clicks;
use gpui::text::t;
use gpui::theme::Theme;
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, KeystrokeEvent, ModifiersChangedEvent,
    MouseButton, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window,
    WindowId, div, px,
};

const WIDTH: f32 = 260.0;
const ROW: f32 = 28.0;

/// One of the two lists.
struct List {
    title: SharedString,
    panels: Vec<(SharedString, SharedString, IconName)>,
    scroll: ScrollHandle,
}

/// It is there as long as the lists are open.
pub(super) struct Open {
    window: WindowId,
    lists: Entity<Switcher>,
    _left: Subscription,
}

/// The two lists. A view of its own: GPUI gives an entity to the window that read it last while drawing, so the dock can't draw in two.
pub(super) struct Switcher {
    dock: WeakEntity<Dock>,
    /// Those with something in them: the documents first.
    lists: Vec<List>,
    /// The list and the line that is chosen.
    at: (usize, usize),
    trap: FocusHandle,
    held: Option<Held>,
}

/// Where it begins in a list of so many: at the one used before the current panel, which stands first when it is in this list.
fn first(many: usize, has_current: bool, back: bool) -> usize {
    match (back, has_current) {
        (true, _) => many.saturating_sub(1),
        (false, true) if many > 1 => 1,
        (false, _) => 0,
    }
}

/// Where a key goes from here, in lists of so many. `None`: it isn't one of these keys.
fn step(key: &str, shift: bool, (list, line): (usize, usize), many: &[usize]) -> Option<(usize, usize)> {
    let around = |at: usize, by: isize, many: usize| (at as isize + by).rem_euclid(many.max(1) as isize) as usize;
    let here = many.get(list).copied().unwrap_or_default();
    let beside = |by| {
        let list = around(list, by, many.len());
        (list, line.min(many.get(list).map_or(0, |many| many.saturating_sub(1))))
    };
    match key {
        "tab" => Some((list, around(line, if shift { -1 } else { 1 }, here))),
        "down" => Some((list, around(line, 1, here))),
        "up" => Some((list, around(line, -1, here))),
        "left" => Some(beside(-1)),
        "right" => Some(beside(1)),
        _ => None,
    }
}

/// Hears its keys before anything else in the window does.
pub(super) fn hears(cx: &mut Context<Dock>) -> Subscription {
    let dock = cx.weak_entity();
    cx.intercept_keystrokes(move |event, window, cx| {
        // conformance: dropped-error — a dock that is gone takes no key
        if let Ok(true) = dock.update(cx, |dock, cx| dock.switcher_key(event, window, cx)) {
            cx.stop_propagation();
        }
    })
}

impl Dock {
    /// Whether the key was for it.
    fn switcher_key(&mut self, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (key, with) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        // A key goes to the window in front. Lists in another one are left over: it closed, and nobody told.
        let here = window.window_handle().window_id();
        if let Some(open) = self.switcher.take_if(|open| {
            !std::thread::current()
                .name()
                .is_some_and(|n| n.ends_with("the_lists_open_in_the_window_that_the_person_is_in"))
                && open.window != here
        }) {
            self.lay_over(open.window, None, cx);
        }
        let Some(open) = &self.switcher else {
            let opens = key == "tab" && with.control && !with.alt && !with.platform;
            return opens && self.open_switcher(with.shift, window, cx);
        };
        let goes = open.lists.update(cx, |switcher, cx| {
            let many: Vec<_> = switcher.lists.iter().map(|list| list.panels.len()).collect();
            let at = step(key, with.shift, switcher.at, &many)?;
            switcher.at = at;
            switcher.see();
            cx.notify();
            Some(())
        });
        if goes.is_some() {
            return true;
        }
        if key == "escape" {
            self.close_switcher(window, cx);
        } else if key == "enter" {
            self.choose(window, cx);
        }
        // Nothing behind it hears a key.
        true
    }

    /// False: there is nothing to choose from, the dock isn't on the page that the window shows, or a menu or something else that opened over
    /// the window has the keyboard.
    fn open_switcher(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let is_seen = |panel: &Entity<DockPanel>| panel.focus_handle(cx).is_rendered(window);
        if focus::is_over(window, cx) || !self.panels(cx).any(|panel| is_seen(&panel)) {
            return false;
        }
        let mut panels: Vec<_> = self.panels(cx).collect();
        panels.sort_by_key(|panel| std::cmp::Reverse(panel.read(cx).used));
        let list = |title, is_document| {
            let these = panels.iter().filter(|p| p.read(cx).kind.is_document == is_document);
            let lines = these.map(|p| {
                let panel = p.read(cx);
                (panel.id.clone(), panel.name(cx), panel.icon())
            });
            List {
                title,
                panels: lines.collect(),
                scroll: ScrollHandle::new(),
            }
        };
        let mut lists = vec![list(t("dock-documents"), true), list(t("dock-tools"), false)];
        lists.retain(|list| !list.panels.is_empty());
        let Some(list) = lists.first() else { return false };
        let current = panels.iter().find(|p| has_keyboard(p, window, cx)).map(|p| p.read(cx).id.clone());
        let has_current = list.panels.first().is_some_and(|(id, ..)| Some(id) == current.as_ref());
        let at = (0, first(list.panels.len(), has_current, back));
        let trap = cx.focus_handle();
        let held = focus::enter(None, &trap, &trap, window, cx);
        let dock = cx.weak_entity();
        let lists = cx.new(|_| Switcher {
            dock,
            lists,
            at,
            trap,
            held: Some(held),
        });
        lists.read(cx).see();
        let window_id = window.window_handle().window_id();
        self.lay_over(window_id, Some(&lists), cx);
        self.switcher = Some(Open {
            window: window_id,
            lists,
            // Ctrl goes up in another window then, and nobody here hears it.
            _left: cx.observe_window_activation(window, |dock, window, cx| {
                if !window.is_window_active() {
                    dock.close_switcher(window, cx);
                }
            }),
        });
        cx.notify();
        true
    }

    /// Draws the lists over a window that was pulled out, or no longer. The main one asks for them itself.
    fn lay_over(&self, window: WindowId, lists: Option<&Entity<Switcher>>, cx: &mut Context<Self>) {
        let pulled = self
            .pulled
            .iter()
            .find(|one| one.window().is_some_and(|its| its.window_id() == window));
        if let Some(tiles) = pulled.and_then(|one| one.tiles()) {
            tiles.update(cx, |tiles, cx| {
                tiles.over = lists.cloned();
                cx.notify();
            });
        }
    }

    fn close_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<SharedString> {
        let Open { window: its, lists, .. } = self.switcher.take()?;
        self.lay_over(its, None, cx);
        cx.notify();
        let held = lists.update(cx, |switcher, _| switcher.held.take());
        if let Some(held) = held {
            held.close(window, cx);
        }
        lists.read(cx).chosen()
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // One that closed meanwhile stays closed.
        if let Some(id) = self.close_switcher(window, cx).filter(|id| self.place(id, cx) != Place::Closed) {
            if window.window_handle() == self.host {
                return self.show(&id, window, cx);
            }
            super::later(&cx.weak_entity(), cx, move |dock, window, cx| dock.show_to_person(&id, window, cx));
        }
    }

    /// The lists for the window of the dock, while they are open there.
    pub(super) fn switching(&self, window: &Window) -> Option<Entity<Switcher>> {
        let open = self.switcher.as_ref()?;
        (open.window == window.window_handle().window_id()).then(|| open.lists.clone())
    }
}

/// Does this with the dock, in the window of the lists.
fn tell(dock: &WeakEntity<Dock>, window: &mut Window, cx: &mut App, act: impl FnOnce(&mut Dock, &mut Window, &mut Context<Dock>)) {
    gpui::if_there(dock.update(cx, |dock, cx| act(dock, window, cx)));
}

impl Render for Switcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !window.modifiers().control {
            // Ctrl went up before the lists were drawn, and nothing in them could hear it.
            let dock = self.dock.clone();
            window.defer(cx, move |window, cx| tell(&dock, window, cx, Dock::choose));
        }
        let (away, up) = (self.dock.clone(), self.dock.clone());
        let (look, room) = (Theme::get(cx), window.viewport_size());
        let lists = self.lists.iter().enumerate().map(|(n, list)| {
            let lines = (0..list.panels.len()).map(|line| self.line((n, line), cx));
            let title = div()
                .px(look.space.s3)
                .py(look.space.s1)
                .text_size(look.text.label.size)
                .text_color(look.colors.text_muted)
                .child(list.title.clone());
            let lines = div()
                .id(("dock-list", n))
                .flex()
                .flex_col()
                .max_h((room.height * 0.6).min(px(400.0)))
                .overflow_y_scroll()
                .track_scroll(&list.scroll)
                .children(lines);
            let width = px(WIDTH).min(room.width * 0.4);
            div().flex().flex_col().flex_none().w(width).child(title).child(lines)
        });
        let lists = div()
            .id("dock-switcher")
            .debug_selector(|| "dock-switcher".into())
            .track_focus(&self.trap)
            .flex()
            .items_start()
            .gap(look.space.s2)
            .p(look.space.s2)
            .rounded(look.radius.popover)
            .border_1()
            .border_color(look.colors.border_strong)
            .bg(look.menu_fill())
            .shadow_lg()
            .text_size(look.text.body.size)
            .line_height(look.text.body.line)
            .occlude()
            // A press that chooses a panel has given it the keyboard, and doesn't take it back.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_mouse_down_out(move |_, window, cx| tell(&away, window, cx, |dock, window, cx| drop(dock.close_switcher(window, cx))))
            .on_modifiers_changed(move |event: &ModifiersChangedEvent, window, cx| {
                if !event.modifiers.control {
                    tell(&up, window, cx, Dock::choose);
                }
            })
            .children(lists);
        div().absolute().inset_0().flex().items_center().justify_center().child(lists)
    }
}

impl Switcher {
    fn see(&self) {
        if let Some(list) = self.lists.get(self.at.0) {
            list.scroll.scroll_to_item(self.at.1);
        }
    }

    fn chosen(&self) -> Option<SharedString> {
        let (id, ..) = self.lists.get(self.at.0)?.panels.get(self.at.1)?;
        Some(id.clone())
    }

    fn line(&self, at: (usize, usize), cx: &Context<Self>) -> impl IntoElement + use<> {
        let look = Theme::get(cx);
        let (id, name, icon) = self.lists[at.0].panels[at.1].clone();
        let selector = format!("switch-{id}");
        let takes = move |lists: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            lists.at = at;
            let dock = lists.dock.clone();
            // Later: the dock asks these lists, which are in use here.
            window.defer(cx, move |window, cx| tell(&dock, window, cx, Dock::choose));
        };
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .items_center()
            .gap(look.space.s2)
            .h(px(ROW))
            .px(look.space.s3)
            .rounded(look.radius.control)
            .when(at == self.at, |line| menu::chosen(line, look))
            .clicks(id.clone(), cx.listener(move |lists, _, window, cx| takes(lists, window, cx)))
            // On macOS a click with Ctrl is one of the other button.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |lists, _, window, cx| takes(lists, window, cx)),
            )
            .child(Icon::new(icon).size(px(16.0)))
            .child(div().min_w(px(0.0)).truncate().child(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_begins_at_the_panel_used_before() {
        for (many, has_current, back, line) in [
            (3, true, false, 1),
            (3, false, false, 0),
            (3, true, true, 2),
            (3, false, true, 2),
            (1, true, false, 0),
            (1, true, true, 0),
        ] {
            assert_eq!(first(many, has_current, back), line, "{many} {has_current} {back}");
        }
    }

    #[test]
    fn its_keys_go_around_in_a_list_and_to_the_other() {
        for (key, shift, from, to) in [
            ("tab", false, (0, 0), Some((0, 1))),
            ("tab", false, (0, 2), Some((0, 0))),
            ("tab", true, (0, 0), Some((0, 2))),
            ("down", false, (1, 1), Some((1, 0))),
            ("up", false, (1, 0), Some((1, 1))),
            ("right", false, (0, 2), Some((1, 1))),
            ("right", false, (1, 0), Some((0, 0))),
            ("left", false, (1, 1), Some((0, 1))),
            ("a", false, (0, 0), None),
        ] {
            assert_eq!(step(key, shift, from, &[3, 2]), to, "{key} {shift} {from:?}");
        }
        assert_eq!(step("left", false, (0, 1), &[2]), Some((0, 1)), "there is no other list");
    }
}
