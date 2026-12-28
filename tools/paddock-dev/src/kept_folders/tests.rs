//! The register and the eviction (ER-51): the register names every script that derives a kept folder's root, and a dropped worktree's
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
fn the_register_names_every_script_that_derives_a_kept_folders_root_and_no_other() {
    let root = repo_root();
    let found = marker_files(&root);
    assert!(!found.is_empty(), "the scan found no file at all: it cannot see the tree");
    let problems = problems(&register(), &found);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn a_new_script_that_derives_a_kept_folder_is_found_and_refused() {
    // The positive control: a tree with one registered script and one new script that picks a root itself.
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("scripts");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("known.sh"), "x=\"$SCCACHE_DIR\"\n").unwrap();
    std::fs::write(src.join("new_cache.sh"), "mkdir \"$PADDOCK_DEV_HOME/mine\"\n").unwrap();
    std::fs::write(d.path().join("dev"), "tbase=${PADDOCK_DEV_TARGET_DIR:-$tool/target}\n").unwrap();
    let found = marker_files(d.path());
    assert_eq!(found, ["dev", "scripts/known.sh", "scripts/new_cache.sh"]);
    let reg = parse(
        "[[entry]]\nid='k'\npath='p'\nshared_by='s'\nkey='k'\nlock='l'\nowner='o'\ncap='c'\neviction='e'\nsites=['scripts/known.sh', 'dev']\n",
    )
    .unwrap();
    let p = problems(&reg, &found);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!(p[0].contains("new_cache.sh") && p[0].contains("does not name it"), "{p:?}");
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
fn a_comment_of_a_script_does_not_count_as_deriving_a_root() {
    assert!(!matches_text("# PADDOCK_DEV_TARGET_DIR is read below\n"));
    assert!(matches_text("x=\"${SCCACHE_DIR:-t}\"\n"));
}

/// Both ways: an entry nobody can name, and a name for a folder that is nowhere described.
#[test]
fn the_code_and_the_register_name_the_same_kept_folders() {
    let register = register();
    let ids: Vec<&str> = crate::kept_names::Kept::ALL.iter().map(|k| k.id()).collect();
    assert_eq!(unequal(&register, &ids), Vec::<String>::new());
    let one_less = unequal(&register, &ids[1..]);
    assert!(one_less.len() == 1 && one_less[0].contains(ids[0]), "{one_less:?}");
    let one_more = unequal(&register, &[&ids[..], &["no-such-folder"]].concat());
    assert!(one_more.len() == 1 && one_more[0].contains("no-such-folder"), "{one_more:?}");
}

/// An entry and a name can stay behind when the code that made the folder goes. The names' own file and the tests don't count as use.
#[test]
fn every_kept_folder_is_still_asked_for_by_somebody() {
    let register = register();
    let ids: Vec<(String, &str)> = crate::kept_names::Kept::ALL.iter().map(|k| (format!("{k:?}"), k.id())).collect();
    let sources = sources(&repo_root());
    assert!(sources.len() > 300, "only {} files were read", sources.len());
    assert_eq!(nobodys(&register, &ids, ELSEWHERE, &sources), Vec::<String>::new());

    let of = |elsewhere: &[(&str, &str, &str)], code: &str| {
        nobodys(
            &register,
            &[("Worktrees".to_string(), "worktrees")],
            elsewhere,
            &[("a.rs".to_string(), code.to_string())],
        )
    };
    let line = [("worktrees", "a.rs", "\"wt\"")];
    assert!(of(&[], "For::Kept(Kept::Worktrees)").is_empty() && of(&line, "join(\"wt\")").is_empty());
    for (elsewhere, code, says) in [
        (&[][..], "Kept::WorktreesOfOthers", "nothing asks"),
        (&line[..], "join(\"other\")", "holds no"),
        (&line[..], "Kept::Worktrees, \"wt\"", "take its line out"),
        (&[("gone", "a.rs", "x")][..], "Kept::Worktrees", "no entry"),
    ] {
        let said = of(elsewhere, code);
        assert!(said.len() == 1 && said[0].contains(says), "{code}: {said:?}");
    }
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
    assert_eq!(planned.len(), 3, "{planned:?}");
    assert!(plan.bytes() >= 3 * 4096, "{}", plan.bytes());
    assert!(
        gen_alpha.try_exists().unwrap() && top_alpha.try_exists().unwrap(),
        "a plan removes nothing"
    );

    let done = evict_with(&dt, &alpha, Ok(Vec::new()));
    assert_eq!(done.removed.len(), 3, "{done:?}");
    // The unrecorded `alpha-unrecorded` is named, with its reason, and never removed (the lookalike rule, user 2026-12-03).
    assert_eq!(done.kept.len(), 1, "{done:?}");
    assert!(
        done.kept[0].0.ends_with("alpha-unrecorded") && done.kept[0].1.contains("no owner record"),
        "{done:?}"
    );
    assert!(done.bytes() >= 3 * 4096);
    for gone in [&gen_alpha, &top_alpha, &scratch_alpha] {
        assert!(!gone.try_exists().unwrap(), "{} should be gone", gone.display());
    }
    for kept in [&gen_beta, &alpha_two, &no_record, &worktree_itself] {
        assert!(
            kept.try_exists().unwrap(),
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
    let alpha = dt.join("worktrees/alpha");
    let mut r = Record::new(Kind::Build, "dev:test");
    r.link = key(&alpha);
    record::write(&dir, &r).unwrap();
    let busy = evict_with(&dt, &alpha, Ok(vec![dir.clone()]));
    assert!(busy.removed.is_empty() && dir.try_exists().unwrap(), "{busy:?}");
    assert_eq!(busy.kept.len(), 1, "{busy:?}");
    assert!(busy.kept[0].1.contains("process"), "{busy:?}");
    let unknown = evict_with(&dt, &alpha, Err("unreadable".into()));
    assert!(
        unknown.removed.is_empty() && dir.try_exists().unwrap(),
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
    assert!(worktree_key(&a).starts_with("alpha-"));
}

#[test]
fn a_folder_named_by_the_worktree_key_goes_with_it_though_its_record_is_missing_or_unlinked() {
    // The 2026-12-03 drop of 100 worktrees left gen-check folders whose only record sat on the workspace folder, with no link.
    let d = tempfile::tempdir().unwrap();
    let wt = d.path().join("wt/alpha");
    std::fs::create_dir_all(&wt).unwrap();
    let keyed = d.path().join("gen-check").join(worktree_key(&wt));
    std::fs::create_dir_all(keyed.join("crates")).unwrap();
    std::fs::write(keyed.join("crates/artifact"), b"x").unwrap();
    record::write(&keyed.join("crates"), &Record::new(Kind::Build, "dev:gen-check")).unwrap();
    let other = d.path().join("gen-check/beta-00000000");
    std::fs::create_dir_all(&other).unwrap();
    let ev = evict_with(d.path(), &wt, Ok(vec![]));
    assert!(!keyed.try_exists().unwrap(), "the key-named folder goes: {ev:?}");
    assert!(other.try_exists().unwrap(), "another worktree's keyed folder stays");
    assert_eq!(ev.removed.len(), 1, "{ev:?}");
}

/// A record that cannot be read (a damaged one, so on every system) says that somebody owns the folder: nobody writes over it, and neither the
/// plan nor the drop takes the folder. The worktree's other folder goes all the same.
#[test]
fn a_folder_whose_owner_record_cannot_be_read_is_nobodys_to_take() {
    let d = tempfile::tempdir().unwrap();
    let wt = d.path().join("wt/alpha");
    std::fs::create_dir_all(&wt).unwrap();
    let keyed = d.path().join("gen-check").join(worktree_key(&wt));
    std::fs::create_dir_all(&keyed).unwrap();
    std::fs::write(record::path_of(&keyed), "= = =").unwrap();
    // Only a hash names this one, so nothing else than its record or that name leads to it.
    let tmp = test_tmp_folder(d.path(), &wt);
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(record::path_of(&tmp), "= = =").unwrap();
    let good = d.path().join("alpha-crates");
    record_owner(&good, "dev:test", &wt).unwrap();

    let why = record_owner(&keyed, "someone:else", &wt).unwrap_err();
    assert!(why.contains("unreadable") && why.contains("run this again"), "{why}");
    let plan = plan_for_worktree(d.path(), &wt);
    let done = evict_with(d.path(), &wt, Ok(vec![]));
    for (ev, next) in [
        (plan, "before the drop"),
        (done, "delete the folder by hand when no program uses it"),
    ] {
        let removed: Vec<_> = ev.removed.iter().map(|e| &e.path).collect();
        assert_eq!(removed, [&good], "{ev:?}");
        let mut kept: Vec<_> = ev.kept.iter().map(|(p, _)| p).collect();
        kept.sort();
        assert_eq!(kept, [&keyed, &tmp], "{ev:?}");
        assert!(ev.kept.iter().all(|(_, why)| why.contains(next) && !why.contains('\n')), "{ev:?}");
    }
    assert!(!good.try_exists().unwrap());
    for dir in [&keyed, &tmp] {
        assert_eq!(std::fs::read_to_string(record::path_of(dir)).unwrap(), "= = =");
    }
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
        assert!(ev.kept.iter().all(|(_, why)| why.contains("no owner record")), "{ev:?}");
    }
    assert!(
        unrecorded.try_exists().unwrap() && top.try_exists().unwrap(),
        "never removed on a name alone"
    );
}

/// A record that can't be read is not a missing one, and the folders over the limit are counted.
#[test]
fn a_lookalike_with_an_unreadable_record_says_so_and_the_rest_is_counted() {
    let d = tempfile::tempdir().unwrap();
    let wt = d.path().join("wt/notify-9");
    std::fs::create_dir_all(&wt).unwrap();
    let odd = d.path().join("notify-9-a");
    std::fs::create_dir_all(&odd).unwrap();
    std::fs::write(record::path_of(&odd), "= = =").unwrap();
    assert!(record::read(&odd).is_err(), "the look fails here");
    let kept = lookalikes(d.path(), &wt);
    assert!(
        matches!(&kept[..], [(p, why)] if *p == odd && why.contains("is unreadable") && why.contains("is not known")),
        "{kept:?}"
    );
    for n in 0..MAX_LOOKALIKES + 2 {
        std::fs::create_dir_all(d.path().join(format!("notify-9-b{n}"))).unwrap();
    }
    let kept = lookalikes(d.path(), &wt);
    assert_eq!(kept.len(), MAX_LOOKALIKES + 1);
    assert!(kept.last().unwrap().1.starts_with("3 more folders"), "{kept:?}");
}

/// The names in a container can be read, and nothing about them: the folder with this worktree's key may be there.
#[cfg(unix)]
#[test]
fn a_keyed_folder_that_cannot_be_looked_at_is_listed() {
    if !paddock_testkit::file_rights_hold() {
        paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
    }
    let d = tempfile::tempdir().unwrap();
    let wt = d.path().join("wt/notify-9");
    // Before its key is asked for: that is made from the real path, and a temp folder can be named through a link (/var on macOS).
    std::fs::create_dir_all(&wt).unwrap();
    let keyed = d.path().join("gen-check").join(worktree_key(&wt));
    std::fs::create_dir_all(&keyed).unwrap();
    let shut = paddock_testkit::shut_folder(&d.path().join("gen-check"), 0o600);
    let ev = plan_for_worktree(d.path(), &wt);
    drop(shut);
    assert!(ev.removed.is_empty(), "{ev:?}");
    assert!(
        ev.kept.iter().any(|(p, why)| *p == keyed && why.contains("it cannot be looked at")),
        "{ev:?}"
    );
}

/// What cannot be looked at is listed as kept, with the reason: the folder of everything (a name with a zero byte, for root too), and on Unix
/// one with the worktree's name (a link to itself).
#[test]
fn what_an_eviction_cannot_look_at_is_listed() {
    let d = tempfile::tempdir().unwrap();
    let wt = d.path().join("wt/notify-9");
    std::fs::create_dir_all(&wt).unwrap();
    let nowhere = PathBuf::from("a\0b");
    #[cfg_attr(not(unix), expect(unused_mut, reason = "the second case needs a link to itself"))]
    let mut cases = vec![(nowhere.clone(), nowhere)];
    #[cfg(unix)]
    {
        let link = d.path().join("notify-9-crates");
        std::os::unix::fs::symlink("notify-9-crates", &link).unwrap();
        cases.push((d.path().to_path_buf(), link));
    }
    for (dt, unread) in cases {
        for ev in [plan_for_worktree(&dt, &wt), evict_with(&dt, &wt, Ok(vec![]))] {
            assert!(ev.removed.is_empty(), "{ev:?}");
            assert!(
                ev.kept.iter().any(|(p, why)| *p == unread && why.contains("cannot be")),
                "{}: {ev:?}",
                unread.display()
            );
        }
    }
}

/// WP-1 (fseventsd churn): a worktree's test temp folder is made under `<dev-targets>/test-tmp/<key>` with an owner record, a neighbour's
/// is another folder, and a drop removes this one and not the neighbour's (the control).
#[test]
fn a_worktrees_test_temp_folder_is_made_under_dev_targets_and_a_drop_removes_it() {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    let env = |k: &str| (k == "PADDOCK_DEV_TARGETS").then(|| dt.to_string_lossy().into_owned());
    let (alpha, beta) = (dt.join("wt/alpha"), dt.join("wt/beta"));
    let a = test_tmp_capped(&alpha, &env, usize::MAX)
        .unwrap()
        .expect("outside CI a folder is made");
    let b = test_tmp_capped(&beta, &env, usize::MAX).unwrap().unwrap();
    assert_eq!(a, test_tmp_folder(&dt, &alpha));
    assert!(a.starts_with(dt.join("tt")), "{a:?}");
    assert_ne!(a, b, "two worktrees never share one");
    assert!(
        paddock_testkit::path::is_dir(&a) && matches!(record::read(&a), Ok(Some(_))),
        "the folder has its owner record"
    );
    std::fs::write(a.join("fixture"), vec![1u8; 4096]).unwrap();

    let done = evict_with(&dt, &alpha, Ok(Vec::new()));
    assert!(done.removed.iter().any(|e| e.path == a), "{done:?}");
    assert!(!a.try_exists().unwrap(), "the drop removed the worktree's test temp folder");
    assert!(paddock_testkit::path::is_dir(&b), "a neighbour's folder stays");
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
    assert!(!d.path().join("tt").try_exists().unwrap(), "nothing was made");
}

/// A test's own worktree lies in the test temp folder of the worktree that runs the test: it gets no second one.
#[test]
fn a_worktree_inside_a_test_temp_folder_gets_none_of_its_own() {
    let d = tempfile::tempdir().unwrap();
    let env = |k: &str| (k == "PADDOCK_DEV_TARGETS").then(|| d.path().to_string_lossy().into_owned());
    let inner = d.path().join("tt/0123abcd/.tmpX/wt/alpha");
    std::fs::create_dir_all(&inner).unwrap();
    assert_eq!(test_tmp_capped(&inner, &env, usize::MAX), Ok(None));
    assert_eq!(std::fs::read_dir(d.path().join("tt")).unwrap().count(), 1, "nothing was made");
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
    let err = test_tmp(&d.path().join("wt/alpha"), &env).unwrap_err();
    assert!(err.contains("104-byte") && err.contains("shorter folder"), "{err}");
    assert!(!deep.try_exists().unwrap(), "a refused folder is not made");
}

/// The folder can be read and not written in: its last use stays as it was, and that is said.
#[cfg(unix)]
#[test]
fn a_last_use_that_cannot_be_written_down_is_said() {
    if !paddock_testkit::file_rights_hold() {
        paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
    }
    let d = tempfile::tempdir().unwrap();
    let (dir, wt) = (d.path().join("build"), d.path().join("wt"));
    record_owner(&dir, "me", &wt).unwrap();
    let mut record = record::read(&dir).unwrap().unwrap();
    record.last_used = 1;
    record::write(&dir, &record).unwrap();
    let shut = paddock_testkit::shut_folder(&dir, 0o500);
    let why = record_owner(&dir, "me", &wt).unwrap_err();
    assert!(why.contains("check that this user may write there"), "{why}");
    drop(shut);
    record_owner(&dir, "me", &wt).unwrap();
    assert!(record::read(&dir).unwrap().unwrap().last_used > 1);
}
