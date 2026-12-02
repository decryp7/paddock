//! C187 (a function does not delete state beside a bare-pid judgement that is not `Gone`, nor make a lock file with `create_new(true)`):
//! the Rust host over fixture trees, a positive control per pattern, the two unfixed functions of the reproduced rows (E1 `sweep_scratch`,
//! E8 debrief-agent `RunLock::acquire`, copied verbatim as fixtures), the registry and this working tree. Rust only: no JavaScript twin.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, repo_root};
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, registry, run_checks, run_checks_in};
use std::path::Path;

fn options(root: &Path, app: &str) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare(app),
        scope: None,
        only: Some(vec!["C187".into()]),
        files: None,
        today: "2026-12-02".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
    }
}

fn tree_of(files: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    d
}

/// The findings of a fixture tree as (file, line), and its error and warning counts.
fn found(files: &[(&str, &str)]) -> (Vec<(String, usize)>, usize, usize) {
    let tree = tree_of(files);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let got = r.findings.iter().map(|f| (f.file.clone(), f.line)).collect();
    (got, r.errors(), r.warnings())
}

/// E1: Debrief's `sweep_scratch` as of c1951dbba (`apps/debrief/app/src-tauri/src/engine/mod.rs`, before fix/debrief-main-only-sweep).
/// It judges a scratch folder's owner by `sys.process(p).is_some()` and removes the folder with no `Gone` look.
const UNFIXED_SWEEP_SCRATCH: &str = r##"pub(crate) fn sweep_scratch(root: &Path, keep: &[PathBuf]) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    let keep: Vec<PathBuf> = keep
        .iter()
        .map(|k| std::fs::canonicalize(k).unwrap_or_else(|_| k.clone()))
        .collect();
    let Ok(mut sys) = sysinfo::System::new()
        .inspect_err(|why| log::warn!("the OS process table is unavailable (sysinfo): {why}; scratch stores are kept"))
    else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !path.is_dir() || keep.iter().any(|k| k == &canonical) {
            continue;
        }
        if let Some(pid) = scratch_pid(&path) {
            let p = sysinfo::Pid::from_u32(pid);
            sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[p]), true);
            if pid == std::process::id() || sys.process(p).is_some() {
                continue;
            }
        }
        if let Err(e) = std::fs::remove_dir_all(&path) {
            log::debug!("a scratch store is still in use ({e})");
        }
    }
}
"##;

/// E8: debrief-agent's lock `acquire` as of main b4bb34e2a (`apps/debrief/crates/debrief-agent/src/lock.rs`, before the kernel lock): a
/// `.lock` file made by `create_new(true)` and removed when `is_alive` says the holder is not.
const UNFIXED_ACQUIRE: &str = r##"impl RunLock {
    pub fn acquire(dir: &Path, schedule: &str, now_ms: i64, probe: &dyn ProcessProbe) -> Result<RunLock, LockError> {
        std::fs::create_dir_all(dir).map_err(|e| LockError::Io(dir.display().to_string(), e.to_string()))?;
        let path = dir.join(format!("{}.lock", debrief_collect::safe_segment(schedule)));
        let me = std::process::id();
        let info = LockInfo {
            pid: me,
            process_start: probe.start_time(me),
            started_ms: now_ms,
            schedule: schedule.to_string(),
        };
        // Second attempt after removing a stale lock.
        for _ in 0..2 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    let text = serde_json::to_string(&info).unwrap_or_default();
                    f.write_all(text.as_bytes())
                        .map_err(|e| LockError::Io(path.display().to_string(), e.to_string()))?;
                    return Ok(RunLock { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let holder = std::fs::read_to_string(&path)
                        .ok()
                        .and_then(|t| serde_json::from_str::<LockInfo>(&t).ok());
                    match holder {
                        Some(h) if is_alive(&h, probe) => {
                            return Err(LockError::Held {
                                schedule: schedule.to_string(),
                                pid: h.pid,
                                started_ms: h.started_ms,
                            })
                        }
                        // Stale (owner gone) or unreadable (crash while writing): take over.
                        _ => {
                            let _ = std::fs::remove_file(&path);
                        }
                    }
                }
                Err(e) => return Err(LockError::Io(path.display().to_string(), e.to_string())),
            }
        }
        Err(LockError::Io(
            path.display().to_string(),
            "another process keeps recreating it".into(),
        ))
    }
}
"##;

/// The 1-based line of the first line of `text` that holds `needle`.
fn line_of(text: &str, needle: &str) -> usize {
    text.lines().position(|l| l.contains(needle)).expect("the fixture holds the needle") + 1
}

