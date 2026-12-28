//! The record of a rule 54 run for `./dev ci landing-held` (user decision 271), in the repository's state folder
//! ([`crate::pre_push::train_split`] keeps the slow-row record the same way), so a landing reads both beside the CI verdict:
//!
//! - `<state>/rule54/<train tip sha>.json`: one record per tip, **merged per app**: each app's last finished verdict, run and whether
//!   its gates were on. A later run of other apps (`--apps`) adds to it and never replaces what it holds (user decision 305).
//! - `<state>/rule54/<sha>.running.json`: a run has begun and not ended. It is a file of its own, so a run that starts never overwrites a
//!   finished record. It names its owner (pid and start time, rule 53) and each run it dispatched. A run that dies leaves it behind: while
//!   its owner runs (or cannot be looked at) it is read as running, never as a pass; once its owner is proven gone it is read as stopped,
//!   and a landing reads the dispatched runs' own results from the server (user decision 738). It is never deleted by a reader.
//! - `<state>/rule54/<sha>.lock`: the one lock of the tip, held for the whole run ([`lock`], ER-51): two runs on one tip would write one
//!   record and push one throwaway.
//!
//! A record that is missing, that does not cover an app the train reaches, that holds a not-measured app, or whose green or accepted app ran
//! with its gates off is "not held" (ER-33), never a pass.

use super::Row;
use paddock_env::{There, there};
use paddock_proc::{Presence, ProcessId, StartTime};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::{Path, PathBuf};

/// What rule 54 says about a train tip, for the landing check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule54State {
    /// The train reaches no app with a release workflow: rule 54 asks nothing of it.
    NotApplicable,
    /// Every reached app is green or accepted (a skipped one has nothing to build).
    Green,
    /// An app is red (its name).
    Failed(Vec<String>),
    /// Nothing is held: no record, a run still going, an app not covered or not measured, gates off (why).
    NotHeld(String),
}

/// One app's last finished verdict in a record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// `green`, `accepted`, `red`, `not measured` or `skipped`.
    pub verdict: String,
    /// The run it was read from.
    pub run: Option<u64>,
    /// Whether the gates were on for that run.
    pub gates: bool,
}

impl Entry {
    /// Whether it is a pass a landing may hold: green or accepted, with the gates on.
    pub fn holds(&self) -> bool {
        matches!(self.verdict.as_str(), "green" | "accepted") && self.gates
    }
}

/// `<state>/rule54/<sha>.json`.
pub fn path(state: &Path, sha: &str) -> PathBuf {
    state.join("rule54").join(format!("{sha}.json"))
}

/// `<state>/rule54/<sha>.running.json`.
pub fn running_path(state: &Path, sha: &str) -> PathBuf {
    state.join("rule54").join(format!("{sha}.running.json"))
}

fn lock_path(state: &Path, sha: &str) -> PathBuf {
    state.join("rule54").join(format!("{sha}.lock"))
}

/// A write to `p`, whole or not at all: `paddock_env::write_atomic` (a temporary name of its own per write, then a rename; C169).
fn write(p: &Path, value: &Value) -> Result<(), String> {
    paddock_env::write_atomic(p, value.to_string().as_bytes(), false).map_err(|e| format!("{}: {e}", p.display()))
}

/// The lock of tip `sha`, held while this value lives.
#[derive(Debug)]
pub struct Held {
    _lock: paddock_env::held_lock::HeldLock,
}

