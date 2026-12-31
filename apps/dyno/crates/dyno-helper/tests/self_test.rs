#![allow(clippy::unwrap_used, clippy::expect_used)]
//! The package's check starts this program with `--self-test` and reads the line that proves one was made (`paddock-bundle`).

#[test]
fn the_self_test_is_made_and_writes_nothing() {
    let home = paddock_testkit::private_tempdir().unwrap();
    let out = paddock_testkit::TestCommand::new(env!("CARGO_BIN_EXE_paddock-dyno-helper"))
        .arg("--self-test")
        .env(dyno_core::names::DATA_VARIABLE, home.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{:?}: {said}{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.starts_with("paddock-dyno-helper "), "{said}");
    assert!(said.lines().any(|line| line == "ok executable"), "{said}");
    assert!(said.lines().any(|line| line == "ok helper"), "{said}");
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
}
