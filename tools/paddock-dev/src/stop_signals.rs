//! Ends a run's work on Ctrl+C, SIGTERM or SIGHUP: the signal sets a flag that the run's loops read (`./dev check --pre-push`, `./dev ci run`),
//! so the running steps end, their tables print and the process leaves in order; a second signal leaves at once. Unix: `signal-hook`;
//! Windows: `ctrlc` (as `paddock-run` does).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::log_text::or_warn;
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

/// What a stop that can't be listened for means.
fn not_heard(stop: impl std::fmt::Display) -> String {
    format!("listening for the stop {stop} failed, so it may end this process at once or not at all")
}

/// The stops to listen for. One that this process was started to ignore stays ignored: `nohup ./dev ...` goes on after a hang-up.
#[cfg(unix)]
fn to_hear() -> impl Iterator<Item = i32> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    [SIGHUP, SIGINT, SIGTERM]
        .into_iter()
        .filter(|sig| !paddock_proc::signal_is_ignored(*sig))
}

#[cfg(unix)]
fn hear(l: &Listener) {
    for sig in to_hear() {
        // In this order: the first stop finds the flag unset and only sets it, the second one leaves.
        let heard = signal_hook::flag::register_conditional_default(sig, Arc::clone(&l.unread))
            .and_then(|_| signal_hook::flag::register_conditional_shutdown(sig, SECOND_SIGNAL_EXIT, Arc::clone(&l.stop)))
            .and_then(|_| signal_hook::flag::register(sig, Arc::clone(&l.stop)));
        or_warn(heard, &not_heard(sig));
    }
}

/// Windows: Ctrl+C reaches the whole console group.
#[cfg(windows)]
fn hear(l: &Listener) {
    console::hearers().flag = Some((Arc::clone(&l.stop), Arc::clone(&l.unread)));
    console::listen();
}

/// Windows lets a process set one handler, once. So everybody here who listens stands behind that one; on Unix each has a handler of its own.
#[cfg(windows)]
mod console {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Mutex, MutexGuard, PoisonError, Weak};

    pub(super) struct Hearers {
        /// Each [`Told`](super::Told) that is still there.
        pub told: Vec<Weak<AtomicUsize>>,
        /// `stop` and `unread` of the [`Listener`](super::Listener).
        pub flag: Option<(Arc<AtomicBool>, Arc<AtomicBool>)>,
    }

    static HEARERS: Mutex<Hearers> = Mutex::new(Hearers {
        told: Vec::new(),
        flag: None,
    });

    pub(super) fn hearers() -> MutexGuard<'static, Hearers> {
        HEARERS.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets the handler of this process, the first time.
    pub(super) fn listen() {
        static SET: OnceLock<Result<(), String>> = OnceLock::new();
        let set = SET.get_or_init(|| {
            ctrlc::set_handler(|| {
                if tell() {
                    std::process::exit(SECOND_SIGNAL_EXIT);
                }
            })
            .map_err(|e| e.to_string())
        });
        or_warn(set.as_ref(), &not_heard("Ctrl+C"));
    }

    /// Tells a Ctrl+C to everybody who listens. Whether it ends this process: it is the second one for the flag, or nobody listens any more.
    fn tell() -> bool {
        let mut hearers = hearers();
        hearers
            .told
            .retain(|t| t.upgrade().inspect(|t| t.store(2, Ordering::SeqCst)).is_some());
        match &hearers.flag {
            Some((stop, unread)) if !unread.load(Ordering::SeqCst) => stop.swap(true, Ordering::SeqCst),
            _ => hearers.told.is_empty(),
        }
    }
}

/// The stop signals this process gets, handed on one by one: for a step whose command is told the same signal. Several can listen at once, and
/// each hears every stop. After the last one is gone a Ctrl+C ends the process on Windows; on Unix a stop is then not heard.
pub struct Told(Arc<std::sync::atomic::AtomicUsize>);

impl Told {
    /// Takes the stop signals from now on. The process no longer ends by them: the caller passes them on.
    #[cfg(unix)]
    pub fn listen() -> Told {
        let last = Arc::default();
        for sig in to_hear() {
            let number = usize::try_from(sig).unwrap_or_default();
            // One that cannot be taken keeps ending this process, as before.
            let heard = signal_hook::flag::register_usize(sig, Arc::clone(&last), number);
            or_warn(heard, &not_heard(sig));
        }
        Told(last)
    }

