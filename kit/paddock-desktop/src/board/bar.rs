//! Above the widgets: the way into arranging and out of it, and what the board has to say.

use super::{Board, Tiles, WidgetOf};
use gpui::button::{Button, IconButton, Kind};
use gpui::component::{Icon, IconName};
use gpui::text::t;
use gpui::theme::Theme;
use gpui::{
    App, ClickEvent, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement,
    Styled, accesskit::Role, div, px,
};
use paddock_widgets::Edit;

impl<T: Tiles> Board<T> {
    /// A line that says something: an icon for what is wrong, and plain words for what went well.
    pub(super) fn line(&self, id: &'static str, words: SharedString, bad: bool, cx: &App) -> Stateful<Div> {
        let theme = Theme::get(cx);
        let (c, role) = (theme.colors, if bad { Role::Alert } else { Role::Status });
        let icon = Icon::new(IconName::TriangleAlert).size(px(14.0)).flex_none().text_color(c.warning);
        div()
            .id(id)
            .debug_selector(move || id.into())
            .role(role)
            .aria_label(words.clone())
            .flex()
            .items_center()
            .gap(theme.space.s1)
            .text_size(theme.text.label.size)
            .line_height(theme.text.label.line)
            .text_color(if bad { c.text } else { c.text_muted })
            .children(bad.then_some(icon))
            .child(div().min_w(px(0.0)).child(words))
    }

    /// "Edit layout", for a program that puts it elsewhere ([`Board::with_edit_outside`]). `None`: the person arranges already, or there is
    /// nothing to arrange.
    pub fn edit_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        if self.editing || self.placed(0).is_empty() {
            return None;
        }
        let begins = cx.listener(|board, _, window, cx| board.set_editing(true, window, cx));
        Some(
            Button::new("board-edit", Kind::Ordinary, t("board-edit"))
                .off(!self.can_edit())
                .track_focus(&self.edit_focus)
                .on_click(begins),
        )
    }

    pub(super) fn bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let theme = *Theme::get(cx);
        let (c, space, view) = (theme.colors, theme.space, self.view.as_ref()?);
        let words = |text: SharedString| {
            div()
                .text_size(theme.text.label.size)
                .line_height(theme.text.label.line)
                .text_color(c.text_muted)
                .child(text)
        };
        let bar = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(space.s2)
            .pb(space.s3);
        if !self.editing {
            let edit = self.edit_button(cx)?;
            let why = (!self.wide && view.editable).then(|| {
                words(t("board-too-narrow"))
                    .debug_selector(|| "board-too-narrow".into())
                    .flex_1()
                    .min_w(px(160.0))
            });
            if self.edit_outside {
                return why.map(|why| bar.child(why));
            }
            return Some(bar.children(why).child(edit));
        }
        let does = |id: &'static str, text: SharedString, edit: Edit<WidgetOf<T>>, can: bool, cx: &mut Context<Self>| {
            let click = cx.listener(move |board: &mut Self, _: &_, _, cx| board.edit(edit.clone(), cx));
            Button::new(id, Kind::Quiet, text).off(!can || self.busy).on_click(click)
        };
        let hint = div()
            .flex_1()
            .min_w(px(240.0))
            .child(div().text_size(theme.text.body.size).child(t("board-editing")))
            // In the same place, so that nothing below jumps.
            .child(match &self.said {
                Some(said) => self.line("board-said", said.text.clone(), said.bad, cx).into_any_element(),
                None => words(t("board-hint")).into_any_element(),
            });
        Some(
            bar.child(hint)
                .child(does("board-undo", t("board-undo"), Edit::Undo, view.can_undo, cx))
                .child(does("board-redo", t("board-redo"), Edit::Redo, view.can_redo, cx))
                .child(self.add_button(cx))
                .child(
                    IconButton::new("board-more", IconName::Ellipsis, t("board-more"))
                        .off(self.busy)
                        .on_click(cx.listener(|board, e: &ClickEvent, window, cx| board.open_more_menu(e.position(), window, cx))),
                )
                .child(
                    Button::new("board-done", Kind::Main, t("board-done"))
                        .on_click(cx.listener(|board, _, window, cx| board.set_editing(false, window, cx))),
                ),
        )
    }

    pub(super) fn add_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("board-add", Kind::Ordinary, t("board-add"))
            .off(self.busy || !self.view.as_ref().is_some_and(|v| v.editable))
            .on_click(cx.listener(|board, e: &ClickEvent, window, cx| board.open_add_menu(e.position(), window, cx)))
    }
}
