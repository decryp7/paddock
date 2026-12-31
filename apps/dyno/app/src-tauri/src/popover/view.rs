//! The popup of the icons. It is made each time it opens. Only while it is there values are made and asked for.

use super::widgets::{widgets, Does, Drawing};
use crate::app;
use crate::data::{self, Asked, Counts, From, How, Question};
use crate::pages::dashboard;
use crate::pages::parts::{badge, column, row, said, text};
use crate::quit::{quit_label, QUIT_STOP_LABEL};
use crate::shell::Shell;
use dyno_core::health::HealthReport;
use dyno_core::protocol::{Reply, Request};
use dyno_core::widgets::popover_values::{Effect, PopoverNoticeKind, PopoverSurfaceValues, WidgetActionId};
use gpui::button::{Button, IconButton, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::component::IconName;
use gpui::menu::{self, At, Entry};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    canvas, div, fill, linear_color_stop, linear_gradient, px, App, AppContext, ClickEvent, Context, Div, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Window,
};
use jiff::tz::TimeZone;
use paddock_desktop::board::moves_first;
use paddock_desktop::notices::{self, NewNotice, NoticeScope, NoticeSeverity};
use paddock_desktop::{tray, windows};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// Its width.
pub const WIDTH: f64 = 360.0;

/// So much of the popup's height the head, the foot and the space around them take. They stay when the widgets scroll.
const AROUND: Pixels = px(112.0);

/// How high the fade over the lower edge is.
const FADE: Pixels = px(32.0);

/// The health score. It is asked for once when the popup opens, and leaves one that stays open for longer.
#[derive(Debug, Clone, PartialEq)]
struct Score;

impl Question for Score {
    type Answer = HealthReport;
    const COUNTS: Counts = Counts::For(Duration::from_secs(300));

    fn how(&self) -> How<HealthReport> {
        How::Ask(Request::Health, |reply| match reply {
            Reply::Health(report) => Some(*report),
            _ => None,
        })
    }
    fn words(&self, _: &Region) -> String {
        "the health score".into()
    }
    fn from(_: &HealthReport) -> From {
        From::Asked
    }
}

/// What the popup shows.
pub struct Popup {
    shell: Arc<Shell>,
    values: PopoverSurfaceValues,
    score: Entity<Asked<Score>>,
    zone: TimeZone,
    menu: menu::Open,
    /// How far the widgets are scrolled.
    place: ScrollHandle,
    _hears: [Subscription; 4],
}

impl Popup {
    /// The popup, with what is known now. What is slow to read is asked for.
    pub fn new(shell: Arc<Shell>, cx: &mut Context<Self>) -> Self {
        shell.popover_shown(true);
        let score = cx.new(Asked::new);
        score.update(cx, |score, cx| score.ask(Score, cx));
        let link = data::link(cx).clone();
        Self {
            values: shell.popover_snapshot(),
            shell,
            zone: TimeZone::system(),
            menu: None,
            place: ScrollHandle::new(),
            _hears: [
                data::news(cx, |popup: &mut Self, _: data::Answer<PopoverSurfaceValues>, cx| {
                    popup.values = popup.shell.popover_snapshot();
                    cx.notify();
                }),
                cx.observe(&score, |_, _, cx| cx.notify()),
                // The state of the agent, and the ages of what is shown.
                cx.observe(&link, |popup, _, cx| {
                    popup.values = popup.shell.popover_snapshot();
                    cx.notify();
                }),
                cx.on_release(|popup, _| popup.shell.popover_shown(false)),
            ],
            score,
        }
    }

    fn head(&self, cx: &App) -> Div {
        let t = Theme::get(cx);
        let standing = data::standing(cx);
        let state = match self.values.notice_kind {
            Some(PopoverNoticeKind::AgentStopped) => "Agent stopped",
            Some(PopoverNoticeKind::AgentSilent) => "Nothing new",
            None if standing.away().is_some() => "Connecting…",
            None => "Monitoring",
        };
        // Of an agent that is away no score is shown.
        let score = self
            .score
            .read(cx)
            .current(cx)
            .ok()
            .filter(|_| state == "Monitoring")
            .map(|report| {
                let (tone, word) = dashboard::grade(report.grade);
                badge(format!("Health {}, {word}", report.score), tone, cx)
            });
        row(t.space.s2)
            .child(
                text(t.text.subtitle)
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(crate::APP_NAME),
            )
            .children(score)
            .child(said(t.text.label, state).text_color(t.colors.text_muted))
    }

