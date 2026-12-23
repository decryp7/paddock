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
        main_run: false,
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

/// Positive control, pattern 1 (ER-33): E1's unfixed `sweep_scratch` is flagged at its `remove_dir_all`, as an error (mode gate).
#[test]
fn c187_flags_the_unfixed_sweep_scratch_at_its_delete() {
    let (got, errors, warnings) = found(&[("apps/debrief/app/src-tauri/src/engine/mod.rs", UNFIXED_SWEEP_SCRATCH)]);
    let line = line_of(UNFIXED_SWEEP_SCRATCH, "remove_dir_all");
    assert_eq!(got, vec![("apps/debrief/app/src-tauri/src/engine/mod.rs".to_string(), line)]);
    assert_eq!((errors, warnings), (1, 0));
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
    assert_eq!((errors, warnings), (2, 0));
}

/// A real input of the shell pattern: the file as it was and is read from `tests/fixtures/c187-shell`.
fn shell_fixture(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/c187-shell").join(name)).unwrap()
}

/// Positive control, pattern 3 (ER-33; decision 871): the lock of `scripts/run-latest.sh` as it was made in 1f6ee52658 (`while ! mkdir`,
/// the owner written after it), the one that switched off the hooks' launcher, is flagged at its `mkdir`, as an error (mode gate).
#[test]
fn c187_flags_the_original_run_latest_acquire_at_its_mkdir() {
    let text = shell_fixture("run-latest-acquire.sh.txt");
    let (got, errors, warnings) = found(&[("scripts/run-latest.sh", &text)]);
    assert_eq!(got, vec![("scripts/run-latest.sh".to_string(), line_of(&text, "mkdir"))]);
    assert_eq!((errors, warnings), (1, 0));
}

/// Positive control, pattern 3: `./dev`'s `toolchain_lock` as it was before decision 871 (`mkdir "$_lk" 2>/dev/null && break`, the owner
/// written after it) is flagged at that `mkdir` and nowhere else (its comments and messages say `mkdir lock`; they are not commands).
#[test]
fn c187_flags_the_original_toolchain_lock_at_its_mkdir() {
    let text = shell_fixture("dev-toolchain-lock.sh.txt");
    let (got, errors, warnings) = found(&[("dev", &text)]);
    assert_eq!(got, vec![("dev".to_string(), line_of(&text, "mkdir \"$_lk\""))]);
    assert_eq!((errors, warnings), (1, 0));
}

/// The fixed files of this tree stay green: the launcher, `./dev` and the helper they share hold no `mkdir` lock.
#[test]
fn c187_passes_the_shared_helper_and_its_two_callers() {
    let root = repo_root();
    let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
    let (a, b, c) = (read("scripts/run-latest.sh"), read("dev"), read("scripts/shell-lock.sh"));
    let (got, _, _) = found(&[("scripts/run-latest.sh", &a), ("dev", &b), ("scripts/shell-lock.sh", &c)]);
    assert!(got.is_empty(), "{got:?}");
}

