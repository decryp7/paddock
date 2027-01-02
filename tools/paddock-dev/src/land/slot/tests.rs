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
        claim_with(self, branch, target, &|_| true)
    }

    fn claim_one(&self, branch: &str, target: &str) -> Claimed {
        self.claim(branch, target)
    }

    fn write_record_with(&self, k: usize, at: &str, untracked: Vec<String>) {
        let rec = Record {
            state: State::Ended,
            run: "old".into(),
            branch: "earlier".into(),
            target: at.into(),
            heads: Vec::new(),
            untracked: Some(untracked),
        };
        write_record(&land_record_path(&self.repo(), k), &rec).unwrap();
    }

    fn write_record(&self, k: usize, state: State, branch: &str, target: &str, heads: &[&str]) {
        let rec = Record {
            state,
            run: "old".into(),
            branch: branch.into(),
            target: target.into(),
            heads: heads.iter().map(|h| h.to_string()).collect(),
            untracked: Some(Vec::new()),
        };
        write_record(&land_record_path(&self.repo(), k), &rec).unwrap();
    }
}

fn claim_with(f: &Fixture, branch: &str, target: &str, known: &dyn Fn(&Path) -> bool) -> Claimed {
    let none = || Ok(Vec::new());
    let env = Env {
        known_to_cache: known,
        process_folders: &none,
        line_endings: &machine_line_endings,
        dev_targets: None,
    };
    claim(&f.repo(), &f.root, branch, target, "run-1", &env).unwrap()
}

fn slot_of(c: Claimed) -> Slot {
    match c {
        Claimed::Slot(s, _) => *s,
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
        untracked: Some(vec!["gen/out.txt".into(), "a b.txt".into()]),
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
        untracked: Some(vec!["left.txt".into()]),
    };
    let tree = |head: &str, dirty: bool, unfinished| Tree {
        head: head.into(),
        tracked_changed: if dirty { vec!["M a.txt".to_string()] } else { Vec::new() },
        unfinished,
        untracked: Vec::new(),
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
    f.write_record_with(1, &f.a, vec!["untracked.txt".to_string()]);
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
        assert!(!path.join(gone).try_exists().unwrap(), "{gone} of the earlier branch is gone");
    }
    assert!(path.join("target/t").try_exists().unwrap(), "a target folder stays warm");
    assert!(path.join("b.txt").try_exists().unwrap());
}

/// Roadmap 2151: main had taken out a part of the tree with its ignore rule. What that part had left in the slot was a new file then, and
/// the push check took 41 of them for uncommitted changes.
#[test]
fn what_only_the_earlier_commit_ignored_is_gone_after_the_switch() {
    let f = fixture();
    let path = f.make(1, &f.a);
    f.write_record_with(1, &f.a, Vec::new());
    git_in(&f.main, &["checkout", "-q", "other"]);
    std::fs::write(f.main.join(".gitignore"), "target/\n").unwrap();
    git_in(&f.main, &["commit", "-q", "-am", "chore: no generator any more"]);
    let without_the_rule = git_in(&f.main, &["rev-parse", "HEAD"]);
    std::fs::write(path.join("out.gen"), "x").unwrap();
    std::fs::create_dir_all(path.join("cache")).unwrap();
    std::fs::write(path.join("cache/c"), "x").unwrap();
    assert_eq!(read_tree(&path).unwrap().untracked, Vec::<String>::new(), "ignored until now");
    let slot = slot_of(f.claim("next", &without_the_rule));
    assert_eq!(slot.path(), path, "the slot is land's own");
    assert_eq!(read_tree(&path).unwrap().untracked, Vec::<String>::new());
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

/// The switch deletes the new files that nobody named. So when one of git's two lists broke off, which files are there is not known.
#[test]
fn a_list_of_new_files_that_broke_off_is_no_tree() {
    let f = fixture();
    let path = f.make(1, &f.a);
    std::fs::write(path.join("kept.txt"), "the only copy").unwrap();
    std::fs::write(path.join("late.txt"), "the only copy").unwrap();
    let git = SlotGit::new(&path, Vec::new());
    let said = || git.git.uncommitted_told(&[], &["--untracked-files=all"]).unwrap();
    let files = || untracked_in(&git).unwrap();
    assert_eq!(files(), ["kept.txt", "late.txt"]);
    assert_eq!(tree_from(&git, said(), files()).unwrap().untracked, files(), "whole lists agree");
    let why = tree_from(&git, said(), files()[..1].to_vec()).unwrap_err();
    assert!(why.contains("git status names 2 and git ls-files 1"), "{why}");
    // By its name: on Windows files with other line endings can stand in the list too.
    let short = said().into_iter().filter(|e| !e.ends_with("late.txt")).collect();
    let why = tree_from(&git, short, files()).unwrap_err();
    assert!(why.contains("git status names 1 and git ls-files 2"), "{why}");
}

/// A look that failed is not "no merge": the slot is left alone, the reason names the file, and the next slot is used. A link to itself can
/// be followed by nobody, root included.
#[cfg(unix)]
#[test]
fn a_slot_whose_unfinished_merge_cannot_be_looked_for_is_not_used() {
    let f = fixture();
    let path = f.make(1, &f.a);
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    let git_dir = git_at(&path).text(&["rev-parse", "--absolute-git-dir"]).unwrap();
    let merge = Path::new(git_dir.trim()).join("MERGE_HEAD");
    std::os::unix::fs::symlink(&merge, &merge).unwrap();
    f.make(2, &f.a);
    let why = busy_of(f.claim("next", &f.b));
    assert!(
        why[0].contains("land-1 could not be read") && why[0].contains("MERGE_HEAD cannot be looked at"),
        "{why:?}"
    );
    std::fs::remove_file(&merge).unwrap();
    slot_of(f.claim("next", &f.b));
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
        path.join("notes.txt").try_exists().unwrap(),
        "an untracked file is not cleaned in a slot that was skipped"
    );
    assert_eq!(git_in(&path, &["rev-parse", "HEAD"]), f.a, "not switched");
}

