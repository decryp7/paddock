//! The folder that goes into Program Files. Nothing here needs Windows: the programs are only read.

use crate::exe::{NUMBERS, numbered, program};
use crate::support::{MANIFEST, Try};
#[cfg(windows)]
use crate::support::{Place, broken_in_every_way, without_self_test};
use paddock_bundle::check::Fault;
#[cfg(windows)]
use paddock_bundle::check::Finding;
#[cfg(windows)]
use paddock_bundle::windows::start;
use paddock_bundle::windows::{folder, items};
use paddock_bundle::{BundleError, Manifest, stage};
use std::path::PathBuf;

const PART: &str = "[windows]\nicon = \"icon.ico\"\n";
const SAYS: [(&str, &str); 1] = [("ProductVersion", "1.2.3")];

/// An app whose programs are for Windows, and the finished folder.
fn staged(change: impl FnOnce(&Try)) -> (Try, PathBuf) {
    let app = Try::new();
    app.put("bundle.toml", format!("{MANIFEST}{PART}"));
    for name in ["try", "try-agent", "paddock-setup"] {
        let version: &[_] = if name == "try" { &SAYS } else { &[] };
        let made = program(&["kernel32.dll"], &[], version);
        std::fs::write(app.built(name), made).unwrap();
    }
    change(&app);
    let to = app.out().with_file_name("windows");
    stage::write(&items(&app.source()).unwrap(), &app.programs(), &to).unwrap();
    (app, to)
}

fn faults(change: impl FnOnce(&Try)) -> Vec<(Fault, String)> {
    let (app, to) = staged(change);
    let found = folder(&to, &app.source()).unwrap();
    found.into_iter().map(|f| (f.fault, f.place)).collect()
}

#[test]
fn one_manifest_gives_the_folder_in_program_files() {
    let (app, to) = staged(|_| {});
    let expected = [
        "legal/NOTICES.md",
        "packaged-as",
        "paddock-setup.exe",
        "try-agent.exe",
        "try.exe",
    ];
    assert!(stage::files(&to).unwrap().into_keys().eq(expected));
    assert_eq!(
        std::fs::read_to_string(to.join("packaged-as")).unwrap(),
        "setup\n"
    );
    assert_eq!(folder(&to, &app.source()).unwrap(), []);
}

#[test]
fn a_package_of_another_version_is_red() {
    let old: &[_] = &[("ProductVersion", "1.2.2")];
    for (texts, numbers, count) in [
        (old, NUMBERS, 1),
        // The text is right, and `paddock-setup` would read 0.0.0.
        (&SAYS, [0, 0], 1),
        (&SAYS, [0x0001_0002, 0x0002_0000], 1),
        (&[], NUMBERS, 2),
    ] {
        let made = numbered(&[], &[], texts, numbers);
        let found = faults(|app| std::fs::write(app.built("try"), made).unwrap());
        let expected = vec![(Fault::Version, "try.exe".to_string()); count];
        assert_eq!(found, expected, "{texts:?} {numbers:?}");
    }
}

#[test]
fn a_library_that_is_not_in_the_folder_is_red() {
    let made = program(&["vcruntime140.dll"], &[], &[]);
    let found = faults(|app| std::fs::write(app.built("try-agent"), made).unwrap());
    assert_eq!(found, [(Fault::Linked, "try-agent.exe".to_string())]);
    // A library among the files is looked at too.
    let made = program(&["other.dll"], &[], &[]);
    let found = faults(|app| app.put("NOTICES.md", made));
    assert_eq!(found, [(Fault::Linked, "legal/NOTICES.md".to_string())]);
}

#[test]
fn a_program_that_cannot_be_read_is_not_known_to_be_good() {
    let (app, to) = staged(|app| std::fs::write(app.built("try-agent"), "no program").unwrap());
    let why = folder(&to, &app.source()).unwrap_err().to_string();
    assert!(why.contains("try-agent.exe"), "{why}");
}

#[test]
fn what_is_missing_or_extra_is_found() {
    let (app, to) = staged(|_| {});
    std::fs::remove_file(to.join("paddock-setup.exe")).unwrap();
    std::fs::write(to.join("notes.txt"), "mine").unwrap();
    let found = folder(&to, &app.source()).unwrap();
    let found: Vec<_> = found.iter().map(|f| (f.fault, f.place.as_str())).collect();
    assert_eq!(
        found,
        [
            (Fault::Missing, "paddock-setup.exe"),
            (Fault::Extra, "notes.txt")
        ]
    );
}

#[test]
fn bundle_toml_without_windows_gives_no_package() {
    let app = Try::new();
    let why = items(&app.source()).unwrap_err();
    assert!(matches!(why, BundleError::Refused(_)));
}

#[test]
fn a_program_cannot_have_the_name_of_one_of_the_installer() {
    for name in ["paddock-setup", "Uninstall"] {
        let text = format!("{MANIFEST}{PART}").replace("try-agent", name);
        let why = Manifest::parse(&text).unwrap_err().to_string();
        assert!(why.contains("program"), "{why}");
    }
    let text = format!("{MANIFEST}{PART}").replace("icon.ico", "../icon.ico");
    assert!(Manifest::parse(&text).is_err());
}

/// With programs that start, which have no version of the app.
#[cfg(windows)]
fn started(change: impl FnOnce(&Try)) -> (Try, PathBuf) {
    staged(|app| {
        for name in ["try", "try-agent", "paddock-setup"] {
            app.program(name);
        }
        change(app);
    })
}

#[cfg(windows)]
fn check((app, to): &(Try, PathBuf)) -> Vec<Finding> {
    let mut found = start(to, &app.source()).unwrap();
    found.retain(|f| f.fault != Fault::Version);
    found
}

#[cfg(windows)]
#[test]
fn a_folder_broken_in_any_way_is_red() {
    let finished = || {
        let made = started(|_| {});
        let to = made.1.clone();
        let place = move |name: &str| to.join(format!("{name}.exe"));
        (made, Box::new(place) as Place)
    };
    broken_in_every_way(finished, check);
}

#[cfg(windows)]
#[test]
fn a_program_without_a_self_test_is_red() {
    let found = check(&started(|app| without_self_test(&app.built("try"))));
    let found: Vec<_> = found.iter().map(|f| (f.fault, f.place.as_str())).collect();
    assert_eq!(found, [(Fault::Start, "try.exe")]);
}

/// Windows would open a window for it and wait.
#[cfg(windows)]
#[test]
fn nothing_is_started_when_a_library_is_missing() {
    let made = program(&["other.dll"], &[], &SAYS);
    let found = check(&started(|app| {
        std::fs::write(app.built("try-agent"), made).unwrap()
    }));
    let found: Vec<_> = found.iter().map(|f| (f.fault, f.place.as_str())).collect();
    let expected = [
        (Fault::Linked, "try-agent.exe"),
        (Fault::Start, "the programs"),
    ];
    assert_eq!(found, expected);
}
