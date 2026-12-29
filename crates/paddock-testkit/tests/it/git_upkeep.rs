//! What every git of a test is told: no signing, and no tidying up in the background (roadmap 1886). `git commit`, `fetch` and the side that receives a push leave
//! `git maintenance run --auto --detach` behind; it took folders of a template away while a test copied it (docs/lessons.md, 2026-12-29).

use paddock_testkit::git_fixture::{copy_tree, lf_only, template_in};
use std::path::Path;
use std::process::Command;

/// How many settings the root `.cargo/config.toml` gives every test. Without it git reads none of them.
const FROM_CARGO: &str = "GIT_CONFIG_COUNT";

/// Plain git, as a test starts it that uses nothing of the kit.
#[expect(
    clippy::disallowed_methods,
    reason = "the git of a test that doesn't know the kit; the test waits for it"
)]
fn git(at: &Path) -> Command {
    let mut git = Command::new("git");
    git.arg("-C").arg(at).args([
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.invalid",
        "-c",
        "commit.gpgsign=false",
    ]);
    git
}

/// What the command prints.
fn says(git: &mut Command) -> String {
    let out = git.output().unwrap();
    assert!(
        out.status.success(),
        "{git:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Whether the command starts git's upkeep, itself or on the side that it pushes to. git's own trace says it.
fn starts_upkeep(git: &mut Command) -> bool {
    let d = paddock_testkit::tempdir();
    let trace = d.path().join("trace");
    says(git.env("GIT_TRACE", &trace));
    let trace = std::fs::read_to_string(&trace).unwrap();
    assert!(trace.contains("built-in: git"), "a trace: {trace}");
    trace.contains("maintenance run")
}

const COMMIT: [&str; 5] = ["commit", "-q", "--allow-empty", "-m", "one"];

/// Upkeep that is on, and over when git is.
const ON: [&str; 4] = [
    "-c",
    "maintenance.auto=true",
    "-c",
    "maintenance.autoDetach=false",
];

/// Without the lines in `.cargo/config.toml` this is red.
#[test]
fn a_repository_without_a_template_gets_no_upkeep() {
    let d = paddock_testkit::tempdir();
    says(git(d.path()).args(["init", "-q"]));
    assert_eq!(
        says(git(d.path()).args(["config", "maintenance.auto"])),
        "false"
    );
    assert_eq!(says(git(d.path()).args(["config", "gc.auto"])), "0");
    assert!(!starts_upkeep(git(d.path()).args(COMMIT)));
    // The control: where it is on, the trace shows it.
    assert!(starts_upkeep(git(d.path()).args(ON).args(COMMIT)));
}

/// The settings stand in the repository itself. So they hold also for a git that didn't get them from cargo, and on the side that receives a
/// push, from which git takes them away. Without them in `REPO_CONFIG` this is red.
#[test]
fn a_repository_of_a_template_gets_no_upkeep_from_any_git() {
    let root = paddock_testkit::tempdir();
    let made = template_in(root.path(), "upkeep", "one", |d, _| {
        says(git(d).args(["init", "-q", "-b", "main", "work"]));
        says(git(d).args(["init", "-q", "--bare", "origin.git"]));
        lf_only(&d.join("work"));
    });
    let copy = paddock_testkit::tempdir();
    copy_tree(&made, copy.path());
    let (work, origin) = (copy.path().join("work"), copy.path().join("origin.git"));
    let alone = |at: &Path| {
        let mut git = git(at);
        git.env_remove(FROM_CARGO);
        git
    };
    for at in [&work, &origin] {
        assert_eq!(
            says(alone(at).args(["config", "maintenance.auto"])),
            "false",
            "{}",
            at.display()
        );
    }
    assert!(!starts_upkeep(alone(&work).args(COMMIT)));
    assert!(!starts_upkeep(
        git(&work).args(["push", "-q"]).arg(&origin).arg("main")
    ));
    // The control: the trace shows the side that receives a push, and only its own file counts there.
    says(alone(&origin).args(["config", "maintenance.auto", "true"]));
    says(alone(&origin).args(["config", "maintenance.autoDetach", "false"]));
    assert!(starts_upkeep(
        git(&work)
            .args(["push", "-q"])
            .arg(&origin)
            .arg("main:other")
    ));
}

/// Without the lines in `.cargo/config.toml` this is red: a person who signs their commits and merges only forwards could not run the tests.
#[test]
fn a_persons_own_settings_stop_no_commit_tag_or_merge_of_a_test() {
    let d = paddock_testkit::tempdir();
    let (home, work) = (d.path().join("home"), d.path().join("work"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let theirs = "[user]\n\tname = t\n\temail = t@example.invalid\n[commit]\n\tgpgSign = true\n[tag]\n\tgpgSign = true\n[gpg]\n\tprogram = no-such-gpg\n[merge]\n\tff = only\n";
    std::fs::write(home.join(".gitconfig"), theirs).unwrap();
    // Whether that person's git could do it, with what cargo gives a test or without.
    let could = |cargo: bool, args: &[&str]| {
        #[expect(
            clippy::disallowed_methods,
            reason = "the git of a test that doesn't know the kit; the test waits for it"
        )]
        let mut git = Command::new("git");
        git.arg("-C").arg(&work).args(args);
        git.env("HOME", &home).env_remove("XDG_CONFIG_HOME");
        if !cargo {
            git.env_remove(FROM_CARGO);
        }
        git.output().unwrap().status.success()
    };
    let commit = ["commit", "-q", "--allow-empty", "-m", "one"];
    let tag = ["tag", "-a", "-m", "one", "v1"];
    let merge = ["merge", "-q", "--no-edit", "side"];
    assert!(could(true, &["init", "-q", "-b", "main"]) && could(true, &commit));
    assert!(could(true, &["checkout", "-q", "-b", "side"]) && could(true, &commit));
    assert!(could(true, &["checkout", "-q", "main"]));
    assert!(could(true, &["commit", "-q", "--allow-empty", "-m", "two"]));
    for args in [&commit[..], &tag, &merge] {
        assert!(!could(false, args), "the control: {args:?}");
        assert!(could(true, args), "{args:?}");
    }
}
