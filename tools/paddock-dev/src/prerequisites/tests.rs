//! Tests of the prerequisite register, the ready step and its lock. Hosts are stand-ins with invented data: nothing here installs,
//! downloads or builds, and no test touches the real HOME, the user's toolchains or the real repository (ER-14).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::registry::{Check, Registry, Scope, When};
use super::run::{self, Host, Verdict};
use super::{lock, ready_locked};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// A register of invented entries, one of each kind: a keyed eager one, a dependent on-demand one, a self-checking one and a machine tool.
const REG: &str = r#"
version = 1

[[prerequisite]]
id = "base"
what = "a base"
scope = "worktree"
when = "eager"
cost = "fast"
provides = ["out/base.txt"]
keys = ["lock.json"]
check = "files"
setup = "./dev make base"
lock = "none"
owner = "test"

[[prerequisite]]
id = "built"
what = "needs base"
scope = "worktree"
when = "on-demand"
cost = "heavy"
provides = ["out/built.txt"]
check = "files"
requires = ["base"]
setup = "./dev make built"
lock = "none"
owner = "test"

[[prerequisite]]
id = "always"
what = "its own check"
scope = "worktree"
when = "eager"
cost = "fast"
check = "setup"
setup = "./dev make always"
lock = "none"
owner = "test"

[[prerequisite]]
id = "tool"
what = "a machine tool"
scope = "machine-tool"
when = "on-demand"
cost = "heavy"
check = ["tool", "--version"]
expect = "tool 1.2"
setup = "install-tool 1.2"
lock = "none"
owner = "the user"
"#;

