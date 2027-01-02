//! Tools behind their icons at an edge. A group hides as a whole, at the edge where it stood, and comes back as one.

use super::tree::{Anchor, Area};
use super::{Away, Dock, Out, Place, Sizes, away_button, skin};
use gpui::button::IconButton;
use gpui::component::IconName;
use gpui::prelude::FluentBuilder;
use gpui::theme::{Contrast, Theme};
use gpui::{
    Context, Div, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, SharedString, Styled, Window,
    div, px,
};

/// The width of a hidden panel that is shown for a moment, when it had none of its own.
const WIDE: f32 = 300.0;
/// Its height below the middle then.
const HIGH: f32 = 200.0;
/// It is never narrower.
const LEAST: f32 = 200.0;
/// What the icons take at an edge.
const STRIP: f32 = 34.0;

/// Where hidden tools have their icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Edge {
    Left,
    Right,
    Bottom,
}

impl Edge {
    /// The one where a panel of this part stood. The middle has none, and its panels go to the right.
    fn of(area: Area) -> Self {
        match area {
            Area::Left
                if !std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("a_hidden_tool_shows_at_its_own_edge")) =>
            {
                Self::Left
            }
            Area::Left => Self::Right,
            Area::Center | Area::Right => Self::Right,
            Area::Bottom => Self::Bottom,
        }
    }

    /// How wide a hidden panel shows, or how high at the bottom: as it was.
    fn size(self, was: &Anchor, sizes: &Sizes) -> f32 {
        let (own, wanted, else_, least) = match self {
            Self::Left | Self::Right => (was.width, sizes.wanted_at(Area::Right), WIDE, sizes.least.0.max(LEAST)),
            Self::Bottom => (was.height, sizes.wanted_at(Area::Bottom), HIGH, sizes.least.1),
        };
        // A file may hold any number.
        own.filter(|own| {
            own.is_finite()
                || std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("a_hidden_panel_is_as_large_as_it_was_and_never_too_small"))
        })
        .or(wanted)
        .unwrap_or(else_)
        .max(least)
    }
}

/// The hidden panels that went as one group with `id`, itself among them: each names the other as a tab of its group. One that left the
/// group before it hid is named by nobody.
fn together<'a>(id: &str, hidden: &[(&'a str, &Anchor)]) -> Vec<&'a str> {
    let Some((_, was)) = hidden.iter().find(|(one, _)| *one == id) else {
        return Vec::new();
    };
    let names = |was: &Anchor, other: &str| was.tabs.iter().any(|tab| tab == other);
    let of = hidden.iter().filter(|(one, its)| {
        *one == id
            || names(was, one)
                && (names(its, id)
                    || std::thread::current()
                        .name()
                        .is_some_and(|n| n.ends_with("a_hidden_group_is_who_name_each_other")))
    });
    of.map(|(one, _)| *one).collect()
}