/// Git goes over a changed file that it was told not to look at, and the switch would write over it.
#[test]
fn a_changed_file_that_git_was_told_not_to_look_at_makes_the_slot_foreign() {
    let f = fixture();
    git_in(&f.main, &["config", SETTING, "1"]);
    let path = f.make(1, &f.a);
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    git_in(&path, &["update-index", "--assume-unchanged", "a.txt"]);
    std::fs::write(path.join("a.txt"), "the only copy").unwrap();
    assert_eq!(git_in(&path, &["status", "--porcelain"]), "", "the control: git says nothing");
    let why = busy_of(f.claim("next", &f.b));
    assert!(why[0].contains("tracked files in it are changed: M a.txt"), "{why:?}");
    assert_eq!(std::fs::read_to_string(path.join("a.txt")).unwrap(), "the only copy");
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
    // The record says that its landing has ended, and still somebody holds the slot: no landing is named that isn't there.
    f.write_record(1, State::Ended, "e", &f.a, &[]);
    let why = busy_of(f.claim("three", &f.b));
    assert!(
        why[0].contains("the disk clean") && !why[0].contains("held by another landing"),
        "{why:?}"
    );
    drop(first);
    assert_eq!(slot_of(f.claim("three", &f.b)).index(), 1, "a released slot is the first free one");
}

