//! `bundle.toml` and the program say the same: macOS starts the one that `bundle.toml` names, and hands it the links named there. And the
//! really built program goes into a package that has no fault.

use paddock_bundle::Source;
use paddock_sample::SPEC;
use std::path::Path;

fn source() -> Source {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("bundle.toml");
    Source::open(&file, SPEC.version.parse().unwrap()).unwrap()
}

/// A program that didn't know `--self-test` would open its window on the screen of whoever runs the tests. The check looks for the word in
/// the program first.
#[cfg(target_os = "macos")]
#[test]
fn the_built_program_goes_into_an_app_without_a_fault() {
    use paddock_bundle::{check, macos, stage};
    let (source, folder) = (source(), paddock_testkit::tempdir());
    let app = folder.path().join(macos::folder(&source));
    let programs = Path::new(env!("CARGO_BIN_EXE_paddock-sample")).parent().unwrap();
    stage::write(&macos::items(&source).unwrap(), programs, &app).unwrap();
    macos::seal(&app, &source).unwrap();
    assert_eq!(check::app(&app, &source, check::Purpose::Release).unwrap(), []);
}

/// `paddock-setup` is built for one app and has tests of its own. The sample stands in its place.
#[cfg(windows)]
#[test]
fn the_built_program_goes_into_a_folder_without_a_fault() {
    use paddock_bundle::{stage, windows};
    let (source, folder) = (source(), paddock_testkit::tempdir());
    let programs = folder.path().join("built");
    std::fs::create_dir(&programs).unwrap();
    for name in [SPEC.id, windows::SETUP] {
        std::fs::copy(env!("CARGO_BIN_EXE_paddock-sample"), programs.join(windows::program(name))).unwrap();
    }
    let package = folder.path().join("package");
    stage::write(&windows::items(&source).unwrap(), &programs, &package).unwrap();
    assert_eq!(windows::start(&package, &source).unwrap(), []);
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

    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("bundle.toml");
    let source = Source::open(&file, SPEC.version.parse().unwrap()).unwrap();
    let programs = Path::new(env!("CARGO_BIN_EXE_paddock-sample")).parent().unwrap();
    let folder = paddock_testkit::tempdir();
    let place = |name: &str| folder.path().join(name);

    stage::write(&deb::items(&source).unwrap(), programs, &place("deb")).unwrap();
    let package = deb::pack(&place("deb"), &source, folder.path()).unwrap();
    let mut found = deb::check(&package, &source, Purpose::Release, &place("unpacked")).unwrap();
    stage::write(&appimage::items(&source).unwrap(), programs, &place("appimage")).unwrap();
    appimage::prepare(&place("appimage"), &source).unwrap();
    found.extend(appimage::folder(&place("appimage"), &source).unwrap());
    let found: Vec<String> = found.iter().map(ToString::to_string).collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}
