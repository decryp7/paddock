//! The program's pages at the left of its main window: an icon and a word for each, or only the icons.
//!
//! The width of the window decides how it stands: words, icons, or nothing until the button in the title bar opens it over the page. The
//! person can fold it to the icons, and that is remembered.

use crate::layout;
use gpui::base::FocusTrapElement;
use gpui::button::{IconButton, focus_ring};
use gpui::component::{Icon, IconName};
use gpui::focus::{self, Held};
use gpui::prelude::FluentBuilder;
use gpui::press::Clicks;
use gpui::text::t;
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Pixels, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, base, div, px,
};
use serde_json::json;
use std::rc::Rc;

/// What a page needs at least beside the words, and beside the icons.
const PAGE: (Pixels, Pixels) = (px(560.0), px(344.0));
/// Its part of the layout file.
const KEPT: &str = "sidebar";

/// One page of the program.
#[derive(Clone)]
pub struct Entry {
    id: &'static str,
    icon: Icon,
    name: SharedString,
    heading: Option<SharedString>,
    at_foot: bool,
    mark: Option<Mark>,
}

impl Entry {
    /// A page with its icon and its name.
    pub fn new(id: &'static str, icon: impl Into<Icon>, name: impl Into<SharedString>) -> Self {
        Self {
            id,
            icon: icon.into(),
            name: name.into(),
            heading: None,
            at_foot: false,
            mark: None,
        }
    }

    /// It begins a group with this name.
    pub fn heading(mut self, heading: impl Into<SharedString>) -> Self {
        self.heading = Some(heading.into());
        self
    }

    /// It stands at the lower end, where it doesn't scroll away.
    pub fn at_foot(mut self) -> Self {
        self.at_foot = true;
        self
    }

    /// Its id.
    pub fn id(&self) -> &'static str {
        self.id
    }

    pub(crate) fn icon(&self) -> &Icon {
        &self.icon
    }

    /// Its name.
    pub fn name(&self) -> &SharedString {
        &self.name
    }
}

/// Something small beside a page that asks for a look, such as a count.
#[derive(Clone, PartialEq, Eq)]
pub struct Mark {
    /// What it shows: "3".
    pub text: SharedString,
    /// What that means, for its tooltip: "3 alarms".
    pub says: SharedString,
}

/// The person went to the page with this id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chosen(pub &'static str);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stands {
    Words,
    Icons,
    /// Not beside the page.
    Away,
}

fn fits(window: Pixels, words: Pixels, icons: Pixels) -> Stands {
    if window >= words + PAGE.0 {
        Stands::Words
    } else if window >= icons + PAGE.1 {
        Stands::Icons
    } else {
        Stands::Away
    }
}

/// The pages of a window. Give it to its frame with [`crate::frame::Frame::sidebar`].
pub struct Sidebar {
    entries: Vec<(Entry, FocusHandle)>,
    chosen: &'static str,
    folded: bool,
    /// It is open over the page.
    over: Option<Held>,
    trap: FocusHandle,
    scroll: ScrollHandle,
}

impl EventEmitter<Chosen> for Sidebar {}

impl Sidebar {
    /// These pages, with the first one chosen. Their order is the order on the screen.
    pub fn new(entries: impl IntoIterator<Item = Entry>, cx: &mut Context<Self>) -> Self {
        let entries: Vec<_> = entries.into_iter().map(|e| (e, cx.focus_handle().tab_stop(true))).collect();
        let folded = layout::get(KEPT, cx).is_some_and(|kept| kept["folded"] == true);
        let this = cx.weak_entity();
        let source = move |cx: &App| Some(json!({ "folded": this.upgrade()?.read(cx).folded }));
        layout::keep(KEPT, Rc::new(source), cx);
        cx.on_release(|bar, cx| layout::store(KEPT, json!({ "folded": bar.folded }), cx))
            .detach();
        Self {
            chosen: entries.first().map_or("", |(e, _)| e.id),
            entries,
            folded,
            over: None,
            trap: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }

    /// The pages, also for a list that finds them by their names.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().map(|(e, _)| e)
    }

