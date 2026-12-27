//! `worktree add` and `worktree ready` make a worktree ready from docs/prerequisites.toml (ADR NEW-worktree-ready, option B), end to end
//! with the real binary against throw-away repositories (ER-14). The register of these fixtures names a setup that is harmless
//! (`./dev --version`, which leaves nothing), so what is observed is that the step ran, was never trusted without its files, and never
//! made `add` fail.
#[cfg(unix)]
use paddock_testkit::{Actions, StandIn};

use super::Fixture;

const REGISTER: &str = r#"version = 1

[[prerequisite]]
id = "demo"
what = "a prerequisite whose setup leaves nothing"
scope = "worktree"
when = "eager"
cost = "fast"
provides = ["made.txt"]
check = "files"
setup = "./dev --version"
lock = "none"
owner = "test"

[[prerequisite]]
id = "later"
what = "on demand"
scope = "worktree"
when = "on-demand"
cost = "fast"
provides = ["later.txt"]
check = "files"
setup = "./dev --version"
lock = "none"
owner = "test"
"#;

fn with_register(fx: &Fixture) {
    std::fs::create_dir_all(fx.primary.join("docs")).unwrap();
    std::fs::write(fx.primary.join("docs/prerequisites.toml"), REGISTER).unwrap();
    fx.git(&fx.primary, &["add", "."]);
    fx.git(&fx.primary, &["commit", "-q", "-m", "register"]);
    fx.git(&fx.primary, &["push", "-q", "origin", "main"]);
    fx.git(&fx.primary, &["fetch", "-q", "origin"]);
}

fn add(fx: &Fixture, name: &str, extra: &[&str]) -> super::Run {
    let mut a = vec!["worktree", "add", name, "--base", "origin/main", "--owner", "a:b"];
    a.extend_from_slice(extra);
    fx.dev(&a)
}

#[test]
fn add_makes_the_eager_prerequisites_and_a_failure_is_a_warning_never_a_failed_add() {
    let fx = Fixture::new();
    with_register(&fx);
    let r = add(&fx, "w1", &[]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(r.err.contains("ready: demo starting"), "the eager entry was made: {}", r.err);
    assert!(
        r.err.contains("ready: demo FAILED"),
        "its setup left nothing, so it is not a pass: {}",
        r.err
    );
    assert!(!r.err.contains("ready: later"), "an on-demand entry is not made by add: {}", r.err);
    assert_eq!(
        r.json["locked"], true,
        "the worktree exists and is locked although a prerequisite failed"
    );
}

#[test]
fn add_without_a_register_makes_nothing_and_a_sparse_review_copy_is_left_alone() {
    let fx = Fixture::new();
    let r = add(&fx, "plain", &[]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(!r.err.contains("ready:"), "no register: no step: {}", r.err);
    with_register(&fx);
    let sparse = add(&fx, "copy", &["--detach", "--sparse", "docs"]);
    assert_eq!(sparse.code, 0, "{}", sparse.err);
    assert!(
        !sparse.err.contains("ready:"),
        "a sparse copy reads a few folders and is left alone: {}",
        sparse.err
    );
    let full = add(&fx, "full", &["--detach"]);
    assert!(
        full.err.contains("ready: demo starting"),
        "a full detached copy is made ready like a branch worktree: {}",
        full.err
    );
}

#[test]
fn ready_by_hand_makes_the_eager_entries_or_exactly_what_needs_names_and_ends_not_green() {
    let fx = Fixture::new();
    with_register(&fx);
    let _ = add(&fx, "w1", &[]);
    let path = fx.path("w1");
    let eager = fx.dev_in(&path, &["worktree", "ready"]);
    assert_eq!(
        eager.code, 1,
        "a setup that leaves nothing is a failure, never a pass: {}",
        eager.err
    );
    assert!(
        eager.err.contains("ready: demo starting") && !eager.err.contains("ready: later"),
        "{}",
        eager.err
    );
    let needed = fx.dev_in(&path, &["worktree", "ready", "--needs", "later"]);
    assert_eq!(needed.code, 1, "{}", needed.err);
    assert!(
        needed.err.contains("ready: later starting") && !needed.err.contains("ready: demo"),
        "{}",
        needed.err
    );
    let typo = fx.dev_in(&path, &["worktree", "ready", "--needs", "nope"]);
    assert_eq!(typo.code, 1);
    assert!(
        typo.err.contains("`nope` is not a prerequisite (known: demo, later)"),
        "{}",
        typo.err
    );
    // Control: a file the setup would have left makes it current, and nothing runs.
    std::fs::write(path.join("made.txt"), "x").unwrap();
    let current = fx.dev_in(&path, &["worktree", "ready"]);
    assert_eq!(current.code, 0, "{}", current.err);
    assert!(current.err.contains("ready: demo current"), "{}", current.err);
}

#[test]
fn ready_refuses_the_primary_checkout() {
    let fx = Fixture::new();
    with_register(&fx);
    let r = fx.dev(&["worktree", "ready"]);
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(r.err.contains("primary checkout"), "{}", r.err);
}

/// The set-up of a stopped command would go on waiting for a lock and then write into the worktree.
#[cfg(unix)]
#[test]
fn a_stop_signal_ends_ready_and_add_with_the_set_up_that_they_started() {
    let fx = Fixture::new();
    std::fs::create_dir_all(fx.primary.join("docs")).unwrap();
    let register = REGISTER.replacen("./dev --version", "npm run wait", 1);
    std::fs::write(fx.primary.join("docs/prerequisites.toml"), register).unwrap();
    fx.git(&fx.primary, &["add", "."]);
    fx.git(&fx.primary, &["commit", "-q", "-m", "register"]);
    fx.git(&fx.primary, &["push", "-q", "origin", "main"]);
    fx.git(&fx.primary, &["fetch", "-q", "origin"]);
    let bin = fx.root.join("npm-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let started = fx.root.join("started");
    StandIn::new(&bin, "npm")
        .answers(
            Actions::new()
                .writes_atomically(started.to_str().unwrap(), "{pid}")
                .sleeps(std::time::Duration::from_secs(50)),
        )
        .install()
        .unwrap();
    let stopped = |signal: &str, cwd: &std::path::Path, args: &[&str]| {
        let mut cmd = fx.cmd(cwd, args);
        cmd.path_first(&bin)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let child = cmd.spawn().unwrap();
        let setup: u32 = paddock_testkit::wait_for("the set-up to run", || std::fs::read_to_string(&started).ok()?.parse().ok());
        let setup = paddock_proc::ProcessId::of(setup).unwrap();
        let sent = paddock_testkit::TestCommand::new("kill")
            .args([signal, &child.id().to_string()])
            .output()
            .unwrap();
        assert!(sent.status.success());
        let out = child.wait_with_output().unwrap();
        assert_eq!(setup.presence(), paddock_proc::Presence::Gone, "{args:?} left its set-up behind");
        std::fs::remove_file(&started).unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).to_string())
    };
    // The worktree is made; only the set-up is missing, and that is said.
    let (code, said) = stopped(
        "-TERM",
        &fx.primary,
        &["worktree", "add", "w1", "--base", "origin/main", "--owner", "a:b"],
    );
    assert!(
        code == Some(130) && said.contains("ready: demo FAILED: `npm run wait` was stopped"),
        "{code:?} {said}"
    );
    let (code, said) = stopped("-HUP", &fx.path("w1"), &["worktree", "ready"]);
    assert!(
        code == Some(130) && said.contains("ready: demo FAILED: `npm run wait` was stopped"),
        "{code:?} {said}"
    );
}
