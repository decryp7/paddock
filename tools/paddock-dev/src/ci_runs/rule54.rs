//! `ci rule54`: rule 54 in one command (user decision 271, 2026-12-05). A change that touches an app's release path or the shared
//! crates builds that app's installers before it lands, once per landing. An integrator did this by hand: push a throwaway ref (the branch
//! tip plus one commit that makes every app active, because CI plans nothing of an app that is not active), dispatch each
//! `<app>-release.yml` on it with gates on and the bundle built, Pitcrew last, wait on each run id and read the verdicts.
//!
//! The pieces already existed and are reused, never copied (ER-22): the planner names the reached apps (`./dev plan`,
//! [`crate::ci_runs::tool_clone::run_planner`]), the throwaway is made and pushed in the tool's own clone as a trial ref is
//! ([`crate::ci_runs::tool_clone::ToolClone`], hooks off), the dispatch is [`crate::ci_runs::held_dispatch::dispatch_held`] (runner-busy guard, dispatch
//! token, the run found by that token: the handle held, ER-51), the wait is [`crate::wait::CiRunProbe`] and the jobs and logs are
//! read through [`super::client::Client`].
//!
//! Every reached app's run at once (user decision 381): all are dispatched in the declared order (`last` in the register; Pitcrew),
//! each run id held, then each is waited on; the runs of the one throwaway ref are one branch's CI, so ER-24
//! holds. A run that fails only in jobs [`super::infra::classify`] calls infra (the artifact upload timing out, or the runner stalling
//! in its teardown, user decision 289) is an infra fault: its failed jobs are rerun once (`rerun-failed-jobs` on the same run), never more. Every other red stays red. A red the register accepts
//! ([`REGISTER`], ER-46) reads `accepted:` with its user decision. One line per app: `green`, `red: <job>: <first error>`,
//! `accepted: <reason>`, `not measured: <why>` (never a pass, ER-33). Exit 5 on a red, 6 on a not-measured, else 0. The throwaway ref
//! is never deleted here: it is listed at the end and the user removes it.
//!
//! It never waits for the nightly (decision 926 of 2026-12-23), and it records its result for `./dev ci landing-held` ([`record`], one record per tip, merged per app): a
//! landing needs rule 54 green or accepted when it applies. What a pass must show is declared by each app ([`proof`]); the workflows,
//! the register and the active apps are read at the tip, never from the working checkout.
//!
//! This is a tool, not a check: it has no report-only phase (ER-41).

pub mod proof;
mod real;
pub mod record;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_installers;
#[cfg(test)]
mod tests_review;

use paddock_env::{There, there};
pub use proof::{Declared, Proof};
pub use real::{Switch, active_tree, rerun_failed_jobs};

use super::client::{Client, TimedJob};
use super::dispatch::{Enough, FoundRuns, Token};
pub use super::step_log::first_error;
use crate::ci_runs::held_dispatch::Posted;
use crate::job_outcome::JobOutcome;
use clap::Args;
use paddock_ci_config::jobs::triggers;
use paddock_cli::{CliError, Exit, Report};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::PathBuf;

pub use crate::registers::RULE54 as REGISTER;

/// Failed jobs whose log is read for their first error; a run that fails in more reads this many (the others are counted).
pub const MAX_LOGS: usize = 5;

// ---- the register ----

/// A red the user accepted (ER-46: the register only shrinks; each entry names its user decision; no review date, user decision 526). It is matched on
/// the failing TEST read from the job's log, never on job or step words: the job must have exactly one failing test, that test must be
/// in a binary whose id holds `binary` and its name must start with `test_prefix`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    /// The app.
    pub app: String,
    /// A word of the nextest binary id of the test (`endings`).
    pub binary: String,
    /// The start of the test's name (`the_act_gate_sees_`).
    pub test_prefix: String,
    /// The user decision number.
    pub decision: u32,
    /// The day it was decided.
    pub decided: String,
    /// When the acceptance ends.
    pub ends: String,
    /// Why.
    pub reason: String,
}

/// `docs/ci-rule54.toml`, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Register {
    /// The policy sentence (one place, ER-46).
    pub policy: String,
    /// The apps dispatched after all others, in this order.
    pub last: Vec<String>,
    /// The accepted reds.
    pub accepted: Vec<Accepted>,
    /// The phase switch (user decision 431): `Some` while a landing's rule 54 builds only the phase's apps.
    pub phase: Option<Phase>,
    /// The apps in release preparation (user decisions 731 and 736): the only apps whose installers a run other than a release tag
    /// builds. Private: read only through [`Register::installers_planned`] (ER-22).
    release_preparation: BTreeSet<String>,
}

/// The foundation phase (user decision 431, 2026-12-16): until the foundation is done, each landing's rule 54 builds only the demo apps; the
/// product apps' release builds run once a night on main (a red one holds that app's landings, decision 2159 of 2027-01-02), and a product tag still needs a full
/// rule 54 on its exact commit. One switch, in [`REGISTER`]: `phase = "foundation"` with the apps it builds, the decision and the day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phase {
    /// The phase's name (`foundation`).
    pub name: String,
    /// The only apps a landing's rule 54 plans and a landing requires while it is set.
    pub apps: BTreeSet<String>,
    /// The user decision number.
    pub decision: u32,
    /// The day it was decided.
    pub decided: String,
}

impl Phase {
    /// Why an app outside the phase is not built by a landing, for the `skipped` line and the notes.
    pub fn why_not_built(&self) -> String {
        format!(
            "phase {} (user decision {}): a landing builds only {}; a product app is tested by {} while it is inactive and by the nightly while it is active, and a tag still needs a full rule 54 on its commit",
            self.name,
            self.decision,
            self.apps.iter().cloned().collect::<Vec<_>>().join(", "),
            crate::active_apps::WEEKLY_RUN
        )
    }
}

fn day(t: &toml::Table, key: &str, what: &str) -> Result<String, String> {
    let s = t
        .get(key)
        .and_then(toml::Value::as_str)
        .ok_or_else(|| format!("{REGISTER}: {what} has no `{key}`"))?;
    s.parse::<jiff::civil::Date>()
        .map_err(|e| format!("{REGISTER}: {what}: `{key}` {s:?} is not a day (YYYY-MM-DD): {e}"))?;
    Ok(s.to_string())
}

fn words(t: &toml::Table, key: &str, what: &str, required: bool) -> Result<Vec<String>, String> {
    let Some(v) = t.get(key) else {
        return if required {
            Err(format!("{REGISTER}: {what} has no `{key}`"))
        } else {
            Ok(Vec::new())
        };
    };
    let list = v
        .as_array()
        .ok_or_else(|| format!("{REGISTER}: {what}: `{key}` is not a list of words"))?;
    let out: Vec<String> = list
        .iter()
        .map(|w| w.as_str().filter(|w| !w.trim().is_empty()).map(|w| w.to_ascii_lowercase()))
        .collect::<Option<_>>()
        .ok_or_else(|| format!("{REGISTER}: {what}: `{key}` holds something that is not a word"))?;
    if required && out.is_empty() {
        return Err(format!("{REGISTER}: {what}: `{key}` is empty"));
    }
    Ok(out)
}