#[test]
fn a_slot_not_in_the_compile_cache_base_list_gives_one_notice_and_is_still_used() {
    let f = fixture();
    f.make(1, &f.a);
    f.write_record(1, State::Ended, "e", &f.a, &[]);
    match claim_with(&f, "next", &f.b, &|_| false) {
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
    let d = tempfile::tempdir().unwrap();
    let index = |name: &str| crate::kept_folders::land_slots::land_slot_index(&d.path().join(name));
    assert_eq!(index("land-2"), Some(2));
    assert_eq!(index("land-main"), None);
    assert_eq!(index("land-fix-publish-credentials"), None);
}

const REGISTER: &str = r#"version = 1
[[prerequisite]]
id = "mods"
what = "modules"
scope = "worktree"
when = "eager"
cost = "fast"
provides = ["node_modules/.package-lock.json"]
keys = ["package-lock.json"]
check = "files"
setup = "./dev deps install"
lock = "none"
owner = "test"

[[prerequisite]]
id = "dist"
what = "built output"
scope = "worktree"
when = "on-demand"
cost = "fast"
provides = ["ui/dist/p.json"]
keys = ["package-lock.json"]
check = "files"
setup = "./dev deps ui"
lock = "none"
owner = "test"

[[prerequisite]]
id = "plain"
what = "no key"
scope = "worktree"
when = "eager"
cost = "fast"
provides = ["tools/made.txt"]
check = "files"
setup = "./dev deps ui"
lock = "none"
owner = "test"
"#;

/// A commit of the fixture that carries a register and a lock file, ignoring the folders the register provides.
fn with_register(f: &Fixture) -> String {
    git_in(&f.main, &["checkout", "-q", "other"]);
    std::fs::create_dir_all(f.main.join("docs")).unwrap();
    std::fs::write(f.main.join("docs/prerequisites.toml"), REGISTER).unwrap();
    std::fs::write(f.main.join("package-lock.json"), "{}\n").unwrap();
    std::fs::write(
        f.main.join(".gitignore"),
        "*.gen\ncache/\ntarget/\nnode_modules/\nui/dist/\ntools/made.txt\n",
    )
    .unwrap();
    git_in(&f.main, &["add", "-A"]);
    git_in(&f.main, &["commit", "-q", "-m", "chore: register"]);
    let c = git_in(&f.main, &["rev-parse", "HEAD"]);
    git_in(&f.main, &["checkout", "-q", "main"]);
    c
}

fn warm(path: &Path) {
    for file in ["node_modules/.package-lock.json", "ui/dist/p.json", "tools/made.txt", "cache/c"] {
        std::fs::create_dir_all(path.join(file).parent().unwrap()).unwrap();
        std::fs::write(path.join(file), "x").unwrap();
    }
}

/// What a landing slot keeps warm: an ignored folder a prerequisite provides stays when its stamp still matches its input at the new commit
/// (so `worktree ready` finds it current by content), and goes when the stamp does not match, so it is made again; one nothing provides goes.
/// That a changed lock file makes `worktree ready` run the setup again is
/// `prerequisites::tests::the_step_acts_on_a_missing_file_and_a_changed_key_and_skips_a_present_current_one`.
#[test]
fn the_switch_keeps_what_the_register_provides_while_its_stamp_matches_and_removes_the_rest() {
    let f = fixture();
    let c = with_register(&f);
    let path = f.make(1, &c);
    f.write_record(1, State::Ended, "earlier", &c, &[]);
    warm(&path);
    let reg = crate::prerequisites::registry::load(&path).unwrap().unwrap();
    // `mods` has a current stamp, `dist` has none: stale
    crate::prerequisites::write_current_stamps(&path, &reg, &["mods"]).unwrap();
    let slot = slot_of(f.claim("next", &c));
    assert_eq!(slot.path(), path);
    assert!(
        path.join("node_modules/.package-lock.json").try_exists().unwrap(),
        "a current prerequisite stays warm"
    );
    assert!(
        path.join("tools/made.txt").try_exists().unwrap(),
        "an entry without keys is never stale"
    );
    assert!(
        !path.join("ui/dist").try_exists().unwrap(),
        "a provided path whose stamp does not match is removed, to be made again"
    );
    assert!(
        !path.join("cache").try_exists().unwrap(),
        "an ignored folder no prerequisite provides is removed"
    );
}

/// The order of a landing: the switch (this claim) comes first and the prerequisites are made after it, from the new commit's inputs
/// (`land::tests::the_trees_tool_and_prerequisites_are_made_before_the_merge_check_each_as_its_own_phase` asserts `prepare` before them).
#[test]
fn the_owner_record_of_a_slot_survives_the_switch() {
    let f = fixture();
    let path = f.make(1, &f.a);
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    git_in(&f.main, &["config", "core.excludesFile", "/dev/null"]);
    std::fs::write(path.join(crate::disk::record::FILE), "kind = \"worktree\"\n").unwrap();
    std::fs::write(f.main.join(".git/info/exclude"), format!("{}\n", crate::disk::record::FILE)).unwrap();
    let _slot = slot_of(f.claim("next", &f.b));
    assert!(
        path.join(crate::disk::record::FILE).try_exists().unwrap(),
        "the owner record stays, so `worktree drop` and `clean` find the folder"
    );
}

#[test]
fn an_untracked_file_a_landing_did_not_leave_makes_the_slot_foreign_even_when_nothing_tracked_changed() {
    let f = fixture();
    let path = f.make(1, &f.a);
    f.make(2, &f.a);
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    f.write_record(2, State::Ended, "earlier", &f.a, &[]);
    std::fs::write(path.join("notes.txt"), "someone's own file").unwrap();
    // slot 2 is free and land's own, so the claim goes on to it and names slot 1's file
    let second = slot_of(f.claim("next", &f.b));
    assert_eq!(second.index(), 2);
    drop(second);
    // with both foreign: one file in slot 2 as well, the reasons name the files
    std::fs::write(f.root.join("land-2/other.txt"), "x").unwrap();
    let why = busy_of(f.claim("again", &f.b));
    assert!(why[0].contains("notes.txt") && why[1].contains("other.txt"), "{why:?}");
    assert_eq!(
        std::fs::read_to_string(path.join("notes.txt")).unwrap(),
        "someone's own file",
        "left untouched"
    );
}

#[test]
fn the_untracked_files_a_landing_leaves_are_its_own_and_a_killed_landing_with_untracked_files_is_skipped() {
    let f = fixture();
    let path = f.make(1, &f.a);
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    let slot = slot_of(f.claim("one", &f.b));
    std::fs::write(path.join("generated.txt"), "a generator output a landing leaves").unwrap();
    drop(slot);
    let text = std::fs::read_to_string(land_record_path(&f.repo(), 1)).unwrap();
    assert!(text.contains("untracked=generated.txt"), "{text}");
    assert_eq!(slot_of(f.claim("two", &f.b)).index(), 1, "what the landing left is its own");
    // killed: no list, and an untracked file is there
    let killed = slot_of(f.claim("three", &f.b));
    std::fs::write(path.join("late.txt"), "x").unwrap();
    std::mem::forget(killed);
    let tree = read_tree(&path).unwrap();
    let rec = Record::parse(&std::fs::read_to_string(land_record_path(&f.repo(), 1)).unwrap()).unwrap();
    assert!(
        judge(Some(&rec), &tree).unwrap_err().contains("no list"),
        "a killed landing leaves no list"
    );
}

#[test]
fn a_failed_checkout_leaves_a_slot_that_the_next_claim_can_use() {
    let f = fixture();
    git_in(&f.main, &["config", SETTING, "1"]);
    // `other` tracks b.txt; the slot has an ignored-by-nothing untracked b.txt that would block the checkout without the clean first
    let path = f.make(1, &f.a);
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    std::fs::write(path.join("b.txt"), "a generator wrote what the new branch tracks").unwrap();
    // the untracked file was not recorded, so the slot is foreign: the claim skips it and names the file, nothing is switched
    let why = busy_of(f.claim_one("next", &f.b));
    assert!(why[0].contains("b.txt"), "{why:?}");
    // a recorded list that names it makes it land's own, and the clean runs before the checkout
    f.write_record_with(1, &f.a, vec!["b.txt".to_string()]);
    let slot = slot_of(f.claim_one("next", &f.b));
    assert_eq!(git_in(slot.path(), &["rev-parse", "HEAD"]), f.b);
    drop(slot);
    // a checkout that fails for another reason (a missing commit): the record knows the old HEAD, so the next claim works
    let bad = "0123456789012345678901234567890123456789";
    let why = busy_of(f.claim_one("broken", bad));
    assert!(why[0].contains("could not be switched"), "{why:?}");
    let slot = slot_of(f.claim_one("fine", &f.a));
    assert_eq!(
        git_in(slot.path(), &["rev-parse", "HEAD"]),
        f.a,
        "the slot was not blocked for good"
    );
}

#[test]
fn a_new_slot_has_its_record_before_it_is_made() {
    let f = fixture();
    let first = slot_of(f.claim("one", &f.b));
    let text = std::fs::read_to_string(land_record_path(&f.repo(), 1)).unwrap();
    assert!(text.contains("state=in-use") && text.contains("branch=one"), "{text}");
    drop(first);
}

#[test]
fn a_slot_with_a_process_inside_is_skipped() {
    let f = fixture();
    git_in(&f.main, &["config", SETTING, "1"]);
    let path = f.make(1, &f.a);
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    let inside = || Ok(vec![path.join("crates")]);
    let env = Env {
        known_to_cache: &|_| true,
        process_folders: &inside,
        line_endings: &machine_line_endings,
        dev_targets: None,
    };
    let why = match claim(&f.repo(), &f.root, "next", &f.b, "r", &env).unwrap() {
        Claimed::Busy(w) => w,
        Claimed::Slot(..) => panic!("a slot with a process inside was taken"),
    };
    assert!(
        why[0].contains("a process works inside it") && why[0].contains("close it"),
        "{why:?}"
    );
    assert!(!why[0].contains("drop"), "a process inside is never answered with drop: {why:?}");
}

#[test]
fn a_folder_named_like_a_slot_that_is_no_worktree_is_noted_and_the_next_slot_is_used() {
    let f = fixture();
    std::fs::create_dir_all(f.root.join("land-1")).unwrap();
    let slot = slot_of(f.claim("next", &f.b));
    assert_eq!(slot.index(), 2);
}

#[test]
fn a_second_use_of_a_held_slot_switches_it_and_takes_no_other() {
    let f = fixture();
    git_in(&f.main, &["config", SETTING, "1"]);
    let mut slot = slot_of(f.claim("one", &f.b));
    slot.reuse("one", &f.a, "run-2").unwrap();
    assert_eq!(git_in(slot.path(), &["rev-parse", "HEAD"]), f.a);
    assert_eq!(slot.index(), 1);
}

#[test]
fn a_slot_that_cannot_be_made_leaves_its_record_and_is_noted_and_the_next_is_tried() {
    let f = fixture();
    // the worktree root is below a regular file, so `worktree add` fails for every slot
    let file = f.root.join("not-a-folder");
    std::fs::write(&file, "x").unwrap();
    let bad_root = file.join("wt");
    let none = || Ok(Vec::new());
    let env = Env {
        known_to_cache: &|_| true,
        process_folders: &none,
        line_endings: &machine_line_endings,
        dev_targets: None,
    };
    let why = match claim(&f.repo(), &bad_root, "one", &f.b, "r", &env).unwrap() {
        Claimed::Busy(w) => w,
        Claimed::Slot(..) => panic!("a slot was made below a file"),
    };
    assert_eq!(why.len(), 2, "every slot is tried: {why:?}");
    assert!(why.iter().all(|w| w.contains("could not be made")), "{why:?}");
    let rec = Record::parse(&std::fs::read_to_string(land_record_path(&f.repo(), 1)).unwrap()).unwrap();
    assert_eq!(
        (rec.state, rec.branch.as_str()),
        (State::InUse, "one"),
        "the record was written before the make was tried"
    );
}

#[test]
fn where_no_process_list_exists_the_claim_goes_on_with_a_notice_and_a_failed_list_skips_the_slot() {
    let f = fixture();
    git_in(&f.main, &["config", SETTING, "1"]);
    f.make(1, &f.a);
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    let unsupported = || Err("reading other processes' folders is not implemented on this OS".to_string());
    let env = Env {
        known_to_cache: &|_| true,
        process_folders: &unsupported,
        line_endings: &machine_line_endings,
        dev_targets: None,
    };
    match claim(&f.repo(), &f.root, "next", &f.b, "r", &env).unwrap() {
        Claimed::Slot(_, notes) => assert!(notes.iter().any(|n| n.contains("cannot be read on this OS")), "{notes:?}"),
        Claimed::Busy(w) => panic!("{w:?}"),
    }
    let failed = || Err("lsof was ended before it finished".to_string());
    let env = Env {
        process_folders: &failed,
        ..env
    };
    let why = busy_of(claim(&f.repo(), &f.root, "again", &f.b, "r", &env).unwrap());
    assert!(why[0].contains("the process list cannot be read"), "{why:?}");
}

#[test]
fn a_second_round_refuses_a_slot_that_is_not_land_own_any_more_and_a_file_added_after_the_record_is_foreign() {
    let f = fixture();
    git_in(&f.main, &["config", SETTING, "1"]);
    let mut slot = slot_of(f.claim("one", &f.b));
    let path = slot.path().to_path_buf();
    // generator output the push check made, recorded before the wait
    std::fs::write(path.join("made.txt"), "x").unwrap();
    slot.record_untracked();
    slot.reuse("one", &f.b, "run-2").expect("what was recorded is land's own");
    // a file added during the wait
    std::fs::write(path.join("added.txt"), "x").unwrap();
    let why = slot.reuse("one", &f.b, "run-3").unwrap_err();
    assert!(why.contains("not land's own") && why.contains("added.txt"), "{why}");
    std::fs::remove_file(path.join("added.txt")).unwrap();
    // somebody's edit of a tracked file
    std::fs::write(path.join("a.txt"), "an edit\n").unwrap();
    assert!(slot.reuse("one", &f.b, "run-4").unwrap_err().contains("tracked files"));
    git_in(&path, &["checkout", "--", "a.txt"]);
    // a HEAD land never made
    git_in(
        &path,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "--allow-empty",
            "-q",
            "-m",
            "x",
        ],
    );
    assert!(slot.reuse("one", &f.b, "run-5").unwrap_err().contains("not a commit land left"));
}

