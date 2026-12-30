use super::super::known::Lookups;
use super::super::{PrePushArgs, Pushed, command_in};
use crate::git::git_text;
use std::path::{Path, PathBuf};

/// A new ref `w` at `tip` pushed to `remote`: the shape most tests here need.
fn choose_base(root: &Path, remote: Option<&str>, tip: &str, look: &dyn Lookups) -> (String, String) {
    let p = Pushed {
        local_ref: "refs/heads/w".into(),
        sha: tip.into(),
        remote_ref: "refs/heads/w".into(),
        remote_sha: "0".repeat(40),
    };
    super::super::choose_base(root, &p, remote, "origin/main", &AllProven(look))
}

/// [`choose_base`] with the evidence rule as the lookups say it (decision 550, review P1-4).
fn choose_base_strict(root: &Path, remote: Option<&str>, tip: &str, look: &dyn Lookups) -> (String, String) {
    let p = Pushed {
        local_ref: "refs/heads/w".into(),
        sha: tip.into(),
        remote_ref: "refs/heads/w".into(),
        remote_sha: "0".repeat(40),
    };
    super::super::choose_base(root, &p, remote, "origin/main", look)
}

/// `git ls-remote` as the remote would answer it: a fixed text or unreachable.
pub struct Remote(pub Option<String>);
impl Lookups for Remote {
    fn ls_remote(&self, _: &str) -> Option<String> {
        self.0.clone()
    }
    /// A complete green CI run on every branch tip the remote lists (the evidence a base needs, decision 550); none for a remote that cannot
    /// be read. [`Unproven`] is the same remote with no run on any of them.
    fn ci_green(&self, sha: &str) -> Result<u64, String> {
        match &self.0 {
            Some(listing) if listing.contains(sha) => Ok(1),
            _ => Err("no run".into()),
        }
    }
    fn landing(&self, _: &str) -> crate::pre_push::train_split::Landing {
        crate::pre_push::train_split::Landing::NotHeld("no run".into())
    }
    fn mains_tool(&self) -> Result<(), String> {
        Ok(())
    }
}
/// `inner` with a complete green CI run on every commit: the tests of which candidate is nearest do not ask for evidence.
pub struct AllProven<'a>(pub &'a dyn Lookups);
impl Lookups for AllProven<'_> {
    fn ls_remote(&self, remote: &str) -> Option<String> {
        self.0.ls_remote(remote)
    }
    fn ci_green(&self, _: &str) -> Result<u64, String> {
        Ok(1)
    }
    fn landing(&self, sha: &str) -> crate::pre_push::train_split::Landing {
        self.0.landing(sha)
    }
    fn mains_tool(&self) -> Result<(), String> {
        self.0.mains_tool()
    }
}
/// A remote whose branches nobody proved: no pass record and no complete green CI run (review P1-4).
pub struct Unproven<'a>(pub &'a Remote);
impl Lookups for Unproven<'_> {
    fn ls_remote(&self, remote: &str) -> Option<String> {
        self.0.ls_remote(remote)
    }
    fn ci_green(&self, _: &str) -> Result<u64, String> {
        Err("no run".into())
    }
    fn landing(&self, sha: &str) -> crate::pre_push::train_split::Landing {
        self.0.landing(sha)
    }
    fn mains_tool(&self) -> Result<(), String> {
        self.0.mains_tool()
    }
}
/// The remote's branches as `ls-remote` text, from refs/remotes/origin/* of the fixture (the sha each ref points at).
pub fn live(r: &Path) -> Remote {
    let refs = git_text(r, &["for-each-ref", "--format=%(objectname)\t%(refname)", "refs/remotes/origin/"]).unwrap();
    Remote(Some(
        refs.lines()
            .map(|l| l.replacen("refs/remotes/origin/", "refs/heads/", 1) + "\n")
            .collect(),
    ))
}

/// main: m1; train (origin/train/t): m1-t1-t2.
fn repo() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let r = d.path().join("r");
    std::fs::create_dir(&r).unwrap();
    for a in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "t@t"],
        &["config", "user.name", "t"],
    ] {
        git_text(&r, a).unwrap();
    }
    commit(&r, "m1");
    git_text(&r, &["update-ref", "refs/remotes/origin/main", "HEAD"]).unwrap();
    git_text(&r, &["checkout", "-q", "-b", "train"]).unwrap();
    commit(&r, "t1");
    commit(&r, "t2");
    git_text(&r, &["update-ref", "refs/remotes/origin/train/t", "HEAD"]).unwrap();
    (d, r)
}
fn commit(r: &Path, f: &str) {
    std::fs::write(r.join(f), f).unwrap();
    git_text(r, &["add", f]).unwrap();
    git_text(r, &["commit", "-q", "-m", f]).unwrap();
}
fn sha(r: &Path, rev: &str) -> String {
    git_text(r, &["rev-parse", rev]).unwrap().trim().to_string()
}

