//! Everything that ran, by machine, each on its place in the time. [`Scale::at`] is the one way from a time to its place.

use super::super::model::Micros;
use super::super::report::{Here, Job, Machine, Outcome, Report, Step, WaitedFor, look};
use super::head::tally;
use super::{NOT_KNOWN, clock, folded, icon, known, list, not_known, paragraph, with, words};
use crate::shown::{Known, Shown, count, moment, said};
use devkit_roadmap::{Attribute, Html};

/// So many of the jobs that a job needs are named.
const MOST_NEEDS: usize = 12;
const SECOND: Micros = 1_000_000;
const MINUTE: Micros = 60 * SECOND;
/// A step of the landing that went well in less time stands behind a tap.
const SHORT: Micros = 3 * SECOND;
/// The distances that the marks of the clock can have.
const TICKS: [Micros; 11] = [
    10 * SECOND,
    30 * SECOND,
    MINUTE,
    2 * MINUTE,
    5 * MINUTE,
    10 * MINUTE,
    20 * MINUTE,
    30 * MINUTE,
    60 * MINUTE,
    180 * MINUTE,
    720 * MINUTE,
];
/// The most marks of the clock: more don't fit on a phone.
const MOST_TICKS: i64 = 6;

/// How much is drawn of the jobs.
#[derive(Clone, Copy)]
struct Form {
    /// The steps of these.
    steps: Steps,
    /// So many jobs, over all machines.
    jobs: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Steps {
    All,
    /// Of the jobs that decided the end and of those that did not end well.
    Important,
    None,
}

/// From the largest to the smallest. The last one is taken in any case.
const FORMS: [Form; 4] = [
    Form {
        steps: Steps::All,
        jobs: usize::MAX,
    },
    Form {
        steps: Steps::Important,
        jobs: usize::MAX,
    },
    Form {
        steps: Steps::None,
        jobs: 150,
    },
    Form {
        steps: Steps::None,
        jobs: 40,
    },
];

/// When the page begins: with the first step of this machine or with the run. `None` when nobody knows when the run was made.
pub fn begin(report: &Report) -> Option<Micros> {
    let first = match &report.here {
        // A step without a time has no place, and its row says so
        Here::Landing { steps, .. } => steps.iter().filter_map(|s| s.started.as_ref().ok().copied().flatten()).min(),
        _ => None,
    };
    // The section says that the beginning is not known, with its reason
    let created = report.run.created.as_ref().ok().copied()?;
    Some(first.map_or(created, |f| f.min(created)))
}

/// The time that the page shows, from its left end to its right one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Scale {
    from: Micros,
    to: Micros,
}

impl Scale {
    fn of(report: &Report) -> Option<Scale> {
        let from = begin(report)?;
        let steps = match &report.here {
            Here::Landing { steps, .. } => steps.as_slice(),
            _ => &[],
        };
        // An end that nobody knows moves no edge; its row says it
        let ends = report.jobs.iter().map(|j| &j.ended).chain(steps.iter().map(|s| &s.ended));
        let last = ends.filter_map(|e| e.as_ref().ok().copied().flatten()).max();
        let open = report.jobs.iter().any(|j| j.outcome == Outcome::Open) || steps.iter().any(|s| s.outcome == Outcome::Open);
        let to = if open { Some(report.run.as_of) } else { last };
        Some(Scale {
            from,
            to: to.unwrap_or(from).max(from + SECOND),
        })
    }

    /// The place of a time, in hundredths of a percent from the left end.
    fn at(self, time: Micros) -> i64 {
        (time.clamp(self.from, self.to) - self.from) * 10_000 / (self.to - self.from)
    }

    /// The look of something that goes from one time to another.
    fn style(self, from: Micros, to: Micros) -> String {
        let (left, right) = (self.at(from), self.at(to));
        format!("left:{};width:{}", percent(left), percent((right - left).max(0)))
    }

    /// The marks of the clock, at whole minutes where there is room.
    fn ticks(self) -> Vec<Micros> {
        let long = self.to - self.from;
        let every = TICKS
            .into_iter()
            .find(|t| long / t < MOST_TICKS)
            .unwrap_or(1440 * MINUTE * (long / (MOST_TICKS * 1440 * MINUTE) + 1));
        let first = (self.from / every + 1) * every;
        (0..=MOST_TICKS).map(|n| first + n * every).take_while(|t| *t < self.to).collect()
    }
}