#[test]
fn finish_reports_the_end_and_a_slot_dropped_after_finish_writes_nothing_more() {
    let f = fixture();
    let slot = slot_of(f.claim("one", &f.b));
    let lines = slot.finish();
    assert!(lines.iter().all(|l| !l.contains("could not")), "{lines:?}");
    let rec = Record::parse(&std::fs::read_to_string(land_record_path(&f.repo(), 1)).unwrap()).unwrap();
    assert_eq!(rec.state, State::Ended);
}

#[test]
fn a_file_saved_while_ci_ran_is_foreign_to_the_next_claim_and_what_was_recorded_before_the_wait_is_not() {
    let f = fixture();
    git_in(&f.main, &["config", SETTING, "1"]);
    let mut slot = slot_of(f.claim("one", &f.b));
    let path = slot.path().to_path_buf();
    std::fs::write(path.join("made-by-the-push-check.txt"), "x").unwrap();
    slot.record_untracked();
    // the wait: somebody saves a file in the slot
    std::fs::write(path.join("saved-during-the-wait.txt"), "x").unwrap();
    let lines = slot.finish();
    assert!(lines.iter().all(|l| !l.contains("could not")), "{lines:?}");
    let why = busy_of(f.claim("two", &f.b));
    assert!(
        why[0].contains("saved-during-the-wait.txt") && !why[0].contains("made-by-the-push-check.txt"),
        "the file of the wait is named, the landing's own is not: {why:?}"
    );
    assert!(
        path.join("saved-during-the-wait.txt").try_exists().unwrap(),
        "and it is not deleted"
    );
}

