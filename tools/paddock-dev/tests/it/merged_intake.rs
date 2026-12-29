//! Work that a merge loses without a word, because one of its sides had undone it (roadmap 1868): `./dev merge check` of one merge, of
//! several, and of a range (`--range`, the push row) judge it by one function, `merge_check::merged_intake`. One fixture repository
//! (`paddock_testkit::git_fixture`, rule 102) holds every shape as a branch of its own; [`SHAPES`] says what each has to say, and the test
//! looks whether the work is really gone, so that "red" can't drift from what git did.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_testkit::TestCommand;
use paddock_testkit::git_fixture::{copy_tree, template};
use std::path::Path;

const ERROR: &str = "::error::merged-revert-intake";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = TestCommand::new("git")
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .arg("-c")
        .arg("commit.gpgsign=false")
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(d: &Path, file: &str, subject: &str) {
    std::fs::write(d.join(file), format!("{file}\n")).unwrap();
    git(d, &["add", "--all"]);
    git(d, &["commit", "-q", "-m", subject]);
}

/// Switches to a new branch `name` that starts at `from`.
fn start(d: &Path, name: &str, from: &str) {
    git(d, &["checkout", "-q", "-b", name, from]);
}

fn merge(d: &Path, what: &str, message: &str) {
    git(d, &["merge", "-q", "--no-ff", "-m", message, what]);
}

/// The message `./dev land` writes for its own merge of main (`main` is a full commit).
fn lands(main: &str, branch: &str) -> String {
    format!(
        "Merge origin/main ({}) into {branch}\n\nPaddock-Member: main\nPaddock-Sync-Sha: {main}",
        &main[..9]
    )
}