    /// The page that is shown.
    pub fn chosen(&self) -> &'static str {
        self.chosen
    }

    /// Goes to this page. An id that no page has changes nothing.
    pub fn go(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(at) = self.entries.iter().position(|(e, _)| e.id == id) else {
            log::warn!("there is no page {id:?}");
            return;
        };
        let id = self.entries[at].0.id;
        if self.chosen != id {
            self.chosen = id;
            cx.emit(Chosen(id));
        }
        if !self.entries[at].0.at_foot {
            self.scroll.scroll_to_item(at);
        }
        cx.notify();
    }

    /// Marks this page, or takes its mark away.
    pub fn mark(&mut self, id: &str, mark: Option<Mark>, cx: &mut Context<Self>) {
        let entry = self.entries.iter_mut().map(|(e, _)| e).find(|e| e.id == id);
        if let Some(entry) = entry.filter(|e| e.mark != mark) {
            entry.mark = mark;
            cx.notify();
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(over) = self.over.take() {
            // Now, because the same entries may stand in the narrow bar and would keep the keyboard.
            over.close(window, cx);
            cx.notify();
        }
    }

    /// The button in the title bar.
    fn turn(&mut self, room: Stands, window: &mut Window, cx: &mut Context<Self>) {
        if room == Stands::Words {
            self.over = None;
            self.folded = !self.folded;
            layout::changed(cx);
            cx.notify();
        } else if self.over.is_some() {
            self.close(window, cx);
        } else {
            let chosen = self.entries.iter().find(|(e, _)| e.id == self.chosen);
            let first = chosen.map_or(&self.trap, |(_, focus)| focus);
            self.over = Some(focus::enter(None, &self.trap, first, window, cx));
            cx.notify();
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.entries.len().saturating_sub(1);
        let at = self.entries.iter().position(|(_, focus)| focus.is_focused(window));
        let to = match (event.keystroke.key.as_str(), at) {
            _ if event.keystroke.modifiers.modified() => return,
            ("escape", _) if self.over.is_some() => {
                self.close(window, cx);
                return cx.stop_propagation();
            }
            ("up", Some(at)) => at.checked_sub(1).unwrap_or(last),
            ("down", Some(at)) if at == last => 0,
            ("down", Some(at)) => at + 1,
            ("home", Some(_)) => 0,
            ("end", Some(_)) => last,
            _ => return,
        };
        self.entries[to].1.focus(window, cx);
        if !self.entries[to].0.at_foot {
            self.scroll.scroll_to_item(to);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn row(&self, entry: &Entry, focus: &FocusHandle, words: bool, window: &Window, cx: &Context<Self>) -> AnyElement {
        let look = Theme::get(cx);
        let (c, id, chosen) = (look.colors, entry.id, entry.id == self.chosen);
        let mark = entry.mark.as_ref().map(|mark| {
            div()
                .debug_selector(|| format!("mark-{id}"))
                .flex_none()
                .min_w(px(16.0))
                .h(px(16.0))
                .px(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(look.radius.pill)
                .border_1()
                .border_color(c.border_strong)
                .bg(c.surface_3)
                .text_color(c.text)
                .text_size(look.text.caption.size)
                .child(mark.text.clone())
        });
        let says = entry.mark.as_ref().map(|m| m.says.clone());
        // The words already stand there.
        let says: Option<SharedString> = match (words, says) {
            (true, says) => says,
            (false, None) => Some(entry.name.clone()),
            (false, Some(says)) => Some(format!("{}: {says}", entry.name).into()),
        };
        let icon = entry.icon.clone().size(px(20.0)).flex_none();
        let icon = icon.when(chosen, |icon| icon.text_color(look.accent.text));
        let goes = cx.listener(move |bar: &mut Self, _: &gpui::ClickEvent, window, cx| {
            bar.close(window, cx);
            bar.go(id, cx);
        });
        base::Button::new(id)
            .accessibility_label(entry.name.clone())
            .relative()
            .flex_none()
            .w_full()
            .h(px(32.0))
            .px(look.space.s2)
            .gap(look.space.s3)
            .rounded(look.radius.control)
            .text_color(if chosen { c.text } else { c.text_muted })
            .font_weight(if chosen { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
            .when(!chosen, |b| {
                b.hover(|s| s.bg(c.hover).text_color(c.text)).active(|s| s.bg(c.pressed))
            })
            // Not by its colour alone: the line at the edge too.
            .when(chosen, |b| {
                let line = div().absolute().left_0().top(px(4.0)).bottom(px(4.0)).w(px(2.0));
                b.bg(look.accent.tint).child(line.rounded(look.radius.pill).bg(look.accent.text))
            })
            .track_focus(focus)
            .child(icon)
            .map(|b| {
                if words {
                    let name = div()
                        .flex_1()
                        .min_w(px(0.0))
                        .line_height(look.text.body.line)
                        .truncate()
                        .text_left();
                    b.justify_start().child(name.child(entry.name.clone())).children(mark)
                } else {
                    b.justify_center()
                        .children(mark.map(|mark| div().absolute().top(px(0.0)).right(px(2.0)).child(mark)))
                }
            })
            .children(focus_ring(focus, px(-2.0), window, cx))
            .when_some(says, |b, says| b.tooltip(tip(says)))
            .clicks(entry.name.clone(), goes)
            .into_any_element()
    }

    fn list(&self, words: bool, window: &Window, cx: &Context<Self>) -> Div {
        let look = Theme::get(cx);
        let (mut upper, mut foot) = (Vec::new(), Vec::new());
        for (i, (entry, focus)) in self.entries.iter().enumerate() {
            let row = self.row(entry, focus, words, window, cx);
            // One child for each entry, so that scrolling to one finds it.
            let mut part = div().flex().flex_col().flex_none().w_full();
            if let Some(heading) = &entry.heading {
                let above = if i == 0 { px(0.0) } else { look.space.s3 };
                part = if words {
                    let text = div().px(look.space.s2).pt(above).pb(look.space.s1);
                    part.child(
                        text.text_size(look.text.caption.size)
                            .text_color(look.colors.text_subtle)
                            .truncate()
                            .child(heading.clone()),
                    )
                } else if i > 0 {
                    // The icons keep the groups apart too.
                    part.child(div().my(look.space.s2).mx(look.space.s2).h(px(1.0)).bg(look.colors.hairline))
                } else {
                    part
                };
            }
            let part = part.child(row);
            if entry.at_foot { foot.push(part) } else { upper.push(part) }
        }
        let list = |parts: Vec<Div>| div().flex().flex_col().gap(px(2.0)).children(parts);
        div()
            .flex()
            .flex_col()
            .gap(look.space.s2)
            .h_full()
            .p(look.space.s2)
            .bg(look.colors.surface_1)
            .border_r_1()
            .border_color(look.colors.hairline)
            .child(
                list(upper)
                    .id("pages")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll),
            )
            .when(!foot.is_empty(), |bar| bar.child(list(foot).flex_none()))
            .on_key_down(cx.listener(Self::key))
    }
}

/// What a frame draws of it.
pub(crate) struct Drawn {
    /// For the title bar.
    pub(crate) button: AnyElement,
    /// Beside the page.
    pub(crate) beside: Option<AnyElement>,
    /// Over all below the title bar.
    pub(crate) over: Option<AnyElement>,
}

pub(crate) fn draw(bar: &Entity<Sidebar>, window: &Window, cx: &mut App) -> Drawn {
    bar.update(cx, |bar, cx| {
        let sizes = Theme::get(cx).layout;
        let width = window.viewport_size().width;
        let room = fits(width, sizes.sidebar_width, sizes.sidebar_collapsed);
        let stands = if room == Stands::Words && bar.folded { Stands::Icons } else { room };
        if room == Stands::Words {
            // It stands beside the page again.
            bar.over = None;
        }
        let what = match (room, bar.folded, bar.over.is_some()) {
            (Stands::Words, false, _) => t("sidebar-fold"),
            (Stands::Words, true, _) => t("sidebar-unfold"),
            (_, _, false) => t("sidebar-show"),
            (_, _, true) => t("sidebar-hide"),
        };
        let button = IconButton::new("sidebar", IconName::PanelLeft, what)
            .on_click(cx.listener(move |bar, _, window, cx| bar.turn(room, window, cx)))
            .into_any_element();
        let over = bar.over.is_some().then(|| {
            let words = bar.list(true, window, cx);
            let words = words
                .debug_selector(|| "sidebar-over".into())
                .w(sizes.sidebar_width)
                .shadow_lg()
                .occlude()
                .focus_trap("sidebar-trap", &bar.trap);
            let scrim = div()
                .id("sidebar-scrim")
                .debug_selector(|| "sidebar-scrim".into())
                .absolute()
                .inset_0()
                .occlude()
                .bg(Theme::get(cx).colors.scrim)
                .clicks("close", cx.listener(|bar, _, window, cx| bar.close(window, cx)));
            let place = div().absolute().inset_0().child(scrim);
            place
                .child(div().absolute().top_0().bottom_0().left_0().child(words))
                .into_any_element()
        });
        let icons = || div().w(sizes.sidebar_collapsed).h_full().flex_none();
        let beside = match stands {
            Stands::Away => None,
            // The same names would stand there twice.
            Stands::Icons if over.is_some() => Some(icons().into_any_element()),
            Stands::Icons => Some(
                bar.list(false, window, cx)
                    .w(sizes.sidebar_collapsed)
                    .flex_none()
                    .into_any_element(),
            ),
            Stands::Words => Some(bar.list(true, window, cx).w(sizes.sidebar_width).flex_none().into_any_element()),
        };
        Drawn { button, beside, over }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_width_of_the_window_decides_how_it_stands() {
        let at = |width| fits(px(width), px(216.0), px(56.0));
        assert_eq!([1200.0, 776.0].map(at), [Stands::Words; 2]);
        assert_eq!([775.0, 400.0].map(at), [Stands::Icons; 2]);
        assert_eq!([399.0, 0.0].map(at), [Stands::Away; 2]);
    }
}
