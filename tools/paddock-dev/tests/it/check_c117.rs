//! C117 (steps that run after a failure also stop when the job setup failed), ported from the JavaScript host (decision 371): the Rust
//! check against the JavaScript check's answers on fixture trees (the cases of the retired `c117-job-abort-guard.test.mjs`, run as
//! `paddock` as there) and on this tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, hold_as, live_tree_sound, tree_of};

const G: &str = "env.PADDOCK_JOB_ABORTED != '1'";
const SETUP: &str = "      - uses: ./.gitea/actions/build-jobs\n      - uses: ./.gitea/actions/job-isolation\n";
const W: &str = ".gitea/workflows/ci.yml";

fn job(name: &str, steps: &str) -> String {
    format!("  {name}:\n    runs-on: x\n    steps:\n{steps}")
}
fn wf(jobs: &[String]) -> String {
    format!("name: ci\non: push\njobs:\n{}", jobs.concat())
}
fn action(cond: &str) -> String {
    format!("name: x\nruns:\n  using: composite\n  steps:\n    - run: echo\n      shell: bash\n      if: ${{{{ {cond} }}}}\n")
}

#[test]
fn guarded_steps_and_steps_without_cancelled_pass() {
    let steps = format!(
        "{SETUP}      - run: echo a\n        if: ${{{{ !cancelled() && {G} }}}}\n      - run: echo b\n      - run: echo c\n        if: always()\n"
    );
    hold_as("c117-guarded", "C117", tree_of(&[(W, &wf(&[job("a", &steps)]))]).path(), "paddock");
}

#[test]
fn an_unguarded_cancelled_step_in_an_isolated_job_is_an_error_with_its_line() {
    let a = job("a", &format!("{SETUP}      - run: echo a\n        if: ${{{{ !cancelled() }}}}\n"));
    let b = job(
        "b",
        "      - uses: ./.gitea/actions/job-isolation\n      - run: echo b\n        if: ${{ !cancelled() && runner.os == 'Linux' }}\n",
    );
    hold_as("c117-unguarded", "C117", tree_of(&[(W, &wf(&[a, b]))]).path(), "paddock");
}

#[test]
fn a_job_without_the_setup_and_a_job_level_if_are_not_read() {
    let text = wf(&[
        job("a", SETUP),
        job("plain", "      - run: echo p\n        if: ${{ !cancelled() }}\n"),
    ])
    .replace("  plain:\n", "  plain:\n    if: ${{ !cancelled() }}\n");
    hold_as("c117-not-read", "C117", tree_of(&[(W, &text)]).path(), "paddock");
}

#[test]
fn the_action_an_isolated_job_uses_is_held_to_the_rule_another_is_not() {
    let w = wf(&[job("a", &format!("{SETUP}      - uses: ./.gitea/actions/gates\n"))]);
    hold_as(
        "c117-action",
        "C117",
        tree_of(&[
            (W, &w),
            (".gitea/actions/gates/action.yml", &action("!cancelled()")),
            (".gitea/actions/other/action.yml", &action("!cancelled()")),
        ])
        .path(),
        "paddock",
    );
    hold_as(
        "c117-action-guarded",
        "C117",
        tree_of(&[
            (W, &w),
            (".gitea/actions/gates/action.yml", &action(&format!("!cancelled() && {G}"))),
        ])
        .path(),
        "paddock",
    );
}

#[test]
fn no_workflow_or_no_isolated_job_is_check_broken() {
    hold_as("c117-none", "C117", tree_of(&[("README.md", "x")]).path(), "paddock");
    hold_as(
        "c117-no-isolated",
        "C117",
        tree_of(&[(W, &wf(&[job("a", "      - run: echo\n")]))]).path(),
        "paddock",
    );
}

#[test]
fn another_app_is_not_read() {
    hold("c117-other-app", "C117", tree_of(&[("README.md", "x")]).path());
}

#[cfg(unix)]
#[test]
fn a_workflow_it_cannot_read_is_not_measured() {
    use std::os::unix::fs::PermissionsExt;
    let d = tree_of(&[(
        W,
        &wf(&[job(
            "a",
            &format!("{SETUP}      - run: echo a\n        if: ${{{{ !cancelled() }}}}\n"),
        )]),
    )]);
    let p = d.path().join(W);
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&p).is_ok() {
        eprintln!("this user reads a mode 000 file, so the blind case cannot be made here");
        return;
    }
    // The JavaScript check passed over it and then called the check broken (no isolated job seen): the port says not measured.
    let got = crate::recorded::scrub(crate::ported::rust_answer("C117", d.path(), "paddock"));
    assert!(
        got["findings"].as_array().unwrap().iter().any(|f| f["outcome"] == "not-measured"),
        "{got}"
    );
    assert_eq!(got, crate::recorded::expect("c117-blind-workflow", &got));
}

#[test]
fn live_c117_tree_run_is_sound() {
    live_tree_sound("C117");
}
