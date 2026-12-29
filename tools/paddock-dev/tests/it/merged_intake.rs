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

/// `w.txt`: thirty numbered lines, with some of them changed.
fn numbered(d: &Path, changed: &[(usize, &str)], subject: &str) {
    let line = |n: usize| {
        changed
            .iter()
            .find(|(at, _)| *at == n)
            .map_or(n.to_string(), |(_, text)| text.to_string())
    };
    let text: String = (1..=30).map(|n| format!("line {}\n", line(n))).collect();
    std::fs::write(d.join("w.txt"), text).unwrap();
    git(d, &["add", "--all"]);
    git(d, &["commit", "-q", "-m", subject]);
}

/// Takes `what` in and commits what `by_hand` makes of the files, whether git found a conflict or not.
fn merge_by_hand(d: &Path, what: &str, message: &str, by_hand: impl Fn(&Path)) {
    let out = TestCommand::new("git")
        .current_dir(d)
        .args(["merge", "--no-ff", "--no-commit", what])
        .output()
        .unwrap();
    assert!(matches!(out.status.code(), Some(0 | 1)), "{}", String::from_utf8_lossy(&out.stderr));
    by_hand(d);
    git(d, &["add", "--all"]);
    git(d, &["commit", "-q", "-m", message]);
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
    // The work came back, and the branch goes on and takes its file away itself.
    start(b, "reland-changed", "reland");
    git(b, &["rm", "-q", "x.txt"]);
    git(b, &["commit", "-q", "-m", "feat: x goes, on purpose"]);
    // A side branch undoes the merge, and the branch that made it takes the side branch in.
    start(b, "off", "pre");
    git(b, &["revert", "-m", "1", "--no-edit", "HEAD"]);
    start(b, "takes-off", "pre");
    commit(b, "more.txt", "feat: more");
    merge(b, "off", "Merge off into takes-off");
    start(b, "never", "base");
    commit(b, "topic.txt", "feat: topic");
    merge(b, "main", "Merge main into never");
    // The branch that lost the work goes on without it.
    start(b, "went-on", "lost");
    commit(b, "on.txt", "feat: on");
    // The same, and the old branch is merged once more with something new: git brings only the new part.
    git(b, &["checkout", "-q", "fix/x"]);
    commit(b, "x2.txt", "feat: x again");
    start(b, "old-merged-again", "lost");
    merge(b, "fix/x", "Merge branch 'fix/x'");
    // The same, and the branch was made anew: its commits are new, so git brings all of it.
    start(b, "anew", "base");
    commit(b, "x.txt", "feat: x, made anew");
    start(b, "made-anew", "lost");
    merge(b, "anew", "Merge branch 'any name'");
    // Another branch of the same name brings something else.
    start(b, "namesake", "base");
    commit(b, "z.txt", "feat: z");
    start(b, "same-name", "lost");
    merge(b, "namesake", "Merge branch 'fix/x'");
    // Main undid the merge twice, and the branch takes back one of the undos.
    start(b, "hot", "m");
    commit(b, "hot.txt", "feat: hot");
    git(b, &["cherry-pick", "r"]);
    git(b, &["tag", "r2"]);
    start(b, "twice-main", "main");
    merge(b, "hot", "Merge branch 'hot'");
    start(b, "twice", "pre");
    merge(b, "twice-main", "Merge main into twice");
    for (name, undo) in [("twice-first", "r"), ("twice-second", "r2")] {
        start(b, name, "twice");
        git(b, &["revert", "--no-edit", undo]);
    }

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

    // The work is one line of a long file. Main undid it and changed the file elsewhere, and so did the branch.
    start(b, "w-base", "base");
    numbered(b, &[], "feat: w");
    start(b, "w-fix", "w-base");
    numbered(b, &[(3, "WORK")], "feat: work");
    start(b, "w-main", "w-base");
    merge(b, "w-fix", "Merge branch 'w-fix'");
    git(b, &["revert", "-m", "1", "--no-edit", "HEAD"]);
    numbered(b, &[(25, "main")], "feat: main's line");
    start(b, "same-file", "w-fix");
    numbered(b, &[(3, "WORK"), (14, "topic")], "feat: the branch's line");
    merge(b, "w-main", "Merge main into same-file");
    start(b, "line-added", "w-fix");
    commit(b, "topic.txt", "feat: topic");
    let and = |more: &'static str| {
        move |d: &Path| {
            let text = std::fs::read_to_string(d.join("w.txt")).unwrap();
            std::fs::write(d.join("w.txt"), text + more).unwrap();
        }
    };
    merge_by_hand(b, "w-main", "Merge main into line-added", and("more\n"));
    // Both changed line 25: whoever solves that conflict keeps both, and line 3 is gone, put back, or put back beside the
    // line that it had replaced.
    for (name, third) in [("conflict-lost", "3"), ("conflict-kept", "WORK"), ("conflict-both", "WORK\nline 3")] {
        start(b, name, "w-fix");
        numbered(b, &[(3, "WORK"), (25, "topic")], "feat: the branch's line 25");
        merge_by_hand(
            b,
            "w-main",
            &format!("Merge main into {name}\n\nHunks-dropped: w.txt: {name}"),
            |d| {
                let text: String = (1..=30)
                    .map(|n| match n {
                        3 => format!("line {third}\n"),
                        25 => "line topic\nline main\n".to_string(),
                        n => format!("line {n}\n"),
                    })
                    .collect();
                std::fs::write(d.join("w.txt"), text).unwrap();
            },
        );
    }
    // The work stays, and its file gets another name.
    for (name, text) in [("renamed-kept", "WORK"), ("renamed-lost", "3")] {
        start(b, name, "w-fix");
        commit(b, "topic.txt", "feat: topic");
        let said = format!("Merge main into {name}\n\nHunks-dropped: w.txt: {name}\nReverted: moved.txt: {name}");
        merge_by_hand(b, "w-main", &said, |d| {
            std::fs::remove_file(d.join("w.txt")).unwrap();
            let changed = |n: usize| match n {
                3 => text.to_string(),
                25 => "main".to_string(),
                n => n.to_string(),
            };
            let all: String = (1..=30).map(|n| format!("line {}\n", changed(n))).collect();
            std::fs::write(d.join("moved.txt"), all).unwrap();
        });
    }
    // The same, and whoever renames the file edits the next line too, so git conflicts there.
    start(b, "renamed-edited", "w-fix");
    commit(b, "topic.txt", "feat: topic");
    let said = "Merge main into renamed-edited\n\nHunks-dropped: w.txt: it moved\nReverted: moved.txt: it moved";
    merge_by_hand(b, "w-main", said, |d| {
        std::fs::remove_file(d.join("w.txt")).unwrap();
        let changed = |n: usize| match n {
            3 => "WORK".to_string(),
            4 => "near".to_string(),
            25 => "main".to_string(),
            n => n.to_string(),
        };
        let all: String = (1..=30).map(|n| format!("line {}\n", changed(n))).collect();
        std::fs::write(d.join("moved.txt"), all).unwrap();
    });
    // The work is that a file goes. Main took that back, and goes on with the file.
    start(b, "gone-base", "base");
    numbered(b, &[], "feat: w");
    start(b, "gone-fix", "gone-base");
    git(b, &["rm", "-q", "w.txt"]);
    git(b, &["commit", "-q", "-m", "feat: w goes"]);
    start(b, "gone-main", "gone-base");
    merge(b, "gone-fix", "Merge branch 'gone-fix'");
    git(b, &["revert", "-m", "1", "--no-edit", "HEAD"]);
    numbered(b, &[(9, "main")], "feat: main goes on with w");
    start(b, "file-is-back", "gone-fix");
    commit(b, "topic.txt", "feat: topic");
    merge(b, "gone-main", "Merge main into file-is-back");
    // The work is a line in one function. Main undid it, and puts the same line into another one.
    let guarded = |d: &Path, a: &str, b: &str| {
        let text = format!(
            "fn a() {{\n{a}    let one = first();\n    use_it(one);\n}}\n\nfn b() {{\n    let two = second();\n{b}    use_it(two);\n}}\n"
        );
        std::fs::write(d.join("guard.rs"), text).unwrap();
        git(d, &["add", "--all"]);
    };
    let check_rights = "    check_rights()?;\n";
    start(b, "g-base", "base");
    guarded(b, "", "");
    git(b, &["commit", "-q", "-m", "feat: a and b"]);
    start(b, "g-fix", "g-base");
    guarded(b, check_rights, "");
    git(b, &["commit", "-q", "-m", "feat: a checks"]);
    start(b, "g-main", "g-base");
    merge(b, "g-fix", "Merge branch 'g-fix'");
    git(b, &["revert", "-m", "1", "--no-edit", "HEAD"]);
    guarded(b, "", check_rights);
    git(b, &["commit", "-q", "-m", "feat: b checks"]);
    start(b, "other-place", "g-fix");
    commit(b, "topic.txt", "feat: topic");
    merge(b, "g-main", "Merge main into other-place");
    // The work is a line and the right to start the file. Main undid it, and whoever takes main in puts only the line back.
    start(b, "mode-base", "base");
    commit(b, "tool.sh", "feat: a tool");
    start(b, "mode-fix", "mode-base");
    std::fs::write(b.join("tool.sh"), "tool.sh\nrun it\n").unwrap();
    git(b, &["add", "--all"]);
    git(b, &["update-index", "--chmod=+x", "tool.sh"]);
    git(b, &["commit", "-q", "-m", "feat: the tool runs"]);
    git(b, &["reset", "-q", "--hard"]);
    start(b, "mode-main", "mode-base");
    merge(b, "mode-fix", "Merge branch 'mode-fix'");
    git(b, &["revert", "-m", "1", "--no-edit", "HEAD"]);
    start(b, "mode-lost", "mode-fix");
    commit(b, "topic.txt", "feat: topic");
    merge_by_hand(b, "mode-main", "Merge main into mode-lost", |d| {
        std::fs::write(d.join("tool.sh"), "tool.sh\nrun it\n").unwrap();
    });
    // The work is a file with no line to count. Main undid it, and goes on with the file.
    let picture = |d: &Path, bytes: &[u8], subject: &str| {
        std::fs::write(d.join("dot.bin"), bytes).unwrap();
        git(d, &["add", "--all"]);
        git(d, &["commit", "-q", "-m", subject]);
    };
    start(b, "bin-base", "base");
    picture(b, &[0, 1, 2], "feat: a picture");
    start(b, "bin-fix", "bin-base");
    picture(b, &[0, 1, 3], "feat: a better picture");
    start(b, "bin-main", "bin-base");
    merge(b, "bin-fix", "Merge branch 'bin-fix'");
    git(b, &["revert", "-m", "1", "--no-edit", "HEAD"]);
    picture(b, &[0, 4, 2], "feat: main's picture");
    start(b, "no-line-to-count", "bin-fix");
    commit(b, "topic.txt", "feat: topic");
    merge(b, "bin-main", "Merge main into no-line-to-count");
    // Main undid two merges that the branch had made itself.
    start(b, "both-main", "main");
    merge(b, "w-main", "Merge branch 'w'");
    start(b, "both", "pre");
    merge(b, "w-fix", "Merge branch 'w-fix'");
    merge(b, "both-main", "Merge main into both");
    // The work is that a line goes, and that a file goes.
    start(b, "w-less", "w-base");
    git(b, &["rm", "-q", "base.txt"]);
    let without: String = (1..=30).filter(|n| *n != 3).map(|n| format!("line {n}\n")).collect();
    std::fs::write(b.join("w.txt"), without).unwrap();
    git(b, &["add", "--all"]);
    git(b, &["commit", "-q", "-m", "feat: less"]);
    start(b, "less-main", "w-base");
    merge(b, "w-less", "Merge branch 'w-less'");
    git(b, &["revert", "-m", "1", "--no-edit", "HEAD"]);
    start(b, "less", "w-less");
    commit(b, "topic.txt", "feat: topic");
    merge(b, "less-main", "Merge main into less");

    // An item branch, and a side branch of it: the side branch undoes a landing on purpose, or goes on from a landing that main undid.
    start(b, "item-main", "m");
    commit(b, "i.txt", "feat: item");
    start(b, "part", "m");
    git(b, &["revert", "-m", "1", "--no-edit", "m"]);
    start(b, "item-undoes", "item-main");
    merge(b, "part", "Merge part into item-undoes");
    start(b, "goes-on", "m");
    commit(b, "more.txt", "feat: more");
    start(b, "item-loses", "main");
    commit(b, "i.txt", "feat: item");
    merge(b, "goes-on", "Merge goes-on into item-loses");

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
    // `./dev land` prepares the undo behind another landing, which main doesn't have yet.
    start(b, "l-prepared", "l-undo");
    merge(b, "l-next", &lands(&next, "l-prepared"));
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
    stand(d, main, tip);
    ask(d, args)
}