#[test]
fn a_branch_made_from_a_train_branch_is_measured_from_the_trains_live_tip() {
    let (_d, r) = repo();
    let train = sha(&r, "origin/train/t");
    commit(&r, "w1");
    let (base, why) = choose_base(&r, Some("origin"), &sha(&r, "HEAD"), &live(&r));
    assert_eq!(base, train, "{why}");
    assert!(
        why.contains("train/t") && why.contains("fewest new commits, 1") && why.contains("live"),
        "{why}"
    );
}

/// A branch of the remote that git can't read gives no base, and the first lines of the check say so.
#[test]
fn a_base_that_git_cannot_read_is_named_and_not_used() {
    let (_d, r) = repo();
    commit(&r, "w1");
    let tip = sha(&r, "HEAD");
    let remote = live(&r);
    std::fs::write(r.join(".git/refs/remotes/origin/main"), "").unwrap();
    let (_, why) = choose_base(&r, Some("origin"), &tip, &remote);
    assert!(why.contains("not known, so no base from it") && why.contains("broken ref"), "{why}");
}

#[test]
fn a_branch_made_from_main_is_measured_from_main() {
    let (_d, r) = repo();
    let main = sha(&r, "origin/main");
    git_text(&r, &["checkout", "-q", "-b", "w", "origin/main"]).unwrap();
    commit(&r, "w1");
    let (base, _) = choose_base(&r, Some("origin"), &sha(&r, "HEAD"), &live(&r));
    // Main and the train are equally far (one new commit): the train wins the tie, and both give main as the merge base.
    let mb = git_text(&r, &["merge-base", &base, "HEAD"]).unwrap();
    assert_eq!(mb.trim(), main);
}

#[test]
fn main_merged_into_a_train_based_branch_is_still_measured_from_the_train() {
    let (_d, r) = repo();
    let train = sha(&r, "origin/train/t");
    git_text(&r, &["checkout", "-q", "main"]).unwrap();
    commit(&r, "m2");
    git_text(&r, &["update-ref", "refs/remotes/origin/main", "HEAD"]).unwrap();
    git_text(&r, &["checkout", "-q", "-b", "w", "origin/train/t"]).unwrap();
    commit(&r, "w1");
    git_text(&r, &["merge", "-q", "--no-edit", "origin/main"]).unwrap();
    let (base, why) = choose_base(&r, Some("origin"), &sha(&r, "HEAD"), &live(&r));
    assert_eq!(base, train, "{why}");
}

