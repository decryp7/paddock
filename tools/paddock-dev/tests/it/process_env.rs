//! `process_env::var` over the real environment of a program: this test program, started once more.
#![allow(clippy::unwrap_used)]
use paddock_dev::process_env::var;
use std::ffi::OsString;

#[cfg(unix)]
fn not_unicode() -> OsString {
    std::os::unix::ffi::OsStringExt::from_vec(vec![b'B', 0xff, b'D'])
}
#[cfg(windows)]
fn not_unicode() -> OsString {
    std::os::windows::ffi::OsStringExt::from_wide(&[0x42, 0xD800, 0x44])
}

#[test]
fn a_variable_that_is_no_text_is_named_on_the_error_output() {
    const NAME: &str = "NO_TEXT_IN_THIS_TEST";
    if std::env::var_os(NAME).is_some() {
        assert_eq!(var(NAME), None);
        return;
    }
    let again = paddock_testkit::TestCommand::new(std::env::current_exe().unwrap())
        .args(["--exact", "process_env::a_variable_that_is_no_text_is_named_on_the_error_output"])
        .env(NAME, not_unicode())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&again.stderr);
    let says = format!("environment variable {NAME} is not valid Unicode");
    assert!(again.status.success() && said.contains(&says), "{said}");
}