/// The list before the wait failed: it is not made again at the end, where a file saved meanwhile would count as the landing's and the next
/// claim would delete it. What the refusal says to do then works.
#[test]
fn a_file_saved_while_ci_ran_stays_also_when_the_list_before_the_wait_failed() {
    let f = fixture();
    git_in(&f.main, &["config", SETTING, "1"]);
    let mut slot = slot_of(f.claim("one", &f.b));
    let path = slot.path().to_path_buf();
    let index = Path::new(git_in(&path, &["rev-parse", "--absolute-git-dir"]).trim()).join("index");
    let good = std::fs::read(&index).unwrap();
    std::fs::write(&index, "junk").unwrap();
    slot.record_untracked();
    let said = slot.files_not_known("why");
    assert!(said.contains("They stay") && said.contains(" status` lists them"), "{said}");
    std::fs::write(&index, good).unwrap();
    let saved = path.join("saved-during-the-wait.txt");
    std::fs::write(&saved, "x").unwrap();
    slot.finish();
    let why = busy_of(f.claim("two", &f.b));
    assert!(
        why[0].contains("saved-during-the-wait.txt") && why[0].contains("save what you need and delete them"),
        "{why:?}"
    );
    assert!(saved.try_exists().unwrap(), "it is not deleted");
    std::fs::remove_file(&saved).unwrap();
    assert_eq!(slot_of(f.claim("three", &f.b)).index(), 1, "the way out of the refusal");
}

