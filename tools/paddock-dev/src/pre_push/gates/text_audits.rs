// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{SkipReason, Untouched};
use super::{Facts, Planned, app_inactive, dev_run, tests_gate};
use serde_json::Value;

/// The `text-audits` rows (user decision 270, 2026-12-05, option B; ER-33, ER-52): an inactive app's tests that read the source text of
/// files outside the app (`textAudits` in its `paddock.ci.json`, [`crate::text_audits`]) run here when the change touches a file they
/// read, because CI plans nothing of an inactive app (the shared change passed its own trial and failed only on the rule-54 run). One row
/// per app workspace runs exactly those tests (`package(=p) & test(=t)`) on this host through the one tests builder ([`tests_gate`]). An
/// active app's audits are left to its CI jobs and the `tests` row; a change that touches no read file skips the row with the reason.
/// A missing nextest is not measured, never a pass. Blocking from the start: these are the app's own established tests, not a new check; the
/// completeness of the declarations is C189's, which is report-only (ER-41). Cost measured in docs/benchmarks.md, "text-audits row".
pub(super) fn text_audits(plan: &Value, facts: &Facts) -> Vec<Planned> {
    let mut by_ws: std::collections::BTreeMap<String, Vec<crate::text_audits::Reached>> = std::collections::BTreeMap::new();
    for hit in crate::text_audits::from_plan(plan) {
        if app_inactive(facts, &hit.app) {
            by_ws.entry(hit.workspace.clone()).or_default().push(hit);
        }
    }
    if by_ws.is_empty() {
        return vec![Planned::Skip {
            id: "text-audits".into(),
            reason: SkipReason::Untouched(Untouched::TextAudits),
        }];
    }
    by_ws
        .into_iter()
        .map(|(ws, hits)| {
            let filter = hits
                .iter()
                .map(|h| format!("(package(={}) & test(={}))", h.package, h.test))
                .collect::<Vec<_>>()
                .join(" | ");
            let names: Vec<&str> = hits.iter().map(|h| h.test.as_str()).collect();
            dev_run(
                facts,
                tests_gate(
                    format!("text-audits {ws}"),
                    &ws,
                    facts,
                    &filter,
                    format!(
                        "a test that reads shared files as text failed ({}): fix the shared file or the test, then run the row again; CI does not run this app's tests (it is inactive)",
                        names.join(", ")
                    ),
                ),
            )
        })
        .collect()
}
