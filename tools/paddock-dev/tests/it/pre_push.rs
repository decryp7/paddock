//! `dev check --pre-push` as a real process on this repository's tree, with fake `cargo` and no `cargo-xwin` on PATH (ER-14: no
//! real lint runs): the same gates as CI for a change to `crates/`, the exit codes, and one line per failure with its next step.
// windows-twin: none: the tests start `./dev`'s unix paths and PATH with `:`; the planner and gate table are unit-tested on every OS in src/pre_push
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::{Actions, Case, Exec, StandIn, TestCommand};
use std::path::Path;

const CHANGE: &str = "crates/paddock-proc/src/lib.rs";

/// A folder with a `cargo` that lets `metadata` through to the real one (the planner reads the graph with it) and answers every
/// other call as `answer` says; the PATH of the run is that folder plus the system's, which has no cargo-xwin and no docker.
fn fake_bin(dir: &Path, answer: Actions) -> String {
    // conformance: test-env — only the path of the real cargo is given to the stand-in; no process starts here
    let real = std::env::var("CARGO").unwrap();
    let real_dir = Path::new(&real).parent().unwrap().display().to_string();
    StandIn::new(dir, "cargo")
        .answers(answer)
        .when(
            &Case::new().args_start_with(&["metadata"]),
            Actions::new()
                .execs(&Exec::program(&real).env("PATH", &format!("{}:{{env:PATH}}", real_dir.replace('{', "{{").replace('}', "}}")))),
        )
        .install()
        .unwrap();
    format!("{}:/usr/bin:/bin", dir.display())
}

/// The state folder of a run whose `PATH` starts with the test's own folder `path`.
fn state_of(path: &str) -> String {
    path.split(':').next().unwrap_or("/nonexistent").to_string() + "/state"
}

/// The dev-targets folder of such a run.
fn dev_targets_of(path: &str) -> String {
    path.split(':').next().unwrap_or("/nonexistent").to_string() + "/dev-targets"
}

fn dev(path: &str, args: &[&str]) -> (i32, String, String) {
    dev_in(path, args, None)
}

/// [`dev`], where `folder` is the build folder that the caller names. Without one it depends on the checkout: a worktree has its own, and the
/// main checkout, as CI's, names none.
fn dev_in(path: &str, args: &[&str], folder: Option<&Path>) -> (i32, String, String) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = crate::dev_bin::command()
        .args(["check", "--pre-push", "--base", "HEAD", "--files", CHANGE])
        .args(args)
        .current_dir(root)
        .env("PATH", path)
        // ER-47 named clearing, with a reason: the planner reads the caller's CARGO_TARGET_DIR to place the build folder, which adds
        // `--config build.target-dir=...` to every cargo row, while these tests assert CI's exact command lines. The result of a test
        // must not depend on the build folder the agent that runs it exports.
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .envs(folder.map(|dir| ("CARGO_TARGET_DIR", dir)))
        // What `run` keeps goes into the test's own folder.
        .env("PADDOCK_DEV_TARGETS", dev_targets_of(path))
        // Its own state folder (logs, history, build-folder locks): the repository's is shared by every worktree and held by real gates,
        // and a test that took a lock there waited for them for 900 s (train aa member 6, 2026-11-28; ER-14, ER-51).
        .env("PADDOCK_PREPUSH_STATE", state_of(path))
        // An empty cache, never the user's.
        .env(
            "PADDOCK_DEV_HOME",
            path.split(':').next().unwrap_or("/nonexistent").to_string() + "/home",
        )
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn tree_the_dry_run_lists_the_gates_ci_runs_for_a_crates_change_and_why_others_are_left_out() {
    let d = tempfile::tempdir().unwrap();
    let path = fake_bin(d.path(), Actions::new());
    let (code, out, err) = dev(&path, &["--dry-run"]);
    assert_eq!(code, 0, "{err}{out}");
    for want in [
        "run   fmt crates",
        "run   lockfile crates",
        "run   clippy crates",
        "run   clippy-windows crates",
        "skip  commit-lint",
        // Conformance is in every plan (fix/lint-no-fixed-test-waits, b013e1142).
        "run   conformance",
    ] {
        assert!(out.contains(want), "{want} missing:\n{out}");
    }
    let clippy = out.lines().find(|l| l.contains("cargo clippy ")).unwrap_or_else(|| panic!("{out}"));
    // A worktree's own build folder stands in between ([`dev_in`]).
    assert!(
        clippy.ends_with(" --workspace --all-targets --all-features --locked -- -D warnings"),
        "{out}"
    );
}

