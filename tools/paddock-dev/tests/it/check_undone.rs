//! Undoing a landing brings entries back without a new approval (`check::undone`, ER-41), on repositories whose main moved as `./dev land`
//! moves it; C173's list and its shipped check stand for all of them. Everything that isn't the exact undo is growth.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::c173::ALLOW;
use paddock_dev::check::config::Config;
use paddock_dev::check::finding::{BaseFinding, Finding, Severity};
use paddock_dev::check::{RunOptions, registry, run_checks};
use paddock_testkit::git_fixture;
use std::path::Path;
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = paddock_dev::git_env::git()
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn write(dir: &Path, rel: &str, text: &str) {
    let to = dir.join(rel);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, text).unwrap();
}

/// The list with one entry on each line, as the real one has them.
fn list(names: &[&str]) -> String {
    let line =
        |n: &&str| format!("    {{ \"path\": \"scripts/{n}.sh\", \"site\": \"tooling file\", \"reason\": \"baseline: ported later\" }}");
    format!(
        "{{\n  \"allow\": [\n{}\n  ]\n}}\n",
        names.iter().map(line).collect::<Vec<_>>().join(",\n")
    )
}

/// Writes the list and its scripts, removes the scripts in `gone`, and commits.
fn commit(dir: &Path, names: &[&str], gone: &[&str], subject: &str) {
    commit_as(ALLOW, dir, names, gone, subject);
}

/// The same with the list in the file `allow`: the template's builder may name no value of the tool itself.
fn commit_as(allow: &str, dir: &Path, names: &[&str], gone: &[&str], subject: &str) {
    write(dir, allow, &list(names));
    for g in gone {
        std::fs::remove_file(dir.join(format!("scripts/{g}.sh"))).unwrap();
    }
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", subject]);
}

/// Main as two landings left it, with a tag on each commit that a test undoes:
/// - `land`: a branch that removed the script `gone` (tag `script`) and its entry in the next commit, took in a side branch that did the same with
///   `side` (tag `side`), added `brief` and took it out again (tag `brief`), and took main in (tag `land`), which had moved on (`unrelated`);
/// - two ordinary commits: `late-script`, `late-entry`.
///
/// Tag `before`: main before the first landing.
fn build(dir: &Path, _: &Path, inputs: &[&str]) {
    let [allow] = *inputs else { unreachable!() };
    let all = ["a", "gone", "b", "side", "c", "late", "d"];
    git(dir, &["init", "-q", "-b", "main"]);
    git_fixture::lf_only(dir);
    for n in all {
        write(dir, &format!("scripts/{n}.sh"), &format!("echo {n}\n"));
    }
    write(dir, "notes.txt", "one\n");
    commit_as(allow, dir, &all, &[], "base");

    git(dir, &["checkout", "-q", "-b", "work"]);
    commit_as(allow, dir, &all, &["gone"], "remove the script");
    git(dir, &["tag", "script"]);
    let no_gone = ["a", "b", "side", "c", "late", "d"];
    commit_as(allow, dir, &no_gone, &[], "remove its entry");
    git(dir, &["checkout", "-q", "-b", "side-branch"]);
    commit_as(allow, dir, &no_gone, &["side"], "remove side");
    let kept = ["a", "b", "c", "late", "d"];
    commit_as(allow, dir, &kept, &[], "remove the entry of side");
    git(dir, &["checkout", "-q", "work"]);
    write(dir, "notes.txt", "two\n");
    git(dir, &["commit", "-q", "-a", "-m", "notes"]);
    git(dir, &["merge", "-q", "--no-ff", "-m", "take the side branch in", "side-branch"]);
    git(dir, &["tag", "side"]);
    write(dir, "scripts/brief.sh", "echo brief\n");
    commit_as(allow, dir, &["a", "b", "brief", "c", "late", "d"], &[], "add brief");
    commit_as(allow, dir, &kept, &["brief"], "remove brief");
    git(dir, &["tag", "brief"]);

    git(dir, &["checkout", "-q", "main"]);
    write(dir, "other.txt", "other\n");
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "main moves on"]);
    git(dir, &["tag", "before"]);
    git(dir, &["checkout", "-q", "work"]);
    git(dir, &["merge", "-q", "--no-ff", "-m", "take main in", "main"]);
    git(dir, &["tag", "land"]);
    git(dir, &["checkout", "-q", "main"]);
    git(dir, &["merge", "-q", "--ff-only", "work"]);

    git(dir, &["checkout", "-q", "-b", "work2"]);
    commit_as(allow, dir, &kept, &["late"], "remove late");
    git(dir, &["tag", "late-script"]);
    commit_as(allow, dir, &["a", "b", "c", "d"], &[], "remove the entry of late");
    git(dir, &["tag", "late-entry"]);
    write(dir, "notes.txt", "three\n");
    git(dir, &["commit", "-q", "-a", "-m", "more notes"]);
    git(dir, &["tag", "notes"]);
    git(dir, &["checkout", "-q", "main"]);
    git(dir, &["merge", "-q", "--ff-only", "work2"]);
    git(dir, &["checkout", "-q", "-b", "undo"]);
}

