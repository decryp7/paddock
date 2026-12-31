//! `bundle.toml` and the program say the same: macOS starts the one that `bundle.toml` names, and hands it the links named there. And the
//! really built program goes into a package that has no fault.

use paddock_bundle::{Purpose, Source};
use paddock_sample::SPEC;
use std::path::Path;

fn source() -> Source {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("bundle.toml");
    Source::open(&file, SPEC.version.parse().unwrap(), Purpose::Try).unwrap()
}

/// The really built programs have neither a key nor, in `paddock-setup`, the names of the app. As a release each of these `places` is a fault,
/// and nothing else is.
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
    use paddock_bundle::{Signer, check, macos, stage};
    let (mut source, folder) = (source(), paddock_testkit::tempdir());
    let app = folder.path().join(macos::folder(&source));
    let programs = Path::new(env!("CARGO_BIN_EXE_paddock-sample")).parent().unwrap();
    stage::write(&macos::items(&source).unwrap(), programs, &app).unwrap();
    macos::seal(&app, &source, &Signer::Nobody).unwrap();
    assert_eq!(check::app(&app, &source, &Signer::Nobody).unwrap(), []);
    source.purpose = Purpose::Release;
    // A release needs a seal that is only made in its own job, so here only the programs are asked.
    let program = app.join("Contents/MacOS/paddock-sample");
    let mut found = Vec::new();
    check::start_all(&mut found, &source, &[(&program, "paddock-sample".into())]).unwrap();
    asked_for_a_key(&found, &["paddock-sample"]);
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
    use paddock_bundle::check::Fault;
    use paddock_bundle::{stage, windows};
    // Three findings are true of programs that are built for a test. The sample has a console in a debug build. And `paddock-setup` is a
    // program of the sample's own crate here, so both its version text and its numbers are the sample's.
    let of_a_test_build = [
        (Fault::Console, "paddock-sample.exe"),
        (Fault::Version, "paddock-setup.exe"),
        (Fault::Version, "paddock-setup.exe"),
    ];
    let (mut source, folder) = (source(), paddock_testkit::tempdir());
    let programs = built(folder.path());
    let package = folder.path().join("package");
    stage::write(&windows::items(&source).unwrap(), &programs, &package).unwrap();
    let found = windows::start(&package, &source).unwrap();
    let kinds: Vec<_> = found.iter().map(|f| (f.fault, f.place.as_str())).collect();
    assert_eq!(kinds, of_a_test_build, "{found:?}");
    source.purpose = Purpose::Release;
    let mut found = windows::start(&package, &source).unwrap();
    found.retain(|f| !of_a_test_build.contains(&(f.fault, f.place.as_str())));
    asked_for_a_key(&found, &["paddock-sample.exe", "paddock-setup.exe"]);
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
    use paddock_bundle::{appimage, deb, stage};

    let (mut source, folder) = (source(), paddock_testkit::tempdir());
    let programs = &built(folder.path());
    let place = |name: &str| folder.path().join(name);

    stage::write(&deb::items(&source).unwrap(), programs, &place("deb")).unwrap();
    let package = deb::pack(&place("deb"), &source, folder.path()).unwrap();
    let mut found = deb::check(&package, &source, &place("unpacked")).unwrap();
    stage::write(&appimage::items(&source).unwrap(), programs, &place("appimage")).unwrap();
    appimage::prepare(&place("appimage"), &source).unwrap();
    found.extend(appimage::folder(&place("appimage"), &source).unwrap());
    let found: Vec<String> = found.iter().map(ToString::to_string).collect();
    assert!(found.is_empty(), "{}", found.join("\n"));

    source.purpose = Purpose::Release;
    let package = std::fs::copy(&package, place(&deb::file_name(&source)))
        .map(|_| place(&deb::file_name(&source)))
        .unwrap();
    let found = deb::check(&package, &source, &place("again")).unwrap();
    asked_for_a_key(&found, &["paddock-sample", "paddock-setup"]);
}

/// The really built program, packed as it would be given to others and started from inside its AppImage.
#[cfg(target_os = "linux")]
#[test]
fn the_built_program_answers_from_inside_its_appimage() {
    use paddock_bundle::{appimage, stage};

    let Some(tools) = std::env::var_os("PADDOCK_APPIMAGE_TOOLS") else {
        paddock_testkit::not_measured!(
            "PADDOCK_APPIMAGE_TOOLS names no folder with appimagetool, the runtime and its sources; they come from our package store (roadmap 1928)"
        );
    };
    let tools = appimage::Tools::open(Path::new(&tools)).unwrap();
    let (source, folder) = (source(), paddock_testkit::tempdir());
    let place = |name: &str| folder.path().join(name);
    stage::write(&appimage::items(&source).unwrap(), &built(folder.path()), &place("files")).unwrap();
    std::fs::create_dir(place("given")).unwrap();
    let image = appimage::pack(&place("files"), &source, &tools, &place("given")).unwrap();

    let found = appimage::check(&image, &source, &place("unpacked")).unwrap();
    let found: Vec<String> = found.iter().map(ToString::to_string).collect();
    assert!(found.is_empty(), "{}", found.join("\n"));

    std::fs::create_dir(place("own")).unwrap();
    let out = paddock_proc::command(&image)
        .arg(paddock_proc::self_test::FLAG)
        .env("APPIMAGE_EXTRACT_AND_RUN", "1")
        .env("TMPDIR", place("own"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(said.contains("ok executable"), "{out:?}");
    println!("{} ({} bytes) answered:\n{said}", image.display(), image.metadata().unwrap().len());

    // Whoever gets the AppImage finds the licences of its runtime in it, and beside it the sources that they name.
    let licences = place("unpacked/squashfs-root/usr/lib/paddock-sample/appimage-runtime.txt");
    let licences = std::fs::read_to_string(licences).unwrap();
    assert!(licences.contains("- libfuse 3.15.0 (LGPL-2.1)"), "{licences}");
    assert!(licences.contains("GNU LESSER GENERAL PUBLIC LICENSE\n"), "{licences}");
    let mut beside: Vec<String> = std::fs::read_dir(place("given"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.ends_with(".AppImage"))
        .collect();
    beside.sort();
    assert_eq!(beside, ["fuse-3.15.0-source.tar.xz", "type2-runtime-20251108-source.tar.gz"]);
    assert!(beside.iter().all(|name| licences.contains(name.as_str())), "{licences}");
}
