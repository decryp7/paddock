#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Starts Paddock Sample.

extern crate paddock_kit as gpui;

use paddock_desktop::tray::{Icon, Native};
use paddock_desktop::{app, notices};
use paddock_sample::SPEC;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;

fn main() -> ExitCode {
    paddock_proc::guardian::run_if_requested();
    app::run(
        SPEC,
        gpui::assets::Assets,
        |cx| {
            let icon = |events, cx: &_| Rc::new(Native::new(paddock_sample::tray::PICTURES, events, cx)) as Rc<dyn Icon>;
            paddock_sample::start(cx, icon, |cx| Arc::new(notices::Native::new(SPEC.id, SPEC.name, cx)))
        },
        |asked, cx| paddock_sample::open(&asked, cx),
    )
}