/// Main undid a merge that had landed, in the shape of a merge by hand (`main`) and of a landing (`l-main`); each other branch is a shape.
fn build(b: &Path, _: &Path) {
    git(b, &["init", "-q", "-b", "main"]);
    paddock_testkit::git_fixture::lf_only(b);
    commit(b, "base.txt", "base");
    git(b, &["tag", "base"]);
    start(b, "fix/x", "base");
    commit(b, "x.txt", "feat: x");
    git(b, &["checkout", "-q", "main"]);
    merge(b, "fix/x", "Merge branch 'fix/x'");
    git(b, &["tag", "m"]);
    git(b, &["revert", "-m", "1", "--no-edit", "m"]);
    git(b, &["tag", "r"]);
    commit(b, "other.txt", "feat: other");

    // The branch merged fix/x itself, and takes main's undo of it in.
    start(b, "pre", "base");
    commit(b, "topic.txt", "feat: topic");
    merge(b, "fix/x", "Merge branch 'fix/x'");
    start(b, "lost", "pre");
    merge(b, "main", "Merge main into lost");
    start(b, "reland", "lost");
    git(b, &["revert", "--no-edit", "r"]);
    // The work came back, and went again: what counts is how it ends.
    start(b, "reland-undone", "reland");
    git(b, &["revert", "--no-edit", "HEAD"]);
    start(b, "never", "base");
    commit(b, "topic.txt", "feat: topic");
    merge(b, "main", "Merge main into never");
    // The same, and the old branch is merged once more with something new: git brings only the new part.
    git(b, &["checkout", "-q", "fix/x"]);
    commit(b, "x2.txt", "feat: x again");
    start(b, "old-merged-again", "lost");
    merge(b, "fix/x", "Merge branch 'fix/x'");
    // The same, and the branch was made anew: its commits are new, so git brings all of it.
    start(b, "anew", "base");
    std::fs::write(b.join("x.txt"), "x made anew\n").unwrap();
    git(b, &["add", "--all"]);
    git(b, &["commit", "-q", "-m", "feat: x, made anew"]);
    start(b, "made-anew", "lost");
    merge(b, "anew", "Merge branch 'fix/x'");

    // The undone work is two files, and whoever takes main in puts both back in the merge itself, or only one.
    start(b, "two", "base");
    commit(b, "x.txt", "feat: two, x");
    commit(b, "y.txt", "feat: two, y");
    start(b, "t-main", "base");
    merge(b, "two", "Merge branch 'two'");
    git(b, &["revert", "-m", "1", "--no-edit", "HEAD"]);
    for (name, back) in [("by-hand", &["x.txt", "y.txt"][..]), ("half-by-hand", &["x.txt"])] {
        start(b, name, "two");
        commit(b, "topic.txt", "feat: topic");
        git(b, &["merge", "-q", "--no-ff", "--no-commit", "t-main"]);
        git(b, &[&["checkout", "two", "--"], back].concat());
        git(b, &["commit", "-q", "-m", &format!("Merge main into {name}")]);
    }

    // A branch merges a side branch, undoes that merge, and merges the side branch again, once and twice.
    start(b, "side", "base");
    commit(b, "x.txt", "feat: side");
    start(b, "again", "base");
    commit(b, "topic.txt", "feat: topic");
    git(b, &["tag", "again-from"]);
    merge(b, "side", "Merge side into again");
    git(b, &["revert", "-m", "1", "--no-edit", "HEAD"]);
    git(b, &["tag", "again-r"]);
    git(b, &["checkout", "-q", "side"]);
    commit(b, "side2.txt", "feat: side 2");
    git(b, &["checkout", "-q", "again"]);
    merge(b, "side", "Merge side into again");
    git(b, &["checkout", "-q", "side"]);
    commit(b, "side3.txt", "feat: side 3");
    start(b, "again-twice", "again");
    merge(b, "side", "Merge side into again-twice");
    start(b, "again-back", "again");
    git(b, &["revert", "--no-edit", "again-r"]);
    // A branch undoes its own merge of main, and takes main in later.
    start(b, "main-again", "base");
    commit(b, "topic.txt", "feat: topic");
    git(b, &["branch", "x-main", "fix/x"]);
    merge(b, "x-main", "Merge main into main-again");
    git(b, &["revert", "-m", "1", "--no-edit", "HEAD"]);
    git(b, &["checkout", "-q", "x-main"]);
    commit(b, "later.txt", "feat: later on main");
    git(b, &["checkout", "-q", "main-again"]);
    merge(b, "x-main", "Merge main into main-again");

    // A branch undoes on purpose what is on main, and takes main in: merged by hand, main going on from the undone merge.
    git(b, &["branch", "h-main", "m"]);
    start(b, "undo", "m");
    git(b, &["revert", "-m", "1", "--no-edit", "m"]);
    git(b, &["checkout", "-q", "h-main"]);
    commit(b, "h.txt", "feat: h");
    git(b, &["checkout", "-q", "undo"]);
    merge(b, "h-main", "Merge main into undo");
    // Another branch had the merge only from main, main undoes it, and the branch takes main in.
    start(b, "bystander", "m");
    commit(b, "topic.txt", "feat: topic");
    merge(b, "main", "Merge main into bystander");

    // `./dev land`: the merge is on the branch, with main as its second parent, and main then stands on it.
    start(b, "l-main", "base");
    commit(b, "l0.txt", "feat: l0");
    let l0 = git(b, &["rev-parse", "HEAD"]);
    start(b, "fix/l", "base");
    commit(b, "x.txt", "feat: l");
    git(b, &["tag", "l-own"]);
    merge(b, "l-main", &lands(&l0, "fix/l"));
    git(b, &["tag", "l-m"]);
    // Main goes on through a branch that started before.
    start(b, "fix/next", "base");
    commit(b, "next.txt", "feat: next");
    let lm = git(b, &["rev-parse", "l-m"]);
    merge(b, "l-m", &lands(&lm, "fix/next"));
    git(b, &["tag", "l-next"]);
    start(b, "l-undo", "l-m");
    git(b, &["revert", "-m", "2", "--no-edit", "l-m"]);
    git(b, &["tag", "l-r"]);
    let next = git(b, &["rev-parse", "l-next"]);
    start(b, "l-undo-takes-main", "l-undo");
    merge(b, "l-next", &lands(&next, "l-undo-takes-main"));
    // The undo is landed, main goes on with another landing, and the branch whose work it was takes main in.
    start(b, "l-later", "base");
    commit(b, "later2.txt", "feat: later");
    let undone = git(b, &["rev-parse", "l-undo"]);
    merge(b, "l-undo", &lands(&undone, "l-later"));
    start(b, "l-goes-on", "l-own");
    commit(b, "more.txt", "feat: more of l");
    let later = git(b, &["rev-parse", "l-later"]);
    merge(b, "l-later", &lands(&later, "l-goes-on"));
    start(b, "l-lands-again", "l-m");
    commit(b, "more.txt", "feat: more of l");
    merge(b, "l-later", &lands(&later, "l-lands-again"));

    // A plain commit that main took back.
    start(b, "p-main", "base");
    commit(b, "x.txt", "feat: plain");
    start(b, "plain", "p-main");
    commit(b, "topic.txt", "feat: topic");
    git(b, &["checkout", "-q", "p-main"]);
    git(b, &["revert", "--no-edit", "HEAD"]);
    git(b, &["checkout", "-q", "plain"]);
    merge(b, "p-main", "Merge main into plain");
    // A revert that names a commit which this clone doesn't have.
    start(b, "u-main", "base");
    commit(
        b,
        "u.txt",
        "Revert something\n\nThis reverts commit 1234567890123456789012345678901234567890.",
    );
    start(b, "unread", "base");
    commit(b, "topic.txt", "feat: topic");
    merge(b, "u-main", "Merge main into unread");
    git(b, &["checkout", "-q", "main"]);
}

