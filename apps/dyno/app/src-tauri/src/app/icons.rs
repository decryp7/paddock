//! The icons in the menu bar, the taskbar or the panel, with their menu and their popup.

use super::{quit_and_stop, show, Dyno};
use crate::data;
use crate::front::{Front, Push};
use crate::health::Hub;
use crate::popover::view::{Popup, WIDTH};
use crate::tray_edge::{self, Edge};
use crate::tray_hint;
use crate::tray_menu::{self, Act};
use dyno_core::tray_host::TrayAvailability;
use futures::channel::mpsc::UnboundedReceiver;
use futures::StreamExt;
use gpui::{App, AppContext};
use paddock_desktop::tray::{self, Events, Icon, Item, Popover, Program};
use paddock_desktop::windows;
use std::rc::Rc;
use std::sync::Arc;

/// Shows what stands in `edge` from now on, on the icons that `make` gives.
pub(super) fn start(
    edge: Arc<Edge>,
    mut called: UnboundedReceiver<()>,
    (front, hub): (Arc<dyn Front>, Hub),
    make: impl FnOnce(Events, &App) -> Rc<dyn Icon>,
    cx: &mut App,
) {
    let program = Program {
        show: Box::new(|cx| drop(show(cx))),
        quit: Box::new(windows::quit),
        act: Box::new(chosen),
        popover: Some(Popover {
            width: WIDTH,
            build: Box::new(|_, cx| {
                let shell = cx.global::<Dyno>().started.shell.clone();
                cx.new(|cx| Popup::new(shell, cx)).into()
            }),
        }),
        seen: Box::new(move |seen, _| {
            // Only a desktop on Linux can be without a place for icons. On Windows one that is late has only not come yet.
            if cfg!(target_os = "linux") {
                let now = if seen {
                    log::info!("the desktop shows the tray icons");
                    TrayAvailability::Shown
                } else {
                    log::warn!("the desktop shows no tray icons: no panel takes them");
                    TrayAvailability::no_host()
                };
                hub.report_tray(&now);
                front.tell(Push::Tray(now));
            }
        }),
    };
    let (view, items) = edge.take();
    let shown = names(&items);
    tray::start(&view, items, program, cx, make);
    hint(&shown, cx);
    // It ends with the program: the link is there as long as that.
    let link = data::link(cx).downgrade();
    cx.spawn(async move |cx| {
        let mut last = None;
        while called.next().await.is_some() {
            let drawn = link.update(cx, |_, cx| {
                let (view, items) = edge.take();
                let shown = names(&items);
                let refused = tray::set_items(items, cx).and_then(|()| tray::set(&view, cx)).err();
                let why = refused.map(|e| format!("{e:#}"));
                // It is tried again with each change, so the same words would come each second.
                if let Some(why) = why.as_ref().filter(|why| last.as_ref() != Some(*why)) {
                    log::warn!("the tray icons don't show what is new: {why}");
                }
                if why.is_none() {
                    hint(&shown, cx);
                }
                last = why;
            });
            if drawn.is_err() {
                return;
            }
        }
    })
    .detach();
}

/// Without an item Dyno's own icon stands there.
fn names(items: &[Item]) -> Vec<String> {
    if items.is_empty() {
        vec![tray_edge::PICTURES.id.to_owned()]
    } else {
        items.iter().map(|item| item.id.clone()).collect()
    }
}

/// Only Windows hides new icons.
fn hint(names: &[String], cx: &mut App) {
    if cfg!(windows) {
        tray_hint::tell(names, cx);
    }
}

/// An entry of the menu that is Dyno's own.
fn chosen(id: &str, cx: &mut App) {
    let shell = cx.global::<Dyno>().started.shell.clone();
    match tray_menu::chosen(id, &shell) {
        Some(Act::Open) => drop(show(cx)),
        Some(Act::QuitAndStop) => quit_and_stop(cx),
        None => {}
    }
}

#[cfg(test)]
mod tests;
