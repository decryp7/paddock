// ci-runs-reader: draws one run's times as a timeline; it gives no pass/fail verdict on a commit
//! The CI run as a [`Timeline`]: the one place that knows what the CI server and the landing's event file say. Every phase has a
//! group, a lane and a time; a phase the data does not cover is a span that is "not measured" with its length and its reason.
//!
//! Groups: `run` (created, started, ended), one per job (its wait, and each step), and `landing` (the steps of `./dev land` that
//! waited on this run, up to the push to main, or one "not measured" span that says the landing was not found).
//!
//! What the server's times mean, and what this does with them:
//! - A rerun is the next attempt of the same run. The run's `created` is the first attempt's, so on attempt 2 and later the time up to
//!   this attempt's start is not a wait (it is drawn as not measured). A job the rerun did not run again keeps the times of the
//!   attempt that ran it (its start is before this attempt's `created`): its wait is "not measured: carried over from an earlier
//!   attempt", and no time that runs backwards is ever raised and called measured.
//! - A skipped job is a point with the outcome `skipped`; a cancelled job that never started waited until it was cancelled; a job
//!   that is still queued waits up to the reading time (`now`, passed in). The API does not say which jobs a job needs, so its wait is
//!   one span named "queued": time for needed jobs and time for a runner are not told apart.

use super::landing_events::LandingSpan;
use super::model::{Micros, Span, Timeline};
use crate::ci_runs::client::{JobTimes, RunTimes};

/// A gap between two steps shorter than this is the runner's own hand-over, not a phase.
const GAP_MIN: Micros = 2_000_000;

/// What the landing lookup found.
pub enum Landing<'a> {
    /// The steps of the landing that waited on the run, and the time of its last event.
    Found {
        /// Its steps.
        spans: &'a [LandingSpan],
        /// The time of the file's last event (where a step without an end is cut).
        last: Option<Micros>,
        /// How many lines of the file could not be read.
        damaged: usize,
    },
    /// No landing was found; the text says why. It is drawn as a span that is not measured.
    NotFound(String),
}

