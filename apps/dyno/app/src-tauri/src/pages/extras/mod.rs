//! More ways to look at the computer, one below each tab. A tab reads when it is opened for the first time.

use super::parts::{column, heading, row};
use dyno_core::time::Timestamp;
use gpui::button::{Button, Kind};
use gpui::theme::Theme;
use gpui::{div, px, AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window};
use lines::{Holds, List};

mod apps;
mod boot;
mod changes;
mod files;
mod gpu;
mod inventory;
mod lines;
mod maintenance;
mod read;
mod sleep;
#[cfg(test)]
mod tests;

/// One tab.
struct Tab {
    id: &'static str,
    name: &'static str,
    opens: fn(&mut Window, &mut App) -> AnyView,
}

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

/// The tab that was open when the person left the page.
#[derive(Default)]
struct Left(usize);

/// The page.
pub struct Extras {
    tab: usize,
    /// Those that were opened. They stay as they are while the person looks at another one.
    open: [Option<AnyView>; TABS.len()],
}

impl Extras {
    /// The page as it was left.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            tab: 0,
            open: Default::default(),
        };
        let left = read::kept::<Left>(cx).read(cx).0;
        page.opens(left, window, cx);
        page
    }

    fn opens(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        read::kept::<Left>(cx).update(cx, |left, _| left.0 = tab);
        if self.open[tab].is_none() {
            self.open[tab] = Some((TABS[tab].opens)(window, cx));
        }
        cx.notify();
    }
}

impl Render for Extras {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let tabs = TABS.iter().enumerate().map(|(i, tab)| {
            Button::new(tab.id, Kind::Quiet, tab.name)
                .chosen(i == self.tab)
                .on_click(cx.listener(move |page, _, window, cx| page.opens(i, window, cx)))
        });
        column(t.space.s3)
            .size_full()
            .p(t.space.s4)
            .child(heading("Extras", "More ways to look at this computer.", cx))
            .child(row(t.space.s1).flex_none().flex_wrap().children(tabs))
            .child(div().flex_1().min_h(px(0.0)).children(self.open[self.tab].clone()))
    }
}

fn now() -> Timestamp {
    Timestamp(jiff::Timestamp::now().as_millisecond())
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
