//! Keeping the computer awake, putting it to sleep, waking it and others, and what that costs.
//!
//! The agent decides and does all of it. The tabs show its state, which it sends again at each change, and ask it to begin or to stop
//! something.

use super::parts::{column, heading, note, row, said, text, Tone};
use super::tabs::{Tab, Tabs};
use super::told::{last_sent, switch, ticks, Does, Newer, Told};
use gpui::button::{Button, Kind};
use gpui::theme::Theme;
use gpui::{div, px, App, AppContext, Context, Div, IntoElement, ParentElement, Render, Stateful, Styled, Window};
use paddock_desktop::settings;

mod awake;
mod awake_model;
mod device_form;
mod devices;
mod devices_model;
mod energy;
mod energy_model;
mod schedule;
mod schedule_form;
mod schedule_model;
mod sleep;
mod sleep_model;
#[cfg(test)]
mod tests;

pub(super) static TABS: [Tab; 5] = [
    Tab {
        id: "tab-awake",
        name: "Keep awake",
        opens: |window, cx| cx.new(|cx| awake::Awake::new(window, cx)).into(),
    },
    Tab {
        id: "tab-rules",
        name: "Sleep and shut down",
        opens: |window, cx| cx.new(|cx| sleep::Sleep::new(window, cx)).into(),
    },
    Tab {
        id: "tab-energy",
        name: "Energy",
        opens: |_, cx| cx.new(energy::Energy::new).into(),
    },
    Tab {
        id: "tab-devices",
        name: "Wake devices",
        opens: |_, cx| cx.new(devices::Devices::new).into(),
    },
    Tab {
        id: "tab-schedule",
        name: "Schedule",
        opens: |_, cx| cx.new(schedule::Schedule::new).into(),
    },
];

/// The page shows the tab with this id when it is opened next.
pub(super) fn turns_to(id: &str, cx: &mut App) {
    if let Some(tab) = TABS.iter().position(|tab| tab.id == id) {
        super::tabs::turns_to::<Power>(tab, cx);
    }
}

/// What the tabs are for, in their order.
const ABOUT: [&str; 5] = [
    "Keep your computer awake when you ask. Dyno holds it for you and lets go when the time is up, the program quits or you stop it.",
    "Sleep, hibernate or shut down when you are away, with a warning and a Cancel first. Off until you turn it on.",
    "How long this computer was on and asleep, and an estimate of the energy from the numbers you give.",
    "Wake computers on your network that are asleep or off, by sending them a Wake-on-LAN packet.",
    "Wake this computer at a time you choose, and then stay awake, wake other computers or run a job.",
];

/// The page.
pub struct Power {
    tabs: Tabs<Self>,
}

impl Power {
    /// The page as it was left.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            tabs: Tabs::new(&TABS, window, cx),
        }
    }
}

impl Render for Power {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        column(t.space.s3)
            .size_full()
            .p(t.space.s4)
            .child(heading("Power", ABOUT[self.tabs.now()], cx))
            .child(self.tabs.buttons(|page| &mut page.tabs, cx))
            .child(div().flex_1().min_h(px(0.0)).children(self.tabs.view()))
    }
}

/// Names and what is known of them, one below the other.
fn facts(facts: Vec<(&'static str, String)>, cx: &App) -> Div {
    let t = Theme::get(cx);
    column(t.space.s1).children(facts.into_iter().map(|(name, says)| {
        row(t.space.s3)
            .items_start()
            .child(
                text(t.text.body)
                    .w(px(150.0))
                    .flex_none()
                    .text_color(t.colors.text_muted)
                    .child(name),
            )
            .child(said(t.text.body, says).flex_1().min_w(px(0.0)))
    }))
}

/// That a part is turned off in Dyno's own settings, with the way there.
fn off_in_settings(words: &'static str, section: &'static str, cx: &App) -> Stateful<Div> {
    let open = Button::new("open-settings", Kind::Quiet, "Open settings").on_click(move |_, _, cx| drop(settings::show_at(section, cx)));
    note("off-in-settings", Tone::Info, words, cx).child(open)
}