impl Register {
    /// Parses the register; an unknown key, a missing field or a bad day is an error, never "nothing accepted" by accident (ER-33).
    pub fn parse(text: &str) -> Result<Register, String> {
        let t: toml::Table = text.parse().map_err(|e| format!("{REGISTER} is not TOML: {e}"))?;
        if let Some(k) = t.keys().find(|k| {
            ![
                "policy",
                "last",
                "accepted",
                "phase",
                "phase_apps",
                "phase_decision",
                "phase_decided",
                "release_preparation",
            ]
            .contains(&k.as_str())
        }) {
            return Err(format!(
                "{REGISTER}: unknown key {k:?} (keys: policy, last, accepted, phase, phase_apps, phase_decision, phase_decided, release_preparation)"
            ));
        }
        let policy = t
            .get("policy")
            .and_then(toml::Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .ok_or_else(|| format!("{REGISTER}: `policy` is missing or empty"))?
            .to_string();
        let last = words(&t, "last", "the register", true)?;
        let mut accepted = Vec::new();
        for (i, entry) in t
            .get("accepted")
            .map(|a| {
                a.as_array()
                    .ok_or_else(|| format!("{REGISTER}: `accepted` is not a list of tables"))
            })
            .transpose()?
            .into_iter()
            .flatten()
            .enumerate()
        {
            let what = format!("accepted entry {}", i + 1);
            let e = entry.as_table().ok_or_else(|| format!("{REGISTER}: {what} is not a table"))?;
            if let Some(k) = e
                .keys()
                .find(|k| !["app", "binary", "test_prefix", "decision", "decided", "ends", "reason"].contains(&k.as_str()))
            {
                return Err(format!(
                    "{REGISTER}: {what}: unknown key {k:?}{}",
                    if k == "review" {
                        " (an entry has no review date since user decision 526)"
                    } else {
                        ""
                    }
                ));
            }
            let text_of = |k: &str| {
                e.get(k)
                    .and_then(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| format!("{REGISTER}: {what} has no `{k}`"))
            };
            let decision = e
                .get("decision")
                .and_then(toml::Value::as_integer)
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0)
                .ok_or_else(|| format!("{REGISTER}: {what} has no `decision` (the user decision number)"))?;
            accepted.push(Accepted {
                app: text_of("app")?,
                binary: text_of("binary")?,
                test_prefix: text_of("test_prefix")?,
                decision,
                decided: day(e, "decided", &what)?,
                ends: text_of("ends")?,
                reason: text_of("reason")?,
            });
        }
        let phase = match t.get("phase") {
            None => {
                if let Some(k) = ["phase_apps", "phase_decision", "phase_decided"]
                    .iter()
                    .find(|k| t.contains_key(**k))
                {
                    return Err(format!(
                        "{REGISTER}: `{k}` without `phase`: set `phase = \"foundation\"` or remove it"
                    ));
                }
                None
            }
            Some(v) => {
                let name = v.as_str().filter(|n| *n == "foundation").ok_or_else(|| {
                    format!("{REGISTER}: `phase` is {v:?}, not \"foundation\" (the only phase; remove the key to ask the full rule 54)")
                })?;
                // The key is required and may be empty: since the demos left CI, the phase asks rule 54 of no app.
                if !t.contains_key("phase_apps") {
                    return Err(format!("{REGISTER}: the register has no `phase_apps`"));
                }
                let apps: BTreeSet<String> = words(&t, "phase_apps", "the register", false)?.into_iter().collect();
                let decision = t
                    .get("phase_decision")
                    .and_then(toml::Value::as_integer)
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| *n > 0)
                    .ok_or_else(|| format!("{REGISTER}: `phase_decision` (the user decision number) is missing"))?;
                Some(Phase {
                    name: name.to_string(),
                    apps,
                    decision,
                    decided: day(&t, "phase_decided", "the register")?,
                })
            }
        };
        // Optional, so a register written before decision 731 plans no installers; a value that is not a list of app ids is an error.
        let release_preparation = words(&t, "release_preparation", "the register", false)?;
        if let Some(bad) = release_preparation
            .iter()
            .find(|a| !a.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
        {
            return Err(format!(
                "{REGISTER}: `release_preparation`: {bad:?} is not an app id (the folder name under apps/)"
            ));
        }
        Ok(Register {
            policy,
            last,
            accepted,
            phase,
            release_preparation: release_preparation.into_iter().collect(),
        })
    }

    /// The register of the tree `src` reads (the tip's, never the working checkout's).
    pub fn read(src: &dyn Source) -> Result<Register, String> {
        let text = src
            .read(REGISTER)?
            .ok_or_else(|| format!("{REGISTER} does not exist in {}", src.describe()))?;
        Register::parse(&text)
    }

    /// The entry that accepts a red of `app`'s job whose log names `tests` as its failing tests, if any: `tests` is `None` when the log
    /// has no whole nextest run (then nothing is accepted), and the job must have exactly one failing test.
    pub fn accepts(&self, app: &str, tests: Option<&[(String, String)]>) -> Option<&Accepted> {
        let [(binary, test)] = tests? else { return None };
        self.accepted
            .iter()
            .find(|a| a.app == app && binary.contains(a.binary.as_str()) && test.starts_with(a.test_prefix.as_str()))
    }

    /// The entry that accepts the failed job `j` of `app` (decision 226): [`Register::accepts`], and the job's only failed step is its
    /// nextest step (its `::error::failed (exit N): <command>` annotations are exactly that nextest command), and no test of its log
    /// ended flaky. A job that failed for another reason beside the accepted test (a conformance check, a lint, a flaky test) is a
    /// real red.
    pub fn accepts_job(&self, app: &str, j: &FailedJob) -> Option<&Accepted> {
        if !j.sole_nextest || j.flaky {
            return None;
        }
        self.accepts(app, j.tests.as_deref())
    }
}

impl Register {
    /// The apps whose installers a run on `git_ref` builds (user decisions 731 and 736): on an app's release tag
    /// (`refs/tags/<app>-v<version>`) that app, whatever the list says; on any other ref only the apps in release preparation, so an
    /// empty list builds none (a release-path edit neither). The one reader of `release_preparation` (ER-22): `./dev ci
    /// installers-plan` prints it for the workflow that builds installers (none until the GPUI apps', roadmap 1706).
    pub fn installers_planned(&self, git_ref: &str) -> BTreeSet<String> {
        if let Some(app) = release_tag_app(git_ref) {
            return [app.to_string()].into();
        }
        self.release_preparation.clone()
    }

    /// `apps` less the ones the phase leaves to the nightly (all of them when no phase is set), and the left-out ones with why.
    pub fn in_phase(&self, apps: &BTreeSet<String>) -> (BTreeSet<String>, Vec<(String, String)>) {
        let Some(p) = &self.phase else {
            return (apps.clone(), Vec::new());
        };
        let (kept, left): (BTreeSet<String>, BTreeSet<String>) = apps.iter().cloned().partition(|a| p.apps.contains(a));
        (kept, left.into_iter().map(|a| (a, p.why_not_built())).collect())
    }

    /// `release` less the apps the phase leaves to the nightly: what a landing and its rule 54 ask of.
    pub fn release_in_phase(&self, release: BTreeMap<String, Target>) -> BTreeMap<String, Target> {
        match &self.phase {
            None => release,
            Some(p) => release.into_iter().filter(|(a, _)| p.apps.contains(a)).collect(),
        }
    }
}

/// The app of a release tag `refs/tags/<app>-v<version>` (`debrief-v1.2.0`, `shell-demo-v0.2.0`): the version starts with a digit, so the
/// shared packages' `v*` tags and the moving `<app>-latest` releases are not an app's release.
fn release_tag_app(git_ref: &str) -> Option<&str> {
    let (app, version) = git_ref.strip_prefix("refs/tags/")?.rsplit_once("-v")?;
    let ok = !app.is_empty()
        && app.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && version.starts_with(|c: char| c.is_ascii_digit());
    ok.then_some(app)
}

/// [`releases`] as the phase leaves them ([`Register::release_in_phase`]), the register read from the same tree `src`.
pub fn releases_in_phase(src: &dyn Source) -> Result<Releases, String> {
    let register = Register::read(src)?;
    let all = releases(src)?;
    Ok(Releases {
        workflows: register.release_in_phase(all.workflows),
        nothing: all.nothing,
    })
}

// ---- which apps, in which order ----

/// One release workflow to dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The app (`apps/<app>`).
    pub app: String,
    /// Its release workflow file (`dyno-release.yml`).
    pub workflow: String,
    /// Whether the workflow declares the `gates` input (the demos' do not: their gates job always runs).
    pub takes_gates: bool,
    /// Whether it declares the `bundles` input (Debrief's way to ask for the installers on a manual run).
    pub takes_bundles: bool,
    /// What a pass of it must show (the app's `releaseProof`).
    pub proof: Proof,
    /// Whether the app's contract declares its own CI `workflow` (Debrief's `debrief.yml`): it has no app legs in `ci.yml`, so a
    /// `ci.yml` trial with it switched on can never show a leg of it.
    pub own_workflow: bool,
}

impl Target {
    /// Whether the gates run for a dispatch that asked for `requested`: a workflow with no `gates` input always runs them.
    pub fn gates_on(&self, requested: bool) -> bool {
        !self.takes_gates || requested
    }
}

/// Where the repository's files are read: a commit's tree (the tip, never the working checkout), so a checkout that moved or
/// has uncommitted edits cannot change what is judged.
pub trait Source {
    /// The text of `path`, `None` when the tree has no such file.
    fn read(&self, path: &str) -> Result<Option<String>, String>;
    /// The folder names under `apps/`.
    fn apps(&self) -> Result<Vec<String>, String>;
    /// What is being read, for a message.
    fn describe(&self) -> String;
}

/// The tree of commit `rev` (a full sha) of the repository `git` reads.
pub struct AtRev<'a> {
    /// The reader.
    pub git: &'a crate::git::Git<'a>,
    /// The commit.
    pub rev: String,
}

