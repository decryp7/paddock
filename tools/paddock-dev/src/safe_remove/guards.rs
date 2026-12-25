//! Takes out each protection of the clean-up, one at a time, and shows that a test notices (roadmap 1116). ONLY on the branch
//! `measure/clean-guards-2`, which never lands. Everything runs behind [`super::fence`]; `super::out` ends a program that does not.

use super::fence::{Row, every_row_is_noticed};

#[test]
fn build_a_test_notices_each_protection_that_is_taken_out() {
    paddock_testkit::build_cost::charge("the clean-up's tests, some of which build an empty program");
    every_row_is_noticed(
        &super::fence_suite::of_the_clean_up,
        &[
            Row {
                out: "below a root and no link",
                test: "safe_remove::leftover::tests::each_question_keeps_the_folder_also_when_it_has_no_answer",
                says: "it is a link, ",
            },
            Row {
                out: "place, record and name",
                test: "safe_remove::leftover::tests::a_build_folder_in_another_place_or_with_a_protected_name_stays",
                says: " goes",
            },
            Row {
                out: "a linked worktree",
                test: "safe_remove::leftover::tests::a_build_folder_in_another_place_or_with_a_protected_name_stays",
                says: "primary/target",
            },
            Row {
                out: "only what cargo and npm make",
                test: "safe_remove::leftover::tests::each_question_keeps_the_folder_also_when_it_has_no_answer",
                says: "a file of somebody, ",
            },
            Row {
                out: "git ignores and tracks nothing",
                test: "safe_remove::leftover::tests::each_question_keeps_the_folder_also_when_it_has_no_answer",
                says: "git tracks a file, ",
            },
            Row {
                out: "a recorded test leftover",
                test: "safe_remove::leftover::tests::each_question_keeps_the_folder_also_when_it_has_no_answer",
                says: "no record in tt, ",
            },
            Row {
                out: "no repository in a build folder",
                test: "safe_remove::leftover::tests::each_question_keeps_the_folder_also_when_it_has_no_answer",
                says: "a repository in a build folder, ",
            },
            Row {
                out: "no repository in tt leads outside",
                test: "safe_remove::leftover::tests::each_question_keeps_the_folder_also_when_it_has_no_answer",
                says: "a server, ",
            },
            Row {
                out: "nothing new for 7 days",
                test: "safe_remove::leftover::tests::one_new_file_at_any_depth_or_a_checkout_keeps_the_folder",
                says: "src/deep/new.rs",
            },
            Row {
                out: "nothing new under the locks",
                test: "safe_remove::leftover::tests::a_file_written_until_the_locks_are_held_keeps_the_folder",
                says: " goes",
            },
            Row {
                out: "no build runs",
                test: "safe_remove::leftover::tests::a_running_build_and_a_run_that_holds_the_lane_keep_their_folders",
                says: "Ok(Gone",
            },
            Row {
                out: "no run holds the lane",
                test: "safe_remove::leftover::tests::a_running_build_and_a_run_that_holds_the_lane_keep_their_folders",
                says: "Ok(Gone",
            },
            Row {
                out: "no program uses it",
                test: "safe_remove::leftover::tests::a_process_in_the_folder_or_its_worktree_and_an_unread_process_list_keep_it",
                says: "is moved from under it",
            },
            Row {
                out: "its worktree is free",
                test: "safe_remove::leftover::tests::each_question_keeps_the_folder_also_when_it_has_no_answer",
                says: "a locked worktree, ",
            },
            Row {
                out: "asked again after the move",
                test: "safe_remove::leftover::tests::what_turns_out_to_be_used_after_the_move_is_put_back",
                says: "Ok(Gone",
            },
            Row {
                out: "no newer file is replaced",
                test: "safe_remove::leftover::tests::a_new_file_is_not_written_over_when_the_old_one_is_put_back",
                says: "Kept(",
            },
            Row {
                out: "the tree of the push is gone",
                test: "pre_push::tests::worktrees::a_build_folder_stays_when_its_tree_does_or_when_an_answer_is_missing",
                says: "stays, with its build folder",
            },
            Row {
                out: "the push has ended",
                test: "pre_push::tests::worktrees::the_build_folder_of_a_run_that_crashed_goes_with_the_next_push",
                says: "it runs: ",
            },
            Row {
                out: "only the tool of main starts it",
                test: "disk::self_clean::tests::only_mains_tool_starts_a_due_clean",
                says: "this binary was built from other sources",
            },
            Row {
                out: "prune: no build runs",
                test: "env_health::tests::real::a_held_cargo_build_lock_is_a_running_build_and_nothing_is_removed",
                says: "on an `Ok` value",
            },
            Row {
                out: "prune: not used for 2 hours",
                test: "env_health::tests::real::a_folder_that_became_busy_after_the_listing_is_judged_again_before_the_removal",
                says: "on an `Ok` value",
            },
            Row {
                out: "prune: no process inside",
                test: "env_health::tests::real::a_process_inside_or_a_process_list_that_cannot_be_read_means_busy",
                says: "on a `None` value",
            },
            Row {
                out: "prune: the worktree it serves is not live",
                test: "env_health::tests::real::a_build_folder_serving_a_locked_linked_worktree_is_live",
                says: "on an `Ok` value",
            },
            Row {
                out: "prune: git can read the worktree it serves",
                test: "env_health::tests::real::a_link_to_a_folder_where_git_fails_is_in_use",
                says: "on an `Ok` value",
            },
        ],
    );
}
