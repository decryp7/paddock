//! A moment, a small roadmap and a folder in a repository with a server, all made for one test.

use devkit_roadmap::{Entry, Fields, Kind, Now, Roadmap, State, Store};
use paddock_env::clock::ManualClock;
use paddock_testkit::TestCommand;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 2026-03-02 09:00 in a zone 8 hours ahead of UTC.
pub const MONDAY: u64 = 1_772_413_200;

pub fn at(secs: u64) -> Now {
    let zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(8));
    Now::in_zone(&ManualClock::at_unix(secs), zone).unwrap()
}

pub fn now() -> Now {
    at(MONDAY)
}

pub fn entry(id: u32, state: State) -> Entry {
    Entry::new(id, format!("entry {id}"), state, now().today)
}

pub fn with_branch(id: u32, state: State) -> Entry {
    let mut e = entry(id, state);
    e.branch = vec![format!("work/{id}")];
    e.moved = Some(now().at);
    e.started = Some(now().at);
    e
}

pub fn decision(id: u32) -> Entry {
    let mut e = entry(id, State::Next);
    e.kind = Kind::Decision;
    e.source = Some("said on Monday".into());
    e
}

pub fn map(entries: Vec<Entry>) -> Roadmap {
    Roadmap::new(entries, Vec::new())
}

pub fn titled(title: &str) -> Fields {
    Fields {
        title: Some(title.into()),
        ..Fields::default()
    }
}

/// Runs git in `dir` for the test itself and returns what it printed.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = TestCommand::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "git {args:?}: {text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    text
}

/// A folder with a repository in it, its server, and a second copy that someone else works in.
pub struct Place {
    pub root: tempfile::TempDir,
}

impl Place {
    /// A copy of the template: `server.git`, `here` and `there`, both on the server's one commit.
    pub fn new() -> Place {
        let made = paddock_testkit::git_fixture::template(
            "roadmap-place",
            include_str!("common.rs"),
            |r, _| {
                git(r, &["init", "-q", "--bare", "-b", "main", "server.git"]);
                for name in ["here", "there"] {
                    git(r, &["init", "-q", "-b", "main", name]);
                    let dir = r.join(name);
                    paddock_testkit::git_fixture::lf_only(&dir);
                    // A path relative to the copy, so the template works wherever a test copies it.
                    git(&dir, &["remote", "add", "origin", "../server.git"]);
                    git(&dir, &["config", "user.name", "Test Writer"]);
                    git(&dir, &["config", "user.email", "writer@example.invalid"]);
                }
                let here = r.join("here");
                std::fs::write(here.join("README.md"), "a project\n").unwrap();
                git(&here, &["add", "README.md"]);
                git(&here, &["commit", "-q", "-m", "first"]);
                git(&here, &["push", "-q", "-u", "origin", "main"]);
                let there = r.join("there");
                git(&there, &["fetch", "-q", "origin"]);
                git(
                    &there,
                    &["checkout", "-q", "-B", "main", "--track", "origin/main"],
                );
            },
        );
        let root = paddock_testkit::tempdir();
        paddock_testkit::git_fixture::copy_tree(&made, root.path());
        // `quiet_git` reads it as the home's settings: no maintenance that outlives a commit.
        std::fs::write(
            root.path().join(".gitconfig"),
            paddock_testkit::process::GITCONFIG,
        )
        .unwrap();
        Place { root }
    }

    pub fn here(&self) -> PathBuf {
        self.root.path().join("here")
    }

    pub fn there(&self) -> PathBuf {
        self.root.path().join("there")
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.here().join(name)
    }

    pub fn text(&self, name: &str) -> String {
        std::fs::read_to_string(self.file(name)).unwrap()
    }

    /// The store of `here`.
    pub fn store(&self) -> Store {
        self.store_in(&self.here())
    }

    /// The store of any folder, with a git that reads no settings of the machine.
    pub fn store_in(&self, folder: &Path) -> Store {
        let home = self.root.path().to_path_buf();
        Store::open(folder, move || quiet_git(&home)).unwrap()
    }

    /// `here` with a roadmap that is on the server.
    pub fn with_roadmap() -> (Place, Store) {
        let place = Place::new();
        let store = place.store();
        store.init().unwrap();
        assert_eq!(store.push(), devkit_roadmap::Push::Done);
        (place, store)
    }

    pub fn commits(&self) -> usize {
        git(&self.here(), &["rev-list", "--count", "HEAD"])
            .trim()
            .parse()
            .unwrap()
    }

    pub fn is_clean(&self) -> bool {
        git(&self.here(), &["status", "--porcelain"]).is_empty()
    }
}

/// A git that reads the settings in `home` and none of the machine.
pub fn quiet_git(home: &Path) -> Command {
    let mut command = paddock_proc::command("git");
    command
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_CONFIG_GLOBAL")
        .env_remove("XDG_CONFIG_HOME");
    command
}