    fn more(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let does = |action: WidgetActionId| move |_: &mut Window, cx: &mut App| act(&action, cx);
        let entries = [
            Entry::new("Customize widgets…", does(WidgetActionId::CustomizeWidgets)),
            Entry::new("Settings…", does(WidgetActionId::OpenSettings)),
            Entry::line(),
            Entry::new(quit_label(self.shell.keeps_measuring()), |_, cx| windows::quit(cx)),
            Entry::new(QUIT_STOP_LABEL, |_, cx| {
                tray::close_popover(cx);
                app::quit_and_stop(cx);
            }),
        ];
        menu::open(
            entries,
            At::Point(event.position()),
            None,
            |popup: &mut Self| &mut popup.menu,
            self,
            window,
            cx,
        );
    }
}

/// Does what a button of a widget is for. What leads to a window closes the popup.
fn act(action: &WidgetActionId, cx: &mut App) {
    if matches!(action.effect(), Effect::Navigate(_)) {
        tray::close_popover(cx);
    }
    let action = action.clone();
    let done = data::command(cx, move |commands| commands.run_widget_action(&action));
    cx.spawn(async move |cx| {
        if let Some(e) = done.await.problem() {
            cx.update(|cx| {
                let title = "The button of the popup did not work";
                let notice = NewNotice::new("dy.popup.act", "dyno", NoticeSeverity::Warning, title, NoticeScope::App);
                notices::post(notice.body(e.message.clone()), cx);
            });
        }
    })
    .detach();
}

/// Over the lower edge of what scrolls: a fade while there is more below. macOS shows its scroll bar only while one scrolls.
fn more_below(place: ScrollHandle, cx: &Context<Popup>) -> Div {
    let ground = Theme::get(cx).colors.bg;
    let (popup, was) = (cx.entity_id(), place.max_offset().y);
    let looks = place.clone();
    let fade = canvas(
        // How much there is, is known only now, and the keys need it as well.
        move |_, _, cx| {
            if (looks.max_offset().y > px(0.0)) != (was > px(0.0)) {
                cx.defer(move |cx| cx.notify(popup));
            }
        },
        move |edge, (), window, _| {
            if is_more_below(&place) {
                let to = linear_gradient(180.0, linear_color_stop(ground.opacity(0.0), 0.0), linear_color_stop(ground, 1.0));
                window.paint_quad(fill(edge, to));
            }
        },
    );
    div().absolute().bottom_0().left_0().right_0().h(FADE).child(fade.size_full())
}

fn is_more_below(place: &ScrollHandle) -> bool {
    place.offset().y > px(1.0) - place.max_offset().y
}

impl Render for Popup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let does: Does = Rc::new(|action, _, cx| act(action, cx));
        let drawing = Drawing {
            values: &self.values,
            now: data::standing(cx).time(),
            zone: &self.zone,
            does: Some(does),
        };
        let all = widgets(&self.shell.popover_placements(), &drawing, cx);
        let open = Button::new("open-dyno", Kind::Main, "Open Dyno").on_click(|_, _, cx| {
            tray::close_popover(cx);
            drop(app::show(cx));
        });
        let more = IconButton::new("popup-more", IconName::Ellipsis, "More actions").on_click(cx.listener(Self::more));
        column(t.space.s3)
            .debug_selector(|| "popup".into())
            .child(self.head(cx))
            .child(
                moves_first("popup-keys", "Widgets", &self.place, window, cx)
                    .child(
                        div()
                            .id("popup-widgets")
                            .max_h((window.viewport_size().height - AROUND).max(px(200.0)))
                            .overflow_y_scroll()
                            .track_scroll(&self.place)
                            .child(all),
                    )
                    .vertical_scrollbar(&self.place)
                    .child(more_below(self.place.clone(), cx)),
            )
            .child(row(t.space.s2).child(div().flex_1().min_w(px(0.0))).child(open).child(more))
            .children(menu::shown(&self.menu))
    }
}

#[cfg(test)]
mod tests;
