//! The switch that makes cargo mark each unit a build uses, and what a mark proves.
//!
//! Cargo has an option for tools that clean up, `mtime-on-use`: "update the mtime so other cleaners know we used it"
//! (`src/compiler/fingerprint/mod.rs`, `compare_old_fingerprint`). For each unit of a build it sets the time of the one file that holds the
//! unit's fingerprint. Whether a source has changed is asked of another file (`dep-...`), so a mark never hides a change
//! (`tests/it/real_cargo.rs`).
//!
//! **The option is unstable.** A stable cargo reads it only when [`VARIABLE`] says that it is a nightly one. All that this variable changes in
//! cargo 1.100.0 (cargo 0.101.0, every use read on 28 December 2026):
//! - unstable options are read, from `-Z` and from the `[unstable]` table; nobody else sets one here;
//! - a build script that tries to set `RUSTC_BOOTSTRAP` is a warning, no longer an error; the value isn't handed on either way. So a crate
//!   that needs it is met later than with a plain cargo;
//! - `cargo fix` may go to an unstable edition, `--unit-graph` prints three more fields, a lockfile of version 5 has another error text;
//! - the shell completion of cargo itself, the texts of some errors and the address of the documentation in them.
//!
//! What is compiled, the names of the units and the lockfile stay the same. `RUSTC_BOOTSTRAP=1` would open the option too, but it changes what
//! crates compile to.
//!
//! **Only for a build folder that is kept.** What is released or signed is built by a plain stable cargo, without [`VARIABLE`].
//!
//! **The option goes in as configuration** ([`CONFIG`]), never as `CARGO_UNSTABLE_MTIME_ON_USE`: sccache puts every variable whose name starts
//! with `CARGO_` into its key, so nothing would be found in the cache (measured with sccache 0.22.0 on 28 December 2026: a hit with the
//! configuration, a miss with the variable). [`VARIABLE`] starts with `__CARGO` and isn't in the key.
//!
//! **When a new cargo drops it,** the marks stop without a word. The test `real_cargo.rs` goes red with that cargo, before a new pin lands. The
//! way back is to read cargo's messages (`--message-format json` names every unit, also the ready ones) and to keep marks of our own.

/// The variable that opens cargo's unstable options, and its value.
pub const VARIABLE: (&str, &str) = ("__CARGO_TEST_CHANNEL_OVERRIDE_DO_NOT_USE_THIS", "nightly");

/// The option as cargo takes it behind `--config`; in a configuration file it is `mtime-on-use = true` in the table `[unstable]`. Without
/// [`VARIABLE`] cargo passes over it in silence.
pub const CONFIG: &str = "unstable.mtime-on-use=true";
