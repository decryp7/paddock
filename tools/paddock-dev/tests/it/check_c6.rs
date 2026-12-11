//! C06 (signing keys are stripped of whitespace before the bundler reads them), ported from the JavaScript host (decision 371): the Rust
//! check against the JavaScript check's answers, on the cases of the JavaScript test and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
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
    hold("c6-inline", "C06", tree_of(&[(W, &wf(&both, true))]).path());
    hold(
        "c6-helper",
        "C06",
        tree_of(&[(W, &wf("eval \"$(node conformance/release/strip-keys.mjs)\"\nnpx tauri build", true))]).path(),
    );
    let script = format!("{STRIP_SIGN}\n{STRIP_PUB}\n");
    hold(
        "c6-script",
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
    hold("c6-unstripped", "C06", tree_of(&[(W, &wf("npx tauri build", true))]).path());
}

#[test]
fn c06_only_one_stripped_and_a_script_that_does_not_strip() {
    let one = format!("{STRIP_SIGN}\nnpx tauri build");
    hold("c6-one-key", "C06", tree_of(&[(W, &wf(&one, true))]).path());
    hold(
        "c6-script-no-strip",
        "C06",
        tree_of(&[(W, &wf("bash s.sh", true)), ("s.sh", "tauri build\n")]).path(),
    );
}

#[test]
fn c06_fails_closed_without_workflows_and_a_step_without_keys_is_fine() {
    hold("c6-no-workflows", "C06", tree_of(&[("a.txt", "x")]).path());
    hold("c6-no-keys", "C06", tree_of(&[(W, &wf("npm test", false))]).path());
}

#[test]
fn live_c06_tree_run_is_sound() {
    live_tree_sound("C06");
}