fn repo() -> tempfile::TempDir {
    let t = template("merged-intake", include_str!("merged_intake.rs"), build);
    let d = tempfile::tempdir().unwrap();
    copy_tree(&t, d.path());
    d
}

/// The output of `merge check` with `args` on the checkout of `tip`, where `main` is what origin's main is, with its exit code.
fn check(d: &Path, main: &str, tip: &str, args: &[&str]) -> (i32, String) {
    git(d, &["update-ref", "refs/remotes/origin/main", main]);
    git(d, &["checkout", "-q", "--detach", tip]);
    let out = crate::dev_bin::command()
        .args(["merge", "check", "--no-generators", "--root"])
        .arg(d)
        .args(args)
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap(), text)
}

/// One shape: the branch, what origin's main is, the merges it adds, how many of them lose work, and whether `x.txt`, the work, is there.
struct Shape {
    tip: &'static str,
    main: &'static str,
    merges: &'static [&'static str],
    lost: usize,
    there: bool,
    why: &'static str,
}

const fn shape(
    tip: &'static str,
    main: &'static str,
    merges: &'static [&'static str],
    lost: usize,
    there: bool,
    why: &'static str,
) -> Shape {
    Shape {
        tip,
        main,
        merges,
        lost,
        there,
        why,
    }
}

const SHAPES: &[Shape] = &[
    shape(
        "lost",
        "main",
        &["pre", "lost"],
        1,
        false,
        "main undid what the branch had merged itself",
    ),
    shape("reland", "main", &["pre", "lost"], 0, true, "a later commit undid the undo"),
    shape(
        "reland-undone",
        "main",
        &["pre", "lost"],
        1,
        false,
        "the work came back and went again",
    ),
    shape("never", "main", &["never"], 0, false, "the branch never had the work"),
    shape(
        "old-merged-again",
        "main",
        &["lost", "old-merged-again"],
        2,
        false,
        "merging the old commits again brings nothing back",
    ),
    shape(
        "made-anew",
        "main",
        &["lost", "made-anew"],
        0,
        true,
        "the branch was made anew, so its merge brings the work",
    ),
    shape(
        "by-hand",
        "t-main",
        &["by-hand"],
        0,
        true,
        "whoever made the merge put all of the work back in it",
    ),
    shape(
        "half-by-hand",
        "t-main",
        &["half-by-hand"],
        1,
        true,
        "only one of the two files was put back",
    ),
    shape("again", "base", &["again"], 1, false, "undone here and merged again"),
    shape(
        "again-twice",
        "base",
        &["again", "again-twice"],
        2,
        false,
        "undone here and merged again twice",
    ),
    shape(
        "again-back",
        "base",
        &["again"],
        0,
        true,
        "undone here, merged again, and the undo undone",
    ),
    shape(
        "main-again",
        "x-main",
        &["main-again"],
        1,
        false,
        "the branch undid its merge of main, and takes main in again",
    ),
    shape("undo", "h-main", &["undo"], 0, false, "meant: the branch undoes what is on main"),
    shape(
        "l-undo-takes-main",
        "l-next",
        &["l-undo-takes-main"],
        0,
        false,
        "meant: the branch undoes a landing, and main went on elsewhere",
    ),
    shape(
        "bystander",
        "main",
        &["bystander"],
        1,
        false,
        "known: nothing tells it from the branch whose work it is",
    ),
    shape(
        "l-goes-on",
        "l-later",
        &["l-goes-on"],
        1,
        false,
        "main undid a landing, and its branch goes on from its own commit",
    ),
    shape(
        "l-lands-again",
        "l-later",
        &["l-lands-again"],
        1,
        false,
        "main undid a landing, and its branch goes on from the landing",
    ),
    shape(
        "plain",
        "p-main",
        &["plain"],
        0,
        false,
        "known: a plain commit that was taken back is not seen",
    ),
];

