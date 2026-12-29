//! `./dev merge check` against real and invented merges. The first group reproduces the merge that started it: f94934ec5 kept
//! one side's four plugin-test files and dropped b41d33baf's verdict, hook and test (087570da4 restored them); the fixture
//! `tests/fixtures/merge-check/087570da4` holds the real contents of those files at the merge base (e16df7328), the first
//! parent (80f1021a8) and the second (d3ec06cac), and the real merge message. The others are invented histories.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_testkit::TestCommand;
#[cfg(unix)]
use paddock_testkit::{Actions, Case, StandIn};
use std::fs;
use std::path::{Path, PathBuf};

struct Repo {
    dir: tempfile::TempDir,
    /// Folders this repository owns besides its own (a bare `origin`): removed with it.
    owned: std::cell::RefCell<Vec<tempfile::TempDir>>,
}

/// What a git call that failed or could not start says about the repository's own folders: which of the folder, `.git` and
/// `.git/objects` are there (a link's own entry, or the error kind), how old `.git/objects` is (a folder removed and made again at the
/// same path is young), what `.git` still holds, and how many entries the parent holds (a count, never the names of other programs'
/// files). It names what is missing, never who removed it (CI job 85724, 2026-12-22: `unable to create temporary file`). Reads only.
fn vanished_note(root: &Path) -> String {
    let state = |p: &Path| match fs::symlink_metadata(p) {
        Ok(_) => "present".to_string(),
        Err(e) => format!("missing ({:?})", e.kind()),
    };
    let dot_git = root.join(".git");
    let objects = dot_git.join("objects");
    let age = match fs::symlink_metadata(&objects).and_then(|m| m.modified()) {
        Ok(t) => format!("{} s", t.elapsed().map_or(0, |d| d.as_secs())),
        Err(e) => format!("unknown ({:?})", e.kind()),
    };
    let git_holds = match fs::read_dir(&dot_git) {
        Ok(rd) => {
            let mut names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            format!("{names:?}")
        }
        Err(e) => format!("unreadable ({:?})", e.kind()),
    };
    let parent = root.parent().map_or_else(
        || "no parent".to_string(),
        |p| match fs::read_dir(p) {
            Ok(rd) => format!("{} entries", rd.count()),
            Err(e) => format!("unreadable ({:?})", e.kind()),
        },
    );
    format!(
        "\nrepository folder: {}; .git: {}; .git/objects: {}; .git/objects age: {age}; .git holds {git_holds}; the folder's parent holds {parent}",
        state(root),
        state(&dot_git),
        state(&objects)
    )
}

#[test]
fn the_note_names_the_folder_that_is_gone_when_git_fails_or_cannot_start() {
    let panic_text = |r: &Repo| {
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| r.git(&["add", "--all"])))
            .expect_err("git must fail in a repository without its folders");
        caught
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| caught.downcast_ref::<&str>().map(|s| (*s).to_string()))
            .unwrap_or_default()
    };
    let r = Repo::new();
    let whole = vanished_note(r.path());
    assert!(
        whole.contains("repository folder: present; .git: present; .git/objects: present; .git/objects age: "),
        "{whole}"
    );
    fs::remove_dir_all(r.path().join(".git/objects")).unwrap();
    let text = panic_text(&r);
    assert!(
        text.contains("repository folder: present; .git: present; .git/objects: missing (NotFound)") && text.contains("HEAD"),
        "{text}"
    );
    fs::remove_dir_all(r.path()).unwrap();
    let text = panic_text(&r);
    assert!(
        text.contains("did not start") && text.contains("repository folder: missing (NotFound); .git: missing (NotFound)"),
        "{text}"
    );
}

impl Repo {
    fn new() -> Repo {
        let dir = tempfile::tempdir().unwrap();
        let r = Repo {
            dir,
            owned: Default::default(),
        };
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// A path for a file this repository owns outside its work tree: its own temp folder, removed with the repository (ER-51).
    fn owned_file(&self, name: &str) -> PathBuf {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(name);
        self.owned.borrow_mut().push(dir);
        file
    }

    fn cmd(&self, program: &str) -> TestCommand {
        let mut c = TestCommand::new(program);
        // Whatever this starts may be the binary under test: never a compile-cache server on this machine (ER-45).
        crate::dev_bin::harden(&mut c);
        c.current_dir(self.path())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid");
        c
    }

    /// The tool under test, started like git above.
    fn dev_cmd(&self) -> TestCommand {
        self.cmd(crate::dev_bin::PATH)
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self
            .cmd("git")
            .arg("-c")
            .arg("commit.gpgsign=false")
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("git {args:?} did not start: {e}{}", vanished_note(self.path())));
        assert!(
            out.status.success(),
            "git {args:?}: {}{}",
            String::from_utf8_lossy(&out.stderr),
            vanished_note(self.path())
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write(&self, file: &str, text: &str) {
        let p = self.path().join(file);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "--all"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// `(exit code, standard output)` of `dev merge check <args>` in this repository.
    fn check(&self, args: &[&str]) -> (i32, String) {
        self.check_at(self.path(), args)
    }

    /// The same for the repository at `root`.
    fn check_at(&self, root: &Path, args: &[&str]) -> (i32, String) {
        let out = self
            .dev_cmd()
            .args(["merge", "check", "--root"])
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap(), text)
    }
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/merge-check/087570da4")
}

const REAL_FILES: [(&str, &str); 4] = [
    ("crates/debrief-plugin-test/src/conformance.rs", "src_conformance.rs.txt"),
    ("crates/debrief-plugin-test/src/host.rs", "src_host.rs.txt"),
    ("crates/debrief-plugin-test/src/lib.rs", "src_lib.rs.txt"),
    ("crates/debrief-plugin-test/tests/it/harness.rs", "tests_it_harness.rs.txt"),
];

fn write_real(r: &Repo, side: &str) {
    for (file, name) in REAL_FILES {
        r.write(file, &fs::read_to_string(fixture_dir().join(side).join(name)).unwrap());
    }
}

/// Rebuilds f94934ec5: the merge base, the first parent (it has b41d33baf), the second parent (d3ec06cac), and a merge that
/// takes the second parent's files. `message` is the merge message.
fn real_merge(message: &str) -> Repo {
    let r = Repo::new();
    write_real(&r, "base");
    r.commit("base e16df7328");
    r.git(&["checkout", "-q", "-b", "second"]);
    write_real(&r, "second");
    r.commit("fix: d3ec06cac");
    r.git(&["checkout", "-q", "main"]);
    write_real(&r, "first");
    r.commit("fix: b41d33baf");
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "second"]);
    write_real(&r, "second");
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", message]);
    r
}

fn real_message() -> String {
    fs::read_to_string(fixture_dir().join("merge-message.txt")).unwrap()
}

const HOST: &str = "crates/debrief-plugin-test/src/host.rs";
const LIB: &str = "crates/debrief-plugin-test/src/lib.rs";
const CONFORMANCE: &str = "crates/debrief-plugin-test/src/conformance.rs";
const LOST: &str = "a_plugin_whose_import_breaks_while_it_reads_fails_the_cancellation_check_with_why";

#[test]
fn the_real_merge_f94934ec5_loses_hunks_and_the_message_prose_is_no_reason() {
    let r = real_merge(&real_message());
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains(&format!("[dropped-hunk] {HOST}")), "{out}");
    assert!(out.contains(&format!("[dropped-hunk] {LIB}")), "{out}");
    assert!(out.contains(&format!("[dropped-hunk] {CONFORMANCE}")), "{out}");
    assert!(out.contains("::error::"), "{out}");
}

#[test]
fn the_real_merge_f94934ec5_loses_the_verdict_test() {
    let r = real_merge(&real_message());
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains(&format!("[lost-test] {LOST}")), "{out}");
}

#[test]
fn the_real_merge_f94934ec5_goes_backwards_against_the_first_parent() {
    let r = real_merge(&real_message());
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    // lib.rs: the second parent never changed it, yet the merge did (rule a). host.rs is no revert in the sense of rule b: the
    // result's blob is the second parent's own, not a blob the first parent's history had before.
    assert!(out.contains(&format!("[backwards] {LIB}: the branch never touched it")), "{out}");
}

#[test]
fn reasons_in_the_message_answer_each_finding_they_name() {
    let mut message = real_message();
    for (file, _) in REAL_FILES {
        message.push_str(&format!("Hunks-dropped: {file}: the second side supersedes it\n"));
    }
    // The hunk reason answers the hunk, whole-file and backwards findings of those files; the test needs its own.
    let (code, out) = real_merge(&message).check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(
        !out.contains("[dropped-hunk]") && !out.contains("[backwards]") && !out.contains("[whole-file]"),
        "{out}"
    );
    assert!(out.contains(&format!("[lost-test] {LOST}")), "{out}");
    message.push_str(&format!("Tests-removed: {LOST}: superseded by the wait_read_whole check\n"));
    let (code, out) = real_merge(&message).check(&["HEAD"]);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn an_empty_reason_is_no_reason() {
    let r = real_merge(&format!("{}Tests-removed: {LOST}: \nHunks-dropped: {HOST}:\n", real_message()));
    let (_, out) = r.check(&["HEAD"]);
    assert!(out.contains(&format!("[lost-test] {LOST}")), "{out}");
    assert!(out.contains(&format!("[dropped-hunk] {HOST}")), "{out}");
}

fn lines(n: usize, p: &str) -> String {
    (1..=n).map(|i| format!("{p} line {i} of the original file\n")).collect()
}

/// An invented history: a base, a branch that changes `b.txt` and a main that changes `a.txt`; the merge keeps both.
fn clean_merge() -> Repo {
    let r = Repo::new();
    r.write("a.txt", &lines(30, "a"));
    r.write("b.txt", &lines(30, "b"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("b.txt", &format!("{}branch one\nbranch two\nbranch three\n", lines(30, "b")));
    r.commit("feat: b");
    r.git(&["checkout", "-q", "main"]);
    r.write("a.txt", &format!("main head one\nmain head two\n{}", lines(30, "a")));
    r.commit("fix: a");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"]);
    r
}

#[test]
fn a_clean_merge_is_clean() {
    let r = clean_merge();
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        !out.contains("::error::") && !out.contains("[lost-test]") && !out.contains("[dropped-hunk]"),
        "{out}"
    );
    let (code, out) = r.check(&["--branch", "feature", "--target", "HEAD^1"]);
    assert_eq!(code, 0, "{out}");
}

/// Enough other code that removing one test is not "most of what a commit added" (the backwards detector's rule b).
fn padding() -> String {
    (1..=40).map(|i| format!("pub const LIMIT_{i}: u32 = {i};\n")).collect()
}
const KEPT: &str = "#[test]\nfn keeps_working() {\n    assert_eq!(1, 1);\n}\n";
const REMOVED: &str = "\n#[test]\nfn old_case() {\n    assert_eq!(2, 2);\n}\n";

/// The branch deletes `old_case`; main still has it (the first parent has the test, the base has it, the other side deleted it).
fn merge_where_the_branch_deletes_a_test(message: &str) -> Repo {
    let r = Repo::new();
    r.write("crates/x/src/lib.rs", &format!("{}{KEPT}{REMOVED}", padding()));
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("crates/x/src/lib.rs", &format!("{}{KEPT}", padding()));
    r.commit("test: drop old_case");
    r.git(&["checkout", "-q", "main"]);
    r.write("other.txt", &format!("{}more\nmore\nmore\n", lines(10, "o")));
    r.commit("fix: other");
    r.git(&["merge", "-q", "--no-ff", "-m", message, "feature"]);
    r
}

const ADDED: &str = "\n#[test]\nfn new_case() {\n    assert_eq!(3, 3);\n}\n";

/// Main adds `new_case`; the branch changes the same file elsewhere; the merge result keeps the branch's change and drops
/// `new_case` (nothing in the base or the branch had it).
fn merge_that_drops_a_test(message: &str) -> Repo {
    let r = Repo::new();
    r.write("crates/x/src/lib.rs", &format!("{}{KEPT}", padding()));
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("crates/x/src/lib.rs", &format!("pub const BRANCH: u32 = 1;\n{}{KEPT}", padding()));
    r.commit("feat: branch change");
    r.git(&["checkout", "-q", "main"]);
    r.write("crates/x/src/lib.rs", &format!("{}{KEPT}{ADDED}", padding()));
    r.commit("test: new_case");
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "feature"]);
    r.write("crates/x/src/lib.rs", &format!("pub const BRANCH: u32 = 1;\n{}{KEPT}", padding()));
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", message]);
    r
}