impl Source for AtRev<'_> {
    fn read(&self, path: &str) -> Result<Option<String>, String> {
        self.git.text_at(&self.rev, path)
    }

    fn apps(&self) -> Result<Vec<String>, String> {
        let out = self
            .git
            .text(&["ls-tree", "--name-only", &self.rev, "apps/"])
            .map_err(|e| format!("git ls-tree {} apps/: {e}", self.rev))?;
        Ok(out
            .lines()
            .filter_map(|l| l.strip_prefix("apps/"))
            .map(|l| l.trim_end_matches('/').to_string())
            .collect())
    }

    fn describe(&self) -> String {
        format!("commit {}", self.rev.get(..9).unwrap_or(&self.rev))
    }
}

/// The checkout at a folder.
pub struct Checkout(pub std::path::PathBuf);

impl Source for Checkout {
    fn read(&self, path: &str) -> Result<Option<String>, String> {
        match std::fs::read_to_string(self.0.join(path)) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{path}: {e}")),
        }
    }

    fn apps(&self) -> Result<Vec<String>, String> {
        let folder = std::fs::read_dir(self.0.join("apps")).map_err(|e| format!("apps/: {e}"))?;
        folder
            .map(|e| Ok(e.map_err(|e| format!("apps/: {e}"))?.file_name().to_string_lossy().into_owned()))
            .collect()
    }

    fn describe(&self) -> String {
        format!("the checkout {}", self.0.display())
    }
}

/// What the apps' contracts say about releases ([`releases`]).
#[derive(Debug, Default)]
pub struct Releases {
    /// The release workflow of each app that has one.
    pub workflows: BTreeMap<String, Target>,
    /// The apps whose contract says that they release nothing, and why.
    pub nothing: BTreeMap<String, String>,
}

impl Releases {
    /// Every app whose contract answers for its release: with a workflow, or that it releases nothing.
    fn all(&self) -> BTreeSet<String> {
        self.workflows.keys().chain(self.nothing.keys()).cloned().collect()
    }

    /// `reached` less the apps that release nothing, and those with why (they are shown, never silently dropped).
    pub fn split(&self, reached: BTreeSet<String>) -> (BTreeSet<String>, Vec<(String, String)>) {
        let (left, asked): (BTreeSet<String>, BTreeSet<String>) = reached.into_iter().partition(|a| self.nothing.contains_key(a));
        let why = |app: String| {
            let why = format!("releases nothing: {}", self.nothing[&app]);
            (app, why)
        };
        (asked, left.into_iter().map(why).collect())
    }
}

/// The release workflow of each app, from the app's declared contract: `workflow` in `apps/<app>/paddock.ci.json` (Debrief's
/// `debrief.yml`) or else the app's own `<app>-release.yml` (AGENTS.md, "Workflows are named after their app": an app whose gates
/// fit one Linux job, or that is a leg of ci.yml, releases through it). An app with neither has no release workflow. The inputs it
/// takes are read through the job model's trigger reader, never by matching text (ER-42), and what a pass must show is its
/// `releaseProof` ([`Declared`]), which can also say that the app releases nothing. All of it is read from `src`.
pub fn releases(src: &dyn Source) -> Result<Releases, String> {
    let mut out = Releases::default();
    for app in src.apps()? {
        let Some(text) = src.read(&format!("apps/{app}/paddock.ci.json"))? else {
            continue;
        };
        let contract = serde_json::from_str::<Value>(&text).map_err(|e| format!("apps/{app}/paddock.ci.json is not JSON: {e}"))?;
        let declared = contract["workflow"]
            .as_str()
            .filter(|w| !w.is_empty() && w.ends_with(".yml") && !w.contains('/'))
            .map(str::to_string);
        let declared_own = declared.is_some();
        let own = format!("{app}-release.yml");
        let workflow = match declared {
            Some(w) => w,
            None if src.read(&format!(".gitea/workflows/{own}"))?.is_some() => own,
            None => continue,
        };
        let proof = match Declared::parse(&contract, &app)? {
            Declared::Shows(proof) => proof,
            Declared::Nothing(why) => {
                out.nothing.insert(app, why);
                continue;
            }
        };
        let wf = src
            .read(&format!(".gitea/workflows/{workflow}"))?
            .ok_or_else(|| format!("{workflow} (the release workflow of {app}) does not exist in {}", src.describe()))?;
        let t = triggers(&wf).map_err(|_| format!("workflow file {workflow} is not read by the CI job model"))?;
        out.workflows.insert(
            app.clone(),
            Target {
                takes_gates: t.takes_input("gates"),
                takes_bundles: t.takes_input("bundles"),
                proof,
                own_workflow: declared_own,
                app,
                workflow,
            },
        );
    }
    Ok(out)
}

/// The apps active in `src`'s `docs/ci-active-apps.toml`.
pub fn active_apps(src: &dyn Source) -> Result<BTreeSet<String>, String> {
    let text = src
        .read(crate::active_apps::FILE)?
        .ok_or_else(|| format!("{} does not exist in {}", crate::active_apps::FILE, src.describe()))?;
    Ok(crate::active_apps::ActiveApps::parse(&text)?.active)
}

/// The apps the planner's answer (`dev plan <base> <head>`) reaches: its `apps`, or every app whose contract speaks of releases when it
/// runs everything.
pub fn reached_apps(plan: &Value, releases: &Releases) -> BTreeSet<String> {
    if plan["all"] == Value::Bool(true) {
        return releases.all();
    }
    plan["apps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str().map(str::to_string))
        .collect()
}

/// The targets for the reached apps in dispatch order (alphabetical, then the register's `last` apps at the end in its order), and the
/// reached apps that have no release workflow, each with why (they are shown, never silently dropped).
pub fn select(reached: &BTreeSet<String>, release: &BTreeMap<String, Target>, register: &Register) -> (Vec<Target>, Vec<(String, String)>) {
    let mut first = Vec::new();
    let mut skipped = Vec::new();
    for app in reached {
        match release.get(app) {
            Some(t) if !register.last.contains(app) => first.push(t.clone()),
            Some(_) => {}
            None => skipped.push((
                app.clone(),
                format!("no release workflow declared (no `workflow` in apps/{app}/paddock.ci.json and no {app}-release.yml): nothing to dispatch"),
            )),
        }
    }
    for app in &register.last {
        if reached.contains(app)
            && let Some(t) = release.get(app)
        {
            first.push(t.clone());
        }
    }
    (first, skipped)
}

// ---- reading a run ----

pub use super::infra::Fault;

/// A failed job, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedJob {
    /// The job's id (its handle: a rerun of this job alone names it).
    pub id: u64,
    /// The job's name.
    pub name: String,
    /// Its failed steps.
    pub steps: Vec<String>,
    /// Its fault class.
    pub fault: Fault,
    /// Its first error.
    pub error: String,
    /// The tests its nextest log shows failed, `None` when the log has no whole nextest run (or no log): nothing is accepted then.
    pub tests: Option<Vec<(String, String)>>,
    /// Whether its one failed step is a nextest step alone: a single failed step whose `::error::failed (exit N): <command>` annotations
    /// are exactly one `cargo nextest run` ([`sole_nextest`]). Anything else keeps a register entry from accepting the job.
    pub sole_nextest: bool,
    /// Whether a test of its log ended flaky (a retry passed): the job is then never accepted.
    pub flaky: bool,
}

/// Whether a failed job's failure is its nextest step alone: one failed step, and its log's composite annotations
/// ([`crate::plan_since::composite_annotations`], the one reader of them) are exactly one `failed (exit N): ... cargo nextest run ...`.
pub fn sole_nextest(failed_steps: &[String], log: Option<&str>) -> bool {
    let Some(log) = log else { return false };
    let [_] = failed_steps else { return false };
    match crate::plan_since::composite_annotations(log) {
        Ok(errs) => matches!(errs.as_slice(), [e] if e.starts_with("failed (exit ") && e.contains("cargo nextest run")),
        // conformance: dropped-error — the job is then not accepted, and its red stands
        Err(_) => false,
    }
}

