//! C128 (a test takes a recorded pid's identity through the kit, never `ProcessId::of`), ported from the JavaScript host (decision 371):
//! the Rust check against the JavaScript check's answers on fixture trees (the cases of the retired `c128-recorded-pid.test.mjs`) and on
//! this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c128::recorded_pid_sites;

fn lines(text: &str) -> Vec<usize> {
    recorded_pid_sites(text, "crates/a/tests/it/x.rs")
}

fn lines_in(text: &str, file: &str) -> Vec<usize> {
    recorded_pid_sites(text, file)
}

#[test]
fn c128_a_pid_parsed_from_a_file_or_output_then_process_id_of() {
    assert_eq!(
        lines(
            "fn t() {\n    let id = poll_for(\"pid\", || {\n        let pid = std::fs::read_to_string(f).ok()?.trim().parse::<u32>().ok()?;\n        paddock_proc::ProcessId::of(pid)\n    });\n}\n"
        ),
        [4]
    );
    assert_eq!(
        lines(
            "fn t() {\n    let pid: u32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();\n    started.push(ProcessId::of(pid).unwrap());\n}\n"
        ),
        [3]
    );
    assert_eq!(
        lines("fn t() {\n    let (pid, dir) = (ProcessId::of(pid.parse().unwrap()).unwrap(), x);\n}\n"),
        [2]
    );
    assert_eq!(
        lines("fn t() {\n    let id = text.trim().parse::<u32>().ok().and_then(paddock_proc::ProcessId::of);\n}\n"),
        [2],
        "passed as a function"
    );
}

#[test]
fn c128_a_child_the_test_holds_other_functions_production_code_comments_strings_and_waivers_are_fine() {
    assert!(lines("fn t() {\n    let child = cmd.spawn().unwrap();\n    let id = ProcessId::of(child.id()).unwrap();\n}\n").is_empty());
    assert!(
        lines("fn a() {\n    let pid: u32 = s.parse().unwrap();\n}\nfn b(pid: u32) {\n    let id = ProcessId::of(pid);\n}\n").is_empty(),
        "a binding in another function is not followed (a known gap)"
    );
    assert!(
        lines("fn t() {\n    let pid = s.parse().unwrap();\n    let pid = child.id();\n    let id = ProcessId::of(pid);\n}\n").is_empty(),
        "the last binding counts"
    );
    assert!(lines("fn t() {\n    // ProcessId::of(s.parse().unwrap())\n    let s = \"ProcessId::of(x.parse())\";\n}\n").is_empty());
    assert!(
        lines("fn t() {\n    // conformance: recorded-pid — the writer blocks on stdin, which this test holds\n    let id = ProcessId::of(s.parse().unwrap());\n}\n")
            .is_empty()
    );
    assert!(
        lines("fn t() {\n    let id = ProcessId::of_recorded(s.parse().unwrap(), ms);\n}\n").is_empty(),
        "of_recorded is the fix"
    );
    let site = "fn t() {\n    let id = ProcessId::of(s.parse().unwrap());\n}\n";
    assert!(
        lines_in(site, "crates/a/src/lib.rs").is_empty(),
        "production code without a test module"
    );
    assert_eq!(
        lines_in(
            "fn p() {\n    let id = ProcessId::of(s.parse().unwrap());\n}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        let id = ProcessId::of(s.parse().unwrap());\n    }\n}\n",
            "crates/a/src/lib.rs"
        ),
        [7],
        "a test module from its start"
    );
    assert!(
        lines_in(site, "crates/paddock-testkit-start/src/recorded.rs").is_empty(),
        "the kit itself"
    );
}

#[test]
fn c128_a_test_module_behind_cfg_all_unix_test_or_cfg_any_test_is_read_too() {
    let body = "mod tests {\n    fn t() {\n        let id = ProcessId::of(s.parse().unwrap());\n    }\n}\n";
    assert_eq!(
        lines_in(&format!("fn p() {{}}\n#[cfg(all(unix, test))]\n{body}"), "crates/a/src/lib.rs"),
        [5]
    );
    assert_eq!(
        lines_in(
            &format!("fn p() {{}}\n#[cfg(any(test, feature = \"testing\"))]\n{body}"),
            "crates/a/src/lib.rs"
        ),
        [5]
    );
    assert!(
        lines_in(
            &format!("fn p() {{}}\n#[cfg(all(unix, not(windows)))]\n{body}"),
            "crates/a/src/lib.rs"
        )
        .is_empty(),
        "a cfg without test is production code"
    );
}