/// Takes the lock of tip `sha` without waiting: a second run on the same tip is refused at once, naming the lock.
pub fn lock(state: &Path, sha: &str) -> Result<Held, String> {
    let p = lock_path(state, sha);
    let dir = p.parent().ok_or_else(|| format!("{} has no folder", p.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&p)
        .map_err(|e| format!("{}: {e}", p.display()))?;
    match paddock_env::held_lock::HeldLock::try_lock(file, paddock_env::held_lock::Mode::Exclusive) {
        Ok(Some(lock)) => Ok(Held { _lock: lock }),
        Ok(None) => Err(format!(
            "another `ci rule54` run holds the lock of {sha} ({}): wait for it to end; two runs on one tip would write one record and one throwaway",
            p.display()
        )),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// A run on `sha` for `apps` has begun, owned by this process: the running file says so until [`finish`] removes it. The finished record
/// is not touched.
pub fn start(state: &Path, sha: &str, apps: &[String]) -> Result<(), String> {
    let me = ProcessId::of(std::process::id())
        .ok_or("this process's start time cannot be read, so its rule 54 run could not be told from a stopped one")?;
    start_owned(state, sha, apps, me)
}

/// [`start`] with the owner given (tests name a gone one).
pub fn start_owned(state: &Path, sha: &str, apps: &[String], owner: ProcessId) -> Result<(), String> {
    write(
        &running_path(state, sha),
        &json!({ "sha": sha, "apps": apps, "owner": { "pid": owner.pid(), "start": owner.started().as_micros() }, "runs": {} }),
    )
}

/// The running run of `sha` dispatched `run` for `app` (gates on or off): added to the running file, so a landing can read that run's
/// result from the server when the owner is gone. Called by the run that holds the tip's [`lock`], its one writer.
pub fn dispatched(state: &Path, sha: &str, app: &str, run: u64, gates: bool) -> Result<(), String> {
    let p = running_path(state, sha);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
    if !v["runs"].is_object() {
        v["runs"] = json!({});
    }
    v["runs"][app] = json!({ "run": run, "gates": gates });
    write(&p, &v)
}

/// What the running file of a tip says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    /// The process that runs it; `None` in a file of an older format (then it counts as running, never as stopped).
    pub owner: Option<ProcessId>,
    /// Each dispatched run: app, run id, gates on.
    pub runs: Vec<(String, u64, bool)>,
}

impl Running {
    /// Whether the run is still going: its owner is not proven gone (rule 53: pid and start time; a process that cannot be looked at
    /// counts as running).
    pub fn going(&self, presence: &dyn Fn(ProcessId) -> Presence) -> bool {
        self.owner.is_none_or(|id| presence(id) != Presence::Gone)
    }
}

/// The running file of `sha`, if there is one (`Some` with no owner and no runs when it cannot be read: it counts as running).
pub fn running(state: &Path, sha: &str) -> Option<Running> {
    let path = running_path(state, sha);
    let said = match there(std::fs::read_to_string(&path)) {
        There::Yes(text) => serde_json::from_str(&text).map_err(|e| e.to_string()),
        There::No => return None,
        There::NotKnown(e) => Err(e.to_string()),
    };
    let not_known = format!(
        "what the `ci rule54` run in {} does is not known, so it counts as running",
        path.display()
    );
    let v: Value = crate::log_text::or_warn(said, &not_known).unwrap_or(Value::Null);
    let owner = match (v["owner"]["pid"].as_u64(), v["owner"]["start"].as_u64()) {
        (Some(pid), Some(start)) => u32::try_from(pid)
            .ok()
            .map(|pid| ProcessId::new(pid, StartTime::from_micros(start))),
        _ => None,
    };
    let runs = v["runs"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(app, r)| Some((app.clone(), r["run"].as_u64()?, r["gates"].as_bool().unwrap_or(false))))
        .collect();
    Some(Running { owner, runs })
}

fn entries_of(text: &str, sha: &str) -> Result<BTreeMap<String, Entry>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("the rule 54 record cannot be read ({e})"))?;
    if v["sha"].as_str() != Some(sha) {
        return Err(format!("the rule 54 record is for another commit than {sha}"));
    }
    let apps = v["apps"]
        .as_object()
        .ok_or("the rule 54 record has no per-app entries (it is of an older format): run `./dev ci rule54` again")?;
    Ok(apps
        .iter()
        .map(|(app, e)| {
            (
                app.clone(),
                Entry {
                    verdict: e["verdict"].as_str().unwrap_or("not measured").to_string(),
                    run: e["run"].as_u64(),
                    gates: e["gates"].as_bool().unwrap_or(false),
                },
            )
        })
        .collect())
}

/// The finished entries of tip `sha`: `Ok(None)` when it has no record, `Err` when its record cannot be read.
pub fn entries(state: &Path, sha: &str) -> Result<Option<BTreeMap<String, Entry>>, String> {
    match std::fs::read_to_string(path(state, sha)) {
        Ok(text) => entries_of(&text, sha).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path(state, sha).display())),
    }
}

