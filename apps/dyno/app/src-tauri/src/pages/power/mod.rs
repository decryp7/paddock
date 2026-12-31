//! Keeping the computer awake, putting it to sleep, waking it and others, and what that costs.
//!
//! The agent decides and does all of it. The tabs show its state, which it sends again at each change, and ask it to begin or to stop
//! something.

use super::parts::{column, heading, note, row, said, text, Tone};
use super::tabs::{Tab, Tabs};
use super::trouble;
use crate::data::{self, Answer, Asker, Live, News, Outcome};
use dyno_core::power::schedule::WakesView;
use dyno_core::power::PowerView;
use dyno_core::protocol::{Reply, Request};
use dyno_core::settings::Settings;
use dyno_core::wol::WolView;
use gpui::button::{Button, Kind};
use gpui::component::switch::Switch;
use gpui::component::Disableable;
use gpui::theme::Theme;
use gpui::{
    div, px, App, AppContext, Context, Div, ElementId, Entity, EventEmitter, FontWeight, Global, IntoElement, ParentElement, Render,
    SharedString, Stateful, Styled, Subscription, Task, Window,
};
use paddock_desktop::dialogs::{self, Question};
use paddock_desktop::settings;
use std::time::Duration;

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

static TABS: [Tab; 5] = [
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

/// Something that the agent sends again at each change.
trait Sent: Clone + Send + 'static {
    /// Asks for it as it is.
    const ASKS: Request;
    fn of(reply: Reply) -> Option<Self>;
}

macro_rules! sent {
    ($what:ty, $ask:ident, $reply:ident) => {
        impl Sent for $what {
            const ASKS: Request = Request::$ask;
            fn of(reply: Reply) -> Option<Self> {
                match reply {
                    Reply::$reply(it) => Some(*it),
                    _ => None,
                }
            }
        }
    };
}

sent!(PowerView, PowerState, Power);
sent!(Settings, Settings, Settings);
sent!(WolView, WolDevices, Wol);
sent!(WakesView, PowerWakes, PowerWakes);

/// The newest of what the agent sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Newer;

/// One thing that the agent sends again at each change, kept for as long as the program runs.
struct Told<T> {
    live: Live<T>,
    asker: Asker,
    asks: Option<Task<()>>,
    /// Some was sent while the answer was on its way. Nobody can tell which of the two is newer, so it is asked once more.
    crossed: bool,
    _news: Subscription,
}

impl<T: Sent> EventEmitter<Newer> for Told<T> {}

impl<T: Sent> Told<T>
where
    News: EventEmitter<Answer<T>>,
{
    /// The one of this program. Whoever shows it has it asked for again: a change of the settings from the command line is not sent.
    fn kept(cx: &mut App) -> Entity<Self> {
        struct Kept<T>(Entity<Told<T>>);
        impl<T: 'static> Global for Kept<T> {}
        if let Some(kept) = cx.try_global::<Kept<T>>() {
            let kept = kept.0.clone();
            kept.update(cx, |told, cx| told.asks_quietly(cx));
            return kept;
        }
        let new = cx.new(|cx| {
            let mut told = Self {
                live: Live::told(),
                asker: Asker::new(cx, Self::asks),
                asks: None,
                crossed: false,
                _news: data::news::<T, Self>(cx, |told, news, cx| {
                    told.crossed = told.asks.is_some();
                    told.came(news, cx);
                }),
            };
            told.asks(cx);
            told
        });
        cx.set_global(Kept(new.clone()));
        new
    }

    fn asks(&mut self, cx: &mut Context<Self>) {
        self.live.asks();
        self.begins(cx);
        cx.notify();
    }

    fn asks_quietly(&mut self, cx: &mut Context<Self>) {
        if self.asks.is_none() {
            self.live.asks_quietly();
            self.begins(cx);
        }
    }

    fn begins(&mut self, cx: &mut Context<Self>) {
        self.crossed = false;
        let answer = self.asker.ask(T::ASKS, T::of, cx);
        self.asks = Some(cx.spawn(async move |told, cx| {
            let answer = answer.await;
            // conformance: dropped-error — the program ends
            let _ = told.update(cx, |told: &mut Self, cx| {
                told.asks = None;
                if told.crossed {
                    told.asks_quietly(cx);
                } else {
                    told.came(answer, cx);
                }
            });
        }));
    }

    fn came(&mut self, answer: Answer<T>, cx: &mut Context<Self>) {
        self.live.came(answer);
        cx.emit(Newer);
        cx.notify();
    }
}

