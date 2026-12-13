//! C35 (untimed calls are declared), ported from the JavaScript host (decision 371): the Rust check against the JavaScript check's
//! answers, on fixture trees and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};

const CONFIG: &str = "paddock.conformance.json";

#[test]
fn c35_declared_untimed_commands_and_other_files_pass() {
    let d = tree_of(&[
        (
            CONFIG,
            "{\"app\":\"fixture\",\"untimedCommands\":{\"start_job\":\"it starts a job\",\"wait.user\":\"it waits for the user\"}}",
        ),
        (
            "app/src/ipc.ts",
            "export const c = withCallTimeout<Api>(base, { untimed: ['start_job', \"wait.user\"], limits: {} });\nconst d = withCallTimeout(base, { limits: { a: 1 } });\n",
        ),
        ("app/src/ipc.spec.ts", "withCallTimeout(base, { untimed: ['x'] });\n"),
        ("other/ipc.ts", "withCallTimeout(base, { untimed: ['y'] });\n"),
        ("app/src/plain.ts", "const a = 1;\n"),
    ]);
    hold("c35-good", "C35", d.path());
}

#[test]
fn c35_an_undeclared_name_a_short_reason_a_non_literal_list_and_a_stale_entry_are_reported() {
    let d = tree_of(&[
        (
            CONFIG,
            "{\"app\":\"fixture\",\"untimedCommands\":{\"short\":\"too brief\",\"fine\":\"waits for the user\",\"num\":5,\"stale one\":\"nothing lists it\",\"gone\":\"a reason of length\"}}",
        ),
        (
            "app/src/ipc.ts",
            "// start\nwithCallTimeout(base, { untimed: ['short', 'fine', 'num', 'missing'] });\nwithCallTimeout(base, { untimed: names });\nwithCallTimeout(base, {\n  untimed: [\n    'a', 'b'\n  ],\n});\nwithCallTimeout(base, { untimed: [x, 'c'] });\nwithCallTimeout(base, { untimed: ['not closed'\n",
        ),
        ("app/src/b.tsx", "withCallTimeout(base, { untimed: ['é😀'] });\n"),
    ]);
    hold("c35-bad", "C35", d.path());
}

#[test]
fn live_c35_tree_run_is_sound() {
    live_tree_sound("C35");
}
