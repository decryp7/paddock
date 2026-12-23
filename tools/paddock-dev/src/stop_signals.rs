//! Ends a run's work on Ctrl+C or SIGTERM: the signal sets a flag that the run's loops read (`./dev check --pre-push`, `./dev ci run`),
//! so the running steps end, their tables print and the process leaves in order; a second signal leaves at once. Unix: `signal-hook`;
//! Windows: `ctrlc` (as `tools/throttle` does).

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
#[cfg(windows)]
use std::sync::atomic::Ordering;

/// The exit code of a second Ctrl+C or SIGTERM: 128 + SIGINT.
#[cfg(unix)]
const SECOND_SIGNAL_EXIT: i32 = 130;

/// Ends the run on SIGINT and SIGTERM: the first sets `stop`, the second leaves with 130.
#[cfg(unix)]
pub fn stop_on_signals(stop: &Arc<AtomicBool>) {
    use signal_hook::consts::{SIGINT, SIGTERM};
    for sig in [SIGINT, SIGTERM] {
        // Registered first, so it sees the flag the second signal finds set: the first signal only sets the flag (the gates end,
        // the table prints), the second one leaves at once.
        let _ = signal_hook::flag::register_conditional_shutdown(sig, SECOND_SIGNAL_EXIT, Arc::clone(stop));
        let _ = signal_hook::flag::register(sig, Arc::clone(stop));
    }
}

/// Ends the run on Ctrl+C. Windows: Ctrl+C reaches the whole console group; the handler sets the same flag so the table prints and the gates end.
#[cfg(windows)]
pub fn stop_on_signals(stop: &Arc<AtomicBool>) {
    let flag = Arc::clone(stop);
    let _ = ctrlc::set_handler(move || {
        if flag.swap(true, Ordering::SeqCst) {
            std::process::exit(130);
        }
    });
}

/// The stop signals this process gets, handed on one by one: for a step whose command is told the same signal.
pub struct Told(Arc<std::sync::atomic::AtomicUsize>);

impl Told {
    /// Takes the stop signals from now on. The process no longer ends by them: the caller passes them on.
    #[cfg(unix)]
    pub fn listen() -> Told {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        let last = Arc::default();
        for sig in [SIGHUP, SIGINT, SIGTERM] {
            let number = usize::try_from(sig).unwrap_or_default();
            // One that cannot be taken keeps ending this process, as before.
            let _ = signal_hook::flag::register_usize(sig, Arc::clone(&last), number);
        }
        Told(last)
    }

    /// See the Unix version. Windows: a Ctrl+C is told as the interrupt it is.
    #[cfg(windows)]
    pub fn listen() -> Told {
        let last = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&last);
        let _ = ctrlc::set_handler(move || seen.store(2, Ordering::SeqCst));
        Told(last)
    }

    /// The signal that came since the last call.
    pub fn next(&self) -> Option<i32> {
        let n = self.0.swap(0, std::sync::atomic::Ordering::SeqCst);
        i32::try_from(n).ok().filter(|n| *n != 0)
    }

    /// Ends this process by `signal`, so that who waits for it sees what stopped it. Returns where the system has no signals.
    pub fn end_by(signal: i32) {
        #[cfg(unix)]
        {
            crate::tool_cache::release_self();
            let _ = signal_hook::low_level::emulate_default_handler(signal);
        }
        #[cfg(not(unix))]
        let _: i32 = signal;
    }
}
