//! What is in a widget: its value, or why there is none.

use super::{Board, Tiles, WidgetOf};
use gpui::button::{Button, Kind, focus_ring, own_focus};
use gpui::component::scroll::ScrollableElement;
use gpui::component::{Icon, IconName};
use gpui::number::Region;
use gpui::prelude::FluentBuilder;
use gpui::text::t;
use gpui::theme::Theme;
use gpui::{
    AnyElement, App, Context, Div, ElementId, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, ScrollHandle,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, accesskit::Role, canvas, div, linear_color_stop, linear_gradient,
    point, px, relative,
};
use jiff::Timestamp;
use paddock_widgets::{PlacementId, Progress, WidgetAction, WidgetState};

/// How far something is, in words, and the part of the whole when that is known.
fn far(progress: &Progress, region: &Region) -> (String, Option<f32>) {
    let number = |n: u64| region.number(n as f64, 0);
    match progress {
        Progress::Unknown => (String::new(), None),
        Progress::Count { done, unit } => {
            let words = t("board-so-far").replace("{done}", &number(*done)).replace("{unit}", unit);
            (words, None)
        }
        Progress::Fraction { done, total, unit } => {
            let words = t("board-of")
                .replace("{done}", &number(*done))
                .replace("{total}", &number(*total))
                .replace("{unit}", unit);
            let part = (*total > 0).then(|| (*done as f32 / *total as f32).clamp(0.0, 1.0));
            (words, part)
        }
    }
}

/// How far one press of an arrow key goes.
const LINE: Pixels = px(40.0);
/// How high the fade of [`more_below`] is.
const FADE: Pixels = px(32.0);

/// Over the lower edge of what scrolls: it fades into `ground`, the colour behind it, while there is more below. macOS shows its scroll bar
/// only while one scrolls. It goes into the same [`moves_first`], after what scrolls.
pub fn more_below(id: impl Into<SharedString>, scroll: &ScrollHandle, ground: Hsla) -> Div {
    let (id, scroll) = (id.into(), scroll.clone());
    let fade = canvas(
        // How much there is, is known only now, not while the window is put together.
        move |edge, window, cx| {
            let more = scroll.offset().y > px(1.0) - scroll.max_offset().y;
            let to = linear_gradient(180.0, linear_color_stop(ground.opacity(0.0), 0.0), linear_color_stop(ground, 1.0));
            more.then(|| {
                let mut fade = div()
                    .debug_selector(|| format!("more-below-{id}"))
                    .size_full()
                    .bg(to)
                    .into_any_element();
                fade.prepaint_as_root(edge.origin, edge.size.into(), window, cx);
                fade
            })
        },
        |_, fade, window, cx| {
            if let Some(mut fade) = fade {
                fade.paint(window, cx);
            }
        },
    );
    div().absolute().bottom_0().left_0().right_0().h(FADE).child(fade.size_full())
}

/// A place around something that scrolls: the wheel moves that first, and what lies behind it, such as the board, when it is at its end. While
/// there is more than fits, the keyboard comes here as well and moves it with the arrow keys, Page Up, Page Down, Home and End. The board has
/// one around each widget. A widget with a list that scrolls by itself needs one around the list. `title` is what a screen reader calls it.
pub fn moves_first(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let id = id.into();
    let focus = own_focus(&id, window, cx);
    let ring = focus_ring(&focus, px(0.0), window, cx);
    let is_more = scroll.max_offset().y > px(0.0);
    let (moved, by_key, has) = (scroll.clone(), scroll.clone(), focus.clone());
    div()
        .id(id)
        .on_scroll(move |_, _, cx| {
            let (at, end) = (moved.offset().y, -moved.max_offset().y);
            if end < px(0.0) && at <= px(0.0) && at >= end {
                cx.stop_propagation();
            }
        })
        .on_key_down(move |e: &KeyDownEvent, window, cx| {
            let (at, end) = (by_key.offset(), -by_key.max_offset().y);
            let page = by_key.bounds().size.height * 0.9;
            // A button in it has its own keys.
            if e.keystroke.modifiers.modified() || !has.is_focused(window) || end >= px(0.0) {
                return;
            }
            let to = match e.keystroke.key.as_str() {
                "up" => at.y + LINE,
                "down" => at.y - LINE,
                "pageup" => at.y + page,
                "pagedown" => at.y - page,
                "home" => px(0.0),
                "end" => end,
                _ => return,
            };
            // GPUI keeps it between the beginning and the end.
            by_key.set_offset(point(at.x, to));
            cx.stop_propagation();
            window.refresh();
        })
        .when(is_more, |d| {
            d.track_focus(&focus.tab_stop(true)).role(Role::Group).aria_label(title.into())
        })
        .relative()
        .children(ring)
}

