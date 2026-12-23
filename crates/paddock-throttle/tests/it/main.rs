//! Integration tests of the throttle core. Every wait is bounded: the fake world never sleeps.
#![allow(clippy::expect_used, clippy::unwrap_used)]
mod admission;
mod claims;
mod clean;
mod filelock;
mod helpers;
mod logging;
mod no_queue;
mod owned_records;
mod ported;
mod priority;
mod programs;
mod props;
mod share;
mod slots;
mod status;
mod wrapper_try;
