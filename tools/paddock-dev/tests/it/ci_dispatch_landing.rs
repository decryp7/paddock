//! `./dev ci dispatch --landing` with the real binary: no run for a branch to which `./dev land` would still add a commit (roadmap 1881).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::TestCommand;
use std::path::Path;

fn git(dir: &Path, args: &[&str]) {
    let who = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
    let out = TestCommand::new("git").args(who).args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// The exit code and all that it printed. The server's name resolves nowhere, and the clone has no workflow, so nothing is ever dispatched.
fn dispatch(dir: &Path, workflow: &str, branch: &str, more: &[&str]) -> (Option<i32>, String) {
    let server = "http://gitea.invalid";
    let out = crate::dev_bin::command()
        .args([
            "ci",
            "dispatch",
            workflow,
            "--ref",
            branch,
            "--landing",
            "--max",
            "1s",
            "--server",
            server,
        ])
        .args(more)
        .current_dir(dir)
        .env("GITEA_TOKEN", "none")
        .output()
        .unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code(), said)
}

#[test]
fn a_run_that_would_count_for_nothing_is_refused_with_the_command_that_starts_the_right_one() {
    let scratch = tempfile::tempdir().unwrap();
    let (origin, clone) = (scratch.path().join("origin.git"), scratch.path().join("clone"));
    git(scratch.path(), &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(scratch.path(), &["init", "-q", "-b", "main", clone.to_str().unwrap()]);
    git(&clone, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&clone, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&clone, &["branch", "fix/behind"]);
    git(&clone, &["commit", "-q", "--allow-empty", "-m", "two"]);
    git(&clone, &["branch", "fix/ready"]);
    git(&clone, &["push", "-q", "origin", "--all"]);

    let (code, said) = dispatch(&clone, "ci.yml", "fix/behind", &[]);
    assert_eq!(code, Some(4), "{said}");
    assert!(
        said.contains("a merge of main") && said.contains("Run `./dev land fix/behind`"),
        "{said}"
    );
    // Not on origin: not known, and that is no yes.
    let (code, said) = dispatch(&clone, "ci.yml", "fix/nowhere", &[]);
    assert_eq!(code, Some(6), "{said}");
    assert!(said.contains("is not known: origin has no refs/heads/fix/nowhere"), "{said}");
    // A branch that lands as it is goes on to the next question, which is the workflow (this clone has none).
    // So does one that was made ready for a main that has moved since: that is what `./dev land` asks with `--main`.
    let older = ["--main", "main~1"];
    for (branch, more) in [("fix/ready", &[][..]), ("fix/behind", &older[..])] {
        let (_, said) = dispatch(&clone, "other.yml", branch, more);
        assert!(
            said.contains("other.yml") && !said.contains("would still add") && !said.contains("is not known"),
            "{branch}: {said}"
        );
    }
}