/// A finished run, read once: its conclusion, its failed jobs and whether a bundle job passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRead {
    /// The run.
    pub run: u64,
    /// Its attempt (a rerun is the next attempt of the same run).
    pub attempt: u64,
    /// `success`, `failure`, `cancelled`... (the status when the server gave no conclusion).
    pub conclusion: String,
    /// Failed jobs (the jobs that ran a step; a caller of a reusable workflow only when no job under it failed).
    pub failed: Vec<FailedJob>,
    /// How many failed jobs there were beyond [`MAX_LOGS`] (their logs were not read).
    pub unread: usize,
    /// Jobs that were cancelled, unfinished or ended in a word this reader does not know.
    pub unsettled: Vec<String>,
    /// The names of the jobs that passed (a caller of a reusable workflow too): what [`Proof`] is checked against. A green run whose
    /// proof is missing proves nothing (ER-33).
    pub passed: Vec<String>,
}

/// Reads run `run`: one call for the run and one for its jobs, then one log per failed job, at most [`MAX_LOGS`] (the budget a test
/// holds: a green run costs two calls).
pub fn read_run(client: &mut Client, run: u64) -> Result<RunRead, String> {
    let info = client.run(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
    let conclusion = if info.conclusion.is_empty() {
        info.status.clone()
    } else {
        info.conclusion.clone()
    };
    let jobs = client
        .all_jobs(run)?
        .ok_or_else(|| format!("the server has no job list for run {run}"))?;
    let mut failed_jobs: Vec<&TimedJob> = jobs.iter().filter(|j| j.outcome == JobOutcome::Failed && !j.is_caller()).collect();
    if failed_jobs.is_empty() {
        failed_jobs = jobs.iter().filter(|j| j.outcome == JobOutcome::Failed).collect();
    }
    let unread = failed_jobs.len().saturating_sub(MAX_LOGS);
    let mut read_jobs = Vec::new();
    // per-item: the server has no bulk log call; at most MAX_LOGS failed jobs are read, none for a green run
    for j in failed_jobs.into_iter().take(MAX_LOGS) {
        let (log, note) = match client.log(j.id) {
            Ok(l) => (l, None),
            Err(e) => (None, Some(format!("its log could not be read: {e}"))),
        };
        read_jobs.push((j, log, note));
    }
    // A job that only reports another job's failure follows that job's fault: when the run's other failed jobs are infra, it is infra too
    // (run 9859: the release verdict after a bundle job's upload timed out), so the one rerun applies. Beside any real failure it stays real.
    // The one classifier asks the runners at most once, only for a job no shape above explains (user decision 393).
    let mut classifier = super::infra::Classifier::default();
    let faults: Vec<Fault> = read_jobs
        .iter()
        .map(|(j, log, _)| classifier.classify(client, j, log.as_deref()))
        .collect();
    let any_infra = faults.iter().any(Fault::is_infra);
    let mut failed = Vec::new();
    for ((j, log, note), classified) in read_jobs.into_iter().zip(faults) {
        // conformance: dropped-error — a job whose tests are not known is never accepted, so its red stands
        let nextest = log.as_deref().and_then(|l| crate::nextest_log::read(l).ok());
        let flaky = nextest.as_ref().is_some_and(|n| !n.flaky.is_empty());
        let tests = nextest.map(|n| n.failed.into_iter().collect::<Vec<_>>());
        let mut fault = classified;
        if !fault.is_infra() && any_infra && super::infra::follows(j, log.as_deref()) {
            fault = Fault::Infra(super::infra::FOLLOW_ON_WHAT);
        }
        failed.push(FailedJob {
            id: j.id,
            name: j.name.clone(),
            steps: j.failed_steps.clone(),
            tests,
            flaky,
            sole_nextest: sole_nextest(&j.failed_steps, log.as_deref()),
            error: {
                let error = note.unwrap_or_else(|| first_error(log.as_deref(), j.failed_spans.first()).to_string());
                match &fault {
                    Fault::RunnerNotKnown(_) => format!("{error}; {fault}"),
                    _ => error,
                }
            },
            fault,
        });
    }
    let unsettled = jobs
        .iter()
        .filter(|j| matches!(j.outcome, JobOutcome::Cancelled | JobOutcome::Unfinished | JobOutcome::Unknown(_)))
        .map(|j| {
            format!(
                "{} ({})",
                j.name,
                if j.outcome == JobOutcome::Unfinished {
                    "unfinished"
                } else {
                    j.outcome.as_api()
                }
            )
        })
        .collect();
    let passed = jobs
        .iter()
        .filter(|j| j.outcome == JobOutcome::Passed)
        .map(|j| j.name.clone())
        .collect();
    Ok(RunRead {
        run,
        attempt: info.run_attempt,
        conclusion,
        failed,
        unread,
        unsettled,
        passed,
    })
}

// ---- the verdict of one app ----

/// One app's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The run passed and a bundle job ran.
    Green,
    /// A job failed: its name and first error.
    Red {
        /// The job.
        job: String,
        /// Its first error.
        error: String,
    },
    /// Every failed job is a red the register accepts: its decision and reason.
    Accepted(String),
    /// Nothing proves a pass or a failure.
    NotMeasured(String),
    /// Not measured either: its run was sent, or may have been, and nobody has seen it. Another one could be a second run.
    PerhapsSent(String),
    /// Nothing to dispatch for this app.
    Skipped(String),
}

/// Judges a finished run of `t`'s app, with `gates` the gates that were asked for. Never green and never accepted unless the run's
/// declared proof ([`Proof`]) is complete: the gates' jobs passed when the gates were on, an installer was built, and nothing is
/// unsettled; missing proof is `not measured` (ER-33).
pub fn judge(read: &RunRead, t: &Target, gates: bool, register: &Register) -> Verdict {
    let app = t.app.as_str();
    let unproven = |accepted: bool| t.proof.missing(&read.passed, t.gates_on(gates), accepted);
    match read.conclusion.as_str() {
        "success" => {
            if !read.unsettled.is_empty() {
                return Verdict::NotMeasured(format!(
                    "run {} is green but these jobs did not settle: {}",
                    read.run,
                    read.unsettled.join(", ")
                ));
            }
            let missing = unproven(false);
            if missing.is_empty() {
                Verdict::Green
            } else {
                Verdict::NotMeasured(format!(
                    "run {} is green but it does not show what a pass must (apps/{app}/paddock.ci.json releaseProof): {} (is {app} active in the throwaway's docs/ci-active-apps.toml?)",
                    read.run,
                    missing.join("; ")
                ))
            }
        }
        "failure" => {
            if read.failed.is_empty() {
                return Verdict::NotMeasured(format!("run {} failed but the server lists no failed job", read.run));
            }
            let mut accepted = Vec::new();
            for j in &read.failed {
                match register.accepts_job(app, j) {
                    Some(a) => accepted.push(format!(
                        "{}: decision {} ({}; {}): {}",
                        j.name, a.decision, a.decided, a.ends, a.reason
                    )),
                    None => {
                        let more = read.failed.len() - 1 + read.unread;
                        let error = if more > 0 {
                            format!("{} (and {more} more failed job(s))", j.error)
                        } else {
                            j.error.clone()
                        };
                        return Verdict::Red {
                            job: j.name.clone(),
                            error,
                        };
                    }
                }
            }
            if read.unread > 0 {
                return Verdict::NotMeasured(format!(
                    "run {} has {} failed jobs beyond the {MAX_LOGS} read: the accepted ones prove nothing about them",
                    read.run, read.unread
                ));
            }
            if !read.unsettled.is_empty() {
                return Verdict::NotMeasured(format!(
                    "run {} failed only on an accepted red, but these jobs did not settle: {}",
                    read.run,
                    read.unsettled.join(", ")
                ));
            }
            let missing = unproven(true);
            if !missing.is_empty() {
                return Verdict::NotMeasured(format!(
                    "run {} failed only on an accepted red, but it does not show the rest of a pass: {}",
                    read.run,
                    missing.join("; ")
                ));
            }
            Verdict::Accepted(accepted.join("; "))
        }
        "cancelled" => Verdict::NotMeasured(format!("run {} was cancelled: it proves nothing", read.run)),
        other => Verdict::NotMeasured(format!(
            "run {} ended as {other:?}, which is neither a pass nor a failure",
            read.run
        )),
    }
}

/// Whether a red of this read is worth one rerun: it has a failed job no register entry accepts, and every such job is an infra fault.
pub fn infra_only(read: &RunRead, app: &str, register: &Register) -> bool {
    let open: Vec<&FailedJob> = read.failed.iter().filter(|j| register.accepts_job(app, j).is_none()).collect();
    !open.is_empty() && read.unread == 0 && open.iter().all(|j| j.fault.is_infra())
}

// ---- the run of the whole command ----

