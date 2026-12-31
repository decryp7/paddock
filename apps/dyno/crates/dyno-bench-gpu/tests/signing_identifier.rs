//! The benchmark runner's code-signing identifier must contain a dot, also after a bundler signs it again with `codesign --force -s -`
//! (Dyno ADR 0026): on macOS 27.2 the kernel shows a process the whole socket list only then. Fails when the Info.plist
//! embedded by `build.rs` is lost.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[test]
fn the_benchmark_runner_keeps_a_dotted_identifier_when_it_is_signed_again() {
    let dir = paddock_testkit::private_tempdir().unwrap();
    let copy = dir.path().join("paddock-dyno-bench-gpu");
    std::fs::copy(env!("CARGO_BIN_EXE_paddock-dyno-bench-gpu"), &copy).unwrap();
    // A 0-byte program is signed as a generic file named `<file>-<SHA-1 of the content>`; say so instead of a puzzling identifier.
    assert!(
        std::fs::metadata(&copy).unwrap().len() > 0,
        "{} is empty: something overwrote the linked program (a build script once put an empty placeholder there)",
        env!("CARGO_BIN_EXE_paddock-dyno-bench-gpu")
    );
    #[allow(clippy::disallowed_methods)]
    let sign = std::process::Command::new("/usr/bin/codesign")
        .args(["--force", "-s", "-"])
        .arg(&copy)
        .output()
        .unwrap();
    assert!(sign.status.success(), "{}", String::from_utf8_lossy(&sign.stderr));
    #[allow(clippy::disallowed_methods)]
    let shown = std::process::Command::new("/usr/bin/codesign")
        .arg("-dv")
        .arg(&copy)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&shown.stderr).into_owned();
    let id = text.lines().find_map(|l| l.strip_prefix("Identifier=")).unwrap_or("");
    assert!(id.starts_with("net.decryptology.paddock.dyno."), "identifier is {id:?}: {text}");
}
