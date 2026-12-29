// ci-runs-reader: the queue lists the runs of its train head (running, finished, failed) to take its next step; the landing verdict is ./dev ci verdict (ci_runs::verdict)
//! The real adapters of the queue's ports: Gitea through [`crate::pr::gitea::Api`], git in the queue's own clone, and CI through
//! `ci dispatch`, `ci verdict` and `ci triage`. No logic of the queue lives here; the decisions are in [`super::tick`].
//!
//! **No code of a pull request runs in this process or in any child of it.** git runs with hooks off (`core.hooksPath=/dev/null`),
//! no file transport (`protocol.file.allow=never`), no global or system configuration and no filter driver (a fresh clone has
//! none, and the repository cannot define one); the merges are made in the queue's own clone of an explicit URL, never in the job's
//! checkout; no cargo, node or npm runs from the merged tree (the planner runs in a checkout of `main`); and the token reaches
//! exactly one child, the push, through a `GIT_ASKPASS` program scoped to that command. The local gates (conformance, gate
//! register, commit lint, workspace hack, publish dry run, cargo metadata) are jobs of the dispatched workflow, which runs
//! without the queue's token.

use super::ports::{Blame, Built, Ci, CiRun, Failure, Ledger, Marker, RunState, TRAIN_BRANCH, Train, TrainMember};
use crate::ci_runs::client::Client;
use crate::ci_runs::held_dispatch::{HeldDispatch, Sent, dispatch_held};
use crate::ci_runs::tool_clone::{Child, ToolClone};
use crate::ci_runs::triage::{self, Status, Test};
use crate::ci_runs::verdict::{self, Verdict};
use crate::ci_runs::{dispatch, time};
use crate::git_ask;
use crate::http::Http;
use crate::merge_check::tool_merge::{self, MergeMaker, Merged, MessageArg, Ran, TreeMaker};
use crate::pr::gitea::{Api, Pull, approved_at};
use crate::pr::labels::{self, LabelSpec};
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

/// Lower case, letters and digits only, no plural `s`: `paddock-tools` and `PaddockTool` are one project.
pub fn norm(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    s.strip_suffix('s').map(str::to_string).unwrap_or(s)
}

/// The projects the planner's answer (`dev plan <base> <head>`) reaches, normalised: its true flags (`crates`, `ui`,
/// `paddockDev`), its `apps`, its package names, and `*` when it runs everything.
pub fn projects_of_plan(plan: &serde_json::Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (k, v) in plan.as_object().into_iter().flatten() {
        match (k.as_str(), v) {
            ("all", serde_json::Value::Bool(true)) => {
                out.insert("*".to_string());
            }
            ("apps", serde_json::Value::Array(a)) => out.extend(a.iter().filter_map(|x| x.as_str()).map(norm)),
            ("packages", serde_json::Value::Object(m)) => {
                for names in m.values().filter_map(|v| v.as_array()) {
                    out.extend(names.iter().filter_map(|x| x.as_str()).map(norm));
                }
            }
            (_, serde_json::Value::Bool(true)) => {
                out.insert(norm(k));
            }
            _ => {}
        }
    }
    out
}

/// The projects a failed row belongs to: the crate of a nextest test (`paddock-service per_machine::x`), the app of the job's `app` leg in
/// the run's scope line (`expected`), else the job's id from the line (`ui`, `conformance`); a job the line does not hold falls back to
/// the first word of its name.
pub fn projects_of_row(expected: &crate::run_scope::ExpectedMap, job: &str, test: &Test) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let entry = crate::run_scope::lookup_entry(expected, job);
    let app = entry.and_then(|e| e.leg.get("app")).filter(|a| !a.is_empty());
    if let Some(app) = app {
        out.insert(norm(app));
    }
    match test {
        Test::Named(n) => {
            if let Some(binary) = n.split_whitespace().next() {
                out.insert(norm(binary.split("::").next().unwrap_or(binary)));
            }
        }
        _ if app.is_none() => {
            let own = entry.map_or_else(|| job.split(" (").next().unwrap_or(job), |e| e.job.as_str());
            out.insert(norm(own));
        }
        _ => {}
    }
    out
}

