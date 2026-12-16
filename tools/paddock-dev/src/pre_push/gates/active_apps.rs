// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::{Facts, Planned};

/// The active set cannot be read (or names an app the tree does not have): every app's rows run (nothing is left out on a guess),
/// and this row is broken, so the push does not pass on it (ER-33). `None` when the set was read.
pub(super) fn active_apps_row(facts: &Facts) -> Option<Planned> {
    facts.inactive.as_ref().err().map(|why| Planned::Broken {
        id: "active-apps".into(),
        cause: why.clone(),
        next: format!(
            "fix {} (`./dev plan --ci` reads the same file and stops on it too); every app's rows ran meanwhile",
            crate::active_apps::FILE
        ),
    })
}