#[test]
fn a_test_the_other_side_deleted_is_not_lost() {
    // Present in the base and in this parent, deleted on the other side on purpose: a three-way merge keeps it deleted.
    let (code, out) = merge_where_the_branch_deletes_a_test("Merge feature").check(&["HEAD"]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("[lost-test]"), "{out}");
}

#[test]
fn a_test_nothing_but_this_parent_had_needs_tests_removed() {
    let (code, out) = merge_that_drops_a_test("Merge feature").check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[lost-test] new_case"), "{out}");
    assert!(!out.contains("keeps_working"), "{out}");
}

#[test]
fn tests_removed_with_a_reason_clears_the_lost_test() {
    for subject in ["new_case", "crates/x/src/lib.rs::new_case"] {
        let message =
            format!("Merge feature\n\nTests-removed: {subject}: covered by keeps_working\nHunks-dropped: crates/x/src/lib.rs: same\n");
        let (code, out) = merge_that_drops_a_test(&message).check(&["HEAD"]);
        assert_eq!(code, 0, "{subject}: {out}");
    }
}

#[test]
fn script_tests_are_collected_too() {
    let r = Repo::new();
    r.write("ui/a.spec.ts", "test('opens the dialog', async () => {});\n");
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("ui/a.spec.ts", "// a note\ntest('opens the dialog', async () => {});\n");
    r.commit("test: note");
    r.git(&["checkout", "-q", "main"]);
    r.write(
        "ui/a.spec.ts",
        "test('opens the dialog', async () => {});\nit('closes it', () => {});\n",
    );
    r.commit("test: close");
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "feature"]);
    r.write("ui/a.spec.ts", "// a note\ntest('opens the dialog', async () => {});\n");
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", "Merge feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[lost-test] closes it"), "{out}");
}

#[test]
fn a_test_that_moved_with_its_renamed_file_is_not_lost() {
    // The branch renames the file and edits a line in it; the first parent's file is read at its old path and the result's at
    // the new one.
    let r = Repo::new();
    r.write("crates/x/src/a.rs", &format!("{}{KEPT}{REMOVED}", padding()));
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.git(&["mv", "crates/x/src/a.rs", "crates/x/src/b.rs"]);
    r.write(
        "crates/x/src/b.rs",
        &format!(
            "{}{}{REMOVED}",
            padding(),
            KEPT.replace("fn keeps_working() {", "fn keeps_working()  {")
        ),
    );
    r.commit("refactor: rename and touch");
    r.git(&["checkout", "-q", "main"]);
    r.write("other.txt", &format!("{}more\nmore\nmore\n", lines(10, "o")));
    r.commit("fix: other");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 0, "{out}");
}

fn stale_tree_merge(message: &str) -> Repo {
    // The script's own case (b48df1818): the branch commit has the fixed commit as its parent but a tree made from the stale one.
    let r = Repo::new();
    r.write("src/a.txt", &lines(40, "a"));
    r.write("src/b.txt", &lines(10, "b"));
    let stale = r.commit("initial");
    r.write(
        "src/a.txt",
        &format!(
            "{}fix: release the buffer\nfix: redact the token\nfix: bound the cache\n",
            lines(40, "a")
        ),
    );
    let fixed = r.commit("fix: memory and redaction");
    r.git(&["checkout", "-q", "-b", "feature", &fixed]);
    r.git(&["checkout", &stale, "--", "src/a.txt"]);
    r.write("src/new.txt", "the feature\n");
    r.commit("feat: the feature");
    r.git(&["checkout", "-q", "main"]);
    r.write("src/b.txt", &format!("{}unrelated main work\n", lines(10, "b")));
    r.commit("chore: main moves on");
    r.git(&["merge", "-q", "--no-ff", "-m", message, "feature"]);
    r
}

#[test]
fn a_branch_commit_built_on_a_stale_tree_is_flagged_before_and_after_merging() {
    let r = stale_tree_merge("Merge feature");
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[backwards] src/a.txt"), "{out}");
    assert!(
        !out.contains("[backwards] src/new.txt") && !out.contains("[backwards] src/b.txt"),
        "{out}"
    );
    let (code, out) = r.check(&["--branch", "feature", "--target", "HEAD^1"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[backwards] src/a.txt"), "{out}");
}

/// A merge of main into a branch (the branch is the FIRST parent, main the second; main is `origin/main`): `records` are seven lines one
/// commit added to `a.txt`, which the branch holds and main then removed again (what `land` does with a used growth record, decision 811).
/// `branch_edit` changes the first line of `a.txt` on the branch too; `result` is `a.txt` of the merge when it is not git's own.
fn main_removes_what_the_branch_holds(branch_edit: bool, result: Option<&str>) -> Repo {
    let r = Repo::new();
    let base = lines(30, "a");
    let records: String = (1..=7).map(|i| format!("growth record line {i} of one commit\n")).collect();
    r.write("a.txt", &base);
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.write("a.txt", &format!("{base}{records}"));
    let with_records = r.commit("chore: allow the growth");
    r.git(&["checkout", "-q", "-b", "feature", &with_records]);
    if branch_edit {
        r.write(
            "a.txt",
            &format!(
                "a line 1 edited by the branch\n{}{records}",
                lines(30, "a").split_once('\n').unwrap().1
            ),
        );
    } else {
        r.write("b.txt", "the branch's own work\n");
    }
    r.commit("feat: branch work");
    r.git(&["checkout", "-q", "main"]);
    r.write("a.txt", &base);
    r.commit("chore: the landing removes the used records");
    let main_tip = r.git(&["rev-parse", "HEAD"]);
    r.git(&["update-ref", "refs/remotes/origin/main", main_tip.trim()]);
    r.git(&["checkout", "-q", "feature"]);
    match result {
        None => r.git(&["merge", "-q", "--no-ff", "-m", "Merge origin/main into feature", "origin/main"]),
        Some(text) => {
            r.git(&["merge", "-q", "-s", "ours", "--no-commit", "origin/main"]);
            r.write("a.txt", text);
            r.git(&["add", "--all"]);
            r.git(&["commit", "-q", "-m", "Merge origin/main into feature"])
        }
    };
    r
}

/// The false alarm of 2026-12-20: main removed lines the branch held, the branch never touched the file, and git took main's version
/// (a plain `git merge origin/main`, no trailer). Red on the code before the change: the file went back to an earlier blob, which the
/// stale-tree rule reads as a revert.
#[test]
fn a_removal_main_made_itself_in_a_file_the_branch_left_alone_is_no_stale_tree() {
    let (code, out) = main_removes_what_the_branch_holds(false, None).check(&["HEAD"]);
    assert!(!out.contains("[backwards]"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// The same merge stays judged as strictly as before wherever it is more than main's own removal (each is red before the change too).
#[test]
fn main_side_removals_stay_flagged_when_the_branch_changed_the_file_or_the_result_drops_more() {
    // the branch changed the same file: git merges both, and the removal is no longer simply main's
    let (_, out) = main_removes_what_the_branch_holds(true, None).check(&["HEAD"]);
    assert!(out.contains("[backwards] a.txt"), "the branch changed the file too: {out}");
    // a result that drops three more lines than main removed (a bad resolution)
    let dropped = lines(30, "a")
        .split_once('\n')
        .unwrap()
        .1
        .splitn(3, '\n')
        .last()
        .unwrap()
        .to_string();
    let (_, out) = main_removes_what_the_branch_holds(false, Some(&dropped)).check(&["HEAD"]);
    assert!(
        out.contains("[backwards] a.txt"),
        "the result drops lines main did not remove: {out}"
    );
}

/// Main never touched the file and the merge drops the branch's own lines: rule (a) and the main-side exemption leave it red.
#[test]
fn a_merge_of_main_that_drops_the_branchs_own_lines_is_flagged_though_main_never_touched_the_file() {
    let r = Repo::new();
    r.write("g.txt", &lines(20, "g"));
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write(
        "g.txt",
        &format!(
            "{}the branch adds one\nthe branch adds two\nthe branch adds three\n",
            lines(20, "g")
        ),
    );
    r.commit("feat: branch lines");
    r.git(&["checkout", "-q", "main"]);
    r.write("other.txt", &format!("{}main other\n", lines(10, "o")));
    r.commit("fix: main other");
    let main_tip = r.git(&["rev-parse", "HEAD"]);
    r.git(&["update-ref", "refs/remotes/origin/main", main_tip.trim()]);
    r.git(&["checkout", "-q", "feature"]);
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "origin/main"]);
    r.write("g.txt", &lines(20, "g"));
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", "Merge origin/main into feature"]);
    let (_, out) = r.check(&["HEAD"]);
    assert!(out.contains("[backwards] g.txt"), "{out}");
}

/// Lines main only MOVED are no removal main made: a fix adds two guard lines, main moves them to the top, and a merge of main that loses
/// them is a bad resolution. Red before the narrowing of this check (the diff base..main "removed" the old place of the lines).
#[test]
fn a_merge_of_main_that_loses_lines_main_only_moved_is_flagged() {
    let r = Repo::new();
    let base = lines(30, "a");
    let guards = "guard: refuse a null buffer\nguard: refuse a short read\n";
    r.write("a.txt", &base);
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.write("a.txt", &format!("{base}{guards}"));
    let fix = r.commit("fix: the guards");
    r.git(&["checkout", "-q", "-b", "feature", &fix]);
    r.write("b.txt", "the branch's own work\n");
    r.commit("feat: branch work");
    r.git(&["checkout", "-q", "main"]);
    r.write("a.txt", &format!("{guards}{base}"));
    r.commit("refactor: main moves the guards to the top");
    let main_tip = r.git(&["rev-parse", "HEAD"]);
    r.git(&["update-ref", "refs/remotes/origin/main", main_tip.trim()]);
    r.git(&["checkout", "-q", "feature"]);
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "origin/main"]);
    r.write("a.txt", &base);
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", "Merge origin/main into feature"]);
    let (_, out) = r.check(&["HEAD"]);
    assert!(out.contains("[backwards] a.txt"), "the guards were lost: {out}");
}

/// A landed member merge is main's own line: its first parent is in `origin/main`, so the main-side exemption never applies and the
/// stale-tree merge is flagged after it landed as before (re-checking it must not go blind).
#[test]
fn a_landed_stale_tree_merge_is_still_flagged_when_origin_main_holds_both_parents() {
    let r = stale_tree_merge("Merge feature");
    let tip = r.git(&["rev-parse", "HEAD"]);
    r.git(&["update-ref", "refs/remotes/origin/main", tip.trim()]);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[backwards] src/a.txt"), "{out}");
}

#[test]
fn a_backwards_finding_can_be_waived_with_a_reason() {
    for key in ["Reverted", "Hunks-dropped"] {
        let r = stale_tree_merge(&format!("Merge feature\n\n{key}: src/a.txt: the fix moved to another module\n"));
        let (code, out) = r.check(&["HEAD"]);
        assert_eq!(code, 0, "{key}: {out}");
    }
    let r = stale_tree_merge("Merge feature\n\nReverted: src/a.txt: \n");
    assert_eq!(r.check(&["HEAD"]).0, 5, "an empty reason is no reason");
}

#[test]
fn a_branch_that_renames_deletes_or_rewrites_files_is_not_backwards() {
    let r = Repo::new();
    r.write("keep.txt", &lines(30, "k"));
    r.write("moved.txt", &lines(30, "m"));
    r.write("gone.txt", &lines(30, "g"));
    r.write("rewritten.txt", &lines(30, "w"));
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.git(&["mv", "moved.txt", "renamed.txt"]);
    r.git(&["rm", "-q", "gone.txt"]);
    r.write("rewritten.txt", &lines(25, "new"));
    r.commit("refactor: move, delete, rewrite");
    r.git(&["checkout", "-q", "main"]);
    r.write("other.txt", &format!("{}more\nmore\nmore\n", lines(10, "o")));
    r.commit("fix: other");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn a_merge_that_changes_a_file_the_branch_never_touched_is_flagged() {
    let r = Repo::new();
    r.write("a.txt", &lines(20, "a"));
    r.write("b.txt", &lines(20, "b"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("b.txt", &format!("{}branch line\n", lines(20, "b")));
    r.commit("feat: b");
    r.git(&["checkout", "-q", "main"]);
    r.write("a.txt", &format!("{}main line one\nmain line two\n", lines(20, "a")));
    r.commit("fix: a");
    r.git(&["merge", "-q", "--no-ff", "--no-commit", "feature"]);
    r.write("a.txt", &lines(20, "a"));
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", "Merge feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[backwards] a.txt"), "{out}");
}

#[test]
fn a_commit_that_is_not_a_merge_is_a_usage_error() {
    let r = Repo::new();
    r.write("a.txt", "x\n");
    r.commit("initial");
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 2, "{out}");
}

#[test]
fn a_clone_without_the_parents_is_not_measured_never_a_pass() {
    let r = clean_merge();
    let url = format!("file://{}", paddock_testkit::path::text(r.path()));
    for depth in ["1", "2"] {
        let dest = tempfile::tempdir().unwrap();
        let clone = dest.path().join("c");
        r.git(&["clone", "-q", "--no-local", "--depth", depth, &url, clone.to_str().unwrap()]);
        let (code, out) = r.check_at(&clone, &["HEAD"]);
        assert_eq!(code, 6, "depth {depth}: {out}");
        assert!(out.contains("NOT MEASURED") && out.contains("::error::"), "depth {depth}: {out}");
        assert!(!out.contains("nothing a parent added"), "depth {depth}: {out}");
    }
}

#[test]
fn a_rust_file_that_does_not_parse_is_not_measured() {
    let r = Repo::new();
    r.write("crates/x/src/lib.rs", "#[test]\nfn ok() {}\n");
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    // The test is renamed and the file is left unparsable: its tests cannot be counted.
    r.write("crates/x/src/lib.rs", "#[test]\nfn renamed( {\n");
    r.commit("feat: broken");
    r.git(&["checkout", "-q", "main"]);
    // Main touches the file too, so that both sides' versions of it matter and it is read.
    r.write("crates/x/src/lib.rs", "// a main note\n#[test]\nfn ok() {}\n");
    r.commit("fix: main note");
    // The result is not git's own merge (it drops main's note), so the file is read.
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "feature"]);
    r.write("crates/x/src/lib.rs", "#[test]\nfn renamed( {\n");
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", "Merge feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 6, "{out}");
    assert!(
        out.contains("NOT MEASURED") && out.contains("crates/x/src/lib.rs does not parse"),
        "{out}"
    );
}

