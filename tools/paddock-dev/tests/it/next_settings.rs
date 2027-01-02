//! The line that a person types to switch the watcher on and off, through a shell in a project of its own.
// windows-twin: none: what is written is tested on each system in src/next/switch_tests.rs; this is the line in `sh` and the rights of the file
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use crate::roadmap_sample::{ok, tide_tables};
use paddock_dev::next::switch::{FILE, ON};
use paddock_testkit::TestCommand;
use paddock_testkit::exe::write_program;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Output;

/// Types `line` in the main checkout at `at`, as a person does, or as an agent.
fn typed(at: &Path, line: &str, agent: bool) -> Output {
    let mut sh = TestCommand::new("sh");
    crate::dev_bin::harden(&mut sh).args(["-c", line]).current_dir(at);
    for name in ["CLAUDECODE", "CLAUDE_PID"] {
        sh.env_remove(name);
    }
    if agent {
        sh.env("CLAUDECODE", "1");
    }
    // Nothing of this machine: the watcher's state and the runs are folders beside the project.
    let beside = at.parent().unwrap();
    sh.env("PADDOCK_PREPUSH_STATE", beside.join("state"))
        .env("DEVKIT_RUN_DIR", beside.join("run"))
        .env("PADDOCK_DEV_HOME", beside.join("home"))
        .env("DEV_UNDER_TEST", crate::dev_bin::PATH)
        .output()
        .unwrap()
}

#[test]
fn the_line_switches_it_on_and_off_and_a_stop_changes_nothing() {
    let (_dir, at) = tide_tables();
    ok(&at, &["roadmap", "init"]);
    write_program(at.join("dev"), "#!/bin/sh\nexec \"$DEV_UNDER_TEST\" \"$@\"\n").unwrap();
    std::fs::create_dir_all(at.join(".claude")).unwrap();
    let file = at.join(FILE);
    let holds = || std::fs::read_to_string(&file).unwrap();
    let page = || String::from_utf8(typed(&at, "./dev next", false).stdout).unwrap();
    let mine = "{\n  \"env\": {\n    \"TIDE\": \"high\"\n  }\n}\n";
    std::fs::write(&file, mine).unwrap();

    let done = typed(&at, ON, true);
    assert!(!done.status.success());
    assert_eq!(holds(), mine, "an agent changes nothing");

    let said = page();
    assert!(said.contains("not switched on") && said.contains(ON), "{said}");
    // What an older try left, readable for all.
    let new = at.join(".claude/new.json");
    std::fs::write(&new, "").unwrap();
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o644)).unwrap();
    let done = typed(&at, ON, false);
    assert!(done.status.success(), "{done:?}");
    assert!(String::from_utf8_lossy(&done.stderr).contains("New: three entries"), "{done:?}");
    let on = holds();
    assert!(on.contains("\"TIDE\": \"high\"") && on.contains("asyncRewake"), "{on}");
    let said = page();
    assert!(said.contains("WATCHER") && !said.contains("switched on"), "{said}");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "it may hold secrets");

    let off = ON.replace("next settings", "next settings --without");
    assert!(typed(&at, &off, false).status.success());
    assert_eq!(holds(), mine, "off again");

    std::fs::write(&file, "{ \"env\": ").unwrap();
    let done = typed(&at, ON, false);
    assert!(!done.status.success());
    assert!(String::from_utf8_lossy(&done.stderr).contains("damaged at line 1"), "{done:?}");
    assert_eq!(holds(), "{ \"env\": ", "a damaged file stays as it is");
}

/// Both can hold secrets, and only this repository says so: a rule of the person's own is not there on another computer.
#[test]
fn git_takes_neither_file() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for name in [FILE, ".claude/new.json"] {
        let mut git = TestCommand::new("git");
        let said = git.args(["check-ignore", "-v", name]).current_dir(&root).output().unwrap();
        assert!(said.stdout.starts_with(b".gitignore:"), "{name}: {said:?}");
    }
}

/// The apps have such rules of their own. A key in any other folder could be committed, and then only the search for secrets stood in its way.
#[test]
fn git_takes_no_key_and_no_password_file_in_any_folder() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let names = [".env", "crates/.env", "kit/.env.local", "docs/server.key", "scripts/server.pem"];
    let mut git = TestCommand::new("git");
    let said = git.args(["check-ignore", "-v"]).args(names).current_dir(&root).output().unwrap();
    let said = String::from_utf8_lossy(&said.stdout).into_owned();
    let by_the_root: Vec<&str> = said
        .lines()
        .filter(|line| line.starts_with(".gitignore:"))
        .filter_map(|line| Some(line.split_once('\t')?.1))
        .collect();
    assert_eq!(by_the_root, names, "{said}");
}
