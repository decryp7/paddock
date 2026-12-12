//! C113 (timing jobs never overlap heavy jobs on a runner class), ported from the JavaScript host (decision 371): the Rust check
//! against the JavaScript check's answers, on fixture trees and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};

const WF: &str = ".gitea/workflows/w.yml";

#[test]
fn c113_ordered_accepted_and_tag_split_jobs_pass() {
    let d = tree_of(&[(
        WF,
        "name: w\njobs:\n  bundle:\n    runs-on: macos-latest\n    steps:\n      - run: build\n  bench:\n    # paddock-timing-job: macos — start-up budget\n    needs: [bundle]\n    runs-on: macos-latest\n    steps:\n      - run: bench\n  accepted:\n    # paddock-timing-job: macos — budget\n    # paddock-timing-overlap: a platform limit of the runner\n    runs-on: macos-latest\n  other-class:\n    # paddock-timing-job: windows — budget\n    runs-on: windows-latest\n  on-tag:\n    # paddock-timing-job: linux — budget\n    if: startsWith(github.ref, 'refs/tags/')\n    runs-on: ubuntu-latest\n  gates:\n    if: ${{ !startsWith(github.ref, 'refs/tags/') }}\n    runs-on: ubuntu-latest\n  chain:\n    # paddock-timing-job: macos — budget\n    needs: [mid]\n    runs-on: macos-latest\n  mid:\n    needs: [bundle]\n    runs-on: ubuntu-latest\n",
    )]);
    hold("c113-good", "C113", d.path());
}

#[test]
fn c113_unordered_timing_jobs_and_a_declaration_without_a_reason_are_errors() {
    let d = tree_of(&[
        (
            WF,
            "name: w\njobs:\n  bundle:\n    runs-on: macos-latest\n  bench:\n    # paddock-timing-job: macos — start-up budget\n    runs-on: macos-latest\n  matrix-bench:\n    # paddock-timing-job: any — budget\n    runs-on: ${{ matrix.os }}\n    strategy:\n      matrix:\n        os: [ubuntu-latest, windows-latest]\n  rust-test-x:\n    runs-on: ubuntu-latest\n  call:\n    # paddock-timing-job: any — a reusable workflow\n    uses: ./.gitea/workflows/other.yml\n  marked:\n    # paddock-heavy-job\n    runs-on: windows-latest\n  nameless:\n    # paddock-timing-job: macos\n    runs-on: macos-latest\n",
        ),
        (
            ".gitea/workflows/second.yaml",
            "jobs:\n  installer-x:\n    runs-on: ubuntu-latest\n  bench:\n    # paddock-timing-job: linux, windows — two classes\n    runs-on: ubuntu-latest\n    if: startsWith(github.ref, 'refs/tags/') || github.event_name == 'x'\n",
        ),
        (
            "other/.gitea/workflows/not-read.yml",
            "jobs:\n  bundle:\n    runs-on: macos-latest\n  b:\n    # paddock-timing-job: macos — x\n    runs-on: macos-latest\n",
        ),
    ]);
    hold("c113-bad", "C113", d.path());
}

#[test]
fn c113_a_tree_without_workflows_is_clean() {
    hold("c113-none", "C113", tree_of(&[("a.txt", "x")]).path());
}

#[test]
fn live_c113_tree_run_is_sound() {
    live_tree_sound("C113");
}
