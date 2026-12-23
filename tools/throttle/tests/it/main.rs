//! Integration tests of the `throttle` binary: real processes under a deadline, through the program's own command line.
//! The core (a made-up machine) is tested in `crates/paddock-throttle/tests/it`.
#![allow(clippy::expect_used, clippy::unwrap_used)]
mod capture;
mod leak;
mod no_queue;
mod places;
mod procutil;
mod real;
mod shim;
