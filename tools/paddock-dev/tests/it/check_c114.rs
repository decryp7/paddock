//! C114 (every Cargo workspace bounds every test in nextest), ported from the JavaScript host (decision 371): the Rust check against the
//! JavaScript check's answers on fixture trees (the cases of the retired `c114-nextest-hang-bound.test.mjs`, git checkouts as there) and
//! on this tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{git, hold, live_tree_sound, tree_of};
use paddock_dev::check::c114::{bound_problem, duration_seconds, override_problems};

const WS: &str = "[workspace]\nmembers = []\n";
const BOUNDED: &str = "[profile.default]\nslow-timeout = { period = \"30s\", terminate-after = 4 }\n";

/// A git checkout of `files`, everything added.
fn tracked(files: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tree_of(files);
    git(d.path(), &["init", "-q"]);
    git(d.path(), &["add", "."]);
    d
}

fn waived(extra: &str) -> String {
    format!("{BOUNDED}\n# waiver: why\n[[profile.default.overrides]]\nfilter = \"all()\"\n{extra}\n")
}

#[test]
fn durations_and_the_default_profile() {
    assert_eq!(duration_seconds("30s"), 30.0);
    assert_eq!(duration_seconds("2m"), 120.0);
    assert_eq!(duration_seconds("2min"), 120.0);
    assert!(duration_seconds("soon").is_nan());
    assert_eq!(bound_problem(BOUNDED), None);
    assert!(
        bound_problem("[profile.ci]\nretries = 0\n")
            .unwrap()
            .contains("no [profile.default]")
    );
    assert!(
        bound_problem("[profile.default]\ntest-threads = -1\n")
            .unwrap()
            .contains("no slow-timeout")
    );
    assert!(
        bound_problem("[profile.default]\nslow-timeout = \"30s\"\n")
            .unwrap()
            .contains("no terminate-after")
    );
    assert!(
        bound_problem("[profile.default]\nslow-timeout = { period = \"30s\", terminate-after = 10 }\n")
            .unwrap()
            .contains("300 s")
    );
    assert!(
        bound_problem("[profile.default]\ntest-threads = -1\n[profile.ci]\nslow-timeout = { period = \"30s\", terminate-after = 2 }\n")
            .unwrap()
            .contains("no slow-timeout")
    );
}

#[test]
fn every_override_that_sets_a_slow_timeout_is_judged() {
    assert!(override_problems(&waived("slow-timeout = { period = \"60s\", terminate-after = 8 }")).is_empty());
    assert!(override_problems(&waived("test-group = \"g\"")).is_empty());
    let bare =
        format!("{BOUNDED}\n[[profile.ci.overrides]]\nfilter = \"all()\"\nslow-timeout = {{ period = \"30s\", terminate-after = 2 }}\n");
    assert!(override_problems(&bare)[0].1.contains("ci override sets a slow-timeout without"));
    let apart =
        format!("{BOUNDED}\n# waiver: why\n\n[[profile.ci.overrides]]\nslow-timeout = {{ period = \"30s\", terminate-after = 2 }}\n");
    assert!(override_problems(&apart)[0].1.contains("waiver"));
    assert!(
        override_problems(&waived("slow-timeout = \"30s\""))[0]
            .1
            .contains("no terminate-after")
    );
    assert!(override_problems(&waived("slow-timeout = { period = \"60s\", terminate-after = 60 }")).is_empty());
    assert!(
        override_problems(&waived("slow-timeout = { period = \"60s\", terminate-after = 61 }"))[0]
            .1
            .contains("3660 s")
    );
    let bench = "# waiver: benchmarks\n[[profile.bench.overrides]]\nfilter = \"all()\"\nslow-timeout = { period = \"60s\", terminate-after = 30 }\n";
    assert!(override_problems(bench).is_empty());
    assert!(
        override_problems(&bench.replace("terminate-after = 30 ", ""))[0]
            .1
            .contains("no terminate-after")
    );
}

#[test]
fn a_missing_unbounded_or_over_long_default_fails() {
    hold(
        "c114-no-config",
        "C114",
        tracked(&[("a/Cargo.toml", WS), ("a/Cargo.lock", "")]).path(),
    );
    hold(
        "c114-loose",
        "C114",
        tracked(&[
            ("a/Cargo.toml", WS),
            ("a/Cargo.lock", ""),
            ("a/.config/nextest.toml", "[profile.default]\ntest-threads = -1\n"),
        ])
        .path(),
    );
    hold(
        "c114-long",
        "C114",
        tracked(&[
            ("a/Cargo.toml", WS),
            ("a/Cargo.lock", ""),
            (
                "a/.config/nextest.toml",
                "[profile.default]\nslow-timeout = { period = \"30s\", terminate-after = 10 }\n",
            ),
        ])
        .path(),
    );
}

