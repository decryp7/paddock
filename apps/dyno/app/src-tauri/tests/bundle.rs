#![allow(clippy::unwrap_used)]
//! `bundle.toml` and what the programs know of each other: names, places and the helper's service.

use dyno_core::names::{AGENT, BENCHMARKS, COMMAND, HELPER, ID, LOGIN, NAME, SHORT, WINDOW};
use paddock_bundle::stage::{Content, Item};
use paddock_bundle::{appimage, deb, macos, windows, Purpose, Source};
use std::collections::BTreeSet;
use std::path::Path;

fn source() -> Source {
    Source::open(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/bundle.toml")),
        env!("CARGO_PKG_VERSION").parse().unwrap(),
        Purpose::Release,
    )
    .unwrap()
}

#[test]
fn the_packages_carry_the_names_that_the_programs_know() {
    let made = source().manifest;
    assert_eq!((made.name.as_str(), made.id.as_str(), made.program.as_str()), (NAME, ID, WINDOW));
    let side: BTreeSet<&str> = made.side_programs.iter().map(String::as_str).collect();
    assert_eq!(side, [AGENT, COMMAND, HELPER.program].into_iter().chain(BENCHMARKS).collect());
    let helper = made.windows.unwrap().helper.unwrap();
    assert_eq!((helper.program.as_str(), helper.service.as_str()), (HELPER.program, HELPER.service));
    let linux = made.linux.unwrap();
    assert_eq!((linux.package.as_str(), linux.commands), (SHORT, vec![COMMAND.to_string()]));
    let unit = format!("usr/lib/systemd/system/{}.service", HELPER.program);
    assert!(linux.system_files.iter().any(|f| f.to == unit), "{:?}", linux.system_files);
}

/// The app looks for its agent, and the agent for the benchmarks and the helper, in the folder that it was started from.
#[test]
fn in_every_package_the_programs_lie_in_one_folder() {
    let source = source();
    let folder = |items: &[Item]| {
        let placed: Vec<_> = items
            .iter()
            .filter(|i| matches!(i.content, Content::Program(_)))
            .map(|i| Path::new(&i.to))
            .collect();
        for program in source.manifest.programs() {
            let there = |p: &&Path| p.file_stem().is_some_and(|name| name == program);
            assert!(placed.iter().any(there), "{program}: {placed:?}");
        }
        let folders: BTreeSet<_> = placed.iter().map(|p| p.parent().unwrap().to_path_buf()).collect();
        assert_eq!(folders.len(), 1, "{folders:?}");
        folders.into_iter().next().unwrap()
    };
    folder(&windows::items(&source).unwrap());
    folder(&appimage::items(&source).unwrap());
    let on_linux = Path::new("/").join(folder(&deb::items(&source).unwrap()));
    assert_eq!(on_linux.join(HELPER.program), HELPER.linux_program(), "its service starts it there");

    let mac = macos::items(&source).unwrap();
    assert!(folder(&mac).ends_with("Contents/MacOS"));
    // The system starts the agent by this file's name.
    let agent = format!("Contents/Library/LaunchAgents/{}.plist", LOGIN.service);
    assert!(mac.iter().any(|item| item.to.ends_with(&agent)));
}
