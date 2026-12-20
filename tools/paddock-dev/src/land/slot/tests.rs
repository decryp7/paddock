use super::*;
use crate::worktree::git::Repo;

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = crate::git_env::git().args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// A repository with `main` (a.txt, a .gitignore for `*.gen`, `cache/`, `target/`) and branch `other` (b.txt), and a worktree root.
struct Fixture {
    _dir: tempfile::TempDir,
    main: PathBuf,
    root: PathBuf,
    a: String,
    b: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main");
    let root = dir.path().join("wt");
    std::fs::create_dir_all(&main).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    git_in(&main, &["init", "-q", "-b", "main"]);
    git_in(&main, &["config", "user.name", "t"]);
    git_in(&main, &["config", "user.email", "t@example.invalid"]);
    git_in(&main, &["config", "commit.gpgsign", "false"]);
    std::fs::write(main.join(".gitignore"), "*.gen\ncache/\ntarget/\n").unwrap();
    std::fs::write(main.join("a.txt"), "one\n").unwrap();
    git_in(&main, &["add", "-A"]);
    git_in(&main, &["commit", "-q", "-m", "chore: base"]);
    let a = git_in(&main, &["rev-parse", "HEAD"]);
    git_in(&main, &["checkout", "-q", "-b", "other"]);
    std::fs::write(main.join("b.txt"), "two\n").unwrap();
    git_in(&main, &["add", "-A"]);
    git_in(&main, &["commit", "-q", "-m", "fix: b"]);
    let b = git_in(&main, &["rev-parse", "HEAD"]);
    git_in(&main, &["checkout", "-q", "main"]);
    Fixture {
        _dir: dir,
        main,
        root,
        a,
        b,
    }
}

impl Fixture {
    fn repo(&self) -> Repo {
        Repo::discover(&self.main).unwrap()
    }

    /// A slot worktree made by hand (as an earlier landing would have left it), detached at `at`.
    fn make(&self, k: usize, at: &str) -> PathBuf {
        let path = self.root.join(land_slot_name(k));
        git_in(&self.main, &["worktree", "add", "--detach", "-q", path.to_str().unwrap(), at]);
        path
    }

    fn claim(&self, branch: &str, target: &str) -> Claimed {
        claim(&self.repo(), &self.root, branch, target, "run-1", &|_| true).unwrap()
    }

    fn write_record(&self, k: usize, state: State, branch: &str, target: &str, heads: &[&str]) {
        let rec = Record {
            state,
            run: "old".into(),
            branch: branch.into(),
            target: target.into(),
            heads: heads.iter().map(|h| h.to_string()).collect(),
        };
        write_record(&land_record_path(&self.repo(), k), &rec).unwrap();
    }
}

fn slot_of(c: Claimed) -> Slot {
    match c {
        Claimed::Slot(s, _) => s,
        Claimed::Busy(why) => panic!("no slot: {why:?}"),
    }
}

fn busy_of(c: Claimed) -> Vec<String> {
    match c {
        Claimed::Busy(why) => why,
        Claimed::Slot(s, _) => panic!("a slot was taken: {}", s.path().display()),
    }
}

#[test]
fn a_record_is_read_back_and_a_text_that_is_none_is_refused() {
    let rec = Record {
        state: State::InUse,
        run: "r".into(),
        branch: "fix/x".into(),
        target: "abc".into(),
        heads: vec!["d1".into(), "d2".into()],
    };
    assert_eq!(Record::parse(&rec.render()), Some(rec.clone()));
    assert!(rec.knows("abc") && rec.knows("d2") && !rec.knows("zzz"));
    assert_eq!(Record::parse("state=sleeping\nrun=r\nbranch=b\ntarget=t\nheads=\n"), None);
    assert_eq!(Record::parse("garbage"), None);
}