#[test]
fn an_unreachable_remote_or_no_remote_uses_the_remote_tracking_refs_and_says_so() {
    let (_d, r) = repo();
    let train = sha(&r, "origin/train/t");
    commit(&r, "w1");
    let tip = sha(&r, "HEAD");
    let main = sha(&r, "origin/main");
    // Not checked live, a train ref main does not hold may be gone from the remote: only main (or the upstream) counts.
    let (base, why) = choose_base(&r, Some("origin"), &tip, &Remote(None));
    assert_eq!(base, main, "{why}");
    assert!(
        why.contains("could not be read, so the remote-tracking refs are not checked live")
            && why.contains("origin/main (remote-tracking ref, not checked live; main or the upstream holds it)")
            && why.contains("skipped 1 remote-tracking ref(s)"),
        "{why}"
    );
    let (base, why) = choose_base(&r, None, &tip, &live(&r));
    assert_eq!((base.as_str(), why.contains("no remote was named")), (main.as_str(), true), "{why}");
    // The train as the branch's upstream: it counts.
    git_text(&r, &["config", "remote.origin.url", "/nowhere"]).unwrap();
    git_text(&r, &["config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"]).unwrap();
    git_text(&r, &["config", "branch.train.remote", "origin"]).unwrap();
    git_text(&r, &["config", "branch.train.merge", "refs/heads/train/t"]).unwrap();
    let p = Pushed {
        local_ref: "refs/heads/train".into(),
        sha: tip.clone(),
        remote_ref: "refs/heads/w".into(),
        remote_sha: "0".repeat(40),
    };
    let (base, why) = super::super::choose_base(&r, &p, Some("origin"), "origin/main", &AllProven(&Remote(None)));
    assert_eq!(base, train, "{why}");
    git_text(&r, &["config", "--unset", "branch.train.merge"]).unwrap();
    // A remote-tracking ref the live list no longer has (deleted or force-pushed) is stale: skipped, said so; then origin/main.
    let (base, why) = choose_base(
        &r,
        Some("origin"),
        &tip,
        &Remote(Some(format!("{}\trefs/heads/x\n", "1".repeat(40)))),
    );
    assert_eq!(base, sha(&r, "origin/main"), "{why}");
    assert!(
        why.contains("skipped 2 remote-tracking ref(s) the remote may no longer have"),
        "{why}"
    );
    // The remote moved a branch on to a commit this clone has: its older remote-tracking ref still counts.
    let (base, why) = choose_base(&r, Some("origin"), &tip, &Remote(Some(format!("{tip}\trefs/heads/train/t\n"))));
    assert_eq!(base, train, "{why}");
    assert!(why.contains("the remote has moved on from it (live)"), "{why}");
    // Nothing usable at all: origin/main, said so.
    git_text(&r, &["update-ref", "-d", "refs/remotes/origin/train/t"]).unwrap();
    git_text(&r, &["update-ref", "-d", "refs/remotes/origin/main"]).unwrap();
    let (base, why) = choose_base(&r, Some("origin"), &tip, &Remote(None));
    assert_eq!(base, "origin/main", "{why}");
    assert!(why.contains("measuring from origin/main"), "{why}");
}

/// A branch deleted on the remote keeps its remote-tracking ref until a prune. With the remote unreadable it must not be the
/// base: its commits may be gone, and measuring from it would leave them unchecked.
#[test]
fn a_stale_ref_of_a_branch_deleted_on_the_remote_is_no_base_when_the_remote_cannot_be_read() {
    let (_d, r) = repo();
    commit(&r, "gone1");
    let gone = sha(&r, "HEAD");
    git_text(&r, &["update-ref", "refs/remotes/origin/feat/gone", &gone]).unwrap();
    commit(&r, "w1");
    let tip = sha(&r, "HEAD");
    let (base, why) = choose_base(&r, Some("origin"), &tip, &Remote(None));
    assert_ne!(base, gone, "{why}");
    assert_eq!(base, sha(&r, "origin/main"), "{why}");
    assert!(why.contains("feat/gone"), "the skipped ref is named: {why}");
    // Live, the listing without it says the same.
    let listing = format!("{}\trefs/heads/main\n", sha(&r, "origin/main"));
    let (base, why) = choose_base(&r, Some("origin"), &tip, &Remote(Some(listing)));
    assert_eq!(base, sha(&r, "origin/main"), "{why}");
}

#[test]
fn every_pushed_commit_already_on_the_remote_is_never_an_empty_pass_it_measures_from_the_next_base() {
    let (_d, r) = repo();
    let two = sha(&r, "origin/train/t");
    let (base, why) = choose_base(&r, Some("origin"), &two, &live(&r));
    assert_eq!(base, sha(&r, "origin/main"), "{why}");
    assert!(why.contains("already on origin/train/t") && why.contains("no evidence"), "{why}");
    // A commit already pushed under another branch name keeps the base that branch was measured from (its pass record stays
    // valid), never main.
    commit(&r, "w1");
    let w1 = sha(&r, "HEAD");
    git_text(&r, &["update-ref", "refs/remotes/origin/fix/x", &w1]).unwrap();
    let (base, why) = choose_base(&r, Some("origin"), &w1, &live(&r));
    assert_eq!(base, two, "{why}");
}

/// The hook's command for a push to origin from `root`, as a dry run.
fn dry_push(root: &Path) -> PrePushArgs {
    PrePushArgs {
        priority: None,
        root: Some(root.to_path_buf()),
        base: None,
        remote: Some("origin".into()),
        only: vec![],
        dry_run: true,
        files: vec![],
        refs_from_stdin: true,
        all_apps: false,
        accept_not_measured: vec![],
        no_reuse: false,
        tree_tool: None,
        set: Default::default(),
    }
}

