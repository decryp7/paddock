//! The front of the tools a person types (decision 77 of 2026-11-26).
//!
//! A program called `cargo`, `npm`, `npx`, `node`, `git`, `playwright` or `ng` (a name in a folder written by
//! `run front install <dir>`, [`install`]) is a front: it finds the real tool further along `PATH` (skipping itself and every other build of
//! the front that the call came through, [`resolve`]) and runs it with the same arguments, standard streams and exit code ([`shim::run`]).
//!
//! - **The launcher runs it** ([`crate::launch::run`]), as every other command: a stop reaches the tool as a signal and gives it 10 seconds, and
//!   a front that is killed takes the tool with it. Not git and not a tool that reads from a terminal: those stay in the caller's own group,
//!   where a Ctrl-C reaches them directly and is left to them.
//! - **The record is made beside it** ([`record`]) and can never stop or hold it. Nothing is said about a fault of it but to a person at a
//!   terminal.
//! - Nested: when `DEVKIT_RUN_HELD` names a live holder, the tool runs as a part of that step (the same rule as `run`).
//! - Opt out: `DEVKIT_FRONT=off`, or a file `.devkit-front-off` in the project folder or above ([`project`]): the real tool is run
//!   with no record.

pub mod install;
pub mod project;
mod record;
pub mod resolve;
pub mod settings;
pub mod shim;

pub use shim::{FRONTED, called_as, run};