#[test]
fn a_slot_is_land_own_only_when_nothing_is_unfinished_or_changed_and_head_is_a_commit_land_left() {
    let rec = Record {
        state: State::Ended,
        run: "r".into(),
        branch: "fix/x".into(),
        target: "t1".into(),
        heads: vec!["m1".into()],
    };
    let tree = |head: &str, dirty: bool, unfinished| Tree {
        head: head.into(),
        tracked_dirty: dirty,
        unfinished,
    };
    assert_eq!(judge(Some(&rec), &tree("t1", false, None)), Ok(()));
    assert_eq!(judge(Some(&rec), &tree("m1", false, None)), Ok(()), "a merge land recorded");
    assert!(
        judge(Some(&rec), &tree("zz", false, None))
            .unwrap_err()
            .contains("not a commit land left")
    );
    assert!(judge(Some(&rec), &tree("t1", true, None)).unwrap_err().contains("tracked files"));
    assert!(
        judge(Some(&rec), &tree("t1", false, Some("merge")))
            .unwrap_err()
            .contains("unfinished merge")
    );
    assert!(judge(None, &tree("t1", false, None)).unwrap_err().contains("no record"));
    let killed = Record {
        state: State::InUse,
        ..rec
    };
    assert_eq!(
        judge(Some(&killed), &tree("t1", false, None)),
        Ok(()),
        "a killed landing's slot is still land's own"
    );
}

