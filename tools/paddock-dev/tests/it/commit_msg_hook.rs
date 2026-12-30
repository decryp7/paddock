//! The check of a commit message as git and lefthook start it (`tools/githooks/commit-msg`): which tool looks, and that a commit goes
//! through only when one of them has read the message and found it fine. The tools here are stand-ins; the one that answers hands the call
//! on to the program under test.
// windows-twin: none: git runs the hook with its own sh there too; `./dev` is started by a unix path
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_env::{There, there};
use paddock_testkit::git_fixture::lf_only;
use paddock_testkit::{Actions, Exec, StandIn, TestCommand};
use std::path::Path;

const HOOK: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../githooks/commit-msg");
const GOOD: &str = "fix: a thing\n";
const BAD: &str = "a thing\n";
const HINT: &str = "`./dev hooks install`, in a checkout of origin/main, makes it fast again.";

/// A tool that does what the real one does, and leaves a word in `<folder>/asked` for each call.
fn real(folder: &Path) -> Actions {
    Actions::new()
        .appends(&folder.join("asked"), "x")
        .execs(&Exec::program(crate::dev_bin::PATH).env(crate::dev_bin::OFF.0, crate::dev_bin::OFF.1))
}

fn git(root: &Path, args: &[&str]) -> std::process::Output {
    TestCommand::new("git")
        .current_dir(root)
        .envs([("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@example.invalid")])
        .envs([("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@example.invalid")])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap()
}

/// A checkout with the hook in place, the installed tool and `./dev` doing as told (`None`: it is not there).
struct Checkout {
    dir: tempfile::TempDir,
}