/// The gates-register row runs on every push (ER-41), including one that changes only a file C100 reads through its own globs.
#[test]
fn tree_the_gates_check_is_planned_for_a_crates_change_and_for_an_app_contract_change() {
    let d = tempfile::tempdir().unwrap();
    let path = fake_bin(d.path(), Actions::new());
    for files in [CHANGE, "apps/dyno/paddock.ci.json"] {
        let (code, out, err) = dev(&path, &["--dry-run", "--files", files]);
        assert_eq!(code, 0, "{err}{out}");
        assert!(out.contains("run   gates-register"), "{files}: {out}");
    }
}

#[test]
fn tree_a_failing_fmt_is_exit_5_with_one_error_line_and_the_rerun_command() {
    let d = tempfile::tempdir().unwrap();
    let path = fake_bin(d.path(), Actions::new().stderr("Diff in lib.rs").exit(1));
    let (code, out, err) = dev(&path, &["--only", "fmt"]);
    assert_eq!(code, 5, "{err}{out}");
    let line = out
        .lines()
        .find(|l| l.contains("::error::fmt crates"))
        .unwrap_or_else(|| panic!("{out}"));
    assert!(
        line.contains("(exit 1)") && line.contains("Next step:") && line.contains("Re-run alone: cd crates && cargo fmt --all --check"),
        "{line}"
    );
    assert!(out.contains("Diff in lib.rs") && out.contains("do not push"), "{out}");
}

#[test]
fn tree_without_xwin_the_windows_lint_is_not_measured_exit_6_never_a_pass() {
    let d = tempfile::tempdir().unwrap();
    let path = fake_bin(d.path(), Actions::new());
    let (code, out, err) = dev(&path, &["--only", "clippy-windows"]);
    assert_eq!(code, 6, "{err}{out}");
    assert!(
        out.contains("NOT MEASURED  clippy-windows crates") && out.contains("cargo install cargo-xwin"),
        "{out}"
    );
    assert!(!out.contains("ok   "), "nothing passed: {out}");
}

#[test]
fn tree_everything_that_runs_green_is_exit_0() {
    let d = tempfile::tempdir().unwrap();
    let path = fake_bin(d.path(), Actions::new());
    let (code, out, err) = dev(&path, &["--only", "fmt,clippy"]);
    assert_eq!(code, 0, "{err}{out}");
    assert!(
        out.contains("ok            fmt crates") && out.contains("ok            clippy crates"),
        "{out}"
    );
}

/// ER-14, ER-51: a run keeps its logs and its build-folder lock in the folder the test gave it. The repository's own state folder is
/// shared by every worktree, and a lock taken there waits for the real gates that hold it (train aa member 6: 900 s, no CPU).
#[test]
fn tree_a_run_takes_its_build_folder_lock_in_the_state_folder_it_was_given() {
    let d = tempfile::tempdir().unwrap();
    let path = fake_bin(d.path(), Actions::new());
    let (code, out, err) = dev(&path, &["--only", "fmt,clippy"]);
    assert_eq!(code, 0, "{err}{out}");
    let state = std::path::PathBuf::from(state_of(&path));
    let locks: Vec<_> = std::fs::read_dir(state.join("build-locks"))
        .unwrap_or_else(|e| panic!("no lock folder in the given state folder {}: {e}\n{out}", state.display()))
        .flatten()
        .collect();
    assert!(!locks.is_empty(), "the clippy row took no build-folder lock in {}", state.display());
    assert!(
        paddock_testkit::path::is_dir(state.join("logs")),
        "no gate logs in {}",
        state.display()
    );
}

