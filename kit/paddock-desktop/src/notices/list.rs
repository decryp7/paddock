//! The list of past messages, for a place in the program's window.

use super::{Notices, act, cross, face, listed, name_here, settle, title};
use gpui::button::{Button, Kind, own_focus};
use gpui::component::Icon;
use gpui::number::Region;
use gpui::text::t;
use gpui::theme::Theme;
use gpui::{
    App, Context, FocusHandle, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, accesskit::Role, div, prelude::FluentBuilder, px,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use paddock_health::notify::centre::{APP_CAP, Notice, NoticeId, NoticeScope, PROJECT_CAP};

/// All messages of its window and of the whole program, the newest first, those that went from the corner too. Make it when the person comes to its place and drop it when they
/// leave: what they saw then counts as read.
///
/// `paddock-health` keeps the newest [`APP_CAP`], and [`PROJECT_CAP`] of each window. When a new one comes, the oldest that was read goes,
/// then the oldest that is no error.
pub struct List {
    zone: TimeZone,
    scroll: ScrollHandle,
    /// The name of its window.
    window: SharedString,
    /// What the person has seen here, and how often it had come by then.
    seen: Vec<(NoticeId, u32)>,
    /// So many went with "Remove all" and can come back.
    gone: usize,
}

impl List {
    /// The list, with its times in the time zone of this computer.
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|list, cx| list.seen_is_read(cx)).detach();
        cx.on_app_quit(|list, cx| {
            list.seen_is_read(cx);
            // The file was written before.
            super::store_now(cx);
            async {}
        })
        .detach();
        Self {
            zone: TimeZone::system(),
            scroll: ScrollHandle::new(),
            window: SharedString::default(),
            seen: Vec::new(),
            gone: 0,
        }
    }

    fn seen_is_read(&self, cx: &App) {
        let Some(notices) = cx.try_global::<Notices>() else { return };
        for (id, count) in &self.seen {
            // One that came again meanwhile is news.
            if notices.centre.find(*id).is_some_and(|n| n.count == *count) {
                notices.centre.mark_read(&self.window, *id);
            }
        }
    }

    /// The same in another time zone.
    pub fn in_zone(mut self, zone: TimeZone) -> Self {
        self.zone = zone;
        self
    }

    /// When a message came, in words.
    fn when(&self, notice: &Notice, cx: &Context<Self>) -> SharedString {
        let at = Timestamp::from_millisecond(notice.at);
        at.map_or_else(
            |_| t("notice-list-when"),
            |at| Region::get(cx).date_time(at.to_zoned(self.zone.clone()).datetime()).into(),
        )
    }

    fn row(
        &self,
        place: usize,
        notice: &Notice,
        next: Option<NoticeId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = *Theme::get(cx);
        let (c, space, text) = (theme.colors, theme.space, theme.text);
        let id = notice.id;
        let name = |part: &str| SharedString::from(format!("list-{part}-{}", id.0));
        let (icon, color, word) = face(notice.severity, &c);
        let (title, when) = (title(notice), self.when(notice, cx));
        let mut focuses: Vec<FocusHandle> = Vec::new();
        let mut focus = |id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            let focus = own_focus(&id.into(), window, cx);
            focuses.push(focus.clone());
            focus
        };
        let mut buttons = Vec::new();
        for (slot, label) in cx.global::<Notices>().program.clone().buttons(notice) {
            let focus = focus(name(slot.id()), window, cx);
            let act = move |_: &_, _: &mut Window, cx: &mut App| {
                act(id, slot, cx);
            };
            buttons.push(Button::new(name(slot.id()), Kind::Quiet, label).track_focus(&focus).on_click(act));
        }
        let remove = focus(name("remove"), window, cx);
        // Without this the next Tab would lead to "Remove all".
        let next = next.map(|id| own_focus(&SharedString::from(format!("list-remove-{}", id.0)).into(), window, cx));
        let here = self.window.clone();
        let removes = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            if let Some(next) = &next {
                next.focus(window, cx);
            }
            cx.global::<Notices>().centre.dismiss(&here, id);
            settle(cx);
        };
        let remove = cross(name("remove"), t("notice-list-remove"), &remove, window, cx, removes);
        // The keyboard may have gone to a row that is out of sight.
        if window.last_input_was_keyboard() && focuses.iter().any(|f| f.is_focused(window)) {
            self.scroll.scroll_to_item(place);
        }
        let said = [Some(title.as_ref()), Some(notice.body.shown()), Some(when.as_ref())];
        let said: Vec<&str> = said.into_iter().flatten().filter(|s| !s.is_empty()).collect();
        let new = if notice.read {
            String::new()
        } else {
            format!("{}. ", t("notice-list-new"))
        };
        let mark = div().flex_none().size(space.s2).when(!notice.read, |d| {
            d.debug_selector(|| name("new").to_string())
                .rounded(theme.radius.pill)
                .bg(theme.accent.text)
        });
        let words = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .debug_selector(|| title.to_string())
                    .when(!notice.read, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(title.clone()),
            )
            .when(!notice.body.is_empty(), |d| {
                d.child(div().text_color(c.text_muted).child(notice.body.shown().to_owned()))
            })
            .child(
                div()
                    .debug_selector(|| when.to_string())
                    .text_size(text.caption.size)
                    .text_color(c.text_subtle)
                    .child(when.clone()),
            )
            .when(!buttons.is_empty(), |d| {
                // The words of the first button stand below the text.
                d.child(div().flex().flex_wrap().gap(space.s1).pt(space.s1).ml(-space.s3).children(buttons))
            });
        div()
            .id(name("row"))
            .debug_selector(|| name("row").to_string())
            .role(Role::ListItem)
            .aria_label(format!("{new}{word}: {}", said.join(". ")))
            .flex()
            .flex_none()
            .items_start()
            .gap(space.s2)
            .py(space.s2)
            .border_b_1()
            .border_color(c.hairline)
            .child(div().flex().items_center().h(text.body.line).child(mark))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(text.body.line)
                    .child(Icon::new(icon).size(theme.layout.widget_grip_clear).text_color(color)),
            )
            .child(words)
            .child(remove)
    }
}