fn reg() -> Registry {
    Registry::parse(REG).unwrap()
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

/// Files, stamps and the commands a run starts, all in memory.
#[derive(Default)]
struct Fake {
    files: Mutex<BTreeSet<String>>,
    stamps: Mutex<BTreeMap<String, String>>,
    key: Mutex<String>,
    key_error: Mutex<Option<String>>,
    /// Command -> the files it leaves.
    effects: Mutex<BTreeMap<String, Vec<String>>>,
    /// Commands that fail.
    failing: Mutex<BTreeSet<String>>,
    /// Paths that cannot be looked at.
    unread: Mutex<BTreeSet<String>>,
    setups: Mutex<Vec<String>>,
    probe_answer: Mutex<Option<Result<String, String>>>,
    probes: Mutex<Vec<Vec<String>>>,
}

impl Fake {
    fn new() -> Fake {
        let f = Fake::default();
        *f.key.lock().unwrap() = "k1".into();
        f.effects.lock().unwrap().extend([
            ("./dev make base".to_string(), ids(&["out/base.txt"])),
            ("./dev make built".to_string(), ids(&["out/built.txt"])),
            ("./dev make always".to_string(), Vec::new()),
        ]);
        f
    }
    fn setups(&self) -> Vec<String> {
        self.setups.lock().unwrap().clone()
    }
    fn has(&self, p: &str) -> bool {
        self.files.lock().unwrap().contains(p)
    }
}

impl Host for Fake {
    fn exists(&self, path: &str) -> Result<bool, String> {
        match self.unread.lock().unwrap().contains(path) {
            true => Err("permission denied".into()),
            false => Ok(self.has(path)),
        }
    }
    fn key_of(&self, _keys: &[String]) -> Result<String, String> {
        match self.key_error.lock().unwrap().clone() {
            Some(e) => Err(e),
            None => Ok(self.key.lock().unwrap().clone()),
        }
    }
    fn stamp(&self, id: &str) -> Option<String> {
        self.stamps.lock().unwrap().get(id).cloned()
    }
    fn write_stamp(&self, id: &str, key: &str) -> Result<(), String> {
        self.stamps.lock().unwrap().insert(id.to_string(), key.to_string());
        Ok(())
    }
    fn forget_stamp(&self, id: &str) -> Result<(), String> {
        if self.unread.lock().unwrap().contains("stamps") {
            return Err("permission denied".into());
        }
        self.stamps.lock().unwrap().remove(id);
        Ok(())
    }
    fn run_setup(&self, command: &str) -> Result<(), String> {
        self.setups.lock().unwrap().push(command.to_string());
        if self.failing.lock().unwrap().contains(command) {
            return Err(format!("`{command}` ended with exit status: 1: boom"));
        }
        let left = self.effects.lock().unwrap().get(command).cloned().unwrap_or_default();
        self.files.lock().unwrap().extend(left);
        Ok(())
    }
    fn probe(&self, argv: &[String]) -> Result<String, String> {
        self.probes.lock().unwrap().push(argv.to_vec());
        self.probe_answer.lock().unwrap().clone().unwrap_or_else(|| Err("not found".into()))
    }
}

fn go(host: &Fake, want: &[&str]) -> Vec<run::Line> {
    run::ready(&reg(), &ids(want), host, &|_| {}).unwrap()
}

fn verdicts(lines: &[run::Line]) -> Vec<(&str, &Verdict)> {
    lines.iter().map(|l| (l.id.as_str(), &l.verdict)).collect()
}

// ---- the register --------------------------------------------------------------------------------------------------------------

#[test]
fn the_real_register_parses_and_its_eager_entries_are_the_cheap_worktree_ones() {
    let text = std::fs::read_to_string(repo_root().join(super::registry::PATH)).unwrap();
    let r = Registry::parse(&text).unwrap();
    // Eager: only what a `worktree add` can make in seconds (a clone, a small file); everything that downloads or builds is on demand.
    assert_eq!(r.eager(), ids(&["node-modules", "sccache-config"]));
    for e in &r.entries {
        if e.when == When::Eager {
            assert!(
                e.cost == super::registry::Cost::Fast && e.scope == Scope::Worktree,
                "{} is eager but not cheap",
                e.id
            );
        }
        if e.scope == Scope::MachineTool {
            assert!(matches!(e.check, Check::Command { .. }), "{}", e.id);
        }
    }
}

#[test]
fn the_register_refuses_what_would_make_a_machine_the_authority_or_a_step_unsafe() {
    // Control: the baseline parses.
    assert!(Registry::parse(REG).is_ok());
    let bad = |from: &str, to: &str| -> String {
        assert!(REG.contains(from), "{from}");
        Registry::parse(&REG.replacen(from, to, 1)).unwrap_err().join("\n")
    };
    assert!(bad("provides = [\"out/base.txt\"]", "provides = [\"/Volumes/x/out.txt\"]").contains("repository-relative"));
    assert!(bad("provides = [\"out/base.txt\"]", "provides = [\"../out.txt\"]").contains("repository-relative"));
    assert!(bad("setup = \"./dev make base\"", "setup = \"npm ci\"").contains("never `npm ci`"));
    assert!(bad("setup = \"./dev make base\"", "setup = \"sh -c x\"").contains("`./dev` command"));
    assert!(
        bad(
            "when = \"on-demand\"\ncost = \"heavy\"\ncheck = [",
            "when = \"eager\"\ncost = \"heavy\"\ncheck = ["
        )
        .contains("on-demand")
    );
    assert!(bad("requires = [\"base\"]", "requires = [\"later\"]").contains("not declared earlier"));
    assert!(bad("id = \"always\"", "id = \"base\"").contains("used twice"));
    assert!(bad("check = \"setup\"", "check = \"files\"").contains("needs `provides`"));
    assert!(bad("what = \"a base\"", "what = \"a base\"\nbogus = 1").contains("unknown key `bogus`"));
    assert!(
        bad(
            "lock = \"none\"\nowner = \"test\"\n\n[[prerequisite]]\nid = \"built\"",
            "owner = \"test\"\n\n[[prerequisite]]\nid = \"built\""
        )
        .contains("`lock` is required")
    );
    assert!(bad("expect = \"tool 1.2\"\n", "").contains("needs `expect`"));
}

#[test]
fn every_generators_needs_names_a_declared_prerequisite_and_a_typo_is_found() {
    let root = repo_root();
    let prereq = Registry::parse(&std::fs::read_to_string(root.join(super::registry::PATH)).unwrap()).unwrap();
    let gens = crate::generators::registry::Registry::parse(&std::fs::read_to_string(root.join("docs/generators.toml")).unwrap()).unwrap();
    assert_eq!(gens.unknown_needs(&prereq.ids()), Vec::<String>::new());
    // The check can see: a generator that names an undeclared id is reported (positive control, ER-33).
    let typo = crate::generators::registry::Registry::parse(
        "version = 1\n[[generator]]\nid = \"g\"\nwhat = \"w\"\ncheck = [\"true\"]\nregenerate = \"true\"\npaths = [\"a\"]\ncost = \"fast\"\nneeds = [\"node-module\"]\n",
    )
    .unwrap();
    assert_eq!(typo.unknown_needs(&prereq.ids()), vec!["g: node-module".to_string()]);
    // `generators::load` refuses it with the register's name.
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("docs")).unwrap();
    std::fs::write(
        d.path().join("docs/generators.toml"),
        "version = 1\n[[generator]]\nid = \"g\"\nwhat = \"w\"\ncheck = [\"true\"]\nregenerate = \"true\"\npaths = [\"a\"]\ncost = \"fast\"\nneeds = [\"node-module\"]\n",
    )
    .unwrap();
    std::fs::write(d.path().join(super::registry::PATH), REG).unwrap();
    let err = crate::generators::load(d.path()).unwrap_err();
    assert!(
        err.message.contains("g: node-module") && err.message.contains("docs/prerequisites.toml"),
        "{}",
        err.message
    );
}

