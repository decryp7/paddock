//! Build folders of cargo that outlive a build only grow: cargo adds a unit for every new set of settings and removes none. So that the ones
//! nobody uses can be told from the rest, **cargo marks each unit that a build uses** ([`marks`]), and
//! [`count`](count::count) says what a job used. Cargo then also marks what it found ready, not
//! only what it compiled, and it does so in every call that has the switch, whoever started it. Nothing here changes one of cargo's files.
//!
//! A unit is one thing that cargo builds once for one set of settings: a library, a program, a test program, a build script or its run.

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod count;
pub mod marks;
