//! The list of past messages, for a place in the program's window.

use crate::pick::{Offer, Pick};

use super::{Notices, act, cross, face, key_here, listed, settle, title};
use gpui::button::{Button, Kind, own_focus};
use gpui::component::Icon;
use gpui::menu::chosen;
use gpui::number::Region;
use gpui::select::selectable;
use gpui::text::t;
use gpui::theme::Theme;
use gpui::toggle::Checkbox;
use gpui::{
    App, Context, FocusHandle, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, accesskit::Role, div, prelude::FluentBuilder, px,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use paddock_health::notify::centre::{APP_CAP, Notice, NoticeId, NoticeScope, PROJECT_CAP};
use std::collections::HashSet;

/// The words over the list need this much beside the buttons, else the buttons stand below them.
const WORDS: Pixels = px(200.0);

/// All messages of its window and of the whole program, the newest first, those that went from the corner too. Make it when the person comes to
/// its place and drop it when they leave: what it showed last counts as read then. What the person's choice hides ([`List::by_source`]) stays
/// unread.
///
/// `paddock-health` keeps the newest [`APP_CAP`], and [`PROJECT_CAP`] of each window. When a new one comes, the oldest that was read goes,
/// then the oldest that is no error.
pub struct List {
    zone: TimeZone,
    scroll: ScrollHandle,
    /// What messages know its window by.
    window: SharedString,
    /// What the person has seen here, and how often it had come by then.
    seen: Vec<(NoticeId, u32)>,
    /// The sources that the program names, each with its words. Empty: the messages stand in one row, and nothing can be chosen.
    sources: Vec<(SharedString, SharedString)>,
    /// Which sources the person chose.
    source: Pick,
    unread_only: bool,
    /// The message that the person was led to.
    marked: Option<NoticeId>,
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
            sources: Vec::new(),
            source: Pick::new("list-source", cx),
            unread_only: false,
            marked: None,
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

    /// In groups, one for each source, in this order: what a message says in its `source`, and the words for it. The person can choose some of
    /// them, or only what is unread, and can select the text of a message.
    pub fn by_source(mut self, sources: impl IntoIterator<Item = (SharedString, SharedString)>) -> Self {
        self.sources = sources.into_iter().collect();
        self
    }

    /// Whether the person wants to see this message now.
    fn is_chosen(&self, notice: &Notice) -> bool {
        (!self.unread_only || !notice.read) && self.source.has(notice.source.as_str())
    }

    /// The sources to choose from: those of the program, then others that a message names.
    fn offers(&self, all: &[Notice]) -> Vec<Offer> {
        let named = self.sources.iter().map(|(value, words)| (value.clone(), words.clone()));
        let mut offers: Vec<Offer> = named.map(|(value, words)| Offer { value, words, count: 0 }).collect();
        for notice in all {
            let source = notice.source.as_str();
            if let Some(offer) = offers.iter_mut().find(|o| o.value.as_ref() == source) {
                offer.count += 1;
            } else {
                let value = SharedString::from(source.to_owned());
                offers.push(Offer {
                    words: value.clone(),
                    value,
                    count: 1,
                });
            }
        }
        offers
    }

    /// Brings the message that the person was led to, if this is the list for it: what they chose before must not hide it.
    fn go(&mut self, all: &[Notice], window: &Window, cx: &mut Context<Self>) -> Option<NoticeId> {
        let wanted = cx.try_global::<Notices>()?.wanted.as_ref()?;
        if wanted.window != self.window && !(wanted.window.is_empty() && window.is_window_active()) {
            return None;
        }
        let id = wanted.id;
        cx.global_mut::<Notices>().wanted = None;
        let notice = all.iter().find(|n| n.id == id)?;
        if !self.is_chosen(notice) {
            self.unread_only = false;
            self.source.clear();
        }
        self.marked = Some(id);
        Some(id)
    }

    /// Puts the messages into their groups: the words of each, and what stands in it. One group without words when there are none.
    fn groups(&self, all: Vec<Notice>) -> Vec<(Option<SharedString>, Vec<Notice>)> {
        if self.sources.is_empty() {
            return vec![(None, all)];
        }
        let mut groups: Vec<(SharedString, SharedString, Vec<Notice>)> = self
            .sources
            .iter()
            .map(|(source, words)| (source.clone(), words.clone(), Vec::new()))
            .collect();
        for notice in all {
            match groups.iter_mut().find(|(source, _, _)| source.as_ref() == notice.source.as_str()) {
                Some((_, _, group)) => group.push(notice),
                // One that the program didn't name stands under its own name.
                None => {
                    let source = SharedString::from(notice.source.as_str().to_owned());
                    groups.push((source.clone(), source, vec![notice]));
                }
            }
        }
        let filled = groups.into_iter().filter(|(_, _, group)| !group.is_empty());
        filled.map(|(_, words, group)| (Some(words), group)).collect()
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
        goes_there: bool,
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
        if goes_there {
            self.scroll.scroll_to_item(place);
            if let Some(first) = focuses.first() {
                first.focus(window, cx);
            }
        }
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
                let body = SharedString::from(notice.body.shown().to_owned());
                d.child(div().text_color(c.text_muted).map(|d| match self.sources.is_empty() {
                    true => d.child(body),
                    false => d.child(selectable(name("body"), body)),
                }))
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
            // Room for the line that marks one.
            .pl(space.s2)
            .border_b_1()
            .border_color(c.hairline)
            .when(self.marked == Some(id), |d| {
                chosen(d.relative(), &theme).child(div().debug_selector(|| name("marked").to_string()).absolute().size_full())
            })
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

/// The words of a group, and how many stand in it.
fn heading(words: &SharedString, count: usize, theme: &Theme) -> impl IntoElement + use<> {
    let says = SharedString::from(format!("{words} ({count})"));
    div()
        .id(SharedString::from(format!("list-group-{words}")))
        .debug_selector(|| says.to_string())
        .role(Role::Heading)
        .aria_level(3)
        .aria_label(says.clone())
        .flex_none()
        .pt(theme.space.s3)
        .font_weight(FontWeight::SEMIBOLD)
        .child(says.clone())
}

impl Render for List {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let (c, space, text) = (theme.colors, theme.space, theme.text);
        self.window = key_here(window.window_handle(), cx);
        let all = listed(&self.window, cx);
        let goes_to = self.go(&all, window, cx);
        let own = all.iter().any(|n| n.scope == NoticeScope::Project);
        let there = all.len();
        let offers = self.offers(&all);
        let all: Vec<Notice> = all.into_iter().filter(|n| self.is_chosen(n)).collect();
        let hides = all.len() < there;
        if window.is_window_active() {
            self.seen = all.iter().map(|n| (n.id, n.count)).collect();
        }
        let these: HashSet<NoticeId> = all.iter().map(|n| n.id).collect();
        let groups = self.groups(all);
        let order: Vec<NoticeId> = groups.iter().flat_map(|(_, group)| group).map(|n| n.id).collect();
        let mut rows = Vec::new();
        for (words, group) in &groups {
            rows.extend(words.as_ref().map(|words| heading(words, group.len(), &theme).into_any_element()));
            for n in group {
                let at = order.iter().position(|id| *id == n.id).unwrap_or_default();
                let next = order.get(at + 1).or_else(|| order.get(at.checked_sub(1)?)).copied();
                rows.push(self.row(rows.len(), n, next, goes_to == Some(n.id), window, cx).into_any_element());
            }
        }
        if cx.try_global::<Notices>().is_none_or(|n| !n.centre.can_put_back(&self.window)) {
            // Something else is open in this window now.
            self.gone = 0;
        }
        let [clears, undoes] = ["list-clear", "list-undo"].map(|id| own_focus(&id.into(), window, cx));
        let clear = (!these.is_empty()).then(|| {
            let (undoes, count) = (undoes.clone(), these.len());
            let label = if hides {
                t("notice-list-clear-these")
            } else {
                t("notice-list-clear")
            };
            let button = Button::new("list-clear", Kind::Ordinary, label).track_focus(&clears);
            // One that came after this was drawn stays, and one that the person doesn't see.
            button.on_click(cx.listener(move |list, _, window, cx| {
                cx.global::<Notices>().centre.dismiss_all(&list.window, |n| these.contains(&n.id));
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
        let most = APP_CAP + if own { PROJECT_CAP } else { 0 };
        let chooses = (!self.sources.is_empty() && there > 0).then(|| {
            let unread = Checkbox::new("list-unread")
                .label(t("notice-list-unread"))
                .checked(self.unread_only);
            let unread = unread.on_change(cx.listener(|list, on, _, cx| {
                list.unread_only = *on;
                cx.notify();
            }));
            div().flex().items_center().gap(space.s3).child(unread).child(self.source.draw(
                t("notice-list-sources"),
                &offers,
                |list: &mut Self| &mut list.source,
                |list: &mut Self| list.source.above(),
                window,
                cx,
            ))
        });
        let says = match self.gone {
            0 => t("notice-list-limit").replace("{count}", &most.to_string()).into(),
            1 => t("notice-list-gone-one"),
            some => t("notice-list-gone-some").replace("{count}", &some.to_string()).into(),
        };
        let empty = if hides { t("notice-list-none") } else { t("notice-list-empty") };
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
                        .aria_label(empty.clone())
                        .child(
                            div()
                                .debug_selector({
                                    let empty = empty.clone();
                                    move || empty.to_string()
                                })
                                .child(empty),
                        ),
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
                // In a narrow window the buttons stand below the words. Beside them the words had no room left.
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .items_center()
                    .gap(space.s2)
                    .min_h(theme.density.button_height)
                    .child(
                        div()
                            .flex()
                            .flex_grow(1.0)
                            .flex_shrink(1.0)
                            .flex_basis(WORDS)
                            .min_w(px(0.0))
                            .items_center()
                            .gap(space.s2)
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
                            .children(undo),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_end()
                            .gap(space.s2)
                            .ml_auto()
                            .children(chooses)
                            .children(clear),
                    ),
            )
            .child(div().flex_1().min_h(px(0.0)).child(body))
    }
}