/// One line of the answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The app.
    pub app: String,
    /// Its release workflow, when it has one.
    pub workflow: Option<String>,
    /// The run held for it (ER-51).
    pub run: Option<u64>,
    /// The infra fault that was rerun once, if one was.
    pub reran: Option<String>,
    /// Whether the run's gates were on (asked for, or always run by a workflow with no `gates` input): a green or accepted verdict
    /// without them is not held by a landing ([`record`]).
    pub gates: bool,
    /// The verdict.
    pub verdict: Verdict,
}

impl Row {
    /// A row with no run yet.
    pub fn new(app: &str, workflow: Option<&str>, verdict: Verdict) -> Row {
        Row {
            app: app.to_string(),
            workflow: workflow.map(str::to_string),
            run: None,
            reran: None,
            gates: false,
            verdict,
        }
    }

    /// The line printed for the app.
    pub fn line(&self) -> String {
        let run = self.run.map(|r| format!(" [run {r}]")).unwrap_or_default();
        let reran = self.reran.as_ref().map(|w| format!(" [reran once: {w}]")).unwrap_or_default();
        match &self.verdict {
            Verdict::Green => format!("{}: green{run}{reran}", self.app),
            Verdict::Red { job, error } => format!("{}: red: {job}: {error}{run}{reran}", self.app),
            Verdict::Accepted(why) => format!("{}: accepted: {why}{run}{reran}", self.app),
            Verdict::NotMeasured(why) | Verdict::PerhapsSent(why) => format!("{}: not measured: {why}{run}{reran}", self.app),
            Verdict::Skipped(why) => format!("{}: skipped: {why}", self.app),
        }
    }

    fn word(&self) -> &'static str {
        match self.verdict {
            Verdict::Green => "green",
            Verdict::Red { .. } => "red",
            Verdict::Accepted(_) => "accepted",
            Verdict::NotMeasured(_) | Verdict::PerhapsSent(_) => "not measured",
            Verdict::Skipped(_) => "skipped",
        }
    }
}

/// The exit of the answer: 5 when an app is red, else 8 when a run may have been sent that nobody has seen, else 6 when one is not measured,
/// else 0 (green, accepted and skipped pass).
pub fn exit_of(rows: &[Row]) -> Exit {
    if rows.iter().any(|r| matches!(r.verdict, Verdict::Red { .. })) {
        Exit::Findings
    } else if rows.iter().any(|r| matches!(r.verdict, Verdict::PerhapsSent(_))) {
        Exit::PerhapsDone
    } else if rows.iter().any(|r| matches!(r.verdict, Verdict::NotMeasured(_))) {
        Exit::NotMeasured
    } else {
        Exit::Ok
    }
}

/// How a wait for a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waited {
    /// The run finished (green or not: [`Ports::read`] says which).
    Finished,
    /// It did not finish within `--max` or the look failed: the last thing seen.
    Unfinished(String),
}

/// The inputs a dispatch of `t` sends: `gates` where the workflow declares it, and `bundles=true` wherever it declares that (Debrief's
/// plan builds the installers only for a manual run with `bundles: true`; run 9840 was sent without it and every bundle job skipped).
pub fn dispatch_inputs(t: &Target, gates: bool) -> Vec<(String, String)> {
    let mut inputs = Vec::new();
    if t.takes_gates {
        inputs.push(("gates".to_string(), gates.to_string()));
    }
    if t.takes_bundles {
        inputs.push(("bundles".to_string(), "true".to_string()));
    }
    inputs
}

/// What [`execute`] needs from the world: the real ones are in `real.rs`, a test's are a script.
pub trait Ports {
    /// Dispatches `t` on `git_ref` (with `gates` when it takes them): the token its run is found by.
    fn dispatch(&mut self, t: &Target, git_ref: &str, gates: bool) -> Posted;
    /// Looks for the runs of these dispatches. With [`Enough::All`] it gives back after a few minutes what it has by then; with
    /// [`Enough::One`] it goes on until one is found or `--max` is over.
    fn find(&mut self, wanted: &[Token], enough: Enough) -> Result<FoundRuns, String>;
    /// Waits for `run` to finish, for at most `within` (what is left of the one `--max` of the whole wait phase).
    fn wait(&mut self, run: u64, within: std::time::Duration) -> Waited;
    /// Time since the command started, on a monotonic clock ([`execute`] sets the one deadline of the wait phase from it; a test's is
    /// scripted, ER-12).
    fn elapsed(&mut self) -> std::time::Duration;
    /// Reads the finished run.
    fn read(&mut self, run: u64) -> Result<RunRead, String>;
    /// Reruns `run` (after attempt `after_attempt`) and returns once the next attempt has started: the job `job` alone (Gitea's per-job
    /// rerun, which also reruns the jobs that need it and starts the next attempt, user decision 388), or every failed job (`None`).
    fn rerun_failed(&mut self, run: u64, after_attempt: u64, job: Option<u64>) -> Result<(), String>;
    /// `t`'s run `run` was dispatched (its gates on or off): the real ports add it to the tip's running record, so a landing can read its
    /// result from the server if this command is stopped before it records ([`record::dispatched`], user decision 738).
    fn sent(&mut self, _t: &Target, _run: u64, _gates: bool) {}
}

/// Runs the targets at once (user decision 381): every target is dispatched first, in the declared order (`last`: Pitcrew); then their runs
/// are looked for together, and each one found is waited on, read, and rerun at most once for an infra fault. The runs of one throwaway ref are one
/// integration branch's CI (ER-24): the dispatcher waits for no run on a runner (decision 783), so a later dispatch never waits for an
/// earlier app's run. The slowest app, not the sum, sets the time. Rows keep the targets' order.
///
/// `max` is ONE deadline for the whole command (least astonishment): each wait gets only what is left, and a run reached after the deadline
/// is `not measured` without another wait. Stalled runs end at `max`, never at apps x `max`. A run that the server never lists holds up no
/// other: it is looked for again when the ones that were found are done.
#[allow(clippy::too_many_arguments)]
pub fn execute(
    targets: &[Target],
    git_ref: &str,
    gates: bool,
    max: std::time::Duration,
    ports: &mut dyn Ports,
    register: &Register,
    log: &mut dyn Write,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut missing: Vec<(usize, Token)> = Vec::new();
    // Phase 1. per-item: one release run per reached app is the command's job.
    for t in targets {
        let mut row = Row::new(&t.app, Some(&t.workflow), Verdict::NotMeasured("not started".into()));
        row.gates = t.gates_on(gates);
        paddock_cli::note(log, &format!("rule54: {}: dispatching {} on {git_ref}", t.app, t.workflow));
        match ports.dispatch(t, git_ref, gates && t.takes_gates) {
            Posted::Sent(token) => missing.push((rows.len(), token)),
            Posted::Busy(why) => row.verdict = Verdict::NotMeasured(format!("not dispatched: {why}")),
            Posted::Refused { why, .. } => row.verdict = Verdict::NotMeasured(format!("not dispatched: {why}")),
        }
        rows.push(row);
    }
    // Phase 2: the runs that were found, then again what is still missing.
    let mut enough = Enough::All;
    let mut seen = "no time was left to look for it".to_string();
    // clock: matter — the longest that a person gave (`--max`); a run that is not found by then is "not measured"
    while !missing.is_empty() && ports.elapsed() < max {
        let wanted: Vec<Token> = missing.iter().map(|(_, token)| token.clone()).collect();
        let found = match ports.find(&wanted, enough) {
            Ok(found) => found,
            Err(why) => {
                seen = why;
                break;
            }
        };
        seen = "no run showed it".into();
        let mut runs = Vec::new();
        missing.retain(|(at, token)| match found.get(&token.id) {
            None => true,
            Some(Ok(run)) => {
                runs.push((*at, *run));
                false
            }
            Some(Err(why)) => {
                rows[*at].verdict = lost(token, why);
                false
            }
        });
        for (at, run) in &runs {
            let (row, t) = (&mut rows[*at], &targets[*at]);
            row.run = Some(*run);
            paddock_cli::note(log, &format!("rule54: {}: run {run}", t.app));
            ports.sent(t, *run, row.gates);
        }
        let none = runs.is_empty();
        for (at, _) in runs {
            wait_and_judge(&mut rows[at], &targets[at], gates, max, ports, register, log);
        }
        // Where the answer to the dispatch got lost there may be no run: some minutes are enough for those.
        enough = match missing.iter().all(|(_, token)| token.doubt.is_some()) {
            true if none => break,
            true => Enough::All,
            false => Enough::One,
        };
    }
    for (at, token) in &missing {
        rows[*at].verdict = lost(token, &seen);
    }
    for row in rows.iter().filter(|r| r.run.is_none()) {
        paddock_cli::note(log, &format!("rule54: {}", row.line()));
    }
    rows
}

