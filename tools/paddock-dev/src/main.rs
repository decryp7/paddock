//! `paddock-dev`, the developer and CI tool (ADR 0022). `./dev` builds or fetches this binary and runs it.
fn main() {
    // The orphan guardian (ADR 0076, C79): `stress-load` and the other commands that start a scope's children rely on it to end them
    // when this process is killed. In the guardian's own run (started by this binary) it serves and never returns.
    paddock_proc::guardian::run_if_requested();
    // Before any file, pipe or process of this one: `ci slot hold` later closes exactly the descriptors it inherited.
    paddock_proc::note_inherited();
    let args: Vec<String> = std::env::args().skip(1).collect();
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
