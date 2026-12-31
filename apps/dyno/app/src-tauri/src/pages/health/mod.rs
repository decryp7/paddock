//! How the computer is, as a number with its reasons, and what starts when somebody signs in.

use super::dashboard;
use super::earlier::Earlier;
use super::lines::{answered, fixed, list, wide, Holds, List};
use super::parts::{column, heading, row, said, title};
use super::source::source;
use super::told::switch;
use crate::data::{self, Asked, Came, Counts, From, How, Question};
use dyno_core::health::HealthReport;
use dyno_core::protocol::{Reply, Request};
use dyno_core::report::WeeklyReport;
use dyno_core::startup::{StartupFilter, StartupOverview};
use gpui::component::scroll::ScrollableElement;
use gpui::number::Region;
use gpui::table::{Order, Sort};
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    Subscription, Task, Window,
};
use paddock_desktop::layout;
use paddock_desktop::state::Instead;
use std::time::Duration;

mod model;
#[cfg(test)]
mod tests;

/// The number changes with every alarm and measurement.
const EACH: Duration = Duration::from_secs(10);
/// The last days move slowly.
const DAYS: Duration = Duration::from_secs(600);
/// Where the choice of the person is kept.
const FILTER: &str = "health-startup";

/// The number now.
#[derive(Debug, Clone, PartialEq)]
struct Now;

impl Question for Now {
    type Answer = HealthReport;
    const COUNTS: Counts = Counts::each(EACH);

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

/// The last seven days, for how the number changed.
#[derive(Debug, Clone, PartialEq)]
struct LastDays;

impl Question for LastDays {
    type Answer = WeeklyReport;
    const COUNTS: Counts = Counts::each(DAYS);

