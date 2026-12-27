use super::*;
use crate::pre_push::exec::{RealExec, decide};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

fn stand_in(d: &Path) -> RealExec {
    let bin = d.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(d.join("apps/pitwall")).unwrap();
    use paddock_testkit::{Actions, Case, StandIn};
    let calls = d.join("calls").display().to_string();
    let categories = ["advisories", "licenses", "bans", "sources"];
    for name in ["cargo", "cargo-deny"] {
        let mut tool = StandIn::new(&bin, name).answers(Actions::new().appends_with(&calls, "{args}\n"));
        // Licences first and advisories after, so the later case is asked first (as the script checked advisories first). A
        // finding fails a `deny` call that names its category, or none (all four are checked then).
        for (file, category, message) in [
            ("lic", "licenses", "error[rejected]: licence GPL-3.0 is not allowed"),
            ("adv", "advisories", "error[vulnerability]: RUSTSEC-2026-9999 lettre"),
        ] {
            let fails = Actions::new().appends_with(&calls, "{args}\n").stderr(message).exit(1);
            let deny = Case::new().args_start_with(&["deny"]).file_exists(&d.join(file));
            tool = tool
                .when(&deny.clone().has_none_of(&categories), fails.clone())
                .when(&deny.has_arg(category), fails);
        }
        tool.install().unwrap();
    }
    RealExec {
        root: d.to_path_buf(),
        env: HashMap::from([
            (
                "PATH".to_string(),
                format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()),
            ),
            ("HOME".to_string(), d.display().to_string()),
        ]),
        logs: d.join("logs"),
        stop: Arc::new(AtomicBool::new(false)),
        wrapper: crate::local_sccache::Lazy::off(),
        watchdog: Arc::new(crate::pre_push::watchdog::Never),
        row_cap: crate::run_step::ROW_CAP,
        folder_limit: crate::run_step::ROW_CAP,
        state: d.join("state"),
        open_log: |log| std::fs::File::create(log),
        around: crate::run_step::around_in(d),
    }
}

/// The deny row of a push that changes `files` (base known unless `base` is None), run on the stand-in.
fn push(d: &Path, files: &[&str], base: Option<&str>) -> (Row, Vec<Planned>) {
    let ex = stand_in(d);
    let mut c = change(files);
    c.base = base.map(String::from);
    let planned = plan_gates(&plan(), &c, &facts());
    let g = run_gates(&planned)
        .into_iter()
        .find(|g| g.id.starts_with("pitwall-deny"))
        .unwrap()
        .clone();
    (decide(&g, &ex, &test_subject()), planned)
}

fn notice(planned: &[Planned]) -> Option<String> {
    run_gates(planned)
        .into_iter()
        .find(|g| g.id.starts_with("pitwall-deny"))
        .unwrap()
        .notice
        .clone()
}

#[test]
fn a_push_without_a_lockfile_change_skips_advisories_says_so_and_still_fails_on_a_licence() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("adv"), "").unwrap();
    // The published advisory does not turn a push red that touches no dependency.
    let (row, planned) = push(d.path(), &["apps/pitwall/src/a.rs"], Some("origin/main"));
    assert_eq!(row.kind(), Kind::Passed, "{row:?}");
    let n = notice(&planned).expect("a skip prints its line");
    assert!(
        n.contains("advisories skipped") && n.contains("nightly") && n.contains("apps/pitwall"),
        "{n}"
    );
    let calls = std::fs::read_to_string(d.path().join("calls")).unwrap();
    assert!(
        calls.contains("deny --workspace check --warn yanked licenses bans sources") && !calls.contains("advisories"),
        "{calls}"
    );
    // Positive control: the same push with a licence violation is red.
    std::fs::write(d.path().join("lic"), "").unwrap();
    let (row, _) = push(d.path(), &["apps/pitwall/src/a.rs"], Some("origin/main"));
    assert_eq!(row.kind(), Kind::Failed, "licences still run: {row:?}");
}

#[test]
fn a_push_that_changes_a_lockfile_or_manifest_runs_advisories_and_fails_on_one() {
    for file in [
        "apps/pitwall/app/src-tauri/Cargo.lock",
        "apps/pitwall/crates/x/Cargo.toml",
        "apps/pitwall/deny.toml",
        "crates/paddock-proc/Cargo.toml",
        ".cargo/config.toml",
        "apps/pitwall/app/.cargo/config.toml",
    ] {
        let d = tempfile::tempdir().unwrap();
        let (row, planned) = push(d.path(), &[file], Some("origin/main"));
        assert_eq!(row.kind(), Kind::Passed, "no advisory published: {file}: {row:?}");
        assert!(notice(&planned).is_none(), "{file}");
        std::fs::write(d.path().join("adv"), "").unwrap();
        let (row, _) = push(d.path(), &[file], Some("origin/main"));
        assert_eq!(row.kind(), Kind::Failed, "{file}: {row:?}");
        assert!(std::fs::read_to_string(d.path().join("calls")).unwrap().lines().last().unwrap() == "deny --workspace check --warn yanked");
    }
}

#[test]
fn an_unknown_base_runs_advisories() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("adv"), "").unwrap();
    let (row, planned) = push(d.path(), &["apps/pitwall/src/a.rs"], None);
    assert_eq!(row.kind(), Kind::Failed, "not measured never passes: {row:?}");
    assert!(notice(&planned).is_none());
}

#[test]
fn the_next_step_names_the_command_that_ran() {
    let d = tempfile::tempdir().unwrap();
    for (file, want) in [
        (
            "apps/pitwall/src/a.rs",
            "cargo deny --workspace check --warn yanked licenses bans sources",
        ),
        ("apps/pitwall/Cargo.lock", "cargo deny --workspace check --warn yanked`"),
    ] {
        let (_, planned) = push(d.path(), &[file], Some("origin/main"));
        let g = run_gates(&planned).into_iter().find(|g| g.id.starts_with("pitwall-deny")).unwrap();
        assert!(g.next.contains(want), "{}", g.next);
    }
}