/// A compile goes through this program's own `run`, which nobody has to install: the row passes and its run log is there, with the command,
/// what it printed and how it ended.
#[test]
fn tree_a_compile_row_goes_through_the_programs_own_run_and_leaves_a_run_log() {
    let d = tempfile::tempdir().unwrap();
    let path = fake_bin(d.path(), Actions::new().stdout("compiled by the fake\n"));
    let (code, out, err) = dev(&path, &["--only", "clippy"]);
    assert_eq!(code, 0, "{err}{out}");
    let runs = std::path::PathBuf::from(dev_targets_of(&path)).join("runs");
    let mut logs = Vec::new();
    for step in std::fs::read_dir(&runs)
        .unwrap_or_else(|e| panic!("{}: {e}\n{out}", runs.display()))
        .flatten()
    {
        for f in std::fs::read_dir(step.path()).into_iter().flatten().flatten() {
            if f.path().extension().is_some_and(|x| x == "log") {
                logs.push(std::fs::read_to_string(f.path()).unwrap());
            }
        }
    }
    let ended = |l: &&String| l.contains("compiled by the fake") && l.trim_end().lines().last().is_some_and(|l| l.contains("run-end"));
    assert!(logs.iter().any(|l| ended(&l)), "{logs:?}");
}

/// Every name a run of `./dev` started by a test may carry (ADR 0100): what the process builder lists, plus this file's own
/// named additions (`PADDOCK_DEV_HOME`, `PADDOCK_DEV_TARGETS`, `ENGINEERING_RULES`, and the sccache switch every
/// started `./dev` carries through `dev_bin::command`) and what `dev` itself sets for its gates (`CARGO_BUILD_JOBS`).
fn listed(name: &str) -> bool {
    const NAMED: &[&str] = &[
        crate::dev_bin::OFF.0,
        "PADDOCK_DEV_HOME",
        "PADDOCK_PREPUSH_STATE",
        "PADDOCK_DEV_TARGETS",
        // What `run` hands the command.
        // macOS sets it itself in a program that uses its text or system services, as `run` does.
        "__CF_USER_TEXT_ENCODING",
        "DEVKIT_RUN_ID",
        "DEVKIT_RUN_HELD",
        "ENGINEERING_RULES",
        "CARGO_BUILD_JOBS",
        // The build folder that a test names itself.
        "CARGO_TARGET_DIR",
        // What marks the used files of a kept build folder.
        devkit_build_sweep::marks::VARIABLE.0,
        "PWD",
        "OLDPWD",
        "SHLVL",
        "_",
    ];
    paddock_testkit::process::allowed_names().contains(&name) || NAMED.contains(&name)
}

/// ER-14, ADR 0100: a test run never reaches the machine through the environment. The machine here has the real slot tool
/// (`ENGINEERING_RULES`, `HEAVY_LOCK_DIR`) and an ambient variable; the child must not see any of them, so no slot is taken
/// and the fake cargo's environment holds only listed names.
#[test]
fn tree_a_run_never_sees_the_machines_environment_or_takes_a_real_slot() {
    let mut env = paddock_testkit::env_lock();
    let d = tempfile::tempdir().unwrap();
    let rules = d.path().join("rules");
    std::fs::create_dir_all(rules.join("scripts")).unwrap();
    let marker = d.path().join("real-heavy-ran");
    let script = rules.join("scripts/heavy.sh");
    paddock_testkit::StandIn::new(script.parent().unwrap(), "heavy.sh")
        .answers(Actions::new().writes(&marker, "").execs(&Exec::call_arguments()))
        .install()
        .unwrap();
    let slots = d.path().join("slots");
    env.set("ENGINEERING_RULES", &rules);
    env.set("HEAVY_LOCK_DIR", &slots);
    env.set("PADDOCK_ENV_CANARY", "1");
    let envlog = d.path().join("envlog");
    let path = fake_bin(d.path(), Actions::new().appends_with(&envlog.display().to_string(), "{environ}\n"));
    // With a build folder, so that a lint also gets what goes with one, on every checkout.
    let (code, out, err) = dev_in(&path, &["--only", "fmt,clippy"], Some(&d.path().join("target")));
    // Not vacuous: fmt and clippy ran (the fake cargo logged their environment), and the compile went through this program's own `run`.
    assert_eq!(code, 0, "{err}{out}");
    assert!(out.contains("ok            clippy crates"), "{out}");
    let seen = std::fs::read_to_string(&envlog).expect("the fake cargo never ran, so no environment was checked");
    assert!(
        seen.lines().any(|l| l.starts_with("PATH=")),
        "the logged environment is empty or cut: {seen:?}"
    );
    let marks = devkit_build_sweep::marks::VARIABLE.0;
    assert!(seen.lines().any(|l| l.starts_with(marks)), "no lint had a build folder: {seen}");
    assert!(
        !marker.try_exists().unwrap(),
        "the machine's heavy.sh ran (exit {code}): {err}{out}"
    );
    assert!(!slots.try_exists().unwrap(), "a machine-wide slot folder was made (ER-14)");
    let unlisted: Vec<&str> = seen
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, _)| k)
        .filter(|k| !listed(k))
        .collect();
    assert!(unlisted.is_empty(), "the child saw variables nobody listed: {unlisted:?}");
}

