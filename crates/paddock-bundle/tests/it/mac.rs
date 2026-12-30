//! A whole app on a Mac: put together, sealed without an identity, compared, its side program started. It stays in a folder of the test,
//! no keychain is opened and nothing is installed.

use crate::support::{MANIFEST, Try, drawing, icns};
use paddock_bundle::check::{Fault, Finding, Purpose, app};
use paddock_bundle::{macos, stage};
use paddock_proc::{Limits, command, run_bounded};

fn staged(change: impl FnOnce(&Try)) -> Try {
    let made = Try::new();
    change(&made);
    let items = macos::items(&made.source()).unwrap();
    stage::write(&items, &made.programs(), &made.out()).unwrap();
    made
}

fn seal(made: Try) -> Try {
    macos::seal(&made.out(), &made.source()).unwrap();
    made
}

fn check(made: &Try) -> Vec<Finding> {
    app(&made.out(), &made.source(), Purpose::Release).unwrap()
}

fn faults(found: &[Finding]) -> Vec<Fault> {
    let mut faults: Vec<_> = found.iter().map(|f| f.fault).collect();
    faults.sort();
    faults.dedup();
    faults
}

/// Runs one of Apple's tools on the app's side program.
fn tool(made: &Try, name: &str, args: &[&str]) {
    let mut asked = command(name);
    let side = made.out().join("Contents/MacOS/try-agent");
    asked.args(args).arg(side);
    let out = run_bounded(asked, Limits::hang_guarded()).unwrap();
    assert!(out.success(), "{name}");
}

#[test]
fn a_finished_app_has_no_finding() {
    let made = seal(staged(|_| {}));
    assert_eq!(check(&made), []);
}

#[test]
fn an_app_that_only_the_linker_sealed_is_red() {
    let made = staged(|_| {});
    let found = check(&made);
    assert_eq!(faults(&found), [Fault::Seal], "{found:?}");
    let linker = |f: &&Finding| f.what.contains("only the linker");
    assert_eq!(found.iter().filter(linker).count(), 2, "{found:?}");
    // And its files are not sealed.
    assert!(found.iter().any(|f| f.place == "the app"), "{found:?}");
}

#[test]
fn a_side_program_that_does_not_start_in_the_app_is_red() {
    let more = MANIFEST.replace("[\"try-agent\"]", "[\"try-agent\", \"try-broken\"]");
    let made = seal(staged(|app| {
        app.put("bundle.toml", more);
        app.program("try-broken");
    }));
    let found = check(&made);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].fault, Fault::Start);
    assert!(found[0].what.contains("the engine is broken"), "{found:?}");
}

#[test]
fn a_file_changed_after_the_seal_is_red() {
    let made = seal(staged(|_| {}));
    let note = made.out().join("Contents/Resources/packaged-as");
    std::fs::write(note, "deb\n").unwrap();
    assert_eq!(faults(&check(&made)), [Fault::Changed, Fault::Seal]);
}

#[test]
fn a_program_sealed_under_another_name_or_hardened_is_red() {
    let made = seal(staged(|_| {}));
    for (more, says) in [
        (["--identifier", "net.other"], "net.other"),
        (["--options", "runtime"], "hardened"),
    ] {
        let how = [&["--force", "--sign", "-"], &more[..]].concat();
        tool(&made, "/usr/bin/codesign", &how);
        let found = check(&made);
        let says = |f: &Finding| f.fault == Fault::Seal && f.what.contains(says);
        assert!(found.iter().any(says), "{found:?}");
    }
}

#[test]
fn a_run_path_of_the_build_machine_is_red_in_a_real_program() {
    let made = staged(|_| {});
    let path = "/Users/somebody/target/release";
    tool(&made, "/usr/bin/install_name_tool", &["-add_rpath", path]);
    let found = check(&seal(made));
    assert_eq!(faults(&found), [Fault::Linked], "{found:?}");
    assert!(found[0].what.contains(path), "{found:?}");
}

#[test]
fn a_small_drawing_is_red_in_an_app() {
    let made = seal(staged(|app| app.put("icon.icns", icns(&drawing(0..10)))));
    assert_eq!(faults(&check(&made)), [Fault::Icon]);
}

#[test]
fn a_try_build_is_red_as_a_release() {
    let text = MANIFEST.replace("\"try\"\npub", "\"try-preview\"\npub");
    let made = seal(staged(|app| {
        app.put("bundle.toml", text);
        app.program("try-preview");
    }));
    assert_eq!(faults(&check(&made)), [Fault::Preview]);
    assert_eq!(app(&made.out(), &made.source(), Purpose::Try).unwrap(), []);
}

#[test]
fn an_app_that_is_not_there_is_never_green() {
    let made = Try::new();
    assert!(app(&made.out(), &made.source(), Purpose::Release).is_err());
}

#[test]
fn a_program_that_cannot_be_read_is_not_known_to_be_good() {
    use std::os::unix::fs::PermissionsExt;
    let made = seal(staged(|_| {}));
    std::fs::write(made.out().join("Contents/MacOS/try-agent"), "no program").unwrap();
    assert!(app(&made.out(), &made.source(), Purpose::Release).is_err());
    let made = seal(staged(|_| {}));
    let info = made.out().join("Contents/Info.plist");
    std::fs::set_permissions(info, std::fs::Permissions::from_mode(0o0)).unwrap();
    assert!(app(&made.out(), &made.source(), Purpose::Release).is_err());
}

#[test]
fn a_library_named_only_as_a_file_is_red() {
    let library = std::fs::read(env!("CARGO_BIN_EXE_paddock-bundle-test-program")).unwrap();
    let made = seal(staged(|app| app.put("NOTICES.md", library)));
    let found = check(&made);
    assert_eq!(faults(&found), [Fault::Linked], "{found:?}");
    assert!(found[0].what.contains("not known"), "{found:?}");
}
