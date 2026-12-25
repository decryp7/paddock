//! The register and the eviction (ER-51): the register names every file that derives a kept folder's root, and a dropped worktree's
//! own folders go, through their owner record, with nothing else.

use super::register_tests::*;
use super::*;
use crate::disk::record::{Kind, Record};

fn repo_root() -> PathBuf {
    paddock_env::winpath::real(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn register() -> Register {
    let text = std::fs::read_to_string(repo_root().join(REGISTER)).unwrap_or_else(|e| panic!("{REGISTER} cannot be read: {e}"));
    parse(&text).unwrap_or_else(|e| panic!("{REGISTER}: {e}"))
}

#[test]
fn the_register_names_every_file_that_derives_a_kept_folders_root_and_no_other() {
    let root = repo_root();
    let found = marker_files(&root);
    assert!(!found.is_empty(), "the scan found no file at all: it cannot see the tree");
    let problems = problems(&register(), &found);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn a_new_file_that_derives_a_kept_folder_is_found_and_refused() {
    // The positive control: a tree with one registered file and one new file that picks a root itself.
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("tools/paddock-dev/src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("known.rs"), "fn f() { let _ = crate::places::dev_targets(a, b); }\n").unwrap();
    std::fs::write(
        src.join("new_cache.rs"),
        "fn g() { let r = places::dev_targets(a, b); r.join(\"mine\"); }\n",
    )
    .unwrap();
    std::fs::write(d.path().join("dev"), "tbase=${PADDOCK_DEV_TARGET_DIR:-$tool/target}\n").unwrap();
    let found = marker_files(d.path());
    assert_eq!(
        found,
        ["dev", "tools/paddock-dev/src/known.rs", "tools/paddock-dev/src/new_cache.rs"]
    );
    let reg = parse(
        "[[entry]]\nid='k'\npath='p'\nshared_by='s'\nkey='k'\nlock='l'\nowner='o'\ncap='c'\neviction='e'\nsites=['tools/paddock-dev/src/known.rs', 'dev']\n",
    )
    .unwrap();
    let p = problems(&reg, &found);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!(p[0].contains("new_cache.rs") && p[0].contains("does not name it"), "{p:?}");
}

#[test]
fn a_register_line_for_a_file_that_no_longer_derives_a_root_is_refused() {
    let reg = parse(
        "[[entry]]\nid='k'\npath='p'\nshared_by='s'\nkey='k'\nlock='l'\nowner='o'\ncap='c'\neviction='e'\nsites=['gone.rs']\n[[derivation]]\nfile='also-gone.sh'\nwhy='reads'\n",
    )
    .unwrap();
    let p = problems(&reg, &[]);
    assert_eq!(p.len(), 2, "{p:?}");
    assert!(p.iter().all(|m| m.contains("no longer derives")), "{p:?}");
}

#[test]
fn test_code_comments_and_strings_do_not_count_as_deriving_a_root() {
    assert!(
        !matches_rust("// dev_targets(a)\nfn f() { let s = \"dev_targets(x)\"; }\n"),
        "a comment and a string"
    );
    assert!(
        !matches_rust("fn f() {}\n#[cfg(test)]\nmod tests { fn t() { dev_targets(a); } }\n"),
        "a test module"
    );
    assert!(
        matches_rust("#[cfg(test)]\nmod tests { fn t() {} }\nfn f() { dev_targets(a); }\n"),
        "code after a test module still counts"
    );
    assert!(!matches_text("# PADDOCK_DEV_TARGET_DIR is read below\n"), "a script comment");
    assert!(matches_text("x=\"${SCCACHE_DIR:-t}\"\n"));
}

#[test]
fn an_entry_needs_a_cap_and_an_eviction_or_says_why_not() {
    let base = "[[entry]]\nid='k'\npath='p'\nshared_by='s'\nkey='k'\nlock='l'\nowner='o'\n";
    let missing = parse(&format!("{base}cap='c'\n")).unwrap_err();
    assert!(missing.contains("no cap or no eviction"), "{missing}");
    let both = parse(&format!("{base}cap='c'\neviction='e'\ngap='why'\n")).unwrap_err();
    assert!(both.contains("remove the gap"), "{both}");
    let gap = parse(&format!("{base}cap='c'\ngap='no eviction yet'\n")).unwrap();
    assert_eq!(gap.gaps().len(), 1);
    let twice = parse(&format!("{base}cap='c'\neviction='e'\n{base}cap='c'\neviction='e'\n")).unwrap_err();
    assert!(twice.contains("used twice"), "{twice}");
    let blank = parse("[[entry]]\nid='k'\npath=''\n").unwrap_err();
    assert!(blank.contains("`path` is empty"), "{blank}");
}

#[test]
fn the_gaps_of_the_register_only_shrink() {
    let r = register();
    let gaps: Vec<&str> = r.gaps().iter().map(|e| e.id.as_str()).collect();
    assert!(
        gaps.len() <= MAX_GAPS,
        "{} entries declare a gap ({gaps:?}); lower or keep MAX_GAPS, never raise it",
        gaps.len()
    );
}

#[test]
fn a_folder_of_one_worktree_is_named_and_removed_by_a_drop_and_a_neighbours_is_not() {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    std::fs::create_dir(dt.join("worktrees")).unwrap();
    let wt = |name: &str| dt.join("worktrees").join(name);
    let alpha = wt("alpha");
    let make = |rel: &str, kind: Kind, link: Option<PathBuf>| {
        let dir = dt.join(rel);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("artifact"), vec![7u8; 4096]).unwrap();
        if let Some(l) = link {
            let mut r = Record::new(kind, "dev:test");
            r.link = key(&l);
            record::write(&dir, &r).unwrap();
        }
        dir
    };
    let gen_alpha = make("gen-check/alpha-1111", Kind::Build, Some(wt("alpha")));
    let top_alpha = make("alpha-crates-target", Kind::Build, Some(wt("alpha")));
    let scratch_alpha = make("alpha-scratch", Kind::Scratch, Some(wt("alpha")));
    let gen_beta = make("gen-check/beta-2222", Kind::Build, Some(wt("beta")));
    let alpha_two = make("gen-check/alpha-2-3333", Kind::Build, Some(wt("alpha-2")));
    let no_record = make("alpha-unrecorded", Kind::Build, None);
    let worktree_itself = make("wt/alpha", Kind::Worktree, Some(wt("alpha")));

    let plan = plan_for_worktree(&dt, &alpha);
    let planned: Vec<&Path> = plan.removed.iter().map(|e| e.path.as_path()).collect();
    // A plan on Windows does not know what processes use, so it promises nothing.
    let known = if cfg!(windows) { 0 } else { 3 };
    assert_eq!(planned.len(), known, "{planned:?}");
    assert!(plan.tally().held() >= known as u64 * 4096, "{:?}", plan.tally());
    assert!(gen_alpha.exists() && top_alpha.exists(), "a plan removes nothing");

    let done = evict_with(&dt, &alpha, Ok(Vec::new()));
    assert_eq!(done.removed.len(), 3, "{done:?}");
    // The unrecorded `alpha-unrecorded` is named, with its reason, and never removed (the lookalike rule, user 2026-12-03).
    assert_eq!(done.kept.len(), 1, "{done:?}");
    assert!(
        done.kept[0].0.ends_with("alpha-unrecorded") && done.kept[0].1.contains("no owner record"),
        "{done:?}"
    );
    assert!(done.tally().held() >= 3 * 4096);
    for gone in [&gen_alpha, &top_alpha, &scratch_alpha] {
        assert!(!gone.exists(), "{} should be gone", gone.display());
    }
    for kept in [&gen_beta, &alpha_two, &no_record, &worktree_itself] {
        assert!(
            kept.exists(),
            "{} must stay: another worktree's, or no owner record",
            kept.display()
        );
    }
}

#[test]
fn a_folder_a_process_works_in_is_kept_and_the_reason_is_said() {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    let dir = dt.join("gen-check/alpha-1111");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir(dt.join("worktrees")).unwrap();
    let alpha = dt.join("worktrees/alpha");
    let mut r = Record::new(Kind::Build, "dev:test");
    r.link = key(&alpha);
    record::write(&dir, &r).unwrap();
    let busy = evict_with(&dt, &alpha, Ok(vec![dir.clone()]));
    assert!(busy.removed.is_empty() && dir.exists(), "{busy:?}");
    assert_eq!(busy.kept.len(), 1, "{busy:?}");
    assert!(busy.kept[0].1.contains("process"), "{busy:?}");
    let unknown = evict_with(&dt, &alpha, Err("unreadable".into()));
    // On Windows it never can be read, and the rename asks: nobody uses this one.
    assert_eq!(
        (unknown.removed.len(), dir.exists()),
        if cfg!(windows) { (1, false) } else { (0, true) },
        "an unreadable process list is not 'unused': {unknown:?}"
    );
}

#[test]
fn an_owner_record_names_the_worktree_and_is_only_touched_the_second_time() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("gen-check/x-1");
    let (x, y) = (d.path().join("worktrees/x"), d.path().join("worktrees/y"));
    record_owner(&dir, "dev:gen-check", &x).unwrap();
    let first = record::read(&dir).unwrap().unwrap();
    assert_eq!(
        (first.kind, first.owner.as_str(), first.link.clone()),
        (Kind::Build, "dev:gen-check", key(&x))
    );
    record_owner(&dir, "someone:else", &y).unwrap();
    let second = record::read(&dir).unwrap().unwrap();
    assert_eq!(
        (second.owner.as_str(), second.link.clone(), second.created),
        ("dev:gen-check", key(&x), first.created)
    );
}

#[test]
fn a_worktree_key_is_stable_and_differs_by_place() {
    let d = tempfile::tempdir().unwrap();
    let (a, b, c) = (d.path().join("wt/alpha"), d.path().join("wt/beta"), d.path().join("other/alpha"));
    for p in [&a, &b, &c] {
        std::fs::create_dir_all(p).unwrap();
    }
    assert_eq!(worktree_key(&a), worktree_key(&a));
    assert_ne!(worktree_key(&a), worktree_key(&b));
    assert_ne!(
        worktree_key(&a),
        worktree_key(&c),
        "the same name in another place is another worktree"
    );
    assert!(worktree_key(&a).starts_with("alpha-") && is_worktree_key(&worktree_key(&a)));
}

#[test]
fn a_folder_named_by_the_worktree_key_goes_with_it_once_nothing_used_it_for_seven_days() {
    // The 2026-12-03 drop of 100 worktrees left gen-check folders whose only record sat on the workspace folder, with no link.
    let d = tempfile::tempdir().unwrap();
    let wt = d.path().join("wt/alpha");
    std::fs::create_dir_all(&wt).unwrap();
    let keyed = d.path().join("gen-check").join(worktree_key(&wt));
    std::fs::create_dir_all(keyed.join("crates/debug")).unwrap();
    std::fs::write(keyed.join("crates/debug/artifact"), b"x").unwrap();
    std::fs::write(keyed.join("crates/CACHEDIR.TAG"), b"Signature").unwrap();
    record::write(&keyed.join("crates"), &Record::new(Kind::Build, "dev:gen-check")).unwrap();
    let other = d.path().join("gen-check/beta-00000000");
    std::fs::create_dir_all(&other).unwrap();
    // Written just now: the plan and the drop say why it stays, and nobody writes it a record.
    for ev in [plan_for_worktree(d.path(), &wt), evict_with(d.path(), &wt, Ok(vec![]))] {
        assert!(ev.removed.is_empty() && ev.kept.len() == 1, "{ev:?}");
        assert!(ev.kept[0].1.contains("in the last 7 days"), "{ev:?}");
        assert!(keyed.is_dir() && record::read(&keyed) == Ok(None), "{ev:?}");
    }
    let said = evict_with(d.path(), &wt, Ok(vec![])).kept[0].1.clone();
    assert!(!said.contains("by hand"), "a later clean asks about it again there: {said}");
    // Where no clean looks, the line says what a person does.
    let unswept = d.path().join("wt").join(worktree_key(&wt));
    std::fs::rename(&keyed, &unswept).unwrap();
    let said = evict_with(d.path(), &wt, Ok(vec![])).kept[0].1.clone();
    assert!(said.contains("in the last 7 days") && said.contains("delete it by hand"), "{said}");
    std::fs::rename(&unswept, &keyed).unwrap();
    // A record that cannot be read is not overwritten: whose the folder is is not known.
    std::fs::write(record::path_of(&keyed), "not a record").unwrap();
    let ev = evict_with(d.path(), &wt, Ok(vec![]));
    assert!(ev.removed.is_empty() && ev.kept[0].1.contains("unreadable"), "{ev:?}");
    assert_eq!(std::fs::read_to_string(record::path_of(&keyed)).unwrap(), "not a record");
    std::fs::remove_file(record::path_of(&keyed)).unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(8 * 86_400);
    for p in [
        "crates/debug/artifact",
        "crates/debug",
        "crates/CACHEDIR.TAG",
        "crates/.paddock-owner.toml",
        "crates",
        "",
    ] {
        paddock_testkit::file_time::set_folder_time(&keyed.join(p), old);
    }
    let ev = evict_with(d.path(), &wt, Ok(vec![]));
    if cfg!(windows) {
        // Which files other programs have open cannot be read there, so whether something uses it is not known: it stays.
        assert!(keyed.exists() && ev.kept[0].1.contains("not known"), "{ev:?}");
        return;
    }
    assert!(!keyed.exists(), "the key-named folder goes: {ev:?}");
    assert!(other.exists(), "another worktree's keyed folder stays");
    assert_eq!(ev.removed.len(), 1, "{ev:?}");
}

#[test]
fn a_folder_that_stays_is_named_with_its_reason_in_the_plan_and_the_eviction() {
    // `build/notify-9-crates` and the like: named after the worktree, no owner record, so nothing proves them its.
    let d = tempfile::tempdir().unwrap();
    let wt = d.path().join("wt/notify-9");
    std::fs::create_dir_all(&wt).unwrap();
    let unrecorded = d.path().join("build/notify-9-crates");
    let top = d.path().join("notify-9-debrief");
    let longer_name = d.path().join("notify-90-crates");
    let theirs = d.path().join("notify-9-other");
    for p in [&unrecorded, &top, &longer_name, &theirs] {
        std::fs::create_dir_all(p).unwrap();
    }
    let mut r = Record::new(Kind::Build, "x");
    r.link = key(&d.path().join("wt/notify-9-other-wt"));
    record::write(&theirs, &r).unwrap();
    for ev in [plan_for_worktree(d.path(), &wt), evict_with(d.path(), &wt, Ok(vec![]))] {
        let names: Vec<_> = ev.kept.iter().map(|(p, _)| p.clone()).collect();
        assert_eq!(names.len(), 2, "{ev:?}");
        assert!(names.contains(&unrecorded) && names.contains(&top), "{ev:?}");
        assert!(ev.kept.iter().all(|(_, why)| why.to_string().contains("no owner record")), "{ev:?}");
    }
    assert!(unrecorded.exists() && top.exists(), "never removed on a name alone");
}

/// WP-1 (fseventsd churn): a worktree's test temp folder is made under `<dev-targets>/test-tmp/<key>` with an owner record, a neighbour's
/// is another folder, and a drop removes this one and not the neighbour's (the control).
#[test]
fn a_worktrees_test_temp_folder_is_made_under_dev_targets_and_a_drop_removes_it() {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    let env = |k: &str| (k == "PADDOCK_DEV_TARGETS").then(|| dt.to_string_lossy().into_owned());
    let (alpha, beta) = (dt.join("wt/alpha"), dt.join("wt/beta"));
    // The worktree itself is gone; the folder that held it says so.
    std::fs::create_dir(dt.join("wt")).unwrap();
    let a = test_tmp_capped(&alpha, &env, usize::MAX)
        .unwrap()
        .expect("outside CI a folder is made");
    let b = test_tmp_capped(&beta, &env, usize::MAX).unwrap().unwrap();
    assert_eq!(a, test_tmp_folder(&dt, &alpha));
    assert!(a.starts_with(dt.join("tt")), "{a:?}");
    assert_ne!(a, b, "two worktrees never share one");
    assert!(
        a.is_dir() && matches!(record::read(&a), Ok(Some(_))),
        "the folder has its owner record"
    );
    std::fs::write(a.join("fixture"), vec![1u8; 4096]).unwrap();

    let done = evict_with(&dt, &alpha, Ok(Vec::new()));
    assert!(done.removed.iter().any(|e| e.path == a), "{done:?}");
    assert!(!a.exists(), "the drop removed the worktree's test temp folder");
    assert!(b.is_dir(), "a neighbour's folder stays");
}

/// CI keeps its own `TMPDIR` (the runner's per-job folder): in a job nothing is made and nothing is set.
#[test]
fn in_ci_the_test_temp_folder_is_left_to_the_runner() {
    let d = tempfile::tempdir().unwrap();
    let dt = d.path().to_string_lossy().into_owned();
    for var in ["PADDOCK_JOB_TEMP", "GITEA_ACTIONS", "CI"] {
        let env = |k: &str| match k {
            "PADDOCK_DEV_TARGETS" => Some(dt.clone()),
            k if k == var => Some("true".to_string()),
            _ => None,
        };
        assert_eq!(test_tmp_capped(&d.path().join("wt/alpha"), &env, usize::MAX), Ok(None), "{var}");
    }
    assert!(!d.path().join("tt").exists(), "nothing was made");
}

/// A socket path is capped at 104 bytes on macOS: the folder is short, a folder over the cap is refused with its cause (never used), and
/// the worktree's name stays out of it, whatever its length.
#[test]
fn the_test_temp_folder_stays_short_for_sockets_and_a_too_long_root_is_refused() {
    let short = paddock_testkit::path::abs(["dt"]);
    let long_name = paddock_testkit::path::abs(["wt", &"w".repeat(120)]);
    let f = test_tmp_folder(&short, &long_name);
    assert!(f.as_os_str().len() <= TEST_TMP_MAX_LEN, "{f:?}");
    assert!(!f.to_string_lossy().contains("www"), "the name is not in the folder: {f:?}");

    let d = tempfile::tempdir().unwrap();
    let deep = d.path().join("x".repeat(80));
    let deep_s = deep.to_string_lossy().into_owned();
    let env = |k: &str| (k == "PADDOCK_DEV_TARGETS").then(|| deep_s.clone());
    let err = run_tmp(&d.path().join("wt/alpha"), &env).unwrap_err();
    assert!(err.contains("104-byte") && err.contains("shorter folder"), "{err}");
    assert!(!deep.exists(), "a refused folder is not made");
}

fn dev_targets_env(dt: &Path) -> impl Fn(&str) -> Option<String> {
    let dt = dt.to_string_lossy().into_owned();
    move |k: &str| (k == "PADDOCK_DEV_TARGETS").then(|| dt.clone())
}

/// Roadmap 1116: each test run gets a folder of its own below the worktree's, with whatever the run left in it, and removes it at the
/// end of the run (a `Drop`: success, failure and unwinding alike). The neighbour run's folder (the control) and the worktree's own
/// folder stay.
#[test]
fn a_test_run_gets_its_own_temp_folder_and_removes_it_at_its_end() {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    let env = dev_targets_env(&dt);
    let wt = dt.join("wt/alpha");
    let a = run_tmp_capped(&wt, &env, usize::MAX).unwrap().expect("outside CI a folder is made");
    let b = run_tmp_capped(&wt, &env, usize::MAX).unwrap().unwrap();
    assert_ne!(a.path(), b.path(), "two runs of one worktree never share a folder");
    let parent = test_tmp_folder(&dt, &wt);
    assert_eq!(a.path().parent(), Some(parent.as_path()));
    std::fs::create_dir_all(a.path().join("full-checkout-x/.git")).unwrap();
    std::fs::write(a.path().join("full-checkout-x/blob"), vec![1u8; 4096]).unwrap();
    let (pa, pb) = (a.path().to_path_buf(), b.path().to_path_buf());
    drop(a);
    assert!(!pa.exists(), "the run's folder is gone with the run");
    assert!(pb.is_dir(), "control: the other run's folder stays");
    assert!(
        parent.is_dir() && matches!(record::read(&parent), Ok(Some(_))),
        "the worktree's own folder and its owner record stay"
    );
    drop(b);
    assert!(!pb.exists());
}

/// A run that never reached its end (killed, power loss) leaves a folder and its lock file; the next run of the worktree removes
/// exactly that, and never the folder of a run that still holds its lock (the control).
#[test]
fn a_run_removes_the_leftover_of_a_run_that_is_gone_and_not_that_of_one_that_lives() {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    let env = dev_targets_env(&dt);
    let wt = dt.join("wt/alpha");
    let live = run_tmp_capped(&wt, &env, usize::MAX).unwrap().unwrap();
    let parent = test_tmp_folder(&dt, &wt);
    // What a killed run leaves: a folder with content and its lock file, and nobody holds the lock.
    let dead = parent.join("rdead01");
    std::fs::create_dir_all(dead.join("work")).unwrap();
    std::fs::write(dead.join("work/x"), b"x").unwrap();
    std::fs::write(parent.join("rdead01.lock"), b"").unwrap();
    // A folder that is no run's (an older run's left-over, named otherwise) is the scheduled clean's, not this sweep's.
    std::fs::create_dir_all(parent.join("full-checkout-old")).unwrap();
    // A lock file that is no run's, with no folder beside it: it is not the sweep's to remove.
    std::fs::write(parent.join("cargo.lock"), b"").unwrap();
    let next = run_tmp_capped(&wt, &env, usize::MAX).unwrap().unwrap();
    assert!(
        !dead.exists() && !parent.join("rdead01.lock").exists(),
        "the dead run's folder and lock file are gone"
    );
    assert!(live.path().is_dir(), "control: a run that holds its lock keeps its folder");
    assert!(parent.join("cargo.lock").is_file(), "a lock that is not a run's stays");
    assert!(
        parent.join("full-checkout-old").is_dir(),
        "a folder that is not a run's is not touched here"
    );
    drop(next);
    drop(live);
}

/// A socket path is capped: the run's folder is judged against the cap, not the worktree's only.
#[test]
fn a_run_folder_over_the_socket_cap_is_refused_with_its_cause() {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    let env = dev_targets_env(&dt);
    let e = run_tmp_capped(&dt.join("wt/alpha"), &env, 20).unwrap_err();
    assert!(e.contains("104-byte"), "{e}");
}

/// In CI the runner's per-job `TMPDIR` is left alone.
#[test]
fn in_ci_no_run_folder_is_made() {
    let d = tempfile::tempdir().unwrap();
    let dt = d.path().to_string_lossy().into_owned();
    let env = |k: &str| match k {
        "PADDOCK_DEV_TARGETS" => Some(dt.clone()),
        "CI" => Some("true".to_string()),
        _ => None,
    };
    assert!(run_tmp_capped(&d.path().join("wt/alpha"), &env, usize::MAX).unwrap().is_none());
    assert!(!d.path().join("tt").exists());
}

/// A test's fixture repository lives inside the run's folder; a folder of its own for it would be left behind each time (1275 of the
/// 1286 folders in `tt` on 2026-12-24 were these).
#[test]
fn a_worktree_inside_the_test_temp_container_gets_no_folder_of_its_own() {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    let env = dev_targets_env(&dt);
    let fixture = dt.join("tt/0011aabb/r000001/.tmpX/checkout");
    std::fs::create_dir_all(&fixture).unwrap();
    assert!(run_tmp_capped(&fixture, &env, usize::MAX).unwrap().is_none());
    assert_eq!(
        std::fs::read_dir(dt.join("tt")).unwrap().count(),
        1,
        "nothing was added beside the run's own folder"
    );
    let real_one = run_tmp_capped(&dt.join("wt/alpha"), &env, usize::MAX).unwrap();
    assert!(real_one.is_some(), "control: a worktree outside the container gets one");
}

/// The clean-up of killed runs lists the worktree's folder. Behind a link that is somebody else's folder, with names it may take for runs.
#[cfg(unix)]
#[test]
fn a_link_in_the_place_of_the_test_temp_folder_is_refused_and_nothing_behind_it_goes() {
    for link_at in ["tt", "tt/<hash>"] {
        let d = tempfile::tempdir().unwrap();
        let dt = paddock_env::winpath::real(d.path()).unwrap();
        let env = dev_targets_env(&dt);
        let wt = dt.join("wt/alpha");
        let own = test_tmp_folder(&dt, &wt);
        let foreign = dt.join("foreign");
        let link = if link_at == "tt" { dt.join("tt") } else { own.clone() };
        // What a link at that place leads the run to.
        let behind = if link_at == "tt" {
            foreign.join(own.file_name().unwrap())
        } else {
            foreign.clone()
        };
        std::fs::create_dir_all(behind.join("r00aa11")).unwrap();
        std::fs::write(behind.join("r00aa11.lock"), "").unwrap();
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&foreign, &link).unwrap();
        let got = run_tmp_capped(&wt, &env, usize::MAX).map(|r| r.is_some());
        assert!(behind.join("r00aa11").is_dir(), "{link_at}: {got:?}");
        let why = got.expect_err(link_at);
        for part in [&link, &foreign] {
            let part = part.display().to_string();
            assert!(why.contains(&part), "{link_at}: {why}");
        }
        assert!(why.contains("Next"), "{link_at}: {why}");
    }
}

/// The dev-targets folder itself may be a link (to another disk): it is where the machine's owner put it.
#[cfg(unix)]
#[test]
fn a_dev_targets_folder_behind_a_link_works_as_before() {
    let d = tempfile::tempdir().unwrap();
    let base = paddock_env::winpath::real(d.path()).unwrap();
    std::fs::create_dir(base.join("disk")).unwrap();
    std::os::unix::fs::symlink(base.join("disk"), base.join("dt")).unwrap();
    let dt = base.join("dt");
    let env = dev_targets_env(&dt);
    let run = run_tmp_capped(&dt.join("wt/alpha"), &env, usize::MAX).unwrap().unwrap();
    let path = run.path().to_path_buf();
    assert!(path.is_dir());
    drop(run);
    assert!(!path.exists());
}

/// A test that leaves a folder nobody may write, or a file whose access list denies its removal (paddock-env's own ACL test did,
/// on every run), must not keep the run's folder for ever.
#[cfg(unix)]
#[test]
fn a_run_folder_is_removed_though_a_test_left_a_folder_without_write_permission() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    let env = dev_targets_env(&dt);
    let run = run_tmp_capped(&dt.join("wt/alpha"), &env, usize::MAX).unwrap().unwrap();
    let locked = run.path().join("checkout/locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::write(locked.join("x"), b"x").unwrap();
    #[cfg(target_os = "macos")]
    deny_delete(&locked.join("x"));
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    let path = run.path().to_path_buf();
    drop(run);
    assert!(!path.exists());
}

#[cfg(target_os = "macos")]
fn deny_delete(file: &Path) {
    let status = paddock_env::command::command("/bin/chmod")
        .args(["+a", "everyone deny delete"])
        .arg(file)
        .status()
        .unwrap();
    assert!(status.success());
}

/// A container that cannot be read may hold a folder of the worktree: the drop says so instead of naming none.
#[cfg(unix)]
#[test]
fn a_container_that_cannot_be_read_is_named_by_the_plan_and_the_eviction() {
    use std::os::unix::fs::PermissionsExt;
    if !paddock_testkit::denied::modes_bind() {
        paddock_testkit::not_measured!(paddock_testkit::denied::NOT_BOUND);
    }
    let d = tempfile::tempdir().unwrap();
    let shut = d.path().join("gen-check");
    std::fs::create_dir(&shut).unwrap();
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();
    let wt = d.path().join("wt/alpha");
    let said = [plan_for_worktree(d.path(), &wt), evict_with(d.path(), &wt, Ok(Vec::new()))];
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o700)).unwrap();
    for ev in said {
        let named = ev.kept.iter().any(|(p, why)| *p == shut && why.to_string().contains("not known"));
        assert!(named, "{ev:?}");
    }
}