fn percent(hundredths: i64) -> String {
    format!("{}.{:02}%", hundredths / 100, hundredths % 100)
}

/// A stretch of time in which a job either worked or waited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    /// Its beginning.
    pub from: Micros,
    /// Its end.
    pub to: Micros,
    /// It only waited.
    pub waits: bool,
}

impl Piece {
    /// How long it is.
    pub fn long(&self) -> Micros {
        self.to - self.from
    }
}

/// The time from `from` to `to`, cut where a wait begins or ends. The pieces lie one behind the other and are as long as the whole.
pub fn pieces(from: Micros, to: Micros, waits: &[(Micros, Micros)]) -> Vec<Piece> {
    let mut sorted = waits.to_vec();
    sorted.sort_unstable();
    let mut out = Vec::new();
    let mut at = from;
    let mut put = |at: &mut Micros, to: Micros, waits: bool| {
        if to > *at {
            out.push(Piece { from: *at, to, waits });
            *at = to;
        }
    };
    for (begins, ends) in sorted {
        put(&mut at, begins.min(to), false);
        put(&mut at, ends.min(to), true);
    }
    put(&mut at, to, false);
    out
}

/// The times in which a job waited: from `ready` until a machine took it, and for others while it ran.
pub fn waits_of(job: &Job, ready: Micros) -> Vec<(Micros, Micros)> {
    // Only what is known is drawn as a wait; the job's own lines say what is not
    let began = job.started.as_ref().ok().copied().flatten();
    let queued = began.filter(|b| *b > ready).map(|b| (ready, b));
    queued.into_iter().chain(inner_waits(job)).collect()
}

fn inner_waits(job: &Job) -> Vec<(Micros, Micros)> {
    // As above
    let waits = job.waits.as_deref().unwrap_or_default();
    waits.iter().filter_map(|w| Some((w.from, *w.to.as_ref().ok()?))).collect()
}

/// When a machine could have taken the job: it was made, and what it needs had ended.
fn ready(report: &Report, job: &Job) -> Known<Micros> {
    let mut at = job.created.clone()?;
    for need in job.needs.as_ref().map_err(Clone::clone)? {
        let Some(need) = report.jobs.get(need.0) else { continue };
        if let Some(ended) = need.ended.clone()? {
            at = at.max(ended);
        }
    }
    Ok(at)
}