/// A folder stands where the record belongs: whether the slot is land's own is not known, so it is not used, and nothing in it changes.
#[test]
fn a_slot_whose_record_cannot_be_read_is_not_used_and_says_why() {
    let f = fixture();
    git_in(&f.main, &["config", SETTING, "1"]);
    drop(slot_of(f.claim("one", &f.b)));
    let record = land_record_path(&f.repo(), 1);
    std::fs::remove_file(&record).unwrap();
    std::fs::create_dir(&record).unwrap();
    let why = busy_of(f.claim("two", &f.b));
    assert!(why[0].contains("its record") && why[0].contains("cannot be read"), "{why:?}");
}

/// Without the list of what the landing left, the record holds none, so no file of somebody is taken for the landing's.
#[test]
fn files_that_cannot_be_listed_at_the_end_are_said_and_leave_no_list() {
    let f = fixture();
    let slot = slot_of(f.claim("one", &f.b));
    let index = git_in(slot.path(), &["rev-parse", "--absolute-git-dir"]);
    std::fs::write(Path::new(index.trim()).join("index"), "junk").unwrap();
    let lines = slot.finish();
    assert!(
        lines[0].contains("which files the landing left") && lines[0].contains("git ls-files"),
        "{lines:?}"
    );
    let rec = Record::parse(&std::fs::read_to_string(land_record_path(&f.repo(), 1)).unwrap()).unwrap();
    assert!(rec.state == State::Ended && rec.untracked.is_none(), "{rec:?}");
}

