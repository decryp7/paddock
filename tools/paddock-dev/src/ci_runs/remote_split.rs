//! The two halves of a `Split` gate row (user decision 481a, ER-52; docs/plans/remote-gate-rows.md): the Linux job runs every reached
//! package, the Mac keeps only the packages whose tests behave differently per OS (the placement derived from the code,
//! [`crate::host_test_plan`]). Pure: the reach and the placement are passed in.
//!
//! Fail closed (ER-33): a workspace with no placement (not scoped, or one that could not be read) keeps the whole row on the Mac, as it
//! ran before, and sends nothing to the runner, because a half of an unknown split would let a package run nowhere.

use crate::host_test_plan::{HostScope, and_filters};
use crate::plan_ci::package_filterset;

/// Where each half of one row runs, as nextest filtersets (empty: every test).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Halves {
    /// The whole row stays on the Mac with `filter` (no placement is known, or nothing gains from the runner).
    LocalOnly {
        /// The filterset the row ran with before.
        filter: String,
    },
    /// The runner runs `remote`; the Mac runs `mac`, or nothing when no reached package is OS-specific.
    Split {
        /// What the Linux job runs: everything the row reached.
        remote: String,
        /// What the Mac keeps; `None`: no package of the reach behaves differently per OS.
        mac: Option<String>,
    },
}

/// The halves of a row whose reach is `reached_filter` (the packages `reached_names` when the plan names them) in a workspace whose
/// host placement is `scope` (`None`: no placement).
pub fn halves(reached_filter: &str, reached_names: Option<&[String]>, scope: Option<&HostScope>) -> Halves {
    let local = || Halves::LocalOnly {
        filter: reached_filter.to_string(),
    };
    let Some(scope) = scope else { return local() };
    let remote = reached_filter.to_string();
    if scope.packages.is_empty() {
        // A one-crate workspace is placed by test-name prefix: the Mac keeps the reach narrowed by the placement's filter.
        if scope.filter.is_empty() {
            return local();
        }
        return Halves::Split {
            remote,
            mac: Some(and_filters(reached_filter, &scope.filter)),
        };
    }
    match reached_names {
        // The reach is the whole workspace (no list): the Mac keeps the OS-specific packages.
        // The row's own filter (an audit's `package(..) & test(..)`, the reach's package list) narrows every branch: the Mac half is a subset
        // of the row, never more than it (a Mac half wider than the row runs tests the row never asked for).
        None => Halves::Split {
            remote,
            mac: Some(and_filters(&scope.filterset(), reached_filter)),
        },
        Some(names) => {
            let kept: Vec<String> = names.iter().filter(|n| scope.packages.contains(n)).cloned().collect();
            let mac = (!kept.is_empty()).then(|| and_filters(&and_filters(&package_filterset(&kept), &scope.filter), reached_filter));
            Halves::Split { remote, mac }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(packages: &[&str], filter: &str) -> HostScope {
        HostScope {
            packages: packages.iter().map(|s| s.to_string()).collect(),
            filter: filter.to_string(),
        }
    }

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_placement_keeps_the_whole_row_on_the_mac() {
        let h = halves("package(=a)", Some(&names(&["a"])), None);
        assert_eq!(
            h,
            Halves::LocalOnly {
                filter: "package(=a)".into()
            }
        );
    }

    #[test]
    fn the_runner_gets_the_whole_reach_and_the_mac_only_the_os_specific_packages_of_it() {
        let h = halves(
            "package(=a) | package(=b)",
            Some(&names(&["a", "b"])),
            Some(&scope(&["b", "z"], "")),
        );
        assert_eq!(
            h,
            Halves::Split {
                remote: "package(=a) | package(=b)".into(),
                mac: Some("(package(=b)) & (package(=a) | package(=b))".into())
            }
        );
    }

    #[test]
    fn a_reach_with_no_os_specific_package_leaves_the_mac_nothing() {
        let h = halves("package(=a)", Some(&names(&["a"])), Some(&scope(&["z"], "")));
        assert_eq!(
            h,
            Halves::Split {
                remote: "package(=a)".into(),
                mac: None
            }
        );
    }

    #[test]
    fn an_unlisted_reach_gives_the_mac_the_whole_placement_and_a_module_scope_narrows_the_reach() {
        let h = halves("", None, Some(&scope(&["b"], "")));
        assert_eq!(
            h,
            Halves::Split {
                remote: String::new(),
                mac: Some("package(=b)".into())
            }
        );
        let h = halves(
            "package(=paddock-dev)",
            Some(&names(&["paddock-dev"])),
            Some(&scope(&[], "test(/^(?:pre_push::)/)")),
        );
        assert_eq!(
            h,
            Halves::Split {
                remote: "package(=paddock-dev)".into(),
                mac: Some("(package(=paddock-dev)) & (test(/^(?:pre_push::)/))".into())
            }
        );
    }

    #[test]
    fn the_mac_half_is_always_anded_with_the_rows_own_reached_filter_in_every_branch() {
        // An audit-shaped filter: one test of one package, no package list in the reach.
        let audit = "package(=p) & test(=t::reads_a_file)";
        let h = halves(audit, None, Some(&scope(&["p", "q"], "")));
        let Halves::Split { remote, mac } = h else { panic!("{h:?}") };
        assert_eq!(remote, audit);
        let mac = mac.expect("the Mac keeps the OS-specific packages");
        assert!(mac.contains(audit), "the Mac half must narrow to the row's own filter: {mac}");
        // The same with a package list and with a module placement.
        let h = halves(audit, Some(&names(&["p"])), Some(&scope(&["p"], "")));
        let Halves::Split { mac, .. } = h else { panic!() };
        assert!(mac.unwrap().contains(audit));
        let h = halves(audit, Some(&names(&["p"])), Some(&scope(&[], "test(/^(?:a::)/)")));
        let Halves::Split { mac, .. } = h else { panic!() };
        assert!(mac.unwrap().contains(audit));
    }

    #[test]
    fn a_scope_that_selects_nothing_in_particular_is_not_a_split() {
        assert!(matches!(halves("", None, Some(&scope(&[], ""))), Halves::LocalOnly { .. }));
    }
}