/// The timeline of `run` with its `jobs` and the landing lookup, read at `now`.
pub fn timeline(run: &RunTimes, jobs: &[JobTimes], landing: Landing<'_>, now: Micros) -> Timeline {
    let attempt = if run.run_attempt > 1 {
        format!(" (attempt {})", run.run_attempt)
    } else {
        String::new()
    };
    let mut t = Timeline::new(&format!("run {}: {}{attempt}", run.id, run.title));
    let known: Vec<Micros> = [run.created, run.started, run.completed]
        .into_iter()
        .chain(jobs.iter().flat_map(|j| [j.created, j.started, j.completed]))
        .chain(jobs.iter().flat_map(|j| j.steps.iter().flat_map(|s| [s.started, s.completed])))
        .flatten()
        .collect();
    let first = known.iter().copied().min().unwrap_or(0);
    let running = !run.status.is_empty() && run.status != "completed" && run.completed.is_none();
    let last = known.iter().copied().max().unwrap_or(first).max(if running { now } else { 0 });
    let group = format!("run {}", run.id);

    // The run: created (the dispatch or the push), started, ended.
    let (created, started) = (run.created, run.started);
    let wait = if run.run_attempt > 1 {
        // A rerun: `created` is the first attempt's, so the stretch up to this attempt's start is no wait.
        Span::not_measured(
            &group,
            "run",
            "created to start of this attempt",
            created.unwrap_or(first),
            started.unwrap_or(first),
            "a rerun: the created time is the first attempt's, so this stretch is not a wait",
        )
        .with_arg("attempt", &run.run_attempt.to_string())
    } else {
        phase(
            &group,
            "run",
            "created to started",
            created,
            started,
            (first, started.unwrap_or(first)),
            "the server sent no created or started time for the run",
        )
    };
    t.push(wait);
    let end = run.completed.or(running.then_some(now));
    t.push(
        phase(
            &group,
            "run",
            if running { "running (still)" } else { "running" },
            started,
            end,
            (started.unwrap_or(first), end.unwrap_or(last)),
            "the run has no end time (the server did not send one)",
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
        job_spans(&mut t, &g, job, run, (first, last), now);
    }

    match landing {
        Landing::Found {
            spans,
            last: last_event,
            damaged,
        } => {
            if damaged > 0 {
                let from = spans.iter().map(|s| s.start).min().unwrap_or(first);
                let why = super::landing_events::did_more(damaged);
                t.push(Span::not_measured(
                    "landing",
                    "phases",
                    "more",
                    from,
                    last_event.unwrap_or(last).max(from),
                    &why,
                ));
            }
            for s in spans {
                let name = if s.branch.is_empty() {
                    s.step.clone()
                } else {
                    format!("{} ({})", s.step, s.branch)
                };
                let span = match s.end {
                    Some(e) => Span::measured("landing", "phases", &name, s.start, e),
                    None => Span::not_measured(
                        "landing",
                        "phases",
                        &name,
                        s.start,
                        last_event.unwrap_or(s.start),
                        "the landing's event file has a start and no end (it was stopped, or is still running)",
                    ),
                };
                t.push(span.with_outcome(s.outcome.as_deref().unwrap_or("")));
            }
        }
        Landing::NotFound(why) => {
            t.push(Span::not_measured("landing", "phases", "landing", first, last, &why));
        }
    }
    // Every span says what produced it.
    for s in &mut t.spans {
        s.source = if s.group == "landing" { "landing" } else { "ci" }.into();
    }
    t
}

fn job_spans(t: &mut Timeline, g: &str, job: &JobTimes, run: &RunTimes, (first, last): (Micros, Micros), now: Micros) {
    let fallback_from = run.started.or(run.created).unwrap_or(first);
    let at = job.created.or(job.started).unwrap_or(fallback_from);
    let status = outcome(&job.status, &job.conclusion);
    // A job that never ran.
    let Some(started) = job.started else {
        let span = match job.conclusion.as_str() {
            "skipped" => Span::measured(g, "job", "skipped", at, at).with_outcome("skipped"),
            _ if job.conclusion.is_empty() && matches!(job.status.as_str(), "queued" | "waiting" | "") => {
                // Still queued: it waits up to the reading time.
                phase(
                    g,
                    "queue",
                    "still waiting",
                    job.created,
                    Some(now),
                    (at, now.max(at)),
                    "the job has no created time",
                )
                .with_outcome(&status)
            }
            _ if job.completed.is_some() => phase(
                g,
                "queue",
                "queued until it ended",
                job.created,
                job.completed,
                (at, job.completed.unwrap_or(at)),
                "the job has no created time",
            )
            .with_outcome(&status),
            _ => Span::not_measured(
                g,
                "queue",
                "queued",
                at,
                at,
                "the job never started and the server says nothing more",
            )
            .with_outcome(&status),
        };
        t.push(span);
        return;
    };
    let ended = job
        .completed
        .or(matches!(job.status.as_str(), "in_progress" | "running").then_some(now));
    let carried = job.created.is_some_and(|c| started < c);
    let mut job_span = phase(
        g,
        "job",
        "job",
        Some(started),
        ended,
        (started, ended.unwrap_or(last)),
        "the job has no end time (the server did not send one)",
    )
    .with_outcome(&status)
    .with_arg("runner", job.runner.as_deref().unwrap_or("unknown"));
    if carried {
        job_span = job_span.with_arg("carried over", "its times are from an earlier attempt");
    }
    let job_id = t.push(job_span);
    // The wait before it started.
    let queue = if carried {
        Span::not_measured(
            g,
            "queue",
            "queued",
            started,
            started,
            "carried over from an earlier attempt: the job was not run again, so its created time is this attempt's",
        )
    } else {
        phase(
            g,
            "queue",
            "queued",
            job.created,
            Some(started),
            (job.created.unwrap_or(fallback_from), started),
            "the server sent no created time for the job",
        )
    };
    t.push(
        queue
            .with_arg(
                "includes",
                "waiting for needed jobs and waiting for a runner; the API does not tell them apart",
            )
            .with_parent(job_id),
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
            t.push(
                Span::not_measured(
                    g,
                    "steps",
                    "no step covers this time",
                    cursor,
                    a,
                    "between two steps (the runner's own work)",
                )
                .with_parent(job_id),
            );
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
        t.push(span.with_parent(job_id));
    }
    if let Some(e) = ended
        && e - cursor >= GAP_MIN
        && !job.steps.is_empty()
    {
        t.push(
            Span::not_measured(
                g,
                "steps",
                "no step covers this time",
                cursor,
                e,
                "after the last step (the runner's own work)",
            )
            .with_parent(job_id),
        );
    }
}

/// A measured span when both times are there, else a span with no data with the length `bounds` leave.
fn phase(group: &str, lane: &str, name: &str, from: Option<Micros>, to: Option<Micros>, bounds: (Micros, Micros), why: &str) -> Span {
    match (from, to) {
        (Some(a), Some(b)) if b >= a => Span::measured(group, lane, name, a, b),
        (Some(_), Some(_)) => Span::not_measured(
            group,
            lane,
            name,
            bounds.0,
            bounds.0,
            "the times run backwards (the server's times do not fit one attempt)",
        ),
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

/// Reads run `run` through the one Gitea reader ([`Client`]) and the landing that waited on it from `land_dir`; returns the timeline,
/// read at `now`. A run or job list the server does not have is an error that says so.
pub fn collect(
    client: &mut crate::ci_runs::client::Client<'_>,
    run: u64,
    land_dir: Option<&std::path::Path>,
    now: Micros,
) -> Result<Timeline, String> {
    let times = client.run_times(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
    let jobs = client
        .job_times(run)?
        .ok_or_else(|| format!("the server has no job list for run {run}"))?;
    let found = land_dir.map_or(Ok(None), |d| super::landing_events::find(d, run));
    let parsed = found.map(|found| found.map(|(_, text)| super::landing_events::for_run(&text, run)));
    let landing = match &parsed {
        Ok(Some(steps)) => Landing::Found {
            spans: &steps.spans,
            last: steps.last,
            damaged: steps.damaged,
        },
        Err(why) => Landing::NotFound(format!("whether a landing waited for this run is not known: {why}")),
        Ok(None) if land_dir.is_none() => {
            Landing::NotFound("no landing folder here: run this inside the repository that landed the run, to see its landing".into())
        }
        Ok(None) => Landing::NotFound(
            "no kept landing event file names this run: it may have been dispatched by hand, or by a landing older than the kept folders"
                .into(),
        ),
    };
    Ok(timeline(&times, &jobs, landing, now))
}
