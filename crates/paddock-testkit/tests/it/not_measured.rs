//! `not_measured!`: the record a gate reads, the return, and the unset variable that only prints (ER-33).

use paddock_env::not_measured::{FILE_NAME, read};
use paddock_testkit::not_measured::record_to;

#[test]
fn a_call_appends_the_test_its_package_the_reason_and_the_next_step() {
    let d = paddock_testkit::tempdir();
    let f = d.path().join("run").join(FILE_NAME);
    record_to(Some(&f), "pkg", "no pinned browser", "install the pin");
    let got = read(&f).unwrap();
    assert_eq!(got.records.len(), 1, "{got:?}");
    let r = &got.records[0];
    assert!(
        r.test
            .ends_with("a_call_appends_the_test_its_package_the_reason_and_the_next_step"),
        "{}",
        r.test
    );
    assert_eq!(
        (r.package.as_str(), r.reason.as_str(), r.next.as_str()),
        ("pkg", "no pinned browser", "install the pin")
    );
}

#[test]
fn with_no_file_the_call_only_prints_and_writes_nothing() {
    let d = paddock_testkit::tempdir();
    record_to(None, "pkg", "no browser", "install it");
    assert!(std::fs::read_dir(d.path()).unwrap().next().is_none());
}

#[test]
#[should_panic(expected = "the file that the gate reads could not be written")]
fn a_record_that_the_gate_would_not_see_fails_the_test() {
    let d = paddock_testkit::tempdir();
    // A folder where the file should be: the append fails, and a pass would hide the test from the gate.
    record_to(Some(d.path()), "pkg", "no browser", "install it");
}

/// The macro reads the gate's variable (here a private file, never the real gate's: the lock restores it) and returns at once.
#[test]
fn the_macro_returns_from_the_test_at_once_and_records_the_caller_package() {
    fn inner(reached: &std::cell::Cell<bool>) {
        reached.set(false);
        paddock_testkit::not_measured!("no browser");
        #[allow(unreachable_code)]
        reached.set(true);
    }
    let d = paddock_testkit::tempdir();
    let f = d.path().join(FILE_NAME);
    let mut env = paddock_testkit::env_lock();
    env.set(paddock_env::not_measured::VAR, &f);
    env.set(paddock_env::not_measured::GROUP_VAR, "real-browser");
    let reached = std::cell::Cell::new(true);
    inner(&reached);
    drop(env);
    assert!(!reached.get(), "the code after the macro ran");
    let got = read(&f).unwrap();
    assert_eq!(got.records.len(), 1, "{got:?}");
    assert_eq!(got.records[0].package, "paddock-testkit");
    assert_eq!(
        got.records[0].group, "real-browser",
        "the group nextest ran the test in"
    );
    assert_eq!(
        got.records[0].next,
        paddock_testkit::not_measured::DEFAULT_NEXT
    );
}
