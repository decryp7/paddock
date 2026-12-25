//! The behaviour cases of `paddock-dev ci kept-clone` and `paddock-dev ci isolation` that were written as JavaScript against the shell
//! scripts they replaced (`conformance/test/kept-clone.test.mjs`, `conformance/test/job-isolation.test.mjs`) run here against the tool
//! this test binary was built with (670, part 11: the scripts are deleted, so these files test one implementation). Without node the
//! test is `not measured`, never a pass (ER-33). Unix only, like the isolation and host-step tests: the Windows runner runs the real
//! steps on every run.
// windows-twin: none: waived until 2026-12-31; both suites make unix fixtures (git repositories, symlinks, mode bits) and the Windows jobs run the real steps
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::TestCommand;

#[allow(
    clippy::disallowed_methods,
    reason = "a test spawns node, which runs the node test runner over the suite and ends with it"
)]
fn run_suite(file: &str, env: &str) {
    if !crate::check::has_node() {
        paddock_testkit::not_measured!("node is not installed", "install node, then run this test again");
    }
    let repo = paddock_env::winpath::real(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap();
    let out = TestCommand::new("node")
        .args(["--test", &format!("conformance/test/{file}")])
        .env(env, crate::dev_bin::PATH)
        .current_dir(&repo)
        .output()
        .expect("node starts");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{file} against the built tool failed:\n{text}");
    assert!(
        !text.contains("NOT MEASURED"),
        "{file}: cases were skipped although the tool was named:\n{text}"
    );
}

#[test]
fn the_kept_clone_cases_of_the_conformance_suite_pass_against_the_built_tool() {
    run_suite("kept-clone.test.mjs", "KEPT_CLONE_CMD");
}

#[test]
fn the_job_isolation_cases_of_the_conformance_suite_pass_against_the_built_tool() {
    run_suite("job-isolation.test.mjs", "ISOLATION_CMD");
}
