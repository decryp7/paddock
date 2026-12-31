//! What `make` leaves in the output folder: only a package that was looked at and is right.

#[cfg(target_os = "linux")]
use crate::linux_app::App;
use crate::support::Try;
#[cfg(target_os = "macos")]
use crate::support::{drawing, icns};
use crate::{exe, windows};
use paddock_bundle::Source;
use paddock_bundle::packages::{Kind, Outcome, make};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;

/// What `make` says, and the names in the output folder.
fn made(kind: Kind, source: &Source, programs: &Path) -> (Outcome, Vec<String>) {
    with(kind, source, programs, &|name| std::env::var_os(name))
}

fn with(
    kind: Kind,
    source: &Source,
    programs: &Path,
    variable: &dyn Fn(&str) -> Option<OsString>,
) -> (Outcome, Vec<String>) {
    let out = programs.with_file_name("given-out");
    std::fs::create_dir(&out).unwrap();
    let outcome = make(kind, source, programs, &out, variable);
    if let Outcome::Made(package, found) = &outcome {
        package.metadata().unwrap();
        let given_out = package.parent() == Some(&*out);
        assert_eq!(given_out, found.is_empty(), "{outcome:?}");
    }
    let names = std::fs::read_dir(&out).unwrap();
    let names: BTreeSet<_> = names
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    (outcome, names.into_iter().collect())
}

#[cfg(unix)]
fn faulty(outcome: &Outcome) -> bool {
    matches!(outcome, Outcome::Made(_, found) if !found.is_empty())
}

#[cfg(target_os = "macos")]
#[test]
fn an_app_gets_its_name_only_when_nothing_is_wrong_with_it() {
    // Whoever runs this has no identity to seal a release with, so it is one to try.
    let app = Try::new();
    let source = app.to_try();
    let (outcome, names) = made(Kind::App, &source, &app.programs());
    assert!(!faulty(&outcome), "{outcome:?}");
    let image = format!("Try App.dev_{}_aarch64.dmg", source.version);
    let given_out = ["Try App.dev.app", "Try App.dev.app.tar.gz", &image, "app"];
    assert_eq!(names, given_out);
    // Nothing of the image is open any more.
    let mounted = app.programs().with_file_name("given-out/app/mounted");
    assert_eq!(mounted.read_dir().unwrap().count(), 0);

    for icon in [b"no picture".to_vec(), icns(&drawing(0..8))] {
        let app = Try::new();
        app.put("icon.icns", icon);
        let (outcome, names) = made(Kind::App, &app.to_try(), &app.programs());
        assert!(faulty(&outcome), "{outcome:?}");
        assert_eq!(names, ["app"]);
    }
}

/// The app's files are written, and its seal can't be made.
#[test]
fn an_app_that_ends_halfway_has_no_name_in_the_output_folder() {
    let app = Try::new();
    std::fs::write(app.built("try-agent"), "no program").unwrap();
    let (outcome, names) = made(Kind::App, &app.to_try(), &app.programs());
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
    assert_eq!(names, ["app"]);
    let half = app
        .programs()
        .with_file_name("given-out/app/Try App.dev.app");
    assert!(
        half.metadata().unwrap().is_dir(),
        "it ended before the first file"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_deb_and_an_appimage_get_their_names_only_when_nothing_is_wrong_with_them() {
    let programs = |app: &App| app.root().join("programs");
    let empty = || App::new().put("icon.png", crate::support::drawing(0..8));
    let app = App::new();
    let (outcome, names) = made(Kind::Deb, &app.source("1.2.0"), &programs(&app));
    assert!(
        matches!(outcome, Outcome::Made(..)) && !faulty(&outcome),
        "{outcome:?}"
    );
    assert!(names.len() == 2 && names[0].ends_with(".deb"), "{names:?}");
    let app = empty();
    let (outcome, names) = made(Kind::Deb, &app.source("1.2.0"), &programs(&app));
    assert!(faulty(&outcome), "{outcome:?}");
    assert_eq!(names, ["deb"]);

    let app = App::new();
    let (outcome, names) = made(Kind::AppImage, &app.source("1.2.0"), &programs(&app));
    if matches!(outcome, Outcome::NoTool { .. }) {
        paddock_testkit::not_measured!(
            "PADDOCK_APPIMAGE_TOOLS names no folder with the tools that make an AppImage"
        );
    }
    assert!(
        matches!(outcome, Outcome::Made(..)) && !faulty(&outcome),
        "{outcome:?}"
    );
    let sources = names.iter().filter(|name| name.contains("-source.tar."));
    assert!(names.len() == 4 && sources.count() == 2, "{names:?}");
    let app = empty();
    let (outcome, names) = made(Kind::AppImage, &app.source("1.2.0"), &programs(&app));
    assert!(faulty(&outcome), "{outcome:?}");
    assert_eq!(names, ["appimage"]);
}

/// Whoever finds the AppImage finds its sources beside it, also when giving them out was stopped.
#[cfg(target_os = "linux")]
#[test]
fn an_appimage_gets_its_name_after_its_sources() {
    let app = App::new();
    let (programs, out) = (app.root().join("programs"), app.root().join("taken"));
    // Nothing can take the place of a folder with something in it.
    std::fs::create_dir_all(out.join("fuse-3.15.0-source.tar.xz/mine")).unwrap();
    let variable = |name: &str| std::env::var_os(name);
    let outcome = make(
        Kind::AppImage,
        &app.source("1.2.0"),
        &programs,
        &out,
        &variable,
    );
    if matches!(outcome, Outcome::NoTool { .. }) {
        paddock_testkit::not_measured!(
            "PADDOCK_APPIMAGE_TOOLS names no folder with the tools that make an AppImage"
        );
    }
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
    let names = std::fs::read_dir(&out).unwrap();
    let names: Vec<_> = names.map(|entry| entry.unwrap().file_name()).collect();
    let is_image = |name: &OsString| name.to_string_lossy().ends_with(".AppImage");
    assert!(names.len() == 3 && !names.iter().any(is_image), "{names:?}");
}

/// Another version of NSIS would put its own start program into the installer, and that one runs as an administrator.
#[test]
fn a_makensis_that_is_not_ours_is_refused_and_not_started() {
    let (app, _) = windows::staged(|app| {
        let setup = exe::program(&[], &[], &windows::SAYS);
        std::fs::write(app.built("paddock-setup"), setup).unwrap();
    });
    let programs = app.programs();
    let (other, trace) = (
        programs.with_file_name("makensis.exe"),
        programs.with_file_name("started"),
    );
    let script = format!("#!/bin/sh\necho > '{}'\n", trace.display());
    paddock_testkit::exe::write_program(&other, script).unwrap();
    let variable =
        |name: &str| (name == "PADDOCK_MAKENSIS").then(|| other.clone().into_os_string());
    let (outcome, names) = with(Kind::Installer, &app.source(), &programs, &variable);
    let Outcome::Failed(why) = &outcome else {
        panic!("{outcome:?}");
    };
    assert!(
        why.to_string()
            .contains("is not the makensis.exe that we use"),
        "{why}"
    );
    assert!(!trace.try_exists().unwrap(), "it was started");
    assert_eq!(names, ["installer"]);
}
