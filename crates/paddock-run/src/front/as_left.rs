//! What the caller left for the tool, as it was before this program started. Rust's own start-up ignores a closed pipe and opens a closed
//! standard stream before `main`, and starts another program with the system's meaning of a closed pipe; so this is seen before that, by a
//! function that the system calls first (the way of the `tail` and `env` of uutils), and given back to the tool.

use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, Ordering};

/// Whether a closed pipe was ignored.
static PIPE_IGNORED: AtomicBool = AtomicBool::new(false);
/// The standard streams that were closed, one bit each.
static CLOSED: AtomicI32 = AtomicI32::new(0);
/// The words this program was called with, where the system shows them to others.
static WORDS: AtomicPtr<*mut libc::c_char> = AtomicPtr::new(std::ptr::null_mut());
static COUNT: AtomicI32 = AtomicI32::new(0);

type First = extern "C" fn(libc::c_int, *mut *mut libc::c_char, *mut *mut libc::c_char);

// Both systems we run on hand these functions the arguments of `main` (macOS, and Linux with glibc).
#[used]
#[cfg_attr(target_os = "macos", unsafe(link_section = "__DATA,__mod_init_func"))]
#[cfg_attr(not(target_os = "macos"), unsafe(link_section = ".init_array"))]
static BEFORE_MAIN: First = look;

extern "C" fn look(count: libc::c_int, words: *mut *mut libc::c_char, _: *mut *mut libc::c_char) {
    WORDS.store(words, Ordering::Relaxed);
    COUNT.store(count, Ordering::Relaxed);
    // SAFETY: a structure of numbers for which zeros are valid, written by a call that changes nothing when it is given no new meaning.
    unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGPIPE, std::ptr::null(), &raw mut now) == 0 {
            PIPE_IGNORED.store(now.sa_sigaction == libc::SIG_IGN, Ordering::Relaxed);
        }
    }
    let closed = (0..=2)
        // SAFETY: a number and no pointer; a closed one is an answer.
        .filter(|fd| unsafe { libc::fcntl(*fd, libc::F_GETFD) } == -1)
        .fold(0, |all, fd| all | 1 << fd);
    CLOSED.store(closed, Ordering::Relaxed);
}

/// Whether the standard stream `fd` was closed: what is written to it now goes nowhere and is no error.
pub fn was_closed(fd: i32) -> bool {
    CLOSED.load(Ordering::Relaxed) & 1 << fd != 0
}

/// Lets `tool`, which takes this process's place, find the closed pipe and the closed streams as they were.
#[expect(
    clippy::disallowed_methods,
    reason = "a hook makes a start copy this process, but here nothing is started: the tool takes its place"
)]
pub fn give_back(tool: &mut Command) {
    let (ignored, closed) = (
        PIPE_IGNORED.load(Ordering::Relaxed),
        CLOSED.load(Ordering::Relaxed),
    );
    if !ignored && closed == 0 {
        return;
    }
    // SAFETY: it runs right before the start and makes system calls that take numbers alone. What it closes is what Rust opened in the place
    // of nothing.
    unsafe {
        tool.pre_exec(move || {
            if ignored {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            }
            for fd in (0..=2).filter(|fd| closed & 1 << fd != 0) {
                libc::close(fd);
            }
            Ok(())
        });
    }
}

/// Leaves of the command line of this process its first word, the name it was called by: for a process that goes on beside the tool and is not
/// what was typed. Only for a process with one thread that asks for its arguments no more.
pub fn keep_only_the_name() {
    let words = WORDS.load(Ordering::Relaxed);
    if words.is_null() {
        return;
    }
    for n in 1..usize::try_from(COUNT.load(Ordering::Relaxed)).unwrap_or(0) {
        // SAFETY: the system gave `COUNT` words, each ended by a zero, in memory of this process that it may write (C lets `main` do it).
        unsafe {
            let word = *words.add(n);
            if !word.is_null() {
                std::ptr::write_bytes(word, 0, libc::strlen(word));
            }
        }
    }
}
