//! Reading `bundle.toml`.

use crate::support::MANIFEST;
use paddock_bundle::Manifest;
use paddock_bundle::manifest::SystemVersion;
use paddock_testkit::{corpus, never_panics};

#[test]
fn an_unknown_field_is_refused() {
    for (was, is) in [
        ("[[files]]", "icons = 1\n[[files]]"),
        ("from = ", "form = 1\nfrom = "),
        ("role = ", "mime = 1\nrole = "),
        ("[macos]", "[macos]\nleast = 1"),
    ] {
        let why = Manifest::parse(&MANIFEST.replace(was, is))
            .unwrap_err()
            .to_string();
        assert!(why.contains("unknown field"), "{why}");
    }
}

#[test]
fn a_value_that_cannot_be_used_is_refused_with_its_field() {
    let long = "a".repeat(65);
    for (was, is, field) in [
        ("Try App", "Try/App", "name"),
        ("Try App", "Try's App", "name"),
        ("Try App", "Try $App", "name"),
        ("Try App", "Try `App", "name"),
        ("Try App", "Try_App", "name"),
        ("Try App", " Try", "name"),
        ("Try App", "Try.", "name"),
        ("Try App", long.as_str(), "name"),
        ("Try App", "", "name"),
        ("net.example.try", "try", "id"),
        ("net.example.try", "net..try", "id"),
        ("\"try\"", "\"try.exe\"", "program"),
        ("try-agent", "../agent", "program"),
        ("try-agent", "-agent", "program"),
        ("\"example.net\"", "\"example\\nnet\"", "publisher"),
        ("Tries the bundler", "", "summary"),
        ("try-app", "Try", "links"),
        ("try-app", "1try", "links"),
        ("try-app", "", "links"),
        ("[\"try\"]", "[\".try\"]", "extensions"),
        ("[\"try\"]", "[\"\"]", "extensions"),
        ("[\"try\"]", "[]", "file_types"),
        ("\"NOTICES.md", "\"/etc/hosts", "files"),
        ("legal/NOTICES.md", "../NOTICES.md", "files"),
        ("legal/NOTICES.md", "legal\\\\NOTICES.md", "files"),
        ("legal/NOTICES.md", "C:NOTICES.md", "files"),
        ("icon.icns", "./icon.icns", "macos.icon"),
        ("\"Info.plist", "\"../Info.plist", "macos"),
        ("agent.plist", "a//b.plist", "macos"),
        ("13.0", "13", "least_system"),
        ("13.0", "13.0.1", "least_system"),
        ("13.0", "+13.0", "least_system"),
    ] {
        let text = MANIFEST.replacen(was, is, 1);
        assert_ne!(text, MANIFEST, "{was}");
        let why = Manifest::parse(&text).unwrap_err().to_string();
        assert!(why.contains(&format!("{field}: `")), "{is}: {why}");
    }
    let long = format!("{MANIFEST}#{}", " ".repeat(64 * 1024));
    assert!(
        Manifest::parse(&long)
            .unwrap_err()
            .to_string()
            .contains("64 KiB")
    );
}

#[test]
fn the_programs_are_the_main_one_and_those_beside_it() {
    let manifest = Manifest::parse(MANIFEST).unwrap();
    assert_eq!(
        manifest.programs().collect::<Vec<_>>(),
        ["try", "try-agent"]
    );
    assert_eq!(manifest.macos.least_system, SystemVersion(13, 0));
}

#[test]
fn a_try_build_is_known_by_any_of_its_names() {
    assert!(!Manifest::parse(MANIFEST).unwrap().is_preview());
    for (was, is) in [
        ("Try App", "Try Preview"),
        ("\"try\"", "\"try-preview\""),
        ("net.example.try", "net.example.try.preview"),
    ] {
        let text = MANIFEST.replacen(was, is, 1);
        assert!(Manifest::parse(&text).unwrap().is_preview(), "{is}");
    }
}

#[test]
fn the_reader_never_panics() {
    let parse = |bytes: &[u8]| drop(Manifest::parse(&String::from_utf8_lossy(bytes)));
    assert!(never_panics(&corpus(MANIFEST.as_bytes()), parse).is_empty());
}
