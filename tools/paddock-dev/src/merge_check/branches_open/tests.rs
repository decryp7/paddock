//! `./dev branches open` on a real git repository: one branch in main, one open with a green record and one open and stale, plus
//! the budget (rule 85).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use std::cell::Cell;

const NOW: u64 = 1_800_000_000;
const DAY: u64 = 86_400;

/// A git of the fixture; `date` is the committer and author date of what it writes.
fn git(dir: &Path, date: u64, args: &[&str]) -> String {
    let when = format!("{date} +0000");
    let out = crate::git_env::git()
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_COMMITTER_DATE", &when)
        .env("GIT_AUTHOR_DATE", &when)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A commit on top of `parent` (a ref name) dated `date`, stored under the remote-tracking ref `origin/<name>`.
fn commit_on(dir: &Path, parent: &str, name: &str, date: u64) -> String {
    git(dir, date, &["checkout", "-q", "--detach", parent]);
    std::fs::write(dir.join(format!("{}.txt", name.replace('/', "_"))), name).unwrap();
    git(dir, date, &["add", "."]);
    git(dir, date, &["commit", "-q", "-m", name]);
    let sha = git(dir, date, &["rev-parse", "HEAD"]);
    git(dir, date, &["update-ref", &format!("refs/remotes/origin/{name}"), &sha]);
    sha
}

/// The repository: `origin/main`; `in-main` (merged into main); `open-green` and `open-stale` on
/// their own; and `sync/x`, a tool's ref that is never listed.
struct Fixture {
    dir: tempfile::TempDir,
    green_head: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    git(p, NOW - 30 * DAY, &["init", "-q", "-b", "scratch"]);
    git(p, NOW - 30 * DAY, &["commit", "-q", "--allow-empty", "-m", "root"]);
    git(p, NOW - 30 * DAY, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    commit_on(p, "origin/main", "in-main", NOW - 20 * DAY);
    git(
        p,
        NOW - 20 * DAY,
        &["update-ref", "refs/remotes/origin/main", "refs/remotes/origin/in-main"],
    );
    let green_head = commit_on(p, "origin/main", "open-green", NOW - 3 * DAY);
    commit_on(p, "origin/main", "open-stale", NOW - 12 * DAY);
    commit_on(p, "origin/main", "sync/x", NOW - DAY);
    Fixture { dir, green_head }
}

/// The real git, with canned pass records and a count of the git starts the listing makes.
struct Counted<'a> {
    real: Real<'a>,
    green: String,
    listed: Cell<usize>,
}

impl Source for Counted<'_> {
    fn not_in_base(&self, base: &str) -> Result<Vec<Listed>, String> {
        self.listed.set(self.listed.get() + 1);
        self.real.not_in_base(base)
    }
    fn worktrees(&self) -> Result<String, String> {
        Ok(format!(
            "worktree {}\nHEAD {}\nbranch refs/heads/open-green\nlocked owner=implementer:topic; branch=open-green; base=abc; created=2026-12-15T00:00:00Z; by=agent:x\n",
            self.real.root.display(),
            self.green
        ))
    }
    fn pass_record(&self, head: &str, _base: &str) -> Result<Option<String>, String> {
        Ok((head == self.green).then(|| format!("{}@1", &head[..12])))
    }
    fn trial_green(&self, _branch: &str, _head: &str) -> Option<bool> {
        None
    }
}

fn open_branches(src: &dyn Source, base: &str, now: u64, with_trials: bool) -> Result<Vec<Open>, String> {
    open_among(src, &src.not_in_base(base)?, base, now, with_trials)
}

fn counted(f: &Fixture) -> Counted<'_> {
    Counted {
        real: Real {
            root: f.dir.path(),
            trials: false,
            records: |_, _, _| Ok(None),
        },
        green: f.green_head.clone(),
        listed: Cell::new(0),
    }
}

#[test]
fn only_the_open_branches_are_listed_each_with_its_standing_owner_and_record() {
    let f = fixture();
    let src = counted(&f);
    let open = open_branches(&src, "origin/main", NOW, false).unwrap();
    let names: Vec<&str> = open.iter().map(|o| o.name.as_str()).collect();
    // `in-main` is in main, `sync/x` is a tool's ref: neither is listed.
    assert_eq!(names, ["open-green", "open-stale"], "{open:?}");
    let green = &open[0];
    assert_eq!(green.standing, Standing::Candidate);
    assert_eq!(green.owner.as_deref(), Some("implementer:topic"));
    assert!(
        matches!(&green.record, Record::PrePush(id) if id.ends_with("@1")),
        "{:?}",
        green.record
    );
    assert_eq!(green.days, 3);
    let stale = &open[1];
    assert_eq!(
        (stale.standing, stale.days, stale.owner.clone(), stale.record.clone()),
        (Standing::Stale, 12, None, Record::None)
    );
}