#[test]
fn bounded_workspaces_shared_demo_configs_and_exempt_folders_pass() {
    hold(
        "c114-good",
        "C114",
        tracked(&[
            ("crates/Cargo.toml", WS),
            ("crates/Cargo.lock", ""),
            ("crates/.config/nextest.toml", BOUNDED),
            ("crates/.config/nextest-demos.toml", BOUNDED),
            (
                "apps/demo/paddock.ci.json",
                "{\"nextestConfig\": \"crates/.config/nextest-demos.toml\"}",
            ),
            ("apps/demo/src-tauri/Cargo.toml", WS),
            ("apps/demo/src-tauri/Cargo.lock", ""),
            (
                "apps/demo2/paddock.ci.json",
                "{\"nextestConfig\": \"./crates/.config/nextest-demos.toml\"}",
            ),
            ("apps/demo2/src-tauri/Cargo.toml", WS),
            ("apps/demo2/src-tauri/Cargo.lock", ""),
            ("apps/x/fuzz/Cargo.toml", WS),
            ("apps/x/fuzz/Cargo.lock", ""),
            ("apps/x/vendor/t/Cargo.toml", WS),
            ("apps/x/vendor/t/Cargo.lock", ""),
            ("b/Cargo.toml", "[package]\nname = \"b\"\n"),
            ("b/Cargo.lock", ""),
        ])
        .path(),
    );
    hold(
        "c114-shared-unbounded",
        "C114",
        tracked(&[
            ("crates/.config/nextest-demos.toml", "[profile.default]\ntest-threads = -1\n"),
            (
                "apps/demo/paddock.ci.json",
                "{\"nextestConfig\": \"crates/.config/nextest-demos.toml\"}",
            ),
            ("apps/demo/src-tauri/Cargo.toml", WS),
            ("apps/demo/src-tauri/Cargo.lock", ""),
        ])
        .path(),
    );
}

#[test]
fn outside_a_git_checkout_it_is_not_measured() {
    hold(
        "c114-no-git",
        "C114",
        tree_of(&[("a/Cargo.toml", WS), ("a/Cargo.lock", ""), ("a/.config/nextest.toml", BOUNDED)]).path(),
    );
}

#[test]
fn an_untracked_lockfile_counts_and_a_config_gone_from_the_tree_is_reported() {
    let d = tracked(&[("x.txt", "x\n")]);
    std::fs::create_dir_all(d.path().join("new")).unwrap();
    std::fs::write(d.path().join("new/Cargo.toml"), WS).unwrap();
    std::fs::write(d.path().join("new/Cargo.lock"), "").unwrap();
    hold("c114-untracked", "C114", d.path());
    let gone = tracked(&[("a/Cargo.toml", WS), ("a/Cargo.lock", ""), ("a/.config/nextest.toml", BOUNDED)]);
    std::fs::remove_file(gone.path().join("a/.config/nextest.toml")).unwrap();
    hold("c114-gone", "C114", gone.path());
}

#[test]
fn an_override_problem_has_its_line() {
    let cfg =
        format!("{BOUNDED}\n[[profile.ci.overrides]]\nfilter = \"all()\"\nslow-timeout = {{ period = \"30s\", terminate-after = 2 }}\n");
    hold(
        "c114-override",
        "C114",
        tracked(&[("a/Cargo.toml", WS), ("a/Cargo.lock", ""), ("a/.config/nextest.toml", &cfg)]).path(),
    );
}

#[cfg(unix)]
#[test]
fn a_config_it_cannot_read_is_not_measured() {
    use std::os::unix::fs::PermissionsExt;
    let d = tracked(&[("a/Cargo.toml", WS), ("a/Cargo.lock", ""), ("a/.config/nextest.toml", BOUNDED)]);
    let p = d.path().join("a/.config/nextest.toml");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&p).is_ok() {
        eprintln!("this user reads a mode 000 file, so the blind case cannot be made here");
        return;
    }
    // The JavaScript check crashed on it (readFileSync threw): the port reports not measured.
    let got = crate::recorded::scrub(crate::ported::rust_answer("C114", d.path(), "fixture"));
    assert!(
        got["findings"].as_array().unwrap().iter().any(|f| f["outcome"] == "not-measured"),
        "{got}"
    );
    let want = crate::recorded::expect("c114-blind-config", &got);
    assert_eq!(got, want);
}

#[test]
fn live_c114_tree_run_is_sound() {
    live_tree_sound("C114");
}
