//! Work whose fault its caller survives.
//!
//! A program's panic hook hears of every fault, also of one that somebody catches. It can't tell them apart by itself, and would then
//! write down a crash that wasn't one. [`caught`] tells it, and the hook asks [`is_caught`].

use std::any::Any;
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

thread_local! {
    /// Whether the next fault of this thread ends in [`caught`].
    static WAITED_FOR: Cell<bool> = const { Cell::new(false) };
}

/// Runs `work` and gives back its fault, so that the program goes on. The caller says what the fault means for it; the panic hook has
/// logged where it was. Whatever `work` changed stays as the fault left it.
///
/// Only a fault on this thread counts. A thread that `work` starts has to do the same for itself.
///
/// # Errors
/// What `work` panicked with.
pub fn caught<T>(work: impl FnOnce() -> T) -> Result<T, Box<dyn Any + Send>> {
    let outer = WAITED_FOR.replace(true);
    let ended = catch_unwind(AssertUnwindSafe(work));
    WAITED_FOR.set(outer);
    ended
}

/// For a panic hook, once for each fault: whether the fault of this moment ends in [`caught`] on this thread.
///
/// A second one before the first has arrived there counts as one that ends the program, because a fault while another one is on its way
/// does that. So does every fault in a program that is built to end at the first.
pub fn is_caught() -> bool {
    cfg!(panic = "unwind") && WAITED_FOR.replace(false)
}