fn lost(token: &Token, why: &str) -> Verdict {
    Verdict::PerhapsSent(format!("{}; do not dispatch it again", token.lost(why)))
}

/// Waits for the run of `row` through its handle (ER-51), reads it, and reruns it at most once for an infra fault. `max` is the command's.
fn wait_and_judge(
    row: &mut Row,
    t: &Target,
    gates: bool,
    max: std::time::Duration,
    ports: &mut dyn Ports,
    register: &Register,
    log: &mut dyn Write,
) {
    let Some(run) = row.run else { return };
    let mut rerun_done = false;
    row.verdict = loop {
        let left = max.saturating_sub(ports.elapsed());
        if left.is_zero() {
            break Verdict::NotMeasured(format!(
                "run {run} did not finish within --max {} (one deadline for every run)",
                crate::wait::fmt_duration(max)
            ));
        }
        if let Waited::Unfinished(last) = ports.wait(run, left) {
            break Verdict::NotMeasured(format!("run {run} did not finish: {last}"));
        }
        let read = match ports.read(run) {
            Ok(r) => r,
            Err(e) => break Verdict::NotMeasured(format!("run {run} could not be read: {e}")),
        };
        let verdict = judge(&read, t, gates, register);
        if matches!(verdict, Verdict::Red { .. }) && !rerun_done && infra_only(&read, &t.app, register) {
            rerun_done = true;
            let why = read
                .failed
                .iter()
                .find_map(|j| j.fault.is_infra().then(|| j.fault.to_string()))
                .unwrap_or_default();
            // A state mismatch (user decision 388) or a lost runner (393) on the run's one failed job: that job alone is rerun; any
            // other infra fault reruns the run's failed jobs, all of them infra.
            let alone = match read.failed.as_slice() {
                [j] if j.fault.reruns_alone() => Some(j.id),
                _ => None,
            };
            let what = alone.map_or_else(|| "its failed jobs".to_string(), |id| format!("job {id} alone"));
            paddock_cli::note(
                log,
                &format!(
                    "rule54: {}: run {run} failed only on an infra fault ({why}); rerunning {what} once",
                    t.app
                ),
            );
            if let Err(e) = ports.rerun_failed(run, read.attempt, alone) {
                break Verdict::NotMeasured(format!(
                    "run {run} hit an infra fault ({why}) and the rerun could not be started: {e}"
                ));
            }
            row.reran = Some(why);
            continue;
        }
        break verdict;
    };
    paddock_cli::note(log, &format!("rule54: {}", row.line()));
}

// ---- what a landing asks ----

/// The earlier tips of the branch whose records a landing may reuse for an app (user decision 305), and the planner between two commits.
pub struct History<'a> {
    /// Earlier commits of the branch that have a record, nearest first.
    pub earlier: Vec<String>,
    /// The apps whose tests ran green in the tip's counting `ci.yml` run (user decision 382): a pass of one of them with the gates off
    /// holds, because its tests are that run's. Empty when the run is unknown or tested none of them.
    pub tested: BTreeSet<String>,
    /// `plan(from, to)`: the planner's answer for `from..to`.
    pub between: &'a dyn Fn(&str, &str) -> Result<Value, String>,
    /// Whether a process still runs (pid and start time, rule 53): the owner of the tip's running record.
    pub presence: &'a dyn Fn(paddock_proc::ProcessId) -> paddock_proc::Presence,
    /// `finished(target, run, gates)`: the server's result of a run the stopped command dispatched, judged as the command would
    /// ([`judge`]); a run not finished yet is not measured.
    pub finished: &'a dyn Fn(&Target, u64, bool) -> record::Entry,
}

/// Whether the change from `earlier` to the tip reaches nothing of `app`, so `earlier`'s pass for it still holds. Conservative: a plan
/// that could not run, that runs everything (`all`), that says shared crates changed (`crates`) or that names the app is a no.
pub fn untouched_since(plan: &Result<Value, String>, app: &str) -> bool {
    match plan {
        Ok(p) => {
            p["all"] != Value::Bool(true)
                && p["crates"] != Value::Bool(true)
                && !p["apps"].as_array().into_iter().flatten().any(|a| a.as_str() == Some(app))
        }
        // conformance: dropped-error — a no: the app is then built again
        Err(_) => false,
    }
}

/// Rule 54's answer for a tip, for `ci landing-held`: whether it applies (the planner reaches an app that has a release workflow),
/// and if so what the recorded run says ([`record`]). `plan` is the planner's answer for `base..tip`, `Err` when it could not run (not
/// held: nothing is assumed, ER-33). An app the tip's own record does not hold is looked for in the branch's earlier records
/// ([`History`]): the nearest pass of it counts when nothing since reaches that app ([`untouched_since`]).
pub fn landing_state_with(
    state: &std::path::Path,
    tip: &str,
    releases: &Releases,
    plan: Result<Value, String>,
    history: &History<'_>,
) -> record::Rule54State {
    use record::Rule54State;
    let plan = match plan {
        Ok(p) => p,
        Err(e) => return Rule54State::NotHeld(format!("rule 54: the planner could not say whether it applies ({e})")),
    };
    let release = &releases.workflows;
    let (reached, left_out) = releases.split(reached_apps(&plan, releases));
    for (app, why) in left_out {
        eprintln!("rule54: {app}: skipped: {why}");
    }
    let required: BTreeSet<String> = reached.into_iter().filter(|a| release.contains_key(a)).collect();
    if required.is_empty() {
        return Rule54State::NotApplicable;
    }
    let run_file = record::running(state, tip);
    let running = run_file.as_ref().is_some_and(|r| r.going(history.presence));
    let mut all = match record::entries(state, tip) {
        Ok(e) => e.unwrap_or_default(),
        Err(e) => return Rule54State::NotHeld(e),
    };
    // A running record whose owner is proven gone (a stopped `ci rule54`, user decision 738) is not a run still going: the runs it dispatched
    // are read from the server, each for an app its finished record does not settle yet. The file itself is left as it is.
    let stopped = run_file.filter(|_| !running);
    for (app, run, gates) in stopped.iter().flat_map(|r| r.runs.iter()) {
        if all.get(app).is_some_and(|e| e.holds() || e.verdict == "red") {
            continue;
        }
        if let Some(t) = release.get(app) {
            all.insert(app.clone(), (history.finished)(t, *run, *gates));
        }
    }
    // An installer-only run (gates off) of an app the counting run tested lacks nothing: its tests are that run's (decision 382).
    for entry in all.iter_mut().filter(|(a, _)| history.tested.contains(*a)).map(|(_, e)| e) {
        if matches!(entry.verdict.as_str(), "green" | "accepted") {
            entry.gates = true;
        }
    }
    let mut between: BTreeMap<&str, Result<Value, String>> = BTreeMap::new();
    for app in &required {
        if all.get(app).is_some_and(|e| e.holds() || e.verdict == "red") {
            continue;
        }
        for earlier in &history.earlier {
            let not_used = format!("the rule 54 record of the earlier tip {} is not used", crate::git::short(earlier));
            let Some(Some(old)) = crate::log_text::or_warn(record::entries(state, earlier), &not_used) else {
                continue;
            };
            let Some(entry) = old.get(app).filter(|e| e.holds()) else {
                continue;
            };
            let plan = between.entry(earlier.as_str()).or_insert_with(|| (history.between)(earlier, tip));
            if untouched_since(plan, app) {
                all.insert(app.clone(), entry.clone());
            }
            // The nearest pass decides: an older one has a longer way to the tip.
            break;
        }
    }
    if all.is_empty() && !running {
        let stopped = if stopped.is_some() {
            " (a `ci rule54` run on it was stopped before it dispatched anything)"
        } else {
            ""
        };
        return Rule54State::NotHeld(format!(
            "rule 54 applies and no run of it is recorded for {tip}{stopped}: run `./dev ci rule54 --train <branch>` on it"
        ));
    }
    record::judge(&all, &required, running, tip)
}

/// The earlier first-parent commits of the branch (`origin/main..tip`, at most [`MAX_HISTORY`]) that have a record, nearest first.
fn earlier_tips(root: &std::path::Path, state: &std::path::Path, tip: &str) -> Vec<String> {
    let git = crate::git::Git::new(root);
    let range = format!("origin/main..{tip}");
    let log = git.text(&["rev-list", "--first-parent", &format!("--max-count={MAX_HISTORY}"), &range]);
    let Some(log) = crate::log_text::or_warn(log, "the earlier tips are not known, so none of their rule 54 records is used") else {
        return Vec::new();
    };
    log.lines()
        .map(str::trim)
        // A record that cannot be looked at is not used: the apps are built again.
        .filter(|c| *c != tip && matches!(there(record::path(state, c).metadata()), There::Yes(m) if m.is_file()))
        .map(str::to_string)
        .collect()
}

