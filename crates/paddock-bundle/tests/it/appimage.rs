#![cfg(target_os = "linux")]

use crate::linux_app::{App, is_there};
use crate::support::{Place, broken_in_every_way, without_self_test};
use paddock_bundle::appimage::{self, Tools};
use paddock_bundle::check::{Fault, Finding, Purpose};
use paddock_proc::command;
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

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

/// The files, ready to be packed.
fn ready(app: &App) -> PathBuf {
    let folder = app.staged(&appimage::items(&app.source("1.2.0")).unwrap());
    appimage::prepare(&folder, &app.source("1.2.0")).unwrap();
    folder
}

fn folder_faults(folder: &Path, app: &App) -> Vec<Finding> {
    appimage::folder(folder, &app.source("1.2.0")).unwrap()
}

#[test]
fn the_files_are_right_before_they_are_packed_and_one_that_was_broken_is_found() {
    let finished = || {
        let app = App::new();
        let folder = ready(&app);
        let home = folder.join(HOME);
        let place: Place = Box::new(move |name| home.join(name));
        ((app, folder), place)
    };
    broken_in_every_way(finished, |(app, folder)| folder_faults(folder, app));
}

#[test]
fn each_fault_in_the_files_is_named() {
    let app = App::new();
    let folder = ready(&app);
    std::fs::remove_file(folder.join(".DirIcon")).unwrap();
    let found = folder_faults(&folder, &app);
    assert!(has(&found, Fault::Missing, ".DirIcon"), "{found:?}");

    let folder = ready(&app);
    let licences = format!("{HOME}/appimage-runtime.txt");
    std::fs::remove_file(folder.join(&licences)).unwrap();
    let found = folder_faults(&folder, &app);
    assert!(has(&found, Fault::Missing, &licences), "{found:?}");

    let folder = ready(&app);
    std::fs::set_permissions(
        folder.join("AppRun"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let refused = appimage::folder(&folder, &app.source("1.2.0"));
    assert!(
        refused.is_err(),
        "the runtime could not start it: {refused:?}"
    );

    let newer = App::new().with("glibc = \"2.35\"", "glibc = \"2.17\"");
    let found = folder_faults(&ready(&newer), &newer);
    assert!(has(&found, Fault::Linked, "promises 2.17"), "{found:?}");
    let empty = App::new().put("icon.png", crate::support::drawing(0..8));
    let found = folder_faults(&ready(&empty), &empty);
    assert!(has(&found, Fault::Icon, "32x32"), "{found:?}");
}

/// Gives the program at `path` the need for a library that no system has.
fn without_a_library(path: &Path) {
    let (from, to) = (b"libgcc_s.so.1", b"libgone_.so.1");
    let mut program = std::fs::read(path).unwrap();
    let mut changed = 0;
    for at in 0..program.len() - from.len() {
        if program[at..].starts_with(from) {
            program[at..at + from.len()].copy_from_slice(to);
            changed += 1;
        }
    }
    assert!(changed > 0, "the program names no libgcc_s.so.1");
    std::fs::write(path, program).unwrap();
}

#[test]
fn a_library_that_a_system_lacks_is_named_by_the_check_and_at_the_start() {
    let app = App::new();
    without_a_library(&app.built("try"));
    let folder = ready(&app);
    let wanted = "Try App can't start. This system lacks:\nlibgone_.so.1\n\
                  Install it and start the app again. On Debian and Ubuntu: sudo apt install libgcc-s1";
    // Only stand-ins are in reach, so that no window opens. Each writes down its name and what it was given.
    let tools = ["zenity", "kdialog", "xmessage", "notify-send"];
    for first in 0..=tools.len() {
        let there = app.new_folder();
        std::fs::create_dir(&there).unwrap();
        for tool in &tools[first..] {
            let script = format!("#!/bin/sh\nprintf '%s\\n' {tool} \"$@\" >> \"$SHOWN\"\n");
            paddock_testkit::exe::write_program(there.join(tool), script).unwrap();
        }
        let shown = there.join("shown");
        let out = command(folder.join("AppRun"))
            .env("PATH", &there)
            .env("SHOWN", &shown)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            format!("{wanted}\n")
        );
        match tools.get(first) {
            Some(tool) => {
                let shown = std::fs::read_to_string(&shown).unwrap();
                assert!(shown.starts_with(&format!("{tool}\n")), "{shown}");
                assert!(shown.ends_with(&format!("\n{wanted}\n")), "{shown}");
                assert_eq!(
                    shown.matches("can't start").count(),
                    1,
                    "one window is enough: {shown}"
                );
            }
            None => assert!(!is_there(&shown)),
        }
    }
    let found = folder_faults(&folder, &app);
    assert!(
        has(
            &found,
            Fault::Linked,
            "it needs libgone_.so.1, which not every desktop has"
        ),
        "{found:?}"
    );
}

#[test]
fn a_file_that_is_no_appimage_of_ours_is_not_started() {
    // It is a try version by its name as well, and not packed as one.
    let app = App::new().with("\"Try App\"", "\"Try App Preview\"");
    let image = app.root().join("Try App.AppImage");
    let started = app.root().join("started");
    let script = format!("#!/bin/sh\ntouch '{}'\n", started.display());
    paddock_testkit::exe::write_program(&image, script).unwrap();
    let source = image.with_file_name("fuse-3.15.0-source.tar.xz");
    std::fs::write(&source, "something else").unwrap();

    let found = faults(&image, &app);
    assert_eq!(found.len(), 5, "{found:?}");
    assert!(has(
        &found,
        Fault::Changed,
        "it has to be called Try App Preview_1.2.0_amd64.AppImage"
    ));
    assert!(has(
        &found,
        Fault::Missing,
        "type2-runtime-20251108-source.tar.gz"
    ));
    assert!(has(
        &found,
        Fault::Changed,
        "fuse-3.15.0-source.tar.xz: it is another file"
    ));
    assert!(has(
        &found,
        Fault::Changed,
        "it doesn't begin with the runtime that we use"
    ));
    assert!(has(&found, Fault::Preview, ""), "{found:?}");
    assert!(!is_there(&started), "it was started");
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
    let own = app.new_folder();
    std::fs::create_dir(&own).unwrap();
    let out = command(&image)
        .arg("--self-test")
        .env("APPIMAGE_EXTRACT_AND_RUN", "1")
        .env("TMPDIR", &own)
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

/// Its unpacked files are right and start, so only a start of the finished file shows it.
#[test]
fn a_program_that_fails_only_inside_the_appimage_is_found() {
    let tools = tools!();
    let app = App::new().with("program = \"try\"", "program = \"try-loose\"");
    std::fs::copy(app.built("try"), app.built("try-loose")).unwrap();
    let image = made(&app, &tools);
    let found = faults(&image, &app);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        has(&found, Fault::Start, "it only works outside an AppImage"),
        "{found:?}"
    );
    assert!(has(&found, Fault::Start, "Try App_1.2.0_amd64.AppImage"));
}

/// By itself the runtime unpacks every start of the same file into one folder that everybody can write to, and leaves it there.
#[test]
fn several_are_made_and_looked_at_at_the_same_time() {
    let tools = tools!();
    // Each holds a text of its own, so no other test makes the same file, and a folder in the shared place would have a new name.
    let own = |app: App| {
        let text = app.root().display().to_string();
        app.put("NOTICES.md", text)
    };
    let apps: Vec<App> = (0..8).map(|_| own(App::new())).collect();
    let before = in_the_shared_place();
    let together = std::sync::Barrier::new(apps.len());
    std::thread::scope(|threads| {
        for app in &apps {
            threads.spawn(|| {
                together.wait();
                let image = made(app, &tools);
                let into = app.new_folder();
                let found =
                    appimage::check(&image, &app.source("1.2.0"), Purpose::Release, &into).unwrap();
                assert_eq!(found, []);
                assert_eq!(names(&into), ["squashfs-root"]);
                let left = names(&app.root());
                assert!(
                    !left.iter().any(|name| name.starts_with(".tmp")),
                    "{left:?}"
                );
                let beside = std::fs::read_dir(image.parent().unwrap()).unwrap();
                assert_eq!(beside.count(), 3, "the AppImage and its two sources");
            });
        }
    });
    let after = in_the_shared_place();
    let left: Vec<_> = after.difference(&before).collect();
    assert!(
        left.is_empty(),
        "everybody could have written there: {left:?}"
    );
}

fn names(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).unwrap();
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// What AppImages have unpacked where every program puts its temporary files.
fn in_the_shared_place() -> BTreeSet<String> {
    let names = std::fs::read_dir(std::env::temp_dir()).unwrap();
    names
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("appimage_extracted_"))
        .collect()
}
