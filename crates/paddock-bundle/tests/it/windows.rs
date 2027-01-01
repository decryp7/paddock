//! The folder that goes into Program Files. Nothing here needs Windows: the programs are only read.

use crate::exe::{NUMBERS, from_beside, numbered, of_kind, program};
use crate::support::{MANIFEST, Try, drawing, ico};
#[cfg(windows)]
use crate::support::{Place, broken_in_every_way, without_self_test};
use paddock_bundle::check::Fault;
#[cfg(windows)]
use paddock_bundle::check::Finding;
use paddock_bundle::installer::{self, Harness, make_with};
#[cfg(windows)]
use paddock_bundle::windows::start;
use paddock_bundle::windows::{build_lines, folder, items};
use paddock_bundle::{BundleError, Manifest, stage};
use std::path::{Path, PathBuf};

const PART: &str = "[windows]\nicon = \"icon.ico\"\n";
pub const SAYS: [(&str, &str); 1] = [("ProductVersion", "1.2.3")];

/// A `paddock-setup` that asks for `libraries` and says that it is this tree's and was built for the app `product`.
pub fn setup(product: &str, libraries: &[&str]) -> Vec<u8> {
    let version = semver::Version::parse(paddock_setup::PROGRAM_VERSION).unwrap();
    let [major, minor, patch] =
        [version.major, version.minor, version.patch].map(|n| u32::try_from(n).unwrap());
    let texts = [
        ("ProductName", product),
        ("ProductVersion", paddock_setup::PROGRAM_VERSION),
    ];
    numbered(libraries, &[], &texts, [major << 16 | minor, patch << 16])
}