fn repo() -> TempDir {
    let t = git_fixture::template_with("undone", include_str!("check_undone.rs"), &[ALLOW], build);
    let d = tempfile::tempdir().unwrap();
    git_fixture::copy_tree(&t, d.path());
    d
}

fn revert(dir: &Path, args: &[&str]) {
    git(dir, &[&["revert", "--no-edit"], args].concat());
}

/// Undoes both landings as the finding says: commit by commit, the newest first, and the merge of main last.
fn undo_all(dir: &Path) {
    revert(dir, &["notes"]);
    revert(dir, &["late-entry"]);
    revert(dir, &["late-script"]);
    revert(dir, &["-m", "2", "land"]);
}

fn growth_in(dir: &Path, ci: bool) -> Vec<Finding> {
    growth_of("C173", dir, ci)
}

/// What the check says of the list against main: growth, or that it could not compare them. Nothing means compared, and no growth.
fn growth_of(check: &str, dir: &Path, ci: bool) -> Vec<Finding> {
    let o = RunOptions {
        root: dir.to_path_buf(),
        config: Config::bare("fixture"),
        scope: None,
        only: Some(vec![check.into()]),
        files: None,
        today: "2026-12-29".into(),
        base_ref: Some("main".into()),
        ci: Some(ci),
        main_run: false,
    };
    let all = run_checks(&o, &registry()).unwrap().findings;
    all.into_iter().filter(|f| f.base.is_some()).collect()
}

fn growth(dir: &Path) -> Vec<Finding> {
    growth_in(dir, false)
}

/// The one error, which says `why` and how a landing is undone.
fn refused(dir: &Path, why: &str) {
    let found = growth(dir);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].severity, Severity::Error);
    assert!(found[0].message.contains(why), "{}", found[0].message);
    assert!(found[0].fix.contains("git revert -m 2"), "{}", found[0].fix);
}

#[test]
fn a_landing_undone_as_the_finding_says_needs_no_approval_also_after_main_was_taken_in() {
    let d = repo();
    undo_all(d.path());
    assert_eq!(git(d.path(), &["diff", "before", "HEAD"]), "", "main is as it was");
    assert!(growth(d.path()).is_empty(), "{:?}", growth(d.path()));
    assert!(growth_in(d.path(), true).is_empty(), "a CI machine");
    git(d.path(), &["checkout", "-q", "main"]);
    write(d.path(), "other.txt", "main moved again\n");
    git(d.path(), &["commit", "-q", "-a", "-m", "main moves"]);
    git(d.path(), &["checkout", "-q", "undo"]);
    git(d.path(), &["merge", "-q", "--no-edit", "main"]);
    assert!(growth(d.path()).is_empty(), "{:?}", growth(d.path()));
}