impl<T: Tiles> Board<T> {
    /// Beside the title: that the value is an old one, and from when.
    pub(super) fn old(&self, id: &PlacementId, state: Option<&WidgetState<T::Value, T::Action>>, cx: &App) -> Option<Div> {
        let Some(WidgetState::Ready {
            stale_since: Some(_),
            as_of,
            ..
        }) = state
        else {
            return None;
        };
        let when = Timestamp::from_millisecond(*as_of).map_or_else(
            |_| t("notice-list-when"),
            |at| Region::get(cx).date_time(at.to_zoned(self.zone.clone()).datetime()).into(),
        );
        let theme = Theme::get(cx);
        Some(
            div()
                .debug_selector(|| format!("board-old-{id}"))
                .flex()
                .flex_none()
                .items_center()
                .gap(theme.space.s1)
                .text_color(theme.colors.warning)
                .child(Icon::new(IconName::TriangleAlert).size(px(14.0)))
                .child(t("board-old").replace("{when}", &when)),
        )
    }

    /// The part below the title. What doesn't fit scrolls in it.
    pub(super) fn inside(
        &self,
        id: &PlacementId,
        widget: &WidgetOf<T>,
        state: Option<WidgetState<T::Value, T::Action>>,
        scroll: &ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *Theme::get(cx);
        let c = theme.colors;
        let lines = |icon: IconName, color: Hsla, title: SharedString, more: Option<SharedString>, act: Option<Button>, role: Role| {
            let said = more.as_ref().map_or_else(|| title.to_string(), |more| format!("{title}. {more}"));
            let words = div()
                .flex_1()
                .min_w(px(0.0))
                .child(div().child(title))
                .children(more.map(|m| div().text_size(theme.text.label.size).text_color(c.text_muted).child(m)))
                // The words of the button stand below the text.
                .children(act.map(|act| div().flex().pt(theme.space.s1).ml(-theme.space.s3).child(act)));
            div()
                .id("state")
                .role(role)
                .debug_selector(|| said.clone())
                .aria_label(said)
                .flex()
                .items_start()
                .gap(theme.space.s2)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(theme.text.body.line)
                        .child(Icon::new(icon).size(theme.layout.widget_grip_clear).text_color(color)),
                )
                .child(words)
        };
        let content = match state {
            None => self.skeleton(cx).into_any_element(),
            Some(WidgetState::Ready { value, .. }) => self.tiles.draw(id, widget, &value, window, cx),
            Some(WidgetState::Working {
                title,
                phase,
                progress,
                last,
                cancel,
            }) => {
                let (words, part) = far(&progress, Region::get(cx));
                let more = [phase, words].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
                let cancel = cancel.map(|a| self.button(id, a, cx));
                let bar = part.map(|part| {
                    div()
                        .debug_selector(|| format!("board-bar-{id}"))
                        .h(px(4.0))
                        .rounded(theme.radius.pill)
                        .bg(c.skeleton)
                        .child(div().h_full().w(relative(part)).rounded(theme.radius.pill).bg(theme.accent.text))
                });
                let head = lines(
                    IconName::LoaderCircle,
                    c.info,
                    title.into(),
                    (!more.is_empty()).then(|| more.into()),
                    None,
                    Role::Status,
                );
                let cancel = cancel.map(|cancel| div().flex().ml(-theme.space.s3).child(cancel));
                let last = last.map(|value| {
                    let words = div()
                        .text_size(theme.text.label.size)
                        .line_height(theme.text.label.line)
                        .text_color(c.text_muted)
                        .child(t("board-last"));
                    div().child(words).child(self.tiles.draw(id, widget, &value, window, cx))
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(theme.space.s2)
                    .child(head)
                    .children(bar)
                    .children(cancel)
                    .children(last)
                    .into_any_element()
            }
            Some(WidgetState::Empty { title, detail, next, calm }) => {
                let (icon, color) = if calm {
                    (IconName::CircleCheck, c.success)
                } else {
                    (IconName::Info, c.info)
                };
                let next = next.map(|a| self.button(id, a, cx));
                lines(icon, color, title.into(), Some(detail.into()), next, Role::Status).into_any_element()
            }
            Some(WidgetState::Error { title, cause, next }) => {
                let next = next.map(|a| self.button(id, a, cx));
                lines(IconName::CircleX, c.danger, title.into(), cause.map(Into::into), next, Role::Alert).into_any_element()
            }
        };
        let name = SharedString::from(format!("board-inside-{id}"));
        let keys = SharedString::from(format!("board-keys-{id}"));
        moves_first(keys, self.title(id), scroll, window, cx)
            .flex_1()
            .min_h(px(0.0))
            .child(
                div()
                    .id(name.clone())
                    .debug_selector(move || name.to_string())
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .when(self.editing, |d| d.opacity(0.7))
                    .child(content),
            )
            .child(more_below(id.to_string(), scroll, c.surface_1))
            .when(!self.editing, |d| d.vertical_scrollbar(scroll))
            .into_any_element()
    }

    fn button(&self, id: &PlacementId, act: WidgetAction<T::Action>, cx: &Context<Self>) -> Button {
        let WidgetAction { label, action } = act;
        let click = cx.listener(move |board: &mut Self, _: &_, window, cx| {
            board.tiles.act(action.clone(), window, cx);
            cx.notify();
        });
        Button::new(SharedString::from(format!("board-act-{id}")), Kind::Quiet, label)
            .off(self.editing)
            .on_click(click)
    }

    fn skeleton(&self, cx: &App) -> Div {
        let theme = Theme::get(cx);
        let block = |width: f32| {
            div()
                .h(theme.text.body.size)
                .w(relative(width))
                .rounded(theme.radius.control)
                .bg(theme.colors.skeleton)
        };
        div().flex().flex_col().gap(theme.space.s2).child(block(0.4)).child(block(0.8))
    }

    /// Before the arrangement is known.
    pub(super) fn waiting(&self, cx: &App) -> AnyElement {
        let theme = Theme::get(cx);
        div()
            .id("board-waiting")
            .debug_selector(|| "board-waiting".into())
            .role(Role::Status)
            .aria_label(t("board-waiting"))
            .flex()
            .gap(theme.density.card_gap)
            .children((0..3).map(|_| div().flex_1().h(px(160.0)).rounded(theme.radius.card).bg(theme.colors.skeleton)))
            .into_any_element()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_total_is_a_count_and_no_part_of_a_whole() {
        let region = Region::new("en-GB").unwrap();
        let count = Progress::Count {
            done: 1200,
            unit: "files".into(),
        };
        assert_eq!(far(&count, &region), ("1,200 files so far".into(), None));
        let part = |done, total| {
            let unit = "files".into();
            far(&Progress::Fraction { done, total, unit }, &region)
        };
        assert_eq!(part(1, 4), ("1 of 4 files".into(), Some(0.25)));
        assert_eq!(part(0, 0).1, None);
        assert_eq!(far(&Progress::Unknown, &region), (String::new(), None));
        assert_eq!(part(9, 4).1, Some(1.0));
    }
}
