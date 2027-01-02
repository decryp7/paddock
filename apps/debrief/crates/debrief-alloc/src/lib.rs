//! The global allocator of Debrief's binaries that parse and analyse (the app, the store worker, the plugins
//! process): mimalloc v3 (user decision 2026-10-21; measurements in ADR 0014's performance notes).
//!
//! Each binary declares it and tunes it first thing in `main`:
//!
//! ```ignore
//! #[global_allocator]
//! static GLOBAL: debrief_alloc::MiMalloc = debrief_alloc::MiMalloc;
//!
//! fn main() {
//!     debrief_alloc::tune();
//!     // ...
//! }
//! ```
//!
//! v3 keeps freed memory for a second (`purge_delay` = 1000 ms) before giving it back to the OS, which during an
//! import added 150-200 MB to the worker's peak (643-690 MB, over ADR 0014's import budget, then 600 MB). [`tune`] sets v2's
//! timing instead (10 ms, arenas 10x that): measured as fast as v2 and back under the budget; purging at once
//! (0 ms) halved the peak but cost 20-40% of the import speed. The options are set in code because the
//! workers start with a cleared environment (no `MIMALLOC_*` variables).

pub use mimalloc::MiMalloc;

use mimalloc::sys;
use std::os::raw::c_long;

/// Milliseconds before freed memory goes back to the OS.
const PURGE_DELAY_MS: c_long = 10;
/// Arenas wait this many times as long.
const ARENA_PURGE_FACTOR: c_long = 10;
/// Large pages are allowed, and what is freed in them goes back in small areas too. With 2, the default of 3.7.3, Linux gets
/// back only whole areas of 2 MB: the store's worker then held 488 MB idle and 578 MB querying, against 277 and 370 MB with 1
/// (docs/performance.md, "what the worker keeps of freed memory").
const SPLIT_LARGE_PAGES: c_long = 1;

/// mimalloc's statistics as text (`mi_stats_print_out`): what Debrief's Rust side has reserved and committed, for memory
/// diagnostics (e.g. telling it apart from DuckDB's own allocator in a process).
pub fn stats_text() -> String {
    unsafe extern "C" fn collect(msg: *const std::os::raw::c_char, arg: *mut std::os::raw::c_void) {
        if msg.is_null() || arg.is_null() {
            return;
        }
        // SAFETY: mimalloc passes a NUL-terminated message and the `arg` given below, a live `String`.
        unsafe {
            let out = &mut *(arg as *mut String);
            out.push_str(&std::ffi::CStr::from_ptr(msg).to_string_lossy());
        }
    }
    let mut out = String::new();
    // SAFETY: the callback only appends to `out`, which outlives the call.
    unsafe { sys::mi_stats_print_out(Some(collect), &mut out as *mut String as *mut std::os::raw::c_void) };
    out
}

/// Gives memory that is free but not yet returned to the OS back now: collects the calling thread's heap and the
/// abandoned pages of finished threads, and purges the arenas. [`tune`]'s purge timing only acts while the process
/// allocates; after a burst of work (an import, an index build) the process may then idle with the burst's free pages
/// still resident. Call it when such work ends (cheap: a few ms for a 100 MB heap).
pub fn release() {
    // SAFETY: a plain call into the linked mimalloc, valid at any time from any thread.
    unsafe { sys::mi_collect(true) };
}

/// Sets when and in how small areas freed memory goes back to the OS (see the module docs); call it first thing in `main`.
pub fn tune() {
    // SAFETY: plain option setters of the linked mimalloc; any value is valid for these options.
    unsafe {
        sys::mi_option_set(sys::mi_option_purge_delay, PURGE_DELAY_MS);
        sys::mi_option_set(sys::mi_option_arena_purge_mult, ARENA_PURGE_FACTOR);
        sys::mi_option_set(sys::mi_option_allow_thp, SPLIT_LARGE_PAGES);
    }
}

/// Gives freed memory back to the OS at once (purge delay 0): low memory mode. Halves the import peak and costs
/// 20-40% of the import speed (ADR 0014's performance notes); call it after [`tune`].
pub fn purge_at_once() {
    // SAFETY: plain option setters of the linked mimalloc; any value is valid for these options.
    unsafe {
        sys::mi_option_set(sys::mi_option_purge_delay, 0);
        sys::mi_option_set(sys::mi_option_arena_purge_mult, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing() -> (c_long, c_long) {
        // SAFETY: plain option getters.
        unsafe {
            (
                sys::mi_option_get(sys::mi_option_purge_delay),
                sys::mi_option_get(sys::mi_option_arena_purge_mult),
            )
        }
    }

    fn large_pages() -> c_long {
        // SAFETY: a plain option getter.
        unsafe { sys::mi_option_get(sys::mi_option_allow_thp) }
    }

    #[test]
    fn it_is_mimalloc_v3_and_the_tuning_applies() {
        // SAFETY: a plain call.
        assert_eq!(unsafe { sys::mi_version() } / 10_000, 3);
        // v3's own timing. Where it changes, the measurements behind `tune` are old.
        assert_eq!((timing(), large_pages()), ((1000, 4), 2));
        tune();
        assert_eq!((timing(), large_pages()), ((10, 10), 1), "areas under 2 MB go back too");
        assert!(!stats_text().is_empty(), "mimalloc prints its statistics");
        purge_at_once();
        assert_eq!(timing(), (0, 1));
        tune();
    }
}