/// The run has ended: each row's verdict is merged into the tip's record by app (an app the run did not cover keeps its entry), and the
/// running file is removed. An existing record that cannot be read is an error: it is never overwritten blind.
pub fn finish(state: &Path, sha: &str, rows: &[Row]) -> Result<(), String> {
    let mut all = entries(state, sha)?.unwrap_or_default();
    for r in rows {
        all.insert(
            r.app.clone(),
            Entry {
                verdict: r.word().to_string(),
                run: r.run,
                gates: r.gates,
            },
        );
    }
    let apps: serde_json::Map<String, Value> = all
        .iter()
        .map(|(app, e)| (app.clone(), json!({ "verdict": e.verdict, "run": e.run, "gates": e.gates })))
        .collect();
    write(&path(state, sha), &json!({ "sha": sha, "apps": apps }))?;
    match std::fs::remove_file(running_path(state, sha)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", running_path(state, sha).display())),
    }
}

/// Reads the record of `sha`; `required` are the apps with a release workflow that the train reaches (each must be in it).
pub fn read(state: &Path, sha: &str, required: &BTreeSet<String>) -> Rule54State {
    let running = running(state, sha).is_some_and(|r| r.going(&ProcessId::presence));
    match entries(state, sha) {
        Ok(Some(all)) => judge(&all, required, running, sha),
        Ok(None) if running => Rule54State::NotHeld(format!("the rule 54 run on {sha} has not finished (interrupted, or still going)")),
        Ok(None) => Rule54State::NotHeld(format!(
            "rule 54 applies and no run of it is recorded for {sha}: run `./dev ci rule54 --train <train>` on it"
        )),
        Err(e) => Rule54State::NotHeld(e),
    }
}

/// [`read`] over a record's text (no running file).
pub fn state_of(text: &str, sha: &str, required: &BTreeSet<String>) -> Rule54State {
    match entries_of(text, sha) {
        Ok(all) => judge(&all, required, false, sha),
        Err(e) => Rule54State::NotHeld(e),
    }
}

/// What `all` says about the apps `required`: red anywhere is [`Rule54State::Failed`]; otherwise every required app must hold (green or
/// accepted, gates on, or skipped), else not held with the reason.
pub fn judge(all: &BTreeMap<String, Entry>, required: &BTreeSet<String>, running: bool, sha: &str) -> Rule54State {
    let red: Vec<String> = all.iter().filter(|(_, e)| e.verdict == "red").map(|(a, _)| a.clone()).collect();
    if !red.is_empty() {
        return Rule54State::Failed(red);
    }
    let unmeasured: Vec<&str> = all
        .iter()
        .filter(|(_, e)| !matches!(e.verdict.as_str(), "green" | "accepted" | "skipped"))
        .map(|(a, _)| a.as_str())
        .collect();
    if !unmeasured.is_empty() {
        return Rule54State::NotHeld(format!("rule 54 did not measure: {}", unmeasured.join(", ")));
    }
    let no_gates: Vec<&str> = all
        .iter()
        .filter(|(_, e)| matches!(e.verdict.as_str(), "green" | "accepted") && !e.gates)
        .map(|(a, _)| a.as_str())
        .collect();
    if !no_gates.is_empty() {
        return Rule54State::NotHeld(format!(
            "the rule 54 run of {} had its gates off and the counting ci.yml run of this commit did not test them (not green yet, or no leg in its scope): wait for that run, or run rule 54 with --gates",
            no_gates.join(", ")
        ));
    }
    let missing: Vec<&str> = required
        .iter()
        .filter(|a| !all.get(*a).is_some_and(|e| e.holds() || e.verdict == "skipped"))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        let going = if running {
            format!(" (a run on {sha} is still going)")
        } else {
            String::new()
        };
        return Rule54State::NotHeld(format!(
            "the rule 54 record of {sha} does not cover {}{going} (run `./dev ci rule54` for them)",
            missing.join(", ")
        ));
    }
    Rule54State::Green
}