/// What git says to `args` in `dir`. A `fn`, so that the template's builder (a plain function pointer) can call it.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = TestCommand::new("git")
        .args(["-c", "user.email=t@t", "-c", "user.name=t", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `main` in `dir` with its base and the pushed commit: the folder and both ids. Built once per machine and recipe (rule 102, ER-20); the two
/// ids are stored in it.
/// The graph planner reads the inputs file (decision 178: one planner); the planner fixture's frozen one is the shared copy, and an
/// input, so a change to it is a new template.
fn base_and_pushed(dir: &Path) -> (std::path::PathBuf, String, String) {
    let graph = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/fixture/docs/repo-graph.toml")).unwrap();
    let t = paddock_testkit::git_fixture::template_with("pre-push-hook-main", include_str!("pre_push.rs"), &[&graph], |main, _, inputs| {
        let [graph] = inputs else { unreachable!() };
        git(main, &["init", "-q", "-b", "base"]);
        paddock_testkit::git_fixture::lf_only(main);
        std::fs::write(main.join("a.txt"), "1\n").unwrap();
        std::fs::create_dir(main.join("docs")).unwrap();
        std::fs::write(main.join("docs/repo-graph.toml"), graph).unwrap();
        git(main, &["add", "a.txt", "docs/repo-graph.toml"]);
        git(main, &["commit", "-q", "-m", "base"]);
        let base = git(main, &["rev-parse", "HEAD"]);
        // The pushed commit: one more plain file.
        git(main, &["checkout", "-q", "-b", "pushed"]);
        std::fs::write(main.join("b.txt"), "2\n").unwrap();
        git(main, &["add", "b.txt"]);
        git(main, &["commit", "-q", "-m", "pushed"]);
        let pushed = git(main, &["rev-parse", "HEAD"]);
        std::fs::write(main.join(".git").join("ids"), format!("{base}\n{pushed}\n")).unwrap();
    });
    let main = dir.join("main");
    paddock_testkit::git_fixture::copy_tree(&t, &main);
    let ids = std::fs::read_to_string(main.join(".git").join("ids")).unwrap();
    let mut ids = ids.lines().map(str::to_string);
    let (base, pushed) = (ids.next().unwrap(), ids.next().unwrap());
    (main, base, pushed)
}

/// The hook path: git runs `pre-push` with `GIT_DIR` set to the pushing worktree's git folder. The run plans the pushed commit in a
/// throw-away worktree of it, so every git call there must read that worktree, not the pushing one (Paddock train 14, 2026-11-17: a
/// push of a commit that was not HEAD failed with "ui/projects/paddock-ui/scroll/ng-package.json could not be read", a file only
/// HEAD of the pushing worktree had, because `git ls-files` answered from `GIT_DIR`'s index).
#[test]
fn a_push_of_a_commit_that_is_not_head_plans_that_commit_even_with_git_dir_set_as_the_hook_sets_it() {
    let d = tempfile::tempdir().unwrap();
    let (main, base, pushed) = base_and_pushed(d.path());
    // The pushing worktree: HEAD is another commit, with a package.json that the pushed commit lacks.
    let wt = d.path().join("wt");
    git(&main, &["worktree", "add", "-q", "-b", "other", wt.to_str().unwrap(), &base]);
    std::fs::create_dir_all(wt.join("ui/x")).unwrap();
    std::fs::write(wt.join("ui/x/ng-package.json"), "{}\n").unwrap();
    git(&wt, &["add", "ui/x/ng-package.json"]);
    git(&wt, &["commit", "-q", "-m", "other"]);
    let gitdir = git(&wt, &["rev-parse", "--absolute-git-dir"]);

    let mut child = crate::dev_bin::command()
        .args([
            "check",
            "--pre-push",
            "--refs-from-stdin",
            "--dry-run",
            "--base",
            &base,
            "--remote",
            "origin",
        ])
        .args(["--root", wt.to_str().unwrap()])
        .current_dir(&wt)
        .env("GIT_DIR", &gitdir)
        .env("PADDOCK_PREPUSH_WORKTREES", d.path().join("work"))
        .env("PADDOCK_DEV_HOME", d.path().join("home"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        let line = format!("refs/heads/pushed {pushed} refs/heads/x {}\n", "0".repeat(40));
        child.stdin.take().unwrap().write_all(line.as_bytes()).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(!text.contains("could not be read"), "{text}");
}

/// A site that is not the planner: `worktree list` reads the worktrees of the repository it runs in. With the hook's `GIT_DIR`
/// naming another repository it must still list this one's.
#[test]
fn worktree_list_reads_its_own_repository_when_git_dir_names_another_one() {
    let d = tempfile::tempdir().unwrap();
    let git = |dir: &Path, args: &[&str]| {
        let out = TestCommand::new("git")
            .args(["-c", "user.email=t@t", "-c", "user.name=t", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    let (a, b) = (d.path().join("a"), d.path().join("b"));
    for (dir, branch) in [(&a, "only-in-a"), (&b, "only-in-b")] {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", branch]);
        std::fs::write(dir.join("f.txt"), "x\n").unwrap();
        git(dir, &["add", "--all"]);
        git(dir, &["commit", "-q", "-m", "one"]);
    }
    let run = |git_dir: Option<&Path>| {
        let mut cmd = crate::dev_bin::command();
        cmd.args(["worktree", "list", "--json"]).current_dir(&b);
        if let Some(g) = git_dir {
            cmd.env("GIT_DIR", g);
        }
        let out = cmd.output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    };
    let plain = run(None);
    assert!(
        plain.contains("only-in-b"),
        "positive control: the plain run lists this repository: {plain}"
    );
    let hooked = run(Some(&a.join(".git")));
    assert!(
        hooked.contains("only-in-b") && !hooked.contains("only-in-a"),
        "GIT_DIR changed what is listed: {hooked}"
    );
}

/// git itself pushes to a server of the test, through a hook that starts this program: what the server has afterwards is what counts.
#[cfg(unix)]
#[test]
fn an_agents_push_leaves_what_the_server_has() {
    let d = tempfile::tempdir().unwrap();
    let (mine, one, two) = base_and_pushed(d.path());
    let server = d.path().join("server.git");
    git(d.path(), &["init", "-q", "--bare", "server.git"]);
    let to = server.to_str().unwrap();
    let hooks = d.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("pre-push");
    let dev = crate::dev_bin::command();
    // Whatever is not refused is only planned: the gates have tests of their own.
    let text = format!(
        "#!/bin/sh\nexec '{}' check --pre-push --refs-from-stdin --dry-run --base {one} --remote \"$1\" --root '{}'\n",
        dev.get_program().display(),
        mine.display()
    );
    paddock_testkit::exe::write_program(&hook, text).unwrap();
    let push = |agent: &str, args: &[&str]| {
        let mut c = paddock_testkit::TestCommand::new("git");
        for (name, value) in dev.get_envs() {
            match value {
                Some(value) => c.env(name, value),
                None => c.env_remove(name),
            };
        }
        c.arg("-C").arg(&mine).arg("-c").arg(format!("core.hooksPath={}", hooks.display()));
        c.env(paddock_run::rules::AGENT_VAR, agent).arg("push").args(args);
        c.env("PADDOCK_PREPUSH_WORKTREES", d.path().join("work"));
        c.env("PADDOCK_DEV_HOME", d.path().join("home"));
        let out = c.output().unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let has = |name: &str| git(&server, &["for-each-ref", "--format=%(objectname)", name]);
    let (went, said) = push("1", &[to, "pushed:work", &format!("{one}:refs/tags/v1")]);
    assert!(went && has("refs/heads/work") == two, "{said}");
    for (args, rule) in [
        (["-f", to, &format!("{one}:refs/heads/work")], "no-force-push"),
        (["-f", to, &format!("{two}:refs/tags/v1")], "no-force-push"),
        ([to, "--delete", "work"], "no-remote-delete"),
        ([to, "--delete", "v1"], "no-remote-delete"),
    ] {
        let (went, said) = push("1", &args);
        assert!(!went && said.contains(rule), "{args:?}: {said}");
        assert_eq!(
            (has("refs/heads/work"), has("refs/tags/v1")),
            (two.clone(), one.clone()),
            "{args:?}"
        );
    }
    let (went, said) = push("", &[to, "--delete", "work"]);
    assert!(went && has("refs/heads/work").is_empty(), "a person: {said}");
}

/// The program itself, the way the hook of before 27 December 2026 starts it (roadmap 1800 and 1810): a worktree's own `./dev`, whatever is
/// pushed. A push of nothing is one line; a red proof is refused, because this program is not the one that the fixture's main holds; and
/// `hooks main-tool`, which the new hook asks, prints the path of main's tool and nothing else, or refuses.
#[test]
fn an_older_hook_stays_safe_with_this_program_and_main_tool_names_mains_own() {
    let d = tempfile::tempdir().unwrap();
    let (mine, _one, two) = base_and_pushed(d.path());
    std::fs::create_dir_all(mine.join("tools/paddock-dev")).unwrap();
    std::fs::write(mine.join("tools/paddock-dev/inputs.txt"), "tools/paddock-dev\n").unwrap();
    git(&mine, &["add", "tools"]);
    git(&mine, &["commit", "-q", "-m", "a tool"]);
    git(&mine, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let home = d.path().join("home");
    let run = |args: &[&str], stdin: &str| {
        let lines = d.path().join("lines");
        std::fs::write(&lines, stdin).unwrap();
        let out = crate::dev_bin::command()
            .args(args)
            .current_dir(&mine)
            .env("PADDOCK_DEV_HOME", &home)
            .env("PADDOCK_PREPUSH_STATE", d.path().join("state"))
            .env("PADDOCK_PREPUSH_WORKTREES", d.path().join("work"))
            .stdin(std::fs::File::open(&lines).unwrap())
            .output()
            .unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
    };
    let hook = ["check", "--pre-push", "--refs-from-stdin", "--remote", "origin"];
    let (code, out, err) = run(&hook, "");
    assert_eq!((code, out.lines().count()), (0, 1), "{out}{err}");
    assert!(out.contains("sends nothing"), "{out}");
    let zero = "0".repeat(40);
    let (code, out, err) = run(&hook, &format!("refs/heads/x {two} refs/heads/measure/x {zero}\n"));
    assert_eq!(code, 6, "{out}{err}");
    assert!(
        out.contains("main's tool checks a red proof") && out.contains("is not main's ("),
        "{out}{err}"
    );

    let (code, out, err) = run(&["hooks", "main-tool"], "");
    assert!(code != 0 && out.is_empty(), "main's tool is not built: {out}{err}");
    let hash = err
        .split("main's tool ")
        .nth(1)
        .and_then(|r| r.split(' ').next())
        .unwrap_or_else(|| panic!("{err}"));
    assert!(err.contains("./dev self hash"), "the way out: {err}");
    let tool = home.join("bin").join(hash).join("paddock-dev-here");
    std::fs::create_dir_all(tool.parent().unwrap()).unwrap();
    std::fs::write(&tool, "x").unwrap();
    let (code, out, err) = run(&["hooks", "main-tool"], "");
    assert_eq!((code, out.trim_end()), (0, tool.to_str().unwrap()), "{err}");
}
