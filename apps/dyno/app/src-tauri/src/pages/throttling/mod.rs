//! Whether the processor runs slower than it could, why, and how often it did.

use super::lines::{answered, fixed, list, wide, Holds, Line, List};
use super::parts::{card, column, heading, note, row, said, text, title, Tone};
use super::words::moment;
use crate::data::{self, Asked, Came, Counts, From, How, Question};
use dyno_core::protocol::{Reply, Request};
use dyno_core::throttle::{InputStatus, Tells, ThrottleOverview};
use gpui::button::{Button, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::component::Icon;
use gpui::number::Region;
use gpui::select::selectable;
use gpui::table::{Order, Sort};
use gpui::theme::Theme;
use gpui::{div, px, AnyElement, App, Context, Div, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Task, Window};
use jiff::tz::TimeZone;
use model::Past;
use paddock_desktop::state::Instead;
use std::time::Duration;

mod model;
#[cfg(test)]
mod tests;

/// The processor can be slowed down at any time, and nobody tells the page.
const EACH: Duration = Duration::from_secs(15);

/// What the agent knows of it.
#[derive(Debug, Clone, PartialEq)]
struct Slowdowns;

impl Question for Slowdowns {
    type Answer = ThrottleOverview;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<ThrottleOverview> {
        How::Ask(Request::Throttling, |reply| match reply {
            Reply::Throttling(overview) => Some(*overview),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the processor's speed".into()
    }

    fn from(_: &ThrottleOverview) -> From {
        From::Asked
    }
}

/// The page.
pub struct Throttling {
    asked: Entity<Asked<Slowdowns>>,
    episodes: List,
    /// The rows that the table has. Only others are given to it, so that a chosen row stays chosen.
    lines: Vec<Line>,
    /// The person opened or folded what the computer reports. `None`: it is open where the page can't tell.
    open: Option<bool>,
    _asks: Task<()>,
    _hears: [Subscription; 2],
}

impl Throttling {
    /// The page, and its question.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let columns = vec![
            wide("started", "Started", 1.0).always().sorts(Order::Down),
            fixed("duration", "Duration", 120.0).always().number().sorts(Order::Down),
            fixed("cause", "Cause", 160.0).always(),
            fixed("lost", "Speed lost, average", 170.0)
                .number()
                .sorts(Order::Down)
                .from_width(620.0),
            fixed("hottest", "Highest temperature", 180.0)
                .number()
                .sorts(Order::Down)
                .from_width(800.0),
        ];
        let newest = Sort {
            column: "started",
            order: Order::Down,
        };
        let asked = Asked::<Slowdowns>::kept(cx);
        asked.update(cx, |asked, cx| {
            if asked.chosen().is_some() {
                asked.again_quietly(cx);
            } else {
                asked.ask(Slowdowns, cx);
            }
        });
        let mut page = Self {
            episodes: list(columns, Some(newest), "", cx),
            lines: Vec::new(),
            open: None,
            _asks: Self::looks(cx),
            _hears: [
                cx.observe(&asked, |_, _, cx| cx.notify()),
                cx.subscribe(&asked, |page: &mut Self, _, _: &Came, cx| page.sees(cx)),
            ],
            asked,
        };
        page.sees(cx);
        page
    }

    fn looks(cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |page, cx| loop {
            cx.background_executor().timer(EACH).await;
            let asks = |page: &mut Self, cx: &mut Context<Self>| page.asked.update(cx, |asked, cx| asked.again_quietly(cx));
            if page.update(cx, asks).is_err() {
                // The page is closed.
                return;
            }
        })
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let (now, zone, region) = (data::standing(cx).time(), TimeZone::system(), Region::get(cx));
        let past = answered(&self.asked, cx).and_then(|overview| overview.past.value());
        let lines: Vec<Line> = past
            .map(|past| past.newest.iter().map(|e| model::line(e, now, &zone, region)).collect())
            .unwrap_or_default();
        if lines != self.lines {
            self.lines.clone_from(&lines);
            self.episodes.holds_lines(lines, cx);
        }
        cx.notify();
    }

    fn overview(&self, overview: &ThrottleOverview, cx: &Context<Self>) -> AnyElement {
        let inside = column(Theme::get(cx).space.s4)
            .child(found(overview, cx))
            .child(self.past(overview, cx))
            .child(self.inputs(overview, cx));
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }

    fn past(&self, overview: &ThrottleOverview, cx: &App) -> Div {
        let t = Theme::get(cx);
        let part = column(t.space.s2).child(title("Last 30 days", cx));
        match model::past(overview, Region::get(cx)) {
            Past::Some(sum, cut) => {
                let high = self.episodes.read(cx).whole_height(cx);
                part.child(said(t.text.body, sum))
                    .children((!self.lines.is_empty()).then(|| div().h(high).flex_none().child(self.episodes.clone())))
                    .children(cut.map(|cut| said(t.text.label, cut).text_color(t.colors.text_muted)))
            }
            Past::Never => part.child(Instead::nothing(
                "no-slowdown",
                "No slowdown in the last 30 days",
                "Dyno writes one down when a busy processor stays slow for 20 seconds.",
            )),
            Past::WouldNotTell => part.child(Instead::away(
                "would-not-tell",
                "Not known",
                "Dyno would not notice a slowdown: this computer reports neither its clock speed nor a limit. See below.",
            )),
            Past::NotLookedYet => part.child(Instead::away(
                "not-looked-yet",
                "Not known yet",
                "Dyno has no slowdown from these days. It has not asked yet whether this computer reports one: it does so while the processor is busy.",
            )),
            Past::NotKnown(why) => part.child(note(
                "past-not-known",
                Tone::Warning,
                format!("The last 30 days are not known. {why}"),
                cx,
            )),
        }
    }

    fn inputs(&self, overview: &ThrottleOverview, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let open = self.open.unwrap_or(overview.tells == Tells::No);
        let label = if open { "Hide" } else { "Show" };
        let button = Button::new("inputs", Kind::Quiet, label).on_click(cx.listener(move |page, _, _, cx| {
            page.open = Some(!open);
            cx.notify();
        }));
        let head = row(t.space.s2).child(title("What this computer reports", cx)).child(button);
        let lines = open.then(|| card(cx).children(overview.inputs.iter().map(|input| reports(input, cx))));
        column(t.space.s2).child(head).children(lines)
    }
}

