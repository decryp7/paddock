//! The smallest program over the crate: `run`, and the front of a tool when it is called by that tool's name.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

fn main() {
    // This program run again as the guard of a command's programs: it does that and nothing else.
    paddock_proc::guardian::run_if_requested();
    paddock_run::warnings::hear();
    let argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    // Under a name nobody knows it is `run` too.
    let code = paddock_run::program::named(&argv).unwrap_or_else(|| {
        match paddock_run::program::words(&argv[1..]) {
            Ok(args) => paddock_run::program::command_line(&args, &Default::default()),
            Err(code) => code,
        }
    });
    paddock_run::program::leave(code)
}
