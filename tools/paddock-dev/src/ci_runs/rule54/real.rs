// ci-runs-reader: the real adapters of ./dev ci rule54: it waits for and reads the runs it dispatched on its throwaway ref (the verdict of a landing is ./dev ci verdict)
//! The real world of `ci rule54`: the throwaway ref made and pushed in the tool's own clone, and the Gitea Actions API behind
//! [`super::Ports`]. No decision lives here; they are in the parent module.

use super::{Ports, Register, Row, Rule54Args, Target, Waited, execute, exit_of, read_run};
use crate::active_apps::{ActiveApps, FILE as ACTIVE_FILE};
use crate::ci_runs::client::Client;
use crate::ci_runs::dispatch;
use crate::ci_runs::held_dispatch::{HeldDispatch, Posted, post_held};
use crate::ci_runs::tool_clone::{Child, ToolClone};
use crate::http::Http;
use crate::wait::{Clock, CurlHttp, Outcome, Poll, Probe, Until, wait_for};
use paddock_cli::{CliError, Exit, Report};
use serde_json::json;
use std::path::Path;
use std::time::Duration;

/// How often a run is looked at while it runs.
const INTERVAL: Duration = Duration::from_secs(30);

/// Which apps are active in a tree that we make for a run.
#[derive(Clone, Copy, Debug)]
pub enum Switch<'a> {
    /// These and no other: a throwaway of rule 54 builds the installers of its apps alone.
    Only(&'a [String]),
    /// These beside the ones that are active already: a trial tests no less than its branch's own run.
    Also(&'a [String]),
}

/// The text of `docs/ci-active-apps.toml` with the apps of `switch` active, everything else as `original` has it. Written whole from the parsed
/// fields (JSON strings are valid TOML basic strings) and read back through the one accessor before it is used (ER-42, ER-33).
pub fn active_text(original: &str, switch: Switch<'_>) -> Result<String, String> {
    let set = ActiveApps::parse(original)?;
    let apps: Vec<String> = match switch {
        Switch::Only(apps) => apps.to_vec(),
        Switch::Also(apps) => set
            .active
            .iter()
            .cloned()
            .chain(apps.iter().filter(|a| !set.active.contains(*a)).cloned())
            .collect(),
    };
    let list = |names: &[String]| format!("[{}]", names.iter().map(|n| json!(n).to_string()).collect::<Vec<_>>().join(", "));
    let why = match switch {
        Switch::Only(_) => "`./dev ci rule54` for a throwaway ref (rule 54): the apps whose installers are built are active",
        Switch::Also(_) => "`./dev ci dispatch --trial` for a trial: the apps of `--activate` are active beside the ones that were",
    };
    let text = format!(
        "# Written by {why}.\n\
         decided = {}\nby = {}\nreason = {}\nactive = {}\nnext = {}\n",
        json!(set.decided),
        json!(set.by),
        json!(format!("rule 54 throwaway: {}", set.reason)),
        list(&apps),
        list(&set.next),
    );
    let back = ActiveApps::parse(&text)?;
    if back.active != apps.into_iter().collect() {
        return Err(format!(
            "{ACTIVE_FILE} written for the throwaway does not read back as the apps asked for"
        ));
    }
    Ok(text)
}

/// Runs git in the clone with `input` on standard input (a blob or a tree listing), bounded.
fn git_input(g: &ToolClone, args: &[&str], input: Vec<u8>) -> Result<String, String> {
    let make = || {
        let mut cmd = g.command(None, Child::Local);
        cmd.args(args);
        cmd
    };
    let out = crate::git_env::run(make, Some(input), g.limits, &|_| {}).map_err(|e| format!("cannot run git: {e}"))?;
    if !out.success() {
        return Err(format!(
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            out.stderr().shown().trim()
        ));
    }
    Ok(out.stdout().text()?.trim().to_string())
}

fn git(g: &ToolClone, kind: Child, args: &[&str]) -> Result<String, String> {
    let (ok, out) = g.run_git(kind, args)?;
    if ok {
        Ok(out.trim().to_string())
    } else {
        Err(format!("git {} failed: {}", args.first().unwrap_or(&""), out.trim()))
    }
}

/// `entries` (`git ls-tree -z` output) with the entry named `name` pointing at `sha`, as `git mktree -z` reads it.
fn replace_entry(entries: &str, name: &str, sha: &str) -> Result<String, String> {
    let mut found = false;
    let mut out = String::new();
    for e in entries.split('\0').filter(|e| !e.is_empty()) {
        let (meta, n) = e.split_once('\t').ok_or_else(|| format!("a tree entry has no name: {e:?}"))?;
        if n == name {
            let mut parts = meta.split(' ');
            let (mode, kind) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            out.push_str(&format!("{mode} {kind} {sha}\t{n}\0"));
            found = true;
        } else {
            out.push_str(e);
            out.push('\0');
        }
    }
    if found {
        Ok(out)
    } else {
        Err(format!("the tree has no entry {name:?}"))
    }
}

/// The tree of `treeish` (a commit or a tree) with the apps of `switch` active in its `docs/ci-active-apps.toml`: the one place that rewrites the
/// file ([`active_text`]). Written through git's own object commands in the clone; nothing is checked out. A trial with
/// `--activate` (an app whose turn comes, roadmap 2060) and the throwaway of a landing both make their tree here (ER-22).
pub fn active_tree(g: &ToolClone, treeish: &str, switch: Switch<'_>) -> Result<String, String> {
    let (dir, file) = ACTIVE_FILE.rsplit_once('/').ok_or("the active-apps file has no folder")?;
    let original = git(g, Child::Local, &["cat-file", "blob", &format!("{treeish}:{ACTIVE_FILE}")])?;
    let text = active_text(&original, switch)?;
    let blob = git_input(g, &["hash-object", "-w", "--stdin"], text.into_bytes())?;
    let sub = git(g, Child::Local, &["ls-tree", "-z", &format!("{treeish}:{dir}")])?;
    let sub = git_input(g, &["mktree", "-z"], replace_entry(&sub, file, &blob)?.into_bytes())?;
    let root = git(g, Child::Local, &["ls-tree", "-z", treeish])?;
    git_input(g, &["mktree", "-z"], replace_entry(&root, dir, &sub)?.into_bytes())
}

/// Makes the throwaway commit on `tip` (the tip plus one commit that makes `apps` active) and pushes it to `refs/heads/<git_ref>`. The
/// commit is the same for the same tip and apps (the tip's own commit date, the clone's fixed identity), and the push is a plain one,
/// never forced: a throwaway ref that exists at another commit is not moved, it is refused (user decision 305). Returns the commit.
/// The clone's lock is held by the caller's `g`.
pub fn make_throwaway(g: &ToolClone, train: &str, tip: &str, git_ref: &str, apps: &[String]) -> Result<String, String> {
    let root = active_tree(g, tip, Switch::Only(apps))?;
    // tool-merge: one parent, not a merge (the tip plus the active-apps switch).
    let message = crate::trailers::with_block(
        &format!(
            "chore: rule 54 throwaway of {} ({}): {} active",
            train,
            tip.get(..9).unwrap_or(tip),
            apps.join(", ")
        ),
        &[format!("Paddock-Rule54-Train: {train}"), format!("Paddock-Rule54-Tip: {tip}")],
    );
    let when = format!("{} +0000", git(g, Child::Local, &["show", "-s", "--format=%ct", tip])?);
    let make = || {
        let mut cmd = g.command(None, Child::Local);
        // tool-merge: one parent, not a merge.
        cmd.args(["commit-tree", &root, "-p", tip, "-m", &message]);
        cmd.env("GIT_AUTHOR_DATE", &when).env("GIT_COMMITTER_DATE", &when);
        cmd
    };
    let out = crate::git_env::run(make, Some(Vec::new()), g.limits, &|_| {}).map_err(|e| format!("cannot run git: {e}"))?;
    if !out.success() {
        return Err(format!("git commit-tree failed: {}", out.stderr().shown().trim()));
    }
    let head = out.stdout().text()?.trim().to_string();
    let target = format!("refs/heads/{git_ref}");
    g.push(&[], &head, &target).map_err(|said| {
        format!(
            "{git_ref} was not pushed ({}): a throwaway ref that already exists at another commit is never moved. Next step: delete it (`git push origin --delete {git_ref}`) if it is yours, or run again on the branch's new head",
            said.trim()
        )
    })?;
    Ok(head)
}

/// Looks until the run shows an attempt after `after` (a rerun is the next attempt of the same run).
struct AttemptProbe<'a, 'b> {
    client: &'a mut Client<'b>,
    run: u64,
    after: u64,
}

impl Probe for AttemptProbe<'_, '_> {
    fn policy(&self) -> crate::wait::Policy {
        crate::wait::Policy::soon()
    }
    fn describe(&self) -> String {
        format!("run {} to start attempt {}", self.run, self.after + 1)
    }
    fn poll(&mut self) -> Result<Poll, String> {
        let Some(r) = self.client.run(self.run)? else {
            return Ok(Poll::Failed(format!("the server has no run {}", self.run)));
        };
        Ok(if r.run_attempt > self.after {
            Poll::Done(format!("attempt {}", r.run_attempt))
        } else {
            Poll::Pending(format!("still attempt {}", r.run_attempt))
        })
    }
    fn next_step(&self) -> String {
        format!("open run {} in the browser: the rerun may not have started", self.run)
    }
    fn take_notes(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// [`Ports`] over the Gitea Actions API.
pub struct HttpPorts<'a> {
    /// The HTTP the calls go through.
    pub http: &'a mut dyn Http,
    /// `https://dev.decryptology.net`.
    pub server: &'a str,
    /// `decryp7/paddock`.
    pub repo: &'a str,
    /// The token (sent in a header only).
    pub token: &'a str,
    /// The checkout whose workflow files are read.
    pub root: &'a Path,
    /// The command's clock and its one last moment, for every dispatch, search, wait and rerun.
    pub clock: &'a mut dyn Clock,
    /// See `clock`.
    pub until: Until,
    /// The state folder and the tip whose running record names each dispatched run ([`super::record::dispatched`]).
    pub record: Option<(&'a Path, &'a str)>,
}

impl Ports for HttpPorts<'_> {
    fn sent(&mut self, t: &Target, run: u64, gates: bool) {
        if let Some((state, tip)) = self.record
            && let Err(e) = super::record::dispatched(state, tip, &t.app, run, gates)
        {
            eprintln!(
                "::warning::rule54: {}: run {run} could not be added to the running record ({e}); if this command is stopped, landing-held cannot read it",
                t.app
            );
        }
    }

    fn dispatch(&mut self, t: &Target, git_ref: &str, gates: bool) -> Posted {
        let d = HeldDispatch {
            target: dispatch::Target {
                server: self.server,
                repo: self.repo,
                token: self.token,
            },
            root: self.root,
            git_ref,
            until: self.until,
        };
        let inputs = crate::ci_runs::rule54::dispatch_inputs(t, gates);
        let mut reach = crate::health::CurlReach;
        let mut health = crate::health::Health::new(crate::health::real_services(self.server, "rule54", false), &mut reach);
        match post_held(
            self.http,
            &d,
            &t.workflow,
            &inputs,
            self.clock,
            Some(&mut health),
            &mut std::io::stderr(),
        ) {
            Ok(posted) => posted,
            Err(e) => Posted::Refused { why: e, measured: false },
        }
    }

    fn find(&mut self, wanted: &[dispatch::Token], enough: dispatch::Enough) -> Result<dispatch::FoundRuns, String> {
        let target = dispatch::Target {
            server: self.server,
            repo: self.repo,
            token: self.token,
        };
        let until = match enough {
            // So that a run that nobody finds holds up no other.
            dispatch::Enough::All => self.until.sooner(self.clock, crate::wait::UNUSUAL_AFTER),
            dispatch::Enough::One => self.until,
        };
        dispatch::find_runs(self.http, &target, wanted, enough, self.clock, until, &mut std::io::stderr())
    }

    fn wait(&mut self, run: u64, within: Duration) -> Waited {
        let mut probe = crate::wait::CiRunProbe::new(self.http, self.server, self.repo, run, self.token.to_string());
        let until = self.until.sooner(self.clock, within).on_clock();
        match wait_for(&mut probe, self.clock, until, INTERVAL, &mut std::io::stderr()) {
            // A run that finished badly is read by `read`; only a wait that did not see it finish is unfinished.
            Outcome::Done { .. } | Outcome::Failed { .. } => Waited::Finished,
            Outcome::TimedOut { last, max } => Waited::Unfinished(format!("{last} after {} (--max)", crate::wait::fmt_duration(max))),
            Outcome::Broken { error, .. } => Waited::Unfinished(error),
            // This wait is for the run's end and asks to be told of nothing before; if it were, the run still goes on.
            Outcome::Told { detail, .. } => Waited::Unfinished(detail),
        }
    }

    fn elapsed(&mut self) -> Duration {
        self.clock.elapsed()
    }

    fn read(&mut self, run: u64) -> Result<super::RunRead, String> {
        read_run(&mut Client::new(self.http, self.server, self.repo, self.token), run)
    }

    fn rerun_failed(&mut self, run: u64, after_attempt: u64, job: Option<u64>) -> Result<(), String> {
        rerun_failed_jobs(
            self.http,
            self.server,
            self.repo,
            self.token,
            run,
            after_attempt,
            job,
            self.clock,
            self.until,
        )
    }
}

/// Reruns the failed jobs of `run` (or `job` alone) through the run's own rerun URL, and returns once the server shows the next attempt
/// (at most until the caller's last moment). The one rerun of an infra fault, shared by `ci rule54` and `./dev land` (ER-22): only this run's own
/// URL on the configured server is posted to (ER-51: the handle, never "the newest run").
#[allow(clippy::too_many_arguments)]
pub fn rerun_failed_jobs(
    http: &mut dyn Http,
    server: &str,
    repo: &str,
    token: &str,
    run: u64,
    after_attempt: u64,
    job: Option<u64>,
    clock: &mut dyn Clock,
    until: Until,
) -> Result<(), String> {
    let url = super::super::rerun_url(server, repo, run, job);
    // An answer that got lost: the next attempt shows whether it was asked for, and nothing is asked for twice.
    let (until, doubt) = match http.post_json(&url, token, &json!({})) {
        Ok(_) => (until, None),
        Err(why) if crate::wait::surely_not_done(&why) => return Err(why),
        Err(why) => (until.sooner(clock, crate::wait::UNUSUAL_AFTER), Some(why)),
    };
    let begun = clock.elapsed();
    let mut client = Client::new(http, server, repo, token);
    let mut probe = AttemptProbe {
        client: &mut client,
        run,
        after: after_attempt,
    };
    match wait_for(&mut probe, clock, until.on_clock(), dispatch::FIND_INTERVAL, &mut std::io::stderr()) {
        Outcome::Done { .. } => Ok(()),
        Outcome::Failed { detail, .. } | Outcome::Told { detail, .. } => Err(detail),
        Outcome::TimedOut { last, .. } => Err(format!(
            "whether the rerun started is not known, the server did not show it within {}: {last}{}",
            crate::wait::fmt_duration(clock.elapsed().saturating_sub(begun)),
            doubt
                .map(|why| format!(" (the answer to asking for it got lost: {why})"))
                .unwrap_or_default()
        )),
        Outcome::Broken { error, .. } => Err(error),
    }
}

/// The real run: the throwaway pushed, then every target dispatched and read.
#[allow(clippy::too_many_arguments)]
pub fn run(
    a: &Rule54Args,
    root: &Path,
    tip: &str,
    git_ref: &str,
    targets: &[Target],
    gates: bool,
    max: Duration,
    register: &Register,
    skipped: Vec<Row>,
    plan: &str,
) -> Result<Report, CliError> {
    let mut begun = crate::wait::begin(max);
    let token = super::super::token_that_can(crate::process_env::var("GITEA_TOKEN"), "write Actions and push the throwaway ref")?;
    let scratch = crate::places::trial_dir(
        crate::kept_names::For::Kept(crate::kept_names::Kept::TrialClone),
        root,
        a.trial_dir.as_deref(),
        &crate::process_env::var,
    )?;
    let url = format!("{}/{}.git", a.server.trim_end_matches('/'), a.repo);
    let fail = |why: String| {
        eprintln!("::error::rule54: {why}");
        CliError::failure(why).with_hint("Check GITEA_TOKEN's write scope, that the branch is pushed to origin, and the network.")
    };
    let state = crate::git::state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), root);
    // One lock per tip for the whole run (ER-51): a second run on this tip is refused, and the record has one writer.
    let _held = super::record::lock(&state, tip).map_err(fail)?;
    let apps: Vec<String> = targets.iter().map(|t| t.app.clone()).collect();
    super::record::start(&state, tip, &apps).map_err(fail)?;
    let mut g = ToolClone::open_at_most(&url, &scratch, Some(token.clone()), max).map_err(|e| fail(e.to_string()))?;
    let branch = a.train.strip_prefix("origin/").unwrap_or(&a.train);
    git(
        &g,
        Child::Authed,
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "origin",
            &format!("+refs/heads/{branch}:refs/remotes/origin/{branch}"),
        ],
    )
    .map_err(fail)?;
    let origin_tip = g
        .asked(Child::Local, |run| {
            crate::git_ask::known_commit(run, &format!("refs/remotes/origin/{branch}"))
        })
        .map_err(fail)?;
    if origin_tip != tip {
        return Err(fail(format!(
            "origin/{branch} is {origin_tip}, not the local tip {tip}: push the branch (or fetch) so the throwaway sits on the commit that lands"
        )));
    }
    let head = make_throwaway(&g, &a.train, tip, git_ref, &apps).map_err(fail)?;
    // The clone is done with: the dispatches below wait for runners and another agent's trial must not wait behind them (ER-43).
    g.release_clone();
    eprintln!("rule54: pushed {git_ref} at {}", head.get(..9).unwrap_or(&head));
    let mut ports = HttpPorts {
        http: &mut begun.http,
        server: &a.server,
        repo: &a.repo,
        token: &token,
        root,
        clock: &mut begun.clock,
        until: begun.until,
        record: Some((&state, tip)),
    };
    let mut rows = execute(targets, git_ref, gates, max, &mut ports, register, &mut std::io::stderr());
    rows.extend(skipped);
    if let Err(e) = super::record::finish(&state, tip, &rows) {
        eprintln!("::warning::rule54: the result could not be recorded for ci landing-held ({e}); landing reads it as not held");
    }
    let exit = exit_of(&rows);
    let mut text = String::from(plan);
    for r in &rows {
        text.push_str(&r.line());
        text.push('\n');
    }
    text.push_str(&format!(
        "throwaway ref {git_ref} at {} stays on origin: the user deletes it (`git push origin --delete {git_ref}`)",
        head.get(..9).unwrap_or(&head)
    ));
    let mut data = super::result_data(&a.train, tip, git_ref, Some(&head), gates, false, &rows, &register.policy);
    data["exit"] = json!(exit.code());
    if exit != Exit::Ok {
        eprintln!(
            "::error::rule54: {} app(s) are not green; see the lines above. Next: fix what the red job's first error says on the branch, or record the user's decision in {}",
            rows.iter()
                .filter(|r| !matches!(
                    r.verdict,
                    super::Verdict::Green | super::Verdict::Accepted(_) | super::Verdict::Skipped(_)
                ))
                .count(),
            super::REGISTER
        );
    }
    Ok(Report::new(data, text).with_exit(exit))
}

