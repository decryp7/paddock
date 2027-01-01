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

/// The app's service runs from its folder. It is another program than the helper and another service.
#[test]
fn the_service_is_a_side_program_with_a_name() {
    let service = |program: &str, name: &str, more: &str| {
        Manifest::parse(&format!(
            "{MANIFEST}[windows]\nicon = \"icon.ico\"\n[windows.service]\nprogram = \"{program}\"\nname = \"{name}\"\n{more}"
        ))
    };
    let named = service("try-agent", "Try", "").unwrap().windows.unwrap();
    assert_eq!(named.service.unwrap().name, "Try");
    assert_eq!(named.helper, None);
    let helper = "[windows.helper]\nprogram = \"try-agent\"\nservice = \"TryHelper\"\n";
    for (program, name, more, field) in [
        ("try", "Try", "", "windows.service.program"),
        ("other", "Try", "", "windows.service.program"),
        ("try-agent", "Try It", "", "windows.service.name"),
        ("try-agent", "$TEMP", "", "windows.service.name"),
        ("try-agent", "", "", "windows.service.name"),
        ("try-agent", "Try", helper, "windows.service.program"),
    ] {
        let why = service(program, name, more).unwrap_err().to_string();
        assert!(why.contains(field), "{program}, {name}: {why}");
    }
}

#[test]
fn the_helper_is_a_side_program_with_a_service() {
    let helper = |program: &str, service: &str| {
        Manifest::parse(&format!(
            "{MANIFEST}[windows]\nicon = \"icon.ico\"\n[windows.helper]\nprogram = \"{program}\"\nservice = \"{service}\"\n"
        ))
    };
    let named = helper("try-agent", "TryHelper").unwrap();
    assert_eq!(named.windows.unwrap().helper.unwrap().service, "TryHelper");
    // The main program can't run as the service beside itself, and nothing in the name may end the text of the installer.
    for (program, service, field) in [
        ("try", "TryHelper", "windows.helper.program"),
        ("other", "TryHelper", "windows.helper.program"),
        ("try-agent", "Try Helper", "windows.helper.service"),
        ("try-agent", "$TEMP", "windows.helper.service"),
        ("try-agent", "a\\\\b", "windows.helper.service"),
        ("try-agent", "", "windows.helper.service"),
    ] {
        let why = helper(program, service).unwrap_err().to_string();
        assert!(
            why.contains(&format!("{field}: `")),
            "{program} {service}: {why}"
        );
    }
    let on_a_mac = |program: &str| {
        let named = format!("[macos]\nhelper = \"{program}\"\n");
        Manifest::parse(&MANIFEST.replacen("[macos]\n", &named, 1))
    };
    let named = on_a_mac("try-agent").unwrap();
    assert_eq!(named.macos.helper.as_deref(), Some("try-agent"));
    for program in ["try", "other", ""] {
        let why = on_a_mac(program).unwrap_err().to_string();
        assert!(why.contains("macos.helper: `"), "{program}: {why}");
    }
}

#[test]
fn only_a_side_program_is_named_for_a_console() {
    let named = |name: &str| {
        let part = format!("[windows]\nicon = \"icon.ico\"\nconsole = [\"{name}\"]\n");
        Manifest::parse(&format!("{MANIFEST}{part}"))
    };
    assert_eq!(
        named("try-agent").unwrap().windows.unwrap().console,
        ["try-agent"]
    );
    for name in ["try", "other", ""] {
        let why = named(name).unwrap_err().to_string();
        assert!(why.contains("windows.console: `"), "{name}: {why}");
    }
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