/// The dry run of a drop asks every folder what the drop will ask, with the worktree gone by then: a young scratch folder stays, a
/// young test temp folder goes with its worktree, and a repository with work of its own keeps a build folder.
#[test]
fn the_plan_of_a_drop_asks_what_the_drop_asks() {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    let wt = dt.join("wt/alpha");
    std::fs::create_dir_all(&wt).unwrap();
    let make = |rel: &str, owner: &str| {
        let dir = dt.join(rel);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f"), "x").unwrap();
        record_as(&dir, Kind::Build, owner, &wt).unwrap();
        dir
    };
    let notes = make("scratch/alpha-1", SCRATCH_OWNER);
    let tmp = make("tt/1a2b3c4d", TEST_TMP_OWNER);
    let work = make("alpha-build", "dev:worktree-build");
    std::fs::create_dir_all(work.join("mine.git/objects")).unwrap();
    std::fs::create_dir_all(work.join("mine.git/refs")).unwrap();
    std::fs::write(work.join("mine.git/HEAD"), "x").unwrap();
    let names = |ev: &Eviction| {
        let mut kept: Vec<PathBuf> = ev.kept.iter().map(|(p, _)| p.clone()).collect();
        kept.sort();
        (ev.removed.iter().map(|r| r.path.clone()).collect::<Vec<_>>(), kept)
    };
    let plan = plan_for_worktree(&dt, &wt);
    if cfg!(windows) {
        assert!(plan.removed.is_empty(), "the processes are not known there: {plan:?}");
        return;
    }
    assert_eq!(names(&plan), (vec![tmp.clone()], vec![work, notes]), "{plan:?}");
    std::fs::rename(&wt, dt.join("elsewhere")).unwrap();
    let done = evict_with(&dt, &wt, Ok(Vec::new()));
    assert_eq!(names(&done), names(&plan), "the drop does what the plan says: {done:?}");
}

/// Whether a run holds a lane that cannot be looked at is not known; one that is gone holds nothing.
#[test]
fn a_lane_that_cannot_be_looked_at_is_not_free() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("file"), "x").unwrap();
    assert!(lanes::hold(&d.path().join("file/ready-check-lane-0")).is_err());
    assert!(matches!(
        lanes::hold(&d.path().join("ready-check-lane-0")),
        Ok(lanes::Hold::NotALane)
    ));
}
