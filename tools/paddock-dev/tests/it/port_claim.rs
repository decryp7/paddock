//! `./dev port claim` and the push row `port guard` on a real git origin: whatever tooling file a branch deletes, the step that the guard's
//! refusal names works on that very branch (27 December 2026: a file below `.gitea` gave a ref that git refuses, and the file was gone from
//! the branch that needed the claim).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_dev::input_hash::{Exec, Real};
use paddock_dev::port::{claim, claims, guard, key_of, key_of_path};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The tooling files of the fixture: each a shape that git refuses in a ref name when it is taken over as it is.
const FILES: [&str; 6] = [
    ".gitea/actions/x/run.ps1",
    "conformance/src/checks/C06-key-strip.mjs",
    "scripts/a..b.sh",
    "scripts/new-app.mjs",
    "scripts/new/app.mjs",
    "scripts/\u{e4} und @{b.mjs",
];

fn git(dir: &Path, args: &[&str]) {
    #[expect(clippy::disallowed_methods, reason = "git on a repository of the test; the test waits for it")]
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// `<tmp>/origin.git`, whose main has [`FILES`], and `<tmp>/work` on the branch `port`, which has deleted them all.
fn repo() -> (tempfile::TempDir, PathBuf) {
    let t = paddock_testkit::git_fixture::template("port-claim", include_str!("port_claim.rs"), |b, _| {
        let (origin, work) = (b.join("origin.git"), b.join("work"));
        std::fs::create_dir_all(&origin).unwrap();
        git(&origin, &["init", "-q", "--bare"]);
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        paddock_testkit::git_fixture::lf_only(&work);
        for f in FILES {
            let at = work.join(f);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, "x\n").unwrap();
        }
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "old files"]);
        git(&work, &["remote", "add", "origin", "../origin.git"]);
        git(&work, &["push", "-q", "origin", "main"]);
        git(&work, &["switch", "-q", "-c", "port"]);
        git(&work, &["rm", "-q", "-r", "."]);
        git(&work, &["commit", "-q", "--allow-empty", "-m", "the ports"]);
    });
    let d = tempfile::tempdir().unwrap();
    paddock_testkit::git_fixture::copy_tree(&t, d.path());
    let work = d.path().join("work");
    (d, work)
}

#[test]
fn the_claim_that_the_guard_asks_for_works_on_the_branch_that_deleted_the_file() {
    let (_d, work) = repo();
    let refused = guard(&Real, &work, "origin/main..HEAD")
        .expect_err("nothing is claimed")
        .to_string();
    for f in FILES {
        assert!(refused.contains(&format!("port guard: {f} is deleted")), "{f}: {refused}");
    }
    for f in FILES {
        claim(&Real, &work, f, Some("a")).unwrap_or_else(|e| panic!("{f}: {e}"));
        let second = claim(&Real, &work, f, Some("b"))
            .err()
            .unwrap_or_else(|| panic!("{f} was claimed twice"));
        assert!(second.to_string().contains("is claimed by another builder"), "{f}: {second}");
    }
    assert_eq!(claims(&Real, &work).unwrap().len(), FILES.len(), "one claim for each file");
    guard(&Real, &work, "origin/main..HEAD").unwrap();
}

#[test]
fn a_file_that_main_does_not_have_is_no_port() {
    let (_d, work) = repo();
    // Only in this tree, a folder, and one that never was.
    std::fs::write(work.join("own.mjs"), "x").unwrap();
    for what in ["own.mjs", "scripts", "scripts/never.mjs", "C13"] {
        let said = claim(&Real, &work, what, Some("a"))
            .err()
            .unwrap_or_else(|| panic!("{what} was claimed"))
            .to_string();
        assert!(
            said.contains("is not on origin/main") && said.contains("git fetch origin"),
            "{said}"
        );
    }
    assert!(claims(&Real, &work).unwrap().is_empty());
}

