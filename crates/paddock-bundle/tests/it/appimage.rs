#![cfg(target_os = "linux")]

use crate::linux_app::App;
use crate::support::{Place, broken_in_every_way, without_self_test};
use paddock_bundle::appimage::{self, Tools};
use paddock_bundle::check::{Fault, Finding, Purpose};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const HOME: &str = "usr/lib/TryApp";

/// The AppImage project's files, from the folder that this variable names. Without it nothing here can be made.
fn given() -> Option<Tools> {
    let folder = std::env::var_os("PADDOCK_APPIMAGE_TOOLS")?;
    Some(Tools::open(Path::new(&folder)).unwrap())
}

/// The files, or the test ends as not measured.
macro_rules! tools {
    () => {
        match given() {
            Some(tools) => tools,
            None => paddock_testkit::not_measured!(
                "PADDOCK_APPIMAGE_TOOLS names no folder with appimagetool, the runtime and its sources; they come from our package store (roadmap 1928)"
            ),
        }
    };
}

fn packed(app: &App, folder: &Path, tools: &Tools) -> PathBuf {
    let output = app.new_folder();
    std::fs::create_dir(&output).unwrap();
    appimage::pack(folder, &app.source("1.2.0"), tools, &output).unwrap()
}

fn made(app: &App, tools: &Tools) -> PathBuf {
    let items = appimage::items(&app.source("1.2.0")).unwrap();
    packed(app, &app.staged(&items), tools)
}

fn faults(image: &Path, app: &App) -> Vec<Finding> {
    appimage::check(
        image,
        &app.source("1.2.0"),
        Purpose::Release,
        &app.new_folder(),
    )
    .unwrap()
}

fn has(found: &[Finding], fault: Fault, part: &str) -> bool {
    found
        .iter()
        .any(|f| f.fault == fault && f.to_string().contains(part))
}

#[test]
fn the_files_are_right_before_they_are_packed_and_one_that_was_broken_is_found() {
    let finished = || {
        let app = App::new();
        let folder = app.staged(&appimage::items(&app.source("1.2.0")).unwrap());
        let home = folder.join(HOME);
        let place: Place = Box::new(move |name| home.join(name));
        ((app, folder), place)
    };
    broken_in_every_way(finished, |(app, folder)| {
        appimage::folder(folder, &app.source("1.2.0")).unwrap()
    });
}

#[test]
fn an_appimage_that_we_make_has_no_fault_and_one_that_was_broken_is_found() {
    let tools = tools!();
    let finished = || {
        let app = App::new();
        let folder = app.staged(&appimage::items(&app.source("1.2.0")).unwrap());
        let home = folder.join(HOME);
        let place: Place = Box::new(move |name| home.join(name));
        ((app, folder), place)
    };
    broken_in_every_way(finished, |(app, folder)| {
        faults(&packed(app, folder, &tools), app)
    });
}

#[test]
fn an_appimage_is_one_file_that_anybody_can_start_with_its_sources_beside_it() {
    let tools = tools!();
    let app = App::new();
    let image = made(&app, &tools);
    assert_eq!(image.file_name().unwrap(), "Try App_1.2.0_amd64.AppImage");
    assert_eq!(
        image.metadata().unwrap().permissions().mode() & 0o111,
        0o111
    );
    let out = Command::new(&image)
        .arg("--self-test")
        .env("APPIMAGE_EXTRACT_AND_RUN", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("ok executable"),
        "{out:?}"
    );

    let again = appimage::pack(
        &app.new_folder(),
        &app.source("1.2.0"),
        &tools,
        image.parent().unwrap(),
    );
    assert!(again.unwrap_err().to_string().contains("is there already"));

    let source = image.with_file_name("fuse-3.15.0-source.tar.xz");
    std::fs::write(&source, "something else").unwrap();
    assert!(has(&faults(&image, &app), Fault::Changed, "fuse-3.15.0"));
    std::fs::remove_file(&source).unwrap();
    assert!(has(&faults(&image, &app), Fault::Missing, "fuse-3.15.0"));
}

#[test]
fn an_appimage_without_the_licences_of_its_runtime_is_not_finished() {
    let tools = tools!();
    let app = App::new();
    let mut items = appimage::items(&app.source("1.2.0")).unwrap();
    let licences = format!("{HOME}/appimage-runtime.txt");
    let before = items.len();
    items.retain(|item| item.to != licences);
    assert_eq!(items.len(), before - 1);
    let found = faults(&packed(&app, &app.staged(&items), &tools), &app);
    assert!(has(&found, Fault::Missing, &licences), "{found:?}");
}

#[test]
fn a_library_comes_along_when_bundle_toml_names_it_and_is_missed_when_it_does_not() {
    let tools = tools!();
    let named = App::new().with(
        "section =",
        "appimage_libraries = [\"libz.so.1\"]\nsection =",
    );
    let image = made(&named, &tools);
    assert_eq!(faults(&image, &named), []);
    let place = format!("{HOME}/lib/libz.so.1");
    assert!(has(&faults(&image, &App::new()), Fault::Extra, &place));
    let without = made(&App::new(), &tools);
    assert!(has(&faults(&without, &named), Fault::Missing, &place));

    let unknown = App::new().with(
        "section =",
        "appimage_libraries = [\"libnowhere.so.1\"]\nsection =",
    );
    let refused = appimage::items(&unknown.source("1.2.0")).unwrap_err();
    assert!(
        refused.to_string().contains("no libnowhere.so.1"),
        "{refused}"
    );
}

#[test]
fn a_program_that_does_not_make_its_self_test_is_named_and_the_appimage_is_not_started() {
    let tools = tools!();
    let app = App::new();
    without_self_test(&app.built("try"));
    let found = faults(&made(&app, &tools), &app);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        has(&found, Fault::Start, &format!("{HOME}/try: ")),
        "{found:?}"
    );
}
