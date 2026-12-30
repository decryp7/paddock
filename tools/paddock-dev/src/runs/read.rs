// ci-runs-reader: reads one run for its page; the page says how it ended and gives no pass/fail verdict on a commit
//! Everything that the report of a run needs from the server, read once and here alone: the sections of the page ask for nothing.

use super::before;
use super::compare;
use super::dev_waits::{held, may_be_told};
use super::earlier_pages::EarlierPages;
use super::facts::{self, Digest, Raw, digest, in_order, micros, ran};
use super::log::{Asked, Sent, machines_at_red, red_of};
use super::model::Micros;
use super::needs::{Files, Row, declarations};
use super::report::Report;
use super::worklog::Kinds;
use crate::ci_runs::artifact::scope_of_run;
use crate::ci_runs::client::{Client, ListedJob, WholeJob};
use crate::job_outcome::JobOutcome;
use crate::run_settings::Settings;
use paddock_run::mask::Secrets;
use std::collections::{BTreeMap, BTreeSet};

/// How long before the run a job may have been listed that still held a machine.
const BEFORE: Micros = 3 * 3_600_000_000;
/// How deep one workflow file may call another: the server allows no more.
const DEEP: usize = 10;

/// Where the run is, and what is known beside it.
pub struct Place<'a> {
    /// The server.
    pub server: &'a str,
    /// The repository there.
    pub repo: &'a str,
    /// The settings of the repository.
    pub settings: &'a Settings,
    /// What must not be shown.
    pub secrets: Secrets,
    /// The time.
    pub now: Micros,
}

/// The report of `run`, asked for at `place`.
pub fn report(c: &mut Client<'_>, place: Place<'_>, run: u64) -> Result<Report, String> {
    Ok(facts::report(&raw(c, place, run)?))
}

/// What there is to read of the run `id`.
pub(super) fn raw(c: &mut Client<'_>, place: Place<'_>, id: u64) -> Result<Raw, String> {
    let run = c.run(id)?.ok_or("the server has no such run")?;
    let jobs = in_order(c.run_jobs(id)?.ok_or("the server has no list of its jobs")?);
    let message = c.commit_message(&run.head_sha);
    let created = micros(&run.created_at);
    let own = match run.workflow().contains('/') {
        true => run.workflow().to_string(),
        false => {
            let folder = place.settings.workflow.rsplit_once('/').map_or("", |(folder, _)| folder);
            format!("{folder}/{}", run.workflow())
        }
    };
    let files = files(c, &run.head_sha, own, &jobs, created);
    let last = jobs.iter().filter_map(|j| j.times.completed).max();
    let kinds = Kinds::new(&place.settings.phases);
    let sent = Sent::read(c, id, Ok(run.run_attempt.max(1)));
    let (logs, full) = logs(c, &jobs, &kinds, &sent);
    let scope = scope_of_run(c, id).and_then(|line| line.and_then(|line| crate::run_scope::read(&line)).transpose());
    let timed = jobs.iter().map(|j| j.timed.clone()).collect();
    let mut asked = Asked::of(c, id, timed, full, &[], None, Some(sent));
    if let Ok(asked) = &mut asked {
        let ran: BTreeSet<u64> = jobs.iter().filter(|j| ran(j)).map(|j| j.times.id).collect();
        asked.read_records(c, &ran);
    }
    let asked = asked.as_ref().map_err(Clone::clone);
    let red = asked.clone().map(red_of);
    let mut raw = Raw {
        url: format!("{}/{}/actions/runs/{id}", place.server.trim_end_matches('/'), place.repo),
        machines: asked
            .clone()
            .and_then(|a| Ok(machines_at_red(a, &red.as_ref().map_err(Clone::clone)?.red))),
        records: asked.map(|a| a.records.clone()),
        helpers: place.settings.helpers.clone(),
        red,
        run,
        jobs,
        files,
        planned: place.settings.workflow.clone(),
        near: Ok(Vec::new()),
        earlier: Ok(Vec::new()),
        usual: Ok(Vec::new()),
        logs,
        scope,
        message,
        secrets: place.secrets,
        now: place.now,
    };
    let mut pages = EarlierPages::of(&raw.run);
    let earlier = before::read(c, &raw.run, &mut pages, &facts::could_not_look(&raw));
    let usual = compare::read(c, &raw.run, &mut pages);
    (raw.earlier, raw.usual) = (earlier, usual);
    // The list of every run's jobs costs a third of all requests, so it is read only when a job of another run may explain something.
    if facts::asks_for_others(&raw) {
        raw.near = match (created, last) {
            (Some(from), Some(to)) => c.jobs_between(from - BEFORE, to.max(from)),
            _ => Err("the server gives no times of the run".into()),
        };
        // `facts` gives the reason why the list is missing
        let near = raw.near.as_deref().unwrap_or_default();
        let holders = holders(&raw.jobs, &raw.logs, near);
        read_holders(c, &holders, &mut raw.logs, &kinds);
    }
    Ok(raw)
}

