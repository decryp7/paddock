//! The real `paddock-setup`, for the tests of the installer. Their build has its test seams (`paddock_setup::seams`), so that it works in a
//! folder and a part of the registry of the test. No app ships it: an app's own one is built from `paddock-setup` itself.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    paddock_proc::guardian::run_if_requested();
    std::process::exit(paddock_setup::program());
}
