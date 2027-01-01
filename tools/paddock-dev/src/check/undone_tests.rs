//! The decisions of [`super`] without a repository, and what [`older_versions`] lists; `tests/it/check_undone.rs` runs the decisions on real ones.
#![allow(clippy::unwrap_used)]
use super::*;
use paddock_testkit::git_fixture;

fn state(words: &[(&str, usize)]) -> State {
    words.iter().map(|(w, n)| (w.to_string(), *n)).collect()
}

fn step(before: &[(&str, usize)], after: &[(&str, usize)], undoes: Option<&str>) -> Step {
    Step {
        commit: "c".into(),
        before: state(before),
        after: state(after),
        undoes: undoes.map(String::from),
    }
}

#[test]
fn an_entry_comes_back_only_by_exact_undos_of_which_one_brings_it_as_it_is_now() {
    let one = [("why", 1)];
    let two = [("why", 2)];
    let ok = |steps: &[Step], now: &[(&str, usize)]| judged(&state(now), steps).is_ok();
    assert!(ok(&[step(&[], &one, Some("u"))], &one), "it is brought by an undo");
    assert!(
        ok(&[step(&one, &two, Some("u")), step(&[], &one, Some("v"))], &two),
        "its count comes back in two steps"
    );
    assert!(
        ok(&[step(&[], &one, Some("u")), step(&one, &one, Some("v"))], &one),
        "its file comes back in a commit of its own"
    );
    let reworded = [("other words", 1)];
    assert!(
        ok(&[step(&reworded, &one, Some("u")), step(&[], &reworded, Some("v"))], &one),
        "the landing gave it other words before it took it out"
    );
    assert!(
        !ok(&[step(&reworded, &one, None), step(&[], &reworded, Some("v"))], &one),
        "the other words were changed by hand"
    );
    assert!(!ok(&[], &one), "nothing brought it");
    assert!(!ok(&[step(&[], &one, None)], &one), "it was written by hand");
    assert!(
        !ok(&[step(&one, &one, None), step(&[], &one, Some("u"))], &one),
        "its file was changed by hand"
    );
    assert!(!ok(&[step(&one, &one, Some("u"))], &one), "an undo that only touches its file");
    assert!(!ok(&[step(&[], &one, Some("u"))], &two), "it says now what no undo brought");
    assert!(!ok(&[step(&two, &one, Some("u"))], &one), "an undo that lowers it");
}

#[test]
fn main_before_a_merge_is_the_parent_that_was_main() {
    let ids = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let known = Main::Known(ids(&["m1", "m2"]));
    assert_eq!(parents_before(&ids(&["b", "m1"]), &known), ["m1"], "land took main in");
    assert_eq!(parents_before(&ids(&["b", "s"]), &known), ["b"], "a side branch was taken in");
    assert_eq!(parents_before(&ids(&["b", "m1"]), &Main::LeftToTheLanding), ["m1", "b"]);
    assert_eq!(parents_before(&ids(&["b"]), &known), ["b"], "an ordinary commit");
    assert!(parents_before(&ids(&["a", "b", "c"]), &known).is_empty());
    assert!(parents_before(&[], &known).is_empty());
}

#[test]
fn a_merge_is_read_with_what_it_changed_against_each_parent() {
    let text = "\u{1}m p1 p2\0\n:100644 100644 aa bb M\0f\0\u{1}m p1 p2\0\n:000000 100644 00 cc A\0g h\0\u{1}x p\0\u{1}y p\0\n:100644 000000 dd 00 D\0f\0";
    let all = parse_history(text).unwrap();
    assert_eq!(
        all.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["m", "y"],
        "x changed nothing"
    );
    assert_eq!(all[0].parents, ["p1", "p2"]);
    assert_eq!(all[0].changes.len(), 2);
    assert!(!all[0].changes_itself("f"), "f is the second parent's");
    assert!(all[0].covers(&["g h".into()]) && !all[0].covers(&["f".into(), "g h".into()]));
    assert!(all[1].changes_itself("f"));
    let back = BTreeMap::from([("f".to_string(), ("00".to_string(), "dd".to_string()))]);
    assert!(all[1].reversed(&back) && !all[0].reversed(&back));
    assert!(parse_history(":100644 100644 aa bb M\0f\0").is_err(), "a change without its commit");
    assert!(parse_history("\u{1}m p\0warning: x\0").is_err(), "a line that is neither");
}

