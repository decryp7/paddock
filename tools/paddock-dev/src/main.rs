//! `paddock-dev`, the developer and CI tool (ADR 0022). `./dev` builds or fetches this binary and runs it.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

fn main() {
    // This program run again as the guard of a step's programs: it does that and nothing else.
    paddock_proc::guardian::run_if_requested();
    paddock_run::warnings::hear();
    let argv: Vec<_> = std::env::args_os().collect();
    // Called by the name of a tool it stands in front of, or as `run`: it is that and nothing of ./dev's, so no folder, setting, log or
    // repository is looked at.
    if let Some(code) = paddock_run::program::named(&argv) {
        paddock_run::program::leave(code);
    }
    // First of all, before any file, pipe or process of this one: `ci slot hold` later closes exactly the descriptors it inherited.
    paddock_proc::note_inherited();
    let args = match paddock_run::program::words(argv.get(1..).unwrap_or_default()) {
        Ok(args) => args,
        Err(code) => paddock_run::program::leave(code),
    };
    // Run from the tool cache, the tool holds its own binary until it ends, so its children start a path no prune removes. Unix
    // only: Windows cannot remove a running program's link (the hold would stay until the sweep of dead runs' holds) nor its cache entry.
    #[cfg(unix)]
    paddock_dev::tool_cache::hold_self(&paddock_dev::process_env::vars().collect());
    // Ends the hold on a panic too (unwinding drops it); `exit` below runs no destructors, so the normal path drops it first.
    #[cfg(unix)]
    let hold = ReleaseOnDrop;
    let code = paddock_dev::run(&args, &mut std::io::stdout(), &mut std::io::stderr());
    #[cfg(unix)]
    drop(hold);
    std::process::exit(code);
}

/// Ends this process's own hold of the tool cache's binary when dropped ([`paddock_dev::tool_cache::release_self`]).
#[cfg(unix)]
struct ReleaseOnDrop;

#[cfg(unix)]
impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        paddock_dev::tool_cache::release_self();
    }
}
