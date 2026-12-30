//! The command line contract: one JSON object with --json, stable exit codes, help and errors that name the next step.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use serde_json::Value;
use std::process::Command;

fn dev(args: &[&str]) -> (i32, String, String) {
    dev_in(None, args)
}

/// Runs `dev` in `dir` (the process's own folder when `None`): a test that reads a repository gives it one of its own.
fn dev_in(dir: Option<&std::path::Path>, args: &[&str]) -> (i32, String, String) {
    let mut cmd = crate::dev_bin::command();
    cmd.args(args);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn help_and_version_exit_zero() {
    for args in [&["--help"][..], &["ci", "slot", "--help"], &["--version"]] {
        let (code, out, _) = dev(args);
        assert_eq!(code, 0, "{args:?}");
        assert!(!out.is_empty());
    }
}

#[test]
fn a_wrong_command_line_is_usage_exit_2_and_json_mode_gets_one_error_object() {
    let (code, out, err) = dev(&["nonsense"]);
    assert_eq!(code, 2);
    assert!(out.is_empty() && err.contains("./dev --help"));
    let (code, out, _) = dev(&["--json", "ci", "slot", "acquire"]);
    assert_eq!(code, 2);
    let v: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(
        (v["ok"].clone(), v["exit"].clone(), v["kind"].clone()),
        (false.into(), 2.into(), "usage".into())
    );
    assert!(v["hint"].as_str().unwrap().contains("--help"));
}

#[test]
fn self_hash_prints_one_object_with_the_hash_and_the_compiler() {
    // A repository of its own (ER-14): the checkout may be a worktree whose .git names a path this machine lacks.
    let d = tempfile::tempdir().unwrap();
    let root = paddock_env::winpath::real(d.path()).unwrap();
    std::fs::create_dir_all(root.join("tools/paddock-dev")).unwrap();
    std::fs::write(root.join("tools/paddock-dev/inputs.txt"), "# x\ntools/paddock-dev\n").unwrap();
    crate::golden::git(&root, &["init", "-q", "-b", "main"]);
    crate::golden::git(&root, &["add", "-A"]);
    crate::golden::git(&root, &["commit", "-q", "-m", "base"]);
    let (code, out, err) = dev_in(Some(&root), &["--json", "self", "hash"]);
    assert_eq!(code, 0, "{err}");
    let v: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(v["ok"], true);
    assert!(v["hash"].as_str().is_some_and(|h| h.len() >= 40));
    assert!(v["compiler"].as_array().is_some_and(|c| c.len() == 2));
    assert!(v["inputs"].as_array().is_some_and(|c| c.iter().any(|p| p == "tools/paddock-dev")));
    let (code, out, _) = dev_in(Some(&root), &["self", "hash"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("hash "));
    // A value that is not Unicode is one all the same: the hash is another one, and a compiler named so is not the usual one.
    #[cfg(unix)]
    let odd: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(vec![b'-', 0xff]);
    #[cfg(windows)]
    let odd: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0x2D, 0xD800]);
    let with = |name: &str| {
        let mut cmd = crate::dev_bin::command();
        let out = cmd
            .args(["--json", "self", "hash"])
            .current_dir(&root)
            .env(name, &odd)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        (serde_json::from_slice::<Value>(&out.stdout).unwrap(), said)
    };
    let (flags, _) = with("RUSTFLAGS");
    assert!(flags["ok"] == true && flags["hash"] != v["hash"], "{flags}");
    assert_eq!(with("RUSTC").0["ok"], false);
    let (_, said) = with("CARGO_HOME");
    assert!(
        said.contains("CARGO_HOME is not valid Unicode") && said.contains("is not found"),
        "{said}"
    );
}