#[test]
fn a_generator_can_no_longer_carry_a_setup_string() {
    let err = crate::generators::registry::Registry::parse(
        "version = 1\n[[generator]]\nid = \"g\"\nwhat = \"w\"\ncheck = [\"true\"]\nregenerate = \"true\"\npaths = [\"a\"]\ncost = \"fast\"\nsetup = \"npm ci\"\n",
    )
    .unwrap_err();
    assert!(err.join("\n").contains("unknown key `setup`"), "{err:?}");
    let text = std::fs::read_to_string(repo_root().join("docs/generators.toml")).unwrap();
    assert!(
        !text.lines().any(|l| l.starts_with("setup =")),
        "docs/generators.toml still has a setup string"
    );
}

#[test]
fn no_worktree_entry_runs_a_bare_npm_install() {
    let text = std::fs::read_to_string(repo_root().join(super::registry::PATH)).unwrap();
    let r = Registry::parse(&text).unwrap();
    for e in r.entries.iter().filter(|e| e.scope == Scope::Worktree) {
        assert!(
            !e.setup.contains("npm ci") && !e.setup.contains("npm install"),
            "{}: {}",
            e.id,
            e.setup
        );
    }
    // npm and ui/dist go through the shared cache's commands.
    assert_eq!(r.get("node-modules").unwrap().setup, "./dev deps install");
    assert_eq!(r.get("ui-dist").unwrap().setup, "./dev deps ui");
}

// ---- the ready step ------------------------------------------------------------------------------------------------------------

#[test]
fn a_missing_prerequisite_is_made_once_and_a_second_run_does_nothing() {
    let host = Fake::new();
    let first = go(&host, &["base"]);
    assert_eq!(verdicts(&first), vec![("base", &Verdict::Prepared)]);
    assert_eq!(host.setups(), ids(&["./dev make base"]));
    let second = go(&host, &["base"]);
    assert_eq!(verdicts(&second), vec![("base", &Verdict::Current)]);
    assert_eq!(host.setups().len(), 1, "a current prerequisite is not made again");
}

#[test]
fn the_step_acts_on_a_missing_file_and_a_changed_key_and_skips_a_present_current_one() {
    // The positive control of the check (ER-33): hide the signal and it acts; show it and it skips.
    let host = Fake::new();
    go(&host, &["base"]);
    host.files.lock().unwrap().remove("out/base.txt");
    assert_eq!(
        verdicts(&go(&host, &["base"])),
        vec![("base", &Verdict::Prepared)],
        "the file is gone: made again"
    );
    *host.key.lock().unwrap() = "k2".into();
    assert_eq!(
        verdicts(&go(&host, &["base"])),
        vec![("base", &Verdict::Prepared)],
        "the key moved: made again"
    );
    assert_eq!(
        verdicts(&go(&host, &["base"])),
        vec![("base", &Verdict::Current)],
        "present and current: skipped"
    );
    assert_eq!(host.setups().len(), 3);
}

