//! The clean-up's own tests behind the fence, with nothing taken out (roadmap 1116). Only on a `measure/` branch, which never lands.

/// Whether a test of the library is one of the clean-up's: the daily clean, the push, and the prune of a nearly full disk.
pub fn of_the_clean_up(name: &str) -> bool {
    let itself = ["::fence_suite::", "::guards::"].iter().any(|n| name.contains(n));
    let of = [
        "safe_remove::",
        "pre_push::tests::worktrees::",
        "disk::self_clean::",
        "env_health::",
    ];
    !itself && of.iter().any(|n| name.starts_with(n))
}

#[test]
fn build_the_tests_of_the_clean_up_are_green_behind_the_fence() {
    paddock_testkit::build_cost::charge("the clean-up's tests, some of which build an empty program");
    super::fence::all_green(&of_the_clean_up);
}