    /// See the Unix version. Windows: a Ctrl+C is told as the interrupt it is.
    #[cfg(windows)]
    pub fn listen() -> Told {
        let last = Arc::default();
        console::hearers().told.push(Arc::downgrade(&last));
        console::listen();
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
            let ended = signal_hook::low_level::emulate_default_handler(signal);
            or_warn(
                ended,
                &format!("this process could not end by signal {signal}, so its exit code says how it ended"),
            );
        }
        #[cfg(not(unix))]
        let _: i32 = signal;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Set for the process that [`listening_child`] listens in.
    #[cfg(unix)]
    const CHILD: &str = "PADDOCK_STOP_LISTENING_CHILD";

    /// The other half of [`a_stop_that_the_starter_ignores_stays_ignored`]: says when it listens, then what came first, a stop or the end of
    /// its input.
    #[cfg(unix)]
    #[test]
    fn listening_child() {
        use std::io::Read;
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let stop = stop_flag();
        println!("listens");
        let input = std::thread::spawn(|| std::io::stdin().read_to_end(&mut Vec::new()));
        paddock_testkit::wait::wait_until("a stop or the end of the input", || {
            stop.load(Ordering::SeqCst) || input.is_finished()
        });
        println!("{}", if came() { "was stopped" } else { "went on" });
    }

    #[cfg(unix)]
    #[test]
    fn a_stop_that_the_starter_ignores_stays_ignored() {
        use crate::test_sleeper::this_test_alone;
        use paddock_testkit::TestCommand;
        use std::io::{BufRead, BufReader, Read};
        use std::process::Stdio;
        let said = |before: &str, signal: &str| {
            let mut child = TestCommand::new("/bin/sh")
                .args([
                    "-c",
                    &format!("{before} exec {}", this_test_alone("stop_signals::tests::listening_child")),
                ])
                .env(CHILD, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut out = BufReader::new(child.stdout.take().unwrap());
            let mut line = String::new();
            while !line.contains("listens") {
                line.clear();
                assert_ne!(out.read_line(&mut line).unwrap(), 0, "it never listened");
            }
            let pid = child.id().to_string();
            assert!(TestCommand::new("kill").args([signal, &pid]).output().unwrap().status.success());
            if !before.is_empty() {
                drop(child.stdin.take());
            }
            let mut rest = String::new();
            out.read_to_string(&mut rest).unwrap();
            child.wait().unwrap();
            rest.contains("went on")
        };
        for signal in ["-HUP", "-INT"] {
            assert!(said("trap '' HUP INT;", signal), "{signal}");
            assert!(!said("", signal), "control: {signal}");
        }
    }

    /// The child half of `each_listener_hears_every_stop`: a console of its own, where a stop is made as a person makes it.
    #[test]
    fn stopped_child() {
        if std::env::var_os("PADDOCK_STOPPED_CHILD").is_none() {
            return;
        }
        let heard = |who: &str, told: &Told| {
            paddock_testkit::wait::wait_until(who, || told.next().is_some());
        };
        let ((first, second), said) = crate::log_text::heard(|| (Told::listen(), Told::listen()));
        assert_eq!(said, "", "both listen");
        stop_this_process();
        heard("the first", &first);
        heard("the second", &second);
        drop(first);
        stop_this_process();
        heard("the one that is left", &second);
        drop(second);
        let later = Told::listen();
        stop_this_process();
        heard("one that came after the others were gone", &later);
        println!("all heard");
        #[cfg(windows)]
        {
            drop(later);
            stop_this_process();
            // The stop ends this process, with nobody left to hear it.
            let (_open, never) = std::sync::mpsc::channel::<()>();
            paddock_testkit::wait::recv("the stop to end this process", &never);
        }
    }

    #[cfg(unix)]
    fn stop_this_process() {
        let me = std::process::id().to_string();
        let sent = paddock_testkit::TestCommand::new("kill").args(["-INT", &me]).output().unwrap();
        assert!(sent.status.success());
    }

    #[cfg(windows)]
    #[allow(unsafe_code)]
    fn stop_this_process() {
        use windows_sys::Win32::System::Console::{CTRL_C_EVENT, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler};
        // SAFETY: takes no pointer. A parent may have told this process to ignore the key.
        unsafe { SetConsoleCtrlHandler(None, 0) };
        // SAFETY: takes no pointer; 0 names every program of this console, and this process has one of its own.
        assert_ne!(unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) }, 0);
    }

    #[test]
    fn each_listener_hears_every_stop() {
        // Started without a window, a program has a console of its own on Windows.
        let out = crate::test_sleeper::this_test_alone_as_a_command("stop_signals::tests::stopped_child")
            .env("PADDOCK_STOPPED_CHILD", "1")
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains("all heard"), "{out:?}");
        assert_eq!(
            out.status.code(),
            Some(if cfg!(windows) { SECOND_SIGNAL_EXIT } else { 0 }),
            "{out:?}"
        );
    }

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
