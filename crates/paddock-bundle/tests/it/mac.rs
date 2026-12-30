//! A whole app on a Mac: put together, sealed without an identity, compared, its programs started with `--self-test`. It stays in a folder of the test,
//! no keychain is opened and nothing is installed.

use crate::support::{MANIFEST, Place, Try, broken_in_every_way, drawing, icns, without_self_test};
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

/// What is wrong with the app. That no program was started because of it is held here, and not said again in each test.
fn check(made: &Try) -> Vec<Finding> {
    let mut found = app(&made.out(), &made.source(), Purpose::Release).unwrap();
    let crashes = |f: &Finding| matches!(f.fault, Fault::Seal | Fault::Linked);
    if found.iter().any(crashes) {
        let last = found.pop().unwrap();
        assert!(last.what.contains("none was started"), "{last}");
    }
    found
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
fn an_app_broken_in_any_way_is_red() {
    let finished = || {
        let made = seal(staged(|_| {}));
        let programs = made.out().join("Contents/MacOS");
        (
            made,
            Box::new(move |name: &str| programs.join(name)) as Place,
        )
    };
    broken_in_every_way(finished, check);
}

#[test]
fn a_side_program_without_a_good_self_test_is_red() {
    for (name, says) in [
        ("try-broken", "the engine is broken"),
        ("try-silent", "made no self-test"),
        ("try-strange", "was not started"),
    ] {
        let more = MANIFEST.replace("[\"try-agent\"]", &format!("[\"try-agent\", \"{name}\"]"));
        let made = seal(staged(|app| {
            app.put("bundle.toml", more);
            app.program(name);
            if name == "try-strange" {
                without_self_test(&app.built(name));
            }
        }));
        let found = check(&made);
        assert_eq!(faults(&found), [Fault::Start], "{found:?}");
        assert!(found[0].what.contains(says), "{found:?}");
    }
}

#[test]
fn a_main_program_without_a_self_test_is_red_and_not_started() {
    let made = seal(staged(|app| without_self_test(&app.built("try"))));
    let found = check(&made);
    assert_eq!(faults(&found), [Fault::Start], "{found:?}");
    assert_eq!(found[0].place, "Contents/MacOS/try");
    assert!(found[0].what.contains("was not started"), "{found:?}");
}

#[test]
fn a_library_that_is_not_in_the_app_is_red_in_a_real_program() {
    // The folder of Swift's libraries, where one of ours is never found.
    let library = "@rpath/libgone.dylib";
    let made = staged(|_| {});
    let system = "/usr/lib/libSystem.B.dylib";
    for how in [
        &["-change", system, library][..],
        &["-add_rpath", "/usr/lib/swift"],
    ] {
        tool(&made, "/usr/bin/install_name_tool", how);
    }
    let found = check(&seal(made));
    assert_eq!(faults(&found), [Fault::Linked], "{found:?}");
    assert!(found[0].what.contains(library), "{found:?}");
}

#[test]
fn a_byte_changed_in_a_side_program_after_the_seal_is_red() {
    let made = seal(staged(|_| {}));
    let side = made.out().join("Contents/MacOS/try-agent");
    let mut bytes = std::fs::read(&side).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    std::fs::write(side, bytes).unwrap();
    let found = check(&made);
    assert_eq!(faults(&found), [Fault::Seal], "{found:?}");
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
    // The other forms are known by their first four bytes: 32 bit, and several processors in one file, small and large.
    let start = |bytes: u32| bytes.to_be_bytes().to_vec();
    let others = [0xcefa_edfe, 0xcafe_babe, 0xcafe_babf].map(start);
    for library in others.into_iter().chain([library]) {
        let made = seal(staged(|app| app.put("NOTICES.md", library)));
        let found = check(&made);
        assert_eq!(faults(&found), [Fault::Linked], "{found:?}");
        assert!(found[0].what.contains("not known"), "{found:?}");
    }
}