#[test]
fn an_unknown_revision_is_not_measured() {
    let r = clean_merge();
    let (code, out) = r.check(&["no-such-revision"]);
    assert_eq!(code, 6, "{out}");
    assert!(out.contains("NOT MEASURED"), "{out}");
}

// ---- `merge check --range` and several merges: every merge a push adds (ER-21, 2026-12-20: three merge checks red only at the landing) ----

/// The case of c2e97c99bd: both sides add the same new file with different content and the merge takes one whole, with no `Hunks-dropped`
/// line. Returns the repository (checked out at the merge, on `main`), the commit before both sides (the range's base) and the merge.
/// `origin/main` is set to the commit the merge was made on, as a fetch would have.
fn add_add_merge(message: &str) -> (Repo, String, String) {
    let r = Repo::new();
    r.write("README.md", "start\n");
    let base = r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("docs/gates.toml", "[gate]\nbranch = \"feature\"\n");
    r.commit("feat: the branch adds the register");
    r.git(&["checkout", "-q", "main"]);
    r.write("docs/gates.toml", "[gate]\nmain = \"main\"\n[other]\nx = 1\n");
    let main_tip = r.commit("feat: main adds the register too");
    r.git(&["update-ref", "refs/remotes/origin/main", &main_tip]);
    r.git(&["merge", "-q", "-s", "ours", "-m", message, "feature"]);
    let merge = r.git(&["rev-parse", "HEAD"]);
    (r, base, merge)
}

