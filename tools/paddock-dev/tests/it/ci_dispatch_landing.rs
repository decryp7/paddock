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

/// A server that answers each request with the status and the text that `answer` gives for its first line and its body.
pub fn serve<T: AsRef<str>>(listener: std::net::TcpListener, answer: impl Fn(&str, &str) -> (&'static str, T)) {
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
        let (status, text) = answer(&first, &String::from_utf8_lossy(&body));
        let text = text.as_ref();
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

/// What a healthy server says that has no run.
const NO_RUNS: (&str, &str) = ("200 OK", r#"{"status":"pass","workflow_runs":[],"total_count":0}"#);

/// A server that takes the dispatch with the status `answers`, and from then on refuses the list of the runs. The number of dispatches it got.
fn a_run_nobody_sees(listener: std::net::TcpListener, answers: &'static str, sent: std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::Ordering::SeqCst;
    serve(listener, |first, _| {
        if first.starts_with("POST") {
            sent.fetch_add(1, SeqCst);
            (answers, "")
        } else if first.contains("/actions/runs") && sent.load(SeqCst) > 0 {
            ("403 Forbidden", "{}")
        } else {
            NO_RUNS
        }
    });
}

/// The queue is the only wait before a trial is pushed (decision 390). While another trial stands before it, the command asks nothing of
/// the repository on the server, so nothing can have been pushed. Control: when that trial is gone, it goes on to the repository.
#[test]
fn a_trial_behind_another_one_pushes_nothing_until_it_has_its_turn() {
    use paddock_dev::ci_runs::dispatch_queue::{Line, Queue};
    use std::io::{BufRead, BufReader, Read};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let scratch = tempfile::tempdir().unwrap();
    let (clone, queue, trials) = (
        scratch.path().join("clone"),
        scratch.path().join("queue"),
        scratch.path().join("trials"),
    );
    git(scratch.path(), &["init", "-q", "-b", "main", clone.to_str().unwrap()]);
    std::fs::create_dir_all(clone.join(".gitea/workflows")).unwrap();
    let text = "on:\n  workflow_dispatch:\n    inputs:\n      base:\n        type: string\n      dispatch_id:\n        type: string\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo\n";
    std::fs::write(clone.join(".gitea/workflows/ci.yml"), text).unwrap();
    // This test holds the ticket, so its holder is alive.
    let me = paddock_proc::ProcessId::of(std::process::id()).unwrap();
    let before = Queue::new(Line::Trials, queue.clone()).join("fix/first", 1, me).unwrap();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let counts = asked.clone();
    std::thread::spawn(move || {
        serve(listener, |first, _| {
            if first.contains(".git/") {
                counts.fetch_add(1, SeqCst);
                ("404 Not Found", "")
            } else {
                NO_RUNS
            }
        });
    });
    let mut child = crate::dev_bin::command()
        .args(["ci", "dispatch", "ci.yml", "--trial", "fix/second", "--onto", "origin/main"])
        .args([
            "--max",
            "2m",
            "--interval",
            "1s",
            "--repo",
            "t/r",
            "--server",
            &server,
            "--trial-dir",
        ])
        .arg(&trials)
        .current_dir(&clone)
        .env("GITEA_TOKEN", "none")
        .env("PADDOCK_CI_QUEUE_ROOT", &queue)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = BufReader::new(child.stderr.take().unwrap());
    let mut log = String::new();
    while !log.contains("waits behind: trial fix_first") {
        assert!(
            said.read_line(&mut log).unwrap() > 0,
            "it ended without a word about the queue: {log}"
        );
    }
    assert_eq!(asked.load(SeqCst), 0, "{log}");
    assert!(
        matches!(paddock_env::there(trials.metadata()), paddock_env::There::No),
        "the clone that pushes was made already: {log}"
    );
    drop(before);
    said.read_to_string(&mut log).unwrap();
    assert!(!child.wait().unwrap().success(), "this server has no repository: {log}");
    assert!(log.contains("fix/second has its turn"), "{log}");
    assert!(asked.load(SeqCst) > 0, "{log}");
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

/// The command itself hands on which run of the branch failed last, so that its failed tests go first (roadmap 1994).
#[test]
fn a_new_run_is_sent_with_the_number_of_the_run_that_failed_last() {
    use std::sync::{Arc, Mutex};
    let clone = tempfile::tempdir().unwrap();
    git(clone.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(clone.path().join(".gitea/workflows")).unwrap();
    let text = "on:\n  workflow_dispatch:\n    inputs:\n      dispatch_id:\n        type: string\n      failed_first:\n        type: string\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo\n";
    std::fs::write(clone.path().join(".gitea/workflows/ci.yml"), text).unwrap();
    for (ended, want) in [("failure", Some("7")), ("success", None)] {
        let run = serde_json::json!({"id": 7, "path": "ci.yml@refs/heads/fix/x", "head_branch": "fix/x", "status": "completed", "conclusion": ended, "event": "workflow_dispatch"});
        let runs = serde_json::json!({"workflow_runs": [run], "total_count": 1}).to_string();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let sent = Arc::new(Mutex::new(Vec::<String>::new()));
        let bodies = sent.clone();
        std::thread::spawn(move || {
            serve(listener, |first, body| {
                if first.starts_with("POST") {
                    bodies.lock().unwrap().push(body.to_string());
                    ("204 No Content", String::new())
                } else if !bodies.lock().unwrap().is_empty() {
                    ("403 Forbidden", "{}".to_string())
                } else if first.contains("branch=fix/x") || first.contains("branch=fix%2Fx") {
                    ("200 OK", runs.clone())
                } else {
                    (NO_RUNS.0, NO_RUNS.1.to_string())
                }
            });
        });
        let out = crate::dev_bin::command()
            .args(["ci", "dispatch", "ci.yml", "--ref", "fix/x", "--max", "5m", "--server", &server])
            .current_dir(clone.path())
            .env("GITEA_TOKEN", "none")
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let sent = sent.lock().unwrap().clone();
        let [body] = &sent[..] else { panic!("{sent:?}: {said}") };
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(body["inputs"]["failed_first"].as_str(), want, "{ended}: {body} {said}");
        assert_eq!(said.contains("its failed tests run first"), want.is_some(), "{said}");
    }
}
