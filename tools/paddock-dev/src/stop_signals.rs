//! Ends a run's work on Ctrl+C, SIGTERM or SIGHUP: the signal sets a flag that the run's loops read (`./dev check --pre-push`, `./dev ci run`),
//! so the running steps end, their tables print and the process leaves in order; a second signal leaves at once. Unix: `signal-hook`;
//! Windows: `ctrlc` (as `paddock-run` does).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// The exit code of a second stop: 128 + SIGINT.
const SECOND_SIGNAL_EXIT: i32 = 130;

/// What this process does with a stop (Ctrl+C, SIGTERM, SIGHUP). There is one for the process, so whoever is asked to stop hears the same.
#[derive(Default)]
struct Listener {
    /// One came.
    stop: Arc<AtomicBool>,
    /// Nobody reads `stop` now, so the next stop ends the process as if nothing listened.
    unread: Arc<AtomicBool>,
}

static LISTENER: OnceLock<Listener> = OnceLock::new();

fn listener() -> &'static Listener {
    LISTENER.get_or_init(|| {
        let l = Listener::default();
        l.unread.store(true, Ordering::SeqCst);
        hear(&l);
        l
    })
}

/// The flag that the first stop sets from now on; the second one leaves with 130. For a program that reads it to its end.
pub fn stop_flag() -> Arc<AtomicBool> {
    let l = listener();
    l.unread.store(false, Ordering::SeqCst);
    Arc::clone(&l.stop)
}

/// Runs `step`, which reads the flag, in a program that may not read it before and after: there a stop ends the program at once, as without
/// this. Two such steps don't run side by side, except in a program that has taken [`stop_flag`].
pub fn while_heard<T>(step: impl FnOnce(&AtomicBool) -> T) -> T {
    let l = listener();
    let was = l.unread.swap(false, Ordering::SeqCst);
    let done = step(&l.stop);
    l.unread.store(was, Ordering::SeqCst);
    done
}

/// Whether a stop came that [`stop_flag`] or [`while_heard`] has heard.
pub fn came() -> bool {
    LISTENER.get().is_some_and(|l| l.stop.load(Ordering::SeqCst))
}

#[cfg(unix)]
fn hear(l: &Listener) {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    for sig in [SIGHUP, SIGINT, SIGTERM] {
        // In this order: the first stop finds the flag unset and only sets it, the second one leaves.
        let _ = signal_hook::flag::register_conditional_default(sig, Arc::clone(&l.unread));
        let _ = signal_hook::flag::register_conditional_shutdown(sig, SECOND_SIGNAL_EXIT, Arc::clone(&l.stop));
        let _ = signal_hook::flag::register(sig, Arc::clone(&l.stop));
    }
}

/// Windows: Ctrl+C reaches the whole console group.
#[cfg(windows)]
fn hear(l: &Listener) {
    let (stop, unread) = (Arc::clone(&l.stop), Arc::clone(&l.unread));
    let _ = ctrlc::set_handler(move || {
        if unread.load(Ordering::SeqCst) || stop.swap(true, Ordering::SeqCst) {
            std::process::exit(SECOND_SIGNAL_EXIT);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that reads the flag only in one step is ended at once by a stop before and after it.
    #[test]
    fn a_stop_is_heard_only_while_somebody_reads_the_flag() {
        let unread = || listener().unread.load(Ordering::SeqCst);
        assert!(unread() && !came());
        while_heard(|stop| {
            assert!(!unread());
            stop.store(true, Ordering::SeqCst);
        });
        assert!(unread() && came());
        assert!(stop_flag().load(Ordering::SeqCst), "one flag for the whole process");
        while_heard(|_| assert!(!unread()));
        assert!(!unread(), "whoever has taken the flag reads it to the end");
    }
}