#[test]
fn a_range_with_a_whole_file_take_is_red_and_says_the_next_step_in_full() {
    let (r, base, merge) = add_add_merge("Merge feature");
    let (code, out) = r.check(&["--range", &format!("{base}..HEAD")]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[whole-file] docs/gates.toml"), "{out}");
    assert!(out.contains("Hunks-dropped: <path>: <reason>"), "{out}");
    assert!(
        out.contains("a later reason line or a later restoring commit does not count"),
        "{out}"
    );
    assert!(
        out.contains("git switch -c <new-name> <merge>^1") && out.contains("push under a new name and land that name"),
        "{out}"
    );
    // the steps are on the `::error::` line, the only one a caller shows
    let error_line = out.lines().find(|l| l.starts_with("::error::")).unwrap_or_default();
    assert!(
        error_line.contains("Next step:") && error_line.contains("Hunks-dropped: <path>: <reason>"),
        "{out}"
    );
    // the control (ER-33): the reason in the merge's own message answers it, and the single-merge form agrees
    let (r, base, merge2) = add_add_merge("Merge feature\n\nHunks-dropped: docs/gates.toml: main's register is the whole truth");
    let (code, out) = r.check(&["--range", &format!("{base}..HEAD")]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = r.check(&[&merge2, "--no-generators"]);
    assert_eq!(code, 0, "{out}");
    assert!(!merge.is_empty());
}

/// The commands of the red text, run as written: a red merge, the branch's own commits, a later merge of main and one more commit. The
/// commands are read back from the `::error::` line (the text and the commands come from one source, `many::REMAKE`), with the placeholders
/// filled in; the person's part, the reason line in the merge message, is done where the text says. Afterwards the range is green.
#[test]
fn the_commands_of_the_next_step_remake_a_red_merge_and_the_range_goes_green() {
    let r = Repo::new();
    r.write("README.md", "start\n");
    let base = r.commit("initial");
    r.git(&["checkout", "-q", "-b", "br"]);
    r.write("docs/gates.toml", "[gate]\nbranch = \"br\"\n");
    r.commit("feat: the branch adds the register");
    r.git(&["checkout", "-q", "main"]);
    r.write("docs/gates.toml", "[gate]\nmain = \"main\"\n");
    let m1 = r.commit("feat: main adds the register");
    r.git(&["checkout", "-q", "br"]);
    r.git(&["merge", "-q", "-s", "ours", "-m", "Merge main", &m1]);
    let red = r.git(&["rev-parse", "HEAD"]);
    r.write("own.txt", "own 1\n");
    r.commit("feat: own 1");
    r.git(&["checkout", "-q", "main"]);
    r.write("later.txt", "later\n");
    let m2 = r.commit("chore: main later");
    r.git(&["update-ref", "refs/remotes/origin/main", &m2]);
    r.git(&["checkout", "-q", "br"]);
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge main again", &m2]);
    r.write("own2.txt", "own 2\n");
    let old_tip = r.commit("feat: own 2");
    let (code, out) = r.check(&["--range", &format!("{base}..{old_tip}")]);
    assert_eq!(code, 5, "red before: {out}");
    let error_line = out.lines().find(|l| l.starts_with("::error::")).expect("an error line").to_string();
    let commands: Vec<String> = error_line
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|c| c.starts_with("git "))
        .map(|c| {
            c.replace("<new-name>", "fixed")
                .replace("<merge>", &red)
                .replace("<the merged commit>", &m1)
                .replace("<old tip>", &old_tip)
        })
        .collect();
    assert_eq!(commands.len(), 5, "the five commands of the text: {error_line}");
    // Starts git like `Repo::git` but lets a conflict through: the add/add merge of step (2) stops for its resolution.
    let run = |command: &str| {
        let args: Vec<&str> = command.split_whitespace().skip(1).collect();
        r.cmd("git")
            .arg("-c")
            .arg("commit.gpgsign=false")
            .env("GIT_MERGE_AUTOEDIT", "no")
            .args(&args)
            .output()
            .unwrap()
    };
    assert!(run(&commands[0]).status.success(), "{}", commands[0]);
    // (2) conflicts on the register both sides added; the person keeps the branch's and says why in the merge message
    let merged = run(&commands[1]);
    assert!(
        !merged.status.success(),
        "the add/add merge stops for a resolution: {}",
        commands[1]
    );
    r.git(&["checkout", "--ours", "docs/gates.toml"]);
    r.git(&["add", "docs/gates.toml"]);
    r.git(&[
        "commit",
        "-q",
        "-m",
        "Merge main",
        "-m",
        "Hunks-dropped: docs/gates.toml: the branch's register is the whole truth",
    ]);
    for command in &commands[2..4] {
        let ran = run(command);
        assert!(ran.status.success(), "{command}: {}", String::from_utf8_lossy(&ran.stderr));
    }
    let diff = run(&commands[4]);
    assert!(
        diff.status.success() && diff.stdout.is_empty(),
        "nothing differs from the old tip: {}",
        String::from_utf8_lossy(&diff.stdout)
    );
    let (code, out) = r.check(&["--range", &format!("{base}..HEAD")]);
    assert_eq!(code, 0, "green after: {out}");
}

#[test]
fn a_range_without_a_merge_says_so_and_passes_and_a_merge_main_holds_is_not_the_branchs() {
    let (r, base, merge) = add_add_merge("Merge feature");
    // no merge in the range: said, not silent
    let (code, out) = r.check(&["--range", &format!("{merge}..HEAD")]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("no merge in") && out.contains("generators not run"), "{out}");
    // main holds the (red) merge now: the range that holds it still passes, it is main's own old merge
    r.git(&["update-ref", "refs/remotes/origin/main", &merge]);
    let (code, out) = r.check(&["--range", &format!("{base}..HEAD")]);
    assert_eq!(code, 0, "main's own merge is not re-checked: {out}");
    assert!(out.contains("no merge in"), "{out}");
}

#[test]
fn a_range_is_not_measured_when_origin_main_cannot_be_read_and_several_merges_each_get_their_verdict() {
    let (r, base, merge) = add_add_merge("Merge feature");
    r.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
    let (code, out) = r.check(&["--range", &format!("{base}..HEAD")]);
    assert_eq!(code, 6, "never a pass: {out}");
    assert!(out.contains("NOT MEASURED") && out.contains("origin/main"), "{out}");
    // several merges named on the command line: the red one makes it red, with its own label
    let (code, out) = r.check(&[&merge, "HEAD", "--no-generators"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[whole-file] docs/gates.toml"), "{out}");
    // a range and several merges refuse the options of the single form with a usage error
    let (code, out) = r.check(&["--range", &format!("{base}..HEAD"), "--heavy-generators"]);
    assert_ne!(code, 0, "{out}");
    let (code, out) = r.check(&[&merge, "HEAD", "--heavy-generators"]);
    assert_ne!(code, 0, "{out}");
    assert!(
        out.contains("--heavy-generators") && out.contains("not read for several merges"),
        "{out}"
    );
    assert!(!out.contains("[whole-file]"), "nothing was checked: {out}");
}

/// A `measure/*` branch never lands (decision 939), and a merge of it must not carry it in under another name. Each form of the check is
/// asked: the merge by its name, several merges, the range that a push and a landing read, and a branch before it is merged. No reason in
/// the message excuses it.
#[test]
fn a_merge_of_a_measurement_branch_is_refused_in_every_form_and_a_named_branch_beside_it_is_not() {
    // What the merge brings in stands on `measure/x`, and on the branch `beside` when one is named. A merge by its commit names no branch, so
    // the branches that hold the commit are asked.
    for (subject, beside, refused) in [
        ("Merge commit '0123456789'", None, true),
        ("Merge branch 'heads/measure/x' into feat/y", None, true),
        ("Merge commit '0123456789'", Some("refs/heads/feat/x"), false),
        ("Merge commit '0123456789'", Some("refs/remotes/origin/feat/x"), false),
        // Honest work whose own branch is gone, and a proof that began at it.
        ("Merge commit '0123456789'", Some("a later proof"), false),
        ("Merge branch 'measure/x' into feat/y", Some("refs/heads/feat/x"), true),
        ("Merge remote-tracking branch 'origin/measure/x' into feat/y", None, true),
        ("Merge remote-tracking branch 'other/measure/x' into feat/y", None, true),
        (
            "Merge branch 'feat/measure/x' into feat/y",
            Some("refs/heads/feat/measure/x"),
            false,
        ),
        (
            "Merge remote-tracking branch 'origin/feat/x' into feat/y",
            Some("refs/remotes/origin/feat/x"),
            false,
        ),
    ] {
        let r = Repo::new();
        r.write("a.txt", "a\n");
        let base = r.commit("initial");
        r.git(&["update-ref", "refs/remotes/origin/main", &base]);
        r.git(&["checkout", "-q", "-b", "measure/x"]);
        r.write("b.txt", "b\n");
        let proof = r.commit("test: a guard out");
        if let Some(other) = beside {
            if other.starts_with("refs/") {
                r.git(&["update-ref", other, &proof]);
            } else {
                r.write("d.txt", "d\n");
                r.commit("test: a guard out");
            }
        }
        r.git(&["checkout", "-q", "main"]);
        r.write("c.txt", "c\n");
        r.commit("feat: own work");
        let message = format!("{subject}\n\nReverted: b.txt: it is meant\nHunks-dropped: b.txt: it is meant");
        r.git(&["merge", "-q", "--no-ff", "-m", &message, &proof]);
        let merge = r.git(&["rev-parse", "HEAD"]).trim().to_string();
        // A later proof holds the merge too, and says nothing about where the work came from.
        r.git(&["update-ref", "refs/heads/measure/later", &merge]);
        let range = format!("{base}..HEAD");
        for args in [
            vec!["HEAD", "--no-generators"],
            vec![merge.as_str(), "HEAD", "--no-generators"],
            vec!["--range", range.as_str()],
        ] {
            let (code, out) = r.check(&args);
            assert_eq!(code, if refused { 5 } else { 0 }, "{subject} {args:?}: {out}");
            assert_eq!(out.contains("[measurement-branch] "), refused, "{subject} {args:?}: {out}");
        }
        if refused {
            let (_, out) = r.check(&["--range", &range]);
            assert!(
                out.contains("leave the merge of the measurement branch out") && !out.contains("merge again:"),
                "the next step does not make the same merge again: {out}"
            );
        }
    }
}

#[test]
fn a_measurement_branch_is_refused_before_it_is_merged_too() {
    let r = Repo::new();
    r.write("a.txt", "a\n");
    r.commit("initial");
    for name in ["measure/x", "feat/x"] {
        r.git(&["checkout", "-q", "-b", name, "main"]);
        r.write("b.txt", "b\n");
        r.commit("test: one more file");
    }
    r.git(&["checkout", "-q", "main"]);
    let (code, out) = r.check(&["--branch", "measure/x", "--target", "main"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("make the merge again without the measurement branch"), "{out}");
    let (code, out) = r.check(&["--branch", "feat/x", "--target", "main"]);
    assert_eq!(code, 0, "{out}");
}

/// A repository where main adds `added` to `file` after the base, the branch edits another line of it, and the merge result is
/// `result` (a text that keeps the branch's edit). `others` are files written in the base, so both parents have them.
fn evil_file_merge(file: &str, base: &str, added_by_main: &str, branch: &str, result: &str, message: &str) -> Repo {
    let r = Repo::new();
    r.write(file, base);
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write(file, branch);
    r.commit("feat: branch edit");
    r.git(&["checkout", "-q", "main"]);
    r.write(file, added_by_main);
    r.write("other.txt", &format!("{}main other\n", lines(10, "o")));
    r.commit("fix: main adds");
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "feature"]);
    r.write(file, result);
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", message]);
    r
}

fn five() -> &'static str {
    "added one here\nadded two here\nadded three here\nadded four here\nadded five here\n"
}

fn hunk_merge(kept_of_five: usize, message: &str) -> Repo {
    let base = lines(30, "a");
    let main = format!("{}{}", five(), base);
    let branch = format!("{base}branch tail one\n");
    let kept: String = five().lines().take(kept_of_five).map(|l| format!("{l}\n")).collect();
    evil_file_merge("f.txt", &base, &main, &branch, &format!("{kept}{base}branch tail one\n"), message)
}

#[test]
fn a_hunk_with_most_of_its_lines_kept_is_not_dropped_but_half_is() {
    // 5 lines, 2 missing: 40 percent, below half.
    let (_, out) = hunk_merge(3, "Merge").check(&["HEAD"]);
    assert!(!out.contains("[dropped-hunk]"), "{out}");
    // 5 lines, 3 missing: more than half; and 6 lines of which 3 are missing is exactly half.
    let (_, out) = hunk_merge(2, "Merge").check(&["HEAD"]);
    assert!(out.contains("[dropped-hunk] f.txt"), "{out}");
    // A hunk of two lines of which one is missing is half, but one line is not enough to call a drop.
    let base = lines(30, "a");
    let main = format!("added one here\nadded two here\n{base}");
    let branch = format!("{base}branch tail one\n");
    let r = evil_file_merge(
        "f.txt",
        &base,
        &main,
        &branch,
        &format!("added one here\n{base}branch tail one\n"),
        "Merge",
    );
    let (_, out) = r.check(&["HEAD"]);
    assert!(!out.contains("[dropped-hunk]"), "one missing line of two: {out}");
    let base = lines(30, "a");
    let six = format!("{}six six six six\n", five());
    let main = format!("{six}{base}");
    let branch = format!("{base}branch tail one\n");
    let kept: String = six.lines().take(3).map(|l| format!("{l}\n")).collect();
    let r = evil_file_merge("f.txt", &base, &main, &branch, &format!("{kept}{base}branch tail one\n"), "Merge");
    let (_, out) = r.check(&["HEAD"]);
    assert!(out.contains("[dropped-hunk] f.txt"), "half of six: {out}");
}

#[test]
fn a_hunk_moved_inside_the_file_is_not_dropped() {
    let base = lines(30, "a");
    let main = format!("{}{}", five(), base);
    let branch = format!("{base}branch tail one\n");
    // The result has the five lines at the end instead of the top: removed in one place, added in another.
    let r = evil_file_merge(
        "f.txt",
        &base,
        &main,
        &branch,
        &format!("{base}{}branch tail one\n", five()),
        "Merge",
    );
    let (_, out) = r.check(&["HEAD"]);
    assert!(!out.contains("[dropped-hunk]"), "{out}");
}

/// A `merge=lessons` file merged in a worktree with the union driver set (what `./dev hooks install` does): the worktree repository, a bare
/// clone of it with no checkout and no configuration (the trial's clone), and the merge commit made with `message`.
#[cfg(unix)]
fn driver_merge(base: &str, main: &str, feature: &str, message: &str) -> (Repo, PathBuf, String) {
    let file = "docs/benchmarks.md";
    let r = Repo::new();
    r.write(".gitattributes", &format!("/{file} merge=lessons\n"));
    r.write(file, base);
    r.write("other.txt", &lines(10, "o"));
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write(file, feature);
    r.commit("feat: feature");
    r.git(&["checkout", "-q", "main"]);
    r.write(file, main);
    r.write("other.txt", &format!("{}main other\n", lines(10, "o")));
    r.commit("fix: main");
    r.git(&[
        "config",
        "merge.lessons.driver",
        &format!("{} merge lessons-driver %O %A %B", crate::dev_bin::PATH),
    ]);
    let merged = r
        .cmd("git")
        .args(["-c", "commit.gpgsign=false", "merge", "-q", "--no-ff", "-m", message, "feature"])
        .output()
        .unwrap();
    assert!(
        merged.status.success(),
        "the driver merges it: {}",
        String::from_utf8_lossy(&merged.stderr)
    );
    let head = r.git(&["rev-parse", "HEAD"]);
    let bare = r.owned_file("bare.git");
    r.git(&["clone", "-q", "--bare", ".", bare.to_str().unwrap()]);
    (r, bare, head)
}

/// The answer of the worktree that made the merge and of a bare clone of it (the trial's), asked the same way.
#[cfg(unix)]
fn both_places(m: &(Repo, PathBuf, String)) -> ((i32, String), (i32, String)) {
    (
        m.0.check(&[&m.2, "--no-generators"]),
        m.0.check_at(&m.1, &[&m.2, "--no-generators"]),
    )
}

#[cfg(unix)]
const BASE_SECTIONS: &str = "# B\n\n## X section\nfirst line of x\nsecond line of x\n\n## Z section\nlast line\n";

/// Decisions 337 and 408, the tool-publish case: main reverted a section of `docs/benchmarks.md`, the branch edited it, and the union
/// driver kept the branch's text. Git calls that merge clean, in the worktree and in the trial's clone alike (both read it through
/// `git::merge_tree_args`), so only the lines decide: the section main removed is back, and both checks flag it.
#[cfg(unix)]
#[test]
fn a_driver_merge_that_brings_back_a_section_main_reverted_is_flagged_in_the_worktree_and_in_the_bare_clone() {
    let flagged = driver_merge(
        BASE_SECTIONS,
        "# B\n\n## Z section\nlast line\n",
        "# B\n\n## X section\nfirst line of x\nsecond line of x edited\n\n## Z section\nlast line\n",
        "Merge feature",
    );
    let (here, there) = both_places(&flagged);
    assert_eq!((here.0, there.0), (5, 5), "worktree: {}\nbare clone: {}", here.1, there.1);
    for text in [&here.1, &there.1] {
        assert!(text.contains("[readded] docs/benchmarks.md"), "{text}");
        assert!(
            text.contains("Reverted: docs/benchmarks.md"),
            "the finding names its answer: {text}"
        );
    }
    // The integrator answers a real finding with a `Reverted:` line, as today.
    let answered = driver_merge(
        BASE_SECTIONS,
        "# B\n\n## Z section\nlast line\n",
        "# B\n\n## X section\nfirst line of x\nsecond line of x edited\n\n## Z section\nlast line\n",
        "Merge feature\n\nReverted: docs/benchmarks.md: the section is meant to stay",
    );
    let (here, there) = both_places(&answered);
    assert_eq!((here.0, there.0), (0, 0), "worktree: {}\nbare clone: {}", here.1, there.1);
}

/// A plain union append (both sides add lines, main removed none) and a truly clean merge pass in both places.
#[cfg(unix)]
#[test]
fn a_union_append_and_a_clean_merge_pass_in_the_worktree_and_in_the_bare_clone() {
    let base = "# B\n\nIntro.\n\n## Old\nold\n";
    let appended = driver_merge(
        base,
        &format!("{base}\n## Main\nm1\nm2\n"),
        &format!("{base}\n## Feature\nf1\nf2\n"),
        "Merge feature",
    );
    let (here, there) = both_places(&appended);
    assert_eq!((here.0, there.0), (0, 0), "worktree: {}\nbare clone: {}", here.1, there.1);
    let clean = driver_merge(
        base,
        &base.replace("Intro.", "Intro one."),
        &base.replace("old", "older"),
        "Merge feature",
    );
    let (here, there) = both_places(&clean);
    assert_eq!((here.0, there.0), (0, 0), "worktree: {}\nbare clone: {}", here.1, there.1);
}

/// The detector itself, on a plain history with no driver: lines a hand-made merge brings back from a section the target removed.
#[test]
fn lines_the_target_removed_that_a_merge_brings_back_are_flagged_and_lines_it_moves_are_not() {
    let base = format!("{}keep one here\nkeep two here\nkeep three here\n", lines(30, "a"));
    let target_removes = base.replace("keep one here\nkeep two here\nkeep three here\n", "");
    let branch = format!("{base}branch tail one\n");
    let make = |result: &str, message: &str| evil_file_merge("f.txt", &base, &target_removes, &branch, result, message);
    let back = format!("{base}branch tail one\n");
    let (code, out) = make(&back, "Merge").check(&["HEAD", "--no-generators"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[readded] f.txt"), "{out}");
    // The control (ER-33): the result that keeps the removal is clean.
    let (code, out) = make(&format!("{target_removes}branch tail one\n"), "Merge").check(&["HEAD", "--no-generators"]);
    assert!(!out.contains("[readded]"), "{out}");
    let _ = code;
    // A `Reverted:` line answers it.
    let (_, out) = make(&back, "Merge\n\nReverted: f.txt: kept on purpose").check(&["HEAD", "--no-generators"]);
    assert!(!out.contains("[readded]"), "{out}");
}

/// The shape of train bm's merge d2262e848 (green.rs): a side's lines reappear one block deeper, so only their indentation changed. They are
/// moved, not dropped, and need no `Hunks-dropped:` trailer; lines that are really gone still are flagged (the control, ER-33).
#[test]
fn lines_that_reappear_one_block_deeper_are_moved_not_dropped() {
    let base = lines(30, "a");
    let main = format!("let alpha = one();\nlet beta = two();\n{base}");
    let branch = format!("{base}branch tail one\n");
    let make = |top: &str| evil_file_merge("f.txt", &base, &main, &branch, &format!("{top}{base}branch tail one\n"), "Merge");
    let (_, out) = make("if ready {\n    let alpha = one();\n    let beta = two();\n}\n").check(&["HEAD"]);
    assert!(!out.contains("[dropped-hunk]"), "re-indented lines are not dropped: {out}");
    let (_, out) = make("if ready {\n    let gamma = three();\n    let delta = four();\n}\n").check(&["HEAD"]);
    assert!(out.contains("[dropped-hunk] f.txt"), "lines that are gone are still flagged: {out}");
}

#[test]
fn a_folder_reason_needs_its_trailing_slash() {
    let base = lines(30, "a");
    let main = format!("{}{}", five(), base);
    let branch = format!("{base}branch tail one\n");
    let result = format!("{base}branch tail one\n");
    let make = |trailer: &str| evil_file_merge("docs/img/f.txt", &base, &main, &branch, &result, &format!("Merge\n\n{trailer}\n"));
    let (_, out) = make("Hunks-dropped: docs/img/: the images are redrawn").check(&["HEAD"]);
    assert!(!out.contains("[dropped-hunk]"), "{out}");
    let (_, out) = make("Hunks-dropped: docs/img: the images are redrawn").check(&["HEAD"]);
    assert!(out.contains("[dropped-hunk] docs/img/f.txt"), "{out}");
}

#[test]
fn a_file_the_other_side_deleted_is_a_conflict_not_a_drop() {
    let r = Repo::new();
    r.write("f.txt", &lines(30, "a"));
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.git(&["rm", "-q", "f.txt"]);
    r.commit("refactor: delete f");
    r.git(&["checkout", "-q", "main"]);
    r.write("f.txt", &format!("{}{}", five(), lines(30, "a")));
    r.commit("fix: main adds");
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "feature"]);
    r.git(&["rm", "-q", "f.txt"]);
    r.git(&["commit", "-q", "-m", "Merge feature"]);
    let (_, out) = r.check(&["HEAD"]);
    assert!(!out.contains("[dropped-hunk]"), "{out}");
}

// Hunks main added to regenerated files are not "dropped" when the merge regenerates them. One test per kind of generated file:
// the five in one test took 45 to 49 s on the Windows runner under the suite's load (ci.yml 8271, windows-host-probe 8277 and 8280),
// next to the 60 s slow-timeout; each case alone is a fifth of it.
#[test]
fn generated_files_are_skipped_by_every_detector_a_lockfile() {
    generated_file_is_skipped("Cargo.lock");
}

#[test]
fn generated_files_are_skipped_by_every_detector_notices() {
    generated_file_is_skipped("THIRD_PARTY_NOTICES.md");
}

#[test]
fn generated_files_are_skipped_by_every_detector_a_drawio_file() {
    generated_file_is_skipped("docs/x.drawio");
}

#[test]
fn generated_files_are_skipped_by_every_detector_a_generated_folder() {
    generated_file_is_skipped("crates/x/widgets/generated.rs");
}

#[test]
fn generated_files_are_skipped_by_every_detector_a_linguist_generated_file() {
    generated_file_is_skipped("gen/out.gen.txt");
}

fn generated_file_is_skipped(file: &str) {
    let base = lines(30, "a");
    let main = format!("{}{}", five(), base);
    let branch = format!("{base}branch tail one\n");
    let r = Repo::new();
    r.write(".gitattributes", "*.gen.txt linguist-generated\n");
    r.write(file, &base);
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write(file, &branch);
    r.commit("feat: branch edit");
    r.git(&["checkout", "-q", "main"]);
    r.write(file, &main);
    r.commit("fix: main adds");
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "feature"]);
    r.write(file, &branch);
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", "Merge feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 0, "{file}: {out}");
}

