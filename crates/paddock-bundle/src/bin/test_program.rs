//! The program that this crate's tests put into an app. It answers the self-test; under a name with `broken` in it, it fails it.

use paddock_proc::self_test::{Check, handle};

fn main() {
    let me = std::env::args().next().unwrap_or_default();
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
