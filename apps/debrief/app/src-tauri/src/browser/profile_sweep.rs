//! Which throwaway browser profiles the start-up sweep must keep (ADR 0136, P2). A profile folder's name carries the
//! process that made it (`chromium_driver::launch::profile_owner`); a profile whose owner may still run stays whatever its age,
//! because the folder's own change time does not move while a browser writes below it. A name without an owner (an older
//! folder, or any other name) goes by age alone, as before. Only the main instance sweeps (`app_dirs::sweep_in_background`).
//!
//! A browser that outlives its dead owner by a day can lose its profile: nobody uses it then, and `paddock_proc` ends it with
//! its owner.

use chromium_driver::launch::{profile_owner, PROFILE_PREFIX};
use paddock_proc::Presence;

/// Whether the profile folder `name` has an owner whose process may still run. `presence` looks at one pid (injected); an
/// owner it cannot look at counts as running ([`Presence::may_be_alive`]). A name without an owner has none to keep it.
pub(super) fn owner_may_be_alive(name: &str, presence: &dyn Fn(u32) -> Presence) -> bool {
    profile_owner(name).is_some_and(|pid| presence(pid).may_be_alive())
}

/// [`owner_may_be_alive`] over the OS process table: the keep predicate of the start-up sweep.
pub(super) fn owner_may_be_alive_now(name: &str) -> bool {
    owner_may_be_alive(name, &paddock_proc::presence)
}

/// A throwaway profile older than this was left by a run that ended badly (unless its owner may still run).
const STALE_PROFILE_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// The start-up sweep of the throwaway profiles in `base`, on its own thread: the one place that wires the prefix, the age and
/// the owner check together (`init` calls only this). `None` when this is not the main instance.
pub(super) fn start(base: std::path::PathBuf, main_instance: bool) -> Option<std::thread::JoinHandle<usize>> {
    crate::app_dirs::sweep_in_background(
        base,
        Some(PROFILE_PREFIX),
        STALE_PROFILE_AGE,
        "stale browser profiles",
        owner_may_be_alive_now,
        main_instance,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::time::{Duration, SystemTime};

    const DAY: Duration = Duration::from_secs(24 * 3600);

    /// A profile folder `name` in `base` whose own last change is 25 h old.
    fn old_profile(base: &std::path::Path, name: &str) -> std::path::PathBuf {
        let profile = base.join(name);
        std::fs::create_dir_all(profile.join("Default")).unwrap();
        std::fs::write(profile.join("Default").join("History"), b"invented").unwrap();
        crate::app_dirs::set_folder_mtime(&profile, SystemTime::now() - DAY - Duration::from_secs(3600)).unwrap();
        profile
    }

    fn sweep(base: &std::path::Path, presence: &'static dyn Fn(u32) -> Presence) {
        let keep = move |n: &str| owner_may_be_alive(n, presence);
        crate::app_dirs::sweep_old_at(base, Some(PROFILE_PREFIX), DAY, SystemTime::now(), "stale browser profiles", &keep);
    }

    /// E7 (the repro of `test/live-loss-repros`, 789cc4a53, with the owner in the name): a throwaway profile whose own last change
    /// is 25 h old, with a live browser holding a file in it, is removed by age.
    #[test]
    fn a_profile_with_a_live_browser_in_it_is_not_swept_for_its_age() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let base = TempDir::new("loss-profiles");
        let profile = old_profile(&base.0, &format!("chromium-driver-{}-s0-AbC123", std::process::id()));
        let held = std::fs::OpenOptions::new()
            .append(true)
            .open(profile.join("Default").join("History"))
            .unwrap();

        let keep = |n: &str| owner_may_be_alive_now(n);
        crate::app_dirs::sweep_old_at(
            &base.0,
            Some(PROFILE_PREFIX),
            DAY,
            SystemTime::now(),
            "stale browser profiles",
            &keep,
        );

        drop(held);
        assert!(profile.is_dir(), "the sweep removed a profile a live browser has a file open in");
    }

    /// The wiring (review finding 14): the sweep `init` starts keeps a profile of this live process whatever its age, and does
    /// not run at all in a separate instance.
    #[test]
    fn the_started_sweep_keeps_a_live_owners_profile_and_skips_a_separate_instance() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let base = TempDir::new("profile-start");
        let live = old_profile(&base.0, &format!("{PROFILE_PREFIX}{}-s0-AbC123", std::process::id()));
        let aged_no_owner = old_profile(&base.0, &format!("{PROFILE_PREFIX}AbC123"));
        assert!(start(base.0.clone(), false).is_none(), "a separate instance must not sweep");
        assert!(live.is_dir() && aged_no_owner.is_dir());
        let removed = start(base.0.clone(), true).expect("main instance").join().unwrap();
        assert_eq!(removed, 1, "only the profile without an owner goes");
        assert!(live.is_dir(), "the started sweep removed a live owner's profile");
        assert!(!aged_no_owner.exists());
    }

    #[test]
    fn a_profile_of_a_dead_owner_over_a_day_goes() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let base = TempDir::new("profile-dead-owner");
        let profile = old_profile(&base.0, "chromium-driver-4242-s0-AbC123");
        sweep(&base.0, &|_| Presence::Gone);
        assert!(!profile.exists());
    }

    /// The age is the second condition: a young profile of a dead owner stays.
    #[test]
    fn a_dead_owners_young_profile_stays() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let base = TempDir::new("profile-dead-young");
        let profile = base.0.join("chromium-driver-4242-s0-AbC123");
        std::fs::create_dir_all(&profile).unwrap();
        sweep(&base.0, &|_| Presence::Gone);
        assert!(profile.is_dir());
    }

    #[test]
    fn an_unreadable_process_table_keeps_every_owned_profile() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let base = TempDir::new("profile-unknown-table");
        let profile = old_profile(&base.0, "chromium-driver-4242-s0-AbC123");
        sweep(&base.0, &|_| Presence::Unknown);
        assert!(profile.is_dir());
    }

    /// A name without the strict pattern has no owner: it goes by age, whatever the process table says.
    #[test]
    fn an_old_name_goes_by_age() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let base = TempDir::new("profile-old-name");
        for name in [
            "chromium-driver-AbC123",
            "chromium-driver-42-AbC123",
            "chromium-driver-42-s-AbC",
            "chromium-driver-42-s7-",
            "chromium-driver-x-s7-a",
        ] {
            old_profile(&base.0, name);
        }
        sweep(&base.0, &|_| Presence::Running);
        assert_eq!(
            std::fs::read_dir(&base.0).unwrap().count(),
            0,
            "every name without an owner went by age"
        );
    }

    #[test]
    fn the_owner_pattern_is_strict() {
        assert_eq!(profile_owner("chromium-driver-42-s123-AbC"), Some(42));
        assert_eq!(profile_owner("chromium-driver-42-s0-a-b"), Some(42));
        for bad in [
            "chromium-driver-",
            "chromium-driver-42",
            "chromium-driver-42-s1",
            "chromium-driver-42-s7-",
            "chromium-driver-42-s-a",
            "chromium-driver--s1-a",
            "other-42-s1-a",
            "chromium-driver-4294967296-s1-a",
        ] {
            assert_eq!(profile_owner(bad), None, "{bad}");
        }
    }
}