#[cfg(unix)]
#[test]
fn a_deleted_file_whose_path_git_quotes_is_not_measured() {
    let r = Repo::new();
    r.write("we\"ird.txt", &lines(30, "q"));
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.git(&["rm", "-q", "we\"ird.txt"]);
    r.commit("refactor: delete");
    r.git(&["checkout", "-q", "main"]);
    r.write("other.txt", &format!("{}more\nmore\nmore\n", lines(10, "o")));
    r.commit("fix: other");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 6, "{out}");
    assert!(out.contains("NOT MEASURED"), "{out}");
}

#[test]
fn json_mode_does_not_call_findings_ok() {
    let r = stale_tree_merge("Merge feature");
    let (code, out) = r.check(&["HEAD", "--json"]);
    assert_eq!(code, 5, "{out}");
    let line = out.lines().find(|l| l.starts_with('{')).unwrap_or("");
    assert!(line.contains("\"ok\":false") && line.contains("\"kind\":\"findings\""), "{out}");
}

/// Both sides edit `file`; the merge result is the branch's version whole.
fn take_branch_whole(file: &str, message: &str, main_edits: bool) -> Repo {
    let base = lines(30, "a");
    let branch = format!("{base}branch tail one\nbranch tail two\n");
    let main = if main_edits {
        format!("main head one\nmain head two\n{base}")
    } else {
        base.clone()
    };
    evil_file_merge(file, &base, &main, &branch, &branch, message)
}

#[test]
fn a_file_both_sides_changed_and_the_merge_took_whole_is_flagged() {
    let (code, out) = take_branch_whole("notes/ecosystem.md", "Merge", true).check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[whole-file] notes/ecosystem.md"), "{out}");
}

#[test]
fn a_file_only_one_side_changed_is_no_whole_file_take() {
    let (code, out) = take_branch_whole("notes/ecosystem.md", "Merge", false).check(&["HEAD"]);
    assert!(!out.contains("[whole-file]"), "{out}");
    assert_eq!(code, 0, "{out}");
}

#[test]
fn a_whole_file_take_is_answered_by_a_reason_and_images_follow_their_generator() {
    let m = "Merge\n\nHunks-dropped: notes/ecosystem.md: the page is redrawn\n";
    let (code, out) = take_branch_whole("notes/ecosystem.md", m, true).check(&["HEAD"]);
    assert_eq!(code, 0, "{out}");
    let (_, out) = take_branch_whole("docs/images/ecosystem.png", "Merge", true).check(&["HEAD"]);
    assert!(!out.contains("[whole-file]"), "{out}");
}

#[test]
fn a_file_the_branch_renamed_and_main_edited_merges_cleanly() {
    // Renames are followed: main's hunk is in the renamed file, not "removed with the old name".
    let r = Repo::new();
    let base = lines(30, "a");
    r.write("f.txt", &base);
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.git(&["mv", "f.txt", "g.txt"]);
    r.write("g.txt", &format!("{base}branch tail one\n"));
    r.commit("refactor: rename f");
    r.git(&["checkout", "-q", "main"]);
    r.write("f.txt", &format!("{}{base}", five()));
    r.commit("fix: main edits f");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"]);
    assert!(r.path().join("g.txt").try_exists().unwrap());
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn a_shallow_clone_is_not_measured_even_when_every_object_is_there() {
    let r = clean_merge();
    let root = r.git(&["rev-list", "--max-parents=0", "HEAD"]);
    fs::write(r.path().join(".git").join("shallow"), format!("{root}\n")).unwrap();
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 6, "{out}");
    assert!(out.contains("NOT MEASURED") && out.contains("shallow"), "{out}");
}

#[test]
fn a_change_the_result_already_has_is_no_whole_file_take() {
    // The branch fixes line 5; main cherry-picks that fix and edits line 15; git merges cleanly to main's file.
    let r = Repo::new();
    let base = lines(30, "a");
    let fixed = base.replace("a line 5 of the original file", "a line 5 fixed by the branch");
    let main_edit = fixed.replace("a line 15 of the original file", "a line 15 edited on main");
    r.write("f.txt", &base);
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("f.txt", &fixed);
    r.commit("fix: line 5");
    r.git(&["checkout", "-q", "main"]);
    r.write("f.txt", &fixed);
    r.commit("fix: line 5 (cherry-pick)");
    r.write("f.txt", &main_edit);
    r.commit("fix: line 15");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert!(!out.contains("[whole-file]"), "{out}");
    assert_eq!(code, 0, "{out}");
}

#[test]
fn edits_a_branch_made_while_renaming_a_file_cannot_be_dropped_quietly() {
    let r = Repo::new();
    let base = lines(30, "x");
    r.write("x.txt", &base);
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.git(&["mv", "x.txt", "y.txt"]);
    r.write(
        "y.txt",
        &format!("{base}renamed and edited one\nrenamed and edited two\nrenamed and edited three\n"),
    );
    r.commit("refactor: rename x and edit it");
    r.git(&["checkout", "-q", "main"]);
    r.write("other.txt", &format!("{}more\nmore\nmore\n", lines(10, "o")));
    r.commit("fix: other");
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "feature"]);
    r.git(&["rm", "-q", "x.txt"]);
    r.write("y.txt", &base);
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", "Merge feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[dropped-hunk] y.txt"), "{out}");
}

#[test]
fn a_revert_of_few_lines_of_a_big_commit_is_no_stale_tree() {
    // c2 adds ten lines, c3 removes eight of them; a stale-tree branch brings back the file as it was before c2, so the result
    // removes the two that are left: 2 of the 10 lines c2 added, below half.
    let r = Repo::new();
    let base = lines(30, "a");
    let ten: Vec<String> = (1..=10).map(|i| format!("added line number {i} of the big commit\n")).collect();
    r.write("a.txt", &base);
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.write("a.txt", &format!("{base}{}", ten.concat()));
    r.commit("feat: ten lines");
    r.write("a.txt", &format!("{base}{}", ten[8..].concat()));
    let c3 = r.commit("refactor: remove eight");
    r.git(&["checkout", "-q", "-b", "feature", &c3]);
    r.write("a.txt", &base);
    r.commit("feat: stale tree");
    r.git(&["checkout", "-q", "main"]);
    r.write("other.txt", &format!("{}more\nmore\nmore\n", lines(10, "o")));
    r.commit("fix: other");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"]);
    let (_, out) = r.check(&["HEAD"]);
    assert!(!out.contains("[backwards] a.txt"), "{out}");
}

#[test]
fn a_test_moved_into_a_new_file_while_the_old_one_stays_is_not_lost() {
    let r = Repo::new();
    r.write("crates/x/src/tests.rs", &format!("{}{KEPT}{REMOVED}", padding()));
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("crates/x/src/tests.rs", &format!("{}{KEPT}", padding()));
    r.write(
        "crates/x/src/moved.rs",
        &format!("{}{}", padding().replace("LIMIT", "MOVED"), REMOVED),
    );
    r.commit("refactor: move old_case to its own file");
    r.git(&["checkout", "-q", "main"]);
    r.write("crates/x/src/tests.rs", &format!("// a main note\n{}{KEPT}{REMOVED}", padding()));
    r.commit("fix: main note");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"]);
    let (_, out) = r.check(&["HEAD"]);
    assert!(!out.contains("[lost-test]"), "{out}");
}

#[test]
fn a_moved_script_test_is_found_by_its_escaped_name() {
    let r = Repo::new();
    r.write(
        "ui/a.spec.ts",
        "it('keeps cargo\\'s default', () => {});\ntest('stays', () => {});\n",
    );
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("ui/a.spec.ts", "test('stays', () => {});\n");
    r.write("ui/b.spec.ts", "it('keeps cargo\\'s default', () => {});\n");
    r.commit("test: move");
    r.git(&["checkout", "-q", "main"]);
    r.write(
        "ui/a.spec.ts",
        "it('keeps cargo\\'s default', () => {});\ntest('stays', () => {});\n// main note\n",
    );
    r.commit("test: main note");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"]);
    let (_, out) = r.check(&["HEAD"]);
    assert!(!out.contains("[lost-test]") && !out.contains("NOT MEASURED"), "{out}");
}

