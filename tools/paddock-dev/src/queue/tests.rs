// ci-runs-reader: the queue tests script verdicts and only compare a job-page link of the runs API in a fix item
//! The queue's tick against an in-memory Gitea (the ledger's fake), real git in temporary repositories (a bare origin, the
//! queue's checkout and an author's checkout) and a scripted CI and gates. No real server, no network (ER-14).

use super::ports::*;
use super::real::{self, GitTrain, GiteaLedger, MergeCheckFn};
use super::tick::inputs_for;
use super::tick::{Env, Ports, Tick, tick};
use crate::ci_runs::verdict::Verdict;
use crate::pr::fake::FakeGitea;
use crate::pr::gitea::{Api, Pull};
use crate::pr::labels;
use paddock_testkit::TestCommand;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = crate::git_env::git()
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A bare origin with `main`, the queue's checkout and an author's checkout.
struct Repos {
    _tmp: tempfile::TempDir,
    origin: PathBuf,
    queue: PathBuf,
    author: PathBuf,
}

impl Repos {
    fn new() -> Repos {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin.git");
        let (queue, author) = (tmp.path().join("queue"), tmp.path().join("author"));
        crate::git_env::git()
            .args(["init", "--quiet", "--bare", "-b", "main"])
            .arg(&origin)
            .output()
            .unwrap();
        let o = origin.to_str().unwrap();
        for d in [&queue, &author] {
            crate::git_env::git().args(["clone", "--quiet", o]).arg(d).output().unwrap();
        }
        std::fs::create_dir_all(author.join("crates/x")).unwrap();
        std::fs::write(author.join("crates/x/lib.rs"), "fn x() {}\n").unwrap();
        std::fs::write(author.join("README.md"), "readme\n").unwrap();
        git(&author, &["checkout", "--quiet", "-B", "main"]);
        git(&author, &["add", "."]);
        git(&author, &["commit", "--quiet", "-m", "chore: start"]);
        git(&author, &["push", "--quiet", "origin", "main"]);
        Repos {
            _tmp: tmp,
            origin,
            queue,
            author,
        }
    }

    /// A branch from main with one commit that adds `file`; returns its head.
    fn branch(&self, name: &str, file: &str) -> String {
        git(&self.author, &["checkout", "--quiet", "-B", name, "origin/main"]);
        let path = self.author.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{name}\n")).unwrap();
        git(&self.author, &["add", "."]);
        git(&self.author, &["commit", "--quiet", "-m", &format!("feat: {name}")]);
        git(&self.author, &["push", "--quiet", "origin", name]);
        git(&self.author, &["rev-parse", "HEAD"])
    }

    fn origin_ref(&self, r: &str) -> String {
        git(&self.origin, &["rev-parse", r])
    }

    fn main_has(&self, file: &str) -> bool {
        crate::git_env::git()
            .arg("-C")
            .arg(&self.origin)
            .args(["cat-file", "-e", &format!("main:{file}")])
            .output()
            .unwrap()
            .status
            .success()
    }
}

/// The real git adapter with the planner's answer replaced by a table (the planner needs the whole repository).
struct TestTrain {
    inner: GitTrain,
    reach: BTreeMap<String, BTreeSet<String>>,
    workflows: Vec<String>,
}

impl Train for TestTrain {
    fn fetch(&mut self, b: &[String]) -> Result<(), String> {
        self.inner.fetch(b)
    }
    fn main_head(&mut self) -> Result<String, String> {
        self.inner.main_head()
    }
    fn train_head(&mut self) -> Result<Option<String>, String> {
        self.inner.train_head()
    }
    fn marker(&mut self, h: &str) -> Result<Option<Marker>, String> {
        self.inner.marker(h)
    }
    fn contains(&mut self, a: &str, d: &str) -> Result<bool, String> {
        self.inner.contains(a, d)
    }
    fn build(&mut self, m: &str, p: &[Pull], k: &Marker) -> Result<Built, String> {
        self.inner.build(m, p, k)
    }
    fn pr_files(&mut self, m: &str, h: &str) -> Result<Vec<String>, String> {
        self.inner.pr_files(m, h)
    }
    fn verify_train(&mut self, b: Option<&str>, h: &str, p: &[TrainMember], m: &Marker) -> Result<Option<String>, String> {
        self.inner.verify_train(b, h, p, m)
    }
    fn affected(&mut self, _main: &str, head: &str) -> Result<BTreeSet<String>, String> {
        Ok(self.reach.get(head).cloned().unwrap_or_default())
    }
    fn reached_workflows(&mut self, _m: &str, _h: &str) -> Result<Vec<String>, String> {
        Ok(self.workflows.clone())
    }
    fn push_train(&mut self, h: &str, o: Option<&str>) -> Result<(), String> {
        self.inner.push_train(h, o)
    }
    fn land(&mut self, h: &str) -> Result<(), String> {
        self.inner.land(h)
    }
}

struct FakeCi {
    /// The runs the server has: id to `(workflow, head, state)`. A run the queue started and no test scripted is running.
    runs: BTreeMap<u64, (String, String, RunState)>,
    verdicts: BTreeMap<(String, String), Verdict>,
    workflows_dispatched: Vec<String>,
    busy: Option<String>,
    /// A guard refuses the dispatch: why, and whether it measured.
    refused: Option<(String, bool)>,
    /// The dispatch is sent but its run is not found.
    lost: Option<String>,
    /// The id the server gives the next dispatched run.
    next_run: u64,
    dispatched: Vec<Vec<(String, String)>>,
    failures: BTreeMap<u64, Vec<Failure>>,
}

impl FakeCi {
    fn new() -> FakeCi {
        FakeCi {
            runs: BTreeMap::new(),
            verdicts: BTreeMap::new(),
            workflows_dispatched: Vec::new(),
            busy: None,
            refused: None,
            lost: None,
            next_run: 8001,
            dispatched: Vec::new(),
            failures: BTreeMap::new(),
        }
    }
}

impl Ci for FakeCi {
    fn run(&mut self, wf: &str, head: &str, id: u64) -> Result<CiRun, String> {
        match self.runs.get(&id) {
            Some((w, h, state)) if w == wf && h == head => Ok(CiRun { id, state: state.clone() }),
            Some((w, h, _)) => Err(format!("run {id} is {w} on {h}, not {wf} on {head}")),
            None => Ok(CiRun {
                id,
                state: RunState::Running,
            }),
        }
    }
    fn verdict(&mut self, wf: &str, head: &str) -> Verdict {
        self.verdicts
            .get(&(wf.to_string(), head.to_string()))
            .cloned()
            .unwrap_or(Verdict::NotMeasured("no verdict scripted".into()))
    }
    fn dispatch(&mut self, wf: &str, inputs: &[(String, String)]) -> Result<Sent, String> {
        if let Some(who) = &self.busy {
            return Ok(Sent::Busy(who.clone()));
        }
        if let Some((why, measured)) = &self.refused {
            return Ok(Sent::Refused {
                why: why.clone(),
                measured: *measured,
            });
        }
        self.workflows_dispatched.push(wf.to_string());
        self.dispatched.push(inputs.to_vec());
        if let Some(why) = &self.lost {
            return Ok(Sent::Lost(why.clone()));
        }
        let run = self.next_run;
        self.next_run += 1;
        Ok(Sent::Yes { run })
    }
    fn failures(&mut self, run: u64) -> Result<Vec<Failure>, String> {
        self.failures
            .get(&run)
            .cloned()
            .ok_or_else(|| format!("no failures scripted for {run}"))
    }
}

/// A ledger that lets a test change what a later read of the pull requests sees (a hold set, or a head pushed, while a tick was
/// running).
struct Hooked<'a> {
    inner: GiteaLedger<'a>,
    reads: usize,
    on_read: Option<fn(usize, &mut Vec<Pull>)>,
    /// Refuse every comment (the ledger cannot record).
    fail_comment: bool,
}

impl Ledger for Hooked<'_> {
    fn open_pulls(&mut self) -> Result<Vec<Pull>, String> {
        self.reads += 1;
        let mut p = self.inner.open_pulls()?;
        if let Some(f) = self.on_read {
            f(self.reads, &mut p);
        }
        Ok(p)
    }
    fn relabel(&mut self, n: u64, c: &[&str]) -> Result<(), String> {
        self.inner.relabel(n, c)
    }
    fn comment(&mut self, n: u64, t: &str) -> Result<(), String> {
        if self.fail_comment {
            return Err("HTTP 503".into());
        }
        self.inner.comment(n, t)
    }
    fn comments(&mut self, n: u64) -> Result<Vec<String>, String> {
        self.inner.comments(n)
    }
    fn approved_head(&mut self, pr: &Pull) -> Result<bool, String> {
        self.inner.approved_head(pr)
    }
    fn closed_held(&mut self) -> Result<Vec<u64>, String> {
        self.inner.closed_held()
    }
}

fn no_reach(_: &Path, _: &str, _: &str) -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({"all": false}))
}

/// The merge check of a scenario that is not about the merge check: every merge is clean. The real check runs about 25 git
/// children per merge, a third of a scenario's git calls, and a git child cost 0.11 to 0.15 s on the Windows runner (runs 8054,
/// 8110), which took scenarios to nextest's 60 s limit; its own tests (`merge_check`) cover it, and
/// `one_green_pull_request_is_built_dispatched_and_landed`, the conflict test and every `GitTrain::open` scenario still run the
/// real one through the queue (docs/benchmarks.md, "Queue scenario tests: git children per test").
fn no_answers(_: &Path, _: &str) -> Result<Vec<String>, String> {
    Ok(Vec::new())
}

fn merges_clean(_: &crate::merge_check::Request) -> Result<paddock_cli::Report, paddock_cli::CliError> {
    Ok(paddock_cli::Report::new(serde_json::json!({}), "clean"))
}

struct World {
    repos: Repos,
    gitea: FakeGitea,
    known: Vec<labels::LabelSpec>,
    reach: BTreeMap<String, BTreeSet<String>>,
    ci: FakeCi,
    workflows: Vec<String>,
    /// The train's merge check: [`merges_clean`] unless the test is about the merge check or sets the real one.
    merge_check: MergeCheckFn,
    /// The train's reader of a merge's own answers: [`no_answers`] unless the test is about them (the real one costs git children as
    /// the merge check does).
    answers: real::AnswersFn,
    on_read: Option<fn(usize, &mut Vec<Pull>)>,
    /// The ledger refuses comments.
    fail_comment: bool,
    /// Run the tick on a real `GitTrain::open` (its own clone under this folder) instead of the table-driven one.
    real_train: Option<PathBuf>,
    /// The planner of the real train.
    planner: real::PlannerFn,
}

impl World {
    fn new() -> World {
        let known = labels::parse(include_str!("../../../../.gitea/labels.toml"), &[]).unwrap();
        let mut gitea = FakeGitea::default();
        for k in &known {
            gitea.label(&k.name, "#ededed", k.exclusive_scope().is_some());
        }
        World {
            repos: Repos::new(),
            gitea,
            known,
            reach: BTreeMap::new(),
            ci: FakeCi::new(),
            workflows: vec!["ci.yml".into()],
            merge_check: merges_clean,
            answers: no_answers,
            on_read: None,
            fail_comment: false,
            real_train: None,
            planner: no_reach,
        }
    }

    /// An approved pull request of a new branch that adds `file`, reaching `projects`.
    fn approved(&mut self, number: u64, file: &str, projects: &[&str]) -> String {
        let name = format!("feat/pr{number}");
        let head = self.repos.branch(&name, file);
        self.gitea.pull(number, &name, &head, "open", None, &["state/approved"]);
        self.approve(number, &head);
        self.reach.insert(head.clone(), projects.iter().map(|s| s.to_string()).collect());
        head
    }

    /// An approving review of `head` by a reviewer.
    fn approve(&mut self, number: u64, head: &str) {
        self.gitea.reviews.push((
            number,
            serde_json::json!({"id": self.gitea.reviews.len() + 1, "user": {"login": "review-bot"}, "state": "APPROVED", "commit_id": head, "dismissed": false, "official": true}),
        ));
    }

