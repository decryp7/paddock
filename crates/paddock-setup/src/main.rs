//! `paddock-setup.exe`: the entry point. Everything is in the library; this file only turns the command line into a
//! [`paddock_setup::args::Command`], runs it and exits with its code.
//!
//! A GUI-subsystem program on Windows: the installer, the uninstaller and the updater start it on every user's PC, and a
//! console-subsystem program opens a command prompt window when it is started without redirection (`Exec` in NSIS, `ShellExecute`
//! by the app). Its output still reaches whoever redirected it (`nsExec`, a pipe, a file): redirected standard handles are
//! inherited and kept. Run by hand from a terminal it attaches to that terminal's console (see `paddock_proc::console`); started
//! by a program without redirection it prints nothing, and `setup.log` is the record. The bundler
//! of the GPUI apps has to check the subsystem of the staged program (roadmap 1597).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    // First of all: what is loaded later comes from Windows' own folder too, as the libraries at the start do (build.rs).
    #[cfg(windows)]
    let restricted = only_system_libraries();
    #[cfg(windows)]
    paddock_proc::console::attach_parent_console();
    #[cfg(windows)]
    if let Err(why) = restricted {
        eprintln!("paddock-setup: Windows did not limit where libraries are looked for: {why}");
        std::process::exit(paddock_setup::exit::Exit::Failed.code());
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(run(&args));
}

#[cfg(windows)]
fn run(args: &[String]) -> i32 {
    paddock_setup::native::main(args)
}

#[cfg(target_os = "linux")]
fn run(args: &[String]) -> i32 {
    paddock_setup::linux::main(args)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn run(_args: &[String]) -> i32 {
    eprintln!("paddock-setup runs on Windows and Linux only");
    paddock_setup::exit::Exit::Failed.code()
}

#[cfg(windows)]
fn only_system_libraries() -> std::io::Result<()> {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
    };
    // SAFETY: the call takes a documented number and no memory of ours.
    match unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } {
        0 => Err(std::io::Error::last_os_error()),
        _ => Ok(()),
    }
}
