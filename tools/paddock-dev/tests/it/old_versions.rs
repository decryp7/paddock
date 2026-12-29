//! `dev ci old-versions` (src/ci_old_versions.rs) against real local repositories: after a `filter: blob:none` checkout the older file
//! versions a job reads arrive in one request, and a missing one fails loudly (ER-33). And the workflow's contract: every job of ci.yml
//! with the whole history and no file contents calls the step, after `./dev` is there.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_testkit::git_fixture;
use std::path::{Path, PathBuf};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = paddock_dev::git_env::git()
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// An origin with main (three register versions, a big file edited twice) and a topic branch of two commits on main's second commit,
/// and a `blob:none` clone of it on topic whose remote is the origin next to it.
fn build(scratch: &Path, fin: &Path) {
    let origin = scratch.join("origin");
    std::fs::create_dir_all(origin.join("docs")).unwrap();
    git(&origin, &["init", "-q", "-b", "main"]);
    git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    git(&origin, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
    let commit = |msg: &str, files: &[(&str, String)]| {
        for (p, c) in files {
            std::fs::write(origin.join(p), c).unwrap();
        }
        git(&origin, &["add", "."]);
        git(&origin, &["commit", "-q", "-m", msg]);
    };
    std::fs::create_dir_all(origin.join("pics")).unwrap();
    commit(
        "one",
        &[
            ("docs/gates.toml", "v1\n".into()),
            ("big.txt", "one\n".repeat(50)),
            ("pics/a.png", "picture\n".repeat(50)),
        ],
    );
    commit("two", &[("docs/gates.toml", "v2\n".into())]);
    git(&origin, &["checkout", "-q", "-b", "topic"]);
    commit("topic one", &[("big.txt", "two\n".repeat(50)), ("new.txt", "added\n".into())]);
    commit("topic two", &[("big.txt", "three\n".repeat(50))]);
    git(&origin, &["checkout", "-q", "main"]);
    commit("three", &[("docs/gates.toml", "v3\n".into())]);
    commit("four", &[("big.txt", "main\n".repeat(50))]);
    let url = format!("file://{}", origin.display());
    // Sparse as the lean jobs are: the picture folder is left out, so its file is in no object this clone holds.
    git(
        scratch,
        &[
            "clone",
            "-q",
            "--filter=blob:none",
            "--no-checkout",
            "--branch",
            "topic",
            &url,
            "clone",
        ],
    );
    git(&scratch.join("clone"), &["sparse-checkout", "set", "--no-cone", "/*", "!/pics/"]);
    git(&scratch.join("clone"), &["checkout", "-q", "topic"]);
    git(
        &scratch.join("clone"),
        &["remote", "set-url", "origin", &format!("file://{}", fin.join("origin").display())],
    );
    // A clone on main itself: HEAD is its own merge base with origin/main (a push to main, the nightly, a tag).
    git(
        scratch,
        &[
            "clone",
            "-q",
            "--filter=blob:none",
            "--no-checkout",
            "--branch",
            "main",
            &url,
            "on-main",
        ],
    );
    git(&scratch.join("on-main"), &["sparse-checkout", "set", "--no-cone", "/*", "!/pics/"]);
    git(&scratch.join("on-main"), &["checkout", "-q", "main"]);
    git(
        &scratch.join("on-main"),
        &["remote", "set-url", "origin", &format!("file://{}", fin.join("origin").display())],
    );
}

/// A private copy of the template: the clone (its remote is the template's origin, which a test only reads) and the origin's path.
fn clone_of_template() -> (tempfile::TempDir, PathBuf) {
    copy_of("clone")
}

fn copy_of(name: &str) -> (tempfile::TempDir, PathBuf) {
    let tpl = git_fixture::template("old-versions", include_str!("old_versions.rs"), build);
    let dir = tempfile::tempdir().unwrap();
    git_fixture::copy_tree(&tpl.join(name), &dir.path().join(name));
    let clone = dir.path().join(name);
    (dir, clone)
}

/// Makes the server unreachable: the remote names a folder that does not exist.
fn server_gone(clone: &Path) {
    git(clone, &["remote", "set-url", "origin", "file:///no/such/server"]);
}

fn run(clone: &Path, base: &[&str]) -> std::process::Output {
    let mut cmd = crate::dev_bin::command();
    cmd.args(["ci", "old-versions"]).args(base).current_dir(clone);
    cmd.output().unwrap()
}

fn reads_succeed(clone: &Path) -> Vec<(Vec<String>, bool)> {
    let base = git(clone, &["merge-base", "HEAD", "origin/main"]);
    let reads: Vec<Vec<String>> = vec![
        vec!["log".into(), "-p".into(), "-U0".into(), "origin/main..HEAD".into()],
        vec!["diff".into(), "--no-ext-diff".into(), "-M".into(), base.clone(), "HEAD".into()],
        vec!["show".into(), format!("{base}:docs/gates.toml")],
        vec!["show".into(), format!("{base}:big.txt")],
    ];
    reads
        .into_iter()
        .map(|a| {
            let refs: Vec<&str> = a.iter().map(String::as_str).collect();
            let ok = paddock_dev::git_env::git()
                .args(&refs)
                .current_dir(clone)
                .output()
                .unwrap()
                .status
                .success();
            (a, ok)
        })
        .collect()
}

#[test]
fn before_the_step_the_older_versions_are_missing_and_after_it_every_one_is_local_without_the_server() {
    // Positive control: without the step a blob:none clone cannot read an older version once its server is gone.
    let (_d, control) = clone_of_template();
    server_gone(&control);
    assert!(
        reads_succeed(&control).iter().any(|(_, ok)| !ok),
        "the control must see a missing version"
    );
    // With the step (the server still there for its one request), then the server goes away: every read works.
    let (_d, clone) = clone_of_template();
    let out = run(&clone, &["--base", "origin/main"]);
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("fetched"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    server_gone(&clone);
    for (a, ok) in reads_succeed(&clone) {
        assert!(ok, "git {a:?} cannot be read after the step");
    }
    // A second run (the server there again: the base is asked of it) has nothing to fetch.
    let (_d, second) = clone_of_template();
    assert!(run(&second, &["--base", "origin/main"]).status.success());
    let again = run(&second, &["--base", "origin/main"]);
    assert!(again.status.success(), "{}", String::from_utf8_lossy(&again.stderr));
    assert!(
        String::from_utf8_lossy(&again.stdout).contains("are here"),
        "{}",
        String::from_utf8_lossy(&again.stdout)
    );
}

#[test]
fn on_main_itself_the_files_of_the_parent_arrive_because_the_growth_checks_compare_with_it() {
    // HEAD is origin/main: the growth checks (check/baseline.rs, C171) compare HEAD with HEAD^1, so HEAD^1's files must be here, not
    // only the register's history (a blob:none clone then read "the baseline cannot be read" as a warning and passed).
    let (_d, clone) = copy_of("on-main");
    assert_eq!(git(&clone, &["rev-parse", "HEAD"]), git(&clone, &["rev-parse", "origin/main"]));
    let out = run(&clone, &["--base", "origin/main"]);
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    server_gone(&clone);
    // "four" edited big.txt: its parent's version is what a growth check reads.
    assert_eq!(git(&clone, &["show", "HEAD^1:big.txt"]).lines().next(), Some("one"));
    assert_eq!(git(&clone, &["diff", "HEAD^1", "HEAD", "--stat"]).lines().count(), 2);
}

#[test]
fn the_audit_reads_the_merge_base_without_fetching_the_files_it_does_not_read() {
    use paddock_dev::audit::{Base, GitBase};
    let (_d, clone) = copy_of("clone");
    assert!(run(&clone, &["--base", "origin/main"]).status.success());
    // The base is asked of the remote once and remembered; then the server goes away: any further fetch fails.
    paddock_dev::base_ref::resolve(&clone, "origin/main").unwrap();
    server_gone(&clone);
    let work = GitBase::new(clone.clone(), "origin/main".into())
        .prepare()
        .expect("the audit's files are all here");
    assert_eq!(std::fs::read_to_string(work.join("docs/gates.toml")).unwrap(), "v2\n");
    assert!(
        !work.join("pics/a.png").try_exists().unwrap() && !work.join("big.txt").try_exists().unwrap(),
        "only the files the audit reads are taken"
    );
}

#[test]
fn every_older_register_version_arrives() {
    let (_d, clone) = clone_of_template();
    assert!(run(&clone, &["--base", "origin/main"]).status.success());
    server_gone(&clone);
    // The register's history is judged from the merge base: main moved on after the branch was cut, its two newer versions are not read.
    let base = git(&clone, &["merge-base", "HEAD", "origin/main"]);
    let shas = git(&clone, &["log", "--first-parent", "--format=%H", &base, "--", "docs/gates.toml"]);
    assert_eq!(shas.lines().count(), 2);
    for sha in shas.lines() {
        git(&clone, &["show", &format!("{sha}:docs/gates.toml")]);
    }
}

#[test]
fn a_server_that_cannot_be_reached_is_one_error_line_with_a_next_step_and_never_the_token() {
    let (_d, clone) = clone_of_template();
    server_gone(&clone);
    // An invented value of plain words, put together here (nothing in the file looks like a secret to the scanner).
    let token = ["plain", "words", "only"].join("-");
    let header = paddock_dev::ci_old_versions::base64(format!("x-access-token:{token}").as_bytes());
    let mut cmd = crate::dev_bin::command();
    cmd.args(["ci", "old-versions", "--base", "origin/main"])
        .current_dir(&clone)
        .env("GITEA_TOKEN", &token);
    let out = cmd.output().unwrap();
    let all = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(1), "{all}");
    let errors: Vec<&str> = all.lines().filter(|l| l.starts_with("::error::")).collect();
    assert_eq!(errors.len(), 1, "{all}");
    assert!(
        errors[0].contains("old-versions:") && errors[0].contains("Next step:"),
        "{}",
        errors[0]
    );
    assert!(
        !all.contains(&token) && !all.contains(&header),
        "the token or its header leaked: {all}"
    );
}

#[test]
fn a_base_that_is_not_in_the_clone_and_a_missing_argument_are_errors() {
    let (_d, clone) = clone_of_template();
    let none = run(&clone, &["--base", "origin/nope"]);
    assert_eq!(none.status.code(), Some(1));
    let text = String::from_utf8_lossy(&none.stderr).to_string() + &String::from_utf8_lossy(&none.stdout);
    assert!(
        text.contains("::error::old-versions: no merge base of HEAD and origin/nope"),
        "{text}"
    );
    assert!(text.contains("Next step:"), "{text}");
    let bare = run(&clone, &[]);
    assert_eq!(bare.status.code(), Some(2), "a missing --base is a usage error");
}

// ---------------------------------------------------------------------------------------------------------------------------------
// The workflow: a job with the whole history and no file contents has the step, after `./dev` is there.

/// The jobs of a workflow text as (id, text): a job starts at a line `  <id>:` under `jobs:`.
fn jobs(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut in_jobs = false;
    for l in text.lines() {
        if l == "jobs:" {
            in_jobs = true;
            continue;
        }
        if !in_jobs {
            continue;
        }
        let is_head = l.starts_with("  ") && !l.starts_with("   ") && l.trim_end().ends_with(':') && !l.trim_start().starts_with('#');
        if is_head {
            out.push((l.trim().trim_end_matches(':').to_string(), String::new()));
        } else if let Some(last) = out.last_mut() {
            last.1.push_str(l);
            last.1.push('\n');
        }
    }
    out
}

/// What is wrong with the jobs of `text` that check out the whole history without file contents: no step, or the step before `./dev`.
fn jobs_with_a_problem(text: &str) -> Vec<String> {
    jobs(text)
        .into_iter()
        .filter(|(_, t)| t.contains("fetch-depth: 0") && t.contains("filter: blob:none"))
        .filter_map(|(id, t)| {
            // The step, or the planner's own call: `./dev plan --ci` fetches the older versions of the base it chose (plan_cmd.rs, the plan
            // job, whose base is known only to the planner).
            let step = ["./.gitea/actions/old-versions", "./dev plan --ci"]
                .iter()
                .filter_map(|a| t.find(a))
                .min();
            // The tool is there after setup-rust (the other jobs), job-isolation (paddock-dev builds it there) or dev-tool-cache (the plan
            // job's runner-wait uses it first; the test-cache job restores it alone).
            let tool = [
                "./.gitea/actions/setup-rust",
                "./.gitea/actions/job-isolation",
                "./.gitea/actions/dev-tool-cache",
                "./.gitea/actions/runner-wait",
            ]
            .iter()
            .filter_map(|a| t.find(a))
            .min();
            match (step, tool) {
                (Some(s), Some(d)) if s > d => None,
                (None, _) => Some(format!("{id}: no old-versions step")),
                _ => Some(format!("{id}: the old-versions step is not after the step that makes ./dev")),
            }
        })
        .collect()
}

#[test]
fn every_job_of_ci_yml_with_the_whole_history_and_no_file_contents_calls_old_versions_after_the_tool() {
    let text = std::fs::read_to_string(
        crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap()).join(".gitea/workflows/ci.yml"),
    )
    .unwrap();
    assert_eq!(jobs_with_a_problem(&text), Vec::<String>::new());
    let seen = jobs(&text)
        .iter()
        .filter(|(_, t)| t.contains("./.gitea/actions/old-versions"))
        .count();
    assert!(
        seen >= 5,
        "the scan sees {seen} jobs with the step; it no longer finds them (ER-33)"
    );
}

