#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Starts Dyno.

fn main() -> std::process::ExitCode {
    paddock_proc::guardian::run_if_requested();
    dyno_app_lib::app::run()
}