#[test]
fn an_undo_in_several_commits_and_one_of_a_side_branch_need_no_approval() {
    let d = repo();
    revert(d.path(), &["late-entry"]);
    refused(d.path(), "scripts/late.sh, which isn't there");
    revert(d.path(), &["late-script"]);
    assert!(growth(d.path()).is_empty(), "{:?}", growth(d.path()));
    revert(d.path(), &["-m", "1", "side"]);
    assert!(growth(d.path()).is_empty(), "{:?}", growth(d.path()));
}

#[test]
fn one_line_more_in_the_undo_is_no_undo_whatever_its_message_says() {
    let d = repo();
    revert(d.path(), &["late-script"]);
    revert(d.path(), &["late-entry"]);
    write(d.path(), "notes.txt", "four\n");
    git(d.path(), &["commit", "-q", "-a", "--amend", "--no-edit"]);
    assert!(git(d.path(), &["log", "-1", "--format=%b"]).contains("This reverts commit"));
    refused(d.path(), "isn't the exact undo");
}

#[test]
fn a_new_entry_beside_an_undo_is_the_only_one_that_needs_the_user() {
    let d = repo();
    undo_all(d.path());
    write(d.path(), "scripts/new.sh", "echo new\n");
    commit(d.path(), &["a", "gone", "b", "new", "side", "c", "late", "d"], &[], "add new");
    refused(d.path(), "3 came back by an exact undo");
    let key = "scripts/new.sh\0tooling file".to_string();
    let line = paddock_approvals::growth_line("C173", &[key]);
    assert!(growth(d.path())[0].fix.contains(&line), "{}", growth(d.path())[0].fix);
}

#[test]
fn what_never_stood_on_main_is_growth_and_a_machine_without_mains_list_leaves_that_to_the_landing() {
    let d = repo();
    revert(d.path(), &["brief"]);
    refused(d.path(), "never stood on main");
    assert!(growth_in(d.path(), true).is_empty(), "a CI machine can't judge it");
}

#[test]
fn a_list_of_mains_steps_that_cant_be_read_brings_nothing_back() {
    let d = repo();
    revert(d.path(), &["late-script"]);
    revert(d.path(), &["late-entry"]);
    assert!(growth(d.path()).is_empty(), "the control");
    std::fs::remove_file(d.path().join(".git/logs/refs/heads/main")).unwrap();
    refused(d.path(), "is not known here");
}

#[test]
fn an_edit_of_the_file_or_of_the_entry_after_the_undo_is_growth() {
    let d = repo();
    revert(d.path(), &["late-script"]);
    revert(d.path(), &["late-entry"]);
    let undone = git(d.path(), &["rev-parse", "HEAD"]);
    write(d.path(), "scripts/late.sh", "echo something else\n");
    git(d.path(), &["commit", "-q", "-a", "-m", "edit it"]);
    refused(d.path(), "isn't the exact undo");
    git(d.path(), &["checkout", "-q", "-B", "undo", &undone]);
    let other = list(&["a", "b", "c", "late", "d"]).replace(
        "late.sh\", \"site\": \"tooling file\", \"reason\": \"baseline",
        "late.sh\", \"site\": \"tooling file\", \"reason\": \"other",
    );
    write(d.path(), ALLOW, &other);
    git(d.path(), &["commit", "-q", "-a", "-m", "another reason"]);
    refused(d.path(), "isn't the exact undo");
}

#[test]
fn an_old_entry_written_by_hand_beside_an_unrelated_undo_is_growth() {
    let d = repo();
    revert(d.path(), &["notes"]);
    write(d.path(), "scripts/late.sh", "echo a new script under an old name\n");
    commit(d.path(), &["a", "b", "c", "late", "d"], &[], "put late back");
    refused(d.path(), "isn't the exact undo");
}

