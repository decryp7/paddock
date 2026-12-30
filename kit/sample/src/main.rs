#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Starts Paddock Sample.

extern crate paddock_kit as gpui;

use paddock_desktop::tray::{Icon, Native};
use paddock_desktop::{app, login, notices};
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
            let toaster = |cx: &mut _| Arc::new(notices::Native::new(SPEC.id, SPEC.name, cx)) as _;
            paddock_sample::start(cx, icon, toaster, login::Native::new(SPEC.name, "net.decryptology.paddock.sample"))
        },
        |asked, cx| paddock_sample::open(&asked, cx),
    )
}