/// A main with what the search has to keep apart, and the branch `topic` that undoes each of it: a list's entry, a commit of 205 files, one of two
/// files of which the branch undoes one, and a merge that alone changed both files of a commit. The branch `long` is `topic` and 45 commits more.
fn build(dir: &Path, _: &Path, inputs: &[&str]) {
    let [list] = *inputs else { unreachable!() };
    let git = |args: &[&str]| {
        let who = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        let out = crate::git_env::git().args(who).args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    let write = |rel: &str, text: &str| {
        let to = dir.join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, format!("{rel} {text}\n")).unwrap();
    };
    let commit = |files: &[&str], text: &str| {
        files.iter().for_each(|f| write(f, text));
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", text]);
    };
    let many: Vec<String> = (0..205).map(|n| format!("many/{n:03}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    git(&["init", "-q", "-b", "main"]);
    git_fixture::lf_only(dir);
    commit(&[&many[..], &[list, "a", "b", "c", "d", "e"]].concat(), "base");
    commit(&[list, "a"], "the list");
    commit(&many, "many");
    commit(&["b", "c"], "two");
    git(&["checkout", "-q", "-b", "side"]);
    commit(&["d"], "side");
    commit(&["e"], "more of the side");
    git(&["checkout", "-q", "main"]);
    commit(&["c"], "main moves on");
    git(&["merge", "-q", "--no-ff", "-m", "the side", "side"]);
    git(&["checkout", "-q", "-b", "topic"]);
    git(&["revert", "--no-edit", "-m", "1", "main"]);
    git(&["checkout", "-q", "main~3", "--", "b"]);
    git(&["commit", "-q", "-m", "one of the two"]);
    git(&["revert", "--no-edit", "main~3"]);
    commit(&["c"], "an edit that undoes nothing");
    git(&["revert", "--no-edit", "main~4"]);
    git(&["checkout", "-q", "-b", "long"]);
    for n in 0..45 {
        commit(&[&format!("new/{n}")], "one more");
    }
}

/// The repository with `branch` checked out, main's commit, and what the search says of it.
fn looked(branch: &str) -> (tempfile::TempDir, BTreeSet<String>, String) {
    let t = git_fixture::template_with("undone-older", include_str!("undone_tests.rs"), &[super::super::c173::ALLOW], build);
    let d = tempfile::tempdir().unwrap();
    git_fixture::copy_tree(&t, d.path());
    std::fs::write(d.path().join(".git/HEAD"), format!("ref: refs/heads/{branch}\n")).unwrap();
    let mut log = Vec::new();
    let ids = older_versions(d.path(), "main", &mut log).unwrap();
    (d, ids, String::from_utf8(log).unwrap())
}

/// Roadmap 1960: one look at main for all commits of the branch lists what a look for each of them listed.
#[test]
fn one_look_at_main_lists_what_a_look_for_each_commit_did() {
    let (d, ids, log) = looked("topic");
    let git = Git::new(d.path());
    let mut each = BTreeSet::new();
    let (mut whole, mut part) = (0, 0);
    for c in history(&git, "main..HEAD", &[]).unwrap() {
        let own = &c.changes[0];
        let paths: Vec<String> = own.keys().take(PATHS).cloned().collect();
        let listed = own.contains_key(super::super::c173::ALLOW);
        for u in history(&git, "main", &paths)
            .unwrap()
            .iter()
            .filter(|u| u.covers(&paths))
            .take(TRIES)
        {
            if listed || u.reversed(own) {
                each.extend(u.changes.iter().flatten().flat_map(|(_, (old, new))| [old.clone(), new.clone()]));
                whole += usize::from(u.parents.len() == 2);
                part += usize::from(own.len() > PATHS);
            }
        }
    }
    each.retain(|id| id.bytes().any(|b| b != b'0'));
    assert!(
        whole > 0 && part > 0,
        "a merge and a commit of over {PATHS} files were undone: {whole}, {part}"
    );
    assert!(each.len() > PATHS, "{}", each.len());
    assert_eq!(ids, each, "{log}");
}

/// The number of git's starts doesn't grow with the branch, and the log says what was done: main's commit, two looks at the branch and two at main.
#[test]
fn a_long_branch_asks_git_as_often_as_a_short_one() {
    for (branch, commits) in [("topic", 5), ("long", 50)] {
        let (_d, _, log) = looked(branch);
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 3, "{log}");
        assert!(lines[1].ends_with(&format!("{commits} of its {commits} commits")), "{log}");
        assert!(lines[2].contains(&format!("looked at: {commits}, git calls: 5, ")), "{log}");
    }
    let (_d, ids, log) = looked("main");
    assert!(ids.is_empty() && log.lines().count() == 2, "{log}");
    assert!(log.ends_with("no older file version is needed\n"), "{log}");
}
