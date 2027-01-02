//! Every command that a step of CI gives the launcher, as it stands in the workflows and shared actions: one that compiles or runs tests
//! asks for room (`paddock_run::room`). A command that nobody here knows is a finding, never a pass.
#![allow(clippy::unwrap_used)]

use crate::launched_commands::{Launched, launched_in, of_the_tool};
use crate::workflow_steps::{actions, parse, workflows};
use paddock_run::room::waits_for_room;

/// Commands that compile nothing and run no test.
const LIGHT: [&[&str]; 7] = [
    &["cargo", "debrief-plugin", "new"],
    &["cargo", "deny"],
    &["cargo", "fmt"],
    &["cargo", "metadata"],
    &["cargo", "tree"],
    &["dpkg-deb"],
    &["npm", "ci"],
];

/// Commands of this tool that ask for room themselves, before they start a compiler. Each of them is started below.
const ASKS_ITSELF: [&[&str]; 1] = [&["check", "dropped-errors"]];

fn begins(words: &[String], with: &[&str]) -> bool {
    words.len() >= with.len() && words.iter().zip(with).all(|(a, b)| a == b)
}

/// How a command that may compile comes to its room.
#[derive(Debug, PartialEq, Eq)]
enum Room {
    /// Its step asks.
    Step,
    /// The command asks.
    Itself,
    /// It needs none.
    Light,
}

fn room_of(launched: &Launched) -> Result<Room, String> {
    let line = || format!("--kind {} -- {}", launched.kind.as_deref().unwrap_or("?"), launched.words.join(" "));
    let kind = launched.kind.as_deref().unwrap_or("other");
    let kind = paddock_dev::ci_run::work(kind).map_err(|why| format!("`{}`: its kind cannot be read: {why}", line()))?;
    if waits_for_room(Some(kind), &launched.words) {
        return Ok(Room::Step);
    }
    if of_the_tool(&launched.words).is_some_and(|own| ASKS_ITSELF.iter().any(|a| begins(own, a))) {
        return Ok(Room::Itself);
    }
    if LIGHT.iter().any(|l| begins(&launched.words, l)) {
        return Ok(Room::Light);
    }
    Err(format!(
        "`{}` starts without asking for room. Next: when it compiles or runs tests, give it `--kind compile` or `--kind test`, or teach \
         `paddock_run::room` its words; when it does neither, add it to LIGHT",
        line()
    ))
}

/// Every command of every workflow and shared action, with where it stands, and what cannot be read.
fn all() -> (Vec<(String, Launched)>, Vec<String>) {
    let mut scripts = Vec::new();
    for (file, text) in workflows() {
        for (name, job) in parse(&text)["jobs"].as_hash().unwrap() {
            for step in job["steps"].as_vec().into_iter().flatten() {
                scripts.push((format!("{file} {}", name.as_str().unwrap()), step["run"].as_str().map(String::from)));
            }
        }
    }
    for (name, action) in actions() {
        for step in action["runs"]["steps"].as_vec().into_iter().flatten() {
            scripts.push((format!("the action {name}"), step["run"].as_str().map(String::from)));
        }
    }
    let (mut out, mut unread) = (Vec::new(), Vec::new());
    for (place, run) in scripts {
        let Some(run) = run.filter(|run| run.contains("ci step")) else {
            continue;
        };
        let (launched, not) = launched_in(&run);
        out.extend(launched.into_iter().map(|l| (place.clone(), l)));
        unread.extend(not.into_iter().map(|why| format!("{place}: not measured: {why}")));
    }
    (out, unread)
}

#[test]
fn each_command_of_ci_that_compiles_asks_for_room_as_it_stands_there() {
    let (launched, mut wrong) = all();
    let (mut step, mut itself, mut light) = (0, 0, 0);
    for (place, launched) in &launched {
        match room_of(launched) {
            Ok(Room::Step) => step += 1,
            Ok(Room::Itself) => itself += 1,
            Ok(Room::Light) => light += 1,
            Err(why) => wrong.push(format!("{place}: {why}")),
        }
    }
    println!(
        "looked at {} commands: {step} whose step asks, {itself} that ask themselves, {light} that compile nothing",
        launched.len()
    );
    assert!(wrong.is_empty(), "{} places:\n{}", wrong.len(), wrong.join("\n"));
    assert!(step > 30 && itself == 6 && light > 5, "the scan found too few: it is broken");
}