fn claim_with_line_endings(f: &Fixture, line_endings: &dyn Fn(&Path) -> Vec<String>) -> Claimed {
    let none = || Ok(Vec::new());
    let env = Env {
        known_to_cache: &|_| true,
        process_folders: &none,
        line_endings,
        dev_targets: None,
    };
    claim(&f.repo(), &f.root, "next", &f.b, "run-1", &env).unwrap()
}

/// A checkout the machine's git wrote with CRLF files (`core.autocrlf=true`, Windows run 11260), made on any system: the files hold CRLF
/// and the index holds LF. With the machine's line-ending settings the slot is clean and used; without them (the control) every such file
/// reads as changed and the slot is skipped, naming the files.
#[test]
fn a_checkout_written_with_crlf_by_the_machines_git_is_clean_with_its_line_ending_settings_and_changed_without() {
    let f = fixture();
    git_in(&f.main, &["config", SETTING, "1"]);
    // made as the machine's git makes it with `core.autocrlf=true`: the files are written with CRLF
    let path = f.root.join(land_slot_name(1));
    git_in(
        &f.main,
        &[
            "-c",
            "core.autocrlf=true",
            "worktree",
            "add",
            "--detach",
            "-q",
            path.to_str().unwrap(),
            &f.a,
        ],
    );
    assert!(
        std::fs::read(path.join("a.txt")).unwrap().windows(2).any(|w| w == b"\r\n"),
        "the checkout holds CRLF files"
    );
    // The index is written a second after the file: git would then not read the file at all.
    let index = PathBuf::from(git_in(&path, &["rev-parse", "--absolute-git-dir"])).join("index");
    let written = std::fs::metadata(path.join("a.txt")).unwrap().modified().unwrap();
    paddock_env::file_time::set_modified(&index, written + std::time::Duration::from_secs(1)).unwrap();
    // Git trusts size and time and reads the content only when they differ from its index (Documentation/technical/racy-git): another time
    // makes it read the file in every run, whichever second the index was written in.
    paddock_env::file_time::set_modified(&path.join("a.txt"), std::time::UNIX_EPOCH + std::time::Duration::from_secs(1)).unwrap();
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    let crlf = |_: &Path| vec!["core.autocrlf=true".to_string()];
    let none = |_: &Path| Vec::<String>::new();
    let why = busy_of(claim_with_line_endings(&f, &none));
    assert!(
        why[0].contains("tracked files in it are changed") && why[0].contains("a.txt"),
        "the control: {why:?}"
    );
    assert_eq!(
        slot_of(claim_with_line_endings(&f, &crlf)).path(),
        path,
        "with the machine's settings the slot is clean"
    );
}

/// Only the line-ending settings of the machine's git reach a slot's git. A global `core.excludesFile` that hides `notes.local` must not make
/// a somebody's file land's own (the switch would delete it), and nothing else of the configuration is read.
#[test]
fn only_the_line_ending_settings_of_the_machines_configuration_are_taken_over_and_a_hidden_file_still_makes_the_slot_foreign() {
    let f = fixture();
    git_in(&f.main, &["config", SETTING, "1"]);
    let path = f.make(1, &f.a);
    f.write_record(1, State::Ended, "earlier", &f.a, &[]);
    let dir = tempfile::tempdir().unwrap();
    let global_ignore = dir.path().join("ignore");
    std::fs::write(&global_ignore, "notes.local\n").unwrap();
    let config = dir.path().join("gitconfig");
    std::fs::write(
        &config,
        format!(
            "[core]\n\tautocrlf = true\n\teol = lf\n\texcludesFile = {}\n[user]\n\tname = somebody\n[url \"https://x.invalid/\"]\n\tinsteadOf = y:\n",
            global_ignore.display().to_string().replace('\\', "/")
        ),
    )
    .unwrap();
    let taken = line_endings_from_file(&config);
    assert_eq!(taken, ["core.autocrlf=true", "core.eol=lf"], "nothing but the line-ending keys");
    std::fs::write(path.join("notes.local"), "somebody's file").unwrap();
    let from_config = |_: &Path| line_endings_from_file(&config);
    let why = busy_of(claim_with_line_endings(&f, &from_config));
    assert!(why[0].contains("notes.local"), "the file the global ignore hides is named: {why:?}");
    assert!(path.join("notes.local").try_exists().unwrap(), "and it is not deleted");
}

