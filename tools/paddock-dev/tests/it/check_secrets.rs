//! `./dev check secrets` at its exit code, which is all a push and CI's job read: a found secret fails the command, and a search that did
//! not look says so in a line that CI shows.
#![allow(clippy::unwrap_used)]

use std::path::Path;

#[test]
fn a_found_secret_fails_the_command_and_a_search_that_did_not_look_says_so() {
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let get = |k: &str| std::env::var(k).ok();
    let kept = paddock_dev::places::dev_targets(&real, &get);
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
    }
    let (code, said) = search(&["--range", "no-such-branch..HEAD"]);
    assert_eq!(code, Some(6), "{said}");
    assert!(
        said.lines().any(|l| l.starts_with("::error::check secrets: not measured")),
        "{said}"
    );
}
