//! The integration tests of this crate, one binary (linking one test binary per file cost more than running them).
//! Each module is a former `tests/<name>.rs`; run one with `cargo test --test it <name>::`.

mod cleanup_log;
mod never_panics;
mod orphan;
mod owner;
mod run_state;
mod scope;
mod self_test;
mod start_time_typed;
mod starts;
mod text_busy;