/// How many first-parent commits of the branch [`earlier_tips`] looks at.
pub const MAX_HISTORY: usize = 200;

/// [`landing_state_with`] for the checkout at `root`: the planner is run for `origin/main..tip`, the workflows are read at `tip`, and
/// the record read from the state folder. `tested` are the apps the tip's counting `ci.yml` run tested ([`History::tested`]).
pub fn landing_state(server: &str, repo: &str, root: &std::path::Path, tip: &str, tested: &BTreeSet<String>) -> record::Rule54State {
    let git = crate::git::Git::new(root);
    let releases = match releases_in_phase(&AtRev {
        git: &git,
        rev: tip.to_string(),
    }) {
        Ok(r) => r,
        Err(e) => return record::Rule54State::NotHeld(format!("rule 54: the release workflows could not be read ({e})")),
    };
    let plan = crate::ci_runs::tool_clone::run_planner(root, "origin/main", tip);
    let state = crate::git::state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), root);
    let between = |from: &str, to: &str| crate::ci_runs::tool_clone::run_planner(root, from, to);
    let register = Register::read(&AtRev {
        git: &git,
        rev: tip.to_string(),
    });
    let finished = |t: &Target, run: u64, gates: bool| real::finished(server, repo, register.as_ref(), t, run, gates);
    let history = History {
        earlier: earlier_tips(root, &state, tip),
        tested: tested.clone(),
        between: &between,
        presence: &paddock_proc::ProcessId::presence,
        finished: &finished,
    };
    landing_state_with(&state, tip, &releases, plan, &history)
}

// ---- the command ----

/// Arguments of `ci rule54`.
#[derive(Args)]
pub struct Rule54Args {
    /// The branch that lands: a branch or ref whose tip is what is built (it must be on origin; the throwaway is made on top of it, and the record
    /// is keyed by that tip). A branch that is not landing yet runs one `ci.yml` trial instead: `./dev ci dispatch ci.yml --trial <branch> --onto origin/main --max 2h`.
    #[arg(long, value_name = "REF")]
    train: String,
    /// Only these apps (comma separated), instead of the apps the planner says the branch reaches.
    #[arg(long, value_name = "APPS", value_delimiter = ',', conflicts_with = "all")]
    apps: Vec<String>,
    /// Every app that has a release workflow.
    #[arg(long)]
    all: bool,
    /// Dispatch with `gates=false` (rule 54 (a3): only for an app whose tests a full `ci.yml` run of that exact commit runs: an active one,
    /// a phase app (the demos, decision 509) or one the counting run tested (decision 382); otherwise it is refused). Default: gates off for
    /// the demos, at once and beside the counting run, and for the apps that run has tested; on for the others, an active product too.
    #[arg(long, conflicts_with = "gates")]
    no_gates: bool,
    /// Dispatch with the gates on although the counting `ci.yml` run of the tip tested every app (the default is gates off then, user
    /// decision 382).
    #[arg(long)]
    gates: bool,
    /// The longest each wait takes (for a busy runner, and for each run to finish), for example 3h; default 3h. The wait always ends.
    #[arg(long, value_name = "DURATION", default_value = "3h")]
    max: String,
    /// Print the plan (apps, workflows, order, inputs, the throwaway ref) and dispatch nothing; pushes nothing.
    #[arg(long)]
    dry_run: bool,
    /// The base the planner compares the branch with.
    #[arg(long, default_value = "origin/main")]
    base: String,
    /// The scratch folder of the tool's own clone, instead of `paddock.trialDir`, PADDOCK_TRIAL_DIR or `<dev-targets>/trials`.
    #[arg(long, value_name = "DIR")]
    trial_dir: Option<PathBuf>,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = super::SERVER)]
    server: String,
    /// The checkout (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

/// The ref name of the throwaway of a tip and an app set: one per tip sha and per set of apps, so a branch that moved gets a new
/// one, a run of other apps never moves the ref of an earlier one, and an old one is never reused.
pub fn throwaway_ref(train: &str, tip: &str, apps: &[String]) -> String {
    let name = train.strip_prefix("origin/").unwrap_or(train);
    let name = name.strip_prefix("refs/heads/").unwrap_or(name);
    let slug = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_ascii_alphanumeric() || "_-".contains(c) { c } else { '-' })
            .collect()
    };
    let mut set: Vec<&str> = apps.iter().map(String::as_str).collect();
    set.sort_unstable();
    set.dedup();
    let set = set.iter().map(|a| slug(a)).collect::<Vec<_>>().join("_");
    format!(
        "{}{}-{}-{set}",
        super::dispatch::RULE54_PREFIX,
        slug(name).trim_matches('-'),
        tip.get(..9).unwrap_or(tip)
    )
}

/// A wrong call with no better next step than the help. One that has a step of its own is a plain [`CliError::usage`]: the first hint stays.
fn usage(msg: impl Into<String>) -> CliError {
    CliError::usage(msg).with_hint("Run `./dev ci rule54 --help`.")
}

/// The commit `train` names: for `origin/<branch>` the branch is fetched from origin first (that one ref, prompts off), so a
/// stale remote-tracking ref never names an old tip (2026-12-18: `--dry-run` printed c33636d35 for a branch already at b1ff00c316);
/// any other ref is read as the checkout at `root` has it.
pub fn tip_of(root: &std::path::Path, train: &str) -> Result<String, String> {
    if let Some(branch) = train.strip_prefix("origin/") {
        let spec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
        let make = || {
            let mut cmd = crate::git_env::git();
            cmd.arg("-C")
                .arg(root)
                .args(["fetch", "--quiet", "--no-tags", "origin", &spec])
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("GCM_INTERACTIVE", "never");
            cmd
        };
        let out = crate::git_env::run(make, None, paddock_proc::Limits::hang_guarded(), &|_| {})
            .map_err(|e| format!("git fetch of {branch} could not run: {e}"))?;
        if !out.success() {
            return Err(format!("git fetch origin {branch} failed: {}", out.stderr().shown().trim()));
        }
    }
    crate::git::Git::new(root).known_commit(train)
}

/// The plan of one run: what would be dispatched, in order.
fn plan_text(train: &str, tip: &str, git_ref: &str, targets: &[Target], skipped: &[(String, String)], gates: bool) -> String {
    let mut out = format!("rule 54 for {train} ({}): throwaway ref {git_ref}\n", tip.get(..9).unwrap_or(tip));
    for (i, t) in targets.iter().enumerate() {
        let inputs = dispatch_inputs(t, gates);
        let gate = if inputs.is_empty() {
            " (no inputs)".to_string()
        } else {
            inputs.iter().map(|(k, v)| format!(" {k}={v}")).collect::<String>()
        };
        out.push_str(&format!("  {}. {}: {}{gate}\n", i + 1, t.app, t.workflow));
    }
    for (app, why) in skipped {
        out.push_str(&format!("  -  {app}: skipped: {why}\n"));
    }
    out
}

/// The apps `--no-gates` may not be used for: the ones neither `active` (the tip's `docs/ci-active-apps.toml`) nor `tested` (the apps
/// the tip's counting `ci.yml` run tested, user decision 382, the same set [`gates_on`] reads), because no `ci.yml` run of the tip runs
/// their gates (rule 54 (a3)). The one place that judges it; the command never unions the sets itself.
pub fn no_gates_refused(targets: &[Target], active: &BTreeSet<String>, tested: &BTreeSet<String>) -> Vec<String> {
    targets
        .iter()
        .filter(|t| !active.contains(&t.app) && !tested.contains(&t.app))
        .map(|t| t.app.clone())
        .collect()
}

/// The apps whose release run goes bundles-only by default: the ones the tip's counting `ci.yml` run `tested` (decision 382) and, while
/// the register's phase is set, its apps (the demos, legs of every landing run), which may start beside that run (user decision 509). A
/// product is not added for being active: it keeps its gates until that run has tested it. `landing-held` still needs the run green with
/// the app in its scope (ER-49), so a demo it did not test leaves the landing not held, never landed untested.
pub fn landing_tested(tested: &BTreeSet<String>, register: &Register) -> BTreeSet<String> {
    let mut out = tested.clone();
    if let Some(p) = &register.phase {
        out.extend(p.apps.iter().cloned());
    }
    out
}