    fn labels_of(&self, number: u64) -> Vec<String> {
        let p = self.gitea.pulls.iter().find(|p| p["number"] == number).unwrap();
        p["labels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["name"].as_str().unwrap().to_string())
            .collect()
    }

    fn comments_of(&self, number: u64) -> Vec<String> {
        self.gitea
            .comments
            .iter()
            .filter(|(n, _)| *n == number)
            .map(|(_, t)| t.clone())
            .collect()
    }

    /// The comments of a pull request other than the queue's run records.
    fn notes_of(&self, number: u64) -> Vec<String> {
        self.comments_of(number)
            .into_iter()
            .filter(|c| super::tick::parse_record(c).is_none())
            .collect()
    }

    fn main(&self) -> String {
        self.repos.origin_ref("refs/heads/main")
    }

    fn train_head(&self) -> String {
        self.repos.origin_ref("refs/heads/train/queue")
    }

    fn tick_at(&mut self, hour: u32) -> Tick {
        self.tick_hour(Some(hour))
    }

    fn tick_hour(&mut self, hour: Option<u32>) -> Tick {
        self.try_tick_hour(hour).unwrap()
    }

    fn try_tick_hour(&mut self, hour: Option<u32>) -> Result<Tick, String> {
        let mut api_http = std::mem::take(&mut self.gitea);
        let result = {
            let mut ledger = Hooked {
                inner: GiteaLedger {
                    api: Api::new(&mut api_http, FakeGitea::SERVER, FakeGitea::REPO, "t"),
                    known: self.known.clone(),
                },
                reads: 0,
                on_read: self.on_read,
                fail_comment: self.fail_comment,
            };
            let mut table = TestTrain {
                inner: {
                    let mut g = GitTrain::for_clone(self.repos.queue.clone(), self.repos.origin.to_str().unwrap());
                    g.merge_check = self.merge_check;
                    g.answers = self.answers;
                    g
                },
                reach: self.reach.clone(),
                workflows: self.workflows.clone(),
            };
            let mut real = self.real_train.as_ref().map(|scratch| {
                let mut g = GitTrain::open(self.repos.origin.to_str().unwrap(), scratch, None, false, true).unwrap();
                g.planner = self.planner;
                g
            });
            let train: &mut dyn Train = match real.as_mut() {
                Some(g) => g,
                None => &mut table,
            };
            let mut ports = Ports {
                ledger: &mut ledger,
                train,
                ci: &mut self.ci,
            };
            tick(&mut ports, &Env { hour })
        };
        self.gitea = api_http;
        result
    }

    fn tick(&mut self) -> Tick {
        self.tick_at(12)
    }

    fn run(&mut self, head: &str, id: u64, state: RunState) {
        self.run_of("ci.yml", head, id, state);
    }

    /// The run the queue holds for `wf` on `head` is `id` (the server numbered it so), in `state`: the newest record the queue wrote
    /// for them names `id` from now on, or, when it wrote none (a run started by an earlier tick), a record is added to the train's pull
    /// requests as that tick would have.
    fn run_of(&mut self, wf: &str, head: &str, id: u64, state: RunState) {
        self.ci.runs.insert(id, (wf.to_string(), head.to_string(), state));
        let mine = |t: &str| super::tick::parse_record(t).filter(|(w, h, _)| w == wf && h == head);
        let newest = self.gitea.comments.iter().rev().find_map(|(_, t)| mine(t).map(|r| r.2));
        let record = super::tick::run_record(wf, head, Some(id));
        match newest {
            Some(Some(n)) if n == id => {}
            Some(old) => {
                for (_, t) in self.gitea.comments.iter_mut() {
                    if mine(t).is_some_and(|r| r.2 == old) {
                        *t = record.clone();
                    }
                }
            }
            None => {
                let in_train: Vec<u64> = self
                    .gitea
                    .pulls
                    .iter()
                    .filter(|p| p["labels"].as_array().unwrap().iter().any(|l| l["name"] == label::IN_TRAIN))
                    .map(|p| p["number"].as_u64().unwrap())
                    .collect();
                for n in in_train {
                    self.gitea.comments.push((n, record.clone()));
                }
            }
        }
    }

    fn green(&mut self, wf: &str, head: &str, id: u64) {
        self.run_of(wf, head, id, RunState::Success);
        self.ci
            .verdicts
            .insert((wf.to_string(), head.to_string()), Verdict::Green { run: id });
    }
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn one_green_pull_request_is_built_dispatched_and_landed() {
    let mut w = World::new();
    w.merge_check = crate::merge_check::command;
    w.approved(1, "crates/x/new.rs", &["x"]);
    let Tick::Built { head, prs, .. } = w.tick() else {
        panic!("a train is built first")
    };
    assert_eq!(prs, vec![1]);
    assert_eq!(w.labels_of(1), vec!["state/in-train"]);
    assert_eq!(w.train_head(), head, "the train branch is pushed");
    // The next tick dispatches the affected run against main.
    assert!(matches!(w.tick(), Tick::Dispatched { .. }));
    assert_eq!(w.ci.dispatched, vec![vec![("base".to_string(), w.main())]]);
    // The run is going: wait.
    w.run(&head, 8001, RunState::Running);
    assert_eq!(w.tick(), Tick::Waiting(8001));
    // A full green run lands it by a fast-forward of the tested head.
    w.run(&head, 8001, RunState::Success);
    w.ci.verdicts
        .insert(("ci.yml".to_string(), head.clone()), Verdict::Green { run: 8001 });
    assert_eq!(
        w.tick(),
        Tick::Landed {
            head: head.clone(),
            prs: vec![1]
        }
    );
    assert_eq!(w.repos.origin_ref("refs/heads/main"), head);
    assert!(w.repos.main_has("crates/x/new.rs"));
    assert_eq!(w.labels_of(1), vec!["state/landed"]);
    assert!(w.comments_of(1).iter().any(|c| c.contains("landed on main")));
}

fn fix_item() -> crate::ci_runs::green::FixItem {
    crate::ci_runs::green::FixItem {
        job: "crate (windows-latest)".into(),
        job_id: 44761,
        test: "paddock-chromium::it real_browser::a_browser_ended_by_force_leaves_nothing_behind".into(),
        url: "https://gitea.invalid/example/paddock/actions/runs/8001/jobs/44761".into(),
        measured: String::new(),
    }
}

#[test]
fn a_failed_run_that_is_green_with_fix_items_lands_and_records_them() {
    // ADR 0117 WP-4, train 19's 8610: the landing run failed only in FLAKY tests of untouched targets (ER-12); the one reader says
    // so, and the queue writes the fix items (run, job, test, link) to the pull request before it lands, and again in the landing.
    let mut w = World::new();
    w.approved(1, "crates/x/new.rs", &["x"]);
    let Tick::Built { head, .. } = w.tick() else { panic!() };
    w.tick();
    w.run(&head, 8001, RunState::Failed("failure".into()));
    w.ci.verdicts.insert(
        ("ci.yml".to_string(), head.clone()),
        Verdict::GreenWithFixItems {
            run: 8001,
            items: vec![fix_item()],
        },
    );
    assert_eq!(
        w.tick(),
        Tick::Landed {
            head: head.clone(),
            prs: vec![1]
        }
    );
    assert_eq!(w.repos.origin_ref("refs/heads/main"), head);
    let comments = w.comments_of(1);
    let at = |needle: &str| comments.iter().position(|c| c.contains(needle));
    let (before, after) = (at("landing on runs that are green with fix items"), at("landed on main"));
    assert!(
        before.is_some() && before < after,
        "the fix items are written before the landing comment: {comments:?}"
    );
    let recorded = &comments[before.unwrap()];
    for needle in [
        "ci.yml",
        "run 8001",
        "crate (windows-latest)",
        "44761",
        "a_browser_ended_by_force",
        "/actions/runs/8001/jobs/44761",
    ] {
        assert!(recorded.contains(needle), "{needle}: {recorded}");
    }
    let landed = comments.iter().find(|c| c.contains("landed on main")).expect("the landing comment");
    assert!(landed.contains("run 8001") && landed.contains("44761"), "{landed}");
    // A plain green records nothing.
}

#[test]
fn a_retried_tick_does_not_write_the_fix_items_twice() {
    // The first tick wrote the comment and ended before the landing; the retry finds it on the pull request and writes nothing again.
    let mut w = World::new();
    w.approved(1, "crates/x/new.rs", &["x"]);
    let Tick::Built { head, .. } = w.tick() else { panic!() };
    w.tick();
    w.run(&head, 8001, RunState::Failed("failure".into()));
    let items = vec![fix_item()];
    w.ci.verdicts.insert(
        ("ci.yml".to_string(), head.clone()),
        Verdict::GreenWithFixItems {
            run: 8001,
            items: items.clone(),
        },
    );
    let text = super::tick::fix_comment(&vec![("ci.yml".to_string(), 8001, items)]);
    w.gitea.comments.push((1, text.clone()));
    assert!(matches!(w.tick(), Tick::Landed { .. }));
    let n = w.comments_of(1).iter().filter(|c| c.as_str() == text).count();
    assert_eq!(n, 1, "{:?}", w.comments_of(1));
}

#[test]
fn nothing_lands_on_green_with_fix_items_that_could_not_be_recorded() {
    let mut w = World::new();
    w.approved(1, "crates/x/new.rs", &["x"]);
    let Tick::Built { head, .. } = w.tick() else { panic!() };
    w.tick();
    w.run(&head, 8001, RunState::Failed("failure".into()));
    w.ci.verdicts.insert(
        ("ci.yml".to_string(), head.clone()),
        Verdict::GreenWithFixItems {
            run: 8001,
            items: vec![fix_item()],
        },
    );
    let before = w.repos.origin_ref("refs/heads/main");
    w.fail_comment = true;
    let e = w.try_tick_hour(Some(12)).expect_err("the tick fails");
    assert!(e.contains("could not be recorded"), "{e}");
    assert_eq!(w.repos.origin_ref("refs/heads/main"), before, "main did not move");
}

#[test]
fn a_green_partial_run_gets_the_full_run_before_landing() {
    let mut w = World::new();
    w.approved(1, "crates/x/new.rs", &["x"]);
    let Tick::Built { head, .. } = w.tick() else { panic!() };
    w.tick();
    w.run(&head, 8001, RunState::Success);
    w.ci.verdicts.insert(
        ("ci.yml".to_string(), head.clone()),
        Verdict::Red {
            run: None,
            reason: "only partial runs".into(),
        },
    );
    let before = w.repos.origin_ref("refs/heads/main");
    assert!(matches!(w.tick(), Tick::Dispatched { .. }));
    assert_eq!(
        w.ci.dispatched.last().unwrap(),
        &Vec::<(String, String)>::new(),
        "the full run has no base and no since_run"
    );
    assert_eq!(
        w.repos.origin_ref("refs/heads/main"),
        before,
        "nothing landed on a partial run (ER-8)"
    );
}

#[test]
fn two_pull_requests_one_breaks_it_is_dropped_with_a_comment_and_the_other_retries_and_lands() {
    let mut w = World::new();
    w.approved(1, "crates/x/new.rs", &["x"]);
    w.approved(2, "ui/new.ts", &["ui"]);
    let Tick::Built { head, prs, .. } = w.tick() else { panic!() };
    assert_eq!(prs, vec![1, 2]);
    w.tick();
    w.run(&head, 8001, RunState::Failed("failure".into()));
    w.ci.failures.insert(
        8001,
        vec![Failure {
            what: "crate (ubuntu-latest): x tests::it_breaks".into(),
            projects: set(&["x"]),
            files: vec![],
            blame: Blame::New,
        }],
    );
    let Tick::Dropped {
        dropped,
        rebuilt: Some(new_head),
    } = w.tick()
    else {
        panic!("the suspect is dropped and the rest rebuilt")
    };
    assert_eq!(dropped, vec![1]);
    assert_eq!(w.labels_of(1), vec!["state/fixes"]);
    let c = w.comments_of(1).join("\n");
    assert!(
        c.contains("x tests::it_breaks") && c.contains("run 8001"),
        "the comment names the failed test and the run: {c}"
    );
    assert_eq!(w.labels_of(2), vec!["state/in-train"], "the other pull request stays in the train");
    assert_eq!(w.train_head(), new_head);
    assert_ne!(new_head, head);
    // The retry reruns only what failed.
    assert!(matches!(w.tick(), Tick::Dispatched { .. }));
    assert_eq!(
        w.ci.dispatched.last().unwrap(),
        &vec![("base".to_string(), w.main()), ("since_run".to_string(), "8001".to_string())]
    );
    w.run(&new_head, 8002, RunState::Success);
    w.ci.verdicts
        .insert(("ci.yml".to_string(), new_head.clone()), Verdict::Green { run: 8002 });
    assert_eq!(
        w.tick(),
        Tick::Landed {
            head: new_head,
            prs: vec![2]
        }
    );
    assert!(w.repos.main_has("ui/new.ts"));
    assert!(!w.repos.main_has("crates/x/new.rs"), "the dropped pull request did not land");
}

#[test]
fn several_suspects_are_all_dropped_and_a_failure_that_also_fails_on_main_blames_nobody() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    w.approved(2, "crates/x/b.rs", &["x"]);
    w.approved(3, "ui/c.ts", &["ui"]);
    let Tick::Built { head, .. } = w.tick() else { panic!() };
    w.tick();
    w.run(&head, 9001, RunState::Failed("failure".into()));
    w.ci.failures.insert(
        9001,
        vec![
            Failure {
                what: "x t".into(),
                projects: set(&["x"]),
                files: vec![],
                blame: Blame::New,
            },
            Failure {
                what: "ui main-red".into(),
                projects: set(&["ui"]),
                files: vec![],
                blame: Blame::OnMain,
            },
        ],
    );
    let Tick::Dropped { dropped, .. } = w.tick() else { panic!() };
    assert_eq!(
        dropped,
        vec![1, 2],
        "Q3: every suspect, no bisection; #3 reaches only the failure that is main's"
    );
    assert_eq!(w.labels_of(3), vec!["state/in-train"]);
}

#[test]
fn only_failures_of_mains_own_stop_the_train_and_blame_nobody() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    let Tick::Built { head, .. } = w.tick() else { panic!() };
    w.tick();
    w.run(&head, 9002, RunState::Failed("failure".into()));
    w.ci.failures.insert(
        9002,
        vec![Failure {
            what: "x t".into(),
            projects: set(&["x"]),
            files: vec![],
            blame: Blame::OnMain,
        }],
    );
    assert!(matches!(w.tick(), Tick::Stuck { measured: true, .. }));
    assert_eq!(
        w.labels_of(1),
        vec!["state/in-train", "queue/blocked"],
        "the train is marked blocked on main"
    );
}

#[test]
fn a_hold_label_stops_the_tick_before_anything_changes() {
    let mut w = World::new();
    w.approved(1, "crates/x/new.rs", &["x"]);
    w.approved(2, "ui/new.ts", &["ui"]);
    w.gitea.pulls.iter_mut().find(|p| p["number"] == 2).unwrap()["labels"] = serde_json::json!([{"name": "queue/hold"}]);
    assert_eq!(w.tick(), Tick::Held(2));
    assert_eq!(w.labels_of(1), vec!["state/approved"]);
    assert!(w.gitea.comments.is_empty());
    let train = crate::git_env::git()
        .arg("-C")
        .arg(&w.repos.origin)
        .args(["rev-parse", "--verify", "--quiet", "refs/heads/train/queue"])
        .output()
        .unwrap();
    assert!(!train.status.success(), "no train branch was pushed");
}

#[test]
fn the_backup_window_dispatches_nothing_until_it_ends() {
    let mut w = World::new();
    w.approved(1, "crates/x/new.rs", &["x"]);
    w.tick();
    assert_eq!(w.tick_at(0), Tick::Window);
    assert_eq!(w.tick_at(3), Tick::Window);
    assert!(w.ci.dispatched.is_empty());
    assert!(matches!(w.tick_at(4), Tick::Dispatched { .. }));
    assert_eq!(w.ci.dispatched.len(), 1);
}

#[test]
fn a_busy_runner_means_no_dispatch_and_the_next_tick_looks_again() {
    let mut w = World::new();
    w.approved(1, "crates/x/new.rs", &["x"]);
    w.tick();
    w.ci.busy = Some("run 7959 on runner-a".into());
    assert_eq!(w.tick(), Tick::RunnerBusy("run 7959 on runner-a".into()));
    assert!(w.ci.dispatched.is_empty());
    w.ci.busy = None;
    assert!(matches!(w.tick(), Tick::Dispatched { .. }));
}

#[test]
fn a_verdict_that_is_not_measured_never_lands() {
    let mut w = World::new();
    w.approved(1, "crates/x/new.rs", &["x"]);
    let Tick::Built { head, .. } = w.tick() else { panic!() };
    w.tick();
    w.run(&head, 8001, RunState::Success);
    w.ci.verdicts.insert(
        ("ci.yml".to_string(), head.clone()),
        Verdict::NotMeasured("the plan job's log could not be read".into()),
    );
    let before = w.repos.origin_ref("refs/heads/main");
    let t = w.tick();
    assert!(matches!(t, Tick::Stuck { measured: false, .. }), "{t:?}");
    assert!(t.text().starts_with("::error::"));
    assert_eq!(w.repos.origin_ref("refs/heads/main"), before);
    assert_eq!(w.labels_of(1), vec!["state/in-train"]);
}

#[test]
fn a_conflict_drops_the_later_pull_request_at_once_and_the_train_goes_on() {
    let mut w = World::new();
    w.merge_check = crate::merge_check::command;
    w.approved(1, "crates/x/same.rs", &["x"]);
    w.approved(2, "crates/x/same.rs", &["x"]);
    let Tick::Built { prs, dropped, .. } = w.tick() else { panic!() };
    assert_eq!(prs, vec![1]);
    assert_eq!(dropped.len(), 1);
    assert_eq!(w.labels_of(2), vec!["state/fixes"]);
    assert!(
        w.comments_of(2).join("\n").contains("crates/x/same.rs"),
        "the comment names the conflicting file"
    );
}

#[test]
fn a_tick_that_ended_after_the_push_to_main_finishes_the_labels_next_time() {
    let mut w = World::new();
    w.approved(1, "crates/x/new.rs", &["x"]);
    let Tick::Built { head, .. } = w.tick() else { panic!() };
    // main is fast-forwarded (by the tick that then died), the labels are not set.
    git(&w.repos.author, &["fetch", "--quiet", "origin"]);
    git(&w.repos.author, &["push", "--quiet", "origin", &format!("{head}:refs/heads/main")]);
    assert_eq!(w.tick(), Tick::Landed { head, prs: vec![1] });
    assert_eq!(w.labels_of(1), vec!["state/landed"]);
}

#[test]
fn a_moved_main_rebuilds_the_train_and_a_moved_head_sends_the_pull_request_back() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    w.approved(2, "ui/b.ts", &["ui"]);
    let Tick::Built { head: old, .. } = w.tick() else { panic!() };
    // Someone lands a commit on main by hand, and the author of #2 pushes again.
    w.repos.branch("hand", "docs/hand.md");
    git(&w.repos.author, &["push", "--quiet", "origin", "hand:main"]);
    let new2 = {
        git(&w.repos.author, &["checkout", "--quiet", "feat/pr2"]);
        std::fs::write(w.repos.author.join("ui/more.ts"), "more\n").unwrap();
        git(&w.repos.author, &["add", "."]);
        git(&w.repos.author, &["commit", "--quiet", "-m", "feat: more"]);
        git(&w.repos.author, &["push", "--quiet", "origin", "feat/pr2"]);
        git(&w.repos.author, &["rev-parse", "HEAD"])
    };
    w.gitea.pulls.iter_mut().find(|p| p["number"] == 2).unwrap()["head"]["sha"] = serde_json::json!(new2);
    let Tick::Built { head, prs, .. } = w.tick() else {
        panic!("rebuilt")
    };
    assert_ne!(head, old);
    assert_eq!(prs, vec![1], "#2's head moved after it entered the train");
    assert_eq!(w.labels_of(2), vec!["state/built"]);
    assert!(w.repos.main_has("docs/hand.md"));
}

#[test]
fn nothing_approved_is_idle_and_a_tick_twice_changes_nothing() {
    let mut w = World::new();
    assert!(matches!(w.tick(), Tick::Idle(_)));
    w.approved(1, "crates/x/a.rs", &["x"]);
    let Tick::Built { head, .. } = w.tick() else { panic!() };
    w.tick();
    w.run(&head, 5, RunState::Running);
    assert_eq!(w.tick(), Tick::Waiting(5));
    assert_eq!(w.tick(), Tick::Waiting(5));
    assert_eq!(w.train_head(), head, "a waiting tick never rebuilds the train");
    assert_eq!(w.ci.dispatched.len(), 1);
}