#[test]
fn the_switch_removes_untracked_and_ignored_files_except_what_a_prerequisite_provides_target_folders_and_cargo() {
    let ignored: Vec<String> = [
        "node_modules/",
        "ui/dist/",
        "x.gen",
        "cache/",
        "crates/target/",
        ".cargo/",
        "apps/debrief/.cargo/dev-test.toml",
        "ui/projects/paddock-ui/css/tokens.css",
        "ui/projects/paddock-ui/css/other.css",
    ]
    .map(String::from)
    .to_vec();
    let provides: Vec<String> = [
        "node_modules/.package-lock.json",
        "ui/dist/paddock-ui/package.json",
        "ui/projects/paddock-ui/css/tokens.css",
        "apps/debrief/.cargo/dev-test.toml",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(
        ignored_to_remove(&ignored, &provides),
        ["x.gen", "cache/", "ui/projects/paddock-ui/css/other.css"],
        "kept: node_modules, ui/dist, target and .cargo folders, the files a prerequisite provides"
    );
}

#[test]
fn a_switch_leaves_no_file_of_the_earlier_branch_behind_but_keeps_a_target_folder() {
    let f = fixture();
    let path = f.make(1, &f.a);
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    // what a landing of the earlier branch left: an untracked file, an ignored generator output, an ignored cache, a build folder
    std::fs::write(path.join("untracked.txt"), "x").unwrap();
    std::fs::write(path.join("out.gen"), "x").unwrap();
    std::fs::create_dir_all(path.join("cache")).unwrap();
    std::fs::write(path.join("cache/c"), "x").unwrap();
    std::fs::create_dir_all(path.join("target")).unwrap();
    std::fs::write(path.join("target/t"), "x").unwrap();
    let slot = slot_of(f.claim("next", &f.b));
    assert_eq!(slot.path(), path);
    assert_eq!(git_in(&path, &["rev-parse", "HEAD"]), f.b, "switched to the target");
    for gone in ["untracked.txt", "out.gen", "cache"] {
        assert!(!path.join(gone).exists(), "{gone} of the earlier branch is gone");
    }
    assert!(path.join("target/t").exists(), "a target folder stays warm");
    assert!(path.join("b.txt").exists());
}

#[test]
fn the_record_is_written_before_the_switch_and_a_killed_landing_leaves_a_slot_that_is_land_own() {
    let f = fixture();
    let path = f.make(1, &f.a);
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    let slot = slot_of(f.claim("next", &f.b));
    let text = std::fs::read_to_string(land_record_path(&f.repo(), 1)).unwrap();
    let rec = Record::parse(&text).unwrap();
    assert_eq!(
        (rec.state, rec.branch.as_str(), rec.target.as_str()),
        (State::InUse, "next", f.b.as_str())
    );
    // killed: the value is leaked, so no end is written and the lock goes with the process; here the lock is let go by forgetting the record's writer
    std::mem::forget(slot);
    // the lock of a forgotten value stays in this process, so read the judgement the next process would make
    let tree = read_tree(&path).unwrap();
    assert_eq!(judge(Some(&rec), &tree), Ok(()));
}

#[test]
fn a_slot_someone_worked_in_is_skipped_with_the_reason_and_nothing_in_it_is_touched() {
    let f = fixture();
    let path = f.make(1, &f.a);
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    std::fs::write(path.join("a.txt"), "someone's edit\n").unwrap();
    std::fs::write(path.join("notes.txt"), "mine").unwrap();
    // slot 2 is not there yet and is made; make slot 2 held by a record-less foreign checkout instead:
    f.make(2, &f.a);
    let why = busy_of(f.claim("next", &f.b));
    assert_eq!(why.len(), 2, "{why:?}");
    assert!(
        why[0].contains("land-1 holds work land did not leave") && why[0].contains("tracked files"),
        "{why:?}"
    );
    assert!(why[1].contains("land-2") && why[1].contains("no record"), "{why:?}");
    assert_eq!(std::fs::read_to_string(path.join("a.txt")).unwrap(), "someone's edit\n");
    assert!(
        path.join("notes.txt").exists(),
        "an untracked file is not cleaned in a slot that was skipped"
    );
    assert_eq!(git_in(&path, &["rev-parse", "HEAD"]), f.a, "not switched");
}

#[test]
fn a_held_slot_is_skipped_for_the_next_one_and_all_held_stops_before_anything_else() {
    let f = fixture();
    f.make(1, &f.a);
    f.make(2, &f.a);
    f.write_record(1, State::Ended, "e", &f.a, &[]);
    f.write_record(2, State::Ended, "e", &f.a, &[]);
    let first = slot_of(f.claim("one", &f.b));
    let second = slot_of(f.claim("two", &f.b));
    assert_ne!(first.index(), second.index());
    let why = busy_of(f.claim("three", &f.b));
    assert_eq!(why.len(), 2);
    assert!(why.iter().all(|w| w.contains("is held by another landing")), "{why:?}");
    drop(first);
    assert_eq!(slot_of(f.claim("three", &f.b)).index(), 1, "a released slot is the first free one");
}

#[test]
fn a_slot_not_in_the_compile_cache_base_list_gives_one_notice_and_is_still_used() {
    let f = fixture();
    f.make(1, &f.a);
    f.write_record(1, State::Ended, "e", &f.a, &[]);
    match claim(&f.repo(), &f.root, "next", &f.b, "r", &|_| false).unwrap() {
        Claimed::Slot(_, notes) => {
            assert_eq!(notes.len(), 1);
            assert!(notes[0].contains("land-1 isn't known to the compile cache"), "{notes:?}");
        }
        Claimed::Busy(w) => panic!("{w:?}"),
    }
}

#[test]
fn the_slot_count_is_a_setting_with_a_default_and_a_limit() {
    let f = fixture();
    assert_eq!(slot_count(&f.repo()), DEFAULT_SLOTS);
    git_in(&f.main, &["config", SETTING, "3"]);
    assert_eq!(slot_count(&f.repo()), 3);
    git_in(&f.main, &["config", SETTING, "99"]);
    assert_eq!(slot_count(&f.repo()), MAX_SLOTS);
    git_in(&f.main, &["config", SETTING, "nonsense"]);
    assert_eq!(slot_count(&f.repo()), DEFAULT_SLOTS);
}

#[test]
fn a_slot_folder_is_named_by_number_and_a_landing_worktree_of_another_name_is_none() {
    assert_eq!(crate::kept_folders::lanes::land_slot_index(Path::new("/w/land-2")), Some(2));
    assert_eq!(crate::kept_folders::lanes::land_slot_index(Path::new("/w/land-main")), None);
    assert_eq!(
        crate::kept_folders::lanes::land_slot_index(Path::new("/w/land-fix-publish-credentials")),
        None
    );
}