fn put(file: &Path, bytes: usize) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, vec![7u8; bytes]).unwrap();
}

/// A slot stays between landings, so every build folder it leaves is cut to the limit: the one in its checkout, the one that `worktree build-dir`
/// recorded for it and the one of its generators, both of which lie outside. The incremental caches go first, and the folder of another
/// worktree is left alone.
#[test]
fn every_build_folder_of_a_slot_over_its_limit_loses_its_incremental_caches_when_the_landing_ends() {
    let f = fixture();
    let dev_targets = f.root.parent().unwrap().to_path_buf();
    let slot = f.make(1, &f.a);
    put(&slot.join("crates/Cargo.toml"), 1);
    let (key, other) = (crate::kept_folders::worktree_key(&slot), f.root.join("another"));
    let gen_check = dev_targets.join(crate::kept_folders::GEN_CHECK_CONTAINER).join(&key);
    let recorded = dev_targets.join("a-name-only-the-record-explains");
    let not_ours = dev_targets.join("another-crates");
    crate::kept_folders::record_owner(&gen_check, "dev:gen-check", &slot).unwrap();
    crate::kept_folders::record_owner(&recorded, "dev:build-dir", &slot).unwrap();
    crate::kept_folders::record_owner(&not_ours, "dev:build-dir", &other).unwrap();
    let ours = [slot.join("crates/target"), gen_check.join("crates"), recorded];
    for dir in ours.iter().chain([&not_ours]) {
        put(&dir.join("debug/incremental/c-1/s.bin"), 64 * 1024);
        put(&dir.join("debug/kept/c.rlib"), 64 * 1024);
    }
    let there = |dir: &Path, name: &str| dir.join("debug").join(name).try_exists().unwrap();
    // Under the limit nothing goes.
    cap_builds_of(&slot, u64::MAX, Some(&dev_targets));
    for dir in &ours {
        assert!(there(dir, "incremental/c-1/s.bin"), "{}", dir.display());
    }
    // 100 KiB: over it with the incremental caches (128 KiB), under it without them (64 KiB).
    let said = cap_builds_of(&slot, 100 * 1024, Some(&dev_targets)).join("\n");
    for dir in &ours {
        assert!(!there(dir, "incremental"), "{} kept its incremental caches: {said}", dir.display());
        assert!(there(dir, "kept/c.rlib"), "{} lost more than those: {said}", dir.display());
    }
    assert!(
        there(&not_ours, "incremental/c-1/s.bin"),
        "another worktree's folder was cut: {said}"
    );
}

/// Build folders that can't be looked for (a name with a zero byte, for an administrator too) are not none: the log says that they were not cut.
#[test]
fn build_folders_that_cannot_be_looked_for_are_named() {
    let said = cap_builds_of(Path::new("a\0b"), 0, None);
    assert_eq!(said.len(), 3, "crates, tools and apps: {said:?}");
    assert!(
        said.iter()
            .all(|l| l.starts_with("::warning::") && l.contains("is not cut to its cap")),
        "{said:?}"
    );
    // Outside the checkout too.
    let more = cap_builds_of(Path::new("a\0b"), 0, Some(Path::new("c\0d")));
    assert!(more.len() > said.len(), "{more:?}");
}

/// A file beside the workspaces has no build folder, and nobody is told to give rights for it.
#[test]
fn a_file_beside_the_workspaces_is_no_folder_that_could_not_be_read() {
    let slot = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(slot.path().join("tools/dev/target")).unwrap();
    put(&slot.path().join("tools/dev/Cargo.toml"), 0);
    put(&slot.path().join("tools/mac-runner-move.sh"), 0);
    let found = build_folders(slot.path());
    assert_eq!(found.folders, [slot.path().join("tools/dev/target")]);
    assert!(found.unread.is_empty(), "{:?}", found.unread);
}