/// The run's workflow file at its commit, and the ones that its jobs call.
fn files(c: &mut Client<'_>, sha: &str, own: String, jobs: &[WholeJob], created: Option<Micros>) -> Files {
    let rows: Vec<Row<'_>> = jobs.iter().map(facts::row).collect();
    let mut files = Files {
        read: BTreeMap::new(),
        own,
    };
    let mut missing = BTreeSet::from([files.own.clone()]);
    for _ in 0..DEEP {
        // per-item: a run calls a handful of files, and the server has no request for several
        for path in std::mem::take(&mut missing) {
            let text = c.file_at(sha, &path);
            let text = text.and_then(|t| t.ok_or_else(|| "the server has no such file at the run's commit".into()));
            files.read.insert(path, text.and_then(|t| declarations(&t)));
        }
        missing = files.missing(&rows, created);
        if missing.is_empty() {
            break;
        }
    }
    files
}

type Logs = BTreeMap<u64, Result<Digest, String>>;
/// The logs that are needed whole: those of the red jobs, and of the jobs that sent no record of their steps.
type Whole = BTreeMap<u64, Result<Option<String>, String>>;

fn logs(c: &mut Client<'_>, jobs: &[WholeJob], kinds: &Kinds, sent: &Sent) -> (Logs, Whole) {
    let of: BTreeMap<u64, &WholeJob> = jobs.iter().filter(|j| ran(j)).map(|j| (j.times.id, j)).collect();
    let ids: Vec<u64> = of.keys().copied().collect();
    let (mut logs, mut whole) = (Logs::new(), Whole::new());
    c.each_log(&ids, |id, log| {
        logs.insert(id, digest_of(&log, &of[&id].times, kinds));
        let job = &of[&id].timed;
        if matches!(job.outcome, JobOutcome::Failed | JobOutcome::Unknown(_)) || sent.needs_log(job) {
            whole.insert(id, log);
        }
    });
    (logs, whole)
}

fn digest_of(log: &Result<Option<String>, String>, job: &crate::ci_runs::client::JobTimes, kinds: &Kinds) -> Result<Digest, String> {
    match log {
        Ok(Some(log)) => Ok(digest(log, job, kinds)),
        // says-none: the reason why nothing is known of the job's work
        Ok(None) => Err("the server has no log of it".into()),
        Err(e) => Err(format!("its log can't be read: {e}")),
    }
}

/// The jobs of other runs that may have held up one of this run: a wait that no log of this run explains, on the same machine, at that time.
fn holders<'n>(jobs: &[WholeJob], logs: &Logs, near: &'n [ListedJob]) -> Vec<&'n ListedJob> {
    // A log that can't be read tells of no wait; the job says that it is not known
    let read = |j: &WholeJob| logs.get(&j.times.id).and_then(|d| d.as_ref().ok());
    let mut open: Vec<(&str, Micros)> = Vec::new();
    for job in jobs {
        let (Some(digest), Some(machine)) = (read(job), &job.times.runner) else {
            continue;
        };
        let own = || {
            jobs.iter()
                .filter(|k| k.times.id != job.times.id && k.times.runner.as_ref() == Some(machine))
        };
        let told = |w: &&super::dev_waits::Waited| own().filter_map(read).any(|d| d.did.iter().any(|did| held(w, did)));
        open.extend(
            digest
                .waits
                .iter()
                .filter(|w| may_be_told(w) && !told(w))
                .map(|w| (machine.as_str(), w.from)),
        );
    }
    let own: BTreeSet<u64> = jobs.iter().map(|j| j.times.id).collect();
    let was_there = |j: &&ListedJob| {
        let t = &j.times;
        let on = |(machine, at): &(&str, Micros)| {
            t.runner.as_deref() == Some(*machine) && t.started.zip(t.completed).is_some_and(|(s, e)| (s..=e).contains(at))
        };
        !own.contains(&t.id) && open.iter().any(on)
    };
    near.iter().filter(was_there).collect()
}

fn read_holders(c: &mut Client<'_>, of: &[&ListedJob], logs: &mut Logs, kinds: &Kinds) {
    let by_id: BTreeMap<u64, &ListedJob> = of.iter().map(|j| (j.times.id, *j)).collect();
    let ids: Vec<u64> = by_id.keys().copied().collect();
    c.each_log(&ids, |id, log| {
        logs.insert(id, digest_of(&log, &by_id[&id].times, kinds));
    });
}
