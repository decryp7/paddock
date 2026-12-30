//! `./dev check secrets` at its exit code, which is all a push and CI's job read: a found secret fails the command, and a search that did
//! not look says so in a line that CI shows.
#![allow(clippy::unwrap_used)]

use std::path::Path;

#[test]
fn a_found_secret_fails_the_command_and_a_search_that_did_not_look_says_so() {
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let get = |k: &str| std::env::var(k).ok();
    let kept = paddock_dev::places::dev_targets(paddock_dev::kept_names::For::Reading("a test"), &real, &get);
    let on_path = get("PATH").and_then(|path| {
        let extensions = paddock_dev::pathfind::extensions(get("PATHEXT").as_deref());
        let found = paddock_dev::pathfind::find_program(&path, "gitleaks", cfg!(windows), &extensions)?;
        found.parent().map(Path::to_path_buf)
    });
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let settings = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "core.hooksPath=no-hooks",
        ];
        let mut c = paddock_dev::git_env::git();
        assert!(
            c.args(settings).args(args).current_dir(root).status().unwrap().success(),
            "git {args:?}"
        );
    };
    let action = ".gitea/actions/gitleaks/action.yml";
    git(&["init", "-q"]);
    std::fs::create_dir_all(root.join(action).parent().unwrap()).unwrap();
    std::fs::copy(real.join(action), root.join(action)).unwrap();
    std::fs::write(root.join(".gitleaks.toml"), "[extend]\nuseDefault = true\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "start"]);
    // Built from parts, so that no file of this repository holds a value of that shape.
    let value = ["glpat", "-abcdefghijklmnopqrst"].concat();
    std::fs::write(root.join("planted.txt"), format!("token = \"{value}\"\n")).unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "planted"]);
    let search = |args: &[&str]| {
        let mut c = crate::dev_bin::command();
        c.args(["check", "secrets", "--root"]).arg(root).args(args);
        if let Ok(kept) = &kept {
            c.env(paddock_dev::places::DEV_TARGETS_ENV, kept);
        } else if let Some(folder) = &on_path {
            // A CI job has it in a folder of its own, which is not among the programs a test's command sees.
            c.path_first(folder);
        }
        let out = c.output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(!said.contains(&value), "the value is shown: {said}");
        (out.status.code(), said)
    };
    let (code, said) = search(&["--tree"]);
    if code == Some(6) && said.contains("no gitleaks") {
        paddock_testkit::not_measured!(&said);
    }
    assert_eq!(code, Some(5), "the tree: {said}");
    for args in [
        &["--range", "HEAD~1..HEAD"][..],
        &["--control", "--tree", "--range", "HEAD~1..HEAD"],
    ] {
        let (code, said) = search(args);
        assert_eq!(code, Some(5), "{args:?}: {said}");
        // A control that passed says what it did, and nobody reads of one that did not run.
        let did = "the control: the planted value was found in all 24 places (the tree 9, commits 15), and 2 ranges that cannot be read were refused";
        assert_eq!(said.contains(did), args[0] == "--control", "{args:?}: {said}");
        assert_eq!(said.contains("the control"), args[0] == "--control", "{args:?}: {said}");
    }
    // git makes a merge again to show what it adds. The command brings its own merge drivers for that: the ones this checkout is set to talk,
    // as a `./dev` does that is built first, and gitleaks stops reading at any word.
    git(&["config", "merge.lessons.driver", "echo 'dev: building' >&2; cat %B >> %A"]);
    let commit = |file: &str, text: &str| {
        std::fs::write(root.join(file), text).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", file]);
    };
    commit(".gitattributes", "notes.md merge=lessons\n");
    git(&["branch", "before"]);
    git(&["checkout", "-q", "-b", "side"]);
    commit("notes.md", "of the side\n");
    git(&["checkout", "-q", "-"]);
    commit("notes.md", "of main\n");
    git(&["merge", "-q", "--no-edit", "side"]);
    let made_again = paddock_dev::git_env::git()
        .args(["log", "-p", "--diff-merges=remerge", "before..HEAD"])
        .current_dir(root)
        .output()
        .unwrap();
    let talk = String::from_utf8_lossy(&made_again.stderr);
    assert!(talk.contains("dev: building"), "the control, the checkout's driver talks: {talk}");
    let (code, said) = search(&["--range", "before..HEAD"]);
    assert_eq!(code, Some(0), "{said}");
    let (code, said) = search(&["--range", "no-such-branch..HEAD"]);
    assert_eq!(code, Some(6), "{said}");
    assert!(
        said.lines().any(|l| l.starts_with("::error::check secrets: not measured")),
        "{said}"
    );
}