/// What the agent found when it looked.
fn found(overview: &ThrottleOverview, cx: &App) -> Div {
    let (t, reading) = (Theme::get(cx), &overview.reading);
    let muted = t.colors.text_muted;
    let (icon, color, _) = model::tone(reading.verdict).look(cx);
    let head = row(t.space.s2)
        .child(Icon::new(icon).flex_none().size(px(20.0)).text_color(color))
        .child(title(reading.headline.clone(), cx).flex_1().min_w(px(0.0)))
        .children(model::sure(reading).map(|sure| said(t.text.label, sure).text_color(muted)));
    let running = overview.current.as_ref().map(|episode| {
        let since = moment(episode.start, data::standing(cx).time(), &TimeZone::system(), Region::get(cx));
        said(t.text.body, model::running(episode, overview.at, &since))
    });
    let evidence = reading.evidence.iter().map(|e| {
        row(t.space.s3)
            .child(said(t.text.body, e.label.clone()).text_color(muted).w(px(180.0)).flex_none())
            .child(said(t.text.body, e.value.clone()))
    });
    card(cx)
        .child(head)
        .children(running)
        .child(text(t.text.body).child(selectable("explains", reading.explanation.clone())))
        .children(evidence)
}

fn reports(input: &InputStatus, cx: &App) -> Div {
    let t = Theme::get(cx);
    let (is, color) = if input.available {
        ("Reported", t.colors.text)
    } else {
        ("Not reported", t.colors.text_muted)
    };
    row(t.space.s3)
        .items_start()
        .child(said(t.text.body, input.label.clone()).w(px(220.0)).flex_none())
        .child(said(t.text.body, is).text_color(color).w(px(120.0)).flex_none())
        .child(
            said(t.text.body, input.detail.clone())
                .text_color(t.colors.text_muted)
                .flex_1()
                .min_w(px(0.0)),
        )
}

impl Render for Throttling {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let about = "Whether the processor is running slower than it should, and why. This page only reads.";
        let shows = self
            .asked
            .read(cx)
            .draw("throttling-shows", |overview| self.overview(overview, cx), cx);
        column(t.space.s4)
            .size_full()
            .p(t.space.s4)
            .child(heading("Throttling", about, cx).flex_none())
            .child(div().flex_1().min_h(px(0.0)).child(shows))
    }
}
