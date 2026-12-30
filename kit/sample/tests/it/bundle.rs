//! `bundle.toml` and the program say the same: macOS starts the one that `bundle.toml` names, and hands it the links named there. And the
//! really built program goes into a package that has no fault.

use paddock_bundle::Source;
use paddock_sample::SPEC;
use std::path::Path;

fn source() -> Source {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("bundle.toml");
    Source::open(&file, SPEC.version.parse().unwrap()).unwrap()
}

/// The really built programs have neither a key nor, in `paddock-setup`, the names of the app. Once `bundle.toml` doesn't say so, each of these
/// `places` is a fault, and nothing else is.
fn asked_for_a_key(found: &[paddock_bundle::check::Finding], places: &[&str]) {
    assert!(found.iter().all(|f| f.fault == paddock_bundle::check::Fault::Updates), "{found:?}");
    for place in places {
        assert!(found.iter().any(|f| f.place.ends_with(place)), "{place}: {found:?}");
    }
}

/// A program that didn't know `--self-test` would open its window on the screen of whoever runs the tests. The check looks for the word in
/// the program first.
#[cfg(target_os = "macos")]
#[test]
fn the_built_program_goes_into_an_app_without_a_fault() {
    use paddock_bundle::{check, macos, stage};
    let (mut source, folder) = (source(), paddock_testkit::tempdir());
    let app = folder.path().join(macos::folder(&source));
    let programs = Path::new(env!("CARGO_BIN_EXE_paddock-sample")).parent().unwrap();
    stage::write(&macos::items(&source).unwrap(), programs, &app).unwrap();
    macos::seal(&app, &source).unwrap();
    assert_eq!(check::app(&app, &source, check::Purpose::Try).unwrap(), []);
    source.manifest.updates = true;
    asked_for_a_key(&check::app(&app, &source, check::Purpose::Release).unwrap(), &["paddock-sample"]);
}

/// The built programs. `paddock-setup` is the real one, so that the check sees the libraries it needs. It has no app's names and no key in it.
#[cfg(not(target_os = "macos"))]
fn built(folder: &Path) -> std::path::PathBuf {
    let programs = folder.join("built");
    std::fs::create_dir(&programs).unwrap();
    for (name, from) in [
        (SPEC.id, env!("CARGO_BIN_EXE_paddock-sample")),
        ("paddock-setup", env!("CARGO_BIN_EXE_paddock-setup")),
    ] {
        std::fs::copy(from, programs.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))).unwrap();
    }
    programs
}

#[cfg(windows)]
#[test]
fn the_built_program_goes_into_a_folder_without_a_fault() {
    use paddock_bundle::{stage, windows};
    let (mut source, folder) = (source(), paddock_testkit::tempdir());
    let programs = built(folder.path());
    let package = folder.path().join("package");
    stage::write(&windows::items(&source).unwrap(), &programs, &package).unwrap();
    assert_eq!(windows::start(&package, &source).unwrap(), []);
    source.manifest.updates = true;
    asked_for_a_key(
        &windows::start(&package, &source).unwrap(),
        &["paddock-sample.exe", "paddock-setup.exe"],
    );
}

/// One `bundle.toml` serves every system. `paddock-setup` installs updates where that needs an administrator, and the bundler brings it
/// itself: an app that names it is refused on every system.
#[test]
fn each_program_lies_where_its_system_needs_it() {
    use paddock_bundle::{Content, appimage, deb, macos, windows};
    let mut source = source();
    source.manifest.side_programs = vec!["sample-agent".into()];
    let packages = [
        ("macOS", macos::items(&source)),
        ("Windows", windows::items(&source)),
        (".deb", deb::items(&source)),
        ("AppImage", appimage::items(&source)),
    ]
    .map(|(package, items)| (package, items.unwrap()));
    for (program, wanted) in [
        (
            "paddock-sample",
            [
                Some("Contents/MacOS/paddock-sample"),
                Some("paddock-sample.exe"),
                Some("usr/lib/paddock-sample/paddock-sample"),
                Some("usr/lib/paddock-sample/paddock-sample"),
            ],
        ),
        (
            "sample-agent",
            [
                Some("Contents/MacOS/sample-agent"),
                Some("sample-agent.exe"),
                Some("usr/lib/paddock-sample/sample-agent"),
                Some("usr/lib/paddock-sample/sample-agent"),
            ],
        ),
        (
            "paddock-setup",
            [None, Some("paddock-setup.exe"), Some("usr/lib/paddock-sample/paddock-setup"), None],
        ),
    ] {
        for ((package, items), wanted) in packages.iter().zip(wanted) {
            let mut there = items
                .iter()
                .filter(|item| matches!(&item.content, Content::Program(name) if name == program));
            assert_eq!(there.next().map(|item| item.to.as_str()), wanted, "{program}, {package}");
            assert!(there.next().is_none(), "{program}, {package}: twice");
        }
    }
    // No other program is in any of them.
    let count = |items: &[paddock_bundle::Item]| items.iter().filter(|item| matches!(item.content, Content::Program(_))).count();
    assert_eq!(packages.map(|(_, items)| count(&items)), [2, 3, 3, 2]);
}

#[test]
fn bundle_toml_names_the_app_as_the_program_does() {
    let source = source();
    let manifest = &source.manifest;
    assert_eq!((manifest.name.as_str(), manifest.program.as_str()), (SPEC.name, SPEC.id));
    assert_eq!(manifest.links, SPEC.schemes);
    paddock_bundle::macos::items(&source).unwrap();
}

/// A program that GPUI is in needs other libraries than the small ones that the bundler's own tests pack.
#[cfg(target_os = "linux")]
#[test]
fn the_packages_for_linux_bring_or_name_every_library() {
    use paddock_bundle::check::Purpose;
    use paddock_bundle::{appimage, deb, stage};

    let (mut source, folder) = (source(), paddock_testkit::tempdir());
    let programs = &built(folder.path());
    let place = |name: &str| folder.path().join(name);

    stage::write(&deb::items(&source).unwrap(), programs, &place("deb")).unwrap();
    let package = deb::pack(&place("deb"), &source, folder.path()).unwrap();
    let mut found = deb::check(&package, &source, Purpose::Try, &place("unpacked")).unwrap();
    stage::write(&appimage::items(&source).unwrap(), programs, &place("appimage")).unwrap();
    appimage::prepare(&place("appimage"), &source).unwrap();
    found.extend(appimage::folder(&place("appimage"), &source).unwrap());
    let found: Vec<String> = found.iter().map(ToString::to_string).collect();
    assert!(found.is_empty(), "{}", found.join("\n"));

    source.manifest.updates = true;
    let package = std::fs::copy(&package, place(&deb::file_name(&source)))
        .map(|_| place(&deb::file_name(&source)))
        .unwrap();
    let found = deb::check(&package, &source, Purpose::Release, &place("again")).unwrap();
    asked_for_a_key(&found, &["paddock-sample", "paddock-setup"]);
}