/// An app whose programs are for Windows, and the finished folder.
pub fn staged(change: impl FnOnce(&Try)) -> (Try, PathBuf) {
    let app = Try::new();
    app.put("bundle.toml", format!("{MANIFEST}{PART}"));
    app.put("icon.ico", ico(&[&drawing(0..32), &drawing(2..30)]));
    std::fs::write(
        app.built("paddock-setup"),
        setup("Try App", &["kernel32.dll"]),
    )
    .unwrap();
    for name in ["try", "try-agent"] {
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
        "nsis.txt",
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

/// NSIS puts its own start program and each plug-in that our script calls into the installer.
#[test]
fn every_installer_holds_the_licences_of_what_nsis_puts_into_it() {
    let (_app, to) = staged(|_| {});
    let licences = std::fs::read_to_string(to.join("nsis.txt")).unwrap();
    // The one in the package store. Another version comes with another text.
    let tools = include_str!("../../packing-tools.toml");
    let version = tools.split("nsis/").nth(1).unwrap();
    let version = version.split('/').next().unwrap();
    assert_eq!(
        licences.matches(&format!("NSIS {version} ")).count(),
        2,
        "{version}"
    );
    let scripts = [
        include_str!("../../nsis/installer.nsi"),
        paddock_setup::INSTALLER_INCLUDE,
    ];
    let calls = scripts.iter().flat_map(|script| script.lines());
    let plugins: std::collections::BTreeSet<_> = calls
        .filter_map(|line| Some(line.trim().split_once("::")?.0))
        .filter(|name| name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        // Only an installer of Tauri has it.
        .filter(|name| *name != "nsis_tauri_utils")
        .collect();
    assert!(plugins.len() >= 3, "{plugins:?}");
    let head = licences.split("COPYRIGHT\n").next().unwrap();
    let missing: Vec<_> = plugins
        .iter()
        .filter(|name| !head.contains(**name))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
    for licence in [
        "ZLIB/LIBPNG LICENSE\n",
        "BZIP2 LICENSE\n",
        "COMMON PUBLIC LICENSE VERSION 1.0\n",
    ] {
        assert!(licences.contains(licence), "{licence}");
    }
}

/// Before `makensis` starts, which would say something else about it.
#[test]
fn no_file_takes_a_name_of_the_installer() {
    let none = Path::new("no makensis");
    for to in [
        "Uninstall.exe",
        "updates/a.txt",
        "installed-files.txt",
        "data/a$b",
    ] {
        let (app, folder) = staged(|_| {});
        let text = format!("{MANIFEST}{PART}").replace("legal/NOTICES.md", to);
        app.put("bundle.toml", text);
        let work = folder.with_file_name("work");
        let harness = Harness {
            key: String::new(),
            setup_version: "1.0.0".into(),
            without: None,
        };
        let made = make_with(&app.source(), &app.programs(), none, &work, Some(&harness));
        let error = made.unwrap_err();
        let said = error.to_string();
        assert!(
            said.contains(&format!("{to:?} can't be a file of the app")),
            "{said}"
        );
    }
}

#[test]
fn a_finished_installer_says_what_it_is() {
    let (app, folder) = staged(|_| {});
    let include = |line: &&str| line.starts_with("!define PADDOCK_INCLUDE_VERSION");
    let include = paddock_setup::INSTALLER_INCLUDE
        .lines()
        .find(include)
        .unwrap();
    let include = include.split('"').nth(1).unwrap();
    let good = [
        ("ProductName", "Try App"),
        ("PaddockInclude", include),
        ("ProductVersion", "1.2.3"),
    ];
    let found = |name: &str, texts: &[_]| {
        let path = folder.with_file_name(name);
        std::fs::write(&path, program(&[], &[], texts)).unwrap();
        let found = installer::check(&path, &app.source()).unwrap();
        found.into_iter().map(|f| f.what).collect::<Vec<_>>()
    };
    let name = "Try App_1.2.3_x64-setup.exe";
    assert!(found(name, &good).is_empty());
    let to_try = found("Try App.dev_1.2.3_x64-setup.exe", &good);
    assert_eq!(to_try, [format!("it has to be called {name}")]);
    assert_eq!(
        found("setup.exe", &good),
        [format!("it has to be called {name}")]
    );
    for (at, text, says) in [
        (0, None, "it doesn't say its ProductName"),
        (0, Some("Other"), "its ProductName is Other, not Try App"),
        (1, None, "it is an installer for a test"),
        (1, Some("9"), "its PaddockInclude is 9, not"),
        (2, Some("1.2.2"), "says it is version 1.2.2, not 1.2.3"),
    ] {
        let mut texts = good.to_vec();
        match text {
            Some(text) => texts[at].1 = text,
            None => drop(texts.remove(at)),
        }
        let found = found(name, &texts);
        assert!(
            found.len() == 1 && found[0].contains(says),
            "{says}: {found:?}"
        );
    }
}

/// An install ends the programs in the app's folder and not those below it, so an update would always find such a file in use.
#[test]
fn a_program_in_a_subfolder_is_refused() {
    let app = Try::new();
    for (to, refused) in [("tools/more.EXE", true), ("more.exe", false)] {
        let more = format!("[[files]]\nfrom = \"NOTICES.md\"\nto = \"{to}\"\n");
        app.put("bundle.toml", format!("{MANIFEST}{more}{PART}"));
        let items = items(&app.source());
        assert_eq!(items.is_err(), refused, "{to}: {items:?}");
    }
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
        let mut found = faults(|app| std::fs::write(app.built("try"), made).unwrap());
        found.retain(|(fault, _)| *fault != Fault::Icon);
        let expected = vec![(Fault::Version, "try.exe".to_string()); count];
        assert_eq!(found, expected, "{texts:?} {numbers:?}");
    }
}

/// `windows.console` of `bundle.toml` names the programs that open a console window. Every other one, `paddock-setup` included, opens none.
#[test]
fn a_console_window_that_nobody_expects_and_a_missing_one_are_red() {
    for (name, kind, named, red) in [
        ("try-agent", 2, false, false),
        ("try-agent", 3, false, true),
        ("try-agent", 3, true, false),
        ("try-agent", 2, true, true),
        ("try-agent", 1, false, true),
        ("try", 3, false, true),
        ("paddock-setup", 3, false, true),
    ] {
        let found = faults(|app| {
            let built = std::fs::read(app.built(name)).unwrap();
            std::fs::write(app.built(name), of_kind(built, kind)).unwrap();
            if named {
                let part = "[windows]\nconsole = [\"try-agent\"]\n";
                let text = format!("{MANIFEST}{PART}").replacen("[windows]\n", part, 1);
                app.put("bundle.toml", text);
            }
        });
        let expected = red.then(|| (Fault::Console, format!("{name}.exe")));
        assert_eq!(found, Vec::from_iter(expected), "{name} {kind} {named}");
    }
}

/// Its texts come from its own build script, which only warns when it can't write them.
#[test]
fn a_setup_of_another_app_or_another_version_is_red() {
    let of = paddock_setup::PROGRAM_VERSION;
    let ours = [("ProductName", "Try App"), ("ProductVersion", of)];
    for (made, count) in [
        (setup("Try App", &[]), 0),
        (setup("Other App", &[]), 1),
        // No texts and no numbers.
        (program(&[], &[], &[]), 3),
        (
            program(&[], &[], &[ours[0], ("ProductVersion", "0.0.1")]),
            2,
        ),
        (numbered(&[], &[], &ours, [0, 1 << 16]), 1),
    ] {
        let found = faults(|app| std::fs::write(app.built("paddock-setup"), made).unwrap());
        let expected = vec![(Fault::Version, "paddock-setup.exe".to_string()); count];
        assert_eq!(found, expected);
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

/// The installer starts `paddock-setup` from a temporary folder. The app's own programs lie in Program Files.
#[test]
fn a_setup_that_takes_its_libraries_from_beside_it_is_red() {
    let made = from_beside(setup("Try App", &["version.dll"]));
    for (name, expected) in [
        ("try-agent", vec![]),
        (
            "paddock-setup",
            vec![(Fault::Linked, "paddock-setup.exe".to_string())],
        ),
    ] {
        let found = faults(|app| std::fs::write(app.built(name), &made).unwrap());
        assert_eq!(found, expected, "{name}");
    }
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
fn a_program_cannot_have_the_name_of_one_that_the_bundler_brings() {
    for (part, name) in [
        (PART, "Paddock-Setup"),
        ("", "paddock-setup"),
        (PART, "Uninstall"),
    ] {
        let text = format!("{MANIFEST}{part}").replace("try-agent", name);
        let why = Manifest::parse(&text).unwrap_err().to_string();
        assert!(why.contains("program"), "{why}");
    }
    // Only Windows has an uninstaller.
    assert!(Manifest::parse(&MANIFEST.replace("try-agent", "uninstall")).is_ok());
    let text = format!("{MANIFEST}{PART}").replace("icon.ico", "../icon.ico");
    assert!(Manifest::parse(&text).is_err());
}

#[test]
fn a_program_without_an_icon_and_an_icon_that_nobody_can_see_are_red() {
    let red = |change: &dyn Fn(&Try)| {
        let (app, to) = staged(change);
        let found = folder(&to, &app.source()).unwrap();
        assert!(found.iter().all(|f| f.fault == Fault::Icon), "{found:?}");
        found.into_iter().map(|f| f.to_string()).collect::<Vec<_>>()
    };
    let without = red(&|app| {
        // The number of the kind "icon" in the list of its resources.
        let mut made = std::fs::read(app.built("try")).unwrap();
        let kinds = made
            .windows(8)
            .position(|part| part == [14, 0, 0, 0, 0x40, 0, 0, 0x80]);
        made[kinds.unwrap()] = 15;
        std::fs::write(app.built("try"), made).unwrap();
    });
    assert!(
        without.len() == 1 && without[0].contains("try.exe: has no icon"),
        "{without:?}"
    );
    let small = red(&|app| app.put("icon.ico", ico(&[&drawing(0..32), &drawing(0..10)])));
    assert!(
        small.len() == 2 && small[0].contains("covers 31 %"),
        "{small:?}"
    );
    let good = ico(&[&drawing(0..32)]);
    let mut none = good.clone();
    none[4] = 0;
    for broken in [
        &good[..20],
        &good[..good.len() - 1],
        b"no icon",
        &none,
        &ico(&[b"no picture"]),
    ] {
        assert_eq!(red(&|app| app.put("icon.ico", broken)).len(), 1);
    }
}

/// The entries of a `.res` file: the kind and the number of each, and what it holds.
fn entries(mut file: &[u8]) -> Vec<(u16, u16, &[u8])> {
    let mut found = Vec::new();
    while !file.is_empty() {
        let word = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        let id = |at: usize| u16::from_le_bytes([file[at], file[at + 1]]);
        let (size, head) = (word(0), word(4));
        found.push((id(10), id(14), &file[head..head + size]));
        file = &file[(head + size).next_multiple_of(4)..];
    }
    found
}

/// That the linker takes it, and Windows reads it, is shown with the kit's sample.
#[test]
fn a_build_script_gives_the_program_its_version_and_icon() {
    let (app, _) = staged(|_| {});
    let bundle = app.programs().with_file_name("bundle.toml");
    let out = app.programs();
    let lines = |system: &str, missing: &str| {
        build_lines(&bundle, |name| {
            let value = match name {
                "CARGO_CFG_TARGET_OS" => system.into(),
                "CARGO_PKG_VERSION" => "1.2.3".into(),
                "OUT_DIR" => out.clone().into_os_string(),
                other => panic!("asked for {other}"),
            };
            (name != missing).then_some(value)
        })
    };
    assert_eq!(lines("macos", "").unwrap().len(), 1);
    let resource = out.join("app.res");
    assert!(!resource.try_exists().unwrap());
    let said = lines("windows", "").unwrap();
    assert_eq!(
        said[2],
        format!("rustc-link-arg-bins={}", resource.display())
    );

    let made = std::fs::read(&resource).unwrap();
    let entries = entries(&made);
    let kinds: Vec<_> = entries.iter().map(|(kind, id, _)| (*kind, *id)).collect();
    assert_eq!(kinds, [(0, 0), (16, 1), (3, 1), (3, 2), (14, 1)]);
    assert_eq!(entries[2].2, drawing(0..32));
    let list = entries[4].2;
    assert_eq!(list.len(), 6 + 2 * 14);
    assert_eq!(
        (&list[..8], &list[18..20], &list[32..]),
        (&[0, 0, 1, 0, 2, 0, 32, 32][..], &[1, 0][..], &[2, 0][..])
    );

    for missing in ["CARGO_CFG_TARGET_OS", "CARGO_PKG_VERSION", "OUT_DIR"] {
        let why = lines("windows", missing).unwrap_err().to_string();
        assert!(why.contains(missing), "{why}");
    }
    assert!(build_lines(Path::new("none.toml"), |_| Some("windows".into())).is_err());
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
    found.retain(|f| !matches!(f.fault, Fault::Version | Fault::Icon | Fault::Console));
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
