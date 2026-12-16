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
    super::super::choose_base(root, &p, remote, "origin/main", look)
}

/// `git ls-remote` as the remote would answer it: a fixed text or unreachable.
pub struct Remote(pub Option<String>);
impl Lookups for Remote {
    fn ls_remote(&self, _: &str) -> Option<String> {
        self.0.clone()
    }
    fn ci_green(&self, _: &str) -> Result<u64, String> {
        Err("no run".into())
    }
    fn landing(&self, _: &str) -> crate::pre_push::train_split::Landing {
        crate::pre_push::train_split::Landing::NotHeld("no run".into())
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
    let (base, why) = super::super::choose_base(&r, &p, Some("origin"), "origin/main", &Remote(None));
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

#[test]
fn graph_a_push_already_on_the_remote_without_evidence_runs_the_checks_instead_of_nothing_to_check() {
    let (_d, r) = repo();
    let two = sha(&r, "origin/train/t");
    let args = PrePushArgs {
        root: Some(r.clone()),
        base: None,
        remote: Some("origin".into()),
        only: vec![],
        dry_run: true,
        files: vec![],
        refs_from_stdin: true,
        member_gate: false,
        all_apps: false,
        accept_not_measured: vec![],
        no_reuse: false,
        overlap_since: None,
        slow_held_by: None,
        set: Default::default(),
        cancel_ci_run: None,
        priority: Default::default(),
    };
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
}
