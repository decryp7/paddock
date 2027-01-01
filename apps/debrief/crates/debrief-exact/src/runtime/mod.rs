//! The part that .NET talks to. It asks .NET, holds what is shared between the threads and hands everything on to the pure modules.
//!
//! | File | Job |
//! |---|---|
//! | `mod` | start: settings, refusals, what .NET shall report |
//! | `callbacks` | the table of functions that .NET calls, each behind a guard |
//! | `calls` | enters, ends and exceptions, on the program's own threads |
//! | `memory` | new objects, collections, pictures |
//! | `shared` | tables that all threads use: methods, types, sums of the threads |
//! | `writer` | our one thread: writes the file, answers requests for pictures |
//! | `metadata`, `com` | names, and .NET's interfaces |
//! | `hooks` | machine code between .NET's methods and `calls` |
//!
//! Three rules hold everywhere here. **No panic leaves our code:** it would end the program. **No lock is held while .NET is asked** (see
//! `metadata`). **Nothing is written but the results' file** and its two neighbours, the unfinished one and the reason for a refusal.
#![allow(
    unsafe_code,
    reason = "a library inside .NET: its interfaces are tables of C functions, and the hooks are machine code (ADR: exact .NET profiler)"
)]
#![allow(clippy::undocumented_unsafe_blocks, reason = "said once for the interface calls, at `com::call!`")]

mod callbacks;
mod calls;
mod clock;
mod com;
mod hooks;
mod memory;
mod metadata;
mod parent;
mod shared;
mod writer;

use crate::settings::{self, Calls, Refusal, Settings};
use crate::small::SmallMethods;
pub use callbacks::DllGetClassObject;
use com::{events, Hr, Info, Object, CANCEL, S_OK};
use shared::{Shared, SHARED};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Faults in our own code that were caught.
static CAUGHT: AtomicU64 = AtomicU64::new(0);

/// Runs one piece of our code for .NET. A panic ends here, is counted, and the program goes on with `otherwise`.
#[inline(always)]
fn guard<R>(otherwise: R, run: impl FnOnce() -> R) -> R {
    // What a panic leaves half done is a count, never a broken structure: tables are fixed and maps are changed in one step.
    catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|_| {
        CAUGHT.fetch_add(1, Relaxed);
        otherwise
    })
}

/// Why there is nothing to count: either we refuse, or .NET does.
#[derive(Debug)]
enum NoStart {
    Runtime { asked_for: &'static str, answer: Hr },
    NoHooks,
    NoThread(std::io::Error),
}

impl std::fmt::Display for NoStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoStart::Runtime { asked_for, answer } => write!(f, ".NET refused {asked_for} ({:#010x})", *answer as u32),
            NoStart::NoHooks => write!(f, "exact counting isn't built for this kind of processor"),
            NoStart::NoThread(why) => write!(f, "the thread that writes the results could not start: {why}"),
        }
    }
}

/// .NET's first call. Whatever goes wrong, the program runs on without us, and Debrief finds the reason beside the results.
fn initialize(unknown: Object) -> Hr {
    // A message of ours on the program's own error output would change what it prints. Caught panics are counted instead.
    std::panic::set_hook(Box::new(|_| {}));
    let settings = match settings::read(|name| std::env::var_os(name)) {
        Ok(settings) => settings,
        Err(why) => {
            // Without readable settings nobody knows whose program this is. Only the file is named, so the reason goes there.
            if let Some(out) = std::env::var_os(settings::OUT).filter(|_| why != Refusal::NotStartedByDebrief) {
                writer::refuse(out.as_ref(), &why.to_string());
            }
            return CANCEL;
        }
    };
    // A program that the counted one starts inherits our variables. It runs on uncounted, and it writes nothing: the file isn't its own.
    let Some(started_by) = parent::parent() else {
        writer::refuse(&settings.out, "the system doesn't say who started this program");
        return CANCEL;
    };
    if settings::is_ours(&settings, started_by).is_err() {
        return CANCEL;
    }
    let out = settings.out.clone();
    match start(settings, unknown) {
        Ok(()) => S_OK,
        Err(why) => {
            writer::refuse(&out, &why.to_string());
            CANCEL
        }
    }
}

fn start(settings: Settings, unknown: Object) -> Result<(), NoStart> {
    #[cfg(feature = "red-proof")]
    match settings.fault {
        Some(settings::Fault::Panic) => panic!("planted"),
        Some(settings::Fault::Fail) => {
            return Err(NoStart::Runtime {
                asked_for: "a planted fault",
                answer: com::E_FAIL,
            })
        }
        _ => {}
    }
    let asked = |asked_for, answer: Hr| {
        if answer < 0 {
            Err(NoStart::Runtime { asked_for, answer })
        } else {
            Ok(())
        }
    };
    // SAFETY: .NET hands this object to `Initialize`.
    let info = unsafe { Info::from(unknown) }.map_err(|answer| NoStart::Runtime {
        asked_for: "its interface",
        answer,
    })?;
    let mask = events_for(&settings);
    let counts_calls = settings.calls != Calls::Off;
    #[cfg(feature = "red-proof")]
    let hooks = match settings.fault {
        Some(settings::Fault::Damage) => hooks::DAMAGING,
        _ => hooks::HOOKS,
    };
    #[cfg(not(feature = "red-proof"))]
    let hooks = hooks::HOOKS;
    if SHARED.set(Shared::new(settings, info)).is_err() {
        // .NET starts a profiler once in a process.
        return Err(NoStart::Runtime {
            asked_for: "a second start",
            answer: com::E_FAIL,
        });
    }
    if counts_calls {
        asked("the choice of methods", info.set_chooser(calls::choose))?;
        asked("the hooks", info.set_hooks(hooks.ok_or(NoStart::NoHooks)?))?;
    }
    asked("the events", info.set_events(mask))?;
    writer::start().map_err(NoStart::NoThread)
}

/// What .NET shall report. Nothing that isn't asked for: each of these costs the program time.
fn events_for(s: &Settings) -> u32 {
    // Always: after an unload .NET gives its numbers anew.
    let mut mask = events::MODULES;
    if s.calls != Calls::Off {
        mask |= events::CALLS | events::COMPILED | events::EXCEPTIONS;
        if s.small == SmallMethods::KeepAll {
            mask |= events::NOTHING_MELTED;
        }
    }
    if s.memory.collections || s.memory.pictures || s.follow.is_some() {
        mask |= events::COLLECTIONS;
    }
    if s.memory.collections {
        mask |= events::PAUSES;
    }
    if s.memory.allocations || s.follow.is_some() {
        mask |= events::OBJECTS | events::OBJECTS_POSSIBLE;
    }
    mask
}
