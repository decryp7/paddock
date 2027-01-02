//! Does the library count right in a real .NET program? It runs a sample with planted numbers inside .NET and compares.
//!
//! Each group of checks runs again with the counting broken on purpose. Only a check that went red then has shown that it can see anything.
//! The runtimes: modern .NET 10 (`DEBRIEF_DOTNET`, `PATH`, `~/.dotnet`), and on Windows .NET Framework 4.8 with 64 and 32 bits. What isn't there
//! is "not measured", never green. So is every test with a real .NET outside a run that was begun for it (`guard.rs`).
//! The library for 32 bits is built apart; `DEBRIEF_EXACT_LIB_32` names its file.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test may stop at the first surprise")]

mod calls;
mod container;
mod guard;
mod judge;
mod memory;
mod results;
mod runtimes;
mod sample;

/// One test for each runtime of a group. The names start with `build_`, because each test compiles the sample (`paddock_testkit::build_cost`).
macro_rules! on_each_runtime {
    ($($name:ident),* $(,)?) => { $(
        pub mod $name {
            #[test]
            fn build_and_check_on_modern_dotnet() {
                crate::runtimes::check!(crate::runtimes::Runtime::Modern, super::$name);
            }
            #[cfg(windows)]
            #[test]
            fn build_and_check_on_framework_with_64_bits() {
                crate::runtimes::check!(crate::runtimes::Runtime::Framework64, super::$name);
            }
            #[cfg(windows)]
            #[test]
            fn build_and_check_on_framework_with_32_bits() {
                crate::runtimes::check!(crate::runtimes::Runtime::Framework32, super::$name);
            }
        }
    )* };
}
pub(crate) use on_each_runtime;
