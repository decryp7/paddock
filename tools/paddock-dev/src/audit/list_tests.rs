//! The advisory list is fetched once for a whole audit, from the address of the repository variable, and an audit without a list looks at no
//! Cargo.lock. The list here is a local repository with one invented hole in an invented crate, so nothing asks the internet.

use super::list::{List, PAUSES, address, fetch, settings_taken};
use super::*;
use paddock_ci_config::settings::EnvMap;
use paddock_env::MapVars;
use paddock_testkit::TestCommand;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Mutex;

const HOLE: &str = "RUSTSEC-2026-9999";
const CRATE: &str = "paddock-invented";

fn write(dir: &Path, files: &[(&str, &str)]) {
    // per-item: a file write, not a process start
    for (name, text) in files {
        let file = dir.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
}

fn git_in(dir: &Path, args: &[&str]) {
    let out = TestCommand::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// A repository on `main` with `files` in its one commit.
fn repository(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), files);
    git_in(dir.path(), &["init", "-q", "-b", "main"]);
    git_in(dir.path(), &["add", "-A"]);
    git_in(dir.path(), &["commit", "-q", "-m", "list"]);
    dir
}

/// A list as RustSec keeps it, with an entry for `package`.
fn list_with_a_hole_in(package: &str) -> tempfile::TempDir {
    let entry = format!(
        "```toml\n[advisory]\nid = \"{HOLE}\"\npackage = \"{package}\"\ndate = \"2026-01-01\"\n\n[versions]\npatched = []\n```\n\n# An invented hole\n\nFor a test.\n"
    );
    repository(&[("README.md", "not an entry\n"), (&format!("crates/{package}/{HOLE}.md"), &entry)])
}

fn url(dir: &Path) -> String {
    let path = paddock_testkit::path::text(dir);
    format!("file://{}{path}", if path.starts_with('/') { "" } else { "/" })
}

fn no_pause(_: Duration) {}

fn copy_of(list: &Path, under: &Path) -> Result<List, Unmeasured> {
    fetch(&super::git, under, &url(list), super::now()?, &no_pause)
}

/// The function that the program calls, with `list` as the address and `git_has` settings of git in the environment already.
fn fetched_as_in_a_run(root: &Path, list: &Path, git_has: &str) -> Result<Advisories, Unmeasured> {
    let vars = MapVars::new()
        .with("PADDOCK_ADVISORY_DB_URL", url(list))
        .with("GIT_CONFIG_COUNT", git_has);
    super::fetch_list(root, &vars, &no_pause)
}

/// A `cargo deny` that finds nothing and writes down the environment it was given, and an `npm audit` that finds nothing.
#[derive(Default)]
struct Deny(Mutex<Vec<Vec<(String, String)>>>);