#[test]
fn a_setup_that_leaves_nothing_is_a_failure_never_a_pass() {
    // The test that fails if the step is skipped or trusted: the command "succeeds" but the file is not there.
    let host = Fake::new();
    host.effects.lock().unwrap().insert("./dev make base".into(), Vec::new());
    let lines = go(&host, &["base"]);
    let Verdict::Failed(why) = &lines[0].verdict else {
        panic!("{:?}", lines[0].verdict)
    };
    assert!(why.contains("out/base.txt is still missing"), "{why}");
    assert!(
        host.stamps.lock().unwrap().is_empty(),
        "no stamp for a setup that did not leave its files"
    );
    let again = go(&host, &["base"]);
    assert!(matches!(again[0].verdict, Verdict::Failed(_)), "and the next run tries again");
    assert_eq!(run::exit_of(&lines), paddock_cli::Exit::Failure);
}

#[test]
fn a_failed_setup_is_a_failure_with_its_cause_and_the_next_step() {
    let host = Fake::new();
    host.failing.lock().unwrap().insert("./dev make base".into());
    let lines = go(&host, &["base"]);
    let text = run::render(&reg(), &lines, "error").join("\n");
    assert!(
        text.contains("::error::ready base: FAILED") && text.contains("boom") && text.contains("Next step: run `./dev make base`"),
        "{text}"
    );
    assert!(
        run::render(&reg(), &lines, "warning")
            .join("\n")
            .starts_with("::warning::ready base: FAILED")
    );
}

#[test]
fn a_key_that_cannot_be_read_is_not_measured_and_runs_nothing() {
    let host = Fake::new();
    *host.key_error.lock().unwrap() = Some("lock.json cannot be read".into());
    let lines = go(&host, &["base"]);
    assert!(
        matches!(&lines[0].verdict, Verdict::NotMeasured(w) if w.contains("lock.json")),
        "{:?}",
        lines[0].verdict
    );
    assert!(host.setups().is_empty());
    assert_eq!(run::exit_of(&lines), paddock_cli::Exit::NotMeasured);
}

/// A file that cannot be looked at is not a missing one: nothing is made in its place.
#[test]
fn a_file_that_cannot_be_looked_at_is_not_measured_and_runs_nothing() {
    let host = Fake::new();
    host.unread.lock().unwrap().insert("out/base.txt".into());
    let lines = go(&host, &["base"]);
    assert!(
        matches!(&lines[0].verdict, Verdict::NotMeasured(w) if w.contains("out/base.txt") && w.contains("permission denied")),
        "{:?}",
        lines[0].verdict
    );
    assert!(host.setups().is_empty());
}

#[test]
fn what_a_prerequisite_requires_is_made_first_once_and_a_failed_requirement_blocks_it() {
    let host = Fake::new();
    let lines = go(&host, &["built", "base"]);
    assert_eq!(
        verdicts(&lines),
        vec![("base", &Verdict::Prepared), ("built", &Verdict::Prepared)],
        "register order, base first, base once although named and required"
    );
    assert_eq!(host.setups(), ids(&["./dev make base", "./dev make built"]));
    let blocked = Fake::new();
    blocked.failing.lock().unwrap().insert("./dev make base".into());
    let lines = go(&blocked, &["built"]);
    assert!(matches!(lines[0].verdict, Verdict::Failed(_)));
    assert!(
        matches!(&lines[1].verdict, Verdict::NotMeasured(w) if w.contains("base")),
        "{:?}",
        lines[1].verdict
    );
    assert_eq!(blocked.setups(), ids(&["./dev make base"]), "the dependent's setup never ran");
}

