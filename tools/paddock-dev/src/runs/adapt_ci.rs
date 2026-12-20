// ci-runs-reader: draws one run's times as a timeline; it gives no pass/fail verdict on a commit
//! The CI run as a [`Timeline`]: the one place that knows what the CI server and the landing's event file say. Every phase has a
//! group, a lane and a time; a phase the data does not cover is a span that is "not measured" with its length and its reason.
//!
//! Groups: `run` (created, started, ended), one per job (its wait for a runner and each step), and `landing` (the steps of `./dev land`
//! that waited on this run, up to the push to main).

use super::landing_events::LandingSpan;
use super::model::{Micros, Span, Timeline};
use crate::ci_runs::client::{JobTimes, RunTimes};

/// A gap between two steps shorter than this is the runner's own hand-over, not a phase.
const GAP_MIN: Micros = 2_000_000;

/// The timeline of `run` with its `jobs` and, when found, the landing that waited on it (`landing` and the time of its last event).
pub fn timeline(run: &RunTimes, jobs: &[JobTimes], landing: Option<(&[LandingSpan], Option<Micros>)>) -> Timeline {
    let mut t = Timeline::new(&format!("run {}: {}", run.id, run.title));
    let known: Vec<Micros> = [run.created, run.started, run.completed]
        .into_iter()
        .chain(jobs.iter().flat_map(|j| [j.created, j.started, j.completed]))
        .chain(jobs.iter().flat_map(|j| j.steps.iter().flat_map(|s| [s.started, s.completed])))
        .flatten()
        .collect();
    let first = known.iter().copied().min().unwrap_or(0);
    let last = known.iter().copied().max().unwrap_or(first);
    let group = format!("run {}", run.id);

    // The run: created (the dispatch or the push), started, ended.
    let (created, started) = (run.created, run.started);
    t.push(phase(
        &group,
        "run",
        "created to started",
        created,
        started,
        (first, started.unwrap_or(first)),
        "the server sent no created or started time for the run",
    ));
    let end = run.completed;
    t.push(
        phase(
            &group,
            "run",
            "running",
            started,
            end,
            (started.unwrap_or(first), end.unwrap_or(last)),
            "the run has no end time (still running, or the server did not send one)",
        )
        .with_outcome(&outcome(&run.status, &run.conclusion)),
    );

    for (i, job) in jobs.iter().enumerate() {
        let dup = jobs.iter().enumerate().any(|(k, o)| k != i && o.name == job.name);
        let g = if dup {
            format!("{} #{}", job.name, job.id)
        } else {
            job.name.clone()
        };
        job_spans(&mut t, &g, job, run, (first, last));
    }

    if let Some((spans, last_event)) = landing {
        for s in spans {
            let name = if s.branch.is_empty() {
                s.step.clone()
            } else {
                format!("{} ({})", s.step, s.branch)
            };
            let span = match (s.end, last_event) {
                (Some(e), _) => Span::measured("landing", "phases", &name, s.start, e),
                (None, le) => Span::not_measured(
                    "landing",
                    "phases",
                    &name,
                    s.start,
                    le.unwrap_or(s.start),
                    "the landing's event file has a start and no end (it was stopped, or is still running)",
                ),
            };
            t.push(span.with_outcome(s.outcome.as_deref().unwrap_or("")));
        }
    }
    // Every span says what produced it; a job's queue and steps say which job holds them.
    for s in &mut t.spans {
        s.source = if s.group == "landing" { "landing" } else { "ci" }.into();
        if matches!(s.lane.as_str(), "queue" | "steps") {
            s.parent = Some(s.group.clone());
        }
    }
    t
}

fn job_spans(t: &mut Timeline, g: &str, job: &JobTimes, run: &RunTimes, (first, last): (Micros, Micros)) {
    let fallback_from = run.started.or(run.created).unwrap_or(first);
    // Waiting for a runner: created to started.
    t.push(phase(
        g,
        "queue",
        "waiting for a runner",
        job.created,
        job.started,
        (job.created.unwrap_or(fallback_from), job.started.unwrap_or(last)),
        if job.created.is_none() {
            "the server sent no created time for the job"
        } else {
            "the job never started (cancelled or skipped while queued)"
        },
    ));
    let Some(started) = job.started else { return };
    let ended = job.completed;
    t.push(
        phase(
            g,
            "job",
            "job",
            Some(started),
            ended,
            (started, ended.unwrap_or(last)),
            "the job has no end time (still running?)",
        )
        .with_outcome(&outcome(&job.status, &job.conclusion))
        .with_arg("runner", job.runner.as_deref().unwrap_or("unknown")),
    );
    // Steps, and the stretches no step covers.
    let mut cursor = started;
    let mut steps = job.steps.iter().peekable();
    while let Some(s) = steps.next() {
        let next_start = steps.peek().and_then(|n| n.started);
        let bounds = (s.started.unwrap_or(cursor), s.completed.or(next_start).or(ended).unwrap_or(last));
        if let Some(a) = s.started
            && a - cursor >= GAP_MIN
        {
            t.push(Span::not_measured(
                g,
                "steps",
                "no step covers this time",
                cursor,
                a,
                "between two steps (the runner's own work)",
            ));
        }
        let mut span = phase(
            g,
            "steps",
            &s.name,
            s.started,
            s.completed,
            bounds,
            "the step has no start or end time",
        )
        .with_outcome(&s.conclusion);
        if s.conclusion == "skipped" && s.started.is_none() {
            // A skipped step has no times by design: a point, measured.
            span = Span::measured(g, "steps", &s.name, cursor, cursor).with_outcome("skipped");
        }
        cursor = cursor.max(span.end);
        t.push(span);
    }
    if let Some(e) = ended
        && e - cursor >= GAP_MIN
        && !job.steps.is_empty()
    {
        t.push(Span::not_measured(
            g,
            "steps",
            "no step covers this time",
            cursor,
            e,
            "after the last step (the runner's own work)",
        ));
    }
}

/// A measured span when both times are there, else a span with no data with the length `bounds` leave.
fn phase(group: &str, lane: &str, name: &str, from: Option<Micros>, to: Option<Micros>, bounds: (Micros, Micros), why: &str) -> Span {
    match (from, to) {
        (Some(a), Some(b)) => Span::measured(group, lane, name, a, b),
        _ => Span::not_measured(group, lane, name, bounds.0, bounds.1.max(bounds.0), why),
    }
}

fn outcome(status: &str, conclusion: &str) -> String {
    if conclusion.is_empty() {
        status.to_string()
    } else {
        conclusion.to_string()
    }
}

/// Reads run `run` through the one Gitea reader ([`Client`]) and, when `land_dir` holds a landing that waited on it, that landing's
/// events; returns the timeline. A run or job list the server does not have is an error that says so.
pub fn collect(client: &mut crate::ci_runs::client::Client<'_>, run: u64, land_dir: Option<&std::path::Path>) -> Result<Timeline, String> {
    let times = client.run_times(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
    let jobs = client
        .job_times(run)?
        .ok_or_else(|| format!("the server has no job list for run {run}"))?;
    let landing = land_dir
        .and_then(|d| super::landing_events::find(d, run))
        .map(|(_, text)| super::landing_events::parse(&text));
    Ok(timeline(&times, &jobs, landing.as_ref().map(|(s, l)| (s.as_slice(), *l))))
}