impl Runner for Deny {
    fn run(&self, _: &Path, argv: &[String], env: &[(String, String)]) -> Ran {
        let stdout = if argv[0] == "npm" {
            r#"{"vulnerabilities":{},"metadata":{"dependencies":{"total":1}}}"#
        } else {
            assert_eq!(
                argv[..4],
                ["cargo", "deny", "--all-features", "--workspace"],
                "all that a plain step looks at"
            );
            self.0.lock().unwrap().push(env.to_vec());
            r#"{"fields":{"advisories":{"errors":0,"helps":0,"notes":0,"warnings":0}},"type":"summary"}"#
        };
        Ran {
            code: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }
}

fn npm() -> Npm {
    Npm {
        level: "high".into(),
        omit_dev: true,
    }
}

/// A repository with `n` workspaces.
fn workspaces(n: usize) -> tempfile::TempDir {
    let files: Vec<(String, &str)> = (0..n)
        .flat_map(|i| {
            [
                (format!("w{i}/Cargo.toml"), "[workspace]\n"),
                (format!("w{i}/deny.toml"), "[advisories]\n"),
                (format!("w{i}/Cargo.lock"), "version = 4\n"),
            ]
        })
        .chain([("scripts/npm-audit-allow.json".to_string(), r#"{"allow":[]}"#)])
        .collect();
    repository(&files.iter().map(|(n, t)| (n.as_str(), *t)).collect::<Vec<_>>())
}

#[test]
fn nine_lockfiles_are_one_fetch_and_each_cargo_deny_reads_that_copy() {
    let list = list_with_a_hole_in(CRATE);
    let repo = workspaces(9);
    let fetches = Cell::new(0);
    let copy = RefCell::new(String::new());
    let fetch = || {
        fetches.set(fetches.get() + 1);
        let a = fetched_as_in_a_run(repo.path(), list.path(), "2")?;
        *copy.borrow_mut() = paddock_testkit::path::text(&a.list.copy);
        Ok(a)
    };
    let deny = Deny::default();
    let r = run(&deny, repo.path(), &npm(), true, &fetch, None, None).unwrap();
    assert_eq!(r.exit.code(), Exit::Ok.code(), "{}", r.text);
    assert_eq!(fetches.get(), 1, "one fetch for all lockfiles");
    let seen = deny.0.lock().unwrap();
    assert_eq!(seen.len(), 9);
    let key = ("GIT_CONFIG_KEY_2".to_string(), format!("url.{}.insteadOf", copy.borrow()));
    let value = (
        "GIT_CONFIG_VALUE_2".to_string(),
        "https://github.com/RustSec/advisory-db".to_string(),
    );
    let count = ("GIT_CONFIG_COUNT".to_string(), "3".to_string());
    assert!(
        seen.iter()
            .all(|env| env.contains(&key) && env.contains(&value) && env.contains(&count)),
        "{seen:?}"
    );
    let first = r.text.lines().next().unwrap();
    let said = format!("audit: advisory list with 1 entries from {} (newest of 2", url(list.path()));
    assert!(first.starts_with(&said) && first.ends_with("Z, try 1)"), "{first}");
}

#[test]
fn a_repository_without_a_cargo_lock_fetches_no_list() {
    let repo = repository(&[("scripts/npm-audit-allow.json", r#"{"allow":[]}"#), ("package-lock.json", "{}\n")]);
    let fetch = || panic!("the advisory list was asked for");
    let r = run(&Deny::default(), repo.path(), &npm(), true, &fetch, None, None).unwrap();
    assert_eq!(r.exit.code(), Exit::Ok.code(), "{}", r.text);
    assert!(r.text.starts_with("audit: 1 lockfile(s)"), "{}", r.text);
}

#[test]
fn without_a_list_no_cargo_deny_starts_and_each_cargo_lock_is_not_measured() {
    let repo = workspaces(2);
    let deny = Deny::default();
    let r = run(
        &deny,
        repo.path(),
        &npm(),
        true,
        &|| Err("the list is not there".into()),
        None,
        None,
    )
    .unwrap();
    assert_eq!(r.exit.code(), Exit::NotMeasured.code(), "{}", r.text);
    assert_eq!(r.text.matches("the list is not there").count(), 2, "{}", r.text);
    assert!(deny.0.lock().unwrap().is_empty());
}

/// A registry that can't be reached: npm's answer then (npm 11.19.1, 28 December 2026).
struct NpmAway;

impl Runner for NpmAway {
    fn run(&self, _: &Path, argv: &[String], _: &[(String, String)]) -> Ran {
        assert_eq!(argv[0], "npm");
        Ran {
            code: Some(1),
            stdout: r#"{"message": "connect ECONNREFUSED 127.0.0.1:9", "error": {"summary": "", "detail": ""}}"#.into(),
            stderr: String::new(),
        }
    }
}

/// From the failed fetch to the line that a landing reads, through the call that the program makes: only a server that was not reached gives it.
#[test]
fn a_run_ends_with_the_line_for_a_landing_only_when_the_list_was_not_reached() {
    let line = |r: Report| r.text.lines().any(|l| l.starts_with(&format!("::error::{NOT_REACHED}")));
    let cargo = workspaces(2);
    let with = |why: Unmeasured| run(&Deny::default(), cargo.path(), &npm(), true, &|| Err(why.clone()), None, None).unwrap();
    assert!(line(with(Unmeasured::not_reached("no answer"))));
    assert!(!line(with("the list is too old".into())));
    // The same for npm's registry.
    let one = repository(&[("scripts/npm-audit-allow.json", r#"{"allow":[]}"#), ("package-lock.json", "{}\n")]);
    assert!(line(
        run(&NpmAway, one.path(), &npm(), true, &|| panic!("no list is needed"), None, None).unwrap()
    ));
}

/// A git that did not start says nothing about the server.
#[test]
fn a_git_that_does_not_start_is_no_server_that_was_not_reached() {
    let under = tempfile::tempdir().unwrap();
    let pause = |_| panic!("a second try changes nothing");
    let git = |_: &[&str]| Err("git is not available on this computer".to_string());
    let why = fetch(&git, under.path(), "https://git.example/x", super::now().unwrap(), &pause)
        .err()
        .unwrap();
    assert!(!why.not_reached && why.why.contains("git is not available"), "{why}");
}

/// A git whose first `fail` clones can't connect.
fn flaky(fail: usize, clones: &Cell<usize>) -> impl Fn(&[&str]) -> Result<Ran, String> + '_ {
    move |args| {
        if args[0] == "clone" {
            clones.set(clones.get() + 1);
            if clones.get() <= fail {
                return Ok(Ran {
                    code: Some(128),
                    stdout: String::new(),
                    stderr: "fatal: Failed to connect to the server".into(),
                });
            }
        }
        super::git(args)
    }
}

#[test]
fn a_failed_try_is_followed_by_two_more_with_a_pause_before_each() {
    let list = list_with_a_hole_in(CRATE);
    let under = tempfile::tempdir().unwrap();
    let now = super::now().unwrap();
    // (clones that fail, the try that works, pauses taken)
    for (fail, works, pauses) in [(0, Some(1), 0), (1, Some(2), 1), (2, Some(3), 2), (3, None, 2)] {
        let clones = Cell::new(0);
        let paused = RefCell::new(vec![]);
        let got = fetch(&flaky(fail, &clones), under.path(), &url(list.path()), now, &|d| {
            paused.borrow_mut().push(d)
        });
        assert_eq!(*paused.borrow(), PAUSES[..pauses], "{fail} fail");
        match (got, works) {
            (Ok(l), Some(n)) => assert_eq!((l.tries, l.entries), (n, 1)),
            (Err(why), None) => {
                assert!(why.not_reached, "running it again may help");
                let why = why.why;
                assert!(why.contains(&url(list.path())), "{why}");
                assert!(why.contains("in 3 tries"), "{why}");
                assert!(why.contains("Failed to connect"), "{why}");
            }
            (got, _) => panic!("{fail} fail: {:?}", got.map(|l| l.tries)),
        }
        assert_eq!(clones.get(), works.unwrap_or(3));
    }
    let left: Vec<_> = std::fs::read_dir(under.path()).unwrap().collect();
    assert!(left.is_empty(), "each copy goes with its value: {left:?}");
}

#[test]
fn a_list_without_an_entry_is_no_list() {
    let empty = repository(&[("README.md", "x\n"), ("docs/a.md", "x\n")]);
    let under = tempfile::tempdir().unwrap();
    let why = copy_of(empty.path(), under.path()).err().expect("an empty list is refused");
    assert!(why.why.contains("holds no entry") && !why.not_reached, "{why}");
}

#[test]
fn the_address_is_the_variable_or_github_and_never_holds_a_password() {
    let of = |v: Option<&str>| {
        let env: HashMap<String, String> = v
            .map(|v| ("PADDOCK_ADVISORY_DB_URL".to_string(), v.to_string()))
            .into_iter()
            .collect();
        address(&Settings::new(&EnvMap(&env)))
    };
    let github = "https://github.com/RustSec/advisory-db";
    for (set, want) in [
        (None, github),
        (Some(""), github),
        (Some("https://git.example/m/advisory-db"), "https://git.example/m/advisory-db"),
        (Some("http://git.example:3000/m/a@b"), "http://git.example:3000/m/a@b"),
        (Some("file:///srv/advisory-db"), "file:///srv/advisory-db"),
    ] {
        assert_eq!(of(set).as_deref(), Ok(want), "{set:?}");
    }
    for refused in [
        "https://me:hunter2@git.example/x",
        "https://hunter2@git.example/x",
        "git.example/x",
        "--upload-pack=x://y",
        "ext::sh",
        "https://git.example/x\n::error::hunter2",
        "https://git.example/a hunter2",
    ] {
        let why = of(Some(refused)).expect_err(refused);
        assert!(why.contains("PADDOCK_ADVISORY_DB_URL"), "{why}");
        assert!(
            !why.contains("hunter2") && !why.contains("upload-pack"),
            "the value stays out of the message: {why}"
        );
    }
}

#[test]
fn a_count_of_gits_settings_that_is_no_number_is_named() {
    assert_eq!(settings_taken(None), Ok(0));
    assert_eq!(settings_taken(Some("".into())), Ok(0));
    assert_eq!(settings_taken(Some("2".into())), Ok(2));
    assert!(settings_taken(Some("two".into())).unwrap_err().contains("GIT_CONFIG_COUNT"));
}

#[test]
fn a_list_older_than_eight_days_is_no_list() {
    let source = list_with_a_hole_in(CRATE);
    let under = tempfile::tempdir().unwrap();
    let out = TestCommand::new("git")
        .arg("-C")
        .arg(source.path())
        .args(["log", "-1", "--format=%ct"])
        .output()
        .unwrap();
    let made: i64 = String::from_utf8(out.stdout).unwrap().trim().parse().unwrap();
    let day = 24 * 60 * 60;
    // The first two: this machine's clock is behind the date of the list.
    for (after, used) in [
        (-day - 1, false),
        (-day, true),
        (0, true),
        (8 * day, true),
        (8 * day + 1, false),
        (30 * day, false),
    ] {
        let now = jiff::Timestamp::from_second(made + after).unwrap();
        // per-item: six ages, one clone each
        let got = fetch(&super::git, under.path(), &url(source.path()), now, &no_pause);
        assert_eq!(got.is_ok(), used, "{after} s after its newest commit");
        if let Err(why) = got {
            assert!(!why.not_reached, "running it again changes nothing");
            let why = why.why;
            let says = if after < 0 {
                "more than a day after this machine's time".to_string()
            } else {
                format!("is {} days old", after / day)
            };
            assert!(why.contains(&says), "{why}");
            assert!(why.contains(&url(source.path())), "{why}");
        }
    }
}

/// The function that the program calls gives the age check this machine's time.
#[test]
fn a_run_compares_the_list_with_the_time_of_this_machine() {
    let list = list_with_a_hole_in(CRATE);
    let old = "2020-01-01T00:00:00Z";
    let out = TestCommand::new("git")
        .arg("-C")
        .arg(list.path())
        .args(["commit", "-q", "--amend", "--no-edit"])
        .env("GIT_COMMITTER_DATE", old)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let root = tempfile::tempdir().unwrap();
    let why = fetched_as_in_a_run(root.path(), list.path(), "")
        .err()
        .expect("a list of 2020 is refused");
    assert!(why.why.contains("days old (newest commit 2020-01-01"), "{why}");
}

/// `--root .`: cargo-deny starts its git in another folder, so a relative path to the copy would lead nowhere. Unix only: on Windows the folder for tests
/// may lie on another drive, which no relative path reaches.
#[cfg(unix)]
#[test]
fn the_copy_has_a_whole_path_after_a_relative_root() {
    let list = list_with_a_hole_in(CRATE);
    let made = tempfile::tempdir().unwrap();
    let up: PathBuf = std::env::current_dir().unwrap().components().skip(1).map(|_| "..").collect();
    let relative = up.join(made.path().strip_prefix("/").unwrap());
    assert!(relative.is_relative(), "{}", relative.display());
    let a = fetched_as_in_a_run(&relative, list.path(), "").unwrap();
    assert!(a.list.copy.is_absolute(), "{}", a.list.copy.display());
}

/// The real cargo-deny reads our copy: it finds a hole that only this list knows, and nothing when the entry is for another crate. This
/// is what tells us when a new cargo-deny no longer fetches the way we count on.
/// Not on Windows: the audits run on Linux alone, and no step of ours puts cargo-deny on the Windows runner.
#[cfg(not(windows))]
#[test]
fn the_real_cargo_deny_finds_what_only_our_copy_names() {
    let home = tempfile::tempdir().unwrap();
    let own_home = ("CARGO_HOME".to_string(), paddock_testkit::path::text(home.path()));
    let ask = ["cargo", "deny", "--version"].map(String::from);
    if Real.run(home.path(), &ask, std::slice::from_ref(&own_home)).code != Some(0) {
        paddock_testkit::not_measured!(
            "cargo-deny is not on this machine",
            "run it on the Linux runner, whose image has cargo-deny"
        );
    }
    let tree = tempfile::tempdir().unwrap();
    let vendor = paddock_testkit::path::text(tree.path().join("vendor"));
    let sum = "0".repeat(64);
    let manifest = |name: &str| format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nedition = \"2021\"\n");
    let app = format!("{}[dependencies]\n{CRATE} = \"1\"\n[workspace]\n", manifest("app"));
    let lock = format!(
        "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"1.0.0\"\ndependencies = [\n \"{CRATE}\",\n]\n\n[[package]]\nname = \"{CRATE}\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{sum}\"\n"
    );
    let source = format!("[source.crates-io]\nreplace-with = \"v\"\n[source.v]\ndirectory = \"{vendor}\"\n");
    write(
        tree.path(),
        &[
            ("app/Cargo.toml", &app),
            ("app/Cargo.lock", &lock),
            ("app/src/lib.rs", ""),
            ("app/deny.toml", "[advisories]\nyanked = \"allow\"\n"),
            ("app/.cargo/config.toml", &source),
            ("vendor/i/Cargo.toml", &manifest(CRATE)),
            ("vendor/i/src/lib.rs", ""),
            (
                "vendor/i/.cargo-checksum.json",
                &format!("{{\"files\":{{}},\"package\":\"{sum}\"}}"),
            ),
        ],
    );
    let target = Target {
        kind: Kind::Cargo,
        dir: "app".into(),
        file: "app/Cargo.lock".into(),
    };
    // per-item: two lists, one cargo-deny each
    for (named, found) in [(CRATE, vec![HOLE.to_string()]), ("another-crate", vec![])] {
        let list = list_with_a_hole_in(named);
        let mut a = fetched_as_in_a_run(tree.path(), list.path(), "").unwrap();
        a.env.push(own_home.clone());
        match audit_target(&Real, tree.path(), &target, &npm(), &Ok(a)) {
            Measure::Found(f) => assert_eq!(f.iter().map(|f| f.id.clone()).collect::<Vec<_>>(), found, "{named}"),
            Measure::NotMeasured(why) => panic!("{named}: {why}"),
        }
    }
}
