//! The clean-up's own tests behind the fence, with nothing taken out (roadmap 1116). Only on a `measure/` branch, which never lands.

#[test]
fn build_the_tests_of_the_clean_up_are_green_behind_the_fence() {
    paddock_testkit::build_cost::charge("the clean-up's tests, some of which build an empty program");
    super::fence::all_green(&|name| {
        (name.starts_with("safe_remove::") && !name.contains("::fence_suite::"))
            || name.starts_with("pre_push::tests::worktrees::")
            || name.starts_with("disk::self_clean::")
            // The prune of a nearly full disk.
            || name.starts_with("env_health::")
    });
}
