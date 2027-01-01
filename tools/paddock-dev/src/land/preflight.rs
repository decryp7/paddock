//! The preflight of a landing queue (decision 796; ER-33): before the first branch is touched, every queued branch is test-merged onto
//! main, and then pairwise in queue order (each onto main plus the branches queued before it), so a conflict between two queued
//! branches is told at the start and not an hour later when the second one is reached. It writes no commit and no ref (only the trees
//! and blobs `git merge-tree --write-tree` makes, loose objects git prunes), pushes nothing and dispatches nothing. It only informs: a conflict still skips the later
//! branch when it is reached (user decision 772 b), with the real merge as the judge.

use std::fmt;

/// What one test merge of two commits gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// A clean merge.
    Clean,
    /// These paths conflict.
    Conflict(Vec<String>),
}

/// One line of the preflight, for one branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// It merges cleanly onto main and the queued branches before it.
    Ok(String),
    /// It conflicts with main itself.
    ConflictMain {
        /// The branch.
        branch: String,
        /// The conflicting paths.
        paths: Vec<String>,
    },
    /// It merges onto main, but conflicts with a branch queued before it: it is the later one, so it is the one skipped.
    ConflictWith {
        /// The later branch.
        branch: String,
        /// The earlier branch it conflicts with.
        other: String,
        /// The conflicting paths.
        paths: Vec<String>,
    },
    /// The test merge could not run.
    NotMeasured {
        /// The branch.
        branch: String,
        /// Why.
        why: String,
    },
}

impl Line {
    /// Whether the line is a conflict.
    pub fn is_conflict(&self) -> bool {
        matches!(self, Line::ConflictMain { .. } | Line::ConflictWith { .. })
    }
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Line::Ok(b) => write!(f, "{b}: ok"),
            Line::ConflictMain { branch, paths } => write!(f, "{branch}: conflict with main: {}", paths.join(", ")),
            Line::ConflictWith { branch, other, paths } => write!(f, "{branch}: conflict with {other}: {}", paths.join(", ")),
            Line::NotMeasured { branch, why } => write!(f, "{branch}: not measured: {why}"),
        }
    }
}

/// One test merge of commit `b` with commit `a`: git's own (`merge-tree --write-tree`, the tool's merge drivers), no checkout, no ref
/// and no commit object (only the trees git writes), so no merge message is made here.
pub fn git_merge(git: &crate::git::Git<'_>, a: &str, b: &str) -> Result<Probe, String> {
    let p = git.merge_probe(a, b)?;
    if p.clean || p.conflicted.is_empty() {
        return Ok(Probe::Clean);
    }
    if p.conflicted.is_empty() {
        return Ok(Probe::Conflict(vec!["git names no file".into()]));
    }
    let mut paths: Vec<String> = p.conflicted.into_iter().collect();
    paths.sort();
    Ok(Probe::Conflict(paths))
}