/// Every list whose reverts count takes part: one entry, removed on main and undone. With one file more in the same commit it is growth.
#[test]
fn each_list_that_says_so_takes_a_revert() {
    let lists = [
        (
            "C131",
            "conformance/c131-allow.json",
            r#"{"allow": []}"#,
            r#"{"allow": [{"path": "f.txt", "site": "x", "reason": "a sample value"}]}"#,
        ),
        (
            "C186",
            "conformance/c186-allow.json",
            r#"{"allow": []}"#,
            r#"{"allow": [{"path": "f.txt", "site": "x", "reason": "a sample value"}]}"#,
        ),
        (
            "C53",
            "conformance/baselines/C53.json",
            r#"{"sites": []}"#,
            r#"{"sites": [{"file": "f.txt", "line": 1, "hash": "h1"}]}"#,
        ),
        ("C202", "conformance/c202.toml", "not_held = []\n", "not_held = [\"f\"]\n"),
    ];
    for (id, file, without, with) in lists {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git_fixture::lf_only(dir);
        let commit = |text: &str, subject: &str| {
            write(dir, file, text);
            git(dir, &["add", "."]);
            git(dir, &["commit", "-q", "-m", subject]);
        };
        write(dir, "f.txt", "x\n");
        write(dir, "tools/paddock-dev/src/f.rs", "fn f() {}\n");
        commit(with, "with");
        commit(without, "without");
        git(dir, &["checkout", "-q", "-b", "undo"]);
        revert(dir, &["HEAD"]);
        assert!(growth_of(id, dir, false).is_empty(), "{id}: {:?}", growth_of(id, dir, false));
        write(dir, "more.txt", "beside it\n");
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "--amend", "--no-edit"]);
        assert_eq!(growth_of(id, dir, false).len(), 1, "{id}: the control");
        // A step of main whose list has another form is no answer, and its reader says why.
        git(dir, &["checkout", "-q", "main"]);
        let (broken, says) = match id {
            "C53" => ("{}", "it lacks the list `sites`"),
            "C202" => ("not_held = 1\n", "it lacks the list `not_held`"),
            _ => ("{}", "has no `allow` array"),
        };
        write(dir, "g.txt", "x\n");
        write(dir, "tools/paddock-dev/src/g.rs", "fn g() {}\n");
        commit(broken, "another form");
        commit(without, "repaired");
        git(dir, &["checkout", "-q", "-b", "by-hand"]);
        commit(&with.replace("\"f", "\"g"), "a new one by hand");
        let found = growth_of(id, dir, false);
        assert!(
            found.len() == 1 && found[0].message.contains("not a list this tool reads") && found[0].message.contains(says),
            "{id}: {found:?}"
        );
    }
}

