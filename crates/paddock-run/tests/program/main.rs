//! Integration tests of the `run` binary: real processes under a deadline, through the program's own command line.
//! The core (a made-up machine) is tested in `crates/paddock-run/tests/it`.
#![allow(clippy::expect_used, clippy::unwrap_used)]
mod capture;
mod leak;
mod no_queue;
mod places;
mod procutil;
mod real;
mod shim;

#[path = "starts.rs"]
mod starts;
