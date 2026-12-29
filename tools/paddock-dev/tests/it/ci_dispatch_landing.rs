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

/// A server whose answer to a dispatch is a proxy's "bad gateway": the run may have started. The number of dispatches it got.
fn loses_the_answer(listener: std::net::TcpListener, sent: std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{BufRead, BufReader, Read, Write};
    for stream in listener.incoming().map_while(Result::ok) {
        let mut from = BufReader::new(stream);
        let (mut first, mut length) = (String::new(), 0);
        from.read_line(&mut first).unwrap();
        loop {
            let mut line = String::new();
            if from.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
                break;
            }
            if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                length = n.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        from.read_exact(&mut body).unwrap();
        let (status, text) = if first.starts_with("POST") {
            sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            ("502 Bad Gateway", "")
        } else {
            ("200 OK", r#"{"status":"pass","workflow_runs":[],"total_count":0}"#)
        };
        let answer = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        );
        from.into_inner().write_all(answer.as_bytes()).unwrap();
    }
}

/// `./dev land` decides on this code, so it is the command itself that has to end with it.
#[test]
fn a_dispatch_whose_answer_got_lost_has_an_exit_code_of_its_own() {
    use paddock_cli::Exit;
    let clone = tempfile::tempdir().unwrap();
    git(clone.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(clone.path().join(".gitea/workflows")).unwrap();
    // Without a `dispatch_id` there is nothing to look for, so the test need not wait for a search to end.
    let workflow = "on:\n  workflow_dispatch:\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo\n";
    std::fs::write(clone.path().join(".gitea/workflows/one.yml"), workflow).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let sent = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = sent.clone();
    std::thread::spawn(move || loses_the_answer(listener, seen));
    let dispatch = |max: &str| {
        let out = crate::dev_bin::command()
            .args(["ci", "dispatch", "one.yml", "--ref", "v1", "--max", max, "--server", &server])
            .current_dir(clone.path())
            .env("GITEA_TOKEN", "none")
            .env("PADDOCK_TRAIN_CI_LOCK_ROOT", clone.path().join("reservation"))
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.code(), said, sent.load(std::sync::atomic::Ordering::SeqCst))
    };
    let (code, said, sent) = dispatch("30s");
    assert_eq!((code, sent), (Some(Exit::Failure.code()), 0), "too little time is left: {said}");
    let (code, said, sent) = dispatch("5m");
    assert_eq!((code, sent), (Some(Exit::PerhapsDone.code()), 1), "{said}");
    assert!(said.contains("Do not dispatch again"), "{said}");
}