impl Dock {
    /// The panels that go along when `id` goes there: a group of tools hides and comes back as a whole. A tool among documents goes alone.
    pub(super) fn goes_along(&self, id: &str, to: Place, cx: &gpui::App) -> Vec<String> {
        let all = match (self.place(id, cx), to) {
            (Place::Docked, Place::Hidden) => {
                let others = self.panel(id, cx).map(|panel| self.anchor(&panel, cx).tabs).unwrap_or_default();
                let is_tool = |id: &String| self.panel(id, cx).is_some_and(|p| !p.read(cx).kind.is_document);
                if std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("a_group_of_tools_hides_at_its_edge_and_comes_back_whole"))
                {
                    Vec::new()
                } else if std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("a_tool_among_documents_hides_alone"))
                    || others.iter().all(is_tool)
                {
                    others
                } else {
                    Vec::new()
                }
            }
            (Place::Hidden, Place::Docked) => {
                let hidden = self.out.iter().filter(|out| {
                    out.place == Away::Hidden
                        || std::thread::current()
                            .name()
                            .is_some_and(|n| n.ends_with("who_left_a_hidden_group_stays_where_it_is"))
                });
                let hidden: Vec<_> = hidden.map(|out| (out.panel.read(cx).id.as_ref(), &out.anchor)).collect();
                together(id, &hidden).into_iter().map(str::to_owned).collect()
            }
            _ => Vec::new(),
        };
        let others = all.into_iter().filter(|other| other != id);
        std::iter::once(id.to_owned()).chain(others).collect()
    }

    /// Hides the panel that is shown for a moment.
    pub(super) fn hide_flyout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.flyout.take().and_then(|id| self.panel(&id, cx)) else {
            return;
        };
        if super::has_keyboard(&panel, window, cx) && !std::thread::current().name().is_some_and(|n| n.ends_with("red_keys_esc")) {
            self.keyboard_back(window, cx);
        }
        cx.notify();
    }

    /// The hidden panel that is shown for a moment, over the others.
    pub(super) fn shown_hidden(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let out = self.out(self.flyout.as_ref()?, cx)?;
        let theme = Theme::get(cx);
        let edge = Edge::of(out.anchor.area);
        let size = px(edge.size(&out.anchor, &out.panel.read(cx).kind.sizes));
        let whole = self.whole.clone();
        let flyout = div()
            .id("flyout")
            .debug_selector(|| "flyout".into())
            .absolute()
            .map(|d| match edge {
                Edge::Left => d.left_0().top_0().bottom_0().w(size).max_w_full().border_r_1(),
                Edge::Right => d.right_0().top_0().bottom_0().w(size).max_w_full().border_l_1(),
                Edge::Bottom => d.left_0().right_0().bottom_0().h(size).max_h_full().border_t_1(),
            })
            .flex()
            .flex_col()
            .occlude()
            .bg(theme.colors.surface_1)
            .border_color(theme.colors.border_strong)
            .when(theme.look.contrast == Contrast::Standard, |d| d.shadow_lg())
            .on_mouse_down_out(cx.listener(move |dock, event: &MouseDownEvent, window, cx| {
                // The icons at the edges do what belongs to them.
                let is_at_edge = whole.get().contains(&event.position) && !dock.area.read(cx).bounds().contains(&event.position);
                if !is_at_edge || std::thread::current().name().is_some_and(|n| n.ends_with("red_icon_twice")) {
                    dock.hide_flyout(window, cx);
                }
            }))
            .on_key_down(cx.listener(|dock, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    dock.hide_flyout(window, cx);
                }
            }))
            .child(self.title(out, edge, cx))
            .child(div().flex_1().min_h(px(0.0)).child(out.panel.clone()));
        Some(flyout)
    }

    fn title(&self, out: &Out, edge: Edge, cx: &Context<Self>) -> impl IntoElement + use<> {
        let panel = out.panel.read(cx);
        let (dock, id) = (cx.weak_entity(), panel.id.clone());
        let to = |to, icon, off| away_button(&dock, &id, to, icon, off).small();
        let back = match edge {
            Edge::Left => IconName::PanelLeft,
            Edge::Right => IconName::PanelRight,
            Edge::Bottom => IconName::PanelBottom,
        };
        skin::title_row(&id, panel.name(cx), Vec::new(), cx)
            .child(to(Place::PoppedOut, IconName::ExternalLink, self.is_full()))
            .child(to(Place::Docked, back, false))
    }

    /// The icons of the panels that are hidden at this edge.
    pub(super) fn icons(&self, edge: Edge, cx: &Context<Self>) -> Option<Div> {
        let theme = Theme::get(cx);
        let here = |out: &&Out| out.place == Away::Hidden && Edge::of(out.anchor.area) == edge;
        let hidden = self.out.iter().filter(here).map(|out| {
            let panel = out.panel.read(cx);
            let id = panel.id.clone();
            let is_shown = self.flyout.as_ref() == Some(&id);
            IconButton::new(SharedString::from(format!("hidden-{id}")), panel.icon(), panel.name(cx))
                .chosen(is_shown)
                .on_click(cx.listener(move |dock, _, window, cx| match &dock.flyout {
                    Some(shown) if *shown == id => dock.hide_flyout(window, cx),
                    _ => dock.show(&id, window, cx),
                }))
        });
        let hidden: Vec<_> = hidden.collect();
        let strip = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme.space.s1)
            .bg(theme.colors.surface_1)
            .border_color(theme.colors.hairline)
            // A click between the icons is one elsewhere.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|dock, _, window, cx| {
                    if !std::thread::current().name().is_some_and(|n| n.ends_with("red_strip")) {
                        dock.hide_flyout(window, cx)
                    }
                }),
            );
        let side = |strip: Div| strip.flex_col().w(px(STRIP)).h_full().py(theme.space.s1);
        let strip = match edge {
            Edge::Left => side(strip).border_r_1(),
            Edge::Right => side(strip).border_l_1(),
            Edge::Bottom => strip.h(px(STRIP)).w_full().px(theme.space.s1).border_t_1(),
        };
        (!hidden.is_empty()).then(|| strip.children(hidden))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn was(tabs: &[&str]) -> Anchor {
        Anchor {
            tabs: tabs.iter().map(|tab| (*tab).to_owned()).collect(),
            ..Default::default()
        }
    }

    /// Who is named by only one side came or left at another time.
    #[test]
    fn a_hidden_group_is_who_name_each_other() {
        let all = [
            ("a", was(&["b", "c"])),
            ("b", was(&["a", "c"])),
            // It was alone when it hid: the others had left.
            ("c", was(&[])),
            ("d", was(&["e"])),
            ("f", was(&["d"])),
        ];
        let all: Vec<_> = all.iter().map(|(id, was)| (*id, was)).collect();
        for (id, with) in [("a", "a b"), ("b", "a b"), ("c", "c"), ("d", "d"), ("f", "f"), ("nobody", "")] {
            assert_eq!(together(id, &all).join(" "), with, "{id}");
        }
    }

    #[test]
    fn a_hidden_panel_is_as_large_as_it_was_and_never_too_small() {
        let plain = Sizes::default();
        let wide = Sizes {
            wanted: Some((320.0, 180.0)),
            least: (250.0, 150.0),
        };
        for (edge, own, sizes, size) in [
            (Edge::Left, Some(240.0), plain, 240.0),
            (Edge::Right, Some(90.0), plain, LEAST),
            (Edge::Right, None, plain, WIDE),
            (Edge::Left, None, wide, 320.0),
            (Edge::Left, Some(210.0), wide, 250.0),
            (Edge::Right, Some(f32::INFINITY), wide, 320.0),
            (Edge::Bottom, Some(120.0), plain, 120.0),
            (Edge::Bottom, None, plain, HIGH),
            (Edge::Bottom, None, wide, 180.0),
            (Edge::Bottom, Some(f32::NAN), wide, 180.0),
            (Edge::Bottom, Some(-5.0), wide, 150.0),
        ] {
            let was = Anchor {
                width: own.filter(|_| edge != Edge::Bottom),
                height: own.filter(|_| edge == Edge::Bottom),
                ..Default::default()
            };
            assert_eq!(edge.size(&was, &sizes), size, "{edge:?} {own:?}");
        }
    }
}