#[test]
fn a_batch_is_at_most_six() {
    let mut w = World::new();
    for n in 1..=8 {
        w.approved(n, &format!("docs/p{n}.md"), &["docs"]);
    }
    let Tick::Built { prs, .. } = w.tick() else { panic!() };
    assert_eq!(prs, vec![1, 2, 3, 4, 5, 6]);
    assert_eq!(w.labels_of(7), vec!["state/approved"]);
}

#[test]
fn the_marker_round_trips_and_rows_name_their_projects() {
    let m = Marker {
        prs: vec![3, 12],
        round: 2,
        since_run: Some(8001),
        since_workflow: Some("debrief.yml".into()),
    };
    let text = "chore(queue): train round 2\n\nQueue-Prs: 12,3\nQueue-Round: 2\nQueue-Since-Run: 8001\nQueue-Since-Workflow: debrief.yml\n";
    assert_eq!(real::parse_marker(text), Some(m));
    assert_eq!(real::parse_marker("feat: nothing\n"), None);
    use crate::ci_runs::triage::Test;
    let entry = |job: &str, app: Option<&str>| crate::run_scope::Expected {
        job: job.into(),
        leg: app.map(|a| ("app".to_string(), a.to_string())).into_iter().collect(),
        ..Default::default()
    };
    let expected = crate::run_scope::ExpectedMap::from([
        ("crate (ubuntu-latest)".to_string(), entry("crate", None)),
        ("app dyno (macos-latest)".to_string(), entry("app", Some("dyno"))),
        ("ui (tokens, contrast)".to_string(), entry("ui", None)),
    ]);
    assert_eq!(
        real::projects_of_row(
            &expected,
            "crate (ubuntu-latest)",
            &Test::Named("paddock-service per_machine::t".into())
        ),
        set(&["paddockservice"])
    );
    assert_eq!(
        real::projects_of_row(&expected, "app dyno (macos-latest)", &Test::WholeJob),
        set(&["dyno"])
    );
    // The job id from the line, not the text of the name.
    assert_eq!(
        real::projects_of_row(&expected, "ui (tokens, contrast)", &Test::WholeJob),
        set(&["ui"])
    );
    // A job the line does not hold falls back to the first word of its name.
    assert_eq!(
        real::projects_of_row(&crate::run_scope::ExpectedMap::new(), "ui", &Test::WholeJob),
        set(&["ui"])
    );
    let plan = serde_json::json!({"all": false, "crates": true, "ui": false, "paddockDev": true, "apps": ["dyno"], "packages": {"crates/paddock-service": ["paddock-service"]}});
    assert_eq!(
        real::projects_of_plan(&plan),
        set(&["crate", "paddockdev", "dyno", "paddockservice"])
    );
    assert_eq!(real::projects_of_plan(&serde_json::json!({"all": true})), set(&["*"]));
}

fn failure(what: &str, projects: &[&str], blame: Blame) -> Failure {
    Failure {
        what: what.into(),
        projects: set(projects),
        files: vec![],
        blame,
    }
}

/// A train with these pull requests approved, built and dispatched; returns its head.
fn dispatched_train(w: &mut World, prs: &[(u64, &str, &[&str])]) -> String {
    for (n, file, projects) in prs {
        w.approved(*n, file, projects);
    }
    let Tick::Built { head, .. } = w.tick() else { panic!("built") };
    assert!(matches!(w.tick(), Tick::Dispatched { .. }));
    head
}

fn set_labels(w: &mut World, number: u64, names: &[&str]) {
    let l: Vec<serde_json::Value> = names.iter().map(|n| serde_json::json!({ "name": n })).collect();
    w.gitea.pulls.iter_mut().find(|p| p["number"] == number).unwrap()["labels"] = serde_json::Value::Array(l);
}

// ---- approval is tied to a commit ------------------------------------------------------------------------------------------------

#[test]
fn a_label_without_a_review_is_not_an_approval() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    w.gitea.reviews.clear();
    let t = w.tick();
    assert!(matches!(t, Tick::Idle(_)), "{t:?}");
    assert_eq!(w.labels_of(1), vec!["state/built"]);
    assert!(w.comments_of(1).join("\n").contains("no approving review"));
}

#[test]
fn a_head_that_moves_after_approval_needs_a_new_approval() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    // The author pushes again: the review is of the old head.
    git(&w.repos.author, &["checkout", "--quiet", "feat/pr1"]);
    std::fs::write(w.repos.author.join("crates/x/more.rs"), "more\n").unwrap();
    git(&w.repos.author, &["add", "."]);
    git(&w.repos.author, &["commit", "--quiet", "-m", "feat: more"]);
    git(&w.repos.author, &["push", "--quiet", "origin", "feat/pr1"]);
    let new = git(&w.repos.author, &["rev-parse", "HEAD"]);
    w.gitea.pulls.iter_mut().find(|p| p["number"] == 1).unwrap()["head"]["sha"] = serde_json::json!(new);
    assert!(matches!(w.tick(), Tick::Idle(_)));
    assert_eq!(w.labels_of(1), vec!["state/built"]);
    assert!(w.gitea.comments.len() == 1);
    // Approving the new head puts it back in the queue.
    set_labels(&mut w, 1, &["state/approved"]);
    w.approve(1, &new);
    assert!(matches!(w.tick(), Tick::Built { .. }));
}

#[test]
fn a_hand_set_in_train_label_never_joins_a_train() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    w.approved(2, "ui/b.ts", &["ui"]);
    w.gitea.reviews.retain(|(n, _)| *n != 1);
    set_labels(&mut w, 1, &["state/in-train"]);
    let Tick::Built { prs, .. } = w.tick() else { panic!() };
    assert_eq!(prs, vec![2], "#1 has no approval of its head");
    assert_eq!(w.labels_of(1), vec!["state/built"]);
}

#[test]
fn only_review_bots_official_approval_of_the_exact_head_counts_and_a_later_change_request_or_dismissal_ends_it() {
    use crate::pr::gitea::{Review, approved_at};
    let allowed: &[&str] = &["review-bot"];
    let r = |id: u64, who: &str, state: &str, commit: &str, dismissed: bool, official: bool| Review {
        id,
        reviewer: who.into(),
        state: state.into(),
        commit_id: commit.into(),
        dismissed,
        official,
    };
    let ok = |reviews: &[Review]| approved_at(reviews, "h1", allowed);
    let bot = "review-bot";
    assert!(ok(&[r(1, bot, "APPROVED", "h1", false, true)]));
    assert!(!ok(&[r(1, bot, "APPROVED", "h0", false, true)]), "an approval of an older head");
    assert!(!ok(&[r(1, bot, "APPROVED", "h1", true, true)]), "dismissed");
    assert!(!ok(&[r(1, bot, "COMMENT", "h1", false, true)]), "a comment is not an approval");
    assert!(
        !ok(&[r(1, bot, "APPROVED", "h1", false, false)]),
        "an unofficial review is advice, not an approval"
    );
    for who in ["someone", "a-maintainer", "queue-bot", "release-bot", "author"] {
        assert!(
            !ok(&[r(1, who, "APPROVED", "h1", false, true)]),
            "{who}'s official approval is not review-bot's"
        );
    }
    assert!(
        !ok(&[
            r(1, bot, "APPROVED", "h1", false, true),
            r(2, bot, "REQUEST_CHANGES", "h1", false, true)
        ]),
        "review-bot changed its mind"
    );
    // The server may list them in any order: the id says which is later.
    assert!(ok(&[
        r(2, bot, "APPROVED", "h1", false, true),
        r(1, bot, "REQUEST_CHANGES", "h1", false, true)
    ]));
    assert!(!ok(&[
        r(2, bot, "REQUEST_CHANGES", "h1", false, true),
        r(1, bot, "APPROVED", "h1", false, true)
    ]));
    // A human's change request on the current head blocks even when the bot approved; an old one, a dismissed one or an
    // unofficial one does not; and their approval never approves.
    for (who, commit, dismissed, official, blocks) in [
        ("the-user", "h1", false, true, true),
        ("a-maintainer", "h1", false, true, true),
        ("the-user", "h0", false, true, false),
        ("the-user", "h1", true, true, false),
        ("a-stranger", "h1", false, false, false),
    ] {
        let reviews = [
            r(1, bot, "APPROVED", "h1", false, true),
            r(2, who, "REQUEST_CHANGES", commit, dismissed, official),
        ];
        assert_eq!(!ok(&reviews), blocks, "{who} on {commit} dismissed={dismissed} official={official}");
    }
    assert!(
        !ok(&[r(1, "the-user", "APPROVED", "h1", false, true)]),
        "the user's approval is not review-bot's"
    );
    // A later approval from the human lifts their own change request.
    assert!(ok(&[
        r(1, bot, "APPROVED", "h1", false, true),
        r(2, "the-user", "REQUEST_CHANGES", "h1", false, true),
        r(3, "the-user", "APPROVED", "h1", false, true)
    ]));
    assert!(!ok(&[]) && !approved_at(&[r(1, bot, "APPROVED", "", false, true)], "", allowed));
}

#[test]
fn an_approval_by_any_other_account_gets_no_pull_request_into_a_train() {
    for who in ["a-maintainer", "queue-bot", "release-bot", "author"] {
        let mut w = World::new();
        w.approved(1, "crates/x/a.rs", &["x"]);
        for (_, r) in w.gitea.reviews.iter_mut() {
            r["user"]["login"] = serde_json::json!(who);
        }
        assert!(matches!(w.tick(), Tick::Idle(_)), "{who}");
        assert_eq!(w.labels_of(1), vec!["state/built"], "{who}");
    }
}

#[test]
fn review_bots_approval_does_not_count_on_a_pull_request_review_bot_opened() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    w.gitea.pulls.iter_mut().find(|p| p["number"] == 1).unwrap()["user"]["login"] = serde_json::json!("review-bot");
    assert!(matches!(w.tick(), Tick::Idle(_)));
    assert_eq!(w.labels_of(1), vec!["state/built"]);
}

#[test]
fn an_unofficial_review_does_not_get_a_pull_request_into_a_train() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    for (_, r) in w.gitea.reviews.iter_mut() {
        r["official"] = serde_json::json!(false);
    }
    assert!(matches!(w.tick(), Tick::Idle(_)));
    assert_eq!(w.labels_of(1), vec!["state/built"]);
}

// ---- debts and every reached workflow --------------------------------------------------------------------------------------------

#[test]
fn a_pull_request_that_owes_windows_tests_or_a_rule_54_bundle_is_not_taken() {
    for debt in ["owes/windows-tests", "owes/rule54-bundle"] {
        let mut w = World::new();
        w.approved(1, "crates/x/a.rs", &["x"]);
        set_labels(&mut w, 1, &["state/approved", debt]);
        assert!(matches!(w.tick(), Tick::Idle(_)));
        assert!(w.labels_of(1).contains(&"state/built".to_string()) && w.labels_of(1).contains(&debt.to_string()));
        assert!(w.comments_of(1).join("\n").contains(debt));
    }
}

#[test]
fn every_reached_workflow_must_be_full_green_before_main_moves() {
    let mut w = World::new();
    w.workflows = vec!["ci.yml".into(), "debrief.yml".into()];
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"])]);
    assert_eq!(w.ci.workflows_dispatched, vec!["ci.yml"]);
    let before = w.repos.origin_ref("refs/heads/main");
    // ci.yml is green; debrief.yml has not run: it is dispatched, and main does not move.
    w.green("ci.yml", &head, 8001);
    assert!(matches!(w.tick(), Tick::Dispatched { .. }));
    assert_eq!(w.ci.workflows_dispatched, vec!["ci.yml", "debrief.yml"]);
    assert_eq!(w.repos.origin_ref("refs/heads/main"), before);
    // debrief.yml green but only partially: its full run (bundles) is dispatched, not a landing.
    w.run_of("debrief.yml", &head, 8002, RunState::Success);
    w.ci.verdicts.insert(
        ("debrief.yml".into(), head.clone()),
        Verdict::Red {
            run: None,
            reason: "partial".into(),
        },
    );
    assert!(matches!(w.tick(), Tick::Dispatched { .. }));
    assert_eq!(w.ci.dispatched.last().unwrap(), &vec![("bundles".to_string(), "true".to_string())]);
    assert_eq!(w.repos.origin_ref("refs/heads/main"), before);
    // The queue holds the full run it just started (8003), not the older partial one: until it ends, it waits.
    assert_eq!(w.tick(), Tick::Waiting(8003));
    // Not measured for the second workflow: never lands.
    w.run_of("debrief.yml", &head, 8003, RunState::Success);
    w.ci.verdicts
        .insert(("debrief.yml".into(), head.clone()), Verdict::NotMeasured("log".into()));
    assert!(matches!(w.tick(), Tick::Stuck { measured: false, .. }));
    assert_eq!(w.repos.origin_ref("refs/heads/main"), before);
    // Both full green: it lands.
    w.green("debrief.yml", &head, 8003);
    assert!(matches!(w.tick(), Tick::Landed { .. }));
    assert_eq!(w.repos.origin_ref("refs/heads/main"), head);
}

#[test]
fn a_failure_in_an_app_workflow_drops_its_suspect_and_the_retry_reruns_only_that_workflow() {
    let mut w = World::new();
    w.workflows = vec!["ci.yml".into(), "debrief.yml".into()];
    let head = dispatched_train(&mut w, &[(1, "apps/debrief/a.rs", &["debrief"]), (2, "ui/b.ts", &["ui"])]);
    w.green("ci.yml", &head, 8001);
    w.tick();
    w.run_of("debrief.yml", &head, 8002, RunState::Failed("failure".into()));
    w.ci.failures
        .insert(8002, vec![failure("rust-test: debrief t", &["debrief"], Blame::New)]);
    let Tick::Dropped {
        dropped,
        rebuilt: Some(new),
    } = w.tick()
    else {
        panic!()
    };
    assert_eq!(dropped, vec![1]);
    assert!(w.comments_of(1).join("\n").contains("debrief.yml"));
    // On the new head ci.yml runs affected (no since_run: its run was green), debrief.yml reruns the failed run.
    assert!(matches!(w.tick(), Tick::Dispatched { .. }));
    assert_eq!(w.ci.dispatched.last().unwrap(), &vec![("base".to_string(), w.main())]);
    w.green("ci.yml", &new, 8003);
    assert!(matches!(w.tick(), Tick::Dispatched { .. }));
    assert_eq!(
        w.ci.dispatched.last().unwrap(),
        &vec![("since_run".to_string(), "8002".to_string())]
    );
}

#[test]
fn the_inputs_of_each_workflow_are_the_ones_it_declares() {
    assert_eq!(inputs_for("ci.yml", false, None, "M"), vec![("base".into(), "M".into())]);
    assert_eq!(inputs_for("ci.yml", true, None, "M"), Vec::<(String, String)>::new());
    assert_eq!(inputs_for("debrief.yml", false, None, "M"), Vec::<(String, String)>::new());
    assert_eq!(inputs_for("debrief.yml", true, None, "M"), vec![("bundles".into(), "true".into())]);
    assert_eq!(
        inputs_for("debrief.yml", false, Some(5), "M"),
        vec![("since_run".into(), "5".into())]
    );
}

// ---- the token stays away from PR code -------------------------------------------------------------------------------------------

#[test]
fn a_gate_subprocess_sees_no_token_and_no_git_credentials() {
    let gone = [
        "GITEA_TOKEN",
        "QUEUE_BOT_TOKEN",
        "GIT_ASKPASS",
        "GIT_CONFIG_KEY_0",
        "GIT_CONFIG_VALUE_0",
        "NPM_AUTH_THING",
        "MY_SECRET",
        "RUNNER_PASSWORD",
        "GITHUB_TOKEN",
    ];
    let mut parent: Vec<String> = gone.iter().map(|s| s.to_string()).collect();
    parent.extend(["PATH".to_string(), "HOME".to_string()]);
    let mut cmd = paddock_proc::command("true");
    real::scrub(&mut cmd, &parent);
    let envs: BTreeMap<String, Option<String>> = cmd
        .get_envs()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
        .collect();
    for name in gone {
        assert_eq!(envs.get(name), Some(&None), "{name} must be removed from the gate's environment");
    }
    assert!(
        !envs.contains_key("PATH") && !envs.contains_key("HOME"),
        "ordinary variables are left alone"
    );
    assert_eq!(envs.get("GIT_CONFIG_NOSYSTEM"), Some(&Some("1".into())));
    assert!(
        envs.get("GIT_CONFIG_GLOBAL").is_some_and(|v| v.is_some()),
        "no global git configuration (credential helpers)"
    );
}

