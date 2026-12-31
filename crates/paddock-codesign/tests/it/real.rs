//! With Apple's `codesign`, on a program in a folder of the test. No keychain is opened, because no identity is used.

use paddock_codesign::{Maker, Part, SealError, Signer, look, made_by, seal, verify};
use std::path::PathBuf;

/// An app with this test program as its main and its side program. The linker sealed both, as it does with every program it makes.
fn app() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("Try.app");
    let programs = app.join("Contents/MacOS");
    std::fs::create_dir_all(&programs).unwrap();
    let info = r#"<plist version="1.0"><dict><key>CFBundleExecutable</key><string>main</string></dict></plist>"#;
    std::fs::write(app.join("Contents/Info.plist"), info).unwrap();
    for name in ["main", "side"] {
        std::fs::copy(std::env::current_exe().unwrap(), programs.join(name)).unwrap();
    }
    let side = programs.join("side");
    (dir, app, side)
}

#[test]
fn an_app_is_sealed_from_the_inside_out() {
    let (_dir, app, side) = app();
    assert_eq!(look(&side).unwrap().maker, Maker::Linker);
    assert!(matches!(verify(&app), Err(SealError::Refused { .. })));
    let part = Part {
        path: side.clone(),
        identifier: "net.example.try.side".into(),
    };
    seal(&app, "net.example.try", &[part], &Signer::Nobody).unwrap();
    verify(&app).unwrap();
    let (whole, side) = (look(&app).unwrap(), look(&side).unwrap());
    assert_eq!((whole.maker, whole.hardened), (Maker::Nobody, false));
    assert_eq!(whole.identifier, "net.example.try");
    assert_eq!(side.maker, Maker::Nobody);
    assert_eq!(side.identifier, "net.example.try.side");
}

#[test]
fn a_file_changed_after_sealing_breaks_the_seal() {
    let (_dir, app, _) = app();
    seal(&app, "net.example.try", &[], &Signer::Nobody).unwrap();
    std::fs::write(app.join("Contents/Info.plist"), "changed").unwrap();
    let why = verify(&app).unwrap_err().to_string();
    assert!(why.contains("Try.app"), "{why}");
}

#[test]
fn a_byte_changed_in_a_side_program_breaks_the_seal_of_the_app() {
    let (_dir, app, side) = app();
    let part = Part {
        path: side.clone(),
        identifier: "net.example.try.side".into(),
    };
    seal(&app, "net.example.try", &[part], &Signer::Nobody).unwrap();
    let mut bytes = std::fs::read(&side).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    std::fs::write(&side, bytes).unwrap();
    assert!(matches!(verify(&app), Err(SealError::Refused { .. })));
}

/// macOS answers no, and doesn't stumble over the question.
#[test]
fn a_seal_without_an_identity_is_not_ours() {
    let (_dir, app, _) = app();
    seal(&app, "net.example.try", &[], &Signer::Nobody).unwrap();
    let certificate = "0123456789abcdef0123456789abcdef01234567".parse().unwrap();
    let why = made_by(&app, "net.example.try", &certificate).unwrap_err();
    let failed = "code failed to satisfy specified code requirement";
    assert!(
        matches!(&why, SealError::Refused { said, .. } if said.contains(failed)),
        "{why}"
    );
}

/// The control: a program of Apple's carries the certificate that it was made with, and no other name.
#[test]
fn a_seal_is_known_by_its_certificate_and_its_name() {
    let dir = tempfile::tempdir().unwrap();
    // conformance: abs-path — a program of macOS; these tests run on a Mac only
    let program = std::path::Path::new("/usr/bin/true");
    let mut asked = paddock_proc::command("/usr/bin/codesign");
    let to = format!("--extract-certificates={}", dir.path().join("c").display());
    asked.args(["--display", &to]).arg(program);
    assert!(asked.output().unwrap().status.success());
    let mut asked = paddock_proc::command("/usr/bin/shasum");
    let sum = asked.args(["-a", "1"]).arg(dir.path().join("c0")).output();
    let sum = String::from_utf8(sum.unwrap().stdout).unwrap();
    let certificate = sum.split_whitespace().next().unwrap().parse().unwrap();
    made_by(program, "com.apple.true", &certificate).unwrap();
    for (name, other) in [
        ("com.apple.false", certificate),
        ("com.apple.true", "0".repeat(40).parse().unwrap()),
    ] {
        assert!(
            matches!(
                made_by(program, name, &other),
                Err(SealError::Refused { .. })
            ),
            "{name}"
        );
    }
}
