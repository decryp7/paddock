//! The integration tests of this crate, one binary (linking one test binary per file cost more than running them).
//! Each module is a former `tests/<name>.rs`; run one with `cargo test --test it <name>::`.

mod support;

mod never_panics;
mod per_machine;
#[cfg(unix)]
mod place;
mod pure;
mod refusal;
mod release;
mod rules;
mod updater;