/// The refusal ends with the commands, one on each line, and nothing else stands on those lines: each is given to a shell as it is printed.
/// Two clones run them on branches of their own, and only the first gets the files.
#[cfg(unix)]
#[test]
fn the_printed_commands_run_as_they_are_and_give_one_builder_the_file() {
    let (d, work) = repo();
    let other = d.path().join("other");
    git(d.path(), &["clone", "-q", "origin.git", "other", "-b", "main"]);
    git(&other, &["switch", "-q", "-c", "port-too"]);
    let printed = crate::dev_bin::command()
        .args(["port", "guard", "--range", "origin/main..HEAD"])
        .current_dir(&work)
        .output()
        .unwrap();
    let printed = String::from_utf8(printed.stderr).unwrap();
    let from = printed.find("\n./dev ").expect(&printed) + 1;
    let commands: Vec<&str> = printed[from..].lines().collect();
    assert_eq!(commands.len(), FILES.len(), "{printed}");
    let run = |at: &Path, line: &str| {
        let mut sh = paddock_testkit::TestCommand::new("sh");
        let line = line.replacen("./dev", "\"$DEV\"", 1);
        let out = crate::dev_bin::harden(&mut sh)
            .args(["-c", &line])
            .env("DEV", crate::dev_bin::PATH)
            .current_dir(at)
            .output()
            .unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    for line in &commands {
        let (ok, said) = run(&work, line);
        assert!(ok && said.contains("claimed for port "), "{line}: {said}");
        let (ok, said) = run(&other, line);
        assert!(!ok && said.contains("is claimed by another builder"), "{line}: {said}");
        // The holder asks again, on any day.
        let (ok, said) = run(&work, line);
        assert!(ok, "{line}: {said}");
    }
    guard(&Real, &work, "origin/main..HEAD").unwrap();
}

/// Without `--owner` the branch is the holder. Main and a checkout without a branch are nobody's own, so they name nobody.
#[test]
fn a_claim_without_an_owner_needs_a_branch_of_ones_own() {
    let (_d, work) = repo();
    for to in [["switch", "-q", "main"], ["switch", "-q", "--detach"]] {
        git(&work, &to);
        let said = claim(&Real, &work, FILES[0], None).expect_err("nobody was named").to_string();
        assert!(said.contains("--owner"), "{said}");
    }
    assert!(claims(&Real, &work).unwrap().is_empty());
}

/// A tooling file that lives on under another name is no port. One whose text goes on as something else is, however alike the two are.
#[test]
fn a_moved_script_needs_no_claim_and_one_renamed_to_another_kind_does() {
    let (_d, work) = repo();
    git(&work, &["reset", "-q", "--hard", "origin/main"]);
    git(&work, &["mv", "scripts/new-app.mjs", "scripts/made-app.mjs"]);
    git(&work, &["commit", "-q", "-m", "moved"]);
    guard(&Real, &work, "HEAD~1..HEAD").unwrap();
    git(&work, &["mv", "scripts/a..b.sh", "scripts/ab.txt"]);
    git(&work, &["commit", "-q", "-m", "another kind"]);
    let said = guard(&Real, &work, "HEAD~1..HEAD").expect_err("the script is gone").to_string();
    assert!(said.contains("scripts/a..b.sh is deleted"), "{said}");
}

/// A push is measured from the branch's last proven commit, so it can show a script go that the branch itself had brought: there is nothing
/// to port, and no claim could be made.
#[test]
fn a_script_that_only_the_branch_had_needs_no_claim() {
    let (_d, work) = repo();
    std::fs::create_dir_all(work.join("scripts")).unwrap();
    std::fs::write(work.join("scripts/own.mjs"), "x").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "a script of the branch"]);
    git(&work, &["rm", "-q", "scripts/own.mjs"]);
    git(&work, &["commit", "-q", "--allow-empty", "-m", "gone again"]);
    let said = guard(&Real, &work, "HEAD~1..HEAD").unwrap();
    assert!(
        said.text.contains("no JavaScript or shell tooling file of main is deleted"),
        "{}",
        said.text
    );
    // Without main nobody can say so.
    git(&work, &["update-ref", "-d", "refs/remotes/origin/main"]);
    let unknown = guard(&Real, &work, "HEAD~1..HEAD").err().unwrap();
    assert_eq!(unknown.exit, paddock_cli::Exit::NotMeasured, "{unknown}");
}

