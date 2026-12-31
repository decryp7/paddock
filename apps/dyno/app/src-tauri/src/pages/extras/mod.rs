//! More ways to look at the computer, one below each tab. A tab reads when it is opened for the first time.

use super::parts::{column, heading};
use super::tabs::{kept, Tab, Tabs};
use crate::data::{self, Asked, Came, Question};
use crate::pages::lines::{Holds, List};
use gpui::button::{Button, Kind};
use gpui::theme::Theme;
use gpui::{div, px, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window};
use jiff::civil::Date;
use jiff::tz::TimeZone;

mod apps;
mod boot;
mod changes;
mod files;
mod gpu;
mod inventory;
mod maintenance;
mod sleep;
#[cfg(test)]
mod tests;

static TABS: [Tab; 8] = [
    Tab {
        id: "tab-changes",
        name: "What changed",
        opens: |_, cx| cx.new(changes::Changes::new).into(),
    },
    Tab {
        id: "tab-sleep",
        name: "Sleep",
        opens: |_, cx| cx.new(sleep::Sleep::new).into(),
    },
    Tab {
        id: "tab-boot",
        name: "Boot",
        opens: |_, cx| cx.new(boot::Boot::new).into(),
    },
    Tab {
        id: "tab-apps",
        name: "Apps",
        opens: |_, cx| cx.new(apps::Apps::new).into(),
    },
    Tab {
        id: "tab-gpu",
        name: "GPU",
        opens: |_, cx| cx.new(gpu::Gpu::new).into(),
    },
    Tab {
        id: "tab-files",
        name: "Files",
        opens: |_, cx| cx.new(files::Files::new).into(),
    },
    Tab {
        id: "tab-inventory",
        name: "Inventory",
        opens: |window, cx| cx.new(|cx| inventory::Inventory::new(window, cx)).into(),
    },
    Tab {
        id: "tab-maintenance",
        name: "Maintenance",
        opens: |window, cx| cx.new(|cx| maintenance::Maintenance::new(window, cx)).into(),
    },
];

/// The page.
pub struct Extras {
    tabs: Tabs<Self>,
}

impl Extras {
    /// The page as it was left.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            tabs: Tabs::new(&TABS, window, cx),
        }
    }
}

impl Render for Extras {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        column(t.space.s3)
            .size_full()
            .p(t.space.s4)
            .child(heading("Extras", "More ways to look at this computer.", cx))
            .child(self.tabs.buttons(|page| &mut page.tabs, cx))
            .child(div().flex_1().min_h(px(0.0)).children(self.tabs.view()))
    }
}

/// Calls `sees` after each answer, and draws the tab again when anything about the question changes.
fn hears<V: 'static, Q: Question>(asked: &Entity<Asked<Q>>, sees: fn(&mut V, &mut Context<V>), cx: &mut Context<V>) -> [Subscription; 2] {
    let came = cx.subscribe(asked, move |tab, _, _: &Came, cx| sees(tab, cx));
    [came, cx.observe(asked, |_, _, cx| cx.notify())]
}

/// The day it is, for words such as "Yesterday" in rows that are made only when an answer comes.
fn today(cx: &App) -> Option<Date> {
    // conformance: dropped-error — a clock beyond all calendars has no day, and the rows then say only the time
    let now = jiff::Timestamp::from_millisecond(data::standing(cx).time().millis()).ok()?;
    Some(now.to_zoned(TimeZone::system()).date())
}

/// Opens and folds all groups of a table.
fn folds(list: &List, off: bool, _: &App) -> [Button; 2] {
    [("open-all", "Expand all", true), ("fold-all", "Collapse all", false)].map(|(id, label, open)| {
        let list = list.clone();
        Button::new(id, Kind::Quiet, label)
            .off(off)
            .on_click(move |_, _, cx| list.opens_all(open, cx))
    })
}