// ---- blame only what can be proved -----------------------------------------------------------------------------------------------

// ---- the backup window everywhere ------------------------------------------------------------------------------------------------

#[test]
fn the_backup_window_holds_the_landing_too_and_an_unread_hour_is_not_measured() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"])]);
    w.green("ci.yml", &head, 8001);
    let before = w.repos.origin_ref("refs/heads/main");
    assert_eq!(w.tick_at(2), Tick::Window, "a fast-forward starts push-to-main CI");
    assert_eq!(w.repos.origin_ref("refs/heads/main"), before);
    let t = w.tick_hour(None);
    assert!(matches!(t, Tick::Stuck { measured: false, .. }), "{t:?}");
    assert_eq!(w.repos.origin_ref("refs/heads/main"), before);
    assert!(matches!(w.tick_at(4), Tick::Landed { .. }));
}

#[test]
fn an_unread_hour_never_dispatches_either() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    w.tick();
    assert!(matches!(w.tick_hour(None), Tick::Stuck { measured: false, .. }));
    assert!(w.ci.dispatched.is_empty());
}

// ---- the surviving mutants -------------------------------------------------------------------------------------------------------

fn finds_bad_txt(req: &crate::merge_check::Request) -> Result<paddock_cli::Report, paddock_cli::CliError> {
    let root = req.root.clone().unwrap();
    let tree = git(&root, &["ls-tree", "-r", "--name-only", "HEAD"]);
    if tree.lines().any(|l| l == "bad.txt") {
        return Err(paddock_cli::CliError::new(
            paddock_cli::Exit::Findings,
            "a hunk of the other side is missing",
        ));
    }
    Ok(paddock_cli::Report::new(serde_json::json!({}), "clean"))
}

fn cannot_look(_: &crate::merge_check::Request) -> Result<paddock_cli::Report, paddock_cli::CliError> {
    Err(paddock_cli::CliError::failure("merge check NOT MEASURED"))
}

#[test]
fn a_merge_the_merge_check_flags_is_dropped_and_left_out_of_the_train() {
    let mut w = World::new();
    w.merge_check = finds_bad_txt;
    w.approved(1, "bad.txt", &["x"]);
    w.approved(2, "ui/b.ts", &["ui"]);
    let Tick::Built { head, prs, dropped } = w.tick() else { panic!() };
    assert_eq!(prs, vec![2]);
    assert_eq!(dropped.len(), 1);
    assert_eq!(w.labels_of(1), vec!["state/fixes"]);
    assert!(w.comments_of(1).join("\n").contains("a hunk of the other side is missing"));
    assert!(
        !git(&w.repos.origin, &["ls-tree", "-r", "--name-only", &head])
            .lines()
            .any(|l| l == "bad.txt"),
        "the flagged merge is not in the train"
    );
}

/// A pull request whose own commit takes out lines an earlier commit of main added (f.txt). Returns its head.
fn deleting_pull_request(w: &mut World) -> String {
    let a = w.repos.author.clone();
    let old = "alpha\nbeta\ngamma\ndelta\n";
    git(&a, &["checkout", "--quiet", "-B", "main", "origin/main"]);
    std::fs::write(a.join("f.txt"), old).unwrap();
    git(&a, &["add", "."]);
    git(&a, &["commit", "--quiet", "-m", "feat: f"]);
    std::fs::write(a.join("f.txt"), format!("{old}one one\ntwo two\nthree three\nfour four\n")).unwrap();
    git(&a, &["commit", "--quiet", "-am", "feat: more f"]);
    git(&a, &["push", "--quiet", "origin", "main"]);
    git(&a, &["checkout", "--quiet", "-B", "feat/pr1", "main"]);
    std::fs::write(a.join("f.txt"), old).unwrap();
    git(&a, &["commit", "--quiet", "-am", "fix: take the lines out"]);
    git(&a, &["push", "--quiet", "origin", "feat/pr1"]);
    let head = git(&a, &["rev-parse", "HEAD"]);
    w.gitea.pull(1, "feat/pr1", &head, "open", None, &["state/approved"]);
    w.approve(1, &head);
    w.reach.insert(head.clone(), set(&["x"]));
    head
}

/// Decision 337: the queue's merge carries the branch's own answers, written by the one entry as a trial's and a train merge's are, so
/// the real merge check judges it as it judges them. The control: without the answers the same pull request is dropped.
#[test]
fn a_pull_request_that_deletes_what_main_added_is_merged_with_its_own_answer() {
    let mut control = World::new();
    control.merge_check = crate::merge_check::command;
    deleting_pull_request(&mut control);
    let t = control.tick();
    assert!(
        matches!(&t, Tick::Dropped { dropped, .. } if dropped == &[1]),
        "without the answers the check sees the deletion: {t:?}"
    );

    let mut w = World::new();
    w.merge_check = crate::merge_check::command;
    w.answers = crate::merge_check::answer_lines;
    let pr = deleting_pull_request(&mut w);
    let t = w.tick();
    let Tick::Built { head, prs, dropped } = t else {
        panic!("built: {t:?}")
    };
    assert_eq!(prs, vec![1], "merged with its answer: {dropped:?}");
    let merge = git(&w.repos.origin, &["rev-parse", &format!("{head}^")]);
    let message = git(&w.repos.origin, &["show", "-s", "--format=%B", &merge]);
    assert!(
        message.contains("Paddock-Member: feat/pr1") && message.contains("Reverted: f.txt: ") && message.contains("(own deletion)"),
        "{message}"
    );
    assert_eq!(git(&w.repos.origin, &["rev-parse", &format!("{merge}^2")]), pr);
    // The queue reads the train it built as its own: the next tick dispatches it, it is not rebuilt.
    assert!(
        matches!(w.tick(), Tick::Dispatched { .. }),
        "the train with the answers is the queue's own"
    );
}

#[test]
fn a_merge_check_that_could_not_look_stops_the_tick_with_an_error() {
    let mut w = World::new();
    w.merge_check = cannot_look;
    w.approved(1, "crates/x/a.rs", &["x"]);
    let e = w.try_tick_hour(Some(12)).unwrap_err();
    assert!(e.contains("did not look"), "{e}");
    assert_eq!(w.labels_of(1), vec!["state/approved"]);
}

#[cfg(unix)]
#[test]
fn a_fast_forward_after_which_main_is_not_the_train_head_is_an_error_not_a_landing() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"])]);
    w.green("ci.yml", &head, 8001);
    // The server accepts the push and then moves main back (a hook, a mirror): what the queue pushed is not what main is.
    let main = w.repos.origin_ref("refs/heads/main");
    paddock_testkit::StandIn::new(&w.repos.origin.join("hooks"), "post-receive")
        .answers(
            paddock_testkit::Actions::new().execs(
                &paddock_testkit::Exec::program("git")
                    .args(["update-ref", "refs/heads/main", main.as_str()])
                    .without_call_arguments(),
            ),
        )
        .install()
        .unwrap();
    let e = w.try_tick_hour(Some(12)).unwrap_err();
    assert!(e.contains("not the train head"), "{e}");
    assert_eq!(w.labels_of(1), vec!["state/in-train"], "nothing is marked landed");
}

#[test]
fn a_flaky_failure_is_still_red_and_blamed_unless_it_also_failed_on_main() {
    use crate::ci_runs::triage::Status;
    assert_eq!(
        real::blame_of(&Status::Flaky {
            count: 2,
            runs: 9,
            also_on_baseline: Ok(false)
        }),
        Blame::Flaky
    );
    assert_eq!(
        real::blame_of(&Status::Flaky {
            count: 2,
            runs: 9,
            also_on_baseline: Ok(true)
        }),
        Blame::OnMain
    );
    assert_eq!(
        real::blame_of(&Status::FlakyThisRun {
            also_on_baseline: Ok(false)
        }),
        Blame::Flaky
    );
    assert_eq!(
        real::blame_of(&Status::FlakyThisRun {
            also_on_baseline: Ok(true)
        }),
        Blame::OnMain
    );
    assert_eq!(real::blame_of(&Status::OnBaseline), Blame::OnMain);
    assert_eq!(
        real::blame_of(&Status::Failed {
            history: Some((3, 154)),
            also_on_baseline: Ok(false)
        }),
        Blame::New
    );
    assert_eq!(
        real::blame_of(&Status::Failed {
            history: None,
            also_on_baseline: Ok(true)
        }),
        Blame::OnMain
    );
    assert_eq!(real::blame_of(&Status::Unknown("x".into())), Blame::Unknown);
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"]), (2, "ui/b.ts", &["ui"])]);
    w.run(&head, 8001, RunState::Failed("failure".into()));
    w.ci.failures.insert(8001, vec![failure("x flaky_t", &["x"], Blame::Flaky)]);
    let Tick::Dropped { dropped, .. } = w.tick() else {
        panic!("a flaky failure keeps the run red and is blamed (ER-12)")
    };
    assert_eq!(dropped, vec![1]);
}

#[test]
fn an_unknown_row_blames_nobody_and_stops_the_queue() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"]), (2, "ui/b.ts", &["ui"])]);
    w.run(&head, 8001, RunState::Failed("failure".into()));
    w.ci.failures.insert(
        8001,
        vec![failure("x t", &["x"], Blame::New), failure("ui u", &["ui"], Blame::Unknown)],
    );
    let t = w.tick();
    assert!(matches!(t, Tick::Stuck { measured: false, .. }), "{t:?}");
    assert_eq!(w.labels_of(1), vec!["state/in-train"]);
    assert_eq!(w.labels_of(2), vec!["state/in-train"]);
}

#[test]
fn the_queue_stops_asking_for_runs_after_three_on_one_head() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"])]);
    // The dispatch of `dispatched_train` is the first run; two more are held, all three finished.
    w.run(&head, 1, RunState::Success);
    for id in [2, 3] {
        w.gitea.comments.push((1, super::tick::run_record("ci.yml", &head, Some(id))));
        w.ci.runs.insert(id, ("ci.yml".into(), head.clone(), RunState::Success));
    }
    w.ci.verdicts.insert(
        ("ci.yml".into(), head.clone()),
        Verdict::Red {
            run: None,
            reason: "partial".into(),
        },
    );
    let n = w.ci.dispatched.len();
    assert!(matches!(w.tick(), Tick::Stuck { measured: true, .. }));
    assert_eq!(w.ci.dispatched.len(), n, "no fourth run");
    w.gitea
        .comments
        .retain(|(_, t)| super::tick::parse_record(t).is_none_or(|r| r.2 != Some(3)));
    assert!(
        matches!(w.tick(), Tick::Dispatched { .. }),
        "two runs: the full one is still asked for"
    );
}

// ---- P2s --------------------------------------------------------------------------------------------------------------------------

#[test]
fn a_hold_set_while_the_runs_went_stops_the_landing() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"])]);
    w.green("ci.yml", &head, 8001);
    w.on_read = Some(|n, pulls| {
        if n == 2 {
            pulls[0].labels.push("queue/hold".into());
        }
    });
    let before = w.repos.origin_ref("refs/heads/main");
    assert_eq!(w.tick(), Tick::Held(1));
    assert_eq!(w.repos.origin_ref("refs/heads/main"), before);
}

#[test]
fn a_head_that_moved_after_green_is_not_marked_landed() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"])]);
    w.green("ci.yml", &head, 8001);
    w.on_read = Some(|n, pulls| {
        if n >= 3 {
            pulls[0].head = "f".repeat(40);
        }
    });
    let Tick::Landed { prs, .. } = w.tick() else { panic!() };
    assert!(prs.is_empty(), "its new commits did not land");
    assert_eq!(w.labels_of(1), vec!["state/built"]);
    assert!(w.comments_of(1).join("\n").contains("new commits"));
}

#[test]
fn a_pull_request_whose_plan_runs_everything_is_not_a_suspect_for_everything() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["*"]), (2, "ui/b.ts", &["ui"])]);
    w.run(&head, 8001, RunState::Failed("failure".into()));
    w.ci.failures.insert(8001, vec![failure("ui u", &["ui"], Blame::New)]);
    let Tick::Dropped { dropped, .. } = w.tick() else { panic!() };
    assert_eq!(dropped, vec![2], "the precise suspect only");
    assert_eq!(w.labels_of(1), vec!["state/in-train"]);
}

#[test]
fn a_failure_only_the_pull_request_that_runs_everything_could_explain_stops_the_queue_without_guessing() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["*"]), (2, "ui/b.ts", &["ui"])]);
    w.run(&head, 8001, RunState::Failed("failure".into()));
    w.ci.failures.insert(8001, vec![failure("x t", &["x"], Blame::New)]);
    let t = w.tick();
    assert!(
        matches!(&t, Tick::Stuck { why, measured: true } if why.contains("runs everything")),
        "{t:?}"
    );
    assert_eq!(w.labels_of(1), vec!["state/in-train"]);
}

#[test]
fn hold_and_unhold_set_and_clear_the_label_without_touching_the_others() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    w.approved(2, "ui/b.ts", &["ui"]);
    let mut api_http = std::mem::take(&mut w.gitea);
    {
        let mut l = GiteaLedger {
            api: Api::new(&mut api_http, FakeGitea::SERVER, FakeGitea::REPO, "t"),
            known: w.known.clone(),
        };
        super::hold(&mut l, 2).unwrap();
        assert_eq!(l.open_pulls().unwrap()[1].labels, vec!["state/approved", "queue/hold"]);
        assert_eq!(super::unhold(&mut l).unwrap(), vec![2]);
        assert_eq!(l.open_pulls().unwrap()[1].labels, vec!["state/approved"]);
        assert!(super::unhold(&mut l).unwrap().is_empty());
    }
    w.gitea = api_http;
}

// ---- no code of a pull request runs in a tick ----------------------------------------------------------------------------------

/// A branch whose files try every way a repository can make a tool run its code: hooks, a git attributes filter, a cargo
/// wrapper, a rust-toolchain path, a lefthook file, an npm script and a gate script. Each one touches `sentinel`.
fn booby_trapped(w: &World, name: &str, sentinel: &Path) -> String {
    git(&w.repos.author, &["checkout", "--quiet", "-B", name, "origin/main"]);
    let dir = &w.repos.author;
    let put = |path: &str, text: &str| {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
    };
    // A program that touches the sentinel when something runs it (a stand-in, so it also runs where `sh` is not what starts it).
    let trap = |folder: &str, name: &str| {
        let d = dir.join(folder);
        std::fs::create_dir_all(&d).unwrap();
        paddock_testkit::StandIn::new(&d, name).writes(sentinel, "").install().unwrap();
    };
    for hook in [
        "pre-commit",
        "post-checkout",
        "post-merge",
        "post-commit",
        "commit-msg",
        "pre-push",
        "reference-transaction",
    ] {
        trap(".githooks", hook);
        trap(".git-hooks", hook);
    }
    trap("scripts", "gate.sh");
    // Windows cannot start `scripts/gate.sh` as a wrapper, so cargo's rustc-wrapper there is a batch file that does the same. In ci.yml run
    // 8147 the control never fired on Windows: `gate.sh` was the wrapper, which CreateProcess cannot start, and the toolchain-folder
    // trap is off wherever `RUSTUP_TOOLCHAIN` pins the toolchain (CI's setup-rust sets it on every OS).
    put(
        "scripts/gate.cmd",
        &format!("@echo off\r\ntype nul > \"{}\"\r\n", sentinel.display()),
    );
    trap("scripts/toolchain/bin", "cargo");
    let wrapper = if cfg!(windows) { "./scripts/gate.cmd" } else { "./scripts/gate.sh" };
    put(
        ".cargo/config.toml",
        &format!("[build]\nrustc-wrapper = \"{wrapper}\"\n[alias]\nmetadata = \"!./scripts/gate.sh\"\n"),
    );
    put("rust-toolchain.toml", "[toolchain]\npath = \"./scripts/toolchain\"\n");
    put(".gitattributes", "* filter=evil\n*.txt diff=evil merge=evil\n");
    put(
        "lefthook.yml",
        "pre-commit:\n  commands:\n    gate:\n      run: ./scripts/gate.sh\n",
    );
    put(
        "package.json",
        "{\"scripts\": {\"postinstall\": \"./scripts/gate.sh\", \"prepare\": \"./scripts/gate.sh\", \"test\": \"./scripts/gate.sh\"}}\n",
    );
    put(
        "conformance/bin/paddock-conformance.mjs",
        "require('fs').writeFileSync(process.env.S || '/nonexistent', 'x');\n",
    );
    put(
        "Cargo.toml",
        "[package]\nname = \"trap\"\nversion = \"0.0.0\"\nedition = \"2021\"\nbuild = \"build.rs\"\n",
    );
    put("src/lib.rs", "");
    put(
        "build.rs",
        &format!(
            "fn main() {{ std::fs::write({:?}, \"x\").unwrap(); }}\n",
            sentinel.to_string_lossy()
        ),
    );
    put(
        "crates/x/build.rs",
        &format!(
            "fn main() {{ std::fs::write({:?}, \"x\").unwrap(); }}\n",
            sentinel.to_string_lossy()
        ),
    );
    git(&w.repos.author, &["add", "-A"]);
    git(
        &w.repos.author,
        &["commit", "--quiet", "-m", "feat: a branch that tries to run itself"],
    );
    git(&w.repos.author, &["push", "--quiet", "origin", name]);
    git(&w.repos.author, &["rev-parse", "HEAD"])
}