/// Gitea as the queue's ledger.
pub struct GiteaLedger<'a> {
    /// The Gitea API.
    pub api: Api<'a>,
    /// `.gitea/labels.toml`.
    pub known: Vec<LabelSpec>,
}

impl Ledger for GiteaLedger<'_> {
    fn open_pulls(&mut self) -> Result<Vec<Pull>, String> {
        self.api.pulls("open")
    }

    fn relabel(&mut self, number: u64, changes: &[&str]) -> Result<(), String> {
        let words: Vec<String> = changes.iter().map(|s| s.to_string()).collect();
        let changes = labels::parse_changes(&words)?;
        // Read through the issue, so a closed pull request works too, and just before the write: the change merges into what the
        // labels are now, never replaces them (a `queue/hold` set in between survives).
        let now = self.api.issue_labels(number)?;
        let after = labels::apply(&now, &changes, &self.known)?;
        let server = self.api.labels()?;
        let ids = after
            .iter()
            .map(|n| {
                server
                    .iter()
                    .find(|l| &l.name == n)
                    .map(|l| l.id)
                    .ok_or_else(|| format!("the server has no label `{n}`; run `./dev pr sync`"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.api.set_labels(number, &ids).map(|_| ())
    }

    fn closed_held(&mut self) -> Result<Vec<u64>, String> {
        self.api.closed_with_label("queue/hold")
    }

    fn comment(&mut self, number: u64, text: &str) -> Result<(), String> {
        self.api.comment(number, text)
    }

    fn comments(&mut self, number: u64) -> Result<Vec<String>, String> {
        self.api.comments(number)
    }

    fn approved_head(&mut self, pr: &Pull) -> Result<bool, String> {
        // Never the pull request's own author, even if review-bot opened it.
        let allowed: Vec<&str> = APPROVERS.iter().copied().filter(|a| *a != pr.author).collect();
        Ok(approved_at(&self.api.reviews(pr.number)?, &pr.head, &allowed))
    }
}

/// The accounts whose approvals count: review-bot alone (its approvals are the official ones, main's approvals whitelist). Reviewer
/// agents post an approval through it after a passing review round; the queue's and the release bots never approve.
pub const APPROVERS: &[&str] = &["review-bot"];

/// How triage's answer for a failed test counts for blame: flaky is still red (ER-12), so it is blamed, unless the same test also
/// failed on the baseline run (then it is main's).
pub fn blame_of(status: &Status) -> Blame {
    match status {
        Status::New => Blame::New,
        // conformance: dropped-error — one whose baseline is not known is not taken for main's; the triage says why
        Status::Flaky {
            also_on_baseline: Ok(true),
            ..
        }
        | Status::FlakyThisRun {
            also_on_baseline: Ok(true),
        }
        | Status::Failed {
            also_on_baseline: Ok(true),
            ..
        }
        | Status::OnBaseline => Blame::OnMain,
        // Failed on every attempt: the flake history beside it does not make it anyone else's.
        Status::Failed { .. } => Blame::New,
        Status::Flaky { .. } | Status::FlakyThisRun { .. } => Blame::Flaky,
        Status::Unknown(_) => Blame::Unknown,
        // The infrastructure, not a member (user decision 289): nobody is blamed until the rerun decides.
        Status::Infra(_) => Blame::Unknown,
    }
}

/// What the queue's merge of a pull request says before it is read: the subject it always had, then the trailers every tool-made train
/// merge carries ([`crate::trailers`]). The one entry ([`crate::merge_check::tool_merge::merge`]) adds the branch's own answers.
fn merge_spec<'a>(branch: &'a str, head: &'a str) -> crate::merge_check::tool_merge::Spec<'a> {
    crate::merge_check::tool_merge::Spec {
        what: "queue",
        subject: format!("Merge {branch} ({}) into train", head.get(..9).unwrap_or(head)),
        member: branch,
        member_sha: head,
        relands: &[],
        known: Vec::new(),
        extra: Vec::new(),
    }
}

/// The message of the queue's merge of a pull request with no answers to add: [`merge_spec`]'s.
pub fn merge_message(branch: &str, head: &str) -> String {
    let spec = merge_spec(branch, head);
    spec.message(&spec.lines()).trim_end().to_string()
}

fn short_id(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

/// The repository files a gate's log names (`crates/x/src/lib.rs:12`, `ui/a.ts`), in order of first mention, at most 50.
pub fn files_named(text: &str) -> Vec<String> {
    static PATH: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        #[allow(clippy::expect_used)]
        regex::Regex::new(r"(?:^|[\s'\x22`(\[=:])((?:[A-Za-z0-9_.@-]+/)+[A-Za-z0-9_.@-]+\.[A-Za-z0-9]{1,6})").expect("a valid pattern")
    });
    let mut out: Vec<String> = Vec::new();
    for m in PATH.captures_iter(text) {
        let f = m[1].trim_start_matches("./").to_string();
        if !out.contains(&f) {
            out.push(f);
        }
        if out.len() == 50 {
            break;
        }
    }
    out
}

/// `(app, workflow)` of every app whose `paddock.ci.json` names its own workflow, as `main` has it.
pub fn app_workflows(ls_tree: &str, show: &mut dyn FnMut(&str) -> Option<String>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in ls_tree.lines() {
        let Some(app) = line.strip_prefix("apps/") else { continue };
        let wf = show(&format!("apps/{app}/paddock.ci.json"))
            .and_then(|t| {
                let not_known = format!("whether {app} has a workflow of its own is not known");
                crate::log_text::or_warn(serde_json::from_str::<serde_json::Value>(&t), &not_known)
            })
            .and_then(|v| v["workflow"].as_str().map(str::to_string));
        if let Some(wf) = wf.filter(|w| !w.is_empty() && w.ends_with(".yml") && !w.contains('/')) {
            out.insert(app.to_string(), wf);
        }
    }
    out
}

/// `ci.yml`, then each app workflow whose app the plan reaches (all of them when the plan runs everything).
pub fn select_workflows(apps: &BTreeMap<String, String>, reached: &BTreeSet<String>) -> Vec<String> {
    let mut out = vec!["ci.yml".to_string()];
    for (app, wf) in apps {
        if (reached.contains("*") || reached.contains(&norm(app))) && !out.contains(wf) {
            out.push(wf.clone());
        }
    }
    out
}

fn marker_text(m: &Marker) -> String {
    let prs = m.prs.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    let mut s = format!("Queue-Prs: {prs}\nQueue-Round: {}\n", m.round);
    if let (Some(r), Some(w)) = (m.since_run, &m.since_workflow) {
        s.push_str(&format!("Queue-Since-Run: {r}\nQueue-Since-Workflow: {w}\n"));
    }
    s
}

/// A commit as its raw object says: its tree, its parents in order and its message byte for byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawCommit {
    /// The `tree` header.
    pub tree: String,
    /// The `parent` headers, in order.
    pub parents: Vec<String>,
    /// What follows the headers' blank line.
    pub message: String,
}

/// Parses `git cat-file commit` output as git writes it, and fails closed on anything else: the first header is `tree`, the
/// `parent` headers follow it, ids are lowercase hex of 40 (SHA-1) or 64 (SHA-256) characters, and the headers hold no carriage
/// return (lines end at `\n` only). A continuation line of a multi-line header (a signature, an embedded tag) starts with a
/// space and is never read as a `tree` or `parent` header. The message is kept byte for byte.
pub fn parse_raw_commit(raw: &str) -> Option<RawCommit> {
    fn id(v: &str) -> Option<String> {
        (matches!(v.len(), 40 | 64) && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then(|| v.to_string())
    }
    let (headers, message) = raw.split_once("\n\n").unwrap_or((raw, ""));
    if headers.contains('\r') {
        return None;
    }
    let mut lines = headers.split('\n').peekable();
    let tree = id(lines.next()?.strip_prefix("tree ")?)?;
    let mut parents = Vec::new();
    while let Some(p) = lines.peek().and_then(|l| l.strip_prefix("parent ")) {
        parents.push(id(p)?);
        lines.next();
    }
    Some(RawCommit {
        tree,
        parents,
        message: message.to_string(),
    })
}

/// Reads the trailers of a marker commit message.
pub fn parse_marker(message: &str) -> Option<Marker> {
    let field = |k: &str| message.lines().find_map(|l| l.strip_prefix(k)).map(|v| v.trim().to_string());
    let prs = field("Queue-Prs:")?;
    let mut nums: Vec<u64> = prs
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| s.trim().parse().ok())
        .collect::<Option<_>>()?;
    nums.sort_unstable();
    Some(Marker {
        prs: nums,
        round: field("Queue-Round:")?.parse().ok()?,
        since_run: field("Queue-Since-Run:").and_then(|v| v.parse().ok()),
        since_workflow: field("Queue-Since-Workflow:"),
    })
}

impl ToolClone {
    /// The message the queue writes for its merge of `branch` at `head` onto `first` with the tree `tree`: the one entry's, with the
    /// answers read from that merge written again by `commit-tree` (an object only; no ref moves). How a train it reads is told from one
    /// someone else wrote.
    fn expected_message(&self, branch: &str, head: &str, tree: &str, first: &str) -> Result<String, String> {
        let mut maker = TreeMaker {
            git: |args: &[&str]| {
                self.git(args).map(|(ok, out)| Ran {
                    ok,
                    out: Ok(out),
                    err: String::new(),
                })
            },
            tree: tree.to_string(),
            first: first.to_string(),
            second: head.to_string(),
        };
        match tool_merge::merge(&mut maker, &self.root, &merge_spec(branch, head), &self.answers, &mut |_, _| ())? {
            Merged::Made { message, .. } => Ok(message),
            Merged::Refused(ran) => Err(format!("git commit-tree failed: {}", ran.shown().trim())),
            Merged::Unchanged(c) => Err(format!("git commit-tree made no new commit ({c})")),
        }
    }

    /// A checkout of `main` for the planner: the worktree beside the clone, moved to `main`. The planner reads the pull request's
    /// changes through git; it never runs from the pull request's tree.
    fn trusted_main(&self, main: &str) -> Result<PathBuf, String> {
        let dir = self
            .trusted
            .clone()
            .ok_or_else(|| "this train has no checkout of main for the planner".to_string())?;
        let there = dir.join(".git").try_exists();
        if !there.map_err(|e| format!("whether {} is a checkout is not known: {e}", dir.display()))? {
            self.ok(&["worktree", "add", "--force", "--detach", &dir.display().to_string(), main])?;
        } else {
            let (ok, out) = self.run_in(Some(&dir), Child::Local, &["checkout", "--quiet", "--force", "--detach", main])?;
            if !ok {
                return Err(format!("cannot move the planner's checkout to {main}: {}", out.trim()));
            }
        }
        Ok(dir)
    }
}

impl Train for ToolClone {
    fn fetch(&mut self, branches: &[String]) -> Result<(), String> {
        // One fetch for every branch that must exist (one connection, one git child: a tick fetches on every call), then the train
        // branch on its own, since it may be absent. A missing branch still fails the whole fetch, as one fetch per branch did.
        let specs: Vec<String> = branches
            .iter()
            .filter(|b| b.as_str() != TRAIN_BRANCH)
            .map(|b| format!("+refs/heads/{b}:refs/remotes/origin/{b}"))
            .collect();
        if !specs.is_empty() {
            let mut args = vec!["fetch", "--quiet", "--no-tags", "origin"];
            args.extend(specs.iter().map(String::as_str));
            self.ok_kind(self.fetch_kind(), &args)?;
        }
        let spec = format!("+refs/heads/{TRAIN_BRANCH}:refs/remotes/origin/{TRAIN_BRANCH}");
        if !self
            .run_in(None, self.fetch_kind(), &["fetch", "--quiet", "--no-tags", "origin", &spec])?
            .0
        {
            // No train branch on the server (or it was deleted): forget our copy.
            let _ = self.git(&["update-ref", "-d", &format!("refs/remotes/origin/{TRAIN_BRANCH}")])?;
        }
        Ok(())
    }

    fn main_head(&mut self) -> Result<String, String> {
        self.asked(Child::Local, |run| git_ask::known_commit(run, "refs/remotes/origin/main"))
    }

    fn train_head(&mut self) -> Result<Option<String>, String> {
        self.asked(Child::Local, |run| {
            git_ask::commit(run, &format!("refs/remotes/origin/{TRAIN_BRANCH}"))
        })
    }

    fn marker(&mut self, head: &str) -> Result<Option<Marker>, String> {
        Ok(parse_marker(&self.ok(&["show", "-s", "--format=%B", head])?))
    }

    fn contains(&mut self, ancestor: &str, descendant: &str) -> Result<bool, String> {
        // A commit that is not here is not contained either.
        Ok(self.asked(Child::Local, |run| git_ask::ancestry(run, ancestor, descendant))? == git_ask::Ancestry::Yes)
    }

    fn build(&mut self, main: &str, prs: &[Pull], marker: &Marker) -> Result<Built, String> {
        self.ok(&["checkout", "--quiet", "--force", "--detach", main])?;
        let (mut merged, mut dropped) = (Vec::new(), Vec::new());
        for pr in prs {
            let before = self.ok(&["rev-parse", "HEAD"])?.trim().to_string();
            // The message, the branch's own answers and the check are the one entry's (decision 337).
            let merge_check = self.merge_check;
            let root = self.root.clone();
            let drivers = crate::merge_drivers::merge_prefix(&root, crate::git::driver_exe().as_deref())?;
            let merged_now = {
                let mut maker = MergeMaker {
                    drivers,
                    git: |args: &[&str]| {
                        self.git(args).map(|(ok, out)| Ran {
                            ok,
                            out: Ok(out),
                            err: String::new(),
                        })
                    },
                    member_sha: pr.head.clone(),
                    how: MessageArg::Inline,
                    quiet: true,
                };
                tool_merge::merge(
                    &mut maker,
                    &root,
                    &merge_spec(&pr.branch, &pr.head),
                    &self.answers,
                    &mut |root, _| {
                        // ADR 0089: a merge that dropped a side's hunks or tests; a check that could not look stops the queue.
                        merge_check(&crate::merge_check::Request::of_commit(root, "HEAD"))
                    },
                )?
            };
            match merged_now {
                Merged::Refused(ran) => {
                    let files = self.git(&["diff", "--name-only", "--diff-filter=U"])?.1;
                    let _ = self.git(&["merge", "--abort"])?;
                    let files: Vec<&str> = files.lines().take(20).collect();
                    let why = if files.is_empty() {
                        ran.shown().trim().to_string()
                    } else {
                        format!("conflicts with the train or main in: {}", files.join(", "))
                    };
                    dropped.push((pr.number, why));
                }
                Merged::Unchanged(_) => dropped.push((
                    pr.number,
                    "its head is already contained in main or an earlier pull request of the train; there is nothing to merge".into(),
                )),
                Merged::Made { checked: Ok(_), .. } => merged.push(pr.number),
                Merged::Made { checked: Err(e), .. } if e.exit == paddock_cli::Exit::Findings => {
                    self.ok(&["reset", "--quiet", "--hard", &before])?;
                    dropped.push((pr.number, format!("the merge check found what the merge dropped:\n{}", e.message)));
                }
                Merged::Made { checked: Err(e), .. } => return Err(format!("merge check of #{} did not look: {}", pr.number, e.message)),
            }
        }
        let m = Marker {
            prs: merged.clone(),
            ..marker.clone()
        };
        let subject = format!("chore(queue): train round {}", m.round);
        self.ok(&["commit", "--quiet", "--allow-empty", "-m", &subject, "-m", &marker_text(&m)])?;
        let head = self.ok(&["rev-parse", "HEAD"])?.trim().to_string();
        Ok(Built { head, merged, dropped })
    }

    fn pr_files(&mut self, main: &str, head: &str) -> Result<Vec<String>, String> {
        Ok(self
            .ok(&["diff", "--name-only", &format!("{main}...{head}")])?
            .lines()
            .map(str::to_string)
            .collect())
    }

    fn verify_train(&mut self, base: Option<&str>, head: &str, members: &[TrainMember], marker: &Marker) -> Result<Option<String>, String> {
        if members.is_empty() {
            return Ok(Some("it merges no pull request".into()));
        }
        let numbers: Vec<u64> = members.iter().map(|m| m.number).collect();
        if marker.prs != numbers {
            return Ok(Some("its marker lists other pull requests than the train's".into()));
        }
        if marker.round == 0 || (marker.round == 1 && (marker.since_run.is_some() || marker.since_workflow.is_some())) {
            return Ok(Some("its marker has a since-run on round 1, or round 0".into()));
        }
        // Each commit is read once, as its raw object: its tree, its parents and its message byte for byte (one git child per
        // commit instead of three; a tick verifies the train once or twice).
        let mut seen: BTreeMap<String, RawCommit> = BTreeMap::new();
        // `None`: an object git would not write as a commit, which refuses the train (fails closed).
        let mut read = |g: &ToolClone, c: &str| -> Result<Option<RawCommit>, String> {
            if let Some(r) = seen.get(c) {
                return Ok(Some(r.clone()));
            }
            let Some(r) = parse_raw_commit(&g.ok(&["cat-file", "commit", c])?) else {
                return Ok(None);
            };
            seen.insert(c.to_string(), r.clone());
            Ok(Some(r))
        };
        let unreadable = |c: &str| Some(format!("commit {} is not a commit object as git writes it", short_id(c)));
        // The marker commit.
        let mut cur = head.to_string();
        let expected = format!("chore(queue): train round {}\n\n{}", marker.round, marker_text(marker));
        let Some(top) = read(self, &cur)? else {
            return Ok(unreadable(&cur));
        };
        if top.message != expected {
            return Ok(Some(format!(
                "the marker commit {} has a message the queue did not write",
                short_id(&cur)
            )));
        }
        if top.parents.len() != 1 {
            return Ok(Some(format!(
                "the marker commit {} does not have exactly one parent and its parent's tree",
                short_id(&cur)
            )));
        }
        let Some(parent) = read(self, &top.parents[0])? else {
            return Ok(unreadable(&top.parents[0]));
        };
        if top.tree != parent.tree {
            return Ok(Some(format!(
                "the marker commit {} does not have exactly one parent and its parent's tree",
                short_id(&cur)
            )));
        }
        cur = top.parents[0].clone();
        // The merges, last first: every first-parent commit down to the base is one of them.
        for m in members.iter().rev() {
            let Some(c) = read(self, &cur)? else {
                return Ok(unreadable(&cur));
            };
            let ps = &c.parents;
            if ps.len() != 2 || ps[1] != m.head {
                return Ok(Some(format!(
                    "commit {} is not a --no-ff merge of #{}'s approved head {}",
                    short_id(&cur),
                    m.number,
                    short_id(&m.head)
                )));
            }
            let want = self.expected_message(&m.branch, &m.head, &c.tree, &ps[0])?;
            if c.message != want {
                return Ok(Some(format!(
                    "the merge {} of #{} has a message the queue did not write",
                    short_id(&cur),
                    m.number
                )));
            }
            let (ok, out) = self.git(&["merge-tree", "--write-tree", "--no-messages", &ps[0], &ps[1]])?;
            if !ok || out.lines().next().map(str::trim) != Some(c.tree.as_str()) {
                return Ok(Some(format!(
                    "the tree of the merge of #{} ({}) is not what merging its parents gives",
                    m.number,
                    short_id(&cur)
                )));
            }
            cur = ps[0].clone();
        }
        if let Some(b) = base
            && cur != b
        {
            return Ok(Some(format!("it does not start at {} but at {}", short_id(b), short_id(&cur))));
        }
        Ok(None)
    }

    fn affected(&mut self, main: &str, head: &str) -> Result<BTreeSet<String>, String> {
        let trusted = self.trusted_main(main)?;
        Ok(projects_of_plan(&(self.planner)(&trusted, main, head)?))
    }

    fn reached_workflows(&mut self, main: &str, head: &str) -> Result<Vec<String>, String> {
        let reached = self.affected(main, head)?;
        // The apps and their workflows are read from main: a pull request cannot take its own app out of the gates.
        let ls = self.ok(&["ls-tree", "--name-only", main, "apps/"])?;
        let apps = app_workflows(&ls, &mut |path| {
            let shown = self.git(&["show", &format!("{main}:{path}")]);
            let (ok, text) = crate::log_text::or_warn(shown, &format!("what {path} says on main is not known"))?;
            ok.then_some(text)
        });
        Ok(select_workflows(&apps, &reached))
    }

    fn push_train(&mut self, head: &str, old: Option<&str>) -> Result<(), String> {
        let lease = format!("--force-with-lease=refs/heads/{TRAIN_BRANCH}:{}", old.unwrap_or(""));
        self.ok_kind(
            Child::Authed,
            &["push", "--quiet", &lease, "origin", &format!("{head}:refs/heads/{TRAIN_BRANCH}")],
        )
        .map(|_| ())
    }

    fn land(&mut self, head: &str) -> Result<(), String> {
        // A plain push: the server refuses anything that is not a fast-forward.
        self.ok_kind(Child::Authed, &["push", "--quiet", "origin", &format!("{head}:refs/heads/main")])?;
        self.ok_kind(
            self.fetch_kind(),
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "origin",
                "+refs/heads/main:refs/remotes/origin/main",
            ],
        )?;
        let now = self.main_head()?;
        if now == head {
            Ok(())
        } else {
            Err(format!("after the push origin/main is {now}, not the train head {head}"))
        }
    }
}