/// The server's result of run `run` of `t`'s app, which a stopped `ci rule54` dispatched (user decision 738): judged as the command would
/// ([`super::judge`]), with the register of the tip. A run not finished, one that cannot be read, a red that is only an infra fault (the
/// command would rerun it once) and a missing token or register are `not measured`, never a pass (ER-33). One line says what was read (ER-27).
pub fn finished(server: &str, repo: &str, register: Result<&Register, &String>, t: &Target, run: u64, gates: bool) -> super::record::Entry {
    let mut row = Row::new(&t.app, Some(&t.workflow), super::Verdict::NotMeasured(String::new()));
    row.run = Some(run);
    row.gates = gates;
    row.verdict = match (super::super::token_from(crate::process_env::var("GITEA_TOKEN")), register) {
        (Err(e), _) => super::Verdict::NotMeasured(format!("run {run} not read: {}", e.message)),
        (_, Err(e)) => super::Verdict::NotMeasured(format!("run {run} not judged: the rule 54 register cannot be read ({e})")),
        (Ok(token), Ok(register)) => match read_run(&mut Client::new(&mut CurlHttp, server, repo, &token), run) {
            Err(e) => super::Verdict::NotMeasured(format!("run {run} could not be read: {e}")),
            Ok(read) => match super::judge(&read, t, gates, register) {
                super::Verdict::Red { .. } if super::infra_only(&read, &t.app, register) => super::Verdict::NotMeasured(format!(
                    "run {run} failed only on an infra fault and was never rerun: run `./dev ci rule54` again"
                )),
                v => v,
            },
        },
    };
    eprintln!("rule54: read from the server for a stopped run: {}", row.line());
    super::record::Entry {
        verdict: row.word().to_string(),
        run: Some(run),
        gates,
    }
}
