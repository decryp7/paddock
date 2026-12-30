//! Starting the programs of a finished package with `--self-test`, on every system.

use crate::support::{Try, without_self_test};
use paddock_bundle::check::{Fault, Finding, start_all, starts};

#[test]
fn a_program_says_itself_whether_it_starts() {
    let app = Try::new();
    for name in ["try-broken", "try-silent", "try-strange"] {
        app.program(name);
    }
    without_self_test(&app.built("try-strange"));
    // It has the word in it and is no program.
    std::fs::write(app.built("try-text"), "self-test").unwrap();
    for (name, says) in [
        ("try", None),
        ("try-broken", Some("the engine is broken")),
        ("try-silent", Some("made no self-test")),
        ("try-strange", Some("was not started")),
        ("try-text", Some("")),
    ] {
        let found = starts(&app.built(name), "its place").unwrap().err();
        assert_eq!(found.is_some(), says.is_some(), "{name}: {found:?}");
        if let (Some(found), Some(says)) = (found, says) {
            assert_eq!(
                (found.fault, found.place.as_str()),
                (Fault::Start, "its place")
            );
            assert!(found.what.contains(says), "{name}: {found}");
        }
    }
    assert!(
        starts(&app.built("none"), "none").is_err(),
        "it can't be read"
    );
}

#[test]
fn nothing_is_started_behind_a_wrong_seal_or_library() {
    let app = Try::new();
    app.program("try-broken");
    let broken = app.built("try-broken");
    let programs = [(broken.as_path(), "try-broken".to_string())];
    let found = |fault| {
        let mut found = vec![Finding {
            fault,
            place: "try".into(),
            what: "of the test".into(),
        }];
        start_all(&mut found, &app.source().manifest, &programs).unwrap();
        found.pop().unwrap().to_string()
    };
    for fault in [Fault::Seal, Fault::Linked] {
        let last = found(fault);
        assert!(last.contains("none was started"), "{last}");
    }
    let last = found(Fault::Icon);
    assert!(last.contains("the engine is broken"), "{last}");
}
