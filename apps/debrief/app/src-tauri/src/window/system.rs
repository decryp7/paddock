//! What Debrief's services want of the system, from any thread: the icon, a message on the desktop, the end. The window's thread does it
//! with the kit's parts.

use super::{desk, tray};
use crate::browser::placement::{Display, Rect};
use crate::desk::System;
use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use futures::StreamExt;
use gpui::App;
use paddock_desktop::notices::{self, NewNotice, NoticeScope, NoticeSeverity};
use paddock_desktop::windows;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

enum Wish {
    Tray,
    Say { title: String, body: String },
    End,
}

/// The services' end.
pub struct Wishes {
    tell: UnboundedSender<Wish>,
    /// There is an icon, as far as is known.
    icon_seen: Arc<AtomicBool>,
}

/// The window's end, for [`start`].
pub struct Wished {
    told: UnboundedReceiver<Wish>,
    icon_seen: Arc<AtomicBool>,
}

/// Both ends.
pub fn new() -> (Wishes, Wished) {
    let (tell, told) = unbounded();
    let icon_seen = Arc::<AtomicBool>::default();
    let wishes = Wishes {
        tell,
        icon_seen: icon_seen.clone(),
    };
    (wishes, Wished { told, icon_seen })
}

impl Wishes {
    fn wish(&self, wish: Wish) -> Result<(), String> {
        self.tell.unbounded_send(wish).map_err(|_| "Debrief is ending".to_string())
    }
}

impl System for Wishes {
    /// Not known: only the AI's browser asks, and it opens in the middle of the screen then.
    fn place(&self, _: &str) -> Option<(Rect, Vec<Display>)> {
        None
    }

    fn make_tray(&self) {
        // The start asks at once whether it may stay without a window. When nobody can see the icon after all, the kit shows the window.
        self.icon_seen.store(true, Ordering::SeqCst);
        // Only an ending program doesn't listen, and it needs no icon.
        gpui::if_there(self.wish(Wish::Tray));
    }

    fn has_tray(&self) -> bool {
        self.icon_seen.load(Ordering::SeqCst)
    }

    fn notify(&self, title: &str, body: &str) -> Result<(), String> {
        self.wish(Wish::Say {
            title: title.to_string(),
            body: body.to_string(),
        })
    }

    /// The kit asks with its first message on the desktop.
    fn ask_to_notify(&self) {}

    /// The kit holds the place until the process is gone. A start that takes over from this one waits for that.
    fn give_up_place(&self) {}

    fn take_place_back(&self) -> Result<(), String> {
        Ok(())
    }

    fn end(&self) {
        gpui::if_there(self.wish(Wish::End));
    }
}

/// Does what was wished up to now, and the rest as it comes. `icon` makes the icon, once.
pub fn start(wished: Wished, icon: tray::Make, cx: &mut App) {
    let Wished { mut told, icon_seen } = wished;
    let mut icon = Some(icon);
    let task = cx.spawn(async move |cx| {
        while let Some(wish) = told.next().await {
            cx.update(|cx| match wish {
                Wish::Tray => {
                    if let Some(make) = icon.take() {
                        tray::start(make, icon_seen.clone(), cx);
                    }
                }
                Wish::Say { title, body } => say(title, body, cx),
                Wish::End => windows::quit(cx),
            });
        }
    });
    super::listens(task, cx);
}

/// The kit shows it in the window, or on the desktop when no window is in front.
fn say(title: String, body: String, cx: &mut App) {
    let cause = format!("desktop:{title}");
    let new = NewNotice::new(cause, notices::PROGRAM, NoticeSeverity::Info, title, NoticeScope::App);
    notices::post(new.body(body), cx);
}

/// Shows the window that the person used last.
pub(super) fn show(cx: &mut App) {
    let front = desk::front(cx).to_string();
    drop(desk::show(&front, cx));
}