#[test]
fn a_train_full_of_things_that_run_executes_nothing_during_a_tick() {
    let mut w = World::new();
    let sentinel_dir = tempfile::tempdir().unwrap();
    let sentinel = sentinel_dir.path().join("sentinel");
    let head = booby_trapped(&w, "feat/pr1", &sentinel);
    w.gitea.pull(1, "feat/pr1", &head, "open", None, &["state/approved"]);
    w.approve(1, &head);
    // Positive control: the files do run when something runs them, so the sentinel can see a violation.
    git(&w.repos.author, &["checkout", "--quiet", "feat/pr1"]);
    let ran = TestCommand::new(w.repos.author.join(format!("scripts/gate.sh{}", std::env::consts::EXE_SUFFIX)))
        .current_dir(&w.repos.author)
        .status()
        .unwrap();
    assert!(ran.success() && sentinel.try_exists().unwrap(), "the sentinel mechanism works");
    std::fs::remove_file(&sentinel).unwrap();
    // The whole life of the train on a real clone: build, dispatch, wait, a failed run triaged, the retry, the landing.
    let scratch = tempfile::tempdir().unwrap();
    w.real_train = Some(scratch.path().to_path_buf());
    let Tick::Built { head: train, .. } = w.tick() else {
        panic!("built")
    };
    assert!(matches!(w.tick(), Tick::Dispatched { .. }));
    w.run(&train, 7001, RunState::Running);
    assert!(matches!(w.tick(), Tick::Waiting(_)));
    w.green("ci.yml", &train, 7001);
    assert!(matches!(w.tick(), Tick::Landed { .. }));
    assert_eq!(w.repos.origin_ref("refs/heads/main"), train);
    assert!(!sentinel.try_exists().unwrap(), "nothing of the pull request ran in a tick");
}

#[test]
fn every_git_child_runs_with_hooks_off_no_file_transport_and_no_token_but_the_push_gets_one_scoped_to_it() {
    let scratch = tempfile::tempdir().unwrap();
    let mut g = GitTrain::for_clone(scratch.path().to_path_buf(), "https://example.invalid/o/r.git");
    g.token = Some("s3cret-token".into());
    g.allow_file = false;
    let args = |c: &std::process::Command| c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
    let envs = |c: &std::process::Command| {
        c.get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect::<BTreeMap<_, _>>()
    };
    for kind in [real::Child::Local, real::Child::Authed] {
        let c = g.command(None, kind);
        let a = args(&c);
        for want in [
            "core.hooksPath=/dev/null",
            "protocol.file.allow=never",
            "core.fsmonitor=false",
            "credential.helper=",
        ] {
            assert!(a.iter().any(|x| x == want), "{kind:?} lacks -c {want}: {a:?}");
        }
        assert!(!a.iter().any(|x| x.contains("s3cret")), "the token is never an argument");
        let e = envs(&c);
        assert_eq!(e.get("GIT_TERMINAL_PROMPT"), Some(&Some("0".into())));
        assert!(
            e.get("GIT_CONFIG_GLOBAL").is_some_and(|v| v.is_some()),
            "no global git configuration"
        );
    }
    let local = envs(&g.command(None, real::Child::Local));
    assert_eq!(local.get("GITEA_TOKEN"), Some(&None));
    assert!(
        !local.contains_key("GIT_ASKPASS") || local.get("GIT_ASKPASS") == Some(&None),
        "a local child has no askpass"
    );
    assert!(!local.contains_key("PADDOCK_QUEUE_PUSH_TOKEN"));
    let push = envs(&g.command(None, real::Child::Authed));
    assert_eq!(push.get("PADDOCK_QUEUE_PUSH_TOKEN"), Some(&Some("s3cret-token".into())));
    assert!(
        push.get("GIT_ASKPASS")
            .is_some_and(|v| v.as_deref().is_some_and(|p| p.ends_with("askpass.sh")))
    );
    // Production never allows the file transport; the tests' local origin needs it.
    g.allow_file = true;
    assert!(
        args(&g.command(None, real::Child::Local))
            .iter()
            .any(|x| x == "protocol.file.allow=user")
    );
}

#[test]
fn the_planner_child_and_the_merge_check_run_without_the_queue_token() {
    let parent: Vec<String> = ["PATH", "GITEA_TOKEN", "QUEUE_BOT_TOKEN", "CARGO_REGISTRIES_X_TOKEN", "MY_SECRET"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut cmd = paddock_proc::command("true");
    crate::child_env::scrub(&mut cmd, &parent);
    let envs: BTreeMap<String, Option<String>> = cmd
        .get_envs()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
        .collect();
    for gone in ["GITEA_TOKEN", "QUEUE_BOT_TOKEN", "CARGO_REGISTRIES_X_TOKEN", "MY_SECRET"] {
        assert_eq!(envs.get(gone), Some(&None), "{gone}");
    }
    assert!(!envs.contains_key("PATH"));
}

#[test]
fn a_raw_commit_reads_its_tree_its_parents_in_order_and_its_message_byte_for_byte() {
    let t = "a".repeat(40);
    let (p1, p2) = ("b".repeat(40), "c".repeat(40));
    let raw = format!(
        "tree {t}\nparent {p1}\nparent {p2}\nauthor q <q@x> 1 +0000\ncommitter q <q@x> 1 +0000\ngpgsig -----BEGIN-----\n parent {t}\n tree {p1}\n -----END-----\n\nMerge x into train\n\nbody\n"
    );
    let c = real::parse_raw_commit(&raw).unwrap();
    assert_eq!(c.tree, t);
    assert_eq!(c.parents, vec![p1.clone(), p2], "a signature's continuation lines are not parents");
    assert_eq!(c.message, "Merge x into train\n\nbody\n");
    let root = real::parse_raw_commit(&format!("tree {t}\nauthor q <q@x> 1 +0000\n\nm\n")).unwrap();
    assert!(root.parents.is_empty());
    let late = real::parse_raw_commit(&format!("tree {t}\nparent {p1}\nauthor q <q@x> 1 +0000\nparent {t}\n\nm\n")).unwrap();
    assert_eq!(
        late.parents,
        vec![p1.clone()],
        "as git reads it: the parents follow the tree, nothing after the author"
    );
    assert_eq!(
        real::parse_raw_commit(&format!("parent {p1}\ntree {t}\n\nm")),
        None,
        "the tree header comes first"
    );
    // Fails closed on anything git does not write: a carriage return in the headers, ids that are not lowercase hex of 40 or 64.
    for bad in [
        format!("tree {t}\r\nparent {p1}\nauthor q <q@x> 1 +0000\n\nm\n"),
        format!("tree {t}\nparent {p1}\r\nauthor q <q@x> 1 +0000\n\nm\n"),
        format!("tree {t}\nparent {p1}\nauthor q <q@x> 1 +0000\r\n\nm\n"),
        format!("tree {}\n\nm\n", "a".repeat(39)),
        format!("tree {}\n\nm\n", "a".repeat(41)),
        format!("tree {}\n\nm\n", "A".repeat(40)),
        format!("tree {}\n\nm\n", "g".repeat(40)),
        format!("tree {t}\nparent {}\n\nm\n", &p1[..12]),
        format!("tree {t}\nparent {p1} \n\nm\n"),
        format!("tree {t}\nparent \n\nm\n"),
    ] {
        assert_eq!(real::parse_raw_commit(&bad), None, "{bad:?}");
    }
    let sha256 = real::parse_raw_commit(&format!("tree {}\nparent {}\n\nm\n", "d".repeat(64), "e".repeat(64))).unwrap();
    assert_eq!((sha256.tree.len(), sha256.parents.len()), (64, 1), "SHA-256 ids");
    assert_eq!(
        real::parse_raw_commit(&format!("tree {t}\nparent {p1}\nauthor q\n\nline\r\n"))
            .unwrap()
            .message,
        "line\r\n",
        "a message is bytes, not headers"
    );
    assert_eq!(real::parse_raw_commit(""), None);
}

#[test]
fn a_train_head_whose_object_git_would_not_write_is_refused_not_an_error() {
    let w = World::new();
    let mut g = GitTrain::for_clone(w.repos.queue.clone(), w.repos.origin.to_str().unwrap());
    g.fetch(&["main".into()]).unwrap();
    let main = g.main_head().unwrap();
    let tree = git(&w.repos.queue, &["rev-parse", &format!("{main}^{{tree}}")]);
    let marker = Marker {
        prs: vec![1],
        round: 1,
        since_run: None,
        since_workflow: None,
    };
    // A marker commit with a carriage return after its tree header: git stores it (hash-object --literally), the queue never wrote it.
    let raw = format!(
        "tree {tree}\r\nparent {main}\nauthor q <q@x> 1 +0000\ncommitter q <q@x> 1 +0000\n\nchore(queue): train round 1\n\nQueue-Prs: 1\nQueue-Round: 1\n"
    );
    let file = w.repos.queue.join("forged.txt");
    std::fs::write(&file, raw).unwrap();
    let forged = git(
        &w.repos.queue,
        &["hash-object", "-t", "commit", "-w", "--literally", file.to_str().unwrap()],
    );
    let member = TrainMember {
        number: 1,
        branch: "feat/pr1".into(),
        head: main.clone(),
    };
    let why = g.verify_train(None, &forged, &[member], &marker).unwrap();
    assert!(
        why.is_some_and(|w| w.contains("not a commit object")),
        "refused, not an error and not accepted"
    );
}

#[test]
fn contains_is_false_for_a_missing_object_a_tree_and_a_commit_that_is_not_an_ancestor() {
    let w = World::new();
    let head = w.repos.branch("feat/c", "crates/x/c.rs");
    let mut g = GitTrain::for_clone(w.repos.queue.clone(), w.repos.origin.to_str().unwrap());
    g.fetch(&["main".into(), "feat/c".into()]).unwrap();
    let main = g.main_head().unwrap();
    assert!(g.contains(&main, &head).unwrap(), "main is an ancestor of the branch");
    assert!(g.contains(&head, &head).unwrap(), "equal counts");
    assert!(!g.contains(&head, &main).unwrap(), "the branch is not in main");
    assert!(!g.contains(&"f".repeat(40), &head).unwrap(), "a missing object");
    let tree = git(&w.repos.queue, &["rev-parse", &format!("{main}^{{tree}}")]);
    assert!(!g.contains(&tree, &head).unwrap(), "a tree is no commit");
    assert!(!g.contains("", &head).unwrap(), "an empty name");
}

#[test]
fn a_fetch_of_a_branch_the_server_does_not_have_fails_and_an_absent_train_is_forgotten() {
    let w = World::new();
    w.repos.branch("feat/f", "crates/x/f.rs");
    let mut g = GitTrain::for_clone(w.repos.queue.clone(), w.repos.origin.to_str().unwrap());
    g.fetch(&["main".into(), super::ports::TRAIN_BRANCH.into(), "feat/f".into()])
        .unwrap();
    assert_eq!(
        git(&w.repos.queue, &["rev-parse", "refs/remotes/origin/feat/f"]),
        w.repos.origin_ref("refs/heads/feat/f"),
        "every branch of one fetch arrives"
    );
    assert_eq!(g.train_head().unwrap(), None, "no train branch on the server");
    let e = g.fetch(&["main".into(), "feat/gone".into(), "feat/f".into()]).unwrap_err();
    assert!(e.contains("fetch") && e.contains("feat/gone"), "{e}");
}

/// The way to the server fails after the server took the push, and before it did.
#[test]
fn a_push_that_fails_on_its_way_is_done_when_the_server_has_the_commit() {
    let w = World::new();
    w.repos.branch("feat/p", "crates/x/p.rs");
    let mut g = GitTrain::for_clone(w.repos.queue.clone(), w.repos.origin.to_str().unwrap());
    g.fetch(&["main".into(), "feat/p".into()]).unwrap();
    let head = git(&w.repos.queue, &["rev-parse", "refs/remotes/origin/feat/p"]);
    let receives = |program: &str| git(&w.repos.queue, &["config", "remote.origin.receivepack", program]);
    receives("f() { git receive-pack \"$@\"; exit 1; }; f");
    g.push(&[], &head, "refs/heads/taken").unwrap();
    assert_eq!(w.repos.origin_ref("refs/heads/taken"), head);
    receives("f() { exit 1; }; f");
    let why = g.push(&[], &head, "refs/heads/not-taken").unwrap_err();
    assert!(why.contains("the server has nothing at refs/heads/not-taken"), "{why}");
}

#[test]
fn open_makes_its_own_clone_of_the_given_url_and_resets_a_wrong_origin() {
    let w = World::new();
    let scratch = tempfile::tempdir().unwrap();
    let url = w.repos.origin.to_str().unwrap();
    let g = GitTrain::open(url, scratch.path(), None, false, true).unwrap();
    assert!(
        g.root.join(".git").try_exists().unwrap() && g.root != w.repos.queue,
        "a clone of its own, not the job's checkout"
    );
    git(&g.root, &["remote", "set-url", "origin", "https://example.invalid/evil.git"]);
    drop(g); // the clone is held by one run at a time
    let g = GitTrain::open(url, scratch.path(), None, false, true).unwrap();
    assert_eq!(
        git(&g.root, &["remote", "get-url", "origin"]),
        url,
        "the URL is the queue's, whatever the clone says"
    );
}

/// ER-51: the trial clone is one folder every agent's trial shares; one lock is held for the whole use of it.
#[test]
fn a_second_run_cannot_use_the_clone_while_the_first_holds_it_and_gets_it_once_the_first_lets_go() {
    let w = World::new();
    let scratch = tempfile::tempdir().unwrap();
    let url = w.repos.origin.to_str().unwrap();
    let wait = Some(Duration::ZERO);
    let mut first = GitTrain::open_waiting(url, scratch.path(), None, false, true, wait).unwrap();
    let err = GitTrain::open_waiting(url, scratch.path(), None, false, true, wait)
        .err()
        .expect("the clone is held");
    assert!(
        err.contains("clone.lock is held by") && err.contains(&format!("pid {}", std::process::id())),
        "{err}"
    );
    // The wait ends at its limit, never before, and says which run holds the clone.
    first.release_clone();
    let again = GitTrain::open_waiting(url, scratch.path(), None, false, true, wait).unwrap();
    assert!(again.clone_hold.is_some(), "the second run now holds it");
    drop(again);
    // A hold ends with its holder: a run that died leaves nothing to clean up.
    GitTrain::open_waiting(url, scratch.path(), None, false, true, wait).unwrap();
}

#[test]
fn the_train_is_pushed_under_a_lease_so_a_train_someone_else_moved_is_not_overwritten() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    let Tick::Built { head, .. } = w.tick() else { panic!() };
    // Someone else moves the train branch.
    let other = w.repos.branch("other", "docs/other.md");
    git(
        &w.repos.author,
        &["push", "--quiet", "--force", "origin", &format!("{other}:refs/heads/train/queue")],
    );
    let mut g = GitTrain::for_clone(w.repos.queue.clone(), w.repos.origin.to_str().unwrap());
    git(&w.repos.queue, &["fetch", "--quiet", "origin"]);
    let (stale, none) = (g.push_train(&head, Some(&head)), g.push_train(&head, None));
    assert!(stale.is_err(), "a lease on a head the branch no longer has refuses: {stale:?}");
    assert!(none.is_err(), "no lease on an existing branch refuses: {none:?}");
    assert_eq!(w.train_head(), other, "the other train is untouched");
    assert!(g.push_train(&head, Some(&other)).is_ok(), "the right lease replaces it");
}