/// One merge, several and a range give the same answer for every shape, and red means that the work is gone.
#[test]
fn every_way_to_ask_gives_the_same_answer_for_every_shape() {
    let d = repo();
    let mut wrong = Vec::new();
    for s in SHAPES {
        let mut ask = |form: &str, args: &[&str], lost: usize| {
            let (code, text) = check(d.path(), s.main, s.tip, args);
            let said = text.matches(ERROR).count();
            let want = if lost > 0 { 5 } else { 0 };
            if (code, said) != (want, lost) {
                wrong.push(format!(
                    "{} ({}), {form}: exit {code}, {said} lost, not {lost}:\n{text}",
                    s.tip, s.why
                ));
            }
        };
        ask("range", &["--range", &format!("{}..{}", s.main, s.tip)], s.lost);
        let twice: Vec<&str> = s.merges.iter().copied().chain(["pre"]).collect();
        ask("several", &twice, s.lost);
        for m in s.merges {
            let one = usize::from(s.lost > 0 && !(*m == "pre" && s.tip != "pre"));
            // The block on an old base asks about something else, and would answer first.
            ask("one", &[m, "--old-base-anyway", "another question"], one);
        }
        let there = d.path().join("x.txt").try_exists().unwrap();
        if there != s.there {
            wrong.push(format!("{} ({}): x.txt there: {there}", s.tip, s.why));
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// The refusal names the merge, the undo and what it undid.
#[test]
fn a_refusal_names_the_merge_the_undo_and_what_it_undid() {
    let d = repo();
    let (code, text) = check(d.path(), "main", "lost", &["lost"]);
    assert_eq!(code, 5, "{text}");
    let line = text.lines().find(|l| l.contains(ERROR)).unwrap();
    for rev in ["lost", "r", "m"] {
        let id = git(d.path(), &["rev-parse", "--short=9", rev]);
        assert!(line.contains(&id), "names {rev} {id}: {line}");
    }
}

/// The commands between backquotes in the refusal of `tip`, with its placeholders filled in.
fn way_out(d: &Path, main: &str, tip: &str) -> Vec<Vec<String>> {
    let (code, text) = check(d, main, tip, &[tip]);
    assert_eq!(code, 5, "{text}");
    let line = text.lines().find(|l| l.contains(ERROR)).unwrap();
    let commands: Vec<Vec<String>> = line
        .split('`')
        .skip(1)
        .step_by(2)
        .filter_map(|c| c.strip_prefix("git "))
        .map(|c| {
            let c = c.replace("<new-name>", &format!("{tip}-new")).replace("<why>", "it is meant");
            let mut words = Vec::new();
            for (i, part) in c.split('"').enumerate() {
                if i % 2 == 1 {
                    words.push(part.to_string());
                } else {
                    words.extend(part.split_whitespace().map(str::to_string));
                }
            }
            words
        })
        .collect();
    assert_eq!(commands.len(), 3, "keep it; or go back and merge again: {line}");
    commands
}

fn follow(d: &Path, command: &[String]) {
    git(d, &command.iter().map(String::as_str).collect::<Vec<_>>());
}

const RED: [(&str, &str); 5] = [
    ("main", "lost"),
    ("main", "bystander"),
    ("base", "again"),
    ("x-main", "main-again"),
    ("l-later", "l-goes-on"),
];

/// The way to keep the work, as the refusal prints it: the work is there again, and every way to ask lets the branch go on.
#[test]
fn the_named_way_to_keep_the_work_brings_it_back() {
    for (main, tip) in RED {
        let d = repo();
        let keep = &way_out(d.path(), main, tip)[0];
        follow(d.path(), keep);
        assert!(d.path().join("x.txt").try_exists().unwrap(), "{tip}: the work is back");
        let head = git(d.path(), &["rev-parse", "HEAD"]);
        let (code, text) = check(d.path(), main, &head, &["--range", &format!("{main}..{head}")]);
        assert_eq!(code, 0, "{tip}: {text}");
        let (code, text) = check(d.path(), main, &head, &[tip]);
        assert_eq!(code, 0, "{tip}: {text}");
    }
}

/// The way to say "meant", as the refusal prints it: the merge is made again with the reason, and passes. When main goes on afterwards,
/// the next merge of it, which `./dev land` makes and can't give a reason, passes too: both sides hold the undo by then.
#[test]
fn the_named_way_to_say_that_it_is_meant_lets_the_branch_land() {
    for (main, tip) in RED {
        let d = repo();
        let d = d.path();
        let steps = way_out(d, main, tip);
        follow(d, &steps[1]);
        follow(d, &steps[2]);
        let head = git(d, &["rev-parse", "HEAD"]);
        let (code, text) = check(d, main, &head, &["--range", &format!("{main}..{head}")]);
        assert_eq!(code, 0, "{tip}: {text}");
        let (code, text) = check(d, main, &head, &[&head]);
        assert_eq!(code, 0, "{tip}: {text}");
        git(d, &["checkout", "-q", "--detach", main]);
        commit(d, "newer.txt", "feat: newer on main");
        let newer = git(d, &["rev-parse", "HEAD"]);
        git(d, &["checkout", "-q", "--detach", &head]);
        merge(d, &newer, &lands(&newer, tip));
        let head = git(d, &["rev-parse", "HEAD"]);
        let (code, text) = check(d, &newer, &head, &["--range", &format!("{newer}..{head}")]);
        assert_eq!(code, 0, "{tip}, after main went on: {text}");
    }
}

/// An undo whose commit this clone doesn't have is NOT MEASURED in every way to ask, never a pass (ER-33).
#[test]
fn an_undo_that_cannot_be_read_is_not_measured() {
    let d = repo();
    for args in [&["unread"][..], &["unread", "pre"], &["--range", "u-main..unread"]] {
        let (code, text) = check(d.path(), "u-main", "unread", args);
        assert_eq!(code, 6, "{args:?}: {text}");
        assert!(text.contains("::error::merged-revert-intake NOT MEASURED"), "{args:?}: {text}");
    }
}

/// Whether an undo is meant can hang on what is on main: without origin's main the answer is not known, never "meant".
#[test]
fn without_origins_main_an_undo_is_not_taken_for_meant() {
    let d = repo();
    let d = d.path();
    git(d, &["checkout", "-q", "--detach", "undo"]);
    let out = crate::dev_bin::command()
        .args(["merge", "check", "--no-generators", "undo", "--root"])
        .arg(d)
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(6), "{text}");
    assert!(text.contains("origin/main cannot be read"), "{text}");
}

/// A branch that isn't merged yet: the same question, before the merge exists.
#[test]
fn a_branch_is_asked_before_it_is_merged_too() {
    let d = repo();
    git(d.path(), &["tag", "before", "again^1"]);
    for (main, target, branch, want) in [
        ("base", "before", "side", 5),
        ("h-main", "h-main", "undo^1", 0),
        ("main", "main", "pre", 5),
        ("main", "main", "never", 0),
    ] {
        let (code, text) = check(d.path(), main, target, &["--branch", branch, "--target", target]);
        assert_eq!(code, want, "{branch} into {target}: {text}");
    }
}

/// The merge that a trial makes is judged like every other: a refusal, or an answer that isn't known, stops the trial.
#[test]
fn the_check_of_a_tools_own_merge_refuses_lost_work_too() {
    let d = repo();
    let d = d.path();
    git(d, &["update-ref", "refs/remotes/origin/main", "base"]);
    let ask = |merge: &str| paddock_dev::merge_check::check_synthetic(d, merge);
    let refused = ask("again").unwrap_err();
    assert!(refused.contains(ERROR), "{refused}");
    let not_known = ask("unread").unwrap_err();
    assert!(not_known.contains("NOT MEASURED"), "{not_known}");
    ask("made-anew").unwrap();
}

/// A range with no merge of its own says so out loud.
#[test]
fn a_range_without_a_merge_says_that_nothing_was_read() {
    let d = repo();
    let (code, text) = check(d.path(), "base", "fix/x", &["--range", "base..fix/x"]);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("::error::") && text.contains("nothing to read"), "{text}");
}

/// A text that is no range is NOT MEASURED, never a pass (ER-33).
#[test]
fn a_range_that_is_not_a_range_is_not_measured() {
    let d = repo();
    let (code, text) = check(d.path(), "main", "lost", &["--range", "lost"]);
    assert_eq!(code, 6, "{text}");
}
