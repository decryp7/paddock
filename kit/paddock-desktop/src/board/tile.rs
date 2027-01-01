//! One widget: its frame, and what lies over it while the person arranges.

use super::pointer::Side;
use super::words;
use super::{Board, Tiles, rect_of};
use gpui::button::{IconButton, focus_ring};
use gpui::component::{Icon, IconName};
use gpui::prelude::FluentBuilder;
use gpui::text::t;
use gpui::theme::{Contrast, Theme};
use gpui::tip::whole;
use gpui::{
    AnyElement, Bounds, Context, CursorStyle, Div, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels,
    SharedString, Size, StatefulInteractiveElement, Styled, Window, accesskit::Role, div, px,
};
use paddock_widgets::{PlacementId, Rect, Widget};

impl<T: Tiles> Board<T> {
    /// One widget. Out of view it is an empty place, so that the keyboard and a screen reader still find it.
    #[expect(clippy::too_many_arguments, reason = "what `draw` has found out about one widget")]
    pub(super) fn tile(
        &self,
        id: &PlacementId,
        (n, of): (usize, usize),
        cells: Rect,
        place: Bounds<Pixels>,
        seen: bool,
        lifted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *Theme::get(cx);
        let (c, space) = (theme.colors, theme.space);
        let name = |part: &str| SharedString::from(format!("board-{part}-{id}"));
        let (Some(widget), Some(part)) = (self.widget(id), self.parts.get(id)) else {
            return div().into_any_element();
        };
        let title = self.title(id);
        let edge = if lifted {
            Some(theme.accent.text)
        } else {
            (theme.look.contrast == Contrast::More).then_some(c.border_strong)
        };
        let tile = spot(div(), place)
            .id(name("widget"))
            .debug_selector(|| name("widget").to_string())
            .track_focus(&part.focus)
            .role(Role::Group)
            .aria_label(title.clone())
            .aria_description(words::place(cells, n, of))
            .rounded(theme.radius.card)
            .bg(c.surface_1)
            .border_1()
            .border_color(edge.unwrap_or(c.hairline));
        if !seen {
            return tile.into_any_element();
        }
        let state = self.tiles.state(id, widget, cx);
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space.s2)
            .h(theme.text.label.line)
            .text_size(theme.text.label.size)
            .text_color(c.text_muted)
            .child(Icon::new(self.tiles.icon(widget.kind())).size(px(14.0)))
            .child(
                div()
                    .id(name("title"))
                    .debug_selector(|| name("title").to_string())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    // Always, not only when it is cut off: its room depends on what stands beside it, and only the layout knows that.
                    .tooltip(whole(title.clone()))
                    .child(title.clone()),
            )
            .children(self.old(id, state.as_ref(), cx))
            // The button of the menu stands over this place.
            .when(self.editing, |d| d.child(div().w(px(24.0))));
        let body = self.inside(id, widget, state, &part.scroll, window, cx);
        let ring = focus_ring(&part.focus, px(0.0), window, cx);
        tile.flex()
            .flex_col()
            .gap(space.s2)
            .p(space.s3)
            .child(head)
            .child(body)
            .when(self.editing, |d| d.children(self.grips(id, &title, lifted, cx)))
            .children(ring)
            .into_any_element()
    }

    /// What lies over a widget while the person arranges: where it can be taken, and its menu.
    pub(super) fn grips(&self, id: &PlacementId, title: &SharedString, lifted: bool, cx: &Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let (c, clear) = (theme.colors, px(24.0));
        let take = |side: Option<Side>| {
            let id = id.clone();
            cx.listener(move |board: &mut Self, e: &MouseDownEvent, window, cx| board.grab(&id, side, e.position, window, cx))
        };
        let named = |d: Div, part: &str| {
            let name = SharedString::from(format!("board-{part}-{id}"));
            d.id(name.clone()).debug_selector(move || name.to_string()).absolute()
        };
        let whole = named(div(), "over")
            .inset_0()
            .block_mouse_except_scroll()
            .cursor(if lifted { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
            .on_mouse_down(MouseButton::Left, take(None));
        let grip = |part, right, bottom, cursor| {
            named(div(), part)
                .cursor(cursor)
                .block_mouse_except_scroll()
                .on_mouse_down(MouseButton::Left, take(Some(Side { right, bottom })))
        };
        let east = grip("right", true, false, CursorStyle::ResizeLeftRight)
            .top(clear)
            .bottom(clear)
            .right_0()
            .w(px(8.0));
        let south = grip("bottom", false, true, CursorStyle::ResizeUpDown)
            .left(clear)
            .right(clear)
            .bottom_0()
            .h(px(8.0));
        let corner = grip("corner", true, true, CursorStyle::ResizeUpLeftDownRight)
            .right_0()
            .bottom_0()
            .size(clear)
            .flex()
            .items_end()
            .justify_end()
            .p(px(4.0))
            // Two edges say where to take it.
            .child(div().size(px(10.0)).border_r_2().border_b_2().border_color(c.text_muted));
        let mut over = vec![
            whole.into_any_element(),
            east.into_any_element(),
            south.into_any_element(),
            corner.into_any_element(),
        ];
        let shown = self
            .preview
            .as_ref()
            .and_then(|v| rect_of(v, id))
            .or_else(|| self.drag.as_ref().map(|d| d.cells));
        match shown.filter(|_| lifted) {
            Some(cells) => over.push(
                named(div(), "size")
                    .left(theme.space.s2)
                    .bottom(theme.space.s2)
                    .px(theme.space.s2)
                    .rounded(theme.radius.control)
                    .bg(c.surface_3)
                    .text_color(c.text)
                    .text_size(theme.text.label.size)
                    .line_height(theme.text.label.line)
                    .child(words::size(cells.w, cells.h))
                    .into_any_element(),
            ),
            None => {
                let (board, of) = (cx.entity(), id.clone());
                let menu = IconButton::new(
                    SharedString::from(format!("board-menu-{id}")),
                    IconName::Ellipsis,
                    words::with(&t("board-actions"), title),
                )
                .on_click(move |e, window, cx| board.update(cx, |board, cx| board.open_widget_menu(&of, e.position(), window, cx)));
                over.push(div().absolute().top(px(6.0)).right(px(6.0)).child(menu).into_any_element());
            }
        }
        over
    }
}

pub(super) fn spot(d: Div, at: Bounds<Pixels>) -> Div {
    let Size { width, height } = at.size;
    d.absolute().left(at.left()).top(at.top()).w(width).h(height)
}
