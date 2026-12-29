//! Everything that ran, by machine, each on its place in the time. [`Scale::at`] is the one way from a time to its place.

use super::super::model::Micros;
use super::super::report::{Here, Job, Machine, Outcome, Report, Step, WaitedFor, look};
use super::head::{name_of, tally};
use super::{Clock, NOT_KNOWN, folded, icon, known, list, not_known, paragraph, with, words};
use crate::shown::{Known, Shown, count, said};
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

/// The steps of the landing.
fn landing_steps(report: &Report) -> &[Step] {
    match &report.here {
        Here::Landing { steps, .. } => steps,
        _ => &[],
    }
}

fn first_step(report: &Report) -> Option<Micros> {
    // A step without a time has no place, and its row says so
    let times = landing_steps(report).iter().map(|s| s.started.as_ref().ok().copied().flatten());
    times.flatten().min()
}

/// When a landing began that took this run although it was over: another start of it, or somebody, had made it. Hours can lie between them.
pub fn used_again(report: &Report) -> Option<Micros> {
    // conformance: dropped-error — without the end of the run nobody can say it, and the first number of the page has the reason
    let ended = report.ended().ok()?;
    first_step(report).filter(|first| *first > ended)
}

/// When the page begins: with the first step of this machine or with the run. `None` when nobody knows when the run was made.
pub fn begin(report: &Report) -> Option<Micros> {
    let first = first_step(report).filter(|_| used_again(report).is_none());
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
        let steps = if used_again(report).is_some() { &[] } else { landing_steps(report) };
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

    /// The time of the landing's own steps.
    fn of_landing(report: &Report, from: Micros) -> Scale {
        let steps = landing_steps(report);
        // As above
        let last = steps.iter().filter_map(|s| s.ended.as_ref().ok().copied().flatten()).max();
        let open = steps.iter().any(|s| s.outcome == Outcome::Open);
        let to = if open { report.run.as_of } else { last.unwrap_or(from) };
        Scale {
            from,
            to: to.max(from + SECOND),
        }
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

    /// The distance between two marks of the clock.
    fn every(self) -> Micros {
        let long = self.to - self.from;
        let day = 1440 * MINUTE;
        let fits = TICKS.into_iter().find(|t| long / t < MOST_TICKS);
        fits.unwrap_or(day * (long / (MOST_TICKS * day) + 1))
    }

    /// The marks of the clock, at whole minutes where there is room.
    fn ticks(self) -> Vec<Micros> {
        let every = self.every();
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

/// The section, in the largest form that takes at most `room` bytes.
pub fn section(report: &Report, clock: Clock, room: usize) -> Html {
    let quiet = with(
        "span",
        look::QUIET,
        [
            words("Times are "),
            clock.name(),
            words(". A tap on a job shows its steps and its log."),
        ],
    );
    let head = with("div", look::SECTION_HEAD, [Html::fixed("<h2>Everything that ran</h2>"), quiet]);
    let inner = match Scale::of(report) {
        Some(scale) => {
            let draw = |form: Form| chart(report, clock, scale, form);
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

fn chart(report: &Report, clock: Clock, scale: Scale, form: Form) -> Html {
    let mut out = axis(scale, clock);
    let again = used_again(report);
    if again.is_none() {
        out.push(landing(report, scale));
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
            .map(|at| job_row(report, clock, *at, scale, form))
            .collect::<Html>();
        if shown < jobs.len() {
            let more = count(jobs.len() - shown, "more job is", "more jobs are");
            rows.push(paragraph(words(format!(
                "{more} not shown, because the page would be too long. The CI run lists them."
            ))));
        }
        let curve = of().find_map(|j| busy(report, j, scale)).unwrap_or_default();
        out.push(lane(name, what, [curve, rows]));
    }
    if form.steps != Steps::All {
        out.push(paragraph(words(
            "This run is so long that some steps are left out here. The logs have them.",
        )));
    }
    out.push(key(report));
    let mut all = with("div", "box chart", out);
    if let Some(began) = again {
        // Hours can lie between the two, and on one clock both would shrink to lines.
        let own = Scale::of_landing(report, began);
        all.push(paragraph(words(
            "The landing began after this run had ended. Its steps have a clock of their own.",
        )));
        all.push(with("div", "box chart", [axis(own, clock), landing(report, own)]));
    }
    all
}

fn axis(scale: Scale, clock: Clock) -> Html {
    // The page's script reads there which time it can zoom into
    let of = format!("{} {}", scale.from / 1000, scale.to / 1000);
    Html::element("div", &[(Attribute::Class, "axis"), (Attribute::DataOf, &of)], ticks(scale, clock))
}

/// The steps of the landing on this machine.
fn landing(report: &Report, scale: Scale) -> Html {
    let Here::Landing { steps, gaps, .. } = &report.here else {
        return Html::new();
    };
    // Most steps of a landing take no time worth a look; those that do, and every one that did not go well, stand open.
    let (short, shown): (Vec<&Step>, Vec<&Step>) = steps.iter().partition(|s| is_short(s));
    let draw = |of: Vec<&Step>| {
        of.into_iter()
            .map(|s| step_row(s, landing_step(&s.name), scale, &waiting(s, scale)))
            .collect::<Html>()
    };
    let head = format!("{} that took under {} s each", count(short.len(), "step", "steps"), SHORT / SECOND);
    let fold = if short.is_empty() { Html::new() } else { folded(head, draw(short)) };
    let rows: Html = [draw(shown), fold].into();
    let missing = gaps
        .iter()
        .map(|g| paragraph([said(&g.what), words(": "), said(&g.why)]))
        .collect::<Html>();
    lane(
        words("This machine"),
        count(steps.len(), "step of the landing", "steps of the landing"),
        [rows, missing],
    )
}

/// How busy the machine of `job` was; nothing when no reading says it.
fn busy(report: &Report, job: &Job, scale: Scale) -> Option<Html> {
    // The line of the machine itself has the reason
    let machine = &job.machine.as_ref().ok()?.as_ref()?.name;
    let machines = report.load.as_ref().and_then(|l| l.machines.as_ref());
    // conformance: dropped-error — the warnings' section and the job's own lines have the reasons
    let of = machines.ok()?.iter().find(|c| c.machine == *machine)?;
    let track = super::load::curve(of, &scale.style(of.from, of.to));
    let name = with("span", "x mut", words("Busy processors"));
    Some(with("div", "ln load", row(name, track, super::load::most(of), Html::new())))
}

fn lane(name: Html, what: String, rows: [Html; 2]) -> Html {
    let head = with(
        "div",
        "lane-head",
        [Html::element("h3", &[], name), with("span", look::QUIET, words(what))],
    );
    with("div", "lanes", [head, rows.into()])
}

/// What a step of the landing does, in words. The name in its events is for programs.
fn landing_step(name: &Shown) -> Html {
    let all = [
        ("preflight", "Try the merges of the whole queue"),
        ("fetch", "Fetch from the server"),
        ("head", "Look at the branch's head"),
        ("prepare", "Make the folder for the landing ready"),
        ("merge-main", "Merge main into the branch"),
        ("tree-tool", "Get the tool of the merged code"),
        ("prerequisites", "Install what the checks need"),
        ("merge-check", "Check that the merge lost nothing"),
        ("number-rules", "Number the new rules"),
        ("release-growth", "Delete exceptions that are no longer needed"),
        ("push-check", "Check before the push"),
        ("push-branch", "Push the branch"),
        ("overlap", "Prepare the next branch"),
        ("verdict", "Read how the run ended"),
        ("failed-only-round", "Run only what failed"),
        ("dispatch", "Start the run"),
        ("cancel-run", "Cancel the run"),
        ("wait", "Wait for the run"),
        ("rerun", "Run failed jobs again"),
        ("rule54-gates", "Decide which installers must be built"),
        ("rule54", "Build installers, if any are needed"),
        ("nightly-hold", "Look at the last nightly run"),
        ("landing-held", "Ask whether it may land"),
        ("push-main", "Put the branch on main"),
        ("confirm", "Confirm that main moved"),
        ("fix-items", "Note what is left to repair"),
        ("front", "Install the new tool"),
        ("clean", "Remove the branch's worktrees"),
        ("leftovers", "List the branches that are left"),
    ];
    let known = all.into_iter().find(|(of, _)| *of == name.as_str());
    known.map_or_else(|| said(name), |(_, text)| words(text))
}

/// While a landing waits for the run, it does nothing else.
fn waiting(step: &Step, scale: Scale) -> Vec<(Micros, Micros)> {
    // A step without a time has no bar, and its row says why
    let from = step.started.as_ref().ok().copied().flatten();
    let from = from.filter(|_| step.name.as_str() == crate::runs::landing_events::WAIT);
    from.map(|from| (from, scale.to)).into_iter().collect()
}

fn is_short(step: &Step) -> bool {
    let took = match (&step.started, &step.ended) {
        (Ok(Some(from)), Ok(Some(to))) => Some(to - from),
        _ => None,
    };
    step.outcome == Outcome::Passed && took.is_some_and(|t| t < SHORT)
}

fn ticks(scale: Scale, clock: Clock) -> Html {
    let mark = |at: Micros| {
        let left = format!("left:{}", percent(scale.at(at)));
        // Marks that are closer than a minute would say the same without their seconds
        let time = if scale.every() < MINUTE {
            clock.seconds(at)
        } else {
            clock.minutes(at)
        };
        Html::element("i", &[(Attribute::Style, &left)], time)
    };
    with("div", "lay", scale.ticks().into_iter().map(mark).collect::<Html>())
}

fn key(report: &Report) -> Html {
    let one = |class: &str, text: &'static str| -> Html {
        let bar = with("i", &format!("bar {class}"), Html::new());
        Html::element("span", &[], [bar, words(text)])
    };
    let some = |wanted: bool, class, text| if wanted { one(class, text) } else { Html::new() };
    let unsure = report.jobs.iter().any(|j| unsure_from(j).is_some());
    // Without the curves there is nothing to explain, and the warnings' section has the reason
    let curves = report
        .load
        .as_ref()
        .ok()
        .and_then(|l| l.machines.as_ref().ok())
        .is_some_and(|m| !m.is_empty());
    let all = [
        one("p", "decided the end"),
        one("", "other work"),
        one("w", "waited"),
        one("bad", "failed"),
        some(report.is_open(), "o", "still goes on"),
        some(unsure, "u", "worked or waited, not known which"),
        words(if curves {
            "Where the busy processors have a gap, nobody looked. "
        } else {
            ""
        }),
        words(
            "The two numbers of a row are how long it worked and how long it waited. A step without a sign passed. In brackets behind a job's name \
             stand its system, its part or what it is about.",
        ),
    ];
    with("div", "key", all)
}

/// The bars of these pieces. The last one of something that still goes on has an open end.
fn bars(all: &[Piece], class: &str, open: bool, scale: Scale) -> Html {
    let one = |(n, p): (usize, &Piece)| {
        let waits = if p.waits { " w" } else { "" };
        let end = if open && n + 1 == all.len() { " o" } else { "" };
        let class = format!("bar{waits}{end} {class}");
        Html::element(
            "i",
            &[(Attribute::Class, &class), (Attribute::Style, &scale.style(p.from, p.to))],
            Html::new(),
        )
    };
    all.iter().enumerate().map(one).collect()
}

/// From when on nobody knows whether a job worked or waited: a wait began, and its end is not in the log.
fn unsure_from(job: &Job) -> Option<Micros> {
    // A log that can't be read gives no such time, and the row says that the wait is not known
    let waits = job.waits.as_deref().unwrap_or_default();
    waits.iter().filter(|w| w.to.is_err()).map(|w| w.from).min()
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

fn job_row(report: &Report, clock: Clock, at: usize, scale: Scale, form: Form) -> Html {
    let Some(job) = report.jobs.get(at) else { return Html::new() };
    // The section of the chain says why nobody knows it
    let links = report.chain.as_ref().ok().map(|c| c.links.as_slice()).unwrap_or_default();
    let nth = links.iter().position(|l| l.job.0 == at);
    let number = nth.map(|n| with("span", "no", words((n + 1).to_string()))).unwrap_or_default();
    let name = [
        mark(&job.outcome, job.outcome.look()),
        number,
        with("span", "x", said(&name_of(job))),
    ];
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
            let unsure = unsure_from(job);
            let sure = job.waits.is_ok() && unsure.is_none();
            let waited = match (sure && ready.is_ok(), sum(true)) {
                (false, _) => Html::fixed(NOT_KNOWN),
                (true, w) if w < SECOND => Html::new(),
                (true, w) => words(short(w)),
            };
            let mut track = bars(&all, class, job.outcome == Outcome::Open, scale);
            if let Some(from) = unsure {
                let style = scale.style(from, to);
                let look = [(Attribute::Class, "bar u"), (Attribute::Style, style.as_str())];
                track.push(Html::element("i", &look, Html::new()));
            }
            let most = if sure { "" } else { "at most " };
            (track, words(format!("{most}{}", short(sum(false)))), waited)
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
    let mut inner = about(report, clock, job, &ready);
    if steps {
        let waits = inner_waits(job);
        inner.push(
            job.steps
                .iter()
                .map(|s| step_row(s, super::time::step(&s.name), scale, &waits))
                .collect::<Html>(),
        );
    }
    let class = if job.outcome == Outcome::Failed { "row bad" } else { "row" };
    [with("details", class, [head, inner]), Html::fixed("\n")].into()
}

/// What a job's bar doesn't say.
fn about(report: &Report, clock: Clock, job: &Job, ready: &Known<Micros>) -> Html {
    let name = |at: usize| {
        report
            .jobs
            .get(at)
            .map_or_else(|| words("a job that this page does not have"), |j| said(&name_of(j)))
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
            let what = match &w.on {
                WaitedFor::Room => words(super::chain::ROOM),
                WaitedFor::Other(work) => [words("for another job that was "), said(&work.what)].into(),
            };
            let from = clock.seconds(w.from);
            match &w.to {
                Ok(to) => [
                    words("From "),
                    from,
                    words(" to "),
                    clock.seconds(*to),
                    words(" it waited "),
                    what,
                    words("."),
                ]
                .into(),
                Err(why) => [
                    words("It began to wait at "),
                    from,
                    words(" "),
                    what,
                    words(". Until when is "),
                    not_known(why),
                    words("."),
                ]
                .into(),
            }
        })),
        Err(why) => lines.push([words("Whether it waited for others is "), not_known(why)].into()),
    }
    // Without the section the warnings' place has the reason
    let load = report
        .load
        .as_ref()
        .ok()
        .and_then(|l| l.jobs.iter().find(|l| report.jobs.get(l.job.0) == Some(job)));
    lines.extend(load.into_iter().flat_map(super::load::lines));
    if job.outcome != Outcome::Passed {
        match &job.last_line {
            Ok(Some(last)) => lines.push(
                [
                    words("Its last line, at "),
                    known(&last.at, |at| clock.seconds(*at)),
                    words(": "),
                    said(&last.text),
                ]
                .into(),
            ),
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
        o if job.started == Ok(None) => words(format!("{}.", not_begun(o))),
        o => words(format!("{}.", o.word())),
    }
}

/// The word for an ending of something that has no beginning.
fn not_begun(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Open => "Not begun yet",
        o => o.word(),
    }
}

fn step_row(step: &Step, name: Html, scale: Scale, waits: &[(Micros, Micros)]) -> Html {
    // Most steps passed: a sign at each of them would hide the others and take most of the page.
    let sign = if step.outcome == Outcome::Passed {
        Html::new()
    } else {
        // The server gives no reason for any step that was left out, so that is nothing to look into.
        let left_out = matches!(step.outcome, Outcome::DidNotRun(_));
        mark(&step.outcome, if left_out { look::SKIPPED } else { step.outcome.look() })
    };
    let name = [sign, with("span", "x", name)];
    let failed = step.outcome == Outcome::Failed;
    let class = if failed { "bad" } else { "" };
    let (track, worked, waited) = match (&step.started, &step.ended) {
        (Err(why), _) | (_, Err(why)) => (not_known(why), Html::new(), Html::new()),
        // The server gives a step that did not run the time at which its turn came.
        _ if matches!(step.outcome, Outcome::DidNotRun(_)) => (with("span", "txt", words(step.outcome.word())), Html::new(), Html::new()),
        (Ok(None), _) => (with("span", "txt", words(not_begun(&step.outcome))), Html::new(), Html::new()),
        (Ok(Some(_)), Ok(None)) if step.outcome != Outcome::Open => {
            (with("span", "txt", words(step.outcome.word())), Html::new(), Html::new())
        }
        (Ok(Some(from)), Ok(to)) => {
            // The drawing of a run that still goes ends now
            let all = pieces(*from, to.unwrap_or(scale.to), waits);
            let sum = |waits: bool| all.iter().filter(|p| p.waits == waits).map(Piece::long).sum::<Micros>();
            let waited = if sum(true) < SECOND { Html::new() } else { words(short(sum(true))) };
            // Of a step that only waited, a "0:00" of work says nothing
            let only = sum(true) >= SECOND && sum(false) < SECOND;
            let worked = if only { Html::new() } else { words(short(sum(false))) };
            (bars(&all, class, to.is_none(), scale), worked, waited)
        }
    };
    let class = if failed { "ln step bad" } else { "ln step" };
    with("div", class, Html::from(row(name.into(), track, worked, waited)))
}

/// The sign of an ending, and its word for whoever can't see the colour.
fn mark(outcome: &Outcome, look: &'static str) -> Html {
    let word = with("span", look::FOR_READER, words(outcome.word()));
    with("span", &format!("ico {}", look), [icon(look), word])
}

#[cfg(test)]
#[path = "timeline_tests.rs"]
mod tests;