#[test]
fn self_hash_outside_a_repository_or_without_an_input_list_names_the_next_step() {
    let d = tempfile::tempdir().unwrap();
    let run = |dir: &std::path::Path| {
        let out = crate::dev_bin::command()
            .args(["self", "hash"])
            .current_dir(dir)
            .env("GIT_CEILING_DIRECTORIES", d.path().parent().unwrap())
            .output()
            .unwrap();
        (out.status.code().unwrap(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (code, err) = run(d.path());
    assert_eq!(code, 1);
    assert!(err.contains("Paddock repository"), "{err}");
    // A repository that is not Paddock's: no tools/paddock-dev/inputs.txt.
    #[expect(clippy::disallowed_methods, reason = "git on a repository of the test; the test waits for it")]
    let init = Command::new("git").args(["init", "-q"]).current_dir(d.path()).status().unwrap();
    assert!(init.success());
    let (code, err) = run(d.path());
    assert_eq!(code, 1);
    assert!(err.contains("inputs.txt"), "{err}");
}

#[test]
fn plan_refuses_json_mentions_since_run_in_its_usage_and_annotates_errors_in_a_workflow() {
    let (code, _, err) = dev(&["--json", "plan", "--all"]);
    assert_eq!(code, 2);
    assert!(err.contains("no --json mode"), "{err}");
    let out = crate::dev_bin::command()
        .args(["plan", "--nope"])
        .env("GITHUB_ACTIONS", "true")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        err.contains("::error::dev plan: unknown option --nope") && err.contains("--since-run"),
        "{err}"
    );
}

/// ADR 0098 WP-4: everything `--trial` can refuse is refused before the scratch clone is made and before `trial/<branch>` is
/// pushed (the scratch folder stays empty, so no git ran at all).
#[test]
fn a_trial_with_bad_arguments_is_refused_before_anything_is_cloned_or_pushed() {
    let scratch = tempfile::tempdir().unwrap();
    let run = |extra: &[&str]| {
        let mut cmd = crate::dev_bin::command();
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        cmd.args(["ci", "dispatch", "ci.yml", "--trial", "feat/x", "--root"])
            .arg(&repo)
            .args(extra)
            .env("GITEA_TOKEN", "not-a-real-token")
            .env("PADDOCK_TRIAL_DIR", scratch.path())
            .current_dir(scratch.path());
        let out = cmd.output().unwrap();
        (out.status.code().unwrap(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    for (extra, word) in [
        (&["--max", "soon"][..], "duration"),
        (&["--max", "30m", "--input", "novalue"], "key=value"),
        (&["--max", "0s"], "out of range"),
    ] {
        let (code, err) = run(extra);
        assert_eq!(code, 2, "{extra:?}: {err}");
        assert!(err.contains(word), "{extra:?}: {err}");
    }
    let mut cmd = crate::dev_bin::command();
    cmd.args(["ci", "dispatch", "ci.yml", "--trial", "bad branch;x", "--max", "30m"])
        .env("GITEA_TOKEN", "not-a-real-token")
        .env("PADDOCK_TRIAL_DIR", scratch.path());
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(
        std::fs::read_dir(scratch.path()).unwrap().count(),
        0,
        "a clone was made before the arguments were checked"
    );
}

/// `self sweep-holds` removes the holds of runs that are gone and answers in one line (the line `./dev`'s prune reads).
#[test]
fn self_sweep_holds_removes_a_dead_runs_hold_keeps_the_unreadable_and_answers_in_one_line() {
    let home = tempfile::tempdir().unwrap();
    let held = home.path().join("held");
    std::fs::create_dir_all(&held).unwrap();
    let dead = paddock_testkit::process::NOBODY;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let ns = paddock_dev::tool_cache::own_namespace();
    let stale = held.join(format!("paddock-dev-{dead}-{nanos:x}.{ns}"));
    let own = held.join(format!("throttle-{}-{nanos:x}.{ns}", std::process::id()));
    // A dead pid of another namespace, young: kept, counted apart.
    let foreign = held.join(format!("paddock-dev-{dead}-{nanos:x}.{ns}f"));
    for f in [&stale, &own, &foreign, &held.join("notes.txt")] {
        std::fs::write(f, "").unwrap();
    }
    let mut cmd = crate::dev_bin::command();
    cmd.args(["self", "sweep-holds"]).env("PADDOCK_DEV_HOME", home.path());
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    // Where the machine's id cannot be read (always on Windows) it is `0`: every hold is foreign and none is judged by pid, which is the
    // rule too. Where it can be read, the dead run's hold goes and the other namespace's young hold stays.
    let readable = ns != "0";
    let (line, gone) = if readable {
        ("swept 1 1 1\n", true)
    } else {
        ("swept 0 1 3\n", false)
    };
    assert_eq!(String::from_utf8_lossy(&out.stdout), line, "one line: removed, unverified, foreign");
    assert_eq!(
        !stale.try_exists().unwrap(),
        gone,
        "the dead run's hold goes only when its namespace is this machine's"
    );
    assert!(foreign.try_exists().unwrap(), "a young hold of another namespace stays");
    assert!(own.try_exists().unwrap(), "a live run's hold stays (the test's own process)");
    assert!(held.join("notes.txt").try_exists().unwrap(), "an unreadable name stays");
}

/// Without a token nothing is known of the runs. The answer is "not measured" (6) and names what is missing.
#[test]
fn a_reader_of_runs_without_a_token_names_it() {
    let sha = "a".repeat(40);
    for args in [
        &["ci", "verdict", "--workflow", "ci.yml", "--sha", &sha][..],
        &["ci", "fix-items", "--workflow", "ci.yml", "--sha", &sha],
        &["ci", "trial-verdict", "--branch", "feat/x", "--member-sha", &sha],
    ] {
        let out = crate::dev_bin::command().args(args).env_remove("GITEA_TOKEN").output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(6), "{args:?}: {said}");
        assert!(
            said.contains("GITEA_TOKEN is not set, so the runs cannot be read"),
            "{args:?}: {said}"
        );
    }
}

/// Which run asks is not known: a finished run could be this one, so nothing is reused and the reason is said. No server is asked for it.
#[test]
fn a_run_number_that_cannot_be_read_reuses_nothing() {
    let sha = "a".repeat(40);
    let args = [
        "ci",
        "reuse",
        "--workflow",
        "ci.yml",
        "--sha",
        &sha,
        "--server",
        "http://127.0.0.1:9",
    ];
    let mut cmd = crate::dev_bin::command();
    cmd.args(args).env_remove("GITHUB_OUTPUT").env_remove("GITHUB_STEP_SUMMARY");
    let out = cmd
        .env("GITEA_TOKEN", "not-a-real-token")
        .env("GITHUB_RUN_ID", "8x")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains("reuse=false"), "{said}");
    assert!(said.contains("GITHUB_RUN_ID is \"8x\", no run number"), "{said}");
}

/// Started in a folder below the top, the markers of the whole checkout are read.
#[test]
fn the_markers_of_the_whole_checkout_are_read_from_a_folder_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let made = paddock_testkit::TestCommand::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    for scanned in paddock_dev::ci_runs::report_only::SCAN {
        std::fs::create_dir_all(dir.path().join(scanned)).unwrap();
    }
    let below = dir.path().join("tools/paddock-dev/src");
    std::fs::write(
        below.join("x.rs"),
        "// report-only: since 2020-01-01 until 2020-01-05 -- a test marker\nconst MODE: u8 = 0;\n",
    )
    .unwrap();
    let mut cmd = crate::dev_bin::command();
    let out = cmd.args(["ci", "fix-items", "--markers"]).current_dir(&below).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(
        said.contains("1 report-only marker(s) in 1 files") && said.contains("1 past their end"),
        "{said}"
    );
}

/// A shell whose folder was deleted: a command that reads the checkout there says so, and never answers for another folder.
#[cfg(unix)]
#[test]
fn a_command_in_a_folder_that_is_gone_says_so() {
    let scratch = tempfile::tempdir().unwrap();
    let sha = "a".repeat(40);
    for args in [
        &["ci", "verdict", "--workflow", "ci.yml", "--sha", &sha][..],
        &["ci", "scope", "--workflow", "ci.yml", "--app", "dyno", "--full", "true"],
        &["ci", "fix-items", "--markers"],
        &["runs", "why", "1"],
    ] {
        let gone = scratch.path().join("gone");
        std::fs::create_dir(&gone).unwrap();
        let mut cmd = paddock_testkit::TestCommand::new("sh");
        crate::dev_bin::harden(&mut cmd);
        cmd.args(["-c", "rmdir \"$PWD\" && exec \"$@\"", "sh"])
            .arg(crate::dev_bin::PATH)
            .args(args)
            // `runs why` asks for a token first; nothing is asked of a server, because the folder comes next.
            .env("GITEA_TOKEN", "not-a-real-token")
            .current_dir(&gone);
        let out = cmd.output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr).to_lowercase();
        assert!(!out.status.success() && said.contains("current folder"), "{args:?}: {said}");
    }
}