/// The preflight of `queue` (branch, head) against `main`, in queue order: one line per branch. `merge(a, b)` test-merges commits `a`
/// and `b`. Each branch is merged with main, then with every earlier queued branch that merged with main (two branches off one main are
/// merged directly: git finds their base). A branch that conflicts with main, or could not be measured, is left out of the pairs; a later
/// branch that conflicts with an earlier one is the one skipped when it is reached, and still counts for the branches after it.
/// A conflict only of three or more branches together is not seen; the real merge at landing still finds it.
pub fn pairwise(main: &str, queue: &[(String, String)], merge: &mut dyn FnMut(&str, &str) -> Result<Probe, String>) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut earlier: Vec<(&str, &str)> = Vec::new();
    // per-item: a test merge is one git start per pair (n against main, at most n(n-1)/2 between branches); git has no bulk merge-tree
    for (branch, head) in queue {
        match merge(main, head) {
            Ok(Probe::Clean) => {}
            Ok(Probe::Conflict(paths)) => {
                lines.push(Line::ConflictMain {
                    branch: branch.clone(),
                    paths,
                });
                continue;
            }
            Err(why) => {
                lines.push(Line::NotMeasured {
                    branch: branch.clone(),
                    why,
                });
                continue;
            }
        }
        let mut line = Line::Ok(branch.clone());
        // per-item: one merge-tree start per earlier branch; the first conflict ends the loop
        for (other, other_head) in &earlier {
            match merge(other_head, head) {
                Ok(Probe::Clean) => {}
                Ok(Probe::Conflict(paths)) => {
                    line = Line::ConflictWith {
                        branch: branch.clone(),
                        other: (*other).to_string(),
                        paths,
                    };
                    break;
                }
                Err(why) => {
                    line = Line::NotMeasured {
                        branch: branch.clone(),
                        why,
                    };
                    break;
                }
            }
        }
        lines.push(line);
        earlier.push((branch, head));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    fn g(dir: &Path, args: &[&str]) -> String {
        let out = crate::git_env::git().args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// A repository with `main` and three branches off it: `a` and `c` both change `one.txt` (differently), `b` changes `two.txt`.
    fn repo() -> (tempfile::TempDir, [String; 4]) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        g(p, &["init", "-q", "-b", "main"]);
        std::fs::write(p.join("one.txt"), "base\n").unwrap();
        std::fs::write(p.join("two.txt"), "base\n").unwrap();
        g(p, &["add", "."]);
        let c = |msg: &str| g(p, &["-c", "user.name=t", "-c", "user.email=t@t.invalid", "commit", "-q", "-m", msg]);
        c("base");
        let main = g(p, &["rev-parse", "HEAD"]);
        let mut shas = vec![main.clone()];
        for (name, file, text) in [
            ("a", "one.txt", "from a\n"),
            ("b", "two.txt", "from b\n"),
            ("c", "one.txt", "from c\n"),
        ] {
            g(p, &["checkout", "-q", "-b", name, &main]);
            std::fs::write(p.join(file), text).unwrap();
            g(p, &["add", "."]);
            c(name);
            shas.push(g(p, &["rev-parse", "HEAD"]));
        }
        g(p, &["checkout", "-q", "main"]);
        (d, [shas[0].clone(), shas[1].clone(), shas[2].clone(), shas[3].clone()])
    }

    /// The real merge, not a model of it: three real branches, the later one that touches the first one's file is the one named, and
    /// nothing was written to a ref or the checkout.
    #[test]
    fn git_merges_a_queue_of_real_branches_pairwise() {
        let (d, [main, a, b, c]) = repo();
        let git = crate::git::Git::new(d.path());
        let queue = vec![("a".to_string(), a), ("b".to_string(), b), ("c".to_string(), c)];
        let lines = pairwise(&main, &queue, &mut |x, y| git_merge(&git, x, y));
        assert_eq!(lines[0], Line::Ok("a".into()));
        assert_eq!(lines[1], Line::Ok("b".into()));
        assert_eq!(
            lines[2],
            Line::ConflictWith {
                branch: "c".into(),
                other: "a".into(),
                paths: vec!["one.txt".into()]
            }
        );
        assert_eq!(g(d.path(), &["status", "--porcelain"]), "");
        assert_eq!(g(d.path(), &["for-each-ref", "--format=%(refname)"]).lines().count(), 4);
        // No commit object was made: the history holds the four commits only.
        assert_eq!(g(d.path(), &["rev-list", "--all", "--count"]), "4");
    }

    /// Rule 85: a queue of n branches costs one git start per test merge, never more: n against main plus at most n(n-1)/2 pairs.
    #[test]
    fn the_preflight_spends_one_git_start_per_test_merge() {
        let (d, [main, a, b, c]) = repo();
        let git = crate::git::Git::new(d.path());
        let queue = vec![("a".to_string(), a), ("b".to_string(), b), ("c".to_string(), c)];
        let before = git.starts();
        let _ = pairwise(&main, &queue, &mut |x, y| git_merge(&git, x, y));
        // main-a, main-b, a-b, main-c, a-c (a conflict: b-c is not asked)
        assert_eq!(git.starts() - before, 5, "one start per test merge");
    }

    /// A world where each branch touches a set of files; two commits conflict when they share a file. `main` touches what is given.
    struct World {
        files: BTreeMap<String, BTreeSet<String>>,
        asked: Vec<(String, String)>,
        fail_on: Option<String>,
    }

    impl World {
        fn new(main: &[&str], branches: &[(&str, &[&str])]) -> World {
            let set = |fs: &[&str]| fs.iter().map(|f| (*f).to_string()).collect::<BTreeSet<_>>();
            let mut files = BTreeMap::from([("main".to_string(), set(main))]);
            for (b, fs) in branches {
                files.insert(format!("sha-{b}"), set(fs));
            }
            World {
                files,
                asked: Vec::new(),
                fail_on: None,
            }
        }
        fn merge(&mut self, a: &str, b: &str) -> Result<Probe, String> {
            self.asked.push((a.to_string(), b.to_string()));
            if self.fail_on.as_deref() == Some(b) {
                return Err("git merge-tree did not run".into());
            }
            let both: Vec<String> = self.files[a].intersection(&self.files[b]).cloned().collect();
            Ok(if both.is_empty() { Probe::Clean } else { Probe::Conflict(both) })
        }
    }

    fn queue(names: &[&str]) -> Vec<(String, String)> {
        names.iter().map(|n| ((*n).to_string(), format!("sha-{n}"))).collect()
    }

    #[test]
    fn two_branches_that_touch_different_files_are_both_ok() {
        let mut w = World::new(&[], &[("a", &["x"]), ("b", &["y"])]);
        let lines = pairwise("main", &queue(&["a", "b"]), &mut |p, q| w.merge(p, q));
        assert_eq!(lines, vec![Line::Ok("a".into()), Line::Ok("b".into())]);
    }

    #[test]
    fn a_branch_that_conflicts_with_main_is_told_so_and_does_not_hide_the_next() {
        let mut w = World::new(&["x"], &[("a", &["x"]), ("b", &["y"])]);
        let lines = pairwise("main", &queue(&["a", "b"]), &mut |p, q| w.merge(p, q));
        assert_eq!(
            lines,
            vec![
                Line::ConflictMain {
                    branch: "a".into(),
                    paths: vec!["x".into()]
                },
                Line::Ok("b".into())
            ]
        );
    }

    #[test]
    fn the_later_of_two_conflicting_queued_branches_is_named_with_the_earlier() {
        let mut w = World::new(&[], &[("a", &["x"]), ("b", &["y"]), ("c", &["x"])]);
        let lines = pairwise("main", &queue(&["a", "b", "c"]), &mut |p, q| w.merge(p, q));
        assert_eq!(lines[0], Line::Ok("a".into()));
        assert_eq!(lines[1], Line::Ok("b".into()));
        assert_eq!(
            lines[2],
            Line::ConflictWith {
                branch: "c".into(),
                other: "a".into(),
                paths: vec!["x".into()]
            }
        );
        assert_eq!(lines[2].to_string(), "c: conflict with a: x");
    }

    #[test]
    fn a_conflict_met_by_the_second_branch_only_leaves_the_first_ok_and_the_third_judged_on_its_own() {
        // b conflicts with a on x; c touches only b's other file z. c is judged against a and b both (the pairs are of queued branches,
        // the skipped one included, since which one is skipped is the landing's call).
        let mut w = World::new(&[], &[("a", &["x"]), ("b", &["x", "z"]), ("c", &["w"])]);
        let lines = pairwise("main", &queue(&["a", "b", "c"]), &mut |p, q| w.merge(p, q));
        assert_eq!(lines[0], Line::Ok("a".into()));
        assert!(matches!(&lines[1], Line::ConflictWith { branch, other, .. } if branch == "b" && other == "a"));
        assert_eq!(lines[2], Line::Ok("c".into()));
    }

    #[test]
    fn a_merge_that_could_not_run_is_not_measured_for_that_branch_only() {
        let mut w = World::new(&[], &[("a", &["x"]), ("b", &["y"])]);
        w.fail_on = Some("sha-a".into());
        let lines = pairwise("main", &queue(&["a", "b"]), &mut |p, q| w.merge(p, q));
        assert!(matches!(&lines[0], Line::NotMeasured { branch, .. } if branch == "a"));
        assert_eq!(lines[1], Line::Ok("b".into()));
    }

    #[test]
    fn each_branch_is_merged_with_main_and_with_each_earlier_one_once() {
        let mut w = World::new(&[], &[("a", &["x"]), ("b", &["y"]), ("c", &["z"])]);
        pairwise("main", &queue(&["a", "b", "c"]), &mut |p, q| w.merge(p, q));
        assert_eq!(w.asked.len(), 3 + 1 + 2);
    }
}
