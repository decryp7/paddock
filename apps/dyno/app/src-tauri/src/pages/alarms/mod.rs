//! Alarms: what is open, what happened, and the rules.

use super::parts::{column, heading};
use super::tabs::{Tab, Tabs};
use gpui::theme::Theme;
use gpui::{div, px, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window};

mod active;
mod asks;
mod details;
mod history;
mod list;
mod model;
mod rule_window;
mod rules;
#[cfg(test)]
mod tests;

/// Where the rules stand among the tabs.
#[cfg_attr(not(test), expect(dead_code, reason = "for `adds_rule`"))]
const RULES: usize = 2;

static TABS: [Tab; 3] = [
    Tab {
        id: "tab-active",
        name: "Active",
        opens: |window, cx| cx.new(|cx| active::Active::new(window, cx)).into(),
    },
    Tab {
        id: "tab-history",
        name: "History",
        opens: |_, cx| cx.new(history::History::new).into(),
    },
    Tab {
        id: "tab-rules",
        name: "Rules",
        opens: |window, cx| cx.new(|cx| rules::Rules::new(window, cx)).into(),
    },
];

/// The page.
pub struct Alarms {
    tabs: Tabs<Self>,
}

impl Alarms {
    /// The page as it was left.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            tabs: Tabs::new(&TABS, window, cx),
        }
    }

    /// Shows the rules and the form of a new one, for the command palette.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the command palette, which comes with the main window, calls it")
    )]
    pub(in crate::pages) fn adds_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.opens(RULES, window, cx);
        rules::adds(window, cx);
    }
}

impl Render for Alarms {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        column(t.space.s3)
            .size_full()
            .p(t.space.s6)
            .child(heading("Alarms", "What Dyno watches, and what it has raised.", cx).flex_none())
            .child(self.tabs.buttons(|page| &mut page.tabs, cx))
            .child(div().flex_1().min_h(px(0.0)).children(self.tabs.view()))
    }
}
