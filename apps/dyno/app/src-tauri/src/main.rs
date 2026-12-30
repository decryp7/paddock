#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Starts Dyno.

fn main() -> std::process::ExitCode {
    dyno_app_lib::app::run(&dyno_core::edition::RELEASE)
}