/// Positive controls (ER-33): hide each signal and its branch changes class. A recent commit makes the stale one work in progress, and a branch
/// that main loses is open.
#[test]
fn each_signal_moves_a_branch_between_the_classes() {
    let f = fixture();
    let src = counted(&f);
    let later = open_branches(&src, "origin/main", NOW - 11 * DAY, false).unwrap();
    assert_eq!(later.iter().find(|o| o.name == "open-stale").unwrap().standing, Standing::Working);
    let root = git(f.dir.path(), NOW, &["rev-parse", "origin/main~1"]);
    git(f.dir.path(), NOW, &["update-ref", "refs/remotes/origin/main", &root]);
    let open = open_branches(&counted(&f), "origin/main", NOW, false).unwrap();
    let names: Vec<&str> = open.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["in-main", "open-green", "open-stale"], "{open:?}");
}

/// What `ci trial-verdict` answers, by its state and its exit code: one contradicts the other, and it is no answer.
#[test]
fn a_trial_is_green_only_when_the_state_and_the_exit_code_say_so() {
    let said = |state: &str| format!("::notice::looked\n{{\"ok\": true, \"state\": \"{state}\"}}\n");
    assert_eq!(trial_said(Some(0), &said("green")), Ok(true));
    for (state, code) in [("red", 5), ("running", 6), ("no-run", 6)] {
        assert_eq!(trial_said(Some(code), &said(state)), Ok(false), "{state}");
    }
    for (state, code) in [
        ("green", Some(5)),
        ("green", None),
        ("red", Some(0)),
        ("not-measured", Some(6)),
        ("purple", Some(0)),
    ] {
        assert!(trial_said(code, &said(state)).is_err(), "{state} {code:?}");
    }
    assert!(trial_said(Some(0), "").is_err());
    let cut = trial_said(Some(0), "{\"state\": \"gre").unwrap_err();
    assert!(cut.contains("is no JSON"), "{cut}");
}

/// Without the token the reader can't look, and says so in `why`. That is what a person needs to read, not the state's name.
#[test]
fn a_trial_that_was_not_measured_says_why() {
    let printed = r#"{"state":"not-measured","run":null,"why":"GITEA_TOKEN is not set, so the runs cannot be read"}"#;
    assert_eq!(
        trial_said(Some(6), printed),
        Err("GITEA_TOKEN is not set, so the runs cannot be read".to_string())
    );
}

/// A pre-push record that does not count is shown with its reason: "no green record" alone would send its owner to work again.
#[test]
fn a_record_that_does_not_count_says_why() {
    let f = fixture();
    let src = Real {
        root: f.dir.path(),
        trials: false,
        records: |_, _, _| Err("the pass record x cannot be read".into()),
    };
    let open = open_branches(&src, "origin/main", NOW, false).unwrap();
    assert_eq!(open[0].standing, Standing::Working);
    assert!(
        line(&open[0]).ends_with("no green record: the pass record x cannot be read"),
        "{}",
        line(&open[0])
    );
}

/// Rule 85: one `for-each-ref`, whatever the number of branches.
#[test]
fn the_refs_cost_one_git_start() {
    let f = fixture();
    for n in 0..10 {
        commit_on(f.dir.path(), "origin/main", &format!("extra-{n}"), NOW - DAY);
    }
    let src = counted(&f);
    let open = open_branches(&src, "origin/main", NOW, false).unwrap();
    assert_eq!(open.len(), 12);
    assert_eq!(src.listed.get(), 1);
}

#[test]
fn a_lock_note_without_an_owner_names_none() {
    let own = owners(
        "worktree /w\nHEAD abc\nbranch refs/heads/x\nlocked free text, no owner note\n\nworktree /v\nHEAD def\nbranch refs/heads/y\n",
    );
    assert!(own.is_empty(), "{own:?}");
}

#[test]
fn the_measurement_branches_are_counted_with_the_age_of_the_oldest() {
    let branch = |name: &str, days: u64| Listed {
        full: format!("refs/remotes/origin/{name}"),
        name: name.to_string(),
        head: "abc".to_string(),
        date: NOW - days * DAY,
    };
    let mut all = vec![branch("fix/a", 30), branch("trial/b", 40)];
    assert_eq!(measurements(&all, "origin/main", NOW), None);
    all.push(branch("measure/x", 3));
    let one = measurements(&all, "origin/main", NOW).unwrap();
    assert!(
        one.starts_with("1 measure/* branch holds commits that origin/main lacks, the oldest 3 d old"),
        "{one}"
    );
    all.push(branch("measure/y", 12));
    let two = measurements(&all, "origin/main", NOW).unwrap();
    assert!(
        two.starts_with("2 measure/* branches hold commits that origin/main lacks, the oldest 12 d old"),
        "{two}"
    );
}
