//! Build folders of cargo that outlive a build only grow: cargo adds a unit for every new set of settings and removes none. So that the ones
//! nobody uses can go, **cargo marks each unit that a build uses** ([`marks`]). [`units`] reads them and says what a job used, [`unused`] says
//! which ones no build has used for some days. Cargo then also marks what it found ready, not only what it compiled, and it does so in every
//! call that has the switch, whoever started it. Nothing here changes one of cargo's files, and nothing here deletes: the caller does.
//!
//! A unit is one thing that cargo builds once for one set of settings: a library, a program, a test program, a build script or its run.

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod marks;
#[cfg(test)]
mod test_units;
pub mod units;
pub mod unused;