#[test]
fn a_prerequisite_that_checks_itself_always_runs_and_an_unknown_id_is_an_error() {
    let host = Fake::new();
    go(&host, &["always"]);
    go(&host, &["always"]);
    assert_eq!(host.setups(), ids(&["./dev make always", "./dev make always"]));
    let err = run::ready(&reg(), &ids(&["nope"]), &Fake::new(), &|_| {}).unwrap_err();
    assert!(
        err.contains("`nope` is not a prerequisite (known: base, built, always, tool)"),
        "{err}"
    );
}

#[test]
fn a_machine_tool_is_checked_and_named_never_installed() {
    let host = Fake::new();
    // Missing: not measured, the setup is only printed.
    let lines = go(&host, &["tool"]);
    assert!(matches!(lines[0].verdict, Verdict::NotMeasured(_)));
    assert!(host.setups().is_empty(), "a machine tool's setup is never run");
    let text = run::render(&reg(), &lines, "error").join("\n");
    assert!(
        text.contains("install it yourself with `install-tool 1.2`") && text.contains("never installs"),
        "{text}"
    );
    // Another version: still not measured.
    *host.probe_answer.lock().unwrap() = Some(Ok("tool 1.1\n".into()));
    assert!(matches!(go(&host, &["tool"])[0].verdict, Verdict::NotMeasured(_)));
    // Control: the right version is current.
    *host.probe_answer.lock().unwrap() = Some(Ok("tool 1.2.0\n".into()));
    assert_eq!(verdicts(&go(&host, &["tool"])), vec![("tool", &Verdict::Current)]);
    assert!(host.setups().is_empty());
    assert_eq!(host.probes.lock().unwrap()[0], ids(&["tool", "--version"]));
}

// ---- the lock ------------------------------------------------------------------------------------------------------------------

#[test]
fn a_second_preparer_waits_for_the_lock_then_finds_everything_current() {
    let state = tempfile::tempdir().unwrap();
    let host = Fake::new();
    let (r, h, s) = (reg(), &host, state.path());
    let counts: Vec<usize> = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let lines = ready_locked(&r, &ids(&["base", "built"]), h, s, &AtomicBool::new(false), &|_| {}).unwrap();
                    lines.iter().filter(|l| l.verdict == Verdict::Prepared).count()
                })
            })
            .collect();
        runs.into_iter().map(|t| t.join().unwrap()).collect()
    });
    // Four callers of one worktree: each prerequisite was made exactly once, by whoever got the lock first.
    assert_eq!(counts.iter().sum::<usize>(), 2, "{counts:?}");
    assert_eq!(host.setups().len(), 2, "{:?}", host.setups());
}

#[test]
fn the_worktrees_lock_has_one_holder_that_names_itself() {
    let d = tempfile::tempdir().unwrap();
    let held = lock(d.path(), &NOT_STOPPED, &|_| {}).unwrap();
    let file = d.path().join("ready.lock");
    let another = || {
        paddock_proc::waiting_lock::LockWait::new(&file, "another")
            .at_most(std::time::Duration::ZERO)
            .take(&mut |_| {})
    };
    let err = another().unwrap_err().to_string();
    assert!(err.contains("`./dev worktree ready`") && err.contains("Next:"), "{err}");
    drop(held);
    assert!(another().is_ok(), "released when the holder is dropped");
}

// ---- the real host --------------------------------------------------------------------------------------------------------------

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn git_in(dir: &Path, args: &[&str]) {
    let out = crate::git_env::git()
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

static NOT_STOPPED: AtomicBool = AtomicBool::new(false);

fn real_host(root: &Path) -> super::Real<'static> {
    super::Real {
        root: root.to_path_buf(),
        state: root.join("state"),
        stop: &NOT_STOPPED,
        log: &|_| {},
    }
}

