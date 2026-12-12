//! C06 (signing keys are stripped of whitespace before the bundler reads them), ported from the JavaScript host (decision 371): the Rust
//! check against the JavaScript check's answers on fixture trees (the cases of the retired `c06-key-strip.test.mjs`) and on this tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c06::{named_scripts, strips_key};

const W: &str = ".gitea/workflows/build.yml";
const STRIP_BOTH: &str = "export TAURI_SIGNING_PRIVATE_KEY=\"$(printf '%s' \"$TAURI_SIGNING_PRIVATE_KEY\" | tr -d ' \\t\\r\\n')\"\nexport TAURI_UPDATER_PUBKEY=\"$(printf '%s' \"$TAURI_UPDATER_PUBKEY\" | tr -d ' \\t\\r\\n')\"";

/// The workflow of the JavaScript tests: one step with (or without) both keys in its env and `run` as a block.
fn wf(run: &str, env: bool) -> String {
    let env = if env {
        "        env:\n          TAURI_SIGNING_PRIVATE_KEY: ${{ secrets.K }}\n          TAURI_SIGNING_PRIVATE_KEY_PASSWORD: ${{ secrets.P }}\n          TAURI_UPDATER_PUBKEY: ${{ secrets.U }}\n"
    } else {
        ""
    };
    let body: Vec<String> = run.split('\n').map(|l| format!("          {l}")).collect();
    format!(
        "name: b\njobs:\n  bundle:\n    runs-on: ubuntu-latest\n    steps:\n      - name: Build installers\n{env}        run: |\n{}\n",
        body.join("\n")
    )
}

#[test]
fn strips_key_reads_the_keys_line_and_the_helper() {
    assert!(strips_key(STRIP_BOTH, "TAURI_UPDATER_PUBKEY"));
    assert!(strips_key(
        "eval \"$(node conformance/release/strip-keys.mjs)\"",
        "TAURI_SIGNING_PRIVATE_KEY"
    ));
    assert!(!strips_key("npx tauri build", "TAURI_SIGNING_PRIVATE_KEY"));
    assert_eq!(named_scripts("bash scripts/ci/tauri-bundle.sh deb"), ["scripts/ci/tauri-bundle.sh"]);
}

#[test]
fn good_both_keys_stripped_inline() {
    hold(
        "c06-inline",
        "C06",
        tree_of(&[(W, &wf(&format!("{STRIP_BOTH}\nnpx tauri build"), true))]).path(),
    );
}

#[test]
fn good_the_shared_helper_and_a_script_the_step_calls() {
    hold(
        "c06-helper",
        "C06",
        tree_of(&[(W, &wf("eval \"$(node conformance/release/strip-keys.mjs)\"\nnpx tauri build", true))]).path(),
    );
    hold(
        "c06-script",
        "C06",
        tree_of(&[
            (W, &wf("bash scripts/ci/tauri-bundle.sh deb", true)),
            ("scripts/ci/tauri-bundle.sh", &format!("{STRIP_BOTH}\n")),
        ])
        .path(),
    );
}

#[test]
fn bad_keys_reach_the_build_unstripped_or_half_stripped() {
    hold("c06-unstripped", "C06", tree_of(&[(W, &wf("npx tauri build", true))]).path());
    let one = "export TAURI_SIGNING_PRIVATE_KEY=\"$(printf '%s' \"$TAURI_SIGNING_PRIVATE_KEY\" | tr -d ' \\t\\r\\n')\"\nnpx tauri build";
    hold("c06-one-stripped", "C06", tree_of(&[(W, &wf(one, true))]).path());
    hold(
        "c06-script-no-strip",
        "C06",
        tree_of(&[(W, &wf("bash s.sh", true)), ("s.sh", "tauri build\n")]).path(),
    );
}

#[test]
fn fails_closed_without_workflows_and_a_step_without_keys_is_fine() {
    hold("c06-no-workflows", "C06", tree_of(&[("a.txt", "x")]).path());
    hold("c06-no-keys", "C06", tree_of(&[(W, &wf("npm test", false))]).path());
}

#[cfg(unix)]
#[test]
fn a_script_it_cannot_read_is_not_measured() {
    crate::ported::blind(
        "c06-blind-script",
        "C06",
        &[(W, &wf("bash s.sh", true)), ("s.sh", "tauri build\n")],
        "s.sh",
        "the JavaScript check read an unreadable script as empty and reported the keys as unstripped",
    );
}

#[test]
fn live_c06_tree_run_is_sound() {
    live_tree_sound("C06");
}
