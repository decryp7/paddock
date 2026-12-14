//! The test-run guard reads only what a test run carries (ER-14, ER-33). Throttle and the shim give every command they run its share of
//! the cores (`paddock_throttle::gate::step_env`, ER-48), `RUST_TEST_THREADS` included; a `./dev merge ready-check` run under them was
//! then taken for a test and refused the real CI server ("a test reached the real CI server", 8 branches not measured after train bl).
//! The guard is read here from an integration test, where the library is not a `cfg(test)` build, so the environment alone decides.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::ci_server::{REAL, TEST_RUN_VAR, check_with, under_test};
use paddock_dev::heavy_install::releases_base;
use std::collections::HashMap;

/// The variables throttle gives a command admitted alone and as one of four, with nothing set by the caller.
fn throttle_envs() -> Vec<HashMap<String, String>> {
    [1, 4]
        .into_iter()
        .map(|share| paddock_throttle::gate::step_env(14, share, &|_| None).into_iter().collect())
        .collect()
}

#[test]
fn the_threads_throttle_gives_a_command_do_not_mark_a_test_run() {
    for env in throttle_envs() {
        assert!(!env.is_empty(), "throttle gave no variables: the control sees nothing");
        let get = |k: &str| env.get(k).cloned();
        assert!(!under_test(&get), "a command run under throttle ({env:?}) is taken for a test run");
        assert!(
            check_with(REAL, &get).is_ok(),
            "a command run under throttle ({env:?}) is refused the real CI server"
        );
        assert!(
            releases_base(&get).is_ok(),
            "a command run under throttle ({env:?}) is refused the real releases server"
        );
    }
}

/// Positive control: each real marker still marks a test run, also beside throttle's variables, and the guard still refuses.
#[test]
fn every_test_marker_still_marks_a_test_run() {
    for marker in [TEST_RUN_VAR, "NEXTEST_RUN_ID"] {
        let mut env = throttle_envs().remove(0);
        env.insert(marker.to_string(), "1".to_string());
        let get = |k: &str| env.get(k).cloned();
        assert!(under_test(&get), "{marker} no longer marks a test run");
        assert!(check_with(REAL, &get).is_err(), "{marker}: the real CI server is not refused");
        assert!(releases_base(&get).is_err(), "{marker}: the real releases server is not refused");
    }
}