#[test]
fn graph_a_push_already_on_the_remote_without_evidence_runs_the_checks_instead_of_nothing_to_check() {
    let (_d, r) = repo();
    let two = sha(&r, "origin/train/t");
    let args = dry_push(&r);
    let line = format!("refs/heads/x {two} refs/heads/feat/x {}\n", "0".repeat(40));
    let got = command_in(
        &args,
        &r,
        &line,
        &live(&r),
        crate::local_sccache::Lazy::off(),
        Some(&super::Fake::default()),
    );
    assert!(got.as_ref().map_or(true, |rep| !rep.text.contains("nothing to check")), "{got:?}");
    // It lists and runs nothing, so it takes no place among the kept logs of the pushes (each push asks main's tool for one, roadmap 1910).
    let logs = r.join(".git/paddock-pre-push/logs");
    let there = paddock_env::there(logs.metadata());
    assert!(
        matches!(there, paddock_env::There::No),
        "a dry run made {}: {there:?}",
        logs.display()
    );
}

/// A reservation holds a blob and is pushed without a gate. An object that git cannot name is no blob, so that push gets the whole gate.
#[test]
fn an_object_that_git_cannot_look_at_is_no_reservation() {
    let (_d, r) = repo();
    std::fs::write(r.join("claim"), "x\n").unwrap();
    let blob = git_text(&r, &["hash-object", "-w", "claim"]).unwrap().trim().to_string();
    let nothing_to_check = |sha: &str| {
        let args = dry_push(&r);
        let line = format!("refs/x {sha} refs/paddock/check-ids/C9 {}\n", "0".repeat(40));
        let exec = super::Fake::default();
        let got = command_in(&args, &r, &line, &live(&r), crate::local_sccache::Lazy::off(), Some(&exec));
        got.is_ok_and(|report| report.text.contains("nothing to check"))
    };
    assert!(nothing_to_check(&blob), "the control: a blob");
    assert!(!nothing_to_check(&"a".repeat(40)));
}

/// Review P1-4 (ER-33): a branch of the remote nobody proved is no base. With the diff measured from it, rows the push is due to run were
/// skipped as "nothing but documentation" (bx's pushes, both measured from `origin/fix/one-merge-path`). The control: the same branch with a
/// complete green CI run is the base, as before.
#[test]
fn an_unproven_branch_on_origin_is_no_base_and_a_proven_one_is() {
    let (_d, r) = repo();
    let main = sha(&r, "origin/main");
    let train = sha(&r, "origin/train/t");
    // A docs commit on top of the unproven train: the code of t1 and t2 is still new for this push.
    commit(&r, "docs.md");
    let tip = sha(&r, "HEAD");
    let remote = live(&r);
    let (base, why) = choose_base_strict(&r, Some("origin"), &tip, &Unproven(&remote));
    assert_eq!(base, main, "{why}");
    assert!(why.contains("no evidence"), "{why}");
    // The control: with a complete green CI run on the train's tip it is the base, as before.
    let (base, why) = choose_base_strict(&r, Some("origin"), &tip, &remote);
    assert_eq!(base, train, "{why}");
}

/// The bx shape: the member branch is on origin, and the pushed commit is the same tree under a new merge commit (main merged in with its
/// tree unchanged). Measured from the member branch it has 0 changed files; unproven, it is measured from main and sees the member's code.
#[test]
fn the_same_tree_under_a_new_merge_commit_is_measured_from_main_not_from_the_member_branch() {
    let (_d, r) = repo();
    let main = sha(&r, "origin/main");
    git_text(&r, &["checkout", "-q", "main"]).unwrap();
    commit(&r, "m2");
    git_text(&r, &["update-ref", "refs/remotes/origin/main", "HEAD"]).unwrap();
    git_text(&r, &["checkout", "-q", "train"]).unwrap();
    git_text(&r, &["merge", "-q", "--no-edit", "-s", "ours", "origin/main"]).unwrap();
    let tip = sha(&r, "HEAD");
    assert_eq!(
        git_text(&r, &["rev-parse", "HEAD^{tree}"]),
        git_text(&r, &["rev-parse", "origin/train/t^{tree}"]),
        "the same tree"
    );
    let remote = live(&r);
    let (base, why) = choose_base_strict(&r, Some("origin"), &tip, &Unproven(&remote));
    let new_main = sha(&r, "origin/main");
    assert!(base == new_main || base == main, "measured from main, not the member branch: {why}");
    assert_ne!(base, sha(&r, "origin/train/t"), "{why}");
}