/// Checks `tip` out, and says that origin's main is `main`.
fn stand(d: &Path, main: &str, tip: &str) {
    git(d, &["update-ref", "refs/remotes/origin/main", main]);
    git(d, &["checkout", "-q", "--detach", tip]);
}

/// [`check`] where the repository stands.
fn ask(d: &Path, args: &[&str]) -> (i32, String) {
    let out = crate::dev_bin::command()
        .args(["merge", "check", "--no-generators", "--root"])
        .arg(d)
        .args(args)
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap(), text)
}

/// One shape: the branch, what origin's main is, the merges it adds, how many of them lose work, and whether the work (`x.txt`, or a line
/// `WORK`) is there.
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
    shape(
        "reland-changed",
        "main",
        &["pre", "lost"],
        0,
        false,
        "the undo was undone, and what the branch does with the work afterwards is its own",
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
        &["lost"],
        0,
        true,
        "the branch was made anew, so its merge brings the work",
    ),
    shape(
        "same-name",
        "main",
        &["lost"],
        1,
        false,
        "a branch of the same name brought something else",
    ),
    shape("twice", "twice-main", &["twice"], 1, false, "main undid it twice"),
    shape(
        "twice-first",
        "twice-main",
        &["twice"],
        0,
        true,
        "one of two equal undos is taken back",
    ),
    shape(
        "twice-second",
        "twice-main",
        &["twice"],
        0,
        true,
        "the other of two equal undos is taken back",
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
    shape(
        "same-file",
        "w-main",
        &["same-file"],
        1,
        false,
        "both sides changed the file elsewhere, and git merged it",
    ),
    shape(
        "conflict-both",
        "w-main",
        &["conflict-both"],
        1,
        true,
        "the line was put back, and the one that it had replaced is there too",
    ),
    shape(
        "renamed-edited",
        "w-main",
        &["renamed-edited"],
        0,
        true,
        "the work stays under another name, next to an edited line",
    ),
    shape(
        "file-is-back",
        "gone-main",
        &["file-is-back"],
        1,
        false,
        "the work was that a file goes, and main goes on with the file",
    ),
    shape(
        "other-place",
        "g-main",
        &["other-place"],
        1,
        false,
        "main puts the same line at another place of the file",
    ),
    shape(
        "mode-lost",
        "mode-main",
        &["mode-lost"],
        1,
        false,
        "the line was put back, the right to start the file was not",
    ),
    shape(
        "line-added",
        "w-main",
        &["line-added"],
        1,
        false,
        "whoever made the merge added a line elsewhere in the file",
    ),
    shape(
        "conflict-lost",
        "w-main",
        &["conflict-lost"],
        1,
        false,
        "a conflict elsewhere in the file was solved",
    ),
    shape(
        "conflict-kept",
        "w-main",
        &["conflict-kept"],
        0,
        true,
        "a conflict elsewhere in the file was solved, and the work put back",
    ),
    shape(
        "renamed-kept",
        "w-main",
        &["renamed-kept"],
        0,
        true,
        "the work was put back in a file of another name",
    ),
    shape(
        "renamed-lost",
        "w-main",
        &["renamed-lost"],
        1,
        false,
        "the file got another name, without the work",
    ),
    shape(
        "no-line-to-count",
        "bin-main",
        &["no-line-to-count"],
        1,
        false,
        "a binary file: git conflicts, and there is no line to count",
    ),
    shape(
        "less",
        "less-main",
        &["less"],
        1,
        false,
        "the work took a line and a file out, and both are back",
    ),
    shape(
        "item-undoes",
        "m",
        &["item-undoes"],
        0,
        false,
        "meant: a side branch undoes a landing that main still has",
    ),
    shape(
        "item-loses",
        "main",
        &["item-loses"],
        1,
        false,
        "a side branch goes on from a landing that main undid",
    ),
    shape(
        "l-prepared",
        "l-m",
        &["l-prepared"],
        0,
        false,
        "meant: prepared behind a landing that main doesn't have yet",
    ),
    shape(
        "takes-off",
        "base",
        &["pre", "takes-off"],
        1,
        false,
        "known: a side branch undid what this branch had merged, on purpose or not",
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
    // Each group has a copy of the repository, because a shape is checked out: every fourth shape, so that the slow ones are spread.
    const GROUPS: usize = 4;
    let wrong: Vec<String> = std::thread::scope(|scope| {
        let groups: Vec<_> = (0..GROUPS)
            .map(|g| {
                scope.spawn(move || {
                    let d = repo();
                    let shapes = SHAPES.iter().skip(g).step_by(GROUPS);
                    shapes.flat_map(|s| wrong_answers(d.path(), s)).collect::<Vec<_>>()
                })
            })
            .collect();
        groups.into_iter().flat_map(|g| g.join().unwrap()).collect()
    });
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// Asks for `s` in every way, and gives the answers that are not the ones it has to give.
fn wrong_answers(d: &Path, s: &Shape) -> Vec<String> {
    stand(d, s.main, s.tip);
    let mut wrong = Vec::new();
    let mut asked = |form: &str, args: &[&str], lost: usize| {
        let (code, text) = ask(d, args);
        let said = text.matches(ERROR).count();
        let want = if lost > 0 { 5 } else { 0 };
        if (code, said) != (want, lost) {
            wrong.push(format!(
                "{} ({}), {form}: exit {code}, {said} lost, not {lost}:\n{text}",
                s.tip, s.why
            ));
        }
    };
    asked("range", &["--range", &format!("{}..{}", s.main, s.tip)], s.lost);
    let twice: Vec<&str> = s.merges.iter().copied().chain(["pre"]).collect();
    asked("several", &twice, s.lost);
    for m in s.merges {
        let one = usize::from(s.lost > 0 && !(*m == "pre" && s.tip != "pre"));
        asked("one", &[m], one);
    }
    let work_in = |f: &str| std::fs::read_to_string(d.join(f)).is_ok_and(|text| text.contains("WORK"));
    let there = d.join("x.txt").try_exists().unwrap() || work_in("w.txt") || work_in("moved.txt");
    if there != s.there {
        wrong.push(format!("{} ({}): the work is there: {there}", s.tip, s.why));
    }
    wrong
}

/// An undo that was meant before it landed is still meant when somebody asks for its merge afterwards: main has the undo then, but it also has
/// what the undo was merged with.
#[test]
fn an_undo_that_landed_is_still_meant_when_its_merge_is_asked_again() {
    let d = repo();
    for main in ["l-next", "l-undo-takes-main"] {
        let (code, text) = check(d.path(), main, "l-undo-takes-main", &["l-undo-takes-main"]);
        assert_eq!(code, 0, "main is {main}: {text}");
    }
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

/// The `git` commands between backquotes in the line of `text` that refuses, with their placeholders filled in.
fn commands(text: &str) -> Vec<Vec<String>> {
    let line = text
        .lines()
        .find(|l| l.contains(ERROR))
        .unwrap_or_else(|| panic!("no refusal: {text}"));
    line.split('`')
        .skip(1)
        .step_by(2)
        .filter_map(|c| c.strip_prefix("git "))
        .map(|c| {
            let c = c.replace("<new-name>", "new").replace("<why>", "it is meant");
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
        .collect()
}

fn follow(d: &Path, commands: &[Vec<String>]) {
    for command in commands {
        git(d, &command.iter().map(String::as_str).collect::<Vec<_>>());
    }
}

/// A refusal's commands: keep the work on a branch that has the merge; make the merge first and keep it; or make it with the reason.
struct Ways {
    keep: Vec<Vec<String>>,
    make: Vec<Vec<String>>,
    accept: Vec<Vec<String>>,
}

fn ways(text: &str) -> Ways {
    let all = commands(text);
    let [keep, stand, make, stand_too, accept] = &all[..] else {
        panic!("five commands, not {all:?}: {text}");
    };
    Ways {
        keep: vec![keep.clone()],
        make: vec![stand.clone(), make.clone(), keep.clone()],
        accept: vec![stand_too.clone(), accept.clone()],
    }
}

/// Every form in which work is refused: what origin's main is, the branch, and how it was asked.
const RED: [(&str, &str, &[&str]); 9] = [
    ("main", "lost", &["lost"]),
    ("main", "bystander", &["bystander"]),
    ("base", "again", &["again"]),
    ("x-main", "main-again", &["main-again"]),
    ("l-later", "l-goes-on", &["l-goes-on"]),
    ("main", "item-loses", &["item-loses"]),
    ("w-main", "conflict-lost", &["conflict-lost"]),
    // Not merged yet, the branch into main as a trial asks it, and main into the branch as `./dev land` merges.
    ("main", "goes-on", &["--branch", "goes-on", "--target", "main"]),
    ("main", "goes-on", &["--branch", "main", "--target", "goes-on"]),
];

/// Every form lets the branch at `HEAD` go on: its range, main into it, and it into main.
fn goes_on(d: &Path, main: &str, what: &str) {
    let head = git(d, &["rev-parse", "HEAD"]);
    for args in [
        vec!["--range".to_string(), format!("{main}..{head}")],
        ["--branch", main, "--target", &head].map(String::from).to_vec(),
        ["--branch", &head, "--target", main].map(String::from).to_vec(),
    ] {
        let (code, text) = check(d, main, &head, &args.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(code, 0, "{what}, {args:?}: {text}");
    }
}

/// The way to keep the work, as each refusal prints it: the work is there again, and every way to ask lets the branch go on.
#[test]
fn the_named_way_to_keep_the_work_brings_it_back() {
    let there = |d: &Path| {
        d.join("x.txt").try_exists().unwrap() || std::fs::read_to_string(d.join("w.txt")).is_ok_and(|text| text.contains("WORK"))
    };
    for (main, tip, ask) in RED {
        let d = repo();
        let d = d.path();
        let (code, text) = check(d, main, tip, ask);
        assert_eq!(code, 5, "{ask:?}: {text}");
        let ways = ways(&text);
        // Making the merge again meets the same conflict, which whoever does it solves again.
        if tip != "conflict-lost" {
            follow(d, &ways.make);
            assert!(there(d), "{ask:?}: the work is back");
            goes_on(d, main, &format!("{ask:?}, made first"));
        }
        if ask == [tip] {
            git(d, &["checkout", "-q", "--detach", tip]);
            follow(d, &ways.keep);
            assert!(there(d), "{ask:?}: the work is back");
            goes_on(d, main, &format!("{ask:?}, kept"));
            let head = git(d, &["rev-parse", "HEAD"]);
            let (code, text) = check(d, main, &head, &[tip]);
            assert_eq!(code, 0, "{tip}: {text}");
        }
    }
}

/// The way to say "meant", as each refusal prints it: the merge is made with the reason, and passes. When main goes on afterwards, the next
/// merge of it, which `./dev land` makes and can't give a reason, passes too: both sides hold the undo by then.
#[test]
fn the_named_way_to_say_that_it_is_meant_lets_the_branch_land() {
    for (main, tip, ask) in RED.into_iter().filter(|(_, tip, _)| *tip != "conflict-lost") {
        let d = repo();
        let d = d.path();
        let (code, text) = check(d, main, tip, ask);
        assert_eq!(code, 5, "{ask:?}: {text}");
        follow(d, &ways(&text).accept);
        let head = git(d, &["rev-parse", "HEAD"]);
        let (code, text) = check(d, main, &head, &[&head]);
        assert_eq!(code, 0, "{ask:?}: {text}");
        goes_on(d, main, &format!("{ask:?}"));
        git(d, &["checkout", "-q", "--detach", main]);
        commit(d, "newer.txt", "feat: newer on main");
        let newer = git(d, &["rev-parse", "HEAD"]);
        git(d, &["checkout", "-q", "--detach", &head]);
        merge(d, &newer, &lands(&newer, tip));
        goes_on(d, &newer, &format!("{ask:?}, after main went on"));
    }
}

/// A merge that takes in two undos is refused for both, and each refusal's way to make it again gives a reason for both.
#[test]
fn a_merge_that_takes_in_two_undos_is_made_again_once() {
    let d = repo();
    let d = d.path();
    let (code, text) = check(d, "both-main", "both", &["both"]);
    assert_eq!((code, text.matches(ERROR).count()), (5, 2), "{text}");
    for refusal in text.lines().filter(|l| l.contains(ERROR)) {
        follow(d, &ways(refusal).accept);
        // Another part of the check speaks of `x.txt` here, because this merge has two merge bases; only this part's answer is asked.
        let (_, text) = check(d, "both-main", "new", &["new"]);
        assert!(
            text.contains("merge new:") && !text.contains("merged-revert-intake"),
            "{refusal}: {text}"
        );
        git(d, &["checkout", "-q", "--detach", "both"]);
        git(d, &["branch", "-q", "-D", "new"]);
    }
}

/// A trial makes the merge itself, on main: the refusal leads the branch out, and the trial's next merge of it passes.
#[test]
fn the_ways_out_work_for_a_merge_that_a_trial_made() {
    for keep in [true, false] {
        let d = repo();
        let d = d.path();
        git(d, &["update-ref", "refs/remotes/origin/main", "main"]);
        start(d, "trial", "main");
        merge(d, "goes-on", "Merge goes-on into trial");
        let refused = paddock_dev::merge_check::check_synthetic(d, "trial").unwrap_err();
        let ways = ways(&refused);
        // The way starts on the branch and takes main in, so that it stays the branch's own line.
        let (branch, stands_on) = (git(d, &["rev-parse", "goes-on"]), &ways.make[0]);
        assert!(
            stands_on.last().is_some_and(|at| branch.starts_with(at)),
            "{stands_on:?}, not {branch}"
        );
        follow(d, if keep { &ways.make } else { &ways.accept });
        assert_eq!(d.join("x.txt").try_exists().unwrap(), keep, "{refused}");
        start(d, "trial-again", "main");
        merge(d, "new", "Merge new into trial-again");
        paddock_dev::merge_check::check_synthetic(d, "trial-again").unwrap();
    }
}

/// A reason holds for the branch that gave it: when that branch has landed, its merge is on main's own line, and the next branch that holds
/// the undone work is asked all the same, in every direction.
#[test]
fn the_reason_of_a_landed_branch_does_not_speak_for_the_next_one() {
    let d = repo();
    let d = d.path();
    let undo = git(d, &["rev-parse", "r"]);
    start(d, "landed", "bystander^1");
    merge(
        d,
        "main",
        &format!("Merge main into landed\n\nRevert-accepted: {undo}: it is meant"),
    );
    let (code, text) = check(d, "main", "landed", &["landed"]);
    assert_eq!(code, 0, "the control: {text}");
    for (branch, target) in [("goes-on", "landed"), ("landed", "goes-on")] {
        let (code, text) = check(d, "landed", "goes-on", &["--branch", branch, "--target", target]);
        assert_eq!(code, 5, "{branch} into {target}: {text}");
    }
}

/// Work that is back on another branch is not back on this one: a range is judged by its own tip, whatever is checked out and whatever
/// other range is asked about in the same call.
#[test]
fn work_that_is_back_elsewhere_does_not_count_for_a_range() {
    let d = repo();
    for (checkout, args) in [
        ("lost", &["--range", "main..lost"][..]),
        ("reland", &["--range", "main..lost"]),
        ("lost", &["--range", "main..lost", "--range", "main..reland"]),
        ("lost", &["--range", "main..went-on", "--range", "main..reland"]),
    ] {
        let (code, text) = check(d.path(), "main", checkout, args);
        assert_eq!(code, 5, "{checkout} checked out, {args:?}: {text}");
    }
    let (code, text) = check(d.path(), "main", "lost", &["--range", "main..reland"]);
    assert_eq!(code, 0, "{text}");
}

/// An undo on main that names nothing would stop every branch: a reason in the merge ends that, as the text says, and only for that undo.
#[test]
fn a_reason_answers_an_undo_that_cannot_be_read() {
    let d = repo();
    let d = d.path();
    let (code, text) = check(d, "u-main", "unread", &["unread"]);
    assert_eq!(code, 6, "{text}");
    let steps = commands(&text);
    let [fetch, show, stand, accept] = &steps[..] else {
        panic!("four commands, not {steps:?}: {text}");
    };
    assert_eq!(fetch.join(" "), "fetch origin");
    follow(d, &[show.clone(), stand.clone(), accept.clone()]);
    goes_on(d, "u-main", "with the reason");
    let head = git(d, &["rev-parse", "HEAD"]);
    let (code, text) = check(d, "u-main", &head, &[&head]);
    assert_eq!(code, 0, "{text}");
    let other = git(d, &["rev-parse", "--short=9", "r"]);
    git(d, &["checkout", "-q", "--detach", "unread^1"]);
    git(
        d,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge main",
            "-m",
            &format!("Revert-accepted: {other}: another undo"),
            "u-main",
        ],
    );
    let (code, text) = check(d, "u-main", "HEAD", &["HEAD"]);
    assert_eq!(code, 6, "{text}");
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