/// CI through the tool's own readers.
pub struct GiteaCi<'a> {
    /// Gitea.
    pub server: String,
    /// `decryp7/paddock`.
    pub repo: String,
    /// The token.
    pub token: String,
    /// The checkout (workflow files for the runner classes).
    pub root: PathBuf,
    /// How long a dispatch waits for a busy runner.
    pub max_wait: Duration,
    /// The reader; real or a test's.
    pub http: &'a mut dyn Http,
}

impl Ci for GiteaCi<'_> {
    fn run(&mut self, workflow: &str, head: &str, id: u64) -> Result<CiRun, String> {
        let mut c = Client::new(self.http, &self.server, &self.repo, &self.token);
        let r = c.run(id)?.ok_or_else(|| format!("the server has no run {id}"))?;
        // The identity read from the record is verified before it is acted on (rule 53): its workflow and commit.
        if r.workflow() != workflow || r.head_sha != head {
            return Err(format!(
                "run {id} is {} on {}, not {workflow} on {head}",
                r.workflow(),
                if r.head_sha.is_empty() { "an unknown commit" } else { &r.head_sha }
            ));
        }
        Ok(CiRun {
            id: r.id,
            state: if !r.finished() {
                RunState::Running
            } else if r.conclusion == "success" || r.status == "success" {
                RunState::Success
            } else {
                RunState::Failed(if r.conclusion.is_empty() {
                    r.status.clone()
                } else {
                    r.conclusion.clone()
                })
            },
        })
    }

    fn verdict(&mut self, workflow: &str, head: &str) -> Verdict {
        let mut c = Client::new(self.http, &self.server, &self.repo, &self.token);
        // The queue's own checkout: its register and its first-parent history, not the folder the tool was started in. A landing
        // accepts a run that ran exactly its own diff's narrowed selection (review round 2 P1-A); a base and a tag never do.
        verdict::verdict_landing_at(&mut c, workflow, head, &self.root)
    }

    fn dispatch(&mut self, workflow: &str, inputs: &[(String, String)]) -> Result<Sent, String> {
        let mut begun = crate::wait::begin(self.max_wait);
        let d = HeldDispatch {
            target: dispatch::Target {
                server: &self.server,
                repo: &self.repo,
                token: &self.token,
            },
            root: &self.root,
            git_ref: TRAIN_BRANCH,
            until: begun.until,
        };
        let mut reach = crate::health::CurlReach;
        let mut health = crate::health::Health::new(crate::health::real_services(&self.server, "dispatch", false), &mut reach);
        dispatch_held(
            self.http,
            &d,
            workflow,
            inputs,
            &mut begun.clock,
            Some(&mut health),
            &mut std::io::stderr(),
        )
    }

    fn failures(&mut self, run: u64) -> Result<Vec<Failure>, String> {
        let report = {
            let mut c = Client::new(self.http, &self.server, &self.repo, &self.token);
            let req = triage::Request {
                run,
                against: None,
                app: None,
                days: 14,
                history: true,
                repo: self.repo.clone(),
                now_secs: time::now_secs(),
            };
            triage::collect(&mut c, &req, &mut |l| crate::log_text::eline(l))?
        };
        Ok(failures_of(&report, run, self.http, &self.server, &self.repo, &self.token))
    }
}