/// Whether the run dispatches with the gates on (user decision 382): `--gates` forces them on, `--no-gates` off; by default they are on
/// unless every target's tests already ran in the tip's counting `ci.yml` run (`tested`), when only the installers need building.
pub fn gates_on(targets: &[Target], tested: &BTreeSet<String>, force_gates: bool, no_gates: bool) -> bool {
    if force_gates {
        return true;
    }
    if no_gates {
        return false;
    }
    targets.is_empty() || !targets.iter().all(|t| tested.contains(&t.app))
}

/// The JSON of an answer (`--json`, dry run or real): the one shape both build, so a real run says each app's `verdict` as a dry run does.
#[allow(clippy::too_many_arguments)]
pub fn result_data(
    train: &str,
    tip: &str,
    git_ref: &str,
    pushed: Option<&str>,
    gates: bool,
    dry_run: bool,
    rows: &[Row],
    policy: &str,
) -> Value {
    json!({
        "train": train, "tip": tip, "throwaway": {"ref": git_ref, "sha": pushed},
        "gates": gates, "dryRun": dry_run,
        "apps": rows.iter().map(|r| json!({
            "app": r.app, "workflow": r.workflow, "run": r.run, "verdict": r.word(), "line": r.line(), "reran": r.reran,
        })).collect::<Vec<_>>(),
        "policy": policy,
    })
}

/// Refuses the commit of a measurement branch that `train` names in another way (`HEAD` in its worktree, a commit): one that a measurement
/// branch holds, here or on origin as fetched last, and no other branch on origin does. A branch that only measures a pushed commit takes
/// nothing out of it, so it holds no release run up. What the tool pushed itself for such a commit (a trial, a throwaway) is no other branch.
fn refuse_proof(git: &crate::git::Git<'_>, train: &str, tip: &str) -> Result<(), CliError> {
    let held = git
        .text(&[
            "for-each-ref",
            "--format=%(refname)",
            &format!("--contains={tip}"),
            crate::trailers::MEASURE_PREFIX,
            "refs/remotes/origin/",
        ])
        .map_err(|why| {
            CliError::new(
                Exit::NotMeasured,
                format!(
                    "::error::rule54: not dispatched: which branches hold {tip} is not known, so it may be a measurement branch's: {why}"
                ),
            )
            .with_hint("Repair what git names, then run it again.")
        })?;
    let (proofs, others): (Vec<&str>, Vec<&str>) = held
        .lines()
        .filter(|r| !r.starts_with("refs/remotes/origin/throwaway/"))
        .partition(|r| crate::trailers::measurement_refusal(r).is_some());
    let Some(proof) = proofs.first().filter(|_| others.is_empty()) else {
        return Ok(());
    };
    Err(CliError::usage(format!(
        "not dispatched: {train} is the commit {tip} of the measurement branch {proof}, and no other branch on origin has it: a guard may be \
         taken out in it, and the release runs go to macOS too, the user's own Mac."
    ))
    .with_hint("Push the work without the change under the item's own branch name, and give --train origin/<that branch>."))
}

/// The checkout that `--root` names, else the one the command runs in (`here`).
fn checkout_of(named: Option<PathBuf>, here: Option<PathBuf>) -> Result<PathBuf, CliError> {
    named
        .or(here)
        .ok_or_else(|| CliError::usage("not inside a repository checkout.").with_hint("Pass --root <checkout>."))
}

/// `ci rule54`.
pub fn command(a: &Rule54Args) -> Result<Report, CliError> {
    // Its release runs go to the macOS runner too, the user's own Mac, and under a name that no longer says what the branch is.
    if let Some(why) = crate::trailers::measurement_refusal(&a.train) {
        return Err(usage(format!("not dispatched: {why}")));
    }
    let root = checkout_of(a.root.clone(), super::root_here())?;
    let max = super::dispatch::max_of(&a.max).map_err(usage)?;
    let git = crate::git::Git::new(&root);
    let tip = tip_of(&root, &a.train).map_err(|e| {
        CliError::failure(format!("the tip of the branch {} cannot be read: {e}", a.train))
            .with_hint("Push the branch to origin, or give a ref of this checkout; nothing was dispatched.")
    })?;
    refuse_proof(&git, &a.train, &tip)?;
    eprintln!("rule54: the branch {} is at {tip}", a.train);
    // Everything the judgement rests on is read at the tip, never from the working checkout.
    let src = AtRev {
        git: &git,
        rev: tip.clone(),
    };
    let register = Register::read(&src).map_err(|e| CliError::failure(e).with_hint("Restore docs/ci-rule54.toml."))?;
    let releases = releases(&src).map_err(CliError::failure)?;
    let release = &releases.workflows;
    let active = active_apps(&src).map_err(CliError::failure)?;
    // An explicit `--apps` list is asked for by name (the full rule 54 a product tag needs, decision 431); the planner's reach and `--all`
    // are what a landing asks, which the phase narrows.
    let explicit = !a.apps.is_empty() && !a.all;
    let reached: BTreeSet<String> = if a.all {
        releases.all()
    } else if explicit {
        a.apps.iter().cloned().collect()
    } else {
        let plan = crate::ci_runs::tool_clone::run_planner(&root, &a.base, &tip).map_err(|e| {
            CliError::new(
                Exit::NotMeasured,
                format!("::error::rule54: the planner could not say which apps the branch reaches: {e}"),
            )
            .with_hint("Fix the cause the planner printed, or name the apps with --apps; nothing was dispatched.")
        })?;
        reached_apps(&plan, &releases)
    };
    let known = src.apps().map_err(CliError::failure)?;
    if let Some(bad) = reached.iter().find(|app| !known.contains(app)) {
        return Err(usage(format!("{bad} is not an app (no apps/{bad}/paddock.ci.json).")));
    }
    let (reached, left_out) = releases.split(reached);
    let (reached, phased_out) = if explicit {
        (reached, Vec::new())
    } else {
        register.in_phase(&reached)
    };
    let (targets, mut skipped) = select(&reached, release, &register);
    skipped.extend(left_out);
    skipped.extend(phased_out);
    // The apps the tip's counting `ci.yml` run tested (read only when it could change the answer): their gates are that run's.
    let tested = if a.gates {
        BTreeSet::new()
    } else {
        super::landing_verdict(super::SERVER, crate::ci_server::REPO, "ci.yml", &tip, &root)
            .counting_run()
            .map(|run| super::tested_apps(super::SERVER, crate::ci_server::REPO, "ci.yml", run))
            .unwrap_or_default()
    };
    // Decision 509: the demos go bundles-only without waiting for the counting run.
    let tested = landing_tested(&tested, &register);
    if a.no_gates {
        let inactive = no_gates_refused(&targets, &active, &tested);
        if !inactive.is_empty() {
            return Err(CliError::usage(format!(
                "--no-gates is refused for {}: not active in {} at the tip, not a phase app and not tested by the counting run, so no ci.yml run of it runs their gates (rule 54 (a3)).",
                inactive.join(", "),
                crate::active_apps::FILE
            ))
            .with_hint("Run it with the gates on (the default)."));
        }
    }
    let apps: Vec<String> = targets.iter().map(|t| t.app.clone()).collect();
    let git_ref = throwaway_ref(&a.train, &tip, &apps);
    let gates = gates_on(&targets, &tested, a.gates, a.no_gates);
    let plan = plan_text(&a.train, &tip, &git_ref, &targets, &skipped, gates);
    let data = |rows: &[Row], pushed: Option<&str>| result_data(&a.train, &tip, &git_ref, pushed, gates, a.dry_run, rows, &register.policy);
    let skipped_rows: Vec<Row> = skipped
        .iter()
        .map(|(app, why)| Row::new(app, None, Verdict::Skipped(why.clone())))
        .collect();
    if a.dry_run {
        let planned: Vec<Row> = targets
            .iter()
            .map(|t| {
                Row::new(
                    &t.app,
                    Some(&t.workflow),
                    Verdict::NotMeasured("dry run: nothing was dispatched".into()),
                )
            })
            .chain(skipped_rows)
            .collect();
        let mut d = data(&planned, None);
        d["plan"] = json!(plan);
        return Ok(Report::new(d, format!("{plan}dry run: nothing was pushed or dispatched")));
    }
    if targets.is_empty() {
        let rows = skipped_rows;
        let text = format!("{plan}no app of the branch has a release workflow to dispatch");
        return Ok(Report::new(data(&rows, None), text).with_exit(Exit::Ok));
    }
    real::run(a, &root, &tip, &git_ref, &targets, gates, max, &register, skipped_rows, &plan)
}
