//! The program `paddock-dyno-agent`.
//!
//! A Windows release build is a GUI-subsystem program: the per-user `Run` entry starts it at logon with `run`, and a
//! console-subsystem program would open a visible command prompt for as long as it runs. A prompt does not wait for a
//! GUI program, so its output can come after the prompt and its exit code is not set in `%ERRORLEVEL%`: for
//! `--version`, `status`, `stop`, `once` and `service ...` in a terminal use the console program `dyno agent <command>`
//! (same commands, same exit codes). The bundler looks at the built `paddock-dyno-agent.exe`: it opens no console
//! window, because `windows.console` of bundle.toml doesn't name it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    dyno_agent::cli::program();
}
