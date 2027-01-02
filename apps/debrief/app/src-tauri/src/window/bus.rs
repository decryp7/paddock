//! What Debrief's services say on their own threads reaches the window's thread here. Of most messages only this much is taken: that the
//! windows, the recent files or the running work changed. So the next one need not wait for the last, and a thousand in a row cost one look.
//! Files that come to a window are told one by one.

use super::{files, menus, tray};
use crate::app::{Page, To};
use crate::background::TASKS_EVENT;
use crate::recent::RECENT_EVENT;
use crate::window_manager::{OPEN_ASK_EVENT, WINDOWS_EVENT};
use crate::windows::OPEN_EVENT;
use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use futures::StreamExt;
use gpui::App;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// What the window's thread has to do.
#[derive(Debug, PartialEq, Eq)]
enum Call {
    /// Look again at what the menus and the icon show.
    Look,
    /// Files wait in the window with this label.
    Files(String),
    /// Ask in the window with this label where the files with these names open.
    Ask(String, Vec<String>),
}

/// The services' end.
pub struct Bus {
    call: UnboundedSender<Call>,
    /// The window's thread has been called and has not looked yet.
    called: Arc<AtomicBool>,
}

/// The window's end, for [`start`].
pub struct Heard {
    calls: UnboundedReceiver<Call>,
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
    fn hears(&self, to: To<'_>, message: &str, payload: Value) {
        let call = match (message, to) {
            (WINDOWS_EVENT | RECENT_EVENT | TASKS_EVENT, _) if !self.called.swap(true, Ordering::SeqCst) => Call::Look,
            (OPEN_EVENT, To::Window(label)) => Call::Files(label.to_string()),
            (OPEN_ASK_EVENT, To::Window(label)) => {
                let names = payload["names"].as_array().into_iter().flatten();
                Call::Ask(
                    label.to_string(),
                    names.filter_map(|name| Some(name.as_str()?.to_string())).collect(),
                )
            }
            _ => return,
        };
        // Nobody listens only when the program ends.
        gpui::if_there(self.call.unbounded_send(call));
    }
}

/// From now on the menus and the icon follow.
pub fn start(heard: Heard, cx: &mut App) {
    let Heard { mut calls, called } = heard;
    let task = cx.spawn(async move |cx| {
        while let Some(call) = calls.next().await {
            cx.update(|cx| match call {
                Call::Look => {
                    // First this, then the look: what changes during the look calls again.
                    called.store(false, Ordering::SeqCst);
                    menus::refresh(cx);
                    tray::refresh(cx);
                }
                Call::Files(label) => files::wait(&label, cx),
                Call::Ask(label, names) => files::asks(label, names, cx),
            });
        }
    });
    super::listens(task, cx);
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

    #[test]
    fn files_are_told_for_the_window_that_they_came_to() {
        let (bus, mut heard) = new();
        bus.hears(To::Window("w-2"), OPEN_EVENT, Value::Null);
        bus.hears(
            To::Window("main"),
            OPEN_ASK_EVENT,
            serde_json::json!({ "count": 2, "names": ["a.log", "b"] }),
        );
        assert_eq!(heard.calls.try_recv().unwrap(), Call::Files("w-2".into()));
        assert_eq!(
            heard.calls.try_recv().unwrap(),
            Call::Ask("main".into(), vec!["a.log".into(), "b".into()])
        );
    }

    #[gpui::test]
    fn what_a_thread_still_says_after_the_end_of_the_program_reaches_nobody(cx: &mut gpui::TestAppContext) {
        let (bus, heard) = new();
        let program = cx.new_app();
        program.update(|cx| start(heard, cx));
        program.run_until_parked();
        drop(program);
        bus.hears(To::Window("main"), OPEN_EVENT, Value::Null);
        cx.run_until_parked();
    }
}
