//! What Debrief's services say on their own threads reaches the window's thread here. Of a message only this much is taken: that the
//! windows, the recent files or the running work changed. So the next one need not wait for the last, and a thousand in a row cost one look.

use super::{menus, tray};
use crate::app::{Page, To};
use crate::background::TASKS_EVENT;
use crate::recent::RECENT_EVENT;
use crate::window_manager::WINDOWS_EVENT;
use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use futures::StreamExt;
use gpui::App;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The services' end.
pub struct Bus {
    call: UnboundedSender<()>,
    /// The window's thread has been called and has not looked yet.
    called: Arc<AtomicBool>,
}

/// The window's end, for [`start`].
pub struct Heard {
    calls: UnboundedReceiver<()>,
    called: Arc<AtomicBool>,
}

/// Both ends.
pub fn new() -> (Bus, Heard) {
    let (call, calls) = unbounded();
    let called = Arc::<AtomicBool>::default();
    let bus = Bus {
        call,
        called: called.clone(),
    };
    (bus, Heard { calls, called })
}

impl Page for Bus {
    fn hears(&self, _: To<'_>, message: &str, _: Value) {
        let changes_menus = [WINDOWS_EVENT, RECENT_EVENT, TASKS_EVENT].contains(&message);
        if changes_menus && !self.called.swap(true, Ordering::SeqCst) {
            // Nobody listens only when the program ends.
            gpui::if_there(self.call.unbounded_send(()));
        }
    }
}

/// From now on the menus and the icon follow.
pub fn start(heard: Heard, cx: &mut App) {
    let Heard { mut calls, called } = heard;
    cx.spawn(async move |cx| {
        while calls.next().await.is_some() {
            // First this, then the look: what changes during the look calls again.
            called.store(false, Ordering::SeqCst);
            cx.update(|cx| {
                menus::refresh(cx);
                tray::refresh(cx);
            });
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_messages_before_the_window_looks_are_one_call_and_others_are_none() {
        let (bus, mut heard) = new();
        let says = |message: &str| bus.hears(To::Everyone, message, Value::Null);
        says("debrief://something-else");
        assert!(heard.calls.try_recv().is_err(), "not a matter of the menus");
        for message in [WINDOWS_EVENT, RECENT_EVENT, TASKS_EVENT, WINDOWS_EVENT] {
            says(message);
        }
        assert!(heard.calls.try_recv().is_ok());
        assert!(heard.calls.try_recv().is_err(), "one call for all of them");
        heard.called.store(false, Ordering::SeqCst);
        says(RECENT_EVENT);
        assert!(heard.calls.try_recv().is_ok(), "after a look the next change calls again");
    }
}
