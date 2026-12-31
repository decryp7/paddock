//! Issues: what the system logged going wrong, and the programs that are new on this computer. The page only reads.

use super::parts::{column, heading, note, row, said};
use super::tabs::{kept, Tab, Tabs};
use crate::data::Asked;
use asks::{Days, Programs, Works};
use gpui::button::{Button, IconButton, Kind};
use gpui::component::IconName;
use gpui::number::Region;
use gpui::prelude::FluentBuilder;
use gpui::theme::Theme;
use gpui::{div, px, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Task, Window};
use std::time::Duration;

mod asks;
mod list;
mod log;
mod model;
mod programs;
#[cfg(test)]
mod tests;

/// Both questions are asked again so often. The agent looks at the programs every 30 seconds and at the logs every 15 minutes.
const EACH: Duration = Duration::from_secs(30);

static TABS: [Tab; 2] = [
    Tab {
        id: "tab-issues",
        name: "Issues",
        opens: |window, cx| cx.new(|cx| log::Log::new(window, cx)).into(),
    },
    Tab {
        id: "tab-programs",
        name: "New and unusual",
        opens: |_, cx| cx.new(programs::Unusual::new).into(),
    },
];

/// The page.
pub struct Issues {
    tabs: Tabs<Self>,
    log: Entity<Asked<Days>>,
    programs: Entity<Asked<Programs>>,
    works: Entity<Works>,
    /// The palette's "Export for Debrief..." waits for the issues.
    wants_export: bool,
    _sees: [Subscription; 3],
    _often: Task<()>,
}

impl Issues {
    /// The page as it was left.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (log, programs) = (Asked::<Days>::kept(cx), Asked::<Programs>::kept(cx));
        log.update(cx, |log, cx| match log.chosen() {
            Some(_) => log.again_quietly(cx),
            None => log.ask(Days::FIRST, cx),
        });
        programs.update(cx, |programs, cx| match programs.chosen() {
            Some(_) => programs.again_quietly(cx),
            None => programs.ask(Programs, cx),
        });
        let works = kept::<Works>(cx);
        Self {
            _sees: [
                cx.observe(&log, |page, _, cx| {
                    page.goes_on(cx);
                    cx.notify();
                }),
                cx.observe(&programs, |_, _, cx| cx.notify()),
                cx.observe(&works, |_, _, cx| cx.notify()),
            ],
            _often: cx.spawn(async move |page, cx| loop {
                cx.background_executor().timer(EACH).await;
                let asks = page.update(cx, |page, cx| {
                    page.log.update(cx, Asked::again_quietly);
                    page.programs.update(cx, Asked::again_quietly);
                });
                if asks.is_err() {
                    // The page was left.
                    return;
                }
            }),
            tabs: Tabs::new(&TABS, window, cx),
            wants_export: false,
            log,
            programs,
            works,
        }
    }

    /// Has the agent read the system's logs. One read at a time.
    pub(super) fn reads_the_logs(&mut self, cx: &mut Context<Self>) {
        let days = self.days(cx);
        self.works.update(cx, |works, cx| works.reads(days, cx));
    }

    /// What "Export for Debrief…" does. A page that was just opened reads its issues first.
    pub(super) fn exports_once_read(&mut self, cx: &mut Context<Self>) {
        self.wants_export = true;
        self.goes_on(cx);
    }

    /// Begins the export that waits for the issues. When they can't be read, the page says why, and nothing is exported.
    fn goes_on(&mut self, cx: &mut Context<Self>) {
        let log = self.log.read(cx);
        if self.wants_export && (log.current(cx).is_ok() || !log.is_asking()) {
            self.wants_export = false;
            self.exports(cx);
        }
    }

    /// Saves the issues of the chosen days in a file that Debrief opens.
    fn exports(&mut self, cx: &mut Context<Self>) {
        if self.can_export(cx) {
            let days = self.days(cx);
            self.works.update(cx, |works, cx| works.exports(days, cx));
        }
    }

    fn days(&self, cx: &Context<Self>) -> Days {
        self.log.read(cx).chosen().cloned().unwrap_or(Days::FIRST)
    }

    /// Without an answer nobody knows yet whether there is anything to save.
    fn can_export(&self, cx: &Context<Self>) -> bool {
        !self.works.read(cx).is_exporting() && self.log.read(cx).current(cx).is_ok()
    }
}

impl Render for Issues {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = Theme::get(cx);
        let works = self.works.read(cx);
        let about = "Crashes and other problems your system logged, and programs that are new here. This page only reads.";
        let words = if works.is_exporting() {
            "Saving…"
        } else {
            "Export for Debrief…"
        };
        let export = Button::new("export-issues", Kind::Quiet, words)
            .off(!self.can_export(cx))
            .on_click(cx.listener(|page, _, _, cx| page.exports(cx)));
        // now: the name of what the button does
        let read = Button::new("read-logs", Kind::Ordinary, "Read the system logs now")
            .off(works.is_reading())
            .on_click(cx.listener(|page, _, _, cx| page.reads_the_logs(cx)));
        let says = works.says().map(|(tone, words)| {
            let works = self.works.clone();
            note("issues-say", tone, words, cx)
                .child(IconButton::new("dismiss", IconName::Close, "Dismiss").on_click(move |_, _, cx| works.update(cx, Works::is_quiet)))
        });
        // Only the number of this moment: an old one stands in the tab, with its time.
        let new = self.programs.read(cx).current(cx).ok();
        let new = new.and_then(|new| model::how_many(new, Region::get(cx)));
        column(t.space.s3)
            .size_full()
            .p(t.space.s4)
            .child(
                row(t.space.s3)
                    .flex_none()
                    .flex_wrap()
                    .child(div().flex_1().min_w(px(0.0)).child(heading("Issues", about, cx)))
                    // They are about the logs, not about the programs.
                    .when(self.tabs.now() == 0, |head| head.child(export).child(read)),
            )
            .child(
                row(t.space.s3)
                    .flex_none()
                    .child(self.tabs.buttons(|page| &mut page.tabs, cx))
                    .children(new.map(|new| said(t.text.label, new).text_color(t.colors.text_muted))),
            )
            .children(works.runs())
            .children(says)
            .child(div().flex_1().min_h(px(0.0)).children(self.tabs.view()))
    }
}