#[test]
fn a_command_that_nobody_knows_is_a_finding() {
    for (kind, words, room) in [
        ("check", "cargo clippy", Some(Room::Step)),
        ("setup", "cargo install x --locked", Some(Room::Step)),
        ("compile", "bash x.sh", Some(Room::Step)),
        ("check", "bash ../dev check dropped-errors --kit", Some(Room::Itself)),
        ("check", "cargo fmt --check", Some(Room::Light)),
        ("check", "bash ../dev check lists", None),
        ("check", "bash build-all.sh", None),
        ("$kind", "cargo clippy", None),
    ] {
        let launched = Launched {
            kind: Some(kind.into()),
            words: words.split(' ').map(String::from).collect(),
        };
        assert_eq!(room_of(&launched).ok(), room, "{kind}: {words}");
    }
}

/// The commands that ask themselves, each started with the words it has in CI. `cargo` is a stand-in that writes down how it was started.
#[cfg(unix)]
#[test]
fn a_command_that_asks_itself_waits_before_it_starts_cargo() {
    let (launched, _) = all();
    let itself: Vec<&[String]> = launched
        .iter()
        .filter(|(_, l)| room_of(l) == Ok(Room::Itself))
        .map(|(_, l)| of_the_tool(&l.words).unwrap())
        .collect();
    assert_eq!(itself.len(), 6, "{itself:?}");
    for words in itself {
        let dir = tempfile::tempdir().unwrap();
        let (repo, bin, started) = (dir.path().join("repo"), dir.path().join("bin"), dir.path().join("started"));
        for folder in ["crates", "kit", "tools/paddock-dev"] {
            std::fs::create_dir_all(repo.join(folder)).unwrap();
        }
        std::fs::create_dir_all(&bin).unwrap();
        let cargo = bin.join("cargo");
        let text = format!("#!/bin/sh\necho \"$DEVKIT_RUN_ROOM $*\" >> '{}'\nexit 1\n", started.display());
        paddock_testkit::exe::write_program(&cargo, text).unwrap();
        let mut c = crate::dev_bin::command();
        // CI names the build folder itself for Windows; here it is this test's own.
        let words = words.split(|w| w == "--target-dir").next().unwrap();
        c.args(words)
            .arg("--root")
            .arg(&repo)
            .arg("--target-dir")
            .arg(dir.path().join("target"))
            .current_dir(&repo);
        let mut path = vec![bin.clone()];
        path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        c.env("PATH", std::env::join_paths(path).unwrap())
            .env("DEVKIT_RUN_DIR", dir.path().join("run"))
            // By this limit every machine is full.
            .env("DEVKIT_RUN_WAIT_IDLE", "101")
            .env("DEVKIT_RUN_WAIT_MAX", "1")
            .env("GITHUB_EVENT_NAME", "workflow_dispatch")
            .env("GITHUB_REF", "refs/heads/ci/x")
            .env_remove("DEVKIT_RUN_ROOM")
            .env_remove("PADDOCK_DISPATCH_ID");
        let out = c.output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(said.contains("no room after 1 s"), "{words:?}: {said}");
        let started = std::fs::read_to_string(&started).unwrap();
        let clippy = if words.iter().any(|w| w == "--windows") {
            "xwin clippy"
        } else {
            "clippy"
        };
        assert!(started.starts_with(&format!("1 {clippy} --jobs=1 ")), "{words:?}: {started}");
        // A landing goes first.
        c.env("PADDOCK_DISPATCH_ID", "0123456789abcdef.full.landing");
        let out = c.output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!said.contains("no room after 1 s"), "{words:?}: {said}");
    }
}