#[test]
fn a_file_found_only_by_the_moved_test_search_that_does_not_parse_is_skipped_not_fatal() {
    // A fixture that mentions `fn new_case` but is not valid Rust must not make the whole merge not measured.
    let r = Repo::new();
    r.write("crates/x/src/lib.rs", &format!("{}{KEPT}", padding()));
    r.write("crates/x/tests/fixtures/bad.rs", "fn new_case( {\n");
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("crates/x/src/lib.rs", &format!("pub const BRANCH: u32 = 1;\n{}{KEPT}", padding()));
    r.commit("feat: branch change");
    r.git(&["checkout", "-q", "main"]);
    r.write("crates/x/src/lib.rs", &format!("{}{KEPT}{ADDED}", padding()));
    r.commit("test: new_case");
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "feature"]);
    r.write("crates/x/src/lib.rs", &format!("pub const BRANCH: u32 = 1;\n{}{KEPT}", padding()));
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", "Merge feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[lost-test] new_case") && !out.contains("NOT MEASURED"), "{out}");
}

#[test]
fn findings_print_one_line_each_and_json_keeps_them_structured() {
    let r = stale_tree_merge("Merge feature");
    // The findings themselves, typed: their kind, subject and detail come from the structured answer.
    let (code, out) = r.check(&["HEAD", "--json"]);
    assert_eq!(code, 5, "{out}");
    let json = out.lines().find(|l| l.starts_with('{')).unwrap();
    let v: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["kind"], "findings");
    let found = v["findings"].as_array().unwrap();
    assert_eq!(found[0]["kind"], "backwards");
    assert_eq!(found[0]["subject"], "src/a.txt");
    assert!(found[0]["detail"].as_str().is_some());
    // The printed answer is only those findings formatted: one indented line each, and the same text in the one `::error::` line, which
    // names kind, path and reason and not only a count (ER-27). Each expected line is built from the typed fields and compared whole.
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].starts_with("error: merge check: "), "{out}");
    let error = lines.iter().find(|l| l.starts_with("::error::")).expect("an error line");
    for f in found {
        let cause = format!(
            "[{}] {}: {}",
            f["kind"].as_str().unwrap(),
            f["subject"].as_str().unwrap(),
            f["detail"].as_str().unwrap()
        );
        assert!(
            lines.contains(&format!("  {cause}").as_str()),
            "{cause} is printed as one indented line: {out}"
        );
        assert!(error.contains(&cause), "{cause} is in the error line: {out}");
    }
}

#[test]
fn a_test_the_merge_moved_to_another_file_is_not_lost() {
    // Main adds `new_case`; the result keeps it, in a file of its own: found by name, not lost.
    let r = Repo::new();
    r.write("crates/x/src/lib.rs", &format!("{}{KEPT}", padding()));
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("crates/x/src/lib.rs", &format!("pub const BRANCH: u32 = 1;\n{}{KEPT}", padding()));
    r.commit("feat: branch change");
    r.git(&["checkout", "-q", "main"]);
    r.write("crates/x/src/lib.rs", &format!("{}{KEPT}{ADDED}", padding()));
    r.commit("test: new_case");
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "feature"]);
    r.write("crates/x/src/lib.rs", &format!("pub const BRANCH: u32 = 1;\n{}{KEPT}", padding()));
    r.write("crates/x/src/more.rs", ADDED);
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", "Merge feature"]);
    let (_, out) = r.check(&["HEAD"]);
    assert!(!out.contains("[lost-test]"), "{out}");
}

impl Repo {
    /// Runs git and returns whether it succeeded (a conflicting merge fails on purpose).
    fn git_may_fail(&self, args: &[&str]) -> bool {
        self.cmd("git")
            .arg("-c")
            .arg("commit.gpgsign=false")
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    }
}

#[test]
fn a_binary_conflict_resolved_with_ours_is_not_skipped_as_cleanly_merged() {
    // Git cannot merge a binary file changed on both sides; its automatic result is parent 1's blob, which is also what
    // `--ours` gives. That equality is no evidence of a clean merge.
    let r = Repo::new();
    let bin = |tag: &str| -> Vec<u8> { [b"head\0".as_slice(), tag.as_bytes(), b"\0tail\n"].concat() };
    fs::write(r.path().join("bin.dat"), bin("base")).unwrap();
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    fs::write(r.path().join("bin.dat"), bin("branch")).unwrap();
    r.commit("feat: branch changes it");
    r.git(&["checkout", "-q", "main"]);
    fs::write(r.path().join("bin.dat"), bin("main")).unwrap();
    r.commit("fix: main changes it");
    assert!(
        !r.git_may_fail(&["merge", "--no-commit", "--no-ff", "feature"]),
        "the merge must conflict"
    );
    r.git(&["checkout", "--ours", "bin.dat"]);
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", "Merge feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[whole-file] bin.dat"), "{out}");
}

#[test]
fn a_hunk_whose_lines_exist_elsewhere_in_a_cleanly_merged_file_is_not_dropped() {
    // Main adds two boilerplate lines at the top; the branch deletes the same two lines at the bottom (they were there in the
    // base). Git merges cleanly: the lines are at the top. The old file's removed lines look like the hunk's lines.
    let r = Repo::new();
    let boiler = "beta boilerplate line one\ngamma boilerplate line two\n";
    let base = format!("{}{boiler}", lines(30, "a"));
    r.write("f.txt", &base);
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("f.txt", &lines(30, "a"));
    r.commit("refactor: drop the boilerplate at the bottom");
    r.git(&["checkout", "-q", "main"]);
    r.write("f.txt", &format!("{boiler}{base}"));
    r.commit("feat: boilerplate at the top");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert!(!out.contains("[dropped-hunk]"), "{out}");
    assert_eq!(code, 0, "{out}");
}

#[test]
fn an_octopus_merge_is_not_measured() {
    let r = Repo::new();
    r.write("a.txt", &lines(10, "a"));
    r.write("b.txt", &lines(10, "b"));
    r.write("c.txt", &lines(10, "c"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "one"]);
    r.write("a.txt", &format!("{}one\n", lines(10, "a")));
    r.commit("feat: one");
    r.git(&["checkout", "-q", "main"]);
    r.git(&["checkout", "-q", "-b", "two"]);
    r.write("b.txt", &format!("{}two\n", lines(10, "b")));
    r.commit("feat: two");
    r.git(&["checkout", "-q", "main"]);
    r.write("c.txt", &format!("{}main\n", lines(10, "c")));
    r.commit("fix: main");
    r.git(&["merge", "-q", "-m", "Merge one and two", "one", "two"]);
    assert_eq!(r.git(&["rev-list", "--parents", "-n", "1", "HEAD"]).split(' ').count(), 4);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 6, "{out}");
    assert!(
        out.contains("NOT MEASURED") && out.contains("octopus merges are not supported"),
        "{out}"
    );
}

#[test]
fn one_side_adding_a_test_and_the_other_deleting_another_is_judged_per_test() {
    // The result takes the branch's file whole: main's new test is lost, the test the branch deleted is not.
    let r = Repo::new();
    r.write("crates/x/src/lib.rs", &format!("{}{KEPT}{REMOVED}", padding()));
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("crates/x/src/lib.rs", &format!("{}{KEPT}", padding()));
    r.commit("test: drop old_case");
    r.git(&["checkout", "-q", "main"]);
    r.write("crates/x/src/lib.rs", &format!("{}{KEPT}{REMOVED}{ADDED}", padding()));
    r.commit("test: add new_case");
    r.git(&["merge", "-q", "-s", "ours", "--no-commit", "feature"]);
    r.write("crates/x/src/lib.rs", &format!("{}{KEPT}", padding()));
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", "Merge feature"]);
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[lost-test] new_case"), "{out}");
    assert!(!out.contains("[lost-test] old_case"), "{out}");
}

/// Both sides change `file`, which `.gitattributes` makes unmergeable (`merge=binary`), and the resolution is `--ours`: git's
/// automatic blob for it is parent 1's, equal to the result, yet the file is listed as conflicted.
fn conflicted_taken_as_ours(file: &str, base: &str, main: &str, branch: &str) -> Repo {
    let r = Repo::new();
    r.write(".gitattributes", "*.rs merge=binary\n*.txt merge=binary\n");
    r.write(file, base);
    r.write("other.txt", &lines(10, "o"));
    r.commit("initial");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write(file, branch);
    r.commit("feat: branch");
    r.git(&["checkout", "-q", "main"]);
    r.write(file, main);
    r.commit("fix: main");
    assert!(
        !r.git_may_fail(&["merge", "--no-commit", "--no-ff", "feature"]),
        "the merge must conflict"
    );
    r.git(&["checkout", "--ours", file]);
    r.git(&["add", "--all"]);
    r.git(&["commit", "-q", "-m", "Merge feature"]);
    r
}

#[test]
fn a_conflicted_file_taken_as_ours_still_loses_the_other_sides_hunks() {
    let base = lines(30, "a");
    let r = conflicted_taken_as_ours(
        "notes.txt",
        &base,
        &format!("main head one\nmain head two\n{base}"),
        &format!("{base}branch tail one\nbranch tail two\nbranch tail three\n"),
    );
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[dropped-hunk] notes.txt"), "{out}");
}

#[test]
fn a_conflicted_file_taken_as_ours_still_loses_the_other_sides_tests() {
    let base = format!("{}{KEPT}", padding());
    let r = conflicted_taken_as_ours(
        "crates/x/src/lib.rs",
        &base,
        &format!("// main note\n{base}"),
        &format!("{base}{ADDED}"),
    );
    let (code, out) = r.check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("[lost-test] new_case"), "{out}");
}

#[test]
fn a_dropped_hunk_finding_shows_where_it_was_and_what_it_said() {
    // Main adds five lines at the top of f.txt; the result keeps only the first (4 of 5 missing).
    let (code, out) = hunk_merge(1, "Merge").check(&["HEAD"]);
    assert_eq!(code, 5, "{out}");
    let finding = out.lines().position(|l| l.starts_with("  [dropped-hunk] f.txt")).expect(&out);
    let shown: Vec<&str> = out.lines().skip(finding + 1).take(3).collect();
    // The parent-side line range of the hunk and the first missing lines, under the finding.
    assert!(
        shown[0].contains("parent 1 lines 1-5") && shown[0].contains("added two here"),
        "{out}"
    );
    let (code, out) = hunk_merge(1, "Merge").check(&["HEAD", "--json"]);
    assert_eq!(code, 5, "{out}");
    let json = out.lines().find(|l| l.starts_with('{')).unwrap();
    let v: serde_json::Value = serde_json::from_str(json).unwrap();
    let f = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "dropped-hunk")
        .unwrap();
    let ex = f["excerpts"].as_array().unwrap();
    assert!(
        ex.len() == 1 && ex[0].as_str().unwrap().contains("lines 1-5") && ex[0].as_str().unwrap().contains("added two here"),
        "{out}"
    );
}

// The workspace-hack detector: a stand-in for `cargo` plays `cargo hakari generate --diff` (exit 1 and a diff when a member
// names base64 and the hack does not). The real tool is exercised by the unit tests of `hakari.rs` and by the CI line.
#[cfg(unix)]
mod hakari {
    use super::*;

    /// Plays `cargo hakari generate --diff`, run in `<tree>/crates`. Like cargo-hakari 0.9.39, it prints the diff on STANDARD ERROR.
    fn fake_cargo(dir: &Path) -> PathBuf {
        let hakari = ["hakari", "generate", "--diff"];
        let stale = Case::new()
            .args_start_with(&hakari)
            .file_contains(Path::new("x/Cargo.toml"), "base64")
            .file_lacks(Path::new("paddock-workspace-hack/Cargo.toml"), "base64");
        StandIn::new(dir, "cargo")
            .answers(Actions::new().stderr_with("unexpected: {args}").exit(2))
            .when(&Case::new().args_start_with(&hakari), Actions::new())
            .when(
                &stale,
                Actions::new()
                    .stderr("info: ")
                    .stderr("--- original")
                    .stderr("+++ modified")
                    .stderr("+base64 = { version = \"0.23\" }")
                    .exit(1),
            )
            .install()
            .unwrap()
            .program()
            .to_path_buf()
    }

