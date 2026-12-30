//! What an app for macOS consists of, and writing it. Nothing here needs a Mac.

use crate::support::{AGENT, MANIFEST, Try};
use paddock_bundle::check::{Fault, Purpose, purpose_fits, tree};
use paddock_bundle::{BundleError, Content, Item, macos, stage};
use plist::Value;
use std::collections::BTreeSet;

/// Puts the app's folder together.
fn staged(app: &Try) -> Result<Vec<Item>, BundleError> {
    let items = macos::items(&app.source())?;
    stage::write(&items, &app.programs(), &app.out())?;
    Ok(items)
}

#[test]
fn one_manifest_gives_the_expected_tree() {
    let app = Try::new();
    let items = staged(&app).unwrap();
    let places: BTreeSet<&str> = items.iter().map(|i| i.to.as_str()).collect();
    let expected = [
        "Contents/Info.plist",
        "Contents/Library/LaunchAgents/net.example.try.agent.plist",
        "Contents/MacOS/try",
        "Contents/MacOS/try-agent",
        "Contents/Resources/icon.icns",
        "Contents/Resources/legal/NOTICES.md",
        "Contents/Resources/packaged-as",
    ];
    assert_eq!(places, BTreeSet::from(expected));
    let note = Content::Bytes(b"app\n".into());
    let is_note = |i: &Item| i.to.ends_with("packaged-as") && i.content == note;
    assert!(items.iter().any(is_note));
    assert_eq!(macos::folder(&app.source()), "Try App.app");
    assert!(tree(&app.out(), &items).unwrap().is_empty());
}

#[test]
fn macos_is_told_what_the_app_is_and_opens() {
    let app = Try::new();
    let mut source = app.source();
    source.version = "1.3.0-rc.1".parse().unwrap();
    let items = macos::items(&source).unwrap();
    let Content::Bytes(bytes) = &items[0].content else {
        panic!("Info.plist is no program")
    };
    let info: Value = plist::from_bytes(bytes).unwrap();
    let info = info.into_dictionary().unwrap();
    for (key, value) in [
        ("CFBundleDisplayName", "Try App"),
        ("CFBundleExecutable", "try"),
        ("CFBundleIdentifier", "net.example.try"),
        ("CFBundleShortVersionString", "1.3.0-rc.1"),
        ("CFBundleVersion", "1.3.0"),
        ("LSMinimumSystemVersion", "13.0"),
        ("LSApplicationCategoryType", "public.app-category.utilities"),
        ("NSMicrophoneUsageDescription", "To take a note."),
    ] {
        assert_eq!(info[key].as_string(), Some(value), "{key}");
    }
    let first = |value: &Value| value.as_array().unwrap()[0].clone();
    let entry = |key: &str| first(&info[key]).into_dictionary().unwrap();
    let kind = entry("CFBundleDocumentTypes");
    assert_eq!(
        first(&kind["CFBundleTypeExtensions"]).as_string(),
        Some("try")
    );
    assert_eq!(kind["CFBundleTypeRole"].as_string(), Some("Editor"));
    let links = &entry("CFBundleURLTypes")["CFBundleURLSchemes"];
    assert_eq!(first(links).as_string(), Some("try-app"));
}

#[test]
fn an_app_that_only_shows_its_files_says_so() {
    let app = Try::new();
    let other = MANIFEST
        .replace("\"utilities\"", "\"developer-tools\"")
        .replace("\"editor\"", "\"viewer\"");
    app.put("bundle.toml", other);
    let items = macos::items(&app.source()).unwrap();
    let Content::Bytes(bytes) = &items[0].content else {
        panic!("Info.plist is no program")
    };
    let text = std::str::from_utf8(bytes).unwrap();
    for word in ["public.app-category.developer-tools", "Viewer"] {
        assert!(text.contains(&format!("<string>{word}</string>")), "{word}");
    }
}

/// Why this app can't be packed.
fn refused(change: impl FnOnce(&Try)) -> String {
    let app = Try::new();
    change(&app);
    let why = staged(&app).unwrap_err().to_string();
    assert!(std::fs::read_dir(app.out()).is_err(), "{why}");
    why
}

#[test]
fn an_app_cannot_say_something_else_than_bundle_toml() {
    let info = |inside: &str| format!("<plist version=\"1.0\">{inside}</plist>");
    let own = "<dict><key>CFBundleVersion</key><string>9</string></dict>";
    for (text, says) in [
        (info(own), "CFBundleVersion"),
        (info("<array/>"), "no entries"),
        ("what?".to_string(), "no property list"),
    ] {
        let why = refused(|app| app.put("Info.plist", text));
        assert!(why.contains(says), "{why}");
    }
}

