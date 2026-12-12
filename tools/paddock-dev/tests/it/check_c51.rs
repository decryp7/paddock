//! C51 (starts are judged on run state, not on a fixed wait; report-only), ported from the JavaScript host (decision 371): the Rust
//! check against the JavaScript check's answers on fixture trees (the cases of the retired `c51-start-waits.test.mjs`) and on this
//! working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c51::start_waits;

fn lines(t: &str) -> Vec<usize> {
    start_waits(t).into_iter().map(|s| s.line).collect()
}

#[test]
fn c51_flags_a_fixed_start_constant_field_and_a_wait_inside_a_start_function() {
    assert_eq!(lines("pub const START_LIMIT: Duration = Duration::from_secs(20);\n"), [1]);
    assert_eq!(
        lines("struct O {\n    pub spawn_timeout: Duration,\n    pub ready_deadline: Option<Duration>,\n}\n"),
        [2, 3]
    );
    assert_eq!(
        lines(
            "fn start_agent() {\n    let end = Deadline::after(clock, d);\n    rx.recv_timeout(d);\n}\nfn other() {\n    rx.recv_timeout(d);\n}\n"
        ),
        [2, 3]
    );
    assert_eq!(lines("fn launch() {\n    let t = Instant::now() + d;\n}\n"), [2]);
    assert_eq!(lines("static SPAWN_WAIT: std::time::Duration = D;\n"), [1]);
}

#[test]
fn c51_passes_waived_sites_the_judge_other_names_and_test_modules() {
    for src in [
        "// cap: the render allowance a user sets in Settings\npub const START_LIMIT: Duration = D;\n",
        "pub const START_LIMIT: Duration = D; // external: the OS decides\n",
        "fn start() {\n    // pace: a poll interval, bounds nothing\n    rx.recv_timeout(POLL);\n}\n",
        "let p: Patience = Patience::default(); // START_LIMIT: Duration\n",
        "const POLL: Duration = D;\nconst CLOSE_GRACE: Duration = D;\npub start_page: String,\n",
        "// const START_LIMIT: Duration = D;\nfn a() { let s = \"START_LIMIT: Duration\"; }\n",
        "fn a() {}\n#[cfg(test)]\nmod tests {\n    const START_LIMIT: Duration = D;\n    fn start() { rx.recv_timeout(d); }\n}\n",
        "fn start() {\n}\nfn later() {\n    rx.recv_timeout(d);\n}\n",
    ] {
        assert!(lines(src).is_empty(), "{src}");
    }
}

#[test]
fn c51_sees_code_after_a_test_module_and_does_not_flag_connect_functions() {
    assert_eq!(
        lines("#[cfg(test)]\nmod tests {\n    const START_LIMIT: Duration = D;\n}\npub const SPAWN_TIMEOUT: Duration = D;\n"),
        [5]
    );
    assert!(
        lines(
            "fn connect_pipe() {\n    rx.recv_timeout(d);\n}\nfn start_launchctl_job() {\n    // pace: poll\n    rx.recv_timeout(d);\n}\n"
        )
        .is_empty()
    );
}

#[test]
fn c51_does_not_take_a_function_that_merely_begins_with_a_start_word() {
    assert!(lines("fn launchctl(d: Duration) {\n    rx.recv_timeout(d);\n}\nfn starting_up() {\n    rx.recv_timeout(d);\n}\n").is_empty());
    assert_eq!(lines("fn launch() {\n    rx.recv_timeout(d);\n}\n"), [2]);
    assert_eq!(lines("fn launch_agent() {\n    rx.recv_timeout(d);\n}\n"), [2]);
}

/// A test module whose text holds a character outside the Basic Multilingual Plane (two UTF-16 units) is still blanked to its end.
#[test]
fn c51_a_test_module_with_a_wide_character_is_blanked_to_its_closing_brace() {
    assert_eq!(
        lines(
            "#[cfg(test)]\nmod tests {\n    const S: &str = \"\u{1F600}\";\n    const START_LIMIT: Duration = D;\n}\npub const SPAWN_TIMEOUT: Duration = D;\n"
        ),
        [6]
    );
}

#[test]
fn c51_through_the_runner_warnings_only_for_source_in_scope_only() {
    let bad = "pub const START_LIMIT: Duration = D;\n";
    let d = tree_of(&[
        ("crates/a/src/lib.rs", bad),
        ("apps/x/crates/y/src/lib.rs", bad),
        ("apps/x/app/src-tauri/src/l.rs", bad),
        ("tools/t/src/main.rs", bad),
        ("crates/a/tests/t.rs", bad),
        ("crates/a/examples/e.rs", bad),
        ("ui/other.rs", bad),
        ("crates/a/src/ok.rs", "// cap: product rule\nconst START_LIMIT: Duration = D;\n"),
    ]);
    hold("c51-runner", "C51", d.path());
}

#[test]
fn live_c51_tree_run_is_sound() {
    live_tree_sound("C51");
}

/// ER-33: a source the check lists but cannot read. The JavaScript check skipped it (`!text`) and passed; the port reports "not measured".
#[cfg(unix)]
#[test]
fn c51_an_unreadable_source_is_not_measured_where_the_javascript_passed_over_it() {
    crate::ported::blind(
        "c51-blind-source",
        "C51",
        &[("crates/a/src/lib.rs", "pub const START_LIMIT: Duration = D;\n")],
        "crates/a/src/lib.rs",
        "JS: ctx.read is null, the file is skipped, clean",
    );
}