/// A length in the columns: `6:30`, `1:02:09`.
pub fn short(took: Micros) -> String {
    let seconds = took.max(0) / SECOND;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

/// A moment by the clock without its seconds, which is UTC.
pub fn clock_minutes(at: Micros) -> Html {
    let whole = moment(at);
    let time = whole.get(11..16).unwrap_or(&whole).to_string();
    Html::element("time", &[(Attribute::DateTime, &whole)], words(time))
}

/// The section, in the largest form that takes at most `room` bytes.
pub fn section(report: &Report, room: usize) -> Html {
    let quiet = with(
        "span",
        look::QUIET,
        words("Times are UTC. A tap on a job shows its steps and its log."),
    );
    let head = with("div", look::SECTION_HEAD, [Html::fixed("<h2>Everything that ran</h2>"), quiet]);
    let inner = match Scale::of(report) {
        Some(scale) => {
            let draw = |form: Form| chart(report, scale, form);
            let [first @ .., last] = FORMS;
            let fits = first.into_iter().map(draw).find(|html| html.len() <= room);
            fits.unwrap_or_else(|| draw(last))
        }
        None => {
            // The reason stands in the line itself
            let why = report.run.created.as_ref().err().cloned().unwrap_or_default();
            paragraph([
                words("When the run began is "),
                not_known(&why),
                words(". So nothing has a place in the time."),
            ])
        }
    };
    [Html::element("section", &[], [head, inner]), Html::fixed("\n")].into()
}

/// The place where a job ran, which is a group of the drawing.
fn place(job: &Job) -> (String, Html) {
    match &job.machine {
        _ if job.calls => ("2".into(), words("Calls another workflow")),
        Ok(Some(Machine { name, .. })) => (format!("0 {name}"), said(name)),
        Ok(None) => ("3".into(), words("No machine took it")),
        Err(why) => (format!("1 {why}"), [words("The machine is "), not_known(why)].into()),
    }
}

fn chart(report: &Report, scale: Scale, form: Form) -> Html {
    let mut out = with("div", "axis", ticks(scale));
    if let Here::Landing { steps, gaps, .. } = &report.here {
        // Most steps of a landing take no time worth a look; those that do, and every one that did not go well, stand open.
        let (short, shown): (Vec<&Step>, Vec<&Step>) = steps.iter().partition(|s| is_short(s));
        let draw = |of: Vec<&Step>| of.into_iter().map(|s| step_row(s, scale, &[])).collect::<Html>();
        let head = format!("{} that took under {} s each", count(short.len(), "step", "steps"), SHORT / SECOND);
        let fold = if short.is_empty() { Html::new() } else { folded(head, draw(short)) };
        let rows: Html = [draw(shown), fold].into();
        let missing = gaps
            .iter()
            .map(|g| paragraph([said(&g.what), words(": "), said(&g.why)]))
            .collect::<Html>();
        out.push(lane(
            words("This machine"),
            count(steps.len(), "step of the landing", "steps of the landing"),
            [rows, missing],
        ));
    }
    let mut lanes: Vec<(String, Html, Vec<usize>)> = Vec::new();
    for (at, job) in report.jobs.iter().enumerate() {
        let (key, name) = place(job);
        match lanes.iter_mut().find(|(k, ..)| *k == key) {
            Some((_, _, jobs)) => jobs.push(at),
            None => lanes.push((key, name, vec![at])),
        }
    }
    // By the first letter of the key only: the machines keep the order in which they began.
    lanes.sort_by_key(|(key, ..)| key.as_bytes().first().copied());
    let mut left = form.jobs;
    for (_, name, jobs) in lanes {
        let of = || jobs.iter().filter_map(|at| report.jobs.get(*at));
        let labels = of().find_map(|j| match &j.machine {
            Ok(Some(m)) if !m.labels.is_empty() => Some(m.labels.iter().map(Shown::as_str).collect::<Vec<_>>().join(", ")),
            _ => None,
        });
        let what = format!("{}: {}", count(jobs.len(), "job", "jobs"), tally(of()));
        let what = labels.map_or(what.clone(), |l| format!("{what} · {l}"));
        let shown = jobs.len().min(left);
        left -= shown;
        let mut rows = jobs
            .iter()
            .take(shown)
            .map(|at| job_row(report, *at, scale, form))
            .collect::<Html>();
        if shown < jobs.len() {
            let more = count(jobs.len() - shown, "more job is", "more jobs are");
            rows.push(paragraph(words(format!(
                "{more} not shown, because the page would be too long. The CI run lists them."
            ))));
        }
        out.push(lane(name, what, [rows, Html::new()]));
    }
    if form.steps != Steps::All {
        out.push(paragraph(words(
            "This run is so long that some steps are left out here. The logs have them.",
        )));
    }
    out.push(key());
    with("div", "box chart", out)
}

fn lane(name: Html, what: String, rows: [Html; 2]) -> Html {
    let head = with(
        "div",
        "lane-head",
        [Html::element("h3", &[], name), with("span", look::QUIET, words(what))],
    );
    with("div", "lanes", [head, rows.into()])
}

fn is_short(step: &Step) -> bool {
    let took = match (&step.started, &step.ended) {
        (Ok(Some(from)), Ok(Some(to))) => Some(to - from),
        _ => None,
    };
    step.outcome == Outcome::Passed && took.is_some_and(|t| t < SHORT)
}

fn ticks(scale: Scale) -> Html {
    let mark = |at: Micros| {
        let left = format!("left:{}", percent(scale.at(at)));
        Html::element("i", &[(Attribute::Style, &left)], clock_minutes(at))
    };
    with("div", "lay", scale.ticks().into_iter().map(mark).collect::<Html>())
}

fn key() -> Html {
    let one = |class: &str, text: &'static str| -> Html {
        let bar = with("i", &format!("bar {class}"), Html::new());
        Html::element("span", &[], [bar, words(text)])
    };
    let all = [
        one("p", "decided the end"),
        one("", "other work"),
        one("w", "waited"),
        one("bad", "failed"),
        words("The two numbers of a row are how long it worked and how long it waited. A step without a sign passed."),
    ];
    with("div", "key", all)
}