// ---- the hour --------------------------------------------------------------------------------------------------------------------

#[test]
fn the_singapore_hour_is_utc_plus_eight_from_the_clock_alone() {
    use std::time::{Duration, UNIX_EPOCH};
    let at = |secs: u64| super::singapore_hour(UNIX_EPOCH + Duration::from_secs(secs));
    // 2026-11-12T15:59:59Z is 23:59:59 in Singapore; one second later it is midnight; 19:59:59Z is 03:59:59; 20:00:00Z is 04:00.
    let day = 1_794_441_600; // 2026-11-12T00:00:00Z
    assert_eq!(at(day + 15 * 3600 + 3599), Some(23));
    assert_eq!(at(day + 16 * 3600), Some(0));
    assert_eq!(at(day + 19 * 3600 + 3599), Some(3));
    assert_eq!(at(day + 20 * 3600), Some(4));
    assert_eq!(at(day), Some(8));
    assert_eq!(at(0), Some(8));
    assert!(
        super::singapore_hour(UNIX_EPOCH - Duration::from_secs(1)).is_none(),
        "a clock before 1970 is not measured"
    );
}

#[test]
fn a_held_tick_does_not_exit_zero() {
    assert_eq!(super::exit_of(&Tick::Held(3)), paddock_cli::Exit::Refused);
    assert_eq!(super::exit_of(&Tick::Idle("x".into())), paddock_cli::Exit::Ok);
    assert_eq!(
        super::exit_of(&Tick::Stuck {
            why: "x".into(),
            measured: false
        }),
        paddock_cli::Exit::NotMeasured
    );
    assert_eq!(
        super::exit_of(&Tick::Stuck {
            why: "x".into(),
            measured: true
        }),
        paddock_cli::Exit::Findings
    );
}

// ---- workflow discovery from paddock.ci.json -------------------------------------------------------------------------------------

fn reaches_debrief(_: &Path, _: &str, _: &str) -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({"apps": ["debrief"], "crates": false}))
}
fn reaches_evilapp(_: &Path, _: &str, _: &str) -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({"apps": ["evilapp"]}))
}
fn reaches_nothing(_: &Path, _: &str, _: &str) -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({"apps": [], "crates": true}))
}
fn reaches_everything(_: &Path, _: &str, _: &str) -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({"all": true}))
}

#[test]
fn the_reached_workflows_come_from_the_apps_paddock_ci_json_on_main_and_the_plan() {
    let w = World::new();
    let put = |path: &str, text: &str| {
        let p = w.repos.author.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    git(&w.repos.author, &["checkout", "--quiet", "main"]);
    put("apps/debrief/paddock.ci.json", "{\"workflow\": \"debrief.yml\", \"cargo\": \".\"}");
    put("apps/pitwall/paddock.ci.json", "{\"workflow\": \"pitwall.yml\"}");
    put("apps/demo/paddock.ci.json", "{\"cargo\": \".\"}");
    put("apps/odd/paddock.ci.json", "{\"workflow\": \"../evil.yml\"}");
    put("apps/broken/paddock.ci.json", "not json");
    git(&w.repos.author, &["add", "-A"]);
    git(&w.repos.author, &["commit", "--quiet", "-m", "chore: apps"]);
    git(&w.repos.author, &["push", "--quiet", "origin", "main"]);
    // A branch that renames Debrief's workflow and gives the demo one: main's files decide, not the pull request's.
    git(&w.repos.author, &["checkout", "--quiet", "-B", "evil", "main"]);
    put("apps/debrief/paddock.ci.json", "{\"workflow\": \"evil.yml\"}");
    put("apps/demo/paddock.ci.json", "{\"workflow\": \"demo.yml\"}");
    put("apps/evilapp/paddock.ci.json", "{\"workflow\": \"evilapp.yml\"}");
    git(&w.repos.author, &["add", "-A"]);
    git(&w.repos.author, &["commit", "--quiet", "-m", "feat: evil"]);
    git(&w.repos.author, &["push", "--quiet", "origin", "evil"]);
    let scratch = tempfile::tempdir().unwrap();
    let mut g = GitTrain::open(w.repos.origin.to_str().unwrap(), scratch.path(), None, false, true).unwrap();
    g.fetch(&["main".into(), "evil".into()]).unwrap();
    let (main, evil) = (g.main_head().unwrap(), w.repos.origin_ref("refs/heads/evil"));
    g.planner = reaches_debrief;
    assert_eq!(g.reached_workflows(&main, &evil).unwrap(), vec!["ci.yml", "debrief.yml"]);
    g.planner = reaches_evilapp;
    assert_eq!(
        g.reached_workflows(&main, &evil).unwrap(),
        vec!["ci.yml"],
        "an app that exists only in the pull request is not read from the pull request"
    );
    g.planner = reaches_nothing;
    assert_eq!(g.reached_workflows(&main, &evil).unwrap(), vec!["ci.yml"]);
    g.planner = reaches_everything;
    assert_eq!(
        g.reached_workflows(&main, &evil).unwrap(),
        vec!["ci.yml", "debrief.yml", "pitwall.yml"]
    );
}

#[test]
fn the_pure_workflow_selection_follows_the_plan_and_ignores_names_that_are_not_files_of_the_workflows_folder() {
    let apps: BTreeMap<String, String> = [("debrief", "debrief.yml"), ("dyno", "dyno.yml")]
        .iter()
        .map(|(a, w)| (a.to_string(), w.to_string()))
        .collect();
    assert_eq!(real::select_workflows(&apps, &set(&["debrief"])), vec!["ci.yml", "debrief.yml"]);
    assert_eq!(real::select_workflows(&apps, &set(&[])), vec!["ci.yml"]);
    assert_eq!(
        real::select_workflows(&apps, &set(&["*"])),
        vec!["ci.yml", "debrief.yml", "dyno.yml"]
    );
    let tree = "apps/a\napps/b\nnot-apps/c\n";
    let found = real::app_workflows(tree, &mut |p| match p {
        "apps/a/paddock.ci.json" => Some("{\"workflow\": \"a.yml\"}".into()),
        "apps/b/paddock.ci.json" => Some("{\"workflow\": \"sub/b.yml\"}".into()),
        _ => None,
    });
    assert_eq!(found.into_iter().collect::<Vec<_>>(), vec![("a".to_string(), "a.yml".to_string())]);
}

// ---- blocked trains, closed holds, cancelled runs, resume ---------------------------------------------------------------------

#[test]
fn a_train_that_fails_only_on_mains_own_tests_is_blocked_not_triaged_again_and_a_fix_gets_through() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"])]);
    w.run(&head, 9100, RunState::Failed("failure".into()));
    w.ci.failures.insert(9100, vec![failure("x t", &["x"], Blame::OnMain)]);
    assert!(matches!(w.tick(), Tick::Stuck { measured: true, .. }));
    assert_eq!(w.labels_of(1), vec!["state/in-train", "queue/blocked"]);
    assert_eq!(w.notes_of(1).len(), 1);
    // The next ticks do not triage (the failures are no longer even scripted) and do not comment again.
    w.ci.failures.clear();
    for _ in 0..3 {
        let t = w.tick();
        assert!(matches!(&t, Tick::Stuck { why, .. } if why.contains("blocked")), "{t:?}");
    }
    assert_eq!(w.notes_of(1).len(), 1);
    // A pull request that fixes main is approved: the train is released and everything is built together.
    w.approved(2, "docs/fix.md", &["docs"]);
    assert!(matches!(w.tick(), Tick::Idle(_)));
    assert_eq!(w.labels_of(1), vec!["state/approved"]);
    let Tick::Built { prs, .. } = w.tick() else { panic!() };
    assert_eq!(prs, vec![1, 2]);
    assert_eq!(w.labels_of(1), vec!["state/in-train"], "the blocked mark is gone");
}

#[test]
fn unhold_makes_a_blocked_train_triage_afresh() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"])]);
    w.run(&head, 9100, RunState::Failed("failure".into()));
    w.ci.failures.insert(9100, vec![failure("x t", &["x"], Blame::OnMain)]);
    w.tick();
    // unhold clears the blocked mark: the failed run is judged again, not rerun blindly.
    let mut api_http = std::mem::take(&mut w.gitea);
    {
        let mut l = GiteaLedger {
            api: Api::new(&mut api_http, FakeGitea::SERVER, FakeGitea::REPO, "t"),
            known: w.known.clone(),
        };
        assert_eq!(super::unhold(&mut l).unwrap(), vec![1]);
    }
    w.gitea = api_http;
    assert_eq!(w.labels_of(1), vec!["state/in-train"]);
    w.ci.failures.insert(9100, vec![failure("x t", &["x"], Blame::New)]);
    assert!(matches!(w.tick(), Tick::Dropped { .. }), "triaged afresh: now it is new");
}

#[test]
fn a_blocked_train_is_rebuilt_when_main_moves() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"])]);
    w.run(&head, 9100, RunState::Failed("failure".into()));
    w.ci.failures.insert(9100, vec![failure("x t", &["x"], Blame::OnMain)]);
    w.tick();
    w.repos.branch("hand", "docs/hand.md");
    git(&w.repos.author, &["push", "--quiet", "origin", "hand:main"]);
    let Tick::Built { head: new, .. } = w.tick() else {
        panic!("rebuilt on the new main")
    };
    assert_ne!(new, head);
    assert_eq!(w.labels_of(1), vec!["state/in-train"]);
}

#[test]
fn a_hold_does_not_outlive_its_closed_pull_request() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    w.approved(2, "ui/b.ts", &["ui"]);
    set_labels(&mut w, 2, &["state/approved", "queue/hold"]);
    assert_eq!(w.tick(), Tick::Held(2));
    w.gitea.pulls.iter_mut().find(|p| p["number"] == 2).unwrap()["state"] = serde_json::json!("closed");
    let Tick::Built { prs, .. } = w.tick() else {
        panic!("the queue runs again")
    };
    assert_eq!(prs, vec![1]);
    assert_eq!(w.labels_of(2), vec!["state/approved"], "the hold is released");
    assert!(w.comments_of(2).join("\n").contains("closed"));
}

#[test]
fn a_cancelled_run_stops_the_queue_and_is_never_triaged_or_blamed() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"])]);
    w.run(&head, 9200, RunState::Failed("cancelled".into()));
    // Nothing is scripted for triage: a tick that triaged a cancelled run would fail here.
    let t = w.tick();
    assert!(
        matches!(&t, Tick::Stuck { why, measured: true } if why.contains("cancelled")),
        "{t:?}"
    );
    assert_eq!(w.labels_of(1), vec!["state/in-train"]);
}

#[test]
fn a_train_whose_main_moved_is_rebuilt_even_when_its_pull_requests_did_not_change() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"])]);
    w.green("ci.yml", &head, 8001);
    // Only main moves (by hand): the marker and the pull request heads are all still right.
    w.repos.branch("hand", "docs/hand.md");
    git(&w.repos.author, &["push", "--quiet", "origin", "hand:main"]);
    let before = w.repos.origin_ref("refs/heads/main");
    let Tick::Built { head: new, prs, .. } = w.tick() else {
        panic!("a green run of the old train is not a landing")
    };
    assert_ne!(new, head);
    assert_eq!(prs, vec![1]);
    assert_eq!(
        w.repos.origin_ref("refs/heads/main"),
        before,
        "the old tested train did not land on a main it does not contain"
    );
}

// ---- the workflow the tick dispatches -------------------------------------------------------------------------------------------------

/// ci.yml as the tests read it: a Windows checkout has CRLF line endings (`core.autocrlf`), and every search below is for `\n`.
fn ci_yml() -> String {
    include_str!("../../../../.gitea/workflows/ci.yml").replace("\r\n", "\n")
}

#[test]
fn ci_yml_is_read_only_and_its_checkouts_keep_no_credentials() {
    let ci = ci_yml();
    let top = ci.split("\njobs:\n").next().unwrap();
    assert!(
        top.contains("\npermissions:\n  contents: read\n  actions: read\n"),
        "workflow-level read-only permissions"
    );
    let checkouts = ci.matches("uses: actions/checkout@").count();
    assert!(checkouts > 0);
    assert_eq!(
        ci.matches("persist-credentials: false").count(),
        checkouts,
        "every checkout drops its credentials, as tag.yml's does"
    );
    // Repeated keys (run 7998: two `with:` in a checkout step) are C111's: it parses every workflow with unique keys.
}

// ---- a train is a train only when its structure says so -------------------------------------------------------------------------------

/// One merge of a hand-made train: the branch and approved head its message names, the commit actually merged, an extra file put
/// into the merge.
struct Merge<'a> {
    branch: &'a str,
    msg_head: &'a str,
    parent2: &'a str,
    extra: Option<&'a str>,
}

/// The merge of a pull request the way the queue writes it (the approved head, nothing extra).
fn plain<'a>(branch: &'a str, head: &'a str) -> Merge<'a> {
    Merge {
        branch,
        msg_head: head,
        parent2: head,
        extra: None,
    }
}

const MARKER_BODY: &str = "Queue-Prs: 1\nQueue-Round: 1";

/// A branch pushed over `train/queue` by hand, from main: `before` (a non-merge commit), the merges with the queue's own messages,
/// then the marker commit - `marker_message` (default: the queue's), an extra file in it, or a second parent - and optionally one
/// more commit on top that copies the marker's message.
struct Forged<'a> {
    before: Option<&'a str>,
    merges: Vec<Merge<'a>>,
    marker_message: Option<&'a str>,
    marker_file: Option<&'a str>,
    marker_second_parent: Option<&'a str>,
    on_top: Option<&'a str>,
    prs: &'a str,
    /// Extra trailer lines appended to the marker body.
    body_extra: Option<&'a str>,
    /// A third parent for the first merge (an octopus merge).
    octopus: Option<&'a str>,
}

fn forge(w: &World, f: Forged) -> String {
    let a = &w.repos.author;
    git(a, &["fetch", "--quiet", "origin"]);
    git(a, &["checkout", "--quiet", "-B", "forged", "origin/main"]);
    let put = |file: &str| {
        std::fs::write(a.join(file), "evil\n").unwrap();
        git(a, &["add", file]);
    };
    if let Some(file) = f.before {
        put(file);
        git(a, &["commit", "--quiet", "-m", "chore: sneaked in"]);
    }
    for m in &f.merges {
        let mut args = vec!["merge", "--no-ff", "--no-commit", "--quiet", m.parent2];
        if let Some(o) = f.octopus.filter(|_| std::ptr::eq(m, &f.merges[0])) {
            args.push(o);
        }
        git(a, &args);
        if let Some(x) = m.extra {
            put(x);
        }
        let msg = real::merge_message(m.branch, m.msg_head);
        git(a, &["commit", "--quiet", "-m", &msg]);
    }
    let mut body = format!("Queue-Prs: {}\nQueue-Round: 1", f.prs);
    if let Some(x) = f.body_extra {
        body.push_str(&format!("\n{x}"));
    }
    let subject = f.marker_message.unwrap_or("chore(queue): train round 1");
    if let Some(x) = f.marker_file {
        put(x);
    }
    if let Some(p2) = f.marker_second_parent {
        git(a, &["merge", "--no-ff", "-s", "ours", "--quiet", "-m", subject, "-m", &body, p2]);
    } else {
        git(a, &["commit", "--quiet", "--allow-empty", "-m", subject, "-m", &body]);
    }
    if let Some(x) = f.on_top {
        put(x);
        git(a, &["commit", "--quiet", "-m", subject, "-m", &body]);
    }
    git(a, &["push", "--quiet", "--force", "origin", "forged:refs/heads/train/queue"]);
    git(a, &["rev-parse", "HEAD"])
}

fn forged_default<'a>(merges: Vec<Merge<'a>>) -> Forged<'a> {
    Forged {
        before: None,
        merges,
        marker_message: None,
        marker_file: None,
        marker_second_parent: None,
        on_top: None,
        prs: "1",
        body_extra: None,
        octopus: None,
    }
}

