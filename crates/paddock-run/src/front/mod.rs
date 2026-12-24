//! The shim: interception and monitoring of the heavy tools (user decision 77, 2026-11-26).
//!
//! A program called `cargo`, `npm`, `npx`, `node`, `git`, `playwright` or `ng` (a name in a folder written by
//! `run front install <dir>`, [`install`]) is a shim: it finds the real tool further along `PATH` (skipping itself and every other build of the front that the call came through, [`resolve`]), runs the real tool with the same
//! arguments, standard streams and exit code ([`shim::run`]), and reports what happened as an event stream ([`event`]) to sinks
//! ([`sinks`]): the run log line (tool, project, start, duration, exit code, never the command line, ER-27) and the stall report.
//! Output capture is a later sink of the same stream.
//!
//! - Nested: when `DEVKIT_RUN_HELD` names a live holder, the tool runs as a part of that step (the same rule as `run`).
//! - Opt out: `DEVKIT_FRONT=off`, or a file `.devkit-front-off` in the project folder or above ([`project`]): the real tool is run
//!   with no record.
//! - Hang detection is observe-by-default: a run with no CPU for the limit (`DEVKIT_FRONT_STALL`, seconds, default 600, 0 off) is
//!   reported and logged; the tool is ended only when `DEVKIT_FRONT_STALL_ACTION=end`. The standard streams belong to the real
//!   tool (they are not piped), so the output cannot be counted: the detector watches CPU time of the tool's process tree alone.

pub mod event;
pub mod install;
pub mod project;
mod record;
pub mod resolve;
pub mod settings;
pub mod shim;
pub mod sinks;

pub use shim::{FRONTED, called_as, run};