impl Checkout {
    fn new(installed: Option<Actions>, dev: Option<Actions>) -> Checkout {
        let dir = tempfile::tempdir().unwrap();
        let c = Checkout { dir };
        assert!(git(c.root(), &["init", "-q", "-b", "main"]).status.success());
        lf_only(c.root());
        if let Some(does) = installed {
            c.stand_in(&c.root().join(".git/paddock/hooks"), "paddock-dev", does);
        }
        if let Some(does) = dev {
            c.stand_in(c.root(), "dev", does);
        }
        c
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn stand_in(&self, folder: &Path, name: &str, does: Actions) {
        std::fs::create_dir_all(folder).unwrap();
        StandIn::new(folder, name).exact_name().answers(does).install().unwrap();
    }

    /// The hook on `message`: whether the commit goes through, and what it says.
    fn hook(&self, message: &str) -> (bool, String) {
        std::fs::write(self.root().join(".git/COMMIT_EDITMSG"), message).unwrap();
        self.hook_on(".git/COMMIT_EDITMSG")
    }

    fn hook_on(&self, file: &str) -> (bool, String) {
        let out = TestCommand::new("sh")
            .arg(HOOK)
            .arg(file)
            .current_dir(self.root())
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

#[test]
fn the_installed_tool_looks_and_dev_is_not_started() {
    let d = tempfile::tempdir().unwrap();
    let c = Checkout::new(Some(real(d.path())), Some(Actions::new().writes(&d.path().join("dev-ran"), "x")));
    assert_eq!(c.hook(GOOD), (true, String::new()));
    let (through, said) = c.hook(BAD);
    assert!(!through && said.contains("does not start with"), "{said}");
    assert!(matches!(there(d.path().join("dev-ran").metadata()), There::No));
}

/// Each way in which the installed tool gives no answer: `./dev` looks, says so in one line, and a bad message is refused all the same.
#[test]
fn without_an_answer_of_the_installed_tool_dev_of_the_checkout_looks() {
    let cases: [(Option<Actions>, &str); 5] = [
        (None, "no tool is installed in "),
        // It says yes to everything, as an empty file does that sh starts.
        (
            Some(Actions::new()),
            "the installed tool is damaged (it finds nothing wrong with a wrong subject)",
        ),
        (
            Some(Actions::new().stderr("old words").exit(2)),
            "the installed tool is too old for this check",
        ),
        (
            Some(Actions::new().kills_itself()),
            "the installed tool gave no answer (it ended with 137)",
        ),
        (
            Some(Actions::new().exit(101)),
            "the installed tool gave no answer (it ended with 101)",
        ),
    ];
    for (installed, why) in cases {
        let d = tempfile::tempdir().unwrap();
        let c = Checkout::new(installed, Some(real(d.path())));
        let (through, said) = c.hook(GOOD);
        assert!(through, "{why}: {said}");
        // Beside it only a word of the shell itself may stand: the sh of Linux writes "Killed" for a tool that a signal ended.
        let own: Vec<&str> = said.lines().filter(|l| l.trim() != "Killed").collect();
        assert_eq!(own.len(), 1, "the words of a tool that can't are not shown: {said}");
        assert!(
            own[0].starts_with(&format!("commit-msg: {why}")) && own[0].ends_with(HINT),
            "{said}"
        );
        assert!(matches!(there(d.path().join("asked").metadata()), There::Yes(_)));
        let (through, said) = c.hook(BAD);
        assert!(!through && said.contains("does not start with"), "{why}: {said}");
    }
}

/// The two damaged tools as they are met: an executable file without a byte.
#[test]
fn an_empty_file_in_the_place_of_a_tool_lets_nothing_through() {
    use std::os::unix::fs::PermissionsExt;
    let c = Checkout::new(None, None);
    std::fs::create_dir_all(c.root().join(".git/paddock/hooks")).unwrap();
    for file in [".git/paddock/hooks/paddock-dev", "dev"] {
        let path = c.root().join(file);
        std::fs::write(&path, "").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (through, said) = c.hook(BAD);
    assert!(!through, "{said}");
    assert!(
        said.contains("the installed tool is damaged") && said.contains("./dev of this checkout is damaged"),
        "{said}"
    );
}

/// Nobody could look, so nothing is committed, whatever the message is.
#[test]
fn a_message_that_nobody_checked_is_refused_with_the_way_out() {
    let d = tempfile::tempdir().unwrap();
    let only_the_first = Actions::new().exit(2);
    let cases: [(Option<Actions>, &str); 5] = [
        (None, "dev is missing or can't be started"),
        (Some(Actions::new()), "./dev of this checkout is damaged"),
        (
            Some(Actions::new().stderr("::error::./dev could not build paddock-dev").exit(1)),
            "the reason stands above",
        ),
        (Some(Actions::new().kills_itself()), "the reason stands above"),
        (Some(only_the_first), "the reason stands above"),
    ];
    for (dev, why) in cases {
        let c = Checkout::new(Some(Actions::new().exit(2)), dev);
        for message in [GOOD, BAD] {
            let (through, said) = c.hook(message);
            assert!(!through, "{why}: {said}");
            assert!(
                said.contains("the message was not checked, so nothing was committed; your staged files are unchanged."),
                "{said}"
            );
            assert!(
                said.contains(why) && said.contains("run ./dev hooks install in a checkout of origin/main"),
                "{said}"
            );
        }
    }
    // It could look at the first subject and then gave no answer for the message.
    let c = Checkout::new(None, None);
    StandIn::new(c.root(), "dev")
        .exact_name()
        .when_args(&["conformance", "commit-lint", "--file"], Actions::new().exit(2))
        .answers(real(d.path()))
        .install()
        .unwrap();
    let (through, said) = c.hook(GOOD);
    assert!(
        !through && said.contains("./dev of this checkout gave no answer (it ended with 2)"),
        "{said}"
    );
}

#[test]
fn a_message_file_that_is_not_there_is_refused_before_a_tool_starts() {
    let d = tempfile::tempdir().unwrap();
    let c = Checkout::new(Some(real(d.path())), None);
    for file in ["no-such-file", ""] {
        let (through, said) = c.hook_on(file);
        assert!(!through && said.contains("could not be read"), "{said}");
    }
    assert!(matches!(there(d.path().join("asked").metadata()), There::No));
}

/// A merge in a worktree, as `./dev land` makes it, with an installed tool from before this check: git's variables name the
/// index of the merge that is going on, and nothing that `./dev` starts may see them.
#[test]
fn a_real_merge_is_checked_by_dev_which_never_sees_the_index_of_the_merge() {
    let c = Checkout::new(Some(Actions::new().exit(2)), None);
    let root = c.root();
    let commit = |at: &Path, file: &str, message: &str| {
        std::fs::write(at.join(file), "x\n").unwrap();
        assert!(git(at, &["add", file]).status.success());
        let out = git(at, &["commit", "-q", "-m", message]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    commit(root, "a", "feat: a");
    let side = tempfile::tempdir().unwrap();
    let at = side.path().join("w");
    assert!(
        git(root, &["worktree", "add", "-q", "-b", "side", at.to_str().unwrap()])
            .status
            .success()
    );
    commit(root, "b", "feat: b");
    commit(&at, "c", "feat: c");
    // `./dev` of the merging checkout writes down what git's variables name for it.
    let env = side.path().join("env");
    c.stand_in(
        &at,
        "dev",
        Actions::new()
            .appends_with(&env.to_string_lossy(), "index={env:GIT_INDEX_FILE} dir={env:GIT_DIR}\n")
            .execs(&Exec::program(crate::dev_bin::PATH).env(crate::dev_bin::OFF.0, crate::dev_bin::OFF.1)),
    );
    let hooks = root.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::copy(HOOK, hooks.join("commit-msg")).unwrap();
    let bad = git(
        &at,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge main\n\nCo-Authored-By: a <a@example.invalid>",
            "main",
        ],
    );
    let said = String::from_utf8_lossy(&bad.stderr).into_owned();
    assert!(!bad.status.success() && said.contains("Co-Authored-By trailer"), "{said}");
    assert!(git(&at, &["merge", "--abort"]).status.success());
    let good = git(&at, &["merge", "-q", "--no-ff", "-m", "Merge main", "main"]);
    let said = String::from_utf8_lossy(&good.stderr).into_owned();
    assert!(good.status.success(), "{said}");
    assert!(said.contains(HINT), "{said}");
    let seen = std::fs::read_to_string(&env).unwrap();
    assert!(seen.lines().count() >= 4 && seen.lines().all(|l| l == "index= dir="), "{seen}");
    let files = git(&at, &["ls-tree", "--name-only", "HEAD"]);
    assert_eq!(String::from_utf8_lossy(&files.stdout), "a\nb\nc\n");
}
