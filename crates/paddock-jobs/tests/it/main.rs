//! The integration tests of this crate, one binary (linking one test binary per file cost more than running them).
//! Each module is a former `tests/<name>.rs`; run one with `cargo test --test it <name>::`.

mod common;

mod caught;
mod eta;
mod hash;
mod journal;
mod model_and_cancel;
mod parallel;
mod pool;
mod properties;
mod reporter_and_jobs;
mod schedule;
mod single_flight;
mod stamp;
mod time;
mod walk;
mod wire;
