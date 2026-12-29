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
            "2m",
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

/// A server that takes the dispatch with the status `answers`, and from then on refuses the list of the runs. The number of dispatches it got.
fn a_run_nobody_sees(listener: std::net::TcpListener, answers: &'static str, sent: std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::atomic::Ordering::SeqCst;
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
            sent.fetch_add(1, SeqCst);
            (answers, "")
        } else if first.contains("/actions/runs") && sent.load(SeqCst) > 0 {
            ("403 Forbidden", "{}")
        } else {
            ("200 OK", r#"{"status":"pass","workflow_runs":[],"total_count":0}"#)
        };
        // A 204 has no body and says no length.
        let length = if status.starts_with("204") {
            String::new()
        } else {
            format!("Content-Length: {}\r\n", text.len())
        };
        let answer = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{length}Connection: close\r\n\r\n{text}");
        from.into_inner().write_all(answer.as_bytes()).unwrap();
    }
}

/// `./dev land` decides on this code, so it is the command itself that has to end with it, in both places: `ci.yml` takes a `dispatch_id`, so
/// its run is looked for. Without one there is nothing to look for, and only a lost answer leaves it open.
#[test]
fn a_dispatch_whose_run_nobody_has_seen_has_an_exit_code_of_its_own() {
    use paddock_cli::Exit;
    let clone = tempfile::tempdir().unwrap();
    git(clone.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(clone.path().join(".gitea/workflows")).unwrap();
    let write = |name: &str, inputs: &str| {
        let text = format!("on:\n  workflow_dispatch:\n{inputs}jobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo\n");
        std::fs::write(clone.path().join(".gitea/workflows").join(name), text).unwrap();
    };
    write("with-id.yml", "    inputs:\n      dispatch_id:\n        type: string\n");
    write("without.yml", "");
    let dispatch = |workflow: &str, max: &str, answers: &'static str| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let sent = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = sent.clone();
        std::thread::spawn(move || a_run_nobody_sees(listener, answers, seen));
        let out = crate::dev_bin::command()
            .args(["ci", "dispatch", workflow, "--ref", "v1", "--max", max, "--server", &server])
            .current_dir(clone.path())
            .env("GITEA_TOKEN", "none")
            .env("PADDOCK_TRAIN_CI_LOCK_ROOT", clone.path().join("reservation"))
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.code(), said, sent.load(std::sync::atomic::Ordering::SeqCst))
    };
    for (workflow, answers) in [("with-id.yml", "204 No Content"), ("without.yml", "502 Bad Gateway")] {
        let (code, said, sent) = dispatch(workflow, "5m", answers);
        assert_eq!((code, sent), (Some(Exit::PerhapsDone.code()), 1), "{workflow}: {said}");
        assert!(said.contains("Do not dispatch again"), "{workflow}: {said}");
    }
    let (code, said, sent) = dispatch("with-id.yml", "1m", "204 No Content");
    assert_eq!((code, sent), (Some(Exit::Usage.code()), 0), "no time to find a run: {said}");
}