#[test]
fn positive_control_a_job_without_the_step_or_with_it_before_the_tool_is_found() {
    let base =
        "jobs:\n  a:\n    steps:\n      - uses: actions/checkout@x\n        with:\n          fetch-depth: 0\n          filter: blob:none\n";
    assert_eq!(jobs_with_a_problem(base), ["a: no old-versions step"]);
    let early = format!("{base}      - uses: ./.gitea/actions/old-versions\n      - uses: ./.gitea/actions/setup-rust\n");
    assert_eq!(jobs_with_a_problem(&early).len(), 1);
    let good = format!("{base}      - uses: ./.gitea/actions/setup-rust\n      - uses: ./.gitea/actions/old-versions\n");
    assert!(jobs_with_a_problem(&good).is_empty());
    // The plan job: the planner fetches its own base's versions, after the step that restores the tool.
    let planner = format!("{base}      - uses: ./.gitea/actions/runner-wait\n      - run: ./dev plan --ci\n");
    assert!(jobs_with_a_problem(&planner).is_empty());
    let planner_first = format!("{base}      - run: ./dev plan --ci\n      - uses: ./.gitea/actions/runner-wait\n");
    assert_eq!(
        jobs_with_a_problem(&planner_first).len(),
        1,
        "the planner before the tool is restored is a problem"
    );
}
