//! The member audits (`member-audits` of the push gate, run only in the member gate of `./dev merge check --gates`): the nextest profile
//! that declares them is read with a TOML parser (the format's own reader, ER-42), and every clause of its filter is matched against the
//! names of this binary's own tests (`--list`, no nested nextest: that waits on the build-directory lock the outer run holds, a 120 s
//! hang measured 2026-11-17). A clause that selects nothing (a renamed audit, a typo) fails here, and so does an exclusion that no longer
//! excludes anything (ER-33). The gate's wiring and verdicts are tested in `src/pre_push/tests/`; `--no-tests=fail` turns an empty
//! selection into a failure there.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_dev::check::lex;
use paddock_dev::pre_push::gates::{AUDIT_PROFILE, split_audit_filter};
use regex::Regex;
use std::path::Path;

/// The profile's `default-filter`, read through the TOML parser.
fn filter() -> String {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(".config/nextest.toml")).unwrap();
    let doc: toml::Table = text.parse().unwrap();
    doc["profile"][AUDIT_PROFILE]["default-filter"]
        .as_str()
        .unwrap_or_else(|| panic!("profile {AUDIT_PROFILE} has no default-filter in .config/nextest.toml"))
        .to_string()
}

/// The `test(/regex/)` clauses of a filter, each with whether it is negated (`!test(...)`).
fn clauses(filter: &str) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    let mut rest = filter;
    while let Some(at) = rest.find("test(/") {
        let negated = rest[..at].ends_with('!');
        let body = &rest[at + "test(/".len()..];
        let end = body.find("/)").expect("a test(/regex/) clause is closed");
        out.push((negated, body[..end].to_string()));
        rest = &body[end + 2..];
    }
    out
}

/// Every alternative of a `^(a|b|c)::` module group on its own, so one missing module shows by name; other clauses whole.
fn parts(regex: &str) -> Vec<String> {
    let Some(open) = regex.strip_prefix("^(") else {
        return vec![regex.to_string()];
    };
    let Some((group, tail)) = open.split_once(")::") else {
        return vec![regex.to_string()];
    };
    if group.contains(['(', ')', '[']) {
        return vec![regex.to_string()];
    }
    group.split('|').map(|m| format!("^{m}::{tail}")).collect()
}

