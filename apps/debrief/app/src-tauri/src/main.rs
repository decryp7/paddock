#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Starts Debrief.

/// Reading files in and analysing them allocates for each event; there mimalloc is faster than the heap of Windows (ADR 0014).
#[global_allocator]
static GLOBAL: debrief_alloc::MiMalloc = debrief_alloc::MiMalloc;

fn main() -> std::process::ExitCode {
    paddock_proc::guardian::run_if_requested();
    debrief_alloc::tune();
    debrief_app_lib::window::program::run()
}