/// The failures of a triaged run as the queue blames them: the projects each row belongs to and, for a
/// gate job (train gates, commit messages), the files its log names.
pub fn failures_of(report: &triage::Report, run: u64, http: &mut dyn Http, server: &str, repo: &str, token: &str) -> Vec<Failure> {
    // The gate jobs (train gates, commit messages) fail on files: read their logs for the paths.
    let is_gate = |job: &str| job.starts_with("train gates") || job.starts_with("commit messages");
    let mut files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // The run's plan job log holds its scope line (the display names of its jobs with their app and projects), read once per run.
    let mut runs = crate::plan_since::GiteaRuns::new(http, server, repo, token.to_string());
    let not_known = format!("which files and projects the failures of run {run} name is not known whole");
    let jobs = crate::log_text::or_warn(crate::ci_runs::client::rerun_jobs(&mut runs, run), &not_known).unwrap_or_default();
    let expected = jobs
        .iter()
        .find(|j| crate::plan_since::is_plan_name(&j.name))
        .and_then(|j| crate::log_text::or_warn(runs.log(j.id), &not_known))
        .and_then(|log| crate::run_scope::read(&log))
        .and_then(|scope| crate::log_text::or_warn(scope, &not_known))
        .map(|d| d.expected)
        .unwrap_or_default();
    if report.rows.iter().any(|r| is_gate(&r.job)) {
        for r in report.rows.iter().filter(|r| is_gate(&r.job)) {
            if let Some(j) = jobs.iter().find(|j| j.name == r.job)
                && let Some(log) = crate::log_text::or_warn(runs.log(j.id), &not_known)
            {
                files.insert(
                    r.job.clone(),
                    files_named(&log.lines().map(crate::log_text::plain).collect::<Vec<_>>().join("\n")),
                );
            }
        }
    }
    report
        .rows
        .iter()
        .map(|r| Failure {
            what: format!(
                "{}: {}",
                r.job,
                match &r.test {
                    Test::Named(n) => n.clone(),
                    Test::WholeJob => "the job failed outside any test".into(),
                    Test::Unread(w) => format!("failing tests not readable ({w})"),
                }
            ),
            projects: projects_of_row(&expected, &r.job, &r.test),
            files: files.get(&r.job).cloned().unwrap_or_default(),
            blame: blame_of(&r.status),
        })
        .collect()
}
