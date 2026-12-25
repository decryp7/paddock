//! The protection that only a started program can show (roadmap 1116); the others are in `src/safe_remove/guards.rs`. ONLY on the branch
//! `measure/clean-guards-2`, which never lands.

// windows-twin: none: setpriv and the accounts of the CI container are Linux's
#![cfg(target_os = "linux")]

use crate::fence::{Row, every_row_is_noticed};

#[test]
fn a_test_notices_when_a_test_run_may_delete_anywhere() {
    every_row_is_noticed(
        &crate::fence_holds::of_the_clean_up,
        &[Row {
            out: "a test run deletes only its own",
            test: "worktree::disk::a_program_of_a_test_deletes_nothing_outside_the_temp_folder_whatever_named_it",
            // Only the list of what was removed names a size.
            says: r#"/dev-targets/old-build","bytes":"#,
        }],
    );
}