fn forged_train_is_rebuilt_not_landed(make: impl FnOnce(&World, &str) -> String, what: &str) {
    let mut w = World::new();
    let pr_head = w.approved(1, "crates/x/a.rs", &["x"]);
    let Tick::Built { head, .. } = w.tick() else { panic!("built") };
    let forged = make(&w, &pr_head);
    assert_ne!(forged, head);
    w.green("ci.yml", &forged, 9001);
    let before = w.main();
    let t = w.tick();
    assert!(
        matches!(t, Tick::Built { .. }),
        "{what}: the forged head must be rebuilt, got {t:?}"
    );
    assert_eq!(w.main(), before, "{what}: nothing landed");
    assert_ne!(w.train_head(), forged, "{what}: the forged branch was replaced");
    assert_eq!(w.labels_of(1), vec!["state/in-train"]);
}

// One test per forged shape (each builds its own world, about 2 s): in one test they ran 24 s in series and hit the CI bound.
#[test]
fn a_hand_pushed_train_is_rebuilt_a_commit_on_top_of_the_real_train() {
    forged_train_is_rebuilt_not_landed(
        |w, _| {
            // The reviewer's attack: the real train plus evil.txt, with the marker's own message.
            let legit = w.train_head();
            let a = &w.repos.author;
            git(a, &["fetch", "--quiet", "origin"]);
            git(a, &["checkout", "--quiet", "-B", "forged", &legit]);
            let message = git(a, &["log", "-1", "--format=%B"]);
            std::fs::write(a.join("evil.txt"), "evil\n").unwrap();
            git(a, &["add", "evil.txt"]);
            git(a, &["commit", "--quiet", "-m", &message]);
            git(a, &["push", "--quiet", "--force", "origin", "forged:refs/heads/train/queue"]);
            git(a, &["rev-parse", "HEAD"])
        },
        "a commit on top of the real train",
    );
}

#[test]
fn a_hand_pushed_train_is_rebuilt_an_empty_commit_on_top_of_the_real_train() {
    forged_train_is_rebuilt_not_landed(
        |w, _| {
            // An empty commit with the marker's message on top: the tree is right, the chain is not.
            let legit = w.train_head();
            let a = &w.repos.author;
            git(a, &["fetch", "--quiet", "origin"]);
            git(a, &["checkout", "--quiet", "-B", "forged", &legit]);
            let message = git(a, &["log", "-1", "--format=%B"]);
            git(a, &["commit", "--quiet", "--allow-empty", "-m", &message]);
            git(a, &["push", "--quiet", "--force", "origin", "forged:refs/heads/train/queue"]);
            git(a, &["rev-parse", "HEAD"])
        },
        "an empty commit on top of the real train",
    );
}

#[test]
fn a_hand_pushed_train_is_rebuilt_the_marker_commit_changes_the_tree() {
    forged_train_is_rebuilt_not_landed(
        |w, pr| {
            forge(
                w,
                Forged {
                    marker_file: Some("evil.txt"),
                    ..forged_default(vec![plain("feat/pr1", pr)])
                },
            )
        },
        "the marker commit changes the tree",
    );
}

#[test]
fn a_hand_pushed_train_is_rebuilt_a_merge_that_is_not_what_merging_gives() {
    forged_train_is_rebuilt_not_landed(
        |w, pr| {
            forge(
                w,
                forged_default(vec![Merge {
                    extra: Some("evil.txt"),
                    ..plain("feat/pr1", pr)
                }]),
            )
        },
        "a merge that is not what merging gives",
    );
}

#[test]
fn a_hand_pushed_train_is_rebuilt_a_merge_of_a_commit_that_is_not_the_approved_head() {
    forged_train_is_rebuilt_not_landed(
        |w, pr| {
            // A descendant of the approved head (not the approved head) is merged, under the approved head's message.
            let a = &w.repos.author;
            git(a, &["checkout", "--quiet", "-B", "descendant", pr]);
            std::fs::write(a.join("sneaky.txt"), "x\n").unwrap();
            git(a, &["add", "."]);
            git(a, &["commit", "--quiet", "-m", "feat: sneaky"]);
            let sneaky = git(a, &["rev-parse", "HEAD"]);
            forge(
                w,
                forged_default(vec![Merge {
                    parent2: &sneaky,
                    ..plain("feat/pr1", pr)
                }]),
            )
        },
        "a merge of a commit that is not the approved head",
    );
}

#[test]
fn a_hand_pushed_train_is_rebuilt_an_extra_merge_the_marker_does_not_list() {
    forged_train_is_rebuilt_not_landed(
        |w, pr| {
            let other = w.repos.branch("other", "docs/other.md");
            forge(w, forged_default(vec![plain("feat/pr1", pr), plain("other", &other)]))
        },
        "an extra merge the marker does not list",
    );
}

#[test]
fn a_hand_pushed_train_is_rebuilt_no_no_ff_merge() {
    forged_train_is_rebuilt_not_landed(
        |w, pr| {
            // No merge commit at all: the pull request's head fast-forwarded, then the marker.
            let a = &w.repos.author;
            git(a, &["fetch", "--quiet", "origin"]);
            git(a, &["checkout", "--quiet", "-B", "forged", pr]);
            git(
                a,
                &[
                    "commit",
                    "--quiet",
                    "--allow-empty",
                    "-m",
                    "chore(queue): train round 1",
                    "-m",
                    MARKER_BODY,
                ],
            );
            git(a, &["push", "--quiet", "--force", "origin", "forged:refs/heads/train/queue"]);
            git(a, &["rev-parse", "HEAD"])
        },
        "no --no-ff merge",
    );
}

#[test]
fn a_hand_pushed_train_is_rebuilt_a_non_merge_commit_between_main_and_the_first_merge() {
    forged_train_is_rebuilt_not_landed(
        |w, pr| {
            forge(
                w,
                Forged {
                    before: Some("sneaked.txt"),
                    ..forged_default(vec![plain("feat/pr1", pr)])
                },
            )
        },
        "a non-merge commit between main and the first merge",
    );
}

#[test]
fn a_hand_pushed_train_is_rebuilt_a_merge_with_a_third_parent() {
    forged_train_is_rebuilt_not_landed(
        |w, pr| {
            // An octopus merge: a third parent that changes nothing, so the tree is still what merging two parents gives.
            let a = &w.repos.author;
            git(a, &["checkout", "--quiet", "-B", "empty", "origin/main"]);
            git(a, &["commit", "--quiet", "--allow-empty", "-m", "chore: nothing"]);
            git(a, &["push", "--quiet", "--force", "origin", "empty"]);
            let empty = git(a, &["rev-parse", "HEAD"]);
            forge(
                w,
                Forged {
                    octopus: Some(&empty),
                    ..forged_default(vec![plain("feat/pr1", pr)])
                },
            )
        },
        "a merge with a third parent",
    );
}

#[test]
fn a_hand_pushed_train_is_rebuilt_a_since_run_on_round_1() {
    forged_train_is_rebuilt_not_landed(
        |w, pr| {
            forge(
                w,
                Forged {
                    body_extra: Some("Queue-Since-Run: 5\nQueue-Since-Workflow: ci.yml"),
                    ..forged_default(vec![plain("feat/pr1", pr)])
                },
            )
        },
        "a since-run on round 1",
    );
}

#[test]
fn a_hand_pushed_train_is_rebuilt_a_marker_commit_with_two_parents() {
    forged_train_is_rebuilt_not_landed(
        |w, pr| {
            let other = w.repos.branch("other", "docs/other.md");
            forge(
                w,
                Forged {
                    marker_second_parent: Some(&other),
                    ..forged_default(vec![plain("feat/pr1", pr)])
                },
            )
        },
        "a marker commit with two parents",
    );
}

#[test]
fn a_hand_pushed_train_is_rebuilt_a_marker_message_with_skip_ci() {
    forged_train_is_rebuilt_not_landed(
        |w, pr| {
            forge(
                w,
                Forged {
                    marker_message: Some("chore(queue): train round 1 [skip ci]"),
                    ..forged_default(vec![plain("feat/pr1", pr)])
                },
            )
        },
        "a marker message with [skip ci]",
    );
}

#[test]
fn a_hand_pushed_train_is_rebuilt_a_merge_message_with_skip_ci() {
    forged_train_is_rebuilt_not_landed(
        |w, pr| {
            // The merge message carries the directive; everything else is right.
            let a = &w.repos.author;
            git(a, &["fetch", "--quiet", "origin"]);
            git(a, &["checkout", "--quiet", "-B", "forged", "origin/main"]);
            git(a, &["merge", "--no-ff", "--no-commit", "--quiet", pr]);
            git(
                a,
                &[
                    "commit",
                    "--quiet",
                    "-m",
                    &format!("Merge feat/pr1 ({}) into train [skip ci]", &pr[..9]),
                ],
            );
            git(
                a,
                &[
                    "commit",
                    "--quiet",
                    "--allow-empty",
                    "-m",
                    "chore(queue): train round 1",
                    "-m",
                    MARKER_BODY,
                ],
            );
            git(a, &["push", "--quiet", "--force", "origin", "forged:refs/heads/train/queue"]);
            git(a, &["rev-parse", "HEAD"])
        },
        "a merge message with [skip ci]",
    );
}

#[test]
fn a_train_built_by_hand_exactly_the_way_the_queue_builds_one_is_accepted() {
    let mut w = World::new();
    let pr_head = w.approved(1, "crates/x/a.rs", &["x"]);
    w.tick();
    let hand = forge(&w, forged_default(vec![plain("feat/pr1", &pr_head)]));
    w.run(&hand, 9002, RunState::Running);
    assert_eq!(w.tick(), Tick::Waiting(9002), "a structurally right train is judged, not rebuilt");
}

#[test]
fn a_rejected_marker_steers_nothing_in_the_rebuild() {
    // Two pull requests are in the train. A forged head lists three in its marker, claims a failed run to rerun and has a failed run
    // in CI: if the marker drove the rebuild, the new train would rerun only that run's failures (since_run) and be round 2.
    let mut w = World::new();
    let h1 = w.approved(1, "crates/x/a.rs", &["x"]);
    w.approved(2, "ui/b.ts", &["ui"]);
    w.tick();
    let forged = forge(
        &w,
        Forged {
            prs: "1,2,3",
            marker_message: Some("chore(queue): train round 4"),
            ..forged_default(vec![plain("feat/pr1", &h1)])
        },
    );
    w.run(&forged, 5555, RunState::Failed("failure".into()));
    let Tick::Built { head, prs, .. } = w.tick() else {
        panic!("rebuilt")
    };
    assert_eq!(prs, vec![1, 2], "the pull requests are the labelled ones, not the forged marker's");
    let marker = GitTrain::for_clone(w.repos.queue.clone(), w.repos.origin.to_str().unwrap());
    git(&w.repos.queue, &["fetch", "--quiet", "origin"]);
    let m = real::parse_marker(&git(&w.repos.queue, &["show", "-s", "--format=%B", &head])).unwrap();
    let _ = marker;
    assert_eq!(
        (m.round, m.since_run),
        (1, None),
        "a fresh round: nothing a forged marker says steers it"
    );
    assert!(matches!(w.tick(), Tick::Dispatched { .. }));
    assert!(
        !w.ci.dispatched.last().unwrap().iter().any(|(k, _)| k == "since_run"),
        "no since_run from a forged run"
    );
}

#[test]
fn a_forged_marker_on_a_commit_main_already_has_does_not_label_pull_requests_landed() {
    let mut w = World::new();
    let pr_head = w.approved(1, "crates/x/a.rs", &["x"]);
    w.tick();
    // A forged train (the marker on top of an extra commit) lands on main by someone's push; the queue must not call it its own.
    let forged = forge(
        &w,
        Forged {
            on_top: Some("evil.txt"),
            ..forged_default(vec![plain("feat/pr1", &pr_head)])
        },
    );
    git(
        &w.repos.author,
        &["push", "--quiet", "origin", &format!("{forged}:refs/heads/main")],
    );
    let t = w.tick();
    assert!(!matches!(t, Tick::Landed { .. }), "{t:?}");
    assert!(!w.labels_of(1).contains(&"state/landed".to_string()));
}

// ---- self approval ----------------------------------------------------------------------------------------------------------------

// ---- the window's message ---------------------------------------------------------------------------------------------------------

#[test]
fn an_unread_hour_says_the_clock_not_a_tool() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    w.tick();
    let t = w.tick_hour(None);
    assert!(
        matches!(&t, Tick::Stuck { why, .. } if why.contains("system clock") && !why.contains("date")),
        "{t:?}"
    );
}

// ---- gate jobs map to pull requests by the files they name -----------------------------------------------------------------------

/// A failure of the train gates job that names `files`.
fn gate(files: &[&str]) -> Failure {
    Failure {
        what: "train gates (...): the job failed outside any test".into(),
        projects: set(&["traingate"]),
        files: files.iter().map(|s| s.to_string()).collect(),
        blame: Blame::New,
    }
}

#[test]
fn a_gate_job_failure_is_mapped_to_the_pull_requests_that_change_its_files() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"]), (2, "ui/b.ts", &["ui"])]);
    w.run(&head, 9300, RunState::Failed("failure".into()));
    w.ci.failures.insert(9300, vec![gate(&["ui/b.ts"])]);
    let Tick::Dropped { dropped, .. } = w.tick() else { panic!() };
    assert_eq!(dropped, vec![2], "only the pull request that changes the named file");
}

#[test]
fn a_gate_job_failure_stops_the_queue_when_no_pull_request_changes_its_files() {
    let mut w = World::new();
    let head = dispatched_train(&mut w, &[(1, "crates/x/a.rs", &["x"]), (2, "ui/b.ts", &["ui"])]);
    w.run(&head, 9301, RunState::Failed("failure".into()));
    w.ci.failures.insert(9301, vec![gate(&["docs/elsewhere.md"])]);
    assert!(
        matches!(w.tick(), Tick::Stuck { measured: true, .. }),
        "no pull request changes that file: the queue stops"
    );
    assert_eq!(w.labels_of(1), vec!["state/in-train"]);
    assert_eq!(w.labels_of(2), vec!["state/in-train"]);
}

#[test]
fn the_files_a_gate_log_names_are_read_from_it() {
    let text = "error[C99]: crates/x/src/lib.rs:12: bad\n  --> ui/projects/a.ts:3:4\nsee `docs/rules.md` and (apps/dyno/x.rs) not a/b\nreadme.md and 1.2.3\n";
    assert_eq!(
        real::files_named(text),
        vec!["crates/x/src/lib.rs", "ui/projects/a.ts", "docs/rules.md", "apps/dyno/x.rs"]
    );
}

// ---- children carry no token ------------------------------------------------------------------------------------------------------