fn bars(from: Micros, to: Micros, waits: &[(Micros, Micros)], class: &str, scale: Scale) -> Html {
    let one = |p: Piece| {
        let class = if p.waits {
            format!("bar w {class}")
        } else {
            format!("bar {class}")
        };
        Html::element(
            "i",
            &[(Attribute::Class, &class), (Attribute::Style, &scale.style(p.from, p.to))],
            Html::new(),
        )
    };
    pieces(from, to, waits).into_iter().map(one).collect()
}

/// A row: its name, its place in the time, how long it worked and how long it waited.
fn row(name: Html, track: Html, worked: Html, waited: Html) -> [Html; 4] {
    [
        with("span", "nme", name),
        with("span", "trk", track),
        with("span", "r", worked),
        with("span", "r mut", waited),
    ]
}

fn job_row(report: &Report, at: usize, scale: Scale, form: Form) -> Html {
    let Some(job) = report.jobs.get(at) else { return Html::new() };
    // The section of the chain says why nobody knows it
    let links = report.chain.as_ref().ok().map(|c| c.links.as_slice()).unwrap_or_default();
    let nth = links.iter().position(|l| l.job.0 == at);
    let number = nth.map(|n| with("span", "no", words((n + 1).to_string()))).unwrap_or_default();
    let name = [mark(&job.outcome), number, with("span", "x", said(&job.name))];
    let class = match (&job.outcome, nth) {
        (Outcome::Failed, _) => "bad",
        (_, Some(_)) => "p",
        _ => "",
    };
    let ready = ready(report, job);
    let (track, worked, waited) = match (&job.started, &job.ended) {
        (Err(why), _) | (_, Err(why)) => (not_known(why), Html::new(), Html::new()),
        (Ok(None), _) => (with("span", "txt", ending(job)), Html::new(), Html::new()),
        (Ok(Some(from)), Ok(end)) => {
            let to = end.unwrap_or(report.run.as_of).max(*from);
            // Then only the work is drawn, and the column says that the wait is not known
            let queued = ready.as_ref().ok().copied().unwrap_or(*from).min(*from);
            let waits = waits_of(job, queued);
            let all = pieces(queued, to, &waits);
            let sum = |waits: bool| all.iter().filter(|p| p.waits == waits).map(Piece::long).sum::<Micros>();
            let sure = ready.is_ok() && job.waits.as_ref().is_ok_and(|w| w.iter().all(|w| w.to.is_ok()));
            let waited = match (sure, sum(true)) {
                (false, _) => Html::fixed(NOT_KNOWN),
                (true, w) if w < SECOND => Html::new(),
                (true, w) => words(short(w)),
            };
            (bars(queued, to, &waits, class, scale), words(short(sum(false))), waited)
        }
    };
    let head = Html::element(
        "summary",
        &[(Attribute::Class, "ln")],
        Html::from(row(name.into(), track, worked, waited)),
    );
    let important = nth.is_some() || !matches!(job.outcome, Outcome::Passed | Outcome::DidNotRun(_));
    let steps = match form.steps {
        Steps::All => true,
        Steps::Important => important,
        Steps::None => false,
    };
    let mut inner = about(report, job, &ready);
    if steps {
        let waits = inner_waits(job);
        inner.push(job.steps.iter().map(|s| step_row(s, scale, &waits)).collect::<Html>());
    }
    let class = if job.outcome == Outcome::Failed { "row bad" } else { "row" };
    [with("details", class, [head, inner]), Html::fixed("\n")].into()
}