    fn how(&self) -> How<WeeklyReport> {
        How::Ask(Request::WeeklyReport { weeks_ago: 0 }, |reply| match reply {
            Reply::Report(report) => Some(*report),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the last 7 days".into()
    }

    fn from(_: &WeeklyReport) -> From {
        From::Asked
    }
}

/// What starts at sign-in.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Startup(StartupFilter);

impl Question for Startup {
    type Answer = StartupOverview;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<StartupOverview> {
        How::Ask(Request::StartupOverview { filter: self.0 }, |reply| match reply {
            Reply::StartupOverview(overview) => Some(*overview),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        if self.0.hide_os {
            "the list without system entries"
        } else {
            "all entries"
        }
        .into()
    }

    fn from(_: &StartupOverview) -> From {
        From::Asked
    }
}

/// The page.
pub struct Health {
    now: Entity<Asked<Now>>,
    days: Entity<Asked<LastDays>>,
    startup: Entity<Asked<Startup>>,
    entries: List,
    earlier: Entity<Earlier>,
    _asks: [Task<()>; 2],
    _hears: [Subscription; 4],
}

/// Asks this, or the same again when the page is opened once more.
pub(super) fn asks<Q: Question>(asked: &Entity<Asked<Q>>, question: Q, cx: &mut App) {
    asked.update(cx, |asked, cx| {
        if asked.chosen() == Some(&question) {
            asked.again_quietly(cx);
        } else {
            asked.ask(question, cx);
        }
    });
}

/// Asks this again so often while the page is open.
pub(super) fn looks<V: 'static, Q: Question>(each: Duration, of: fn(&V) -> &Entity<Asked<Q>>, cx: &Context<V>) -> Task<()> {
    cx.spawn(async move |page, cx| loop {
        cx.background_executor().timer(each).await;
        let again = |page: &mut V, cx: &mut Context<V>| of(page).clone().update(cx, Asked::again_quietly);
        if page.update(cx, again).is_err() {
            // The page is closed.
            return;
        }
    })
}

impl Health {
    /// The page, and its questions.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let columns = vec![
            wide("program", "Program", 1.5).always().sorts(Order::Up),
            wide("where", "Where", 1.0).always().sorts(Order::Up),
            fixed("state", "At sign-in", 100.0).from_width(560.0),
        ];
        let by_name = Sort {
            column: "program",
            order: Order::Up,
        };
        let (now, days, startup) = (Asked::<Now>::kept(cx), Asked::<LastDays>::kept(cx), Asked::<Startup>::kept(cx));
        let hide_os = layout::remembered(FILTER, cx).and_then(|kept| kept.get("hideOs")?.as_bool());
        asks(&now, Now, cx);
        asks(&days, LastDays, cx);
        let filter = StartupFilter {
            hide_os: hide_os.unwrap_or_default(),
        };
        asks(&startup, Startup(filter), cx);
        let mut page = Self {
            entries: list(columns, Some(by_name), "", cx),
            earlier: cx.new(Earlier::new),
            _asks: [looks(EACH, |page: &Self| &page.now, cx), looks(DAYS, |page: &Self| &page.days, cx)],
            _hears: [
                cx.observe(&now, |_, _, cx| cx.notify()),
                cx.observe(&days, |_, _, cx| cx.notify()),
                cx.observe(&startup, |_, _, cx| cx.notify()),
                cx.subscribe(&startup, |page: &mut Self, _, _: &Came, cx| page.sees(cx)),
            ],
            now,
            days,
            startup,
        };
        page.sees(cx);
        page
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let lines = answered(&self.startup, cx).map(|all| all.entries.iter().map(model::entry).collect());
        self.entries.holds_lines(lines.unwrap_or_default(), cx);
        cx.notify();
    }

    fn chooses(&mut self, hide_os: bool, cx: &mut Context<Self>) {
        let kept = serde_json::Map::from_iter([("hideOs".to_owned(), hide_os.into())]);
        layout::remember(FILTER, kept, cx);
        asks(&self.startup, Startup(StartupFilter { hide_os }), cx);
    }

    fn score(&self, report: &HealthReport, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let standing = data::standing(cx);
        let days = self.days.read(cx);
        let week = data::all(days).shows(&standing);
        let score = dashboard::score(report, week, standing.time(), Region::get(cx), usize::MAX);
        let read = said(t.text.label, model::facts(report, standing.time())).text_color(t.colors.text_muted);
        let inside = dashboard::draw_score("health", &score, cx).child(read);
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }

    fn startup(&self, all: &StartupOverview, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let (standing, region) = (data::standing(cx), Region::get(cx));
        let muted = |words: String| said(t.text.label, words).flex_none().text_color(t.colors.text_muted);
        let list = match model::empty(all) {
            Some((id, title, about)) => Instead::nothing(id, title, about).into_any_element(),
            None => self.entries.clone().into_any_element(),
        };
        let startup = self.startup.clone();
        let again = move |cx: &mut App| startup.update(cx, Asked::again);
        column(t.space.s2)
            .size_full()
            .child(div().flex_1().min_h(px(120.0)).child(list))
            .child(muted(model::shown(all, region)))
            .children(model::left_out(all).map(|why| muted(why).debug_selector(|| "not-shown".into())))
            .children(all.coverage.clone().map(muted))
            .children(source("startup", &all.btm_via, None, again, cx))
            .children(model::login_items(all, standing.time()).map(muted))
            .into_any_element()
    }

    fn starts(&self, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let startup = self.startup.read(cx);
        let hides = startup.chosen().is_some_and(|q| q.0.hide_os);
        let page = cx.weak_entity();
        let change = move |on: &bool, _: &mut Window, cx: &mut App| {
            // conformance: dropped-error — the switch is gone with its page
            let _ = page.update(cx, |page, cx| page.chooses(*on, cx));
        };
        let label = match answered(&self.startup, cx) {
            Some(all) => format!("Hide system entries ({})", Region::get(cx).number(all.os_count.into(), 0)),
            None => "Hide system entries".into(),
        };
        let head = row(t.space.s3)
            .flex_none()
            .child(title("Start-up items", cx).flex_1())
            .child(startup.refresh("read-startup"));
        column(t.space.s2)
            .child(head)
            .child(switch("hide-system", label, "", (hides, false), change, cx).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(startup.draw("startup-shows", |all| self.startup(all, cx), cx)),
            )
    }
}

impl Render for Health {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let about = "A score with reasons, and what starts when you sign in. This page only looks.";
        let score = self.now.read(cx).draw("health-shows", |report| self.score(report, cx), cx);
        // Side by side, so that nothing that comes into the score moves the switch under the pointer.
        let parts = row(t.space.s4)
            .items_start()
            .flex_1()
            .min_h(px(0.0))
            .child(div().w(px(340.0)).h_full().flex_none().child(score))
            .child(self.starts(cx).flex_1().min_w(px(0.0)).h_full());
        column(t.space.s4)
            .size_full()
            .p(t.space.s4)
            .child(heading("Health", about, cx).flex_none())
            .child(self.earlier.clone())
            .child(parts)
    }
}