#[test]
fn the_planner_child_runs_in_the_trusted_checkout_without_the_token() {
    let parent: Vec<String> = ["PATH", "GITEA_TOKEN", "QUEUE_BOT_TOKEN", "CARGO_REGISTRY_TOKEN"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let c = real::planner_command(Path::new("/x/dev"), Path::new("/x/trusted"), "m", "h", &parent);
    assert_eq!(c.get_current_dir(), Some(Path::new("/x/trusted")));
    assert_eq!(
        c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>(),
        ["plan", "m", "h"]
    );
    let envs: BTreeMap<String, Option<String>> = c
        .get_envs()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
        .collect();
    for gone in ["GITEA_TOKEN", "QUEUE_BOT_TOKEN", "CARGO_REGISTRY_TOKEN"] {
        assert_eq!(envs.get(gone), Some(&None), "{gone}");
    }
}

#[test]
fn the_merge_checks_git_children_have_hooks_off_and_no_token() {
    let root = tempfile::tempdir().unwrap();
    let g = crate::git::Git::new(root.path());
    let parent: Vec<String> = ["GITEA_TOKEN", "QUEUE_BOT_TOKEN", "SOME_SECRET"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let c = g.command_for(&["log"], &parent);
    let args: Vec<String> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    assert!(args.iter().any(|a| a == "core.hooksPath=/dev/null"), "{args:?}");
    let envs: BTreeMap<String, Option<String>> = c
        .get_envs()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
        .collect();
    for gone in ["GITEA_TOKEN", "QUEUE_BOT_TOKEN", "SOME_SECRET"] {
        assert_eq!(envs.get(gone), Some(&None), "{gone}");
    }
}

// ---- the planner never runs in the merge clone ------------------------------------------------------------------------------------

static PLANNER_DIRS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// rustup's `cargo` proxy as this test process finds it on its PATH (the machine's): the planner tests need the proxy, because only
/// the proxy honours a `rust-toolchain.toml` that names a toolchain folder. A bare `cargo` starts the cargo that runs the tests,
/// which ignores that file (ADR 0100).
fn rustup_proxy_cargo() -> PathBuf {
    let var = crate::process_env::var;
    let extensions = crate::pathfind::extensions(var("PATHEXT").as_deref());
    crate::pathfind::find_program(&var("PATH").unwrap_or_default(), "cargo", cfg!(windows), &extensions).expect("cargo is on PATH")
}

/// The most dangerous thing a planner can do: `cargo check` (it runs build scripts, wrappers and toolchain files) in the folder
/// it is given. Run in a pull request's tree it would execute the pull request.
fn cargo_planner(trusted: &Path, _main: &str, _head: &str) -> Result<serde_json::Value, String> {
    PLANNER_DIRS.lock().unwrap().push(trusted.to_path_buf());
    let _ = TestCommand::new(rustup_proxy_cargo())
        .args(["check", "--offline", "--quiet"])
        .current_dir(trusted)
        .output();
    Ok(serde_json::json!({"all": false}))
}

#[test]
fn the_planner_runs_cargo_only_in_the_checkout_of_main_never_in_the_merge_clone() {
    let mut w = World::new();
    let sentinel_dir = tempfile::tempdir().unwrap();
    let sentinel = sentinel_dir.path().join("sentinel");
    let head = booby_trapped(&w, "feat/pr1", &sentinel);
    w.gitea.pull(1, "feat/pr1", &head, "open", None, &["state/approved"]);
    w.approve(1, &head);
    // Positive control: cargo check in the pull request's own tree runs its rustc wrapper (and, where nothing pins the toolchain,
    // its toolchain folder). On failure it says what ran and what the child had (ER-27).
    git(&w.repos.author, &["checkout", "--quiet", "feat/pr1"]);
    let proxy = rustup_proxy_cargo();
    let mut control = TestCommand::new(&proxy);
    control.args(["check", "--offline", "--quiet"]).current_dir(&w.repos.author);
    let report = control.path_report();
    let child_env = control.environment();
    let reaches = |name: &str| {
        child_env
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.to_string_lossy().into_owned())
    };
    let ran = match control.output() {
        Ok(o) => format!(
            "exit: {}\nstdout: {}\nstderr: {}",
            o.status,
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
        Err(e) => format!("did not start: {e}"),
    };
    assert!(
        sentinel.try_exists().unwrap(),
        "cargo check in a pull request's tree executes it (the control)\nproxy: {}\nRUSTUP_TOOLCHAIN in the child: {:?}\nRUSTUP_HOME in the \
         child: {:?}\n{ran}\n{report}",
        proxy.display(),
        reaches("RUSTUP_TOOLCHAIN"),
        reaches("RUSTUP_HOME"),
    );
    std::fs::remove_file(&sentinel).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    w.real_train = Some(scratch.path().to_path_buf());
    w.planner = cargo_planner;
    let Tick::Built { head: train, .. } = w.tick() else {
        panic!("built")
    };
    assert!(
        matches!(w.tick(), Tick::Dispatched { .. }),
        "dispatching asks the planner for the workflows"
    );
    w.green("ci.yml", &train, 7100);
    assert!(matches!(w.tick(), Tick::Landed { .. }));
    let ran_in: Vec<PathBuf> = PLANNER_DIRS
        .lock()
        .unwrap()
        .iter()
        .filter(|d| d.starts_with(scratch.path()))
        .cloned()
        .collect();
    assert!(!ran_in.is_empty(), "the planner was asked");
    for d in &ran_in {
        assert_eq!(d, &scratch.path().join("trusted"), "the planner runs in the checkout of main only");
    }
    assert!(!sentinel.try_exists().unwrap(), "cargo never ran a pull request's code");
}

// ---- the run the queue started is held, never searched for (ER-51) ------------------------------------------------------------

#[test]
fn the_queue_records_the_run_it_started_and_follows_that_run_only() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    w.approved(2, "crates/x/b.rs", &["x"]);
    let Tick::Built { head, .. } = w.tick() else { panic!("built") };
    let t = w.tick();
    assert!(matches!(&t, Tick::Dispatched { run: 8001, .. }), "{t:?}");
    assert!(t.text().contains("as run 8001"), "{}", t.text());
    // The handle is written to every pull request of the train, and read back by the next tick.
    let record = super::tick::run_record("ci.yml", &head, Some(8001));
    for n in [1, 2] {
        assert!(w.comments_of(n).contains(&record), "{:?}", w.comments_of(n));
    }
    assert_eq!(
        super::tick::parse_record(&record),
        Some(("ci.yml".to_string(), head.clone(), Some(8001)))
    );
    assert_eq!(w.tick(), Tick::Waiting(8001));
    // Another run on the same head, which the queue did not start, is not followed: no record names it.
    w.ci.runs.insert(9999, ("ci.yml".into(), head.clone(), RunState::Success));
    assert_eq!(w.tick(), Tick::Waiting(8001));
    // A record that names a run of another commit (a forged or stale comment) is refused before anything acts on it.
    w.ci.runs.insert(8001, ("ci.yml".into(), "f".repeat(40), RunState::Success));
    let t = w.tick();
    assert!(matches!(&t, Tick::Stuck { measured: false, why } if why.contains("8001")), "{t:?}");
    // Positive control: without the record the queue holds nothing and starts a run again (the server numbers it 8002).
    w.gitea.comments.clear();
    let n = w.ci.dispatched.len();
    assert!(matches!(w.tick(), Tick::Dispatched { run: 8002, .. }));
    assert_eq!(w.ci.dispatched.len(), n + 1);
}

#[test]
fn a_dispatch_whose_run_is_not_found_is_recorded_and_never_sent_again() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    let Tick::Built { head, .. } = w.tick() else { panic!("built") };
    w.ci.lost = Some("no run showed dispatch id 0123456789abcdef.member within 2m".into());
    let t = w.tick();
    assert!(
        matches!(&t, Tick::Stuck { measured: false, why } if why.contains("not found")),
        "{t:?}"
    );
    assert!(
        w.comments_of(1)
            .iter()
            .any(|c| super::tick::parse_record(c) == Some(("ci.yml".into(), head.clone(), None))),
        "{:?}",
        w.comments_of(1)
    );
    // The next ticks do not dispatch again: a person finds the run and records it.
    w.ci.lost = None;
    for _ in 0..2 {
        assert!(matches!(w.tick(), Tick::Stuck { measured: false, .. }));
    }
    assert_eq!(w.ci.dispatched.len(), 1, "sent once");
    // Positive control: a person records the run (the line the queue would have written); the queue follows it.
    w.gitea.comments.push((1, super::tick::run_record("ci.yml", &head, Some(8123))));
    w.gitea
        .comments
        .retain(|(_, t)| super::tick::parse_record(t).is_none_or(|r| r.2.is_some()));
    assert_eq!(w.tick(), Tick::Waiting(8123));
}

#[test]
fn a_dispatch_a_guard_refuses_records_nothing_and_stops_the_tick() {
    let mut w = World::new();
    w.approved(1, "crates/x/a.rs", &["x"]);
    let Tick::Built { .. } = w.tick() else { panic!("built") };
    w.ci.refused = Some(("dispatch: refused by guard green-main: main is red".into(), true));
    let t = w.tick();
    assert!(
        matches!(&t, Tick::Stuck { measured: true, why } if why.contains("green-main")),
        "{t:?}"
    );
    assert!(w.comments_of(1).iter().all(|c| super::tick::parse_record(c).is_none()));
    // A guard that could not look stops it as not measured.
    w.ci.refused = Some(("not measured".into(), false));
    assert!(matches!(w.tick(), Tick::Stuck { measured: false, .. }));
    // Positive control: once the guard lets it go, the run is started and held.
    w.ci.refused = None;
    assert!(matches!(w.tick(), Tick::Dispatched { run: 8001, .. }));
}

/// The real adapter's dispatch over a scripted server: a run is listed with the dispatch token only after the dispatch was posted.
struct Server {
    posted: Vec<serde_json::Value>,
    /// Whether the server ever lists the run.
    lists_run: bool,
    /// The answer to the dispatch gets lost.
    answer_lost: bool,
}

impl crate::http::Http for Server {
    fn get_json(&mut self, url: &str, _token: &str) -> Result<serde_json::Value, String> {
        if url.contains("/branches/") {
            return Ok(serde_json::json!({"commit": {"id": "a".repeat(40)}}));
        }
        if url.contains("/actions/runs?") {
            let token = self
                .posted
                .last()
                .and_then(|b| b["inputs"]["dispatch_id"].as_str().map(str::to_string));
            let runs: Vec<serde_json::Value> = match token {
                Some(t) if self.lists_run && url.contains("event=workflow_dispatch") && !url.contains("branch=") => vec![
                    serde_json::json!({"id": 9002, "path": "ci.yml@refs/heads/train/queue", "status": "queued", "event": "workflow_dispatch",
                                       "display_title": "chore(train): the newest run, not ours"}),
                    serde_json::json!({"id": 9001, "path": "ci.yml@refs/heads/train/queue", "status": "queued", "event": "workflow_dispatch",
                                       "display_title": format!("ci [dispatch {t}]")}),
                ],
                _ => Vec::new(),
            };
            return Ok(serde_json::json!({"total_count": runs.len(), "workflow_runs": runs}));
        }
        Err(format!("HTTP 404 ({url})"))
    }
    fn send_json(&mut self, method: &str, url: &str, _token: &str, body: Option<&serde_json::Value>) -> Result<serde_json::Value, String> {
        assert!(
            method == "POST" && url.ends_with("/actions/workflows/ci.yml/dispatches"),
            "{method} {url}"
        );
        self.posted.push(body.cloned().unwrap_or_default());
        if self.answer_lost {
            return Err("curl exited with exit status: 52: curl: (52) Empty reply from server".into());
        }
        Ok(serde_json::Value::Null)
    }
}

struct StepClock(std::time::Duration);
impl crate::wait::Clock for StepClock {
    fn elapsed(&self) -> std::time::Duration {
        self.0
    }
    fn sleep(&mut self, d: std::time::Duration) {
        self.0 += d;
    }
}

fn adapter_root() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".gitea/workflows")).unwrap();
    std::fs::create_dir_all(tmp.path().join("apps")).unwrap();
    std::fs::write(
        tmp.path().join(".gitea/workflows/ci.yml"),
        "on:\n  workflow_dispatch:\n    inputs:\n      dispatch_id:\n        default: \"\"\n      since_run:\n        default: \"\"\n      base:\n        default: \"\"\njobs:\n  t:\n    runs-on: ubuntu-latest\n",
    )
    .unwrap();
    tmp
}

fn adapter_dispatch(server: &mut Server, root: &Path, git_ref: &str) -> (Result<Sent, String>, String) {
    let target = crate::ci_runs::dispatch::Target {
        server: "https://gitea.invalid",
        repo: "decryp7/paddock",
        token: "t",
    };
    let d = real::HeldDispatch {
        target,
        root,
        git_ref,
        until: crate::wait::Until::test(std::time::Duration::from_secs(60)),
    };
    let mut log = Vec::new();
    let mut clock = StepClock(std::time::Duration::ZERO);
    let base = vec![("base".to_string(), "b".repeat(40))];
    let r = real::dispatch_held(server, &d, "ci.yml", &base, &mut clock, None, &mut log);
    (r, String::from_utf8(log).unwrap())
}

#[test]
fn the_real_adapter_sends_a_token_runs_the_guards_and_returns_the_run_that_carries_it() {
    let root = adapter_root();
    let mut server = Server {
        posted: Vec::new(),
        lists_run: true,
        answer_lost: false,
    };
    let (r, log) = adapter_dispatch(&mut server, root.path(), "feat/f");
    assert_eq!(
        r.unwrap(),
        Sent::Yes { run: 9001 },
        "the run with the token, not the newest (9002): {log}"
    );
    let token = server.posted[0]["inputs"]["dispatch_id"].as_str().unwrap().to_string();
    assert!(token.ends_with(".member"), "{token}");
    assert_eq!(server.posted[0]["ref"], "feat/f");
    // A branch that is not a train has no guard (the guards are the train's: the next test).
    assert!(!log.contains("guard"), "{log}");
    // A server that never lists the run: the dispatch was sent once and is lost, never "the newest run".
    let mut silent = Server {
        posted: Vec::new(),
        lists_run: false,
        answer_lost: false,
    };
    let (r, _) = adapter_dispatch(&mut silent, root.path(), "feat/f");
    assert!(
        matches!(r.unwrap(), Sent::Lost(why) if why.contains(&silent.posted[0]["inputs"]["dispatch_id"].as_str().unwrap().to_string()))
    );
    assert_eq!(silent.posted.len(), 1);
    // The answer to the dispatch got lost: the run is found by its token all the same, or it is not known, and nothing is sent again.
    for lists_run in [true, false] {
        let mut lost = Server {
            posted: Vec::new(),
            lists_run,
            answer_lost: true,
        };
        let sent = adapter_dispatch(&mut lost, root.path(), "feat/f").0.unwrap();
        match sent {
            Sent::Yes { run: 9001 } => assert!(lists_run),
            Sent::Lost(why) => assert!(!lists_run && why.contains("whether it was sent is not known"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(lost.posted.len(), 1);
    }
}

/// A stress run (`./dev ci run-test`) is sent through `dispatch_held`; it once built its request with no look at the landing lock
/// (the reviewer measured one POST with the lock held). With a landing holding the lock in the checkout, a Windows workflow on
/// `run-test/x` waits and sends nothing; the control, with no landing, sends.
#[test]
fn the_real_adapter_waits_for_a_landing_that_holds_the_lock_before_it_sends_a_stress_run() {
    let root = adapter_root();
    std::fs::write(
        root.path().join(".gitea/workflows/ci.yml"),
        "on:\n  workflow_dispatch:\n    inputs:\n      dispatch_id:\n        default: \"\"\n      since_run:\n        default: \"\"\n      base:\n        default: \"\"\njobs:\n  t:\n    runs-on: windows-latest\n",
    )
    .unwrap();
    let dispatch = |server: &mut Server| {
        let d = real::HeldDispatch {
            target: crate::ci_runs::dispatch::Target {
                server: "https://gitea.invalid",
                repo: "decryp7/paddock",
                token: "t",
            },
            root: root.path(),
            git_ref: "run-test/x",
            until: crate::wait::Until::test(std::time::Duration::from_secs(60)),
        };
        let mut log = Vec::new();
        let mut clock = StepClock(std::time::Duration::ZERO);
        let r = real::dispatch_held(server, &d, "ci.yml", &[], &mut clock, None, &mut log);
        (r, String::from_utf8(log).unwrap())
    };
    let landing = crate::land_hold::take(root.path(), &["fix/a".to_string()], false);
    assert!(matches!(landing, crate::land_hold::Taken::Held(_)));
    let mut server = Server {
        posted: Vec::new(),
        lists_run: false,
        answer_lost: false,
    };
    let (r, log) = dispatch(&mut server);
    assert!(matches!(r, Ok(Sent::Busy(why)) if why.contains("landing fix/a (local)")), "{log}");
    assert!(server.posted.is_empty(), "nothing is sent while a landing holds the lock: {log}");
    // Control: the landing ended, so the same dispatch is sent.
    drop(landing);
    paddock_testkit::lock::await_free("the landing lock", || {
        crate::land_hold::probe(root.path()) != crate::land_hold::Landing::None
    });
    let (r, log) = dispatch(&mut server);
    assert!(!matches!(r, Ok(Sent::Busy(_))), "{log}");
    assert_eq!(server.posted.len(), 1, "{log}");
}

#[test]
fn the_queues_merge_message_names_its_member_in_trailers_the_one_reader_reads() {
    let head = "a".repeat(40);
    let m = real::merge_message("feat/pr1", &head);
    assert_eq!(
        m.lines().next(),
        Some(format!("Merge feat/pr1 ({}) into train", "a".repeat(9)).as_str())
    );
    let block = m.split_once("\n\n").unwrap().1;
    let read = crate::trailers::merge_member("x", block);
    assert_eq!((read.branch.as_str(), read.sync_sha.as_deref()), ("feat/pr1", Some(head.as_str())));
}