/// The names of the tests of this very binary (the `it` binary), as nextest names them (`module::test`).
fn names() -> Vec<String> {
    let exe = std::env::current_exe().unwrap();
    let out = paddock_proc::command(exe).args(["--list", "--format", "terse"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_suffix(": test").map(str::to_string))
        .collect()
}

/// Whether the clauses select the test of a name.
fn selected(clauses: &[(bool, String)]) -> impl Fn(&str) -> bool + use<> {
    let of = |negated: bool| -> Vec<Regex> {
        let these = clauses.iter().filter(|(neg, _)| *neg == negated);
        these.map(|(_, r)| Regex::new(r).unwrap()).collect()
    };
    let (takes, leaves) = (of(false), of(true));
    move |name| takes.iter().any(|r| r.is_match(name)) && !leaves.iter().any(|r| r.is_match(name))
}

/// Whether the source of a test module reads the repository, and makes no folder and starts no program: then its tests judge the files of the
/// tree, and another change can turn them red. It looks for words in the code, not in its comments. What it does not see:
/// - an audit in a module that also makes folders or starts programs (such an audit has a clause of its own in the profile);
/// - a module that reaches the repository only through a helper or macro with another name, or whose texts hold one of the words;
/// - a module in a folder below `tests/it`, and the tests of the tool's own `src`.
fn only_reads_the_tree(source: &str) -> bool {
    let code = lex::blank_ranges(source, &lex::rust::comment_ranges(source));
    let has = |words: &[&str]| words.iter().any(|w| code.contains(w));
    // `tests/it` lies four folders below the repository.
    has(&["CARGO_MANIFEST_DIR", "repo_root()", "include_str!(\"../../../../"]) && !has(&["tempdir", "TestCommand", "command(", "dev_bin::"])
}

/// A new module that [`only_reads_the_tree`] sees is refused here until a clause takes all of it (roadmap 1848). An audit that it does not see
/// has to be named in the profile by hand. The cost classes `graph_` and `tree_` stay out, because a push leaves them to CI.
#[test]
fn every_module_that_only_reads_the_tree_is_in_the_profile() {
    assert!(only_reads_the_tree(r#"fn f() { read(env!("CARGO_MANIFEST_DIR")) }"#));
    assert!(only_reads_the_tree(
        r#"const CI: &str = include_str!("../../../../.gitea/workflows/ci.yml");"#
    ));
    assert!(only_reads_the_tree(
        "// It makes no tempdir and starts no command().\nfn f() { env!(\"CARGO_MANIFEST_DIR\") }"
    ));
    assert!(!only_reads_the_tree("// It reads CARGO_MANIFEST_DIR.\nfn f() {}"));
    assert!(!only_reads_the_tree(
        r#"fn f() { env!("CARGO_MANIFEST_DIR"); tempfile::tempdir() }"#
    ));
    let whole = filter();
    let selected = selected(&clauses(&split_audit_filter(&whole).unwrap().0));
    let (mut modules, mut left_out) = (0, Vec::new());
    let tests = names();
    for entry in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it")).unwrap() {
        let path = entry.unwrap().path();
        let module = path.file_stem().unwrap().to_string_lossy().into_owned();
        let is_source = path.extension().is_some_and(|e| e == "rs");
        if !is_source || !only_reads_the_tree(&std::fs::read_to_string(&path).unwrap()) {
            continue;
        }
        modules += 1;
        let of_it = tests.iter().filter(|n| n.starts_with(&format!("{module}::")));
        left_out.extend(of_it.filter(|n| paddock_dev::test_cost::declared(n).is_none() && !selected(n)));
    }
    assert!(
        modules >= 15,
        "the modules of tests/it were not read: {modules} that only read the tree"
    );
    assert!(
        left_out.is_empty(),
        "no push runs these source audits; name their modules in the {AUDIT_PROFILE} profile (.config/nextest.toml): {left_out:?}"
    );
}

#[test]
fn every_clause_of_the_profile_selects_at_least_one_test() {
    let whole = filter();
    // The clauses of this binary's audits; the source audits of the tool's own modules are checked by the gate's tests (pre_push).
    let (f, _) = split_audit_filter(&whole).unwrap_or_else(|| panic!("the filter starts with its `binary(it)` group: {whole}"));
    let all = names();
    assert!(all.len() > 100, "the list of this binary's tests looks empty: {}", all.len());
    let found = clauses(&f);
    assert!(found.len() >= 8, "the filter was not parsed: {found:?}");
    for (negated, regex) in &found {
        for part in parts(regex) {
            let re = Regex::new(&part).unwrap_or_else(|e| panic!("`{part}` is not a regex: {e}"));
            let n = all.iter().filter(|name| re.is_match(name)).count();
            assert!(
                n > 0,
                "the {AUDIT_PROFILE} clause `{part}`{} matches none of the {} tests of this binary: it was renamed or removed (.config/nextest.toml)",
                if *negated { " (an exclusion)" } else { "" },
                all.len()
            );
        }
    }
    // The control that the list tells tests apart: the audits the review named are selected, plain unit-style modules are not.
    let selected = selected(&found);
    for audit in [
        "dev_bin::a_spawned_binary_has_the_wrapper_off",
        "cargo_target_lint::only_the_listed_files_set_the_build_folder_as_a_variable",
        "download_lint::the_lint_finds_the_flag_in_a_whole_file_and_the_tree_has_none",
        "inputs::inputs_txt_matches_cargo_metadata",
        // The dev-tool workflow's push paths against inputs.txt: a missing path pulled a member of train af from the slow row.
        "dev_tool_workflow::the_publish_workflow_runs_when_an_input_of_the_tool_changes",
        "dev_tool_workflow::the_publish_workflow_covers_every_runner_kind_ci_runs_on",
        // It was red first in a CI run (trial 12822).
        "says_none::a_view_says_that_nothing_was_found_only_through_looked",
    ] {
        assert!(
            all.iter().any(|n| n == audit) && selected(audit),
            "`{audit}` is not selected by the {AUDIT_PROFILE} profile"
        );
    }
    // A rename cannot silently drop a live or working-tree audit: every check module's `live_` and `this_working_tree_` test is selected.
    let audit_name = Regex::new(r"^check(_[a-z0-9]+)?::(live_|this_working_tree_)").unwrap();
    let check_audits: Vec<&String> = all.iter().filter(|n| audit_name.is_match(n)).collect();
    // The floor only proves the name pattern still finds the audits (a non-empty set, ER-12), not how many checks exist: dropping a
    // check removes its live test with it. Seven remain since the drop of C119, C122, C124, C125, C129 and C130 (2ff2d766f; 14 before).
    assert!(
        check_audits.len() >= 5,
        "the check modules' live and working-tree tests were not found: {check_audits:?}"
    );
    let dropped: Vec<&&String> = check_audits.iter().filter(|n| !selected(n.as_str())).collect();
    assert!(
        dropped.is_empty(),
        "these live or working-tree check tests are not selected by the {AUDIT_PROFILE} profile: {dropped:?}"
    );
    for plain in ["slots::", "locks::sync_", "worktree::"] {
        assert!(
            !all.iter().filter(|n| n.starts_with(plain)).any(|n| selected(n)),
            "`{plain}` is not an audit but is selected"
        );
    }
}