impl Render for List {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let (c, space, text) = (theme.colors, theme.space, theme.text);
        self.window = name_here(window, cx);
        let all = listed(&self.window, cx);
        if window.is_window_active() {
            self.seen = all.iter().map(|n| (n.id, n.count)).collect();
        }
        let rows: Vec<_> = all
            .iter()
            .enumerate()
            .map(|(place, n)| {
                let next = all.get(place + 1).or_else(|| all.get(place.checked_sub(1)?)).map(|n| n.id);
                self.row(place, n, next, window, cx).into_any_element()
            })
            .collect();
        let newest = all.iter().map(|n| n.id).max();
        let [clears, undoes] = ["list-clear", "list-undo"].map(|id| own_focus(&id.into(), window, cx));
        let clear = newest.map(|newest| {
            let (undoes, count) = (undoes.clone(), all.len());
            let button = Button::new("list-clear", Kind::Ordinary, t("notice-list-clear")).track_focus(&clears);
            // One that came after this was drawn stays.
            button.on_click(cx.listener(move |list, _, window, cx| {
                cx.global::<Notices>().centre.dismiss_all(&list.window, newest);
                list.gone = count;
                undoes.focus(window, cx);
                settle(cx);
                cx.notify();
            }))
        });
        // It stands away from "Remove all", so a second click there does not take the first one back.
        let undo = (self.gone > 0).then(|| {
            let button = Button::new("list-undo", Kind::Ordinary, t("notice-list-undo")).track_focus(&undoes);
            button.on_click(cx.listener(move |list, _, window, cx| {
                cx.global::<Notices>().centre.put_back(&list.window);
                list.gone = 0;
                clears.focus(window, cx);
                settle(cx);
                cx.notify();
            }))
        });
        // The window's own have room of their own.
        let own = all.iter().any(|n| n.scope == NoticeScope::Project);
        let most = APP_CAP + if own { PROJECT_CAP } else { 0 };
        let says = match self.gone {
            0 => t("notice-list-limit").replace("{count}", &most.to_string()).into(),
            1 => t("notice-list-gone-one"),
            some => t("notice-list-gone-some").replace("{count}", &some.to_string()).into(),
        };
        let body = if rows.is_empty() {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(c.text_muted)
                .child(
                    div()
                        .id("list-empty")
                        .debug_selector(|| "list-empty".into())
                        .role(Role::Status)
                        .aria_label(t("notice-list-empty"))
                        .child(t("notice-list-empty")),
                )
                .into_any_element()
        } else {
            div()
                .id("list")
                .debug_selector(|| "list".into())
                .role(Role::List)
                .size_full()
                .track_scroll(&self.scroll)
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(rows)
                .into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(space.s2)
            .text_size(text.body.size)
            .line_height(text.body.line)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space.s2)
                    .min_h(theme.density.button_height)
                    .child(
                        div()
                            .id("list-limit")
                            .debug_selector({
                                let says = says.clone();
                                move || says.to_string()
                            })
                            .min_w(px(0.0))
                            .role(Role::Status)
                            .aria_label(says.clone())
                            .text_size(text.label.size)
                            .text_color(c.text_muted)
                            .child(says),
                    )
                    .children(undo)
                    .child(div().flex_1())
                    .children(clear),
            )
            .child(div().flex_1().min_h(px(0.0)).child(body))
    }
}
