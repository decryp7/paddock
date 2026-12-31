//! The warning before the computer sleeps or shuts down has to be seen.
//!
//! The agent shuts a computer down only when somebody could see the warning. Nobody can ask whether the system showed its notification, so
//! only a window of Dyno on the screen counts. For an action that can cost open work, Dyno brings its main window to the front, or opens it.
//! Each system may refuse the front to a program that nobody uses at that moment: macOS leaves the window where it is, Windows lets the button
//! in the taskbar blink, and on Linux the desktop mostly marks the window as wanting something. The window still counts as seen then, because
//! nobody can ask whether another one covers it.

use crate::data;
use crate::pages::told::{last_sent, Told};
use dyno_core::power::idle::{loses_open_work, IdleView};
use dyno_core::power::PowerView;
use dyno_core::protocol::{Reply, Request};
use dyno_core::time::Timestamp;
use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use paddock_desktop::notices;
use std::time::Duration;

/// So long until the next look for a window. The shortest warning is 30 seconds.
const LOOKS: Duration = Duration::from_millis(500);

/// Watches the countdowns as long as the program runs.
struct Warning {
    /// The countdown that runs, by its end.
    ends: Option<Timestamp>,
    tells: Option<Task<()>>,
    _hears: Subscription,
}

struct Kept(#[expect(dead_code, reason = "keeps it alive")] Entity<Warning>);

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
        let needs_a_window = loses_open_work(action, std::env::consts::OS);
        self.tells = Some(cx.spawn(async move |_, cx| {
            // Whoever works in a window of Dyno sees the warning there.
            if needs_a_window && cx.update(|cx| cx.active_window().is_none()) {
                cx.update(|cx| drop(super::show(cx)));
            }
            // The news that the countdown is over ends this, and so does its time when no news comes.
            let mut said = false;
            while cx.update(|cx| data::standing(cx).time()) < deadline {
                if cx.update(|cx| notices::in_a_window(cx)) {
                    let read = |reply| matches!(reply, Reply::Power(_)).then_some(());
                    let told = cx.update(|cx| data::act(Request::PowerCountdownSeen { deadline }, read, cx));
                    match told.await.problem() {
                        None => return,
                        Some(why) if !std::mem::replace(&mut said, true) => {
                            log::warn!("the agent has not heard that the warning can be seen: {}", why.message);
                        }
                        Some(_) => {}
                    }
                }
                cx.background_executor().timer(LOOKS).await;
            }
        }));
    }
}