/// A shell test file is not read, as a Rust one is not.
#[test]
fn c187_does_not_read_shell_test_files() {
    let text = shell_fixture("run-latest-acquire.sh.txt");
    let (got, _, _) = found(&[
        (".claude/hooks/x.test.sh", &text),
        ("tools/paddock-dev/tests/fixtures/x.sh", &text),
        ("crates/a/src/lib.rs", "pub fn f() {}\n"),
    ]);
    assert!(got.is_empty(), "{got:?}");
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

/// This working tree: the check runs over every Rust file and the tree holds no finding (mode gate; no baseline, ER-46). A finding
/// is printed (`--nocapture`) before the assertion fails.
#[test]
fn live_c187_the_real_tree_has_no_finding() {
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
    assert_eq!(r.errors(), 0, "{:?}", r.findings);
}

/// The scanner on single functions: each shape the doc of C187 names (they live here, not in the check's own file, because
/// `safe_remove_lint` reads the sources of `tools/` for the word of the folder removal).
mod scan_shapes {
    use paddock_dev::check::c187::{DELETES, Kind, scan};

    fn got(text: &str) -> Vec<(usize, Kind)> {
        scan(text, false).into_iter().map(|s| (s.line, s.kind)).collect()
    }

    /// The `sweep_scratch` of c1951dbba (E1), reduced to the part the check reads.
    const SWEEP_SCRATCH: &str = "fn sweep_scratch(root: &Path) {\n    for e in entries {\n        if let Some(pid) = scratch_pid(&path) {\n            let p = sysinfo::Pid::from_u32(pid);\n            if pid == std::process::id() || sys.process(p).is_some() {\n                continue;\n            }\n        }\n        if let Err(e) = std::fs::remove_dir_all(&path) {\n            log::debug!(\"in use\");\n        }\n    }\n}\n";

    #[test]
    fn a_delete_beside_a_process_table_look_is_a_site_at_the_delete() {
        assert_eq!(got(SWEEP_SCRATCH), vec![(9, Kind::Delete)]);
    }

    #[test]
    fn each_delete_name_and_each_judgement_counts() {
        for d in DELETES {
            for j in [
                "sys.process(p)",
                "is_alive(&h)",
                "probe.start_time(1)",
                "probe.look(1)",
                "presence(1)",
                "h.process_start",
            ] {
                let t = format!("fn f() {{\n    let _ = {j};\n    {d}(&p);\n}}\n");
                assert_eq!(got(&t), vec![(3, Kind::Delete)], "{d} with {j}");
            }
        }
    }

    #[test]
    fn a_gone_comparison_anywhere_in_the_function_clears_it() {
        for t in [
            "fn f() {\n    if probe.look(1) == Look::Gone {\n        remove_file(&p);\n    }\n}\n",
            "fn f() {\n    match probe.look(1) {\n        Look::Gone => remove_file(&p),\n        _ => {}\n    }\n}\n",
            "fn f() {\n    if matches!(probe.look(1), Look::Gone) {\n        remove_file(&p);\n    }\n}\n",
            "fn f() {\n    match presence(1) {\n        Gone => remove_dir_all(&p),\n        _ => {}\n    }\n}\n",
        ] {
            assert!(got(t).is_empty(), "{t}");
        }
    }

    #[test]
    fn a_delete_without_a_judgement_and_a_judgement_without_a_delete_are_not_sites() {
        assert!(got("fn f() {\n    remove_file(&p);\n}\n").is_empty());
        assert!(got("fn f() {\n    let _ = sys.process(p);\n}\n").is_empty());
    }

    /// Removal by age alone (user, 2026-12-02, in chat, decision 217): the delete sits in the branch of an `if` whose condition reads an
    /// age and no process, so the judgement elsewhere in the function is not what the delete rests on. The first branch is the shape of
    /// the two `queue` branches of `paddock-throttle` (a stale `.tmp` file, an unreadable ticket) that were false alarms.
    const AGE_ONLY: &str = "fn queue(&self) {\n    for f in files {\n        if self.age_of(&f).is_some_and(|a| a >= self.limit) {\n            let _ = self.store.remove_file(&f);\n            continue;\n        }\n        if !t.pid.is_some_and(|p| pid_alive(&*self.procs, p, ep)) {\n            let _ = self.store.remove_file(&f);\n        }\n    }\n}\n";

    #[test]
    fn a_delete_in_an_age_only_branch_is_not_a_site_but_the_pid_branch_beside_it_is() {
        assert_eq!(got(AGE_ONLY), vec![(8, Kind::Delete)]);
    }

    /// Positive control (ER-33): an age beside a process judgement in one condition is not age-only, and the `else` of an age test is
    /// not covered; both stay sites.
    #[test]
    fn an_age_mixed_with_a_pid_judgement_or_an_else_branch_stays_a_site() {
        let mixed = "fn f() {\n    if age_of(&p) > 5 && !pid_alive(1) {\n        remove_file(&p);\n    }\n}\n";
        assert_eq!(got(mixed), vec![(3, Kind::Delete)]);
        let other = "fn f() {\n    if age_of(&p) > 5 {\n        let _ = 1;\n    } else {\n        remove_file(&p);\n    }\n    let _ = pid_alive(1);\n}\n";
        assert_eq!(got(other), vec![(5, Kind::Delete)]);
    }

    #[test]
    fn the_judgement_in_another_function_is_the_blind_spot() {
        let t = "fn owner_alive(p: u32) -> bool {\n    sys.process(p).is_some()\n}\nfn sweep() {\n    if !owner_alive(1) {\n        remove_dir_all(&d);\n    }\n}\n";
        assert!(got(t).is_empty(), "documented: a flow check is not made");
    }

    #[test]
    fn a_nested_fn_is_a_function_of_its_own() {
        let t = "fn outer() {\n    fn inner() {\n        let _ = sys.process(p);\n    }\n    remove_file(&p);\n}\n";
        assert!(got(t).is_empty());
    }

    #[test]
    fn a_closure_counts_with_its_function() {
        let t = "fn f() {\n    let alive = |p| sys.process(p).is_some();\n    remove_file(&p);\n}\n";
        assert_eq!(got(t), vec![(3, Kind::Delete)]);
    }

    #[test]
    fn create_new_true_beside_a_lock_name_is_a_site_at_the_create() {
        let t = "fn f(dir: &Path) {\n    let path = dir.join(format!(\"{}.lock\", s));\n    let _ = OpenOptions::new().write(true).create_new(true).open(&path);\n}\n";
        assert_eq!(got(t), vec![(3, Kind::Lock)]);
        let t = "fn f(dir: &Path) {\n    let path = dir.join(\"x.take\");\n    let _ = File::create_new(&path);\n}\n";
        assert_eq!(got(t), vec![(3, Kind::Lock)]);
        let t = "fn f(p: &Path) {\n    let q = p.with_extension(\"lock\");\n    let _ = OpenOptions::new().create_new(true).open(q);\n}\n";
        assert_eq!(got(t), vec![(3, Kind::Lock)]);
    }

    #[test]
    fn create_new_false_another_name_or_a_lock_name_without_a_create_is_not() {
        assert!(got("fn f() {\n    let _ = OpenOptions::new().create_new(false).open(\"a.lock\");\n}\n").is_empty());
        assert!(got("fn f() {\n    let _ = OpenOptions::new().create_new(true).open(\"a.json\");\n}\n").is_empty());
        assert!(got("fn f() {\n    let _ = std::fs::read(\"a.lock\");\n}\n").is_empty());
        assert!(got("fn f() {\n    let _ = x.with_extension(\"json\");\n    let _ = File::create_new(p);\n}\n").is_empty());
    }

    #[test]
    fn test_code_is_not_read() {
        let t = "#[cfg(test)]\nmod t {\n    fn b() {\n        let _ = sys.process(p);\n        remove_file(&p);\n    }\n}\n#[test]\nfn c() {\n    let _ = sys.process(p);\n    remove_file(&p);\n}\n";
        assert!(got(t).is_empty());
        assert!(scan(SWEEP_SCRATCH, true).is_empty(), "a test file is not read");
    }

    #[test]
    fn a_file_that_does_not_parse_has_no_site() {
        assert!(got("fn f( {\n remove_file(").is_empty());
    }
}

/// The shell scanner on single shapes: each form the doc of C187 names.
mod scan_shell_shapes {
    use paddock_dev::check::c187::{Kind, scan_shell};

    fn lines(text: &str) -> Vec<usize> {
        scan_shell(text)
            .into_iter()
            .inspect(|s| assert_eq!(s.kind, Kind::ShellLock))
            .map(|s| s.line)
            .collect()
    }

    #[test]
    fn a_tested_mkdir_beside_a_lock_word_is_a_site_in_each_condition_form() {
        for body in [
            "if mkdir \"$lock\"; then :; fi",
            "if ! mkdir \"$lock\" 2>/dev/null; then :; fi",
            "while ! mkdir \"$lock\"; do sleep 1; done",
            "until mkdir \"$lock\"; do sleep 1; done",
            "mkdir \"$lock\" && break",
            "mkdir \"$lock\" 2>/dev/null || return 1",
            "mkdir -m 700 \"$lock\" || exit 1",
            "{ mkdir \"$lock\"; } || exit 1",
        ] {
            assert_eq!(lines(&format!("f() {{\n  {body}\n}}\n")), vec![2], "{body}");
        }
    }

    #[test]
    fn the_lock_word_may_be_the_function_a_variable_or_a_dot_take_name() {
        assert_eq!(lines("acquire_lock() {\n  mkdir \"$d\" || return 1\n}\n"), vec![2]);
        assert_eq!(lines("f() {\n  mkdir \"$d.take\" || return 1\n}\n"), vec![2]);
        assert_eq!(lines("while ! mkdir \"$LOCKDIR\"; do sleep 1; done\n"), vec![1]);
    }

    #[test]
    fn mkdir_p_a_mkdir_nobody_tests_a_scope_without_a_lock_word_and_a_comment_are_not_sites() {
        for body in [
            "mkdir -p \"$lock\" || exit 1",
            "mkdir -pm 700 \"$lock\" || exit 1",
            "mkdir --parents \"$lock\" || exit 1",
            "mkdir \"$lock\"",
            "[ -d \"$lock\" ] || mkdir \"$lock\"",
            "mkdir \"$out\" || exit 1",
            "# a lock\n  mkdir \"$out\" || exit 1",
        ] {
            assert!(lines(&format!("f() {{\n  {body}\n}}\n")).is_empty(), "{body}");
        }
    }

    #[test]
    fn a_lock_word_in_another_function_does_not_count() {
        assert!(lines("take_lock() {\n  :\n}\ncopy() {\n  mkdir \"$out\" || exit 1\n}\n").is_empty());
    }
}