/// An approval is a right (ER-41): undoing exactly the commit in which the user took it back doesn't give it again. The same for the entry of a
/// contract that such an approval is for.
#[test]
fn an_undo_never_brings_an_approval_back() {
    const REGISTER: &str = "docs/os-removals.toml";
    let approval = "version = 1\n[[approved]]\ncontract = \"f.txt\"\nby = \"user\"\ndate = \"2026-12-29\"\nwhy = \"a sample\"\nentries = [\"only linux x\"]\n";
    let contract = r#"{"hostTests": {"skip": [{"name": "paddock-a", "modules": ["m::"], "reason": "claimed to be pure"}]}}"#;
    for (file, without, with) in [
        (REGISTER, "version = 1\n", approval),
        ("crates/paddock.ci.json", r#"{"hostTests": {"skip": []}}"#, contract),
    ] {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git_fixture::lf_only(dir);
        write(dir, "crates/Cargo.toml", "[workspace]\nmembers = [\"paddock-a\"]\n");
        write(dir, "crates/paddock-a/Cargo.toml", "[package]\nname = \"paddock-a\"\n");
        write(dir, "crates/paddock-a/src/lib.rs", "mod m;\n");
        write(dir, "crates/paddock-a/src/m.rs", "fn pure() {}\n");
        for text in [with, without] {
            write(dir, file, text);
            git(dir, &["add", "."]);
            git(dir, &["commit", "-q", "-m", "a step of main"]);
        }
        git(dir, &["checkout", "-q", "-b", "undo"]);
        assert!(growth_of("C155", dir, false).is_empty(), "{file}: the control");
        revert(dir, &["HEAD"]);
        let found = growth_of("C155", dir, false);
        assert_eq!(found.len(), 1, "{file}: {found:?}");
        assert!(found[0].fix.contains("ask the user, who decides again"), "{file}: {}", found[0].fix);
    }
}

/// The script comes back by an exact undo, and the merge of main writes another one under its name.
#[test]
fn a_merge_commit_that_changes_the_script_is_growth() {
    let d = repo();
    revert(d.path(), &["late-entry"]);
    revert(d.path(), &["late-script"]);
    git(d.path(), &["checkout", "-q", "main"]);
    write(d.path(), "other.txt", "main moved again\n");
    git(d.path(), &["commit", "-q", "-a", "-m", "main moves"]);
    git(d.path(), &["checkout", "-q", "undo"]);
    git(d.path(), &["merge", "-q", "--no-ff", "--no-commit", "main"]);
    assert!(growth(d.path()).is_empty(), "the control: {:?}", growth(d.path()));
    write(d.path(), "scripts/late.sh", "echo something else\n");
    git(d.path(), &["commit", "-q", "-a", "-m", "take main in"]);
    refused(d.path(), "isn't the exact undo");
}

/// Two entries on neighbouring lines, removed by two commits: only the list's own merge driver undoes the first one while the second
/// stays out. The check takes the driver from the program itself, so it needs no setting of the clone.
#[test]
fn a_list_with_a_merge_driver_is_judged_with_it_in_a_clone_that_has_none_set() {
    let d = repo();
    git(d.path(), &["checkout", "-q", "main"]);
    write(d.path(), ".gitattributes", "/conformance/tooling-files.json merge=lists\n");
    commit(d.path(), &["a", "b", "c", "d"], &[], "the driver");
    commit(d.path(), &["a", "c", "d"], &["b"], "remove b");
    git(d.path(), &["tag", "no-b"]);
    commit(d.path(), &["a", "d"], &["c"], "remove c");
    git(d.path(), &["checkout", "-q", "-B", "undo"]);
    let bin = crate::dev_bin::PATH.replace('\\', "/");
    let driver = format!("merge.lists.driver='{bin}' merge lists-driver %O %A %B %P");
    git(d.path(), &["-c", &driver, "revert", "--no-edit", "no-b"]);
    let run = || {
        let mut c = crate::dev_bin::command();
        c.args(["conformance", "--app", "paddock", "--only", "C173", "--root", "."])
            .current_dir(d.path());
        c.env("PADDOCK_BASE_REF", "main").env("CI", "false");
        let out = c.output().unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let (ok, said) = run();
    assert!(ok && said.contains("came back by undoing"), "{said}");
    // the control: by hand it is growth
    write(d.path(), "scripts/c.sh", "echo c\n");
    commit(d.path(), &["a", "b", "c", "d"], &[], "put c back");
    write(d.path(), "scripts/c.sh", "echo other\n");
    git(d.path(), &["commit", "-q", "-a", "-m", "edit c"]);
    let (ok, said) = run();
    assert!(!ok && said.contains("the allow list grew"), "{said}");
}

/// The landing has the last word: it judges what stood on main itself, also where the shell says that this is CI, and a base that can't be
/// read stops it. CI only names its ref, and leaves the first to the landing.
#[test]
fn the_landing_leaves_nothing_to_a_later_check() {
    let d = repo();
    let run = |set: &[(&str, &str)]| {
        let mut c = crate::dev_bin::command();
        c.args(["conformance", "--app", "paddock", "--only", "C173", "--root", "."])
            .current_dir(d.path());
        for v in [
            "CI",
            "GITEA_ACTIONS",
            "GITHUB_ACTIONS",
            "PADDOCK_APPROVAL_STAGE",
            "PADDOCK_APPROVAL_STAGE_FROM_REF",
        ] {
            c.env_remove(v);
        }
        c.env("PADDOCK_BASE_REF", "main").envs(set.iter().copied());
        let out = c.output().unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let (ci, landing) = (("CI", "true"), ("PADDOCK_APPROVAL_STAGE", "landing"));
    revert(d.path(), &["brief"]);
    let (ok, said) = run(&[ci, ("PADDOCK_APPROVAL_STAGE_FROM_REF", "refs/heads/undo")]);
    assert!(ok && said.contains("the landing judges that"), "{said}");
    let (ok, said) = run(&[ci, landing]);
    assert!(!ok && said.contains("never stood on main"), "{said}");

    let nobody = ("PADDOCK_BASE_REF", "nobody");
    let (ok, said) = run(&[nobody, ("PADDOCK_APPROVAL_STAGE", "branch-push")]);
    assert!(ok && said.contains("is not enforced here"), "{said}");
    let (ok, said) = run(&[nobody, landing]);
    assert!(
        !ok && said.contains("not measured:") && said.contains("`git fetch --unshallow origin`"),
        "{said}"
    );
}

/// A side branch that added a script and took it out again left the list as it was. Git's short history leaves such a branch out.
#[test]
fn a_commit_of_a_side_branch_that_left_the_list_as_it_was_can_be_undone() {
    let d = repo();
    git(d.path(), &["checkout", "-q", "-b", "short", "main"]);
    write(d.path(), "scripts/short.sh", "echo short\n");
    commit(d.path(), &["a", "b", "c", "d", "short"], &[], "add short");
    commit(d.path(), &["a", "b", "c", "d"], &["short"], "remove short");
    git(d.path(), &["checkout", "-q", "main"]);
    write(d.path(), "other.txt", "main moved\n");
    git(d.path(), &["commit", "-q", "-a", "-m", "main moves"]);
    git(d.path(), &["merge", "-q", "--no-ff", "--no-edit", "short"]);
    git(d.path(), &["checkout", "-q", "-B", "undo"]);
    revert(d.path(), &["short"]);
    // Whether it stood on main is the landing's to say, and there it didn't.
    assert!(growth_in(d.path(), true).is_empty(), "{:?}", growth_in(d.path(), true));
    refused(d.path(), "never stood on main");
}

/// CI's clone holds the contents of its own commit only. `ci old-versions` brings what the undo is judged by, so the server isn't asked again.
#[test]
fn a_clone_without_older_contents_gets_what_an_undo_is_judged_by() {
    let d = repo();
    // One older commit alone: the list has changed since, so git's merge needs versions of it that no commit of the branch has.
    git(d.path(), &["checkout", "-q", "-B", "undo", "main"]);
    revert(d.path(), &["brief"]);
    for key in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
        git(d.path(), &["config", key, "true"]);
    }
    let away = tempfile::tempdir().unwrap();
    let url = format!("file://{}", d.path().display());
    git(
        away.path(),
        &["clone", "-q", "--filter=blob:none", "--branch", "undo", &url, "clone"],
    );
    let clone = away.path().join("clone");
    git(&clone, &["branch", "-q", "main", "origin/main"]);
    // The control: without the step the list can't even be compared.
    let bare = away.path().join("bare");
    git_fixture::copy_tree(&clone, &bare);
    git(&bare, &["remote", "remove", "origin"]);
    let blind = growth_in(&bare, true);
    assert!(blind.len() == 1 && blind[0].base == Some(BaseFinding::Note), "{blind:?}");
    let out = crate::dev_bin::command()
        .args(["ci", "old-versions", "--base", "origin/main"])
        .current_dir(&clone)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    git(&clone, &["remote", "remove", "origin"]);
    assert!(growth_in(&clone, true).is_empty(), "{:?}", growth_in(&clone, true));
}
