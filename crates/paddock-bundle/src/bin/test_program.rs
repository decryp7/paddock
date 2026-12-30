//! The program that this crate's tests put into an app. It answers the self-test; under a name with `broken` in it, it fails it, and
//! with `silent` it ends well without a word.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_proc::self_test::{Check, handle};

fn main() {
    paddock_proc::guardian::run_if_requested();
    let me = std::env::args().next().unwrap_or_default();
    if me.contains("silent") {
        return;
    }
    let engine = Check::new("engine", move || {
        if me.contains("broken") {
            return Err("the engine is broken".into());
        }
        Ok(())
    });
    let version = env!("CARGO_PKG_VERSION");
    if let Some(code) = handle("paddock-bundle-test-program", version, &[engine]) {
        std::process::exit(code);
    }
}
