#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Starts Paddock Sample.

extern crate paddock_kit as gpui;

use paddock_desktop::app;
use paddock_desktop::tray::Native;
use paddock_sample::SPEC;
use std::process::ExitCode;
use std::rc::Rc;

fn main() -> ExitCode {
    paddock_proc::guardian::run_if_requested();
    app::run(
        SPEC,
        gpui::assets::Assets,
        |cx| paddock_sample::start(cx, |events| Rc::new(Native::new(paddock_sample::tray::PICTURES, events))),
        |asked, cx| paddock_sample::open(&asked, cx),
    )
}
