// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::SkipReason;
use super::{Change, Facts, Gate, Need, Planned, gate};
use crate::cargo_target;

/// The nextest profile that selects the repository-wide audits (`tools/paddock-dev/.config/nextest.toml`, its `default-filter`): the
/// one place that lists them (ER-42), so a new audit is one line there and the gate and its tests read the same list.
pub const AUDIT_PROFILE: &str = "member-audits";

/// The two parts of the audit profile's `default-filter`: the leading `(binary(it) & ( ... ))` group (the audits of `tests/it`) and the
/// rest (clauses that select tests of the tool's own modules by name: the source audits `no_source_file_*`). Pure text in, text out;
/// `None` when the filter does not start with such a group (the guards of both parts read the filter through this one function, ER-42).
pub fn split_audit_filter(filter: &str) -> Option<(String, String)> {
    let f = filter.trim();
    if !f.starts_with("(binary(it)") {
        return None;
    }
    let mut depth = 0usize;
    for (i, c) in f.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((f[..=i].to_string(), f[i + 1..].trim().to_string()));
                }
            }
            _ => {}
        }
    }
    None
}

/// The only paths no audit reads, declared once: prose of the design record. Every audit that scans the tree
/// (`safe_remove_lint`, `cargo_target_lint`, the live checks, the plan against the real graph, the registers) reads code, config,
/// registers or workflows, so a change outside this list can reach one. A path is added here only with the audit's test showing it.
pub const AUDIT_BLIND: &[&str] = &["docs/adr/", "docs/research/", "docs/plans/", "docs/planned/", "docs/wiki/"];

/// The nextest filter of a developer's push: the profile's audits minus the whole-repository cost classes (`graph_`, `tree_`), by the
/// one definition of the classes ([`crate::test_cost::Class`], ER-22). The profile's `default-filter` still applies (nextest ANDs them).
pub fn audit_dev_filter() -> String {
    let classes: Vec<String> = crate::test_cost::Class::ALL.iter().map(|c| c.filter()).collect();
    format!("not ({})", classes.join(" | "))
}

/// True when the change is known (a base is set), has files, and every file is under [`AUDIT_BLIND`]: then no audit can see it.
/// An unknown base or an empty list is never blind (fail closed, ER-33).
pub(super) fn audit_blind(change: &Change) -> bool {
    change.base.is_some() && !change.files.is_empty() && change.files.iter().all(|f| AUDIT_BLIND.iter().any(|p| f.starts_with(p)))
}

/// The audits of `tools/paddock-dev/tests/it`: tests that read the whole tree (the allow-list parity, the cargo-target lint, the
/// parity corpus, the plan against the tree, the golden checks). A member's own touched-file tests never see a clash between two
/// members' changes in them; on the merged tree they do (train 13: local-sccache's audits against golden-checked-when-made's code, the
/// allow-list parity against C135, the parity corpus against test-env-builder; each first showed in the train-wide nextest run, ER-8).
///
/// Runs in the member gate whatever changed (ER-41), and in a developer's push unless every changed file is prose no audit reads
/// ([`AUDIT_BLIND`]): the audits scan the whole tree (the tool's sources, the shared crates, conformance, the registers, the
/// workflows), so a push that skipped them let `safe_remove_lint` fail only in the train, twice on 2026-11-28 (ER-9, ER-53).
/// A developer's push runs the source audits only ([`audit_dev_filter`]: not the `graph_` and `tree_` cost classes, which are
/// about 90% of the 105 s the profile takes warm and are the planner's own reading of the real graph); the member gate runs all of
/// them (docs/benchmarks.md, "Member audits in a developer's push"). Blocking: the audits are established tests, not a new check
/// (user, 2026-11-17). `--no-tests=fail` makes a filter that selects nothing a
/// failure, never a pass (ER-33); `RUSTUP_AUTO_INSTALL=0` stops a probe from installing a toolchain (ER-45).
pub(super) fn member_audits(change: &Change, facts: &Facts) -> Planned {
    if !facts.member_gate && audit_blind(change) {
        return Planned::Skip {
            id: "member-audits".into(),
            reason: SkipReason::ProseOnly,
        };
    }
    let mut g = Gate {
        heavy: true,
        need: Need::Tool("cargo-nextest".into()),
        env: vec![("RUSTUP_AUTO_INSTALL".into(), "0".into())],
        ..gate(
            "member-audits".into(),
            "tools/paddock-dev",
            "cargo",
            &["nextest", "run", "--profile", AUDIT_PROFILE, "--locked", "--no-tests=fail"],
            4,
            format!(
                "fix the audit it names, or the change that clashes with it; re-run `cd tools/paddock-dev && cargo nextest run --profile {AUDIT_PROFILE}` (the list is the profile's default-filter in tools/paddock-dev/.config/nextest.toml)"
            ),
        )
    };
    // The build folder goes in as cargo configuration, never as `CARGO_TARGET_DIR` (sccache hashes it: crate::cargo_target). `cargo nextest`
    // is not a builtin cargo subcommand, so `with_target_dir` would not place it; nextest takes `--config` itself, after `run`.
    let dir = match (&facts.target_dir, &facts.kept_targets) {
        (Some(d), _) => Some(d.trim_end_matches('/').to_string()),
        (None, Some(k)) => Some(format!("{}/tools-paddock-dev", k.trim_end_matches('/'))),
        (None, None) => None,
    };
    if let Some(dir) = dir {
        g.args.splice(2..2, ["--config".to_string(), cargo_target::config_value(&dir)]);
    }
    if !facts.member_gate {
        g.args.extend(["-E".to_string(), audit_dev_filter()]);
    }
    // The folder it builds in, the one the `clippy` and `tests` rows of tools/paddock-dev build in too: the push's folder lock makes them
    // take turns (user decision 756b) instead of cargo's own lock, which the hang detector cannot tell from a hang.
    g.build_dir = Some(super::build_dir(facts, "tools/paddock-dev", None));
    Planned::Run(g)
}