#[test]
fn a_job_of_launchd_has_to_be_one_of_the_app() {
    let of = "AssociatedBundleIdentifiers";
    for (was, is, key) in [
        ("net.example.try.agent", "net.other.agent", "Label"),
        ("net.example.try.agent", "net.example.try.a/b", "Label"),
        ("MacOS/try-agent", "MacOS/other", "BundleProgram"),
        (
            "<array><string>net.example.try<",
            "<array><string>net.other<",
            of,
        ),
        (of, "Other", of),
    ] {
        let why = refused(|app| app.put("agent.plist", AGENT.replace(was, is)));
        assert!(why.contains(key), "{is}: {why}");
    }
}

#[test]
fn a_file_named_in_bundle_toml_that_is_missing_is_red() {
    for name in [
        "\"NOTICES.md",
        "\"icon.icns",
        "\"Info.plist",
        "\"agent.plist",
    ] {
        let away = MANIFEST.replace(name, "\"away");
        let why = refused(|app| app.put("bundle.toml", away));
        assert!(why.contains("away"), "{name}: {why}");
    }
}

#[test]
fn a_missing_side_program_is_red() {
    let why = refused(|app| std::fs::remove_file(app.built("try-agent")).unwrap());
    assert!(why.contains("try-agent"), "{why}");
    let why = refused(|app| std::fs::write(app.built("try-agent"), "").unwrap());
    assert!(why.contains("is empty"), "{why}");
}

#[test]
fn two_files_in_one_place_are_refused() {
    let twice = "[[files]]\nfrom = \"NOTICES.md\"\nto = \"Legal/notices.md\"\n[macos]";
    let why = refused(|app| app.put("bundle.toml", MANIFEST.replace("[macos]", twice)));
    assert!(why.contains("Legal/notices.md"), "{why}");
}

#[test]
fn nothing_is_written_over_an_older_package() {
    let app = Try::new();
    std::fs::create_dir_all(app.out()).unwrap();
    assert!(matches!(staged(&app), Err(BundleError::File { .. })));
    assert_eq!(std::fs::read_dir(app.out()).unwrap().count(), 0);
}

#[test]
fn a_file_that_is_missing_changed_or_extra_is_found() {
    let app = Try::new();
    let items = staged(&app).unwrap();
    let resources = app.out().join("Contents/Resources");
    std::fs::write(resources.join("packaged-as"), "deb\n").unwrap();
    std::fs::write(resources.join("notes.txt"), "mine").unwrap();
    std::fs::remove_file(app.out().join("Contents/MacOS/try-agent")).unwrap();
    let mut found = tree(&app.out(), &items).unwrap();
    found.sort_by_key(|f| f.fault);
    let faults: Vec<_> = found.iter().map(|f| (f.fault, f.place.as_str())).collect();
    let expected = [
        (Fault::Missing, "Contents/MacOS/try-agent"),
        (Fault::Extra, "Contents/Resources/notes.txt"),
        (Fault::Changed, "Contents/Resources/packaged-as"),
    ];
    assert_eq!(faults, expected);
}

#[cfg(unix)]
#[test]
fn everybody_may_start_the_programs_and_a_link_is_refused() {
    use std::fs::Permissions;
    use std::os::unix::fs::{PermissionsExt, symlink};
    let app = Try::new();
    std::fs::set_permissions(app.built("try"), Permissions::from_mode(0o700)).unwrap();
    let items = staged(&app).unwrap();
    let mode = |of: &str| {
        let about = app.out().join(of).metadata().unwrap();
        about.permissions().mode() & 0o777
    };
    assert_eq!(mode("Contents/MacOS/try"), 0o755);
    assert_eq!(mode("Contents/Info.plist"), 0o644);
    symlink("/etc", app.out().join("Contents/etc")).unwrap();
    assert!(matches!(
        tree(&app.out(), &items),
        Err(BundleError::Refused(_))
    ));
}

#[test]
fn a_try_build_is_no_release() {
    let app = Try::new();
    let fits = |purpose| purpose_fits(&app.source().manifest, purpose).map(|f| f.fault);
    assert_eq!((fits(Purpose::Release), fits(Purpose::Try)), (None, None));
    app.put("bundle.toml", MANIFEST.replace("Try App", "Try Preview"));
    assert_eq!(fits(Purpose::Release), Some(Fault::Preview));
    assert_eq!(fits(Purpose::Try), None);
}
