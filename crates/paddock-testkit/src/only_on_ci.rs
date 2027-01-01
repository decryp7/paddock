//! [`only_on_ci!`]: the mark of a test that may run on a CI machine only.

/// The first line of a test that cleans up, ends programs that it did not start, or uses a program that is installed:
/// `only_on_ci!("removes the stores of ended sessions")`. On a person's computer, which our macOS runner is too, the test returns here as
/// not measured. The functions that act ask the same guard (`paddock_env::test_guard`) and stop a test without this line.
#[macro_export]
macro_rules! only_on_ci {
    ($what:expr) => {
        if let Err(where_it_is) = $crate::only_on_ci::permit() {
            $crate::not_measured!(
                &format!("not run here: {where_it_is}, and the test {}", $what),
                "run it on a CI machine with `./dev ci run-test --os linux`"
            );
        }
    };
}

pub use paddock_env::test_guard::permit;
