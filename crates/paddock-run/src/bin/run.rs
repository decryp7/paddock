//! The smallest program over the crate: `run`, and the front of a tool when it is called by that tool's name.
fn main() {
    // This program run again as the guard of a command's programs: it does that and nothing else.
    paddock_proc::guardian::run_if_requested();
    let argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    // Under a name nobody knows it is `run` too.
    let code = paddock_run::program::named(&argv).unwrap_or_else(|| {
        let args: Vec<String> = argv
            .iter()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        paddock_run::program::command_line(&args, &paddock_run::program::Around::default())
    });
    paddock_run::program::leave(code)
}
