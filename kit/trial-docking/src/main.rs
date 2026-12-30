#![cfg_attr(windows, windows_subsystem = "windows")]
//! The docking trial: does a real window follow the pointer, with guides above it? It never lands.

extern crate paddock_kit as gpui;

mod desk;
mod journal;
mod place;
mod trial;

use std::process::ExitCode;
use std::rc::Rc;
use std::time::Duration;

/// The trial ends by itself.
const LONGEST: Duration = Duration::from_secs(600);

fn main() -> ExitCode {
    let journal = match journal::Journal::new() {
        Ok(journal) => Rc::new(journal),
        Err(e) => {
            // Without the log the trial is worth little, so it doesn't start. On Windows nobody sees this line, but no window comes either.
            eprintln!("The log can't be written beside the program: {e}. Copy the program into a folder of your own and start it there.");
            return ExitCode::FAILURE;
        }
    };
    // When the window part hangs, its own clock does too.
    std::thread::spawn(|| {
        std::thread::sleep(LONGEST + Duration::from_secs(10));
        eprintln!("the trial didn't end by itself after ten minutes");
        std::process::exit(2);
    });
    trial::run(journal);
    ExitCode::SUCCESS
}
