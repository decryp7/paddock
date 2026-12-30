//! With Apple's `codesign`, on a program in a folder of the test. No keychain is opened, because no identity is used.

use paddock_codesign::{Maker, Part, SealError, look, seal, verify};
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
    seal(&app, "net.example.try", &[part]).unwrap();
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
    seal(&app, "net.example.try", &[]).unwrap();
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
    seal(&app, "net.example.try", &[part]).unwrap();
    let mut bytes = std::fs::read(&side).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    std::fs::write(&side, bytes).unwrap();
    assert!(matches!(verify(&app), Err(SealError::Refused { .. })));
}