#[test]
fn c128_by_item_in_both_directions() {
    let site = "let id = ProcessId::of(s.parse().unwrap());";
    let prod = format!("fn p() {{\n    {site}\n}}\n");
    let test_mod = format!("#[cfg(test)]\nmod tests {{\n    fn t() {{\n        {site}\n    }}\n}}\n");
    assert_eq!(
        lines_in(&format!("{test_mod}{prod}"), "crates/a/src/lib.rs"),
        [4],
        "only the line inside the test module"
    );
    let helper = format!("#[cfg(all(unix, test))]\nfn helper() {{\n    {site}\n}}\n");
    assert_eq!(
        lines_in(&format!("{prod}{helper}{test_mod}"), "crates/a/src/lib.rs"),
        [6, 11],
        "the production site on line 2 is not read"
    );
}

/// The four paddock-proc sites, without their old waiver, are flagged, and no file of the crate carries the excuse any more.
#[test]
fn c128_paddock_procs_own_tests_take_no_cycle_waiver() {
    let old = "fn t() {\n    let out = x;\n    ids.push(ProcessId::of(p.parse().unwrap()).unwrap());\n}\n";
    assert_eq!(lines_in(old, "crates/paddock-proc/src/guardian/unix/tests.rs"), [3]);
    assert_eq!(lines_in(old, "crates/paddock-proc/tests/it/scope.rs"), [3]);
    let files = paddock_dev::check::tree::Tree::open(&crate::check::repo_root());
    let waived: Vec<String> = files
        .files()
        .iter()
        .filter(|f| f.starts_with("crates/paddock-proc/") && f.ends_with(".rs"))
        .filter(|f| {
            files.read(f).is_some_and(|t| {
                t.lines()
                    .any(|l| l.find("recorded-pid").is_some_and(|i| l[i..].contains("(a cycle)")))
            })
        })
        .cloned()
        .collect();
    assert!(
        waived.is_empty(),
        "use paddock_proc::recorded (descendant_of, printed) instead of a \"cannot use paddock-testkit-start\" waiver: {waived:?}"
    );
}

#[test]
fn c128_through_the_runner_a_test_file_and_a_test_item_are_read_a_waiver_and_a_child_are_not() {
    let d = tree_of(&[
        (
            "crates/a/tests/a.rs",
            "fn t() {\n    let pid: u32 = s.parse().unwrap();\n    let id = ProcessId::of(pid);\n}\n",
        ),
        ("crates/a/tests/b.rs", "fn t() {\n    let id = ProcessId::of(child.id());\n}\n"),
        (
            "crates/a/tests/c.rs",
            "fn t() {\n    // conformance: recorded-pid — held by this test\n    let id = ProcessId::of(s.parse().unwrap());\n}\n",
        ),
        (
            "crates/a/src/lib.rs",
            "fn p() { let id = ProcessId::of(s.parse().unwrap()); }\n#[cfg(test)]\nmod t {\n    fn x() { ProcessId::of(s.parse().unwrap()); }\n}\n",
        ),
        (
            "crates/paddock-testkit-start/src/recorded.rs",
            "fn k() { ProcessId::of(s.parse().unwrap()); }\n",
        ),
        ("notes.md", "ProcessId::of(s.parse())\n"),
    ]);
    hold("c128-runner", "C128", d.path());
}

#[test]
fn live_c128_tree_run_is_sound() {
    live_tree_sound("C128");
}

/// ER-33: a Rust source the check lists but cannot read. The JavaScript check skipped it (`!text`) and passed; the port reports "not
/// measured".
#[cfg(unix)]
#[test]
fn c128_an_unreadable_source_is_not_measured_where_the_javascript_passed_over_it() {
    crate::ported::blind_unreadable(
        "c128-blind-source",
        "C128",
        &[(
            "crates/a/tests/a.rs",
            "fn t() {\n    let id = ProcessId::of(s.parse().unwrap());\n}\n",
        )],
        "crates/a/tests/a.rs",
        "JS: ctx.read is null, the file is skipped, clean",
    );
}
