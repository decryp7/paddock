//! Measurement for roadmap 2062, never lands: do the Windows code checks run on CI's Linux machine, and how long do they take?
#![cfg(target_os = "linux")] // Clippy for Windows reads the kit's tests too, and this file breaks the kit's own rules (review 2010).

#[test]
fn build_windows_checks_on_linux() {
    assert!(
        std::env::var_os("GITHUB_ACTIONS").is_some() && std::path::Path::new("/etc/paddock-ci-release").exists(),
        "it installs programs, so it runs only in the container of a CI job"
    );
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/xwin.sh");
    let ended = std::process::Command::new("bash").arg(script).status().unwrap();
    assert!(ended.success(), "see the lines RESULT above");
}
