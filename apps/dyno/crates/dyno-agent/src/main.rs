//! The `dyno-agent` program.
//!
//! A Windows release build is a GUI-subsystem program: the per-user `Run` entry starts it at logon with `run`, and a
//! console-subsystem program would open a visible command prompt for as long as it runs. A prompt does not wait for a
//! GUI program, so its output can come after the prompt and its exit code is not set in `%ERRORLEVEL%`: for
//! `--version`, `status`, `stop`, `once` and `service ...` in a terminal use the console program `dyno agent <command>`
//! (same commands, same exit codes). The bundler of the GPUI apps has to check this file's promise on the built
//! `dyno-agent.exe` (PE Subsystem is 2, GUI; roadmap 1597).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Redirected output (the app, CI, `Start-Process -RedirectStandardOutput`) works as is; a terminal's console is attached.
    paddock_proc::console::attach_parent_console();
    if let Some(code) = paddock_proc::self_test::handle("dyno-agent", env!("CARGO_PKG_VERSION"), &[]) {
        std::process::exit(code);
    }
    std::process::exit(dyno_agent::cli::main(
        &dyno_core::edition::RELEASE,
        std::env::args().skip(1).collect(),
    ));
}
