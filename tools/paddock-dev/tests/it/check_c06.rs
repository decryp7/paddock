//! C06 (signing keys are stripped of whitespace before the bundler reads them), ported from the JavaScript host (decision 371): the Rust
//! check against the JavaScript check's answers, on the cases of the JavaScript test and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#[cfg(unix)]
use crate::ported::{blind_at, unreadable_or_skip};
use crate::ported::{hold, live_tree_sound, tree_of};

const W: &str = ".gitea/workflows/build.yml";
const STRIP_SIGN: &str = "export TAURI_SIGNING_PRIVATE_KEY=\"$(printf '%s' \"$TAURI_SIGNING_PRIVATE_KEY\" | tr -d ' \\t\\r\\n')\"";
const STRIP_PUB: &str = "export TAURI_UPDATER_PUBKEY=\"$(printf '%s' \"$TAURI_UPDATER_PUBKEY\" | tr -d ' \\t\\r\\n')\"";

fn wf(run: &str, env: bool) -> String {
    let env = if env {
        "        env:\n          TAURI_SIGNING_PRIVATE_KEY: ${{ secrets.K }}\n          TAURI_SIGNING_PRIVATE_KEY_PASSWORD: ${{ secrets.P }}\n          TAURI_UPDATER_PUBKEY: ${{ secrets.U }}\n"
    } else {
        ""
    };
    let body: String = run.split('\n').map(|l| format!("          {l}\n")).collect();
    format!(
        "name: b\njobs:\n  bundle:\n    runs-on: ubuntu-latest\n    steps:\n      - name: Build installers\n{env}        run: |\n{body}"
    )
}

#[test]
fn c06_both_keys_stripped_inline_the_shared_helper_and_a_script_the_step_calls_pass() {
    let both = format!("{STRIP_SIGN}\n{STRIP_PUB}\nnpx tauri build");
    hold("c06-inline", "C06", tree_of(&[(W, &wf(&both, true))]).path());
    hold(
        "c06-helper",
        "C06",
        tree_of(&[(W, &wf("eval \"$(node conformance/release/strip-keys.mjs)\"\nnpx tauri build", true))]).path(),
    );
    let script = format!("{STRIP_SIGN}\n{STRIP_PUB}\n");
    hold(
        "c06-script",
        "C06",
        tree_of(&[
            (W, &wf("bash scripts/ci/tauri-bundle.sh deb", true)),
            ("scripts/ci/tauri-bundle.sh", &script),
        ])
        .path(),
    );
}

#[test]
fn c06_keys_that_reach_the_build_unstripped_are_errors_at_the_step() {
    hold("c06-unstripped", "C06", tree_of(&[(W, &wf("npx tauri build", true))]).path());
}

#[test]
fn c06_only_one_stripped_and_a_script_that_does_not_strip() {
    let one = format!("{STRIP_SIGN}\nnpx tauri build");
    hold("c06-one-key", "C06", tree_of(&[(W, &wf(&one, true))]).path());
    hold(
        "c06-script-no-strip",
        "C06",
        tree_of(&[(W, &wf("bash s.sh", true)), ("s.sh", "tauri build\n")]).path(),
    );
}

#[test]
fn c06_fails_closed_without_workflows_and_a_step_without_keys_is_fine() {
    hold("c06-no-workflows", "C06", tree_of(&[("a.txt", "x")]).path());
    hold("c06-no-keys", "C06", tree_of(&[(W, &wf("npm test", false))]).path());
}

// ER-33: the JavaScript check read a workflow or script it could not open as an empty one (no steps, no strip) and passed; the port says
// `not measured`. Each case is recorded as a deliberate difference in recorded/<case>.json.
#[cfg(unix)]
#[test]
fn c06_an_unreadable_workflow_is_not_measured_not_a_pass() {
    let d = tree_of(&[(W, &wf("npx tauri build", true))]);
    unreadable_or_skip!(d.path(), W);
    blind_at("c06-blind-unreadable-workflow", "C06", d.path());
}

#[cfg(unix)]
#[test]
fn c06_an_unreadable_script_a_step_runs_is_not_measured_not_a_verdict() {
    let d = tree_of(&[(W, &wf("bash s.sh", true)), ("s.sh", "tauri build\n")]);
    unreadable_or_skip!(d.path(), "s.sh");
    blind_at("c06-blind-unreadable-script", "C06", d.path());
}

#[test]
fn live_c06_tree_run_is_sound() {
    live_tree_sound("C06");
}