/// A gitleaks of the pinned version that says what these tests need, so that they run where no real one is. It reads the commits with
/// the real git and finds nothing in them. Only in the repository that the search of the tree makes for itself, which has a commit and no
/// files beside it, it finds one value when that commit holds a `planted.txt`.
#[cfg(unix)]
const STAND_IN: &str = r#"#!/bin/sh
[ "$1" = version ] && { echo VERSION; exit 0; }
while [ $# -gt 0 ]; do
  case $1 in -r) report=$2 ;; --log-opts=*) opts=${1#--log-opts=} ;; esac
  shift
done
git -C . log -p -U0 $opts >/dev/null
[ ! -e .gitattributes ] && git cat-file -e HEAD:planted.txt 2>/dev/null || { echo '[]' >"$report"; exit 0; }
echo '[{"File":"planted.txt","StartLine":1,"RuleID":"gitlab-pat","Commit":""}]' >"$report"
exit 1
"#;

/// What the command does around gitleaks: it starts its own merge drivers and not the clone's, it runs the control that CI's job asks for,
/// and it names a finding also where the other half of the search did not look.
#[cfg(unix)]
#[test]
fn the_command_brings_its_own_drivers_and_its_control_and_hides_no_finding() {
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let action = ".gitea/actions/gitleaks/action.yml";
    let text = std::fs::read_to_string(real.join(action)).unwrap();
    let version = paddock_dev::secrets::pinned(&text).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (root, bin) = (dir.path().join("repo"), dir.path().join("bin"));
    std::fs::create_dir_all(root.join(action).parent().unwrap()).unwrap();
    std::fs::create_dir(&bin).unwrap();
    paddock_testkit::exe::write_program(bin.join("gitleaks"), STAND_IN.replace("VERSION", version)).unwrap();
    let git = |args: &[&str]| {
        let mut c = paddock_dev::git_env::git();
        c.args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "core.hooksPath=no-hooks",
        ]);
        c.args(args).current_dir(&root).output().unwrap().status.success()
    };
    let commit = |file: &str, text: &str| {
        std::fs::write(root.join(file), text).unwrap();
        assert!(git(&["add", "-A"]) && git(&["commit", "-q", "-m", file]), "{file}");
    };
    assert!(git(&["init", "-q", "-b", "main"]));
    commit(action, &text);
    commit(".gitattributes", "notes.md merge=append\n");
    assert!(git(&["checkout", "-q", "-b", "side"]));
    commit("notes.md", "of the side\n");
    assert!(git(&["checkout", "-q", "main"]));
    commit("notes.md", "of main\n");
    assert!(!git(&["merge", "-q", "side"]), "a conflict");
    commit("notes.md", "both\n");
    assert!(git(&[
        "config",
        "merge.append.driver",
        "echo 'the driver of the clone' >&2; exit 1"
    ]));
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let search = |args: &[&str]| {
        let mut c = crate::dev_bin::command();
        c.args(["check", "secrets", "--root"]).arg(&root).args(args).env("PATH", &path);
        let out = c.output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.code(), said)
    };
    let (code, said) = search(&["--range", "HEAD~2..HEAD"]);
    assert!(code == Some(0) && !said.contains("of the clone"), "{code:?} {said}");
    assert!(said.contains("merge driver append notes.md"), "ours ran: {said}");
    // The stand-in finds nothing in commits, and the control sees it.
    let (code, said) = search(&["--control", "--range", "HEAD~2..HEAD"]);
    assert!(code == Some(6) && said.contains("the control's planted value"), "{code:?} {said}");
    commit("planted.txt", "made up\n");
    let (code, said) = search(&["--tree", "--range", "no-such-branch..HEAD"]);
    assert_eq!(code, Some(5), "{said}");
    assert!(
        said.contains("file=planted.txt,line=1") && said.contains("::error::check secrets: not measured: "),
        "{said}"
    );
}
