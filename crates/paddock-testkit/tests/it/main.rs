//! The integration tests of this crate, one binary (linking one test binary per file cost more than running them).
//! Each module is a former `tests/<name>.rs`; run one with `cargo test --test it <name>::`.

mod boot_volume;
mod canonical_tempdir;
mod cargo_layout;
mod env;
mod exe;
mod first_cost_probe;
mod golden;
mod hostile;
mod limits;
mod lock;
mod net;
mod not_measured;
mod path;
mod process;
mod runner;
mod scratch;
#[cfg(windows)]
mod scratch_private;
mod stand_in;
