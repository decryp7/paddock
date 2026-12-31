//! What a week was like: a summary from the agent's own history, and a file of it where the person says.

use super::exports::Exports;
use super::lines::{answered, fixed, list, wide, Holds, List};
use super::parts::{card, column, heading, note, row, said, title, Tone};
use super::tabs::kept;
use crate::commands::Export;
use crate::data::{self, Asked, Came, Counts, From, How, Question};
use dyno_core::protocol::{Reply, Request};
use dyno_core::report::{ReportFormat, WeeklyReport};
use gpui::button::{Button, Kind};
use gpui::chart::{Axis, Chart, Data, Scale};
use gpui::component::scroll::ScrollableElement;
use gpui::field::{Choice, Chosen, Field};
use gpui::menu::{self, At, Entry};
use gpui::number::Region;
use gpui::table::{Order, Sort};
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, FontWeight, IntoElement, ParentElement, Render, Styled,
    Subscription, Window,
};
use jiff::tz::TimeZone;
use paddock_desktop::state::Instead;

mod model;
#[cfg(test)]
mod tests;

/// The report of the week that ended so many weeks ago.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Week(u32);

impl Question for Week {
    type Answer = WeeklyReport;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<WeeklyReport> {
        How::Ask(Request::WeeklyReport { weeks_ago: self.0 }, |reply| match reply {
            Reply::Report(report) => Some(*report),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        match self.0 {
            0 => "the last 7 days".into(),
            1 => "the week that ended a week ago".into(),
            ago => format!("the week that ended {ago} weeks ago"),
        }
    }

    fn from(_: &WeeklyReport) -> From {
        From::Asked
    }
}

/// The page.
pub struct Reports {
    report: Entity<Asked<Week>>,
    exports: Entity<Exports<Self>>,
    /// The person wants the week as a file, and it is still being read.
    wants_export: bool,
    week: Entity<Choice>,
    apps: List,
    disks: List,
    alarms: List,
    axis: Entity<Axis>,
    trend: Entity<Chart>,
    menu: menu::Open,
    _hears: [Subscription; 4],
}

impl Reports {
    /// The page with the week that was seen last, at first the newest.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (report, exports) = (Asked::<Week>::kept(cx), kept::<Exports<Self>>(cx));
        report.update(cx, |report, cx| {
            report.first(Week(0), cx);
            // "The last 7 days" are others by now.
            report.again_quietly(cx);
        });
        let chosen = report.read(cx).chosen().map_or(0, |week| week.0);
        let week = cx.new(|cx| Choice::new(Vec::new(), "", cx));
        let axis = cx.new(|_| Axis::new(0, 1));
        let columns = vec![
            wide("app", "App", 1.0).always(),
            fixed("cpu", "Processor, average", 160.0).always().number(),
            fixed("memory", "Memory, average", 150.0).number().from_width(420.0),
        ];
        let apps = list(columns, None, "", cx);
        let columns = vec![
            wide("disk", "Drive", 1.0).always(),
            fixed("free", "Free", 180.0).always().number(),
            fixed("forecast", "Forecast", 190.0).from_width(500.0),
        ];
        let disks = list(columns, None, "", cx);
        let columns = vec![
            fixed("at", "Time", 190.0).always().sorts(Order::Down),
            fixed("severity", "Severity", 100.0).always(),
            wide("title", "What", 1.0).always().sorts(Order::Up),
            wide("detail", "Details", 1.5).from_width(720.0),
        ];
        let newest = Sort {
            column: "at",
            order: Order::Down,
        };
        let alarms = list(columns, Some(newest), "", cx);
        let mut page = Self {
            _hears: [
                cx.observe(&report, |page: &mut Self, _, cx| {
                    page.goes_on(cx);
                    cx.notify();
                }),
                cx.subscribe(&report, |page: &mut Self, _, _: &Came, cx| page.sees(cx)),
                cx.observe(&exports, |_, _, cx| cx.notify()),
                cx.subscribe(&week, |page: &mut Self, _, chosen: &Chosen, cx| {
                    // conformance: dropped-error — the choice has only numbers
                    if let Ok(ago) = chosen.0.parse() {
                        page.shows(Week(ago), cx);
                    }
                }),
            ],
            trend: cx.new(|cx| Chart::new("Health score", axis.clone(), cx).scale(Scale::Zero(Some(100.0)))),
            report,
            exports,
            wants_export: false,
            week,
            apps,
            disks,
            alarms,
            axis,
            menu: None,
        };
        page.sees(cx);
        page.week.update(cx, |week, cx| week.set(&chosen.to_string(), cx));
        page
    }

    fn shows(&mut self, week: Week, cx: &mut Context<Self>) {
        self.report.update(cx, |report, cx| {
            if report.chosen() != Some(&week) {
                report.ask(week, cx);
            }
        });
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let (now, zone, region) = (data::standing(cx).time(), TimeZone::system(), Region::get(cx));
        let weeks = model::weeks(now, &zone, region);
        let report = answered(&self.report, cx).cloned();
        let tables = report.as_ref().map(|report| {
            let apps = report.top_apps.iter().map(|app| model::app(app, region)).collect();
            let disks = report.disks.iter().map(|disk| model::disk(disk, region)).collect();
            let alarms = report
                .newest_alarms
                .iter()
                .map(|alarm| model::alarm(alarm, now, &zone, region))
                .collect();
            (apps, disks, alarms)
        });
        self.week.update(cx, |week, cx| week.offer(weeks, cx));
        let (Some(report), Some((apps, disks, alarms))) = (report, tables) else {
            return cx.notify();
        };
        self.apps.holds_lines(apps, cx);
        self.disks.holds_lines(disks, cx);
        self.alarms.holds_lines(alarms, cx);
        let lines = model::trend(&report.score_trend).into_iter().collect();
        self.trend.update(cx, |trend, cx| trend.set(Data::Lines(lines), cx));
        self.axis.update(cx, |axis, cx| {
            axis.set_whole(report.from.millis(), report.to.millis());
            axis.show_whole();
            cx.notify();
        });
        cx.notify();
    }

    fn opens_menu(&mut self, click: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let entry = |label, format| {
            let page = cx.weak_entity();
            Entry::new(label, move |_, cx| {
                // conformance: dropped-error — the menu closes with its page
                let _ = page.update(cx, |page, cx| page.saves(format, cx));
            })
        };
        let entries = [entry("Markdown…", ReportFormat::Markdown), entry("Web page…", ReportFormat::Html)];
        let at = At::Point(click.position());
        menu::open(entries, at, None, |page: &mut Self| &mut page.menu, self, window, cx);
    }

    /// What "Markdown…" does. A page that was just opened reads its week first.
    pub fn exports(&mut self, cx: &mut Context<Self>) {
        self.wants_export = true;
        self.goes_on(cx);
    }

    /// Begins the export that waits for the week. When the week can't be read, the page says why, and nothing is exported.
    fn goes_on(&mut self, cx: &mut Context<Self>) {
        let report = self.report.read(cx);
        let is_there = report.current(cx).is_ok();
        if self.wants_export && (is_there || !report.is_asking()) {
            self.wants_export = false;
            if is_there {
                self.saves(ReportFormat::Markdown, cx);
            }
        }
    }

    fn saves(&mut self, format: ReportFormat, cx: &mut Context<Self>) {
        if let Some(week) = self.report.read(cx).chosen() {
            let what = Export::WeeklyReport { format, weeks_ago: week.0 };
            self.exports.update(cx, |exports, cx| exports.saves(what, cx));
        }
    }

    fn head(&self, cx: &Context<Self>) -> Div {
        let (t, report, exports) = (Theme::get(cx), self.report.read(cx), self.exports.read(cx));
        let label = if exports.is_saving() { "Saving…" } else { "Export…" };
        let export = Button::new("export", Kind::Ordinary, label)
            .off(exports.is_saving() || report.current(cx).is_err())
            .on_click(cx.listener(Self::opens_menu));
        let about = "A weekly summary from Dyno's own history. It is made on this computer and saved only where you choose.";
        let week = Field::choice("week", "", &self.week, cx).on(t.colors.bg);
        row(t.space.s3)
            .flex_none()
            .flex_wrap()
            .child(heading("Reports", about, cx).flex_1())
            .child(div().w(px(230.0)).child(week))
            .child(report.refresh("read-report"))
            .child(export)
    }

    fn report(&self, report: &WeeklyReport, cx: &App) -> AnyElement {
        let (t, region, zone) = (Theme::get(cx), Region::get(cx), TimeZone::system());
        let inside = column(t.space.s4).child(title(model::range(report, &zone, region), cx));
        let muted = |words: String| said(t.text.body, words).text_color(t.colors.text_muted);
        let hardware = (!report.hardware.is_empty()).then(|| sentences("Hardware", &report.hardware, cx));
        let inside = if report.nothing_to_report {
            // "No crash" and "no alarm" are parts of "nothing", so it is said when nobody knows that.
            let crashes = report.crashes.unavailable_reason().map(|why| {
                let words = format!("Whether an app crashed is not known. {why}");
                note("crashes-not-known", Tone::Info, words, cx)
            });
            let alarms = model::alarms_not_known(report).map(|words| note("alarms-not-known", Tone::Info, words, cx));
            inside
                .child(Instead::nothing(
                    "nothing-to-report",
                    "Nothing to report",
                    "Dyno has no history and no alarms of this week.",
                ))
                .children(crashes)
                .children(alarms)
                .children(hardware)
        } else {
            let tiles = model::tiles(report, region).map(|t| tile(t, cx));
            let trend = (report.score_trend.len() > 1).then(|| {
                card(cx)
                    .child(title("Health score over the week", cx))
                    .child(div().h(px(150.0)).flex_none().child(self.trend.clone()))
            });
            inside
                .child(div().flex().flex_wrap().gap(t.density.card_gap).children(tiles))
                .children((!report.highlights.is_empty()).then(|| sentences("Highlights", &report.highlights, cx)))
                .children(trend)
                .children((!report.top_apps.is_empty()).then(|| table("Busiest apps", &self.apps, cx)))
                .children(report.apps_left_out.clone().map(muted))
                .children((!report.disks.is_empty()).then(|| table("Drives", &self.disks, cx)))
                .child(self.attention(report, cx))
                .children(hardware)
        };
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }

    fn attention(&self, report: &WeeklyReport, cx: &App) -> Div {
        let t = Theme::get(cx);
        let muted = |words: String| said(t.text.body, words).text_color(t.colors.text_muted);
        let none = match report.alarms.value() {
            None => model::alarms_not_known(report),
            Some(found) => (found.seen == 0).then(|| "No alarm was raised this week.".to_owned()),
        };
        if let Some(none) = none {
            return column(t.space.s2).child(title("Alarms", cx)).child(muted(none));
        }
        table("Alarms", &self.alarms, cx).children(model::cut(report, Region::get(cx)).map(muted))
    }
}

fn tile(tile: model::Tile, cx: &App) -> Div {
    let t = Theme::get(cx);
    let muted = t.colors.text_muted;
    let value = match tile.value {
        Some(value) => said(t.text.title, value).font_weight(FontWeight::SEMIBOLD),
        None => said(t.text.title, "Not known").text_color(muted),
    };
    card(cx)
        .flex_1()
        .min_w(px(180.0))
        .gap(t.space.s0)
        .child(said(t.text.label, tile.name).text_color(muted))
        .child(value)
        .children(tile.more.map(|more| said(t.text.label, more).text_color(muted)))
}

fn sentences(name: &'static str, all: &[String], cx: &App) -> Div {
    let size = Theme::get(cx).text.body;
    card(cx)
        .child(title(name, cx))
        .children(all.iter().map(|one| said(size, one.clone())))
}

fn table(name: &'static str, list: &List, cx: &App) -> Div {
    let high = list.read(cx).whole_height(cx);
    column(Theme::get(cx).space.s2)
        .child(title(name, cx))
        .child(div().h(high).flex_none().child(list.clone()))
}

impl Render for Reports {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let shows = self.report.read(cx).draw("report", |report| self.report(report, cx), cx);
        column(t.space.s3)
            .size_full()
            .p(t.space.s4)
            .child(self.head(cx))
            .children(self.exports.read(cx).became(cx))
            .child(div().flex_1().min_h(px(0.0)).child(shows))
            .children(menu::shown(&self.menu))
    }
}