/// What a job's bar doesn't say.
fn about(report: &Report, job: &Job, ready: &Known<Micros>) -> Html {
    let name = |at: usize| {
        report
            .jobs
            .get(at)
            .map_or_else(|| words("a job that this page does not have"), |j| said(&j.name))
    };
    let mut lines = vec![ending(job)];
    match &job.optional {
        Ok(true) => lines.push(words("It may fail: the run is not red because of it.")),
        Ok(false) => {}
        Err(why) => lines.push([words("Whether it may fail is "), not_known(why)].into()),
    }
    match &job.needs {
        Ok(needs) if needs.is_empty() => {}
        Ok(needs) => {
            let mut line = words("It needs ");
            for (n, need) in needs.iter().take(MOST_NEEDS).enumerate() {
                line.push(words(if n == 0 { "" } else { ", " }));
                line.push(name(need.0));
            }
            if needs.len() > MOST_NEEDS {
                line.push(words(format!(" and {} more", needs.len() - MOST_NEEDS)));
            }
            lines.push(line);
        }
        Err(why) => lines.push([words("What it needs is "), not_known(why)].into()),
    }
    if let (Ok(_), Err(why)) = (&job.needs, ready) {
        lines.push([words("When it could have begun is "), not_known(why)].into());
    }
    match &job.waits {
        Ok(waits) => lines.extend(waits.iter().map(|w| -> Html {
            let until = known(&w.to, |to| clock(*to));
            [
                words("From "),
                clock(w.from),
                words(" to "),
                until,
                match &w.on {
                    WaitedFor::Room => words(format!(" it waited {}", super::chain::ROOM)),
                    WaitedFor::Other(work) => [words(" it waited for another job that was "), said(&work.what)].into(),
                },
            ]
            .into()
        })),
        Err(why) => lines.push([words("Whether it waited for others is "), not_known(why)].into()),
    }
    if job.outcome != Outcome::Passed {
        match &job.last_line {
            Ok(Some(last)) => lines.push([words("Its last line, at "), clock(last.at), words(": "), said(&last.text)].into()),
            Ok(None) => {}
            Err(why) => lines.push([words("Its last line is "), not_known(why)].into()),
        }
    }
    let log = Html::link(job.url.as_str(), words("Open the log"));
    with("div", "about", [list(lines), with("p", look::ACTIONS, log)])
}

fn ending(job: &Job) -> Html {
    match &job.outcome {
        Outcome::NotKnown(why) => [words("How it ended is "), not_known(why)].into(),
        Outcome::DidNotRun(Ok(why)) => [words("Did not run: "), said(why)].into(),
        Outcome::DidNotRun(Err(why)) => [words("Did not run, and why is "), not_known(why)].into(),
        o => words(format!("{}.", o.word())),
    }
}

fn step_row(step: &Step, scale: Scale, waits: &[(Micros, Micros)]) -> Html {
    // Most steps passed: a sign at each of them would hide the others and take most of the page.
    let sign = if step.outcome == Outcome::Passed {
        Html::new()
    } else {
        mark(&step.outcome)
    };
    let name = [sign, with("span", "x", said(&step.name))];
    let failed = step.outcome == Outcome::Failed;
    let class = if failed { "bad" } else { "" };
    let (track, worked, waited) = match (&step.started, &step.ended) {
        (Err(why), _) | (_, Err(why)) => (not_known(why), Html::new(), Html::new()),
        // The server gives a step that did not run the time at which its turn came.
        _ if matches!(step.outcome, Outcome::DidNotRun(_)) => (with("span", "txt", words(step.outcome.word())), Html::new(), Html::new()),
        (Ok(None), _) => (with("span", "txt", words(step.outcome.word())), Html::new(), Html::new()),
        (Ok(Some(_)), Ok(None)) => (with("span", "txt", words("Not over yet")), Html::new(), Html::new()),
        (Ok(Some(from)), Ok(Some(to))) => {
            let all = pieces(*from, *to, waits);
            let sum = |waits: bool| all.iter().filter(|p| p.waits == waits).map(Piece::long).sum::<Micros>();
            let waited = if sum(true) < SECOND { Html::new() } else { words(short(sum(true))) };
            (bars(*from, *to, waits, class, scale), words(short(sum(false))), waited)
        }
    };
    let class = if failed { "ln step bad" } else { "ln step" };
    with("div", class, Html::from(row(name.into(), track, worked, waited)))
}

/// The sign of an ending, and its word for whoever can't see the colour.
fn mark(outcome: &Outcome) -> Html {
    let word = with("span", look::FOR_READER, words(outcome.word()));
    with("span", &format!("ico {}", outcome.look()), [icon(outcome.look()), word])
}

#[cfg(test)]
#[path = "timeline_tests.rs"]
mod tests;