#[test]
fn the_real_key_follows_a_files_bytes_and_a_folders_committed_tree() {
    let t = paddock_testkit::git_fixture::template("prereq-keys", include_str!("tests.rs"), |build, _ready| {
        git_in(build, &["init", "-q", "-b", "main"]);
        paddock_testkit::git_fixture::lf_only(build);
        std::fs::create_dir_all(build.join("a")).unwrap();
        std::fs::create_dir_all(build.join("b")).unwrap();
        std::fs::write(build.join("a/f.txt"), "one\n").unwrap();
        std::fs::write(build.join("b/f.txt"), "two\n").unwrap();
        std::fs::write(build.join("lock.json"), "{}\n").unwrap();
        git_in(build, &["add", "-A"]);
        git_in(build, &["commit", "-q", "-m", "base"]);
    });
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("w");
    paddock_testkit::git_fixture::copy_tree(&t, &root);
    let host = real_host(&root);
    let key = |keys: &[&str]| host.key_of(&ids(keys)).unwrap();
    assert_eq!(key(&["lock.json"]), key(&["lock.json"]), "stable");
    assert_ne!(key(&["a"]), key(&["b"]), "two folders with different committed content differ");
    let (a_before, lock_before) = (key(&["a"]), key(&["lock.json"]));
    // A file's key is its bytes (the working tree); a folder's is the committed tree, so an uncommitted edit does not move it.
    std::fs::write(root.join("lock.json"), "{\"x\":1}\n").unwrap();
    std::fs::write(root.join("a/f.txt"), "edited\n").unwrap();
    assert_ne!(key(&["lock.json"]), lock_before, "an edited key file is a new key");
    assert_eq!(
        key(&["a"]),
        a_before,
        "an uncommitted edit under a folder key is not seen (documented in the register)"
    );
    assert!(
        host.key_of(&ids(&["missing.json"])).unwrap_err().contains("missing.json"),
        "an unreadable key is an error, not an empty key"
    );
    // The stamp round trip.
    assert_eq!(host.stamp("x"), None);
    host.write_stamp("x", "abc").unwrap();
    assert_eq!(host.stamp("x").as_deref(), Some("abc"));
    host.forget_stamp("x").unwrap();
    host.forget_stamp("x").unwrap();
    assert_eq!(host.stamp("x"), None);
}

#[test]
fn the_real_host_refuses_a_command_that_is_neither_dev_nor_npm() {
    let d = tempfile::tempdir().unwrap();
    let host = real_host(d.path());
    let err = host.run_setup("sh -c true").unwrap_err();
    assert!(err.contains("neither a `./dev` command nor an `npm run` script"), "{err}");
}

#[test]
fn a_tree_without_a_register_has_nothing_to_prepare_and_an_invalid_one_is_an_error() {
    let d = tempfile::tempdir().unwrap();
    assert!(super::registry::load(d.path()).unwrap().is_none());
    assert_eq!(super::ready_note(d.path()), "", "add in a repository with no register adds no line");
    std::fs::create_dir_all(d.path().join("docs")).unwrap();
    std::fs::write(d.path().join(super::registry::PATH), "version = 1\n").unwrap();
    let err = super::registry::load(d.path()).unwrap_err();
    assert!(err.contains("no [[prerequisite]] entry"), "{err}");
}

#[test]
fn a_command_that_was_ended_is_told_with_what_it_wrote_on_either_stream() {
    use paddock_proc::{Outcome, Output};
    let tail = |stdout, stderr| super::tail_of(&Output::fake(Outcome::fake_exit(1), stdout, stderr).stopped());
    assert_eq!(tail("on stdout\n", ""), "on stdout");
    assert_eq!(tail("on stdout\n", "on stderr\n"), "on stderr");
    assert_eq!(tail("", ""), "");
}

/// Whom a set-up waits for is said while it waits. This one goes on only when it was heard.
#[test]
fn what_a_set_up_says_is_heard_while_it_runs_and_again_when_it_fails() {
    use paddock_testkit::{Actions, StandIn};
    let d = tempfile::tempdir().unwrap();
    let heard = d.path().join("heard");
    let talks = |code| {
        let actions = Actions::new()
            .stderr("deps: held by pid 7")
            .waits_for_file(heard.to_str().unwrap())
            .exit(code);
        StandIn::new(d.path(), "deps").answers(actions).install().unwrap()
    };
    for (code, ends) in [(0, true), (3, false)] {
        let _ = std::fs::remove_file(&heard);
        let deps = talks(code);
        let log = |line: &str| {
            if line.contains("held by pid 7") {
                std::fs::write(&heard, "").unwrap();
            }
        };
        let cmd = paddock_proc::command(deps.program());
        let ran = super::run_followed(cmd, &d.path().join("set-up.log"), "`deps`", &AtomicBool::new(false), &log);
        assert_eq!(ran.is_ok(), ends, "{ran:?}");
        assert!(ends || ran.as_ref().is_err_and(|e| e.contains("held by pid 7")), "{ran:?}");
    }
}