/// Positive control, pattern 1 (ER-33): E1's unfixed `sweep_scratch` is flagged at its `remove_dir_all`, as a warning (report-only).
#[test]
fn c187_flags_the_unfixed_sweep_scratch_at_its_delete() {
    let (got, errors, warnings) = found(&[("apps/debrief/app/src-tauri/src/engine/mod.rs", UNFIXED_SWEEP_SCRATCH)]);
    let line = line_of(UNFIXED_SWEEP_SCRATCH, "remove_dir_all");
    assert_eq!(got, vec![("apps/debrief/app/src-tauri/src/engine/mod.rs".to_string(), line)]);
    assert_eq!((errors, warnings), (0, 1));
}

/// Positive control, pattern 2 (ER-33): E8's unfixed `acquire` is flagged at its `create_new(true)` on the `.lock` name, and also at its
/// `remove_file` beside `is_alive`/`start_time` with no `Gone`.
#[test]
fn c187_flags_the_unfixed_lock_acquire_at_its_create_and_its_delete() {
    let (got, errors, warnings) = found(&[("apps/debrief/crates/debrief-agent/src/lock.rs", UNFIXED_ACQUIRE)]);
    let f = "apps/debrief/crates/debrief-agent/src/lock.rs".to_string();
    assert_eq!(
        got,
        vec![
            (f.clone(), line_of(UNFIXED_ACQUIRE, "create_new(true)")),
            (f, line_of(UNFIXED_ACQUIRE, "remove_file"))
        ]
    );
    assert_eq!((errors, warnings), (0, 2));
}

/// The fixed shape stays green: the same sweep after `== Look::Gone` and a lock taken through a kernel lock helper.
#[test]
fn c187_passes_the_fixed_shapes() {
    let fixed_sweep = UNFIXED_SWEEP_SCRATCH.replace("sys.process(p).is_some()", "probe.look(pid) != Look::Gone");
    let kernel = "pub fn take(dir: &Path) {\n    let path = dir.join(\"a.lock\");\n    let _held = InstanceLock::claim(&path);\n}\n";
    let (got, _, _) = found(&[("a/src/lib.rs", &fixed_sweep), ("b/src/lib.rs", kernel)]);
    assert!(got.is_empty(), "{got:?}");
}

/// Test code and files that hold neither word are not read.
#[test]
fn c187_does_not_read_test_code() {
    let t = "fn t() {\n    let _ = sys.process(p);\n    std::fs::remove_dir_all(&d).ok();\n}\n";
    let (got, _, _) = found(&[
        ("crates/a/tests/it/x.rs", t),
        ("crates/a/src/tests.rs", t),
        ("crates/a/src/lib.rs", &format!("#[cfg(test)]\nmod t {{\n{t}}}\n")),
    ]);
    assert!(got.is_empty(), "{got:?}");
}

/// The positive control (ER-33): the host ran the check over its planted tree and it saw all four planted sites.
#[test]
fn c187_control_sees_a_builder() {
    let tree = tree_of(&[("crates/a/src/lib.rs", "pub fn f() {}\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let record = &r.runs.iter().find(|x| x.record.check == "C187").expect("a run record").record;
    assert!(record.control, "the control found its planted sites");
    assert!(record.probes >= 1, "the file was read");
}

/// "Delete the check": it is in the registry, reserved, and listed in the conformance contract; removing it fails here.
#[test]
fn c187_is_registered_reserved_and_listed() {
    assert!(registry().iter().any(|c| c.id() == "C187"), "C187 is not in the registry");
    let root = repo_root();
    assert!(
        std::fs::read_dir(root.join("conformance/reserved")).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("C187-"))
    );
    let ci = std::fs::read_to_string(root.join("conformance/paddock.ci.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&ci).unwrap();
    assert!(
        v["conformance"]["rust"].to_string().contains("C187"),
        "C187 is not in conformance.rust"
    );
}

/// "Delete the files": a tree that reads no Rust file did not look at anything, which is never a pass.
#[test]
fn c187_without_a_rust_file_is_not_measured() {
    let tree = tree_of(&[("docs/other.md", "remove_file(&p); sys.process(p);\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.errors() >= 1, "{:?}", r.findings);
    assert!(
        r.findings.iter().all(|f| f.outcome.is_some_and(|o| o.name() == "not-measured")),
        "{:?}",
        r.findings
    );
}

/// This working tree: the check runs over every Rust file and never fails the run (report-only). Its findings are the list the
/// owned-records work reads; the test prints them (`--nocapture`) and records no baseline (ER-46).
#[test]
fn live_c187_the_real_tree_runs_and_blocks_nothing() {
    let root = repo_root();
    let r = paddock_testkit::guarded("the Rust C187 over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            run_checks_in(&tree, &options(&root, "paddock"), &registry()).unwrap()
        }
    });
    for f in &r.findings {
        println!("C187 {}:{}: {}", f.file, f.line, f.message);
    }
    assert_eq!(r.errors(), 0, "report-only: {:?}", r.findings);
}