/// A clone whose copy of main cannot be read, and a server that cannot be reached: git's own words, and no other cause beside them.
#[test]
fn what_git_refuses_is_said_in_its_own_words() {
    let (_d, work) = repo();
    git(&work, &["remote", "set-url", "origin", "../gone.git"]);
    let said = claim(&Real, &work, FILES[0], Some("a")).err().unwrap().to_string();
    assert!(said.contains("does not appear to be a git repository"), "{said}");
    assert!(!said.contains("rustc"), "{said}");
    git(&work, &["update-ref", "-d", "refs/remotes/origin/main"]);
    let said = claim(&Real, &work, FILES[0], Some("a")).err().unwrap().to_string();
    assert!(
        said.contains("cannot be looked at on origin/main") && said.contains("git fetch origin"),
        "{said}"
    );
}

/// Git itself says which names it takes: the hostile paths, and every path of this repository. No two of them share a key.
#[test]
fn tree_every_path_has_a_key_of_its_own_that_git_takes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let tracked = Real.run("git", &["ls-files", "-z"], &root, None).unwrap();
    let hostile = [
        ".gitea/x.ps1",
        "gitea/x.ps1",
        ".gitea-x.ps1",
        "a..b",
        "a.b",
        "a-b",
        "a/b",
        "A/b",
        "a b",
        " a b",
        "a b ",
        "x.lock",
        "x.lock/y",
        "x@{1}",
        "@",
        "-",
        "-x",
        "x.",
        "\u{e4}",
        "a\u{308}",
        "\u{f6}\u{fc}",
        "a~^:?*[\\b",
        "a\tb",
        "c06",
    ];
    let long = "long/".repeat(200) + "x.sh";
    let paths = tracked.split('\0').filter(|p| !p.is_empty()).chain(hostile).chain([long.as_str()]);
    let mut keys: BTreeMap<String, &str> = BTreeMap::new();
    let mut asked = String::new();
    for path in paths {
        let key = key_of_path(path);
        assert!(key.len() <= 120, "{path}: {key}");
        // A ref that must not be there. Git checks the name while it reads the line.
        asked.push_str(&format!("verify refs/paddock/ports/{key} {}\n", "0".repeat(40)));
        if let Some(other) = keys.insert(key.clone(), path) {
            panic!("{path} and {other} share {key}");
        }
    }
    assert!(keys.len() > 1000, "only {} paths were read", keys.len());
    let d = tempfile::tempdir().unwrap();
    git(d.path(), &["init", "-q"]);
    // `abort`: else git makes and deletes a lock file for each of the 13,000 names, which took 820 s on a slow disk (run 15683).
    let ask = |lines: &str| {
        let lines = format!("start\n{lines}abort\n");
        Real.run("git", &["update-ref", "--stdin"], d.path(), Some(lines.as_bytes()))
    };
    ask(&asked).unwrap();
    // The control: git does refuse the name that started this.
    let bad = format!("verify refs/paddock/ports/.gitea-x.ps1 {}\n", "0".repeat(40));
    assert!(ask(&bad).err().unwrap().to_string().contains("invalid ref"));
}

/// A check goes by its id, however it is named, and a path by its digest, so that a claim is found again from any tool of this version on.
#[test]
fn a_check_goes_by_its_id_and_a_path_by_its_digest() {
    for what in ["C06", "c06", " C06 ", "conformance/src/checks/C06-key-strip.mjs"] {
        assert_eq!(key_of(what).unwrap(), "C06", "{what}");
    }
    assert_eq!(key_of("./.gitea/x.ps1").unwrap(), "gitea-x-ps1-2ed8ad961f627955");
}