/// A failed set-up whose output can't be read any more says so, and doesn't look like one that said nothing.
#[cfg(unix)]
#[test]
fn a_failed_set_up_whose_output_is_gone_says_that() {
    use paddock_testkit::{Actions, StandIn};
    let d = tempfile::tempdir().unwrap();
    let (file, moved) = (d.path().join("set-up.log"), d.path().join("moved.log"));
    // It goes on, and fails, only when its output has been moved away.
    let actions = Actions::new().stderr("here").waits_for_file(moved.to_str().unwrap()).exit(3);
    let deps = StandIn::new(d.path(), "deps").answers(actions).install().unwrap();
    let log = |line: &str| {
        if line.contains("here") {
            std::fs::rename(&file, &moved).unwrap();
        }
    };
    let cmd = paddock_proc::command(deps.program());
    let why = super::run_followed(cmd, &file, "`deps`", &AtomicBool::new(false), &log).unwrap_err();
    assert!(why.contains("ended with") && why.contains("what it wrote is not known"), "{why}");
}

/// A person's stop ends the set-up that runs with what it started, starts no other, and ends the wait for the worktree's lock.
#[test]
fn a_stop_ends_the_set_up_that_runs_and_starts_no_other() {
    use paddock_testkit::{Actions, StandIn};
    let d = tempfile::tempdir().unwrap();
    let actions = Actions::new().stderr("here").sleeps(std::time::Duration::from_secs(50));
    let deps = StandIn::new(d.path(), "deps").answers(actions).install().unwrap();
    let stop = AtomicBool::new(false);
    let log = |_: &str| stop.store(true, Ordering::SeqCst);
    let cmd = paddock_proc::command(deps.program());
    let ran = super::run_followed(cmd, &d.path().join("set-up.log"), "`deps`", &stop, &log);
    assert_eq!(ran.unwrap_err(), "`deps` was stopped (Ctrl+C or a stop signal)");

    let host = super::Real {
        root: d.path().to_path_buf(),
        state: d.path().join("state"),
        stop: &stop,
        log: &|_| {},
    };
    let next = host.run_setup("./dev --version").unwrap_err();
    assert!(next.starts_with("not started, because this command was stopped"), "{next}");
    assert!(!host.state.join("set-up.log").try_exists().unwrap());

    let _held = lock(&host.state, &NOT_STOPPED, &|_| {}).unwrap();
    assert!(lock(&host.state, &stop, &|_| {}).is_err());
}

/// A set-up for another lockfile that ended half way has replaced what the last good one left, so the old key proves nothing any more.
#[test]
fn a_set_up_that_did_not_end_well_leaves_no_record_of_the_one_before() {
    let host = Fake::new();
    let set_key = |k: &str| *host.key.lock().unwrap() = k.into();
    assert_eq!(go(&host, &["base"])[0].verdict, Verdict::Prepared);
    set_key("k2");
    host.failing.lock().unwrap().insert("./dev make base".into());
    assert!(matches!(go(&host, &["base"])[0].verdict, Verdict::Failed(_)));
    set_key("k1");
    host.failing.lock().unwrap().clear();
    assert_eq!(go(&host, &["base"])[0].verdict, Verdict::Prepared, "the old key again");
    assert_eq!(go(&host, &["base"])[0].verdict, Verdict::Current, "control");

    // A record that can't be removed: the set-up isn't started, so the record stays true.
    set_key("k2");
    host.unread.lock().unwrap().insert("stamps".into());
    let before = host.setups().len();
    let lines = go(&host, &["base"]);
    assert!(
        matches!(&lines[0].verdict, Verdict::Failed(w) if w.contains("was not started") && w.contains("permission denied")),
        "{:?}",
        lines[0].verdict
    );
    assert_eq!(host.setups().len(), before);
}
