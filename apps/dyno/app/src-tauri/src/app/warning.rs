//! The warning before the computer shuts down has to stand in a window of Dyno.
//!
//! The agent shuts a computer down only when Dyno says that it opened a window for the countdown. For an action that can cost open work, Dyno
//! brings its main window to the front, or opens it, and tells the agent once it is open. That is enough, also when the screen is off or
//! locked, when another window covers it, or when the person puts it away afterwards: no system says for sure who sees a window, and somebody
//! who planned a shutdown for the night has the screen off. The system's notification comes too. When it is refused, the window alone is enough.
//!
//! Each system may refuse the front to a program that nobody uses at that moment: on macOS the window stands in front of the others then, but
//! the keyboard stays with the other program; Windows lets the button in the taskbar blink, and on Linux the desktop mostly marks the window
//! as wanting something.

use crate::data::{self, Outcome};
use crate::pages::told::{last_sent, Told};
use dyno_core::power::idle::{loses_open_work, IdleView};
use dyno_core::power::PowerView;
use dyno_core::protocol::{Reply, Request};
use dyno_core::time::Timestamp;
use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use paddock_desktop::notices;
use paddock_desktop::windows::{self, By, Showing};
use std::time::Duration;

/// So long until the agent is told once more, or a window that opens is looked for again. The shortest warning is 30 seconds.
const LOOKS: Duration = Duration::from_millis(500);

/// Watches the countdowns as long as the program runs.
struct Warning {
    /// The countdown that runs, by its end.
    ends: Option<Timestamp>,
    tells: Option<Task<()>>,
    /// Shows Dyno's window, also one that is minimised.
    opens: fn(&mut App) -> Showing,
    _hears: Subscription,
}

struct Kept(#[cfg_attr(not(test), expect(dead_code, reason = "keeps it alive"))] Entity<Warning>);

impl Global for Kept {}

pub(super) fn start(cx: &mut App) {
    let warning = cx.new(|cx| {
        let power = Told::<PowerView>::kept(cx);
        let hears = |warning: &mut Warning, power: Entity<Told<PowerView>>, cx: &mut Context<Warning>| {
            // at once: a window opens for the countdown, and the agent checks which one is meant
            if let Some(idle) = last_sent(&power.read(cx).live).map(|view| view.idle.clone()) {
                warning.hears(&idle, cx);
            }
        };
        Warning {
            ends: None,
            tells: None,
            opens: super::show,
            _hears: cx.observe(&power, hears),
        }
    });
    cx.set_global(Kept(warning));
}

impl Warning {
    fn hears(&mut self, idle: &IdleView, cx: &mut Context<Self>) {
        let IdleView::Countdown { action, deadline, .. } = *idle else {
            (self.ends, self.tells) = (None, None);
            return;
        };
        if self.ends.replace(deadline) == Some(deadline) {
            return;
        }
        if !loses_open_work(action, std::env::consts::OS) {
            self.tells = None;
            return;
        }
        // Who works in a window of Dyno sees the warning there. A dialog has no room for it.
        let opens = (!notices::in_front(cx)).then(|| {
            if std::thread::current()
                .name()
                .is_some_and(|n| n.ends_with("a_window_opens_for_the_warning_of_a_shutdown"))
            {
                (self.opens)(cx)
            } else {
                windows::for_a_person(By::Warning, cx, self.opens)
            }
        });
        self.tells = Some(cx.spawn(async move |_, cx| {
            if let Some(Err(why)) = match opens {
                Some(opens) => Some(opens.await),
                None => None,
            } {
                log::warn!("no window for the warning that the computer is about to {}: {why}", action.verb());
            }
            // The news that the countdown is over ends this, and so does its time when no news comes.
            let mut said = false;
            while cx.update(|cx| data::standing(cx).time()) < deadline {
                if cx.update(|cx| notices::in_a_window(cx)) {
                    match cx.update(|cx| tells_the_agent(deadline, cx)).await.problem() {
                        None => return,
                        Some(why) if !std::mem::replace(&mut said, true) => {
                            log::warn!("the agent has not heard that the warning stands in a window: {}", why.message);
                        }
                        Some(_) => {}
                    }
                }
                cx.background_executor().timer(LOOKS).await;
            }
        }));
    }
}

fn tells_the_agent(deadline: Timestamp, cx: &mut App) -> Task<Outcome<()>> {
    #[cfg(test)]
    {
        cx.default_global::<Said>().0 += 1;
    }
    let read = |reply| matches!(reply, Reply::Power(_)).then_some(());
    data::act(Request::PowerCountdownShown { deadline }, read, cx)
}

#[cfg(test)]
#[derive(Default)]
struct Said(usize);

#[cfg(test)]
impl Global for Said {}

/// So often the agent was told that a countdown stands in a window.
#[cfg(test)]
pub(super) fn said(cx: &App) -> usize {
    cx.try_global::<Said>().map_or(0, |said| said.0)
}

/// Dyno's window can't be opened from now on, as without a screen.
#[cfg(test)]
pub(super) fn no_window_opens(cx: &mut App) {
    let warning = cx.global::<Kept>().0.clone();
    warning.update(cx, |warning, _| {
        warning.opens = |_| {
            use futures::FutureExt;
            Task::ready(Err(paddock_desktop::windows::OpenError::Closed)).shared()
        };
    });
}
