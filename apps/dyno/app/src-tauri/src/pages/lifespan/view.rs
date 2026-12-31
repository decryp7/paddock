use super::model::{confidence, explanation, picture, restarted, tone, Picture};
use crate::data::{Asked, Counts, From, How, Question};
use crate::pages::parts::{card, column, heading, in_place, note, row, said, text, Tone};
use dyno_core::lifespan::{LifeForecast, LifeSubject, LifespanOverview};
use dyno_core::protocol::{Reply, Request};
use dyno_core::time::Timestamp;
use gpui::component::{Icon, IconName};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    div, px, relative, AnyElement, App, AppContext, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Task, Window,
};
use paddock_desktop::state::Instead;
use std::time::Duration;

/// So often it asks again. Wear moves in weeks, but an agent that has just started reads it only after a while.
const AGAIN: Duration = Duration::from_secs(60);

#[derive(Clone, PartialEq)]
struct Forecasts;

impl Question for Forecasts {
    type Answer = LifespanOverview;
    const COUNTS: Counts = Counts::each(AGAIN);

    fn how(&self) -> How<LifespanOverview> {
        let read = |reply| match reply {
            Reply::Lifespan(x) => Some(*x),
            _ => None,
        };
        How::Ask(Request::Lifespan, read)
    }

    fn words(&self, _: &Region) -> String {
        "this computer".into()
    }

    fn from(_: &LifespanOverview) -> From {
        From::Asked
    }
}

/// How long the drives and the battery will last.
pub struct Lifespan {
    forecasts: Entity<Asked<Forecasts>>,
    _again: Task<()>,
}

impl Lifespan {
    /// It asks at once, and again now and then.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let again = cx.spawn(async move |page, cx| {
            loop {
                cx.background_executor().timer(AGAIN).await;
                let asks = |page: &mut Self, cx: &mut Context<Self>| page.forecasts.update(cx, Asked::again_quietly);
                // The page is gone.
                if page.update(cx, asks).is_err() {
                    return;
                }
            }
        });
        let forecasts = cx.new(Asked::new);
        cx.observe(&forecasts, |_, _, cx| cx.notify()).detach();
        forecasts.update(cx, |forecasts, cx| forecasts.ask(Forecasts, cx));
        Self { forecasts, _again: again }
    }
}

fn track(cx: &App) -> Div {
    let t = Theme::get(cx);
    div().relative().h(px(8.0)).w_full().rounded(t.radius.pill).bg(t.colors.surface_2)
}

fn drawn(what: Picture, cx: &App) -> Option<AnyElement> {
    let t = *Theme::get(cx);
    let muted = t.colors.text_muted;
    match what {
        Picture::Range { soonest, expected, says } => {
            let span = div()
                .absolute()
                .h_full()
                .left(relative(soonest))
                .right(px(0.0))
                .rounded(t.radius.pill)
                .bg(t.accent.tint);
            let mark = div()
                .absolute()
                .left(relative(expected))
                .ml(px(-2.0))
                .top(px(-3.0))
                .w(px(4.0))
                .h(px(14.0))
                .rounded(px(2.0))
                .bg(t.accent.text);
            let words = says.map(|words| said(t.text.label, words).text_color(muted));
            Some(
                column(t.space.s2)
                    .max_w(px(560.0))
                    .child(track(cx).child(span).child(mark))
                    .child(row(t.space.s3).flex_wrap().justify_between().children(words))
                    .into_any_element(),
            )
        }
        Picture::History { part, says } => {
            let full = div().h_full().w(relative(part)).rounded(t.radius.pill).bg(t.accent.text);
            Some(
                column(t.space.s2)
                    .max_w(px(560.0))
                    .child(track(cx).child(full))
                    .child(said(t.text.label, says).text_color(muted))
                    .into_any_element(),
            )
        }
        Picture::Never(why) => Some(note("lifespan-never", Tone::Info, why, cx).into_any_element()),
        Picture::None => None,
    }
}

fn forecast(n: usize, f: &LifeForecast, now: Timestamp, cx: &App) -> Div {
    let t = *Theme::get(cx);
    let (muted, region) = (t.colors.text_muted, Region::get(cx));
    let icon = match f.subject {
        LifeSubject::Ssd => IconName::HardDrive,
        LifeSubject::Battery => IconName::Battery,
    };
    let dot = match tone(&f.outcome) {
        Tone::Warning | Tone::Danger => t.colors.warning,
        Tone::Good => t.colors.success,
        Tone::Info => muted,
    };
    let head = row(t.space.s3)
        .flex_wrap()
        .child(Icon::new(icon).flex_none().size(px(20.0)).text_color(muted))
        .child(
            said(t.text.body, f.name.clone())
                .flex_1()
                .min_w(px(120.0))
                .font_weight(FontWeight::MEDIUM),
        )
        .child(said(t.text.label, confidence(f.confidence)).text_color(muted));
    let headline = row(t.space.s2)
        .child(div().flex_none().size(px(8.0)).rounded(t.radius.pill).bg(dot))
        .child(said(t.text.subtitle, f.headline.clone()).font_weight(FontWeight::SEMIBOLD));
    let basis = f.basis.iter().map(|e| {
        let named = SharedString::from(format!("{}: {}", e.label, e.value));
        column(px(0.0))
            .debug_selector(move || named.to_string())
            .child(text(t.text.label).text_color(muted).child(e.label.clone()))
            .child(text(t.text.body).child(e.value.clone()))
    });
    let restarted = restarted(f, now, &jiff::tz::TimeZone::system(), region);
    let part = column(t.space.s3).p(t.density.card_padding);
    let part = if n == 0 {
        part
    } else {
        part.border_t_1().border_color(t.colors.hairline)
    };
    part.child(head)
        .child(headline)
        .children(drawn(picture(&f.outcome, region), cx))
        .children(explanation(f).map(|words| said(t.text.body, words.to_owned())))
        .children(restarted.map(|words| said(t.text.label, words).text_color(muted)))
        .child(div().flex().flex_wrap().gap_x(t.space.s6).gap_y(t.space.s2).children(basis))
}

/// The forecasts below each other.
pub(super) fn all(overview: &LifespanOverview, cx: &App) -> AnyElement {
    if overview.forecasts.is_empty() {
        let more = "Dyno found no SSD or battery that reports its wear on this machine.";
        let none = Instead::nothing("lifespan-none", "No disk or battery to forecast", more);
        return div().h(px(240.0)).child(none).into_any_element();
    }
    let each = overview.forecasts.iter().enumerate();
    let each = each.map(|(n, f)| forecast(n, f, overview.at, cx));
    card(cx).p(px(0.0)).gap(px(0.0)).children(each).into_any_element()
}

impl Render for Lifespan {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = *Theme::get(cx);
        let about =
            "How long your SSD and battery are likely to last, from how they have worn so far. An estimate with a range, never a promise.";
        let is_there = self.forecasts.read(cx).last_known().is_some();
        let forecasts = self.forecasts.read(cx).draw("lifespan", |x| all(x, cx), cx);
        div().id("lifespan-page").size_full().overflow_y_scroll().child(
            column(t.space.s4)
                .p(t.space.s6)
                .child(heading("Lifespan", about, cx).flex_none())
                .child(in_place(is_there, px(240.0), forecasts)),
        )
    }
}
