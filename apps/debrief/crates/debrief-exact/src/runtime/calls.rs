//! Enters, ends and exceptions, on the program's own threads. This is the hot path: a look at the thread's own table and nothing shared.

use super::com::{Hr, Object, S_OK};
use super::guard;
use super::shared::{Class, Shared, SHARED};
use crate::counts::{End, ThreadCounts};
use crate::recorder::Recorder;
use crate::stack::Method;
use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

/// Types that a thread remembers, so that a new object needs no lock. A power of two.
const REMEMBERED: usize = 1024;

/// What one thread has.
pub struct Thread {
    pub recorder: Recorder<Arc<ThreadCounts>>,
    /// .NET's number of a type, the type, and the size of its objects when they all have the same (0: ask).
    pub classes: Vec<(usize, Option<Class>, u32)>,
}

impl Thread {
    /// The place where a type is remembered.
    pub fn remembered(&mut self, class: usize) -> Option<&mut (usize, Option<Class>, u32)> {
        if self.classes.is_empty() {
            self.classes = vec![(0, None, 0); REMEMBERED];
        }
        // Types lie at multiples of 8 or 16.
        self.classes.get_mut((class >> 4) % REMEMBERED)
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        // With a call still open (the thread was ended from outside) the table isn't used again: its method would never look finished there.
        if let Some(shared) = SHARED.get().filter(|_| self.recorder.open() == 0) {
            shared.give_back(Arc::clone(self.recorder.counts()));
        }
    }
}

enum Local {
    New,
    /// There are too many threads at once.
    Without,
    Ready(Thread),
}

thread_local! {
    static LOCAL: RefCell<Local> = const { RefCell::new(Local::New) };
}

/// Runs with the thread's own state. `None`: this thread has none, because there are too many, because it is ending, or because .NET called us
/// while we were asking it something.
#[inline(always)]
pub fn with_thread<R>(shared: &Shared, run: impl FnOnce(&mut Thread) -> R) -> Option<R> {
    LOCAL
        .try_with(|local| {
            let mut local = local.try_borrow_mut().ok()?;
            if let Local::New = &*local {
                *local = match shared.take_counts() {
                    Some(counts) => Local::Ready(Thread {
                        recorder: Recorder::new(counts, shared.settings.calls),
                        classes: Vec::new(),
                    }),
                    None => Local::Without,
                };
            }
            match &mut *local {
                Local::Ready(thread) => Some(run(thread)),
                _ => None,
            }
        })
        .ok()
        .flatten()
}

fn number(id: usize, shared: &Shared) -> Method {
    #[cfg(feature = "red-proof")]
    if shared.has(crate::settings::Fault::Register) {
        return Method(u32::MAX);
    }
    let _ = shared;
    // A number that isn't ours finds no table row, and the call is shown as lost.
    Method(u32::try_from(id).unwrap_or(u32::MAX))
}

/// A counted method begins.
pub extern "C" fn on_enter(id: usize) {
    guard((), || {
        let Some(shared) = SHARED.get() else { return };
        let method = number(id, shared);
        if with_thread(shared, |t| t.recorder.enter(method, || shared.now())) != Some(true) {
            shared.calls_without_table.fetch_add(1, Relaxed);
        }
    });
}

#[inline(always)]
fn ended(id: usize, how: End) {
    guard((), || {
        let Some(shared) = SHARED.get() else { return };
        // The time first: what follows is our own work.
        let now = shared.now();
        let method = number(id, shared);
        // `None`: the enter was shown as lost already.
        let _seen = with_thread(shared, |t| t.recorder.leave(method, how, now));
    });
}

/// A counted method returns.
pub extern "C" fn on_leave(id: usize) {
    ended(id, End::Left);
}

/// A counted method ends with a tail call.
pub extern "C" fn on_tail(id: usize) {
    #[cfg(feature = "red-proof")]
    if SHARED.get().is_some_and(|s| s.has(crate::settings::Fault::TailCalls)) {
        return;
    }
    ended(id, End::Tail);
}

/// .NET asks once for each method: shall its calls be reported, and under which number?
pub unsafe extern "system" fn choose(id: usize, _data: *const c_void, report: *mut i32) -> usize {
    let number = guard(None, || SHARED.get()?.method(id));
    // SAFETY: .NET gives a place for its answer.
    unsafe { *report = i32::from(number.is_some()) };
    number.map_or(id, |m| m.0 as usize)
}

/// An exception starts to go through a method (`ExceptionUnwindFunctionEnter`).
pub unsafe extern "system" fn unwind_begins(_: Object, id: usize) -> Hr {
    guard(S_OK, || {
        let Some(shared) = SHARED.get() else { return S_OK };
        #[cfg(feature = "red-proof")]
        if shared.has(crate::settings::Fault::Exceptions) {
            return S_OK;
        }
        let method = shared.known_method(id);
        let _seen = with_thread(shared, |t| t.recorder.unwind_begins(method));
        S_OK
    })
}

/// The exception has left the method (`ExceptionUnwindFunctionLeave`).
pub unsafe extern "system" fn unwind_ends(_: Object) -> Hr {
    guard(S_OK, || {
        let Some(shared) = SHARED.get() else { return S_OK };
        let now = shared.now();
        let _seen = with_thread(shared, |t| t.recorder.unwind_ends(now));
        S_OK
    })
}

/// .NET compiled a method (`JITCompilationFinished`).
pub unsafe extern "system" fn compiled(_: Object, _id: usize, _result: usize, _safe: usize) -> Hr {
    #[cfg(feature = "red-proof")]
    if SHARED.get().is_some_and(|s| s.has(crate::settings::Fault::Abort)) {
        panic!("planted, without a guard");
    }
    if let Some(shared) = SHARED.get() {
        shared.compiled.fetch_add(1, Relaxed);
    }
    S_OK
}

/// An exception was thrown (`ExceptionThrown`).
pub unsafe extern "system" fn thrown(_: Object, _object: usize) -> Hr {
    if let Some(shared) = SHARED.get() {
        shared.exceptions.fetch_add(1, Relaxed);
    }
    S_OK
}

/// May .NET melt `callee` into its caller (`JITInlining`)?
pub unsafe extern "system" fn melts(_: Object, _caller: usize, callee: usize, answer: usize) -> Hr {
    guard(S_OK, || {
        let Some(shared) = SHARED.get() else { return S_OK };
        let method = shared.method(callee);
        #[cfg(feature = "red-proof")]
        if shared.has(crate::settings::Fault::Small) {
            return S_OK;
        }
        let yes = super::shared::lock(&shared.melted).asked(shared.settings.small, method);
        // SAFETY: .NET gives a place for the answer.
        unsafe { *(answer as *mut i32) = i32::from(yes) };
        S_OK
    })
}