    /// A merge of two clean branches: one adds a member that needs base64, the other touches an unrelated file; `fixed` is
    /// the one that regenerates the hack (as the train's own fix would).
    fn train(with_config: bool, fixed: bool) -> Repo {
        let r = Repo::new();
        if with_config {
            r.write("crates/.config/hakari.toml", "hakari-package = \"paddock-workspace-hack\"\n");
        }
        r.write("crates/paddock-workspace-hack/Cargo.toml", "[dependencies]\nserde = \"1\"\n");
        r.write("crates/x/Cargo.toml", "[dependencies]\nserde = \"1\"\n");
        r.write("notes.txt", "one\n");
        r.commit("base");
        r.git(&["checkout", "-q", "-b", "other"]);
        r.write("notes.txt", "one\ntwo\n");
        if fixed {
            r.write(
                "crates/paddock-workspace-hack/Cargo.toml",
                "[dependencies]\nserde = \"1\"\nbase64 = \"0.23\"\n",
            );
        }
        r.commit("docs: notes");
        r.git(&["checkout", "-q", "main"]);
        r.write("crates/x/Cargo.toml", "[dependencies]\nserde = \"1\"\nbase64 = \"0.23\"\n");
        r.commit("feat: x needs base64");
        r.git(&["merge", "-q", "--no-ff", "-m", "Merge other", "other"]);
        r
    }

    /// The merge of `evil_file_merge` (main's five added lines are dropped from `f.txt`), in a tree that also has a stale
    /// workspace-hack or, with `broken`, whose hakari cannot run.
    fn dropped_hunk_and_hakari() -> Repo {
        let r = Repo::new();
        let base = lines(30, "a");
        r.write("crates/.config/hakari.toml", "hakari-package = \"paddock-workspace-hack\"\n");
        r.write("crates/paddock-workspace-hack/Cargo.toml", "[dependencies]\nserde = \"1\"\n");
        r.write("crates/x/Cargo.toml", "[dependencies]\nserde = \"1\"\n");
        r.write("f.txt", &base);
        r.commit("initial");
        r.git(&["checkout", "-q", "-b", "feature"]);
        r.write("f.txt", &format!("{base}branch tail one\n"));
        r.commit("feat: branch edit");
        r.git(&["checkout", "-q", "main"]);
        r.write("f.txt", &format!("{}{base}", five()));
        r.write("crates/x/Cargo.toml", "[dependencies]\nserde = \"1\"\nbase64 = \"0.23\"\n");
        r.commit("fix: main adds");
        r.git(&["merge", "-q", "-s", "ours", "--no-commit", "feature"]);
        r.write("f.txt", &format!("{base}branch tail one\n"));
        r.git(&["add", "--all"]);
        r.git(&["commit", "-q", "-m", "Merge feature"]);
        r
    }

    #[test]
    fn a_stale_hack_is_reported_beside_the_other_detectors_findings() {
        let (code, out) = check(&dropped_hunk_and_hakari());
        assert_eq!(code, 5, "{out}");
        assert!(out.contains("[dropped-hunk] f.txt"), "{out}");
        assert!(out.contains("[workspace-hack] crates/paddock-workspace-hack/Cargo.toml"), "{out}");
    }

    #[test]
    fn a_hakari_that_cannot_run_keeps_the_other_detectors_findings_and_says_it_was_not_measured() {
        let r = dropped_hunk_and_hakari();
        let out = r
            .dev_cmd()
            .env("PADDOCK_MERGE_CHECK_CARGO", "/nonexistent/cargo")
            .args(["merge", "check", "--root"])
            .arg(r.path())
            .arg("HEAD")
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(5), "{text}");
        assert!(text.contains("[dropped-hunk] f.txt"), "the detectors' finding is not lost: {text}");
        assert!(text.contains("NOT MEASURED") && text.contains("cargo hakari"), "{text}");
    }

    fn check(r: &Repo) -> (i32, String) {
        let bin = tempfile::tempdir().unwrap();
        fake_cargo(bin.path());
        let out = r
            .dev_cmd()
            .env("PADDOCK_MERGE_CHECK_CARGO", bin.path().join("cargo"))
            .args(["merge", "check", "--root"])
            .arg(r.path())
            .arg("HEAD")
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap(), text)
    }

    #[test]
    fn a_stale_workspace_hack_in_the_merge_result_is_a_finding_with_one_error_naming_the_fix() {
        let (code, out) = check(&train(true, false));
        assert_eq!(code, 5, "{out}");
        assert!(out.contains("[workspace-hack] crates/paddock-workspace-hack/Cargo.toml"), "{out}");
        assert!(out.contains("+base64"), "{out}");
        let errors: Vec<&str> = out.lines().filter(|l| l.contains("::error::")).collect();
        assert_eq!(errors.len(), 1, "{out}");
        assert!(
            errors[0].contains("cargo hakari generate") && errors[0].contains("lockfiles"),
            "{out}"
        );
        assert!(!errors[0].contains("Hunks-dropped"), "a merge message cannot excuse it: {out}");
    }

    #[test]
    fn a_merge_that_regenerated_the_workspace_hack_is_clean() {
        let (code, out) = check(&train(true, true));
        assert_eq!(code, 0, "{out}");
    }

    #[test]
    fn a_tree_without_a_hakari_config_is_not_checked() {
        let (code, out) = check(&train(false, false));
        assert_eq!(code, 0, "{out}");
    }

    #[test]
    fn a_hakari_that_cannot_run_is_not_measured_never_a_pass() {
        let r = train(true, false);
        let out = r
            .dev_cmd()
            .env("PADDOCK_MERGE_CHECK_CARGO", "/nonexistent/cargo")
            .args(["merge", "check", "--root"])
            .arg(r.path())
            .arg("HEAD")
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        // Alone it is the merge check's not-measured, exit 6 (ADR 0089 amendment A2), not a finding (5) and never 0.
        assert_eq!(out.status.code(), Some(6), "{text}");
        assert!(text.contains("NOT MEASURED"), "{text}");
        assert_eq!(text.lines().filter(|l| l.contains("::error::")).count(), 1, "{text}");
    }

    /// A pass says what it is a pass of: the merge commit and its tree, in the JSON (ADR 0089 amendment section 2).
    #[test]
    fn a_clean_merge_names_the_commit_and_tree_it_is_clean_for() {
        let r = train(true, true);
        let bin = tempfile::tempdir().unwrap();
        fake_cargo(bin.path());
        let out = r
            .dev_cmd()
            .env("PADDOCK_MERGE_CHECK_CARGO", bin.path().join("cargo"))
            .args(["merge", "check", "--json", "--root"])
            .arg(r.path())
            .arg("HEAD")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let ev = &v["result"]["evidence"];
        let head = r.git(&["rev-parse", "HEAD"]);
        let tree = r.git(&["rev-parse", "HEAD^{tree}"]);
        assert_eq!(v["result"]["status"], "clean", "{v}");
        assert_eq!(
            (ev["subject"]["sha"].as_str(), ev["subject"]["tree"].as_str()),
            (Some(head.trim()), Some(tree.trim())),
            "{v}"
        );
    }
}

/// main merges `feat/x` (M), `member` starts from `from` ("M", "x": the reverted branch's own tip, or "base": before the merge),
/// and main then does `after` (reverts). `member` and main touch other files, so the member merges cleanly into main and only the
/// question about undone work can speak. Main is origin's main too: the question asks what is on it.
fn reverted_base_from(from: &str, after: impl Fn(&Repo, &str)) -> Repo {
    let r = Repo::new();
    r.write("base.txt", "base\n");
    let base = r.commit("base");
    r.git(&["checkout", "-q", "-b", "feat/x"]);
    r.write("x.txt", "x\n");
    r.commit("feat: x");
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge branch 'feat/x'", "feat/x"]);
    let m = r.git(&["rev-parse", "HEAD"]);
    let start = match from {
        "M" => m.clone(),
        "x" => "feat/x".to_string(),
        _ => base,
    };
    r.git(&["checkout", "-q", "-b", "member", &start]);
    r.write("member.txt", "member\n");
    r.commit("feat: member");
    r.git(&["checkout", "-q", "main"]);
    r.write("other.txt", "other\n");
    r.commit("feat: other");
    after(&r, &m);
    r.git(&["update-ref", "refs/remotes/origin/main", "main"]);
    r
}

fn reverted_base_repo(after: impl Fn(&Repo, &str)) -> Repo {
    reverted_base_from("M", after)
}

fn revert_merge(r: &Repo, sha: &str) -> String {
    r.git(&["revert", "-m", "1", "--no-edit", sha]);
    r.git(&["rev-parse", "HEAD"])
}

const BRANCH_ARGS: [&str; 5] = ["--branch", "member", "--target", "main", "--no-generators"];

/// The refusals that name lost work: one line for each undone merge. The shapes of a history are in `merged_intake.rs`; the tests here
/// are about how an undo is read.
fn lost(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|l| l.contains("::error::merged-revert-intake: merge"))
        .collect()
}

/// What the check says of a member that started at `from`, after main did `after`.
fn undone(from: &str, after: impl Fn(&Repo, &str)) -> (i32, String) {
    reverted_base_from(from, after).check(&BRANCH_ARGS)
}

#[test]
fn a_member_that_holds_a_merge_which_the_target_undid_is_refused_with_the_undo_named() {
    let r = reverted_base_repo(|r, m| {
        revert_merge(r, m);
    });
    let (code, text) = r.check(&BRANCH_ARGS);
    assert_eq!((code, lost(&text).len()), (5, 1), "{text}");
    let revert = r.git(&["rev-parse", "--short=9", "HEAD"]);
    assert!(text.contains(&revert) && text.contains("Merge branch 'feat/x'"), "{text}");
}

#[test]
fn a_member_forked_from_the_undone_branch_itself_is_refused_and_one_forked_before_the_merge_is_not() {
    let revert = |r: &Repo, m: &str| {
        revert_merge(r, m);
    };
    let (code, text) = undone("x", revert);
    assert_eq!((code, lost(&text).len()), (5, 1), "{text}");
    let (code, text) = undone("base", revert);
    assert_eq!((code, lost(&text).len()), (0, 0), "{text}");
}

#[test]
fn an_undo_that_was_undone_and_a_member_of_an_untouched_target_are_silent() {
    let (code, text) = undone("M", |r, m| {
        let rev = revert_merge(r, m);
        r.git(&["revert", "--no-edit", &rev]);
    });
    assert_eq!((code, lost(&text).len()), (0, 0), "{text}");
    let (code, text) = undone("M", |_, _| {});
    assert_eq!((code, lost(&text).len()), (0, 0), "{text}");
}

#[test]
fn a_member_that_conflicts_with_the_undo_is_not_measured_and_names_the_undone_merge() {
    // The case that started it: the member edits what the undo took out, so it does not merge at all.
    let r = reverted_base_repo(|r, m| {
        revert_merge(r, m);
    });
    r.git(&["checkout", "-q", "member"]);
    r.write("x.txt", "member edit\n");
    r.commit("feat: member edits x");
    r.git(&["checkout", "-q", "main"]);
    let (code, text) = r.check(&BRANCH_ARGS);
    assert_eq!(code, 6, "{text}");
    assert!(text.contains("does not merge cleanly"), "{text}");
    assert_eq!(lost(&text).len(), 1, "{text}");
}

fn revert_by_subject(r: &Repo, m: &str, subject: &str) {
    r.git(&["revert", "-m", "1", "--no-commit", m]);
    r.commit(subject);
}

#[test]
fn an_undo_is_read_from_its_subject_and_from_a_short_sha_too() {
    for (what, message) in [
        ("subject", "Revert \"Merge branch 'feat/x'\"".to_string()),
        ("pull", "revert: pull feat/x from train t".to_string()),
        ("short", "Revert x\n\n  This reverts commit <m>, reversing\nchanges.\n".to_string()),
    ] {
        let (code, text) = undone("M", |r, m| revert_by_subject(r, m, &message.replace("<m>", &m[..8])));
        assert_eq!((code, lost(&text).len()), (5, 1), "{what}: {text}");
    }
}

#[test]
fn an_undo_whose_subject_names_a_plain_commit_is_silent_and_one_that_names_nothing_is_not_measured() {
    let again = |subject: &'static str| {
        undone("M", move |r, _| {
            r.write("other.txt", "again\n");
            r.commit(subject);
        })
    };
    let (code, text) = again("Revert \"feat: other\"");
    assert_eq!((code, lost(&text).len()), (0, 0), "{text}");
    let (code, text) = again("Revert \"nothing has this subject\"");
    assert_eq!(code, 6, "{text}");
    assert!(
        text.contains("::error::merged-revert-intake NOT MEASURED") && text.contains("nothing has this subject"),
        "{text}"
    );
}