/// Draws the tab again so often, for times that pass.
fn ticks<V: 'static>(each: Duration, cx: &Context<V>) -> Task<()> {
    cx.spawn(async move |tab, cx| loop {
        cx.background_executor().timer(each).await;
        if tab.update(cx, |_, cx| cx.notify()).is_err() {
            // The page is closed.
            return;
        }
    })
}

/// What the person asked for on a tab: one thing at a time, and why it didn't work.
#[derive(Default)]
struct Does {
    now: bool,
    problem: Option<String>,
}

impl Does {
    /// Waits for what was begun. `then` hears whether it worked; the new state itself is sent by the agent.
    fn waits<V: 'static, T: 'static>(
        begun: Task<Outcome<T>>,
        does: fn(&mut V) -> &mut Does,
        then: impl FnOnce(&mut V, Outcome<T>, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) {
        cx.spawn(async move |tab, cx| {
            let outcome = begun.await;
            // conformance: dropped-error — the person left the page; the agent has done it or has refused it
            let _ = tab.update(cx, |tab, cx| {
                *does(tab) = Does {
                    now: false,
                    problem: outcome.problem().map(trouble::said),
                };
                then(tab, outcome, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The same for a form in a window of its own: it closes once it is saved, and else stays with what was typed.
    fn closes<V: 'static, T: 'static>(begun: Task<Outcome<T>>, does: fn(&mut V) -> &mut Does, window: &Window, cx: &mut Context<V>) {
        let window = window.window_handle();
        let then = move |form: &mut V, _, cx: &mut Context<V>| {
            if does(form).problem.is_none() {
                // conformance: dropped-error — the person closed the window already
                cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.remove_window())));
            }
        };
        Self::waits(begun, does, then, cx);
    }

    /// Asks the person first, and sends `request` when they choose anything but "Cancel".
    fn once_sure<V: 'static>(question: Question, request: Request, does: fn(&mut V) -> &mut Does, window: &Window, cx: &mut Context<V>) {
        let asked = dialogs::ask(window.window_handle(), question, cx);
        cx.spawn(async move |tab, cx| {
            let answer = asked.await;
            // conformance: dropped-error — the person left the page
            let _ = tab.update(cx, |tab: &mut V, cx| match answer {
                Ok(Some(_)) if does(tab).begins() => {
                    let done = |reply| matches!(reply, Reply::Wol(_) | Reply::PowerWakes(_)).then_some(());
                    Self::waits(data::act(request, done, cx), does, |_, _, _| {}, cx);
                }
                Ok(_) => {}
                Err(e) => {
                    does(tab).problem = Some(e.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The person can do the next thing, or not yet.
    fn begins(&mut self) -> bool {
        if self.now {
            return false;
        }
        *self = Self { now: true, problem: None };
        true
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

/// A switch with its words before it.
fn switch(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    about: &'static str,
    (on, off): (bool, bool),
    change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let t = Theme::get(cx);
    let label = label.into();
    let words = column(px(0.0))
        .flex_1()
        .min_w(px(0.0))
        .child(said(t.text.body, label.clone()).font_weight(FontWeight::MEDIUM))
        .children((!about.is_empty()).then(|| said(t.text.label, about).text_color(t.colors.text_muted)));
    let switch = Switch::new(id)
        .checked(on)
        .disabled(off)
        .accessibility_label(label)
        .on_change(change);
    row(t.space.s3).child(words).child(switch)
}

/// That a part is turned off in Dyno's own settings, with the way there.
fn off_in_settings(words: &'static str, section: &'static str, cx: &App) -> Stateful<Div> {
    let open = Button::new("open-settings", Kind::Quiet, "Open settings").on_click(move |_, _, cx| drop(settings::show_at(section, cx)));
    note("off-in-settings", Tone::Info, words, cx).child(open)
}