#[test]
fn a_shallow_clone_is_not_measured() {
    let r = reverted_base_repo(|r, m| {
        revert_merge(r, m);
    });
    r.git(&["checkout", "-q", "member"]);
    r.write("x.txt", "member edit\n");
    r.commit("feat: member edits x");
    r.git(&["checkout", "-q", "main"]);
    let clone = tempfile::tempdir().unwrap();
    let url = format!("file://{}", paddock_testkit::path::text(r.path()));
    r.git(&[
        "clone",
        "-q",
        "--depth",
        "1",
        "--no-single-branch",
        &url,
        clone.path().to_str().unwrap(),
    ]);
    let (code, text) = r.check_at(
        clone.path(),
        &["--branch", "origin/member", "--target", "origin/main", "--no-generators"],
    );
    assert_eq!(code, 6, "{text}");
    assert!(
        text.contains("::error::merged-revert-intake NOT MEASURED") && text.contains("shallow"),
        "{text}"
    );
}

/// The scratch files a test writes beside its repository are its own: never a name in the temp parent every test shares.
#[test]
fn scratch_files_are_in_a_folder_the_repository_owns() {
    let (a, b) = (Repo::new(), Repo::new());
    let (fa, fb) = (a.owned_file("msg-final.txt"), b.owned_file("msg-final.txt"));
    assert_ne!(fa, fb);
    assert_ne!(fa.parent(), a.path().parent());
    let dir = fa.parent().unwrap().to_path_buf();
    drop(a);
    assert!(!dir.try_exists().unwrap(), "removed with its repository");
}

// ---- the r3d shape: a one-line fix of the other side dropped by a hand-edited resolution, no re-land ----

/// Base `shot.txt` has six lines; the member changes the first three, the train changes line 6 (`Z-FIX`). The merge is made by hand
/// from the member's file plus one extra line, with `keep_fix` saying whether the train's line stays. Returns the repository (HEAD is
/// the merge).
fn hand_merged(keep_fix: bool) -> Repo {
    let r = Repo::new();
    r.write("shot.txt", "old1\nold2\nold3\nk4\nk5\nk6\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "member"]);
    r.write("shot.txt", "new1\nnew2\nnew3\nk4\nk5\nk6\n");
    r.commit("feat: member");
    r.git(&["checkout", "-q", "main"]);
    r.write("shot.txt", "old1\nold2\nold3\nk4\nk5\nZ-FIX\n");
    r.commit("fix: z edits line 6");
    r.git(&["merge", "-q", "--no-ff", "--no-commit", "member"]);
    let last = if keep_fix { "Z-FIX" } else { "k6" };
    r.write("shot.txt", &format!("new1\nnew2\nnew3\nk4\nk5\n{last}\nextra\n"));
    r.git(&["add", "shot.txt"]);
    r.git(&["commit", "-q", "-m", "Merge branch 'member'"]);
    r
}

#[test]
fn a_hand_edited_merge_that_drops_the_other_sides_one_line_fix_is_a_dropped_hunk() {
    let r = hand_merged(false);
    let (code, text) = r.check(&["HEAD", "--no-generators"]);
    assert_eq!(code, 5, "{text}");
    assert!(text.contains("[dropped-hunk] shot.txt") && text.contains("Z-FIX"), "{text}");
    // The answer is the usual one: a reason in the message.
    let r = hand_merged(false);
    r.git(&[
        "commit",
        "-q",
        "--amend",
        "-m",
        "Merge branch 'member'\n\nHunks-dropped: shot.txt: the fix is not wanted",
    ]);
    let (code, text) = r.check(&["HEAD", "--no-generators"]);
    assert_eq!(code, 0, "{text}");
}

#[test]
fn the_same_hand_edit_that_keeps_the_fix_is_clean() {
    // The control (ER-33): identical history, the train's line kept.
    let (code, text) = hand_merged(true).check(&["HEAD", "--no-generators"]);
    assert_eq!(code, 0, "{text}");
}

#[test]
fn a_one_line_change_that_is_merely_absent_and_not_undone_is_not_flagged() {
    // The train replaced k6 by Z-FIX; the resolution has neither k6 nor Z-FIX (a rewritten line): not the small-hunk rule's case.
    let r = hand_merged(true);
    r.write("shot.txt", "new1\nnew2\nnew3\nk4\nk5\nsomething else\nextra\n");
    r.git(&["commit", "-q", "-a", "--amend", "-m", "Merge branch 'member'"]);
    let (code, text) = r.check(&["HEAD", "--no-generators"]);
    assert_eq!(code, 0, "{text}");
}

#[test]
fn an_undone_indentation_only_change_is_not_a_dropped_hunk_and_a_real_one_line_fix_still_is() {
    // The train re-indented a line (whitespace only); the member appended a comment to it; the hand-made result keeps the base's
    // indentation. The one-line rule must not call that a lost fix (its excerpt, trimmed, would read like the base line).
    let build = |fixed: &str| {
        let r = Repo::new();
        r.write("f.rs", "fn a() {\n    let v = compute(1);\n    other();\n}\n");
        r.commit("base");
        r.git(&["checkout", "-q", "-b", "member"]);
        r.write("f.rs", "fn a() {\n    let v = compute(1); // m\n    other();\n}\n");
        r.commit("feat: member");
        r.git(&["checkout", "-q", "main"]);
        r.write("f.rs", &format!("fn a() {{\n{fixed}\n    other();\n}}\n"));
        r.commit("fix: main");
        r.git(&["merge", "-q", "-s", "ours", "--no-ff", "--no-commit", "member"]);
        r.write(
            "f.rs",
            "fn a() {\n    let v = compute(1);\n    let v = compute(1); // m\n    other();\n}\n",
        );
        r.git(&["add", "f.rs"]);
        r.git(&["commit", "-q", "-m", "Merge branch 'member'"]);
        r
    };
    // The control (ER-33): the same shape with a real change (not whitespace) is flagged.
    let (code, text) = build("    let v = compute(2);").check(&["HEAD", "--no-generators"]);
    assert_eq!(code, 5, "{text}");
    assert!(text.contains("[dropped-hunk] f.rs"), "{text}");
    // The whitespace-only change is not.
    let (code, text) = build("  let v = compute(1);").check(&["HEAD", "--no-generators"]);
    assert!(!text.contains("[dropped-hunk]"), "{text}");
    let _ = code;
}

/// A registry of two generators that check with `true`: one marked by the lockfile, one by the docs.
const TWO_GENERATORS: &str = r#"version = 1

[[generator]]
id = "lock-gen"
what = "the lockfile"
check = ["true"]
regenerate = "none: invented"
paths = ["crates/Cargo.lock"]
outputs = []
cost = "fast"

[[generator]]
id = "docs-gen"
what = "the docs"
check = ["true"]
regenerate = "none: invented"
paths = ["docs/**"]
outputs = []
cost = "fast"
"#;

/// `dev merge check HEAD` with the generator step on, its build folder outside the repository (as the tool requires).
fn check_with_generators(r: &Repo) -> (i32, String) {
    let builds = tempfile::tempdir().unwrap();
    let out = r
        .dev_cmd()
        .args(["merge", "check", "--root"])
        .arg(r.path())
        .arg("HEAD")
        .env("PADDOCK_DEV_TARGET_DIR", builds.path())
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

/// The train moved on (a lockfile change) after the member was cut; the member then changes `member_file` and is merged.
fn member_cut_from_an_old_base(member_file: &str) -> Repo {
    let r = Repo::new();
    r.write("docs/generators.toml", TWO_GENERATORS);
    r.write("crates/Cargo.lock", "1\n");
    r.write("docs/a.md", "a\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "member"]);
    r.write(member_file, "member\n");
    r.commit("docs: member");
    r.git(&["checkout", "-q", "main"]);
    r.write("crates/Cargo.lock", "2\n");
    r.commit("chore: the train moved on");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge member", "member"]);
    r
}

#[test]
fn a_member_cut_from_an_old_base_makes_due_only_what_it_changed_from_the_first_parent() {
    let r = member_cut_from_an_old_base("docs/adr.md");
    let (code, text) = check_with_generators(&r);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("gen check: 1 of 2 due: docs-gen"),
        "the lockfile change was the train's, not the member's: {text}"
    );
    assert!(!text.contains("lock-gen"), "{text}");
}

#[test]
fn a_member_that_changes_the_lockfile_makes_its_generator_due() {
    // The positive control (ER-33): the same history with a member that really changes the lockfile.
    let r = Repo::new();
    r.write("docs/generators.toml", TWO_GENERATORS);
    r.write("crates/Cargo.lock", "1\n");
    r.write("docs/a.md", "a\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "member"]);
    r.write("crates/Cargo.lock", "2\n");
    r.commit("chore: member lock");
    r.git(&["checkout", "-q", "main"]);
    r.write("other.txt", "b\n");
    r.commit("chore: the train moved on");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge member", "member"]);
    let (code, text) = check_with_generators(&r);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("gen check: 1 of 2 due: lock-gen"), "{text}");
}

/// A fast generator marked by the docs and a heavy one marked by the lockfile; the heavy one's check always fails, so a run of it
/// shows (a STALE finding) and a skipped one shows (exit 0): the stand-in for a build that costs minutes (ER-33: the control sees it).
const FAST_AND_HEAVY: &str = r#"version = 1

[[generator]]
id = "docs-gen"
what = "the docs"
check = ["true"]
regenerate = "none: invented"
paths = ["docs/**"]
outputs = []
cost = "fast"

[[generator]]
id = "heavy-gen"
what = "a workspace build"
check = ["false"]
regenerate = "none: invented"
paths = ["crates/Cargo.lock"]
outputs = []
cost = "heavy"
"#;

/// A member that changes `member_file`, merged into a train that moved on; the registry is [`FAST_AND_HEAVY`].
fn member_changing(member_file: &str) -> Repo {
    let r = Repo::new();
    r.write("docs/generators.toml", FAST_AND_HEAVY);
    r.write("crates/Cargo.lock", "1\n");
    r.write("docs/a.md", "a\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "member"]);
    r.write(member_file, "member\n");
    r.commit("chore: member");
    r.git(&["checkout", "-q", "main"]);
    r.write("other.txt", "b\n");
    r.commit("chore: the train moved on");
    r.git(&["merge", "-q", "--no-ff", "-m", "Merge member", "member"]);
    r
}

fn check_with_extra(r: &Repo, extra: &[&str]) -> (i32, String) {
    let builds = tempfile::tempdir().unwrap();
    let out = r
        .dev_cmd()
        .args(["merge", "check", "--root"])
        .arg(r.path())
        .arg("HEAD")
        .args(extra)
        .env("PADDOCK_DEV_TARGET_DIR", builds.path())
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

#[test]
fn a_merge_that_changes_only_a_heavy_generators_input_starts_no_generator_and_names_it_deferred() {
    let r = member_changing("crates/Cargo.lock");
    let (code, text) = check_with_extra(&r, &[]);
    assert_eq!(code, 0, "the heavy check (which always fails) must not have run: {text}");
    assert!(
        text.contains("deferred") && text.contains("heavy-gen") && text.contains("gen check --base origin/main"),
        "a skipped check says so and names the one that runs it, never silence (ER-33): {text}"
    );
    assert!(!text.contains("gen heavy-gen: running"), "{text}");
}

#[test]
fn the_flag_runs_the_heavy_generators_a_merge_made_due() {
    // The positive control: the same merge, with the heavy step asked for, starts the heavy check.
    let r = member_changing("crates/Cargo.lock");
    let (code, text) = check_with_extra(&r, &["--heavy-generators"]);
    // In this bare repository the heavy slot cannot be made (NOT MEASURED, exit 6); either way the check was started and is not a pass.
    assert!(matches!(code, 5 | 6), "the heavy check must have been started: {code} {text}");
    assert!(text.contains("gen heavy-gen") && !text.contains("deferred"), "{text}");
}

#[test]
fn a_fast_generator_still_runs_in_every_merge_check() {
    let r = member_changing("docs/adr.md");
    let (code, text) = check_with_extra(&r, &[]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("gen check: 1 of 2 due: docs-gen"), "{text}");
    assert!(
        text.contains("gen docs-gen: running") || text.contains("gen docs-gen: current"),
        "{text}"
    );
    assert!(!text.contains("deferred"), "nothing heavy was due: {text}");
}
