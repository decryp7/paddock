//! How the machines of a run were while a test of it failed: every machine of the run side by side, from the readings the launcher wrote into
//! the jobs' records. Pure. It names no cause: two machines of a run can share one computer, and nothing in the records says which do.
//!
//! A reading is about the time since the one before it, so the readings that count are those whose time touches the test's. The clocks of two
//! machines can be some seconds apart.

use super::log::clock;
use super::model::{Micros, human};
use super::programs::{DiskAnswers, JobPrograms, StepView, disk_text, partly, size};
use paddock_run::programs::{DiskAnswer, Hundredths, Sample};
use paddock_run::room::{Limits, Seen};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// From here on a time without a reading is said. The launcher itself lets up to 10 s pass between two.
const GAP: Micros = 20_000_000;
/// How many times are shown of one job; tests that failed at the same time share one.
const MOMENTS: usize = 3;
/// How many machines, and how many jobs of one, are named.
const NAMED: usize = 12;
const JOBS: usize = 3;

/// A test that failed, by the first of its tries that did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedTest {
    /// Its name.
    pub test: String,
    /// When that try began and ended.
    pub ran: (Micros, Micros),
}

/// A job of the run, and what is known of its machine.
pub struct JobOn<'a> {
    /// Its name.
    pub job: &'a str,
    /// The machine, by the name the server gives it.
    pub machine: Option<&'a str>,
    /// When it ran.
    pub ran: (Option<Micros>, Option<Micros>),
    /// Its record, or why there is none.
    pub record: Result<&'a JobPrograms, &'a str>,
}

/// The least and the most that readings say.
type Range<T> = Option<(T, T)>;

fn widen<T: Copy + Ord>(range: &mut Range<T>, v: Option<T>) {
    if let Some(v) = v {
        *range = Some(range.map_or((v, v), |(a, b)| (a.min(v), b.max(v))));
    }
}

/// One machine during one time.
#[derive(Debug, Default, PartialEq, Eq)]
struct Machine<'a> {
    jobs: Vec<&'a str>,
    readings: usize,
    /// Its processors, and how many of them were busy.
    cores: Option<u64>,
    busy: Range<Hundredths>,
    pressure: Range<Hundredths>,
    memory: Option<u64>,
    free: Range<u64>,
    disk: DiskAnswers,
    /// The longest time in which one of its steps had no reading.
    gap: Option<Micros>,
    /// The time its readings are about, piece by piece.
    seen: Vec<(Micros, Micros)>,
    /// Over the whole run: from when to when each of its steps ran, and every look at it.
    steps: Vec<(Micros, Micros)>,
    looks: Vec<Micros>,
    /// The readings that say that it was full, and those that say that it was not.
    full: usize,
    not_full: usize,
    /// What was full: the memory, the processors.
    of: (bool, bool),
    /// How many readings say nothing of the processors, of the time that work waited for one, and of the memory.
    without: [usize; 3],
    /// A part of the record of a job that ran on it then is missing.
    cut: bool,
    /// A step with a record was under way then.
    under_way: bool,
}

/// How a machine was, as far as it is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Was {
    Full,
    NotFull,
    NotKnown,
}

impl<'a> Machine<'a> {
    fn add(&mut self, step: &StepView, (from, to): (Micros, Micros)) {
        self.looks.extend(step.readings.iter().map(|(at, _)| *at));
        let mut before = step.at;
        let mut gap = 0;
        for (at, s) in &step.readings {
            if *at >= from && before <= to {
                gap = gap.max(at - before);
                // With lines missing, the reading before this one may be one of them, and it may have said something else.
                if step.whole() {
                    self.seen.push((before, *at));
                }
                self.reading(step, s);
            }
            before = *at;
        }
        // After the last one: up to the step's end, when the record has it.
        // says-none: a step without an end in its record may have gone on, and then nothing is known from its last reading on
        let end = step.end.as_ref().map_or(to, |e| {
            step.at
                .saturating_add(Micros::try_from(e.duration_ms.saturating_mul(1000)).unwrap_or(Micros::MAX))
        });
        if end >= from && before <= to {
            gap = gap.max(end - before);
        }
        self.steps.push((step.at, step.end.as_ref().map_or(Micros::MAX, |_| end)));
        if end >= from && step.at <= to {
            self.under_way = true;
            self.cut |= step.lines_missing();
        }
        self.gap = self.gap.max((gap >= GAP).then_some(gap));
    }

    fn reading(&mut self, step: &StepView, s: &Sample) {
        self.readings += 1;
        self.cores = self.cores.or(step.cores);
        self.memory = self.memory.or(step.memory);
        // conformance: dropped-error — a number that no reading has is not in the line, and the machine is then not called "not full"
        let (busy, free) = (s.cores_busy.ok(), s.free_bytes.ok());
        widen(&mut self.busy, busy);
        widen(&mut self.free, free);
        let not = [busy.is_none(), s.pressure.is_err(), free.is_none()];
        std::iter::zip(&mut self.without, not).for_each(|(n, not)| *n += usize::from(not));
        // conformance: dropped-error — only Linux has it
        widen(&mut self.pressure, s.pressure.ok());
        self.disk.add(s.disk_answer);
        // The one rule for a full machine is that of the wait before a heavy step.
        let seen = Seen {
            idle: busy.zip(step.cores).map(|(b, all)| 100.0 - f64::from(b.0) / all.max(1) as f64),
            memory_mb: free.map(|b| b >> 20),
        };
        if seen.full(&Limits::default()).is_some() {
            self.full += 1;
            // It names one cause, so each is asked alone.
            let alone = |idle, memory_mb| Seen { idle, memory_mb }.full(&Limits::default()).is_some();
            self.of.0 |= alone(None, seen.memory_mb);
            self.of.1 |= alone(seen.idle, None);
        } else if seen.idle.is_some() && seen.memory_mb.is_some() {
            self.not_full += 1;
        }
    }

    /// Whether the readings of all its steps together are about all of `from` to `to`.
    fn saw(&self, (from, to): (Micros, Micros)) -> bool {
        let mut seen = self.seen.clone();
        seen.sort_unstable();
        let known = seen
            .iter()
            .fold(from, |known, (a, b)| if *a <= known { known.max(*b) } else { known });
        known >= to
    }

    /// The longest time that touches `from` to `to` and in which no step of the machine had a reading, when it is [`GAP`] or more. A reading
    /// after it is only the middle of that time: something short in it can be missed.
    fn unseen(&self, (from, to): (Micros, Micros)) -> Option<Micros> {
        // The begin of a step is no look while another one runs. When none does, there is nothing else to count from: a test runs in its step.
        let alone = |begin: &Micros| !self.steps.iter().any(|(a, b)| a < begin && b >= begin);
        let begins = self.steps.iter().map(|(begin, _)| *begin).filter(alone);
        let mut looks: Vec<Micros> = self.looks.iter().copied().chain(begins).collect();
        looks.sort_unstable();
        let between = looks.windows(2).filter(|w| w[1] >= from && w[0] <= to).map(|w| w[1] - w[0]);
        between.max().filter(|gap| *gap >= GAP)
    }

    /// "Not full" needs readings about the whole time, "full" one reading.
    fn was(&self, ran: (Micros, Micros)) -> Was {
        if self.full > 0 {
            Was::Full
        } else if self.readings > 0 && self.not_full == self.readings && self.saw(ran) {
            Was::NotFull
        } else {
            Was::NotKnown
        }
    }

    fn text(&self) -> String {
        let mut out = Vec::new();
        let [busy, pressure, memory] = self.without.map(|n| partly(n, self.readings));
        if self.readings == 0 && !self.under_way && !self.cut {
            // says-none: the records of its jobs are here and name each of their steps
            out.push("no step with a record was under way on it then, so nobody looked at it".to_string());
        } else if self.readings == 0 {
            out.push("not measured: there is no reading of it".to_string());
        } else {
            let all = self.cores.map_or_else(String::new, |n| format!(" of {n}"));
            out.push(match self.busy {
                Some(b) => format!("processors busy {}{all}{busy}", range(b, number)),
                None => "processors not measured".into(),
            });
            out.extend(
                self.pressure
                    .map(|p| format!("work waited for one {} % of the time{pressure}", range(p, number))),
            );
            let all = self.memory.map_or_else(String::new, |b| format!(" of {}", size(b)));
            out.push(match self.free {
                Some(f) => format!("memory free {}{all}{memory}", range(f, size)),
                None => "memory not measured".into(),
            });
            let disk = match self.disk.longest {
                Some(d @ DiskAnswer::After(_)) => format!("the disk answered within {}", disk_text(d)),
                // says-none: the reading itself says that a test of the disk was open
                Some(DiskAnswer::NotYet(m)) => format!("no answer of the disk for {}", human(Micros::try_from(m).unwrap_or(Micros::MAX))),
                None => "the disk not measured".into(),
            };
            out.push(disk + &self.disk.gaps());
            if self.full > 0 {
                let what = match self.of {
                    (true, true) => "memory and processors",
                    (true, false) => "memory",
                    _ => "processors",
                };
                out.push(format!("full ({what}) at {} of {} readings", self.full, self.readings));
            }
        }
        if self.cut {
            out.push("a part of its record is missing, so it may have been fuller".into());
        }
        out.extend(self.gap.map(|g| format!("a step of it without a reading for {}", human(g))));
        out.join("; ")
    }

    fn json(&self, name: &str) -> Value {
        let both = |r: Range<Hundredths>| r.map(|(a, b)| json!([f64::from(a.0) / 100.0, f64::from(b.0) / 100.0]));
        json!({
            "machine": name, "jobs": self.jobs, "readings": self.readings, "processors": self.cores, "busy": both(self.busy),
            "waitedPercent": both(self.pressure), "memoryBytes": self.memory, "freeBytes": self.free.map(|(a, b)| json!([a, b])),
            "disk": self.disk.json(),
            "noReadingForMicros": self.gap, "fullReadings": self.full, "memoryFull": self.of.0, "processorsFull": self.of.1,
            "recordNotWhole": self.cut, "readingsWithoutProcessors": self.without[0], "readingsWithoutPressure": self.without[1], "readingsWithoutMemory": self.without[2],
        })
    }
}

/// `3.5 to 10`, or the one number when both are the same.
fn range<T: Copy>((least, most): (T, T), text: impl Fn(T) -> String) -> String {
    let (a, b) = (text(least), text(most));
    if a == b { a } else { format!("{a} to {b}") }
}

/// With one place behind the point, and none when there is nothing in it.
fn number(h: Hundredths) -> String {
    let text = format!("{:.1}", f64::from(h.0) / 100.0);
    text.strip_suffix(".0").map_or(text.clone(), String::from)
}

/// The tests of a job by the time they ran in: tests whose times touch are one group.
fn moments(red: &[RedTest]) -> Vec<((Micros, Micros), Vec<&RedTest>)> {
    let mut red: Vec<&RedTest> = red.iter().collect();
    red.sort_by_key(|t| t.ran);
    let mut out: Vec<((Micros, Micros), Vec<&RedTest>)> = Vec::new();
    for t in red {
        match out.last_mut() {
            Some((ran, tests)) if t.ran.0 <= ran.1 => {
                ran.1 = ran.1.max(t.ran.1);
                tests.push(t);
            }
            _ => out.push((t.ran, vec![t])),
        }
    }
    out
}

/// One time in which tests of a job failed, as every machine of the run was then. The texts are neither masked nor cut.
#[derive(Debug, Clone, PartialEq)]
pub struct AtRed {
    /// From when to when.
    pub ran: (Micros, Micros),
    /// The tests that ran then and failed.
    pub tests: Vec<String>,
    /// The machines; `None` after the first [`MOMENTS`] times, for which nobody works them out.
    pub machines: Option<Machines>,
}

/// The machines of a run at one time.
#[derive(Debug, Clone, PartialEq)]
pub struct Machines {
    /// Each in one line, the job's own first.
    pub lines: Vec<String>,
    /// The jobs that ran then and have no record, and why.
    pub unread: Vec<String>,
    /// What the numbers say, when they say it.
    pub sentence: Option<String>,
    /// Each for a program, in the order of `lines`.
    values: Vec<Value>,
}

/// Machines with these texts, for the tests of the page.
#[cfg(test)]
pub fn sample(lines: &[&str], unread: &[&str], sentence: Option<&str>) -> Machines {
    let texts = |of: &[&str]| of.iter().map(ToString::to_string).collect();
    Machines {
        lines: texts(lines),
        unread: texts(unread),
        sentence: sentence.map(Into::into),
        values: Vec::new(),
    }
}

/// How every machine of the run was while the tests `red` of the job `own` failed, by time.
pub fn at_red(all: &[JobOn<'_>], own: &str, red: &[RedTest]) -> Vec<AtRed> {
    let of = |(i, (ran, tests)): (usize, ((Micros, Micros), Vec<&RedTest>))| AtRed {
        ran,
        tests: tests.iter().map(|t| t.test.clone()).collect(),
        machines: (i < MOMENTS).then(|| machines_of(all, own, ran)),
    };
    moments(red).into_iter().enumerate().map(of).collect()
}

fn machines_of(all: &[JobOn<'_>], own: &str, ran: (Micros, Micros)) -> Machines {
    let (machines, unread) = side_by_side(all, ran);
    let of = |m: &Machine<'_>| m.jobs.contains(&own);
    let mut order: Vec<(&String, &Machine<'_>)> = machines.iter().collect();
    order.sort_by_key(|(_, m)| !of(m));
    let line = |(name, m): &(&String, &Machine<'_>)| {
        let jobs = m.jobs.iter().filter(|j| **j != own).copied().collect::<Vec<_>>();
        let more = jobs.len().saturating_sub(JOBS);
        let this = if of(m) { vec!["this job"] } else { Vec::new() };
        let named: Vec<&str> = this.into_iter().chain(jobs.iter().take(JOBS).copied()).collect();
        let more = if more > 0 { format!(", {more} more") } else { String::new() };
        format!("{name} ({}{more}): {}", named.join(", "), m.text())
    };
    let mine = order.iter().find(|(_, m)| of(m));
    let was = mine.map_or(Was::NotKnown, |(_, m)| m.was(ran));
    let unseen = mine.and_then(|(_, m)| m.unseen(ran));
    let others: Vec<&str> = order
        .iter()
        .filter(|(_, m)| !of(m) && m.was(ran) == Was::Full)
        .map(|(name, _)| name.as_str())
        .collect();
    Machines {
        lines: order.iter().map(line).collect(),
        sentence: sentence(was, unseen, &others),
        values: order.iter().map(|(name, m)| m.json(name)).collect(),
        unread,
    }
}

/// [`at_red`] as lines.
pub fn lines(at: &[AtRed]) -> Vec<String> {
    let mut text = Vec::new();
    let only = at.iter().map(|a| a.tests.len()).sum::<usize>() == 1;
    for a in at {
        let Some(m) = &a.machines else { continue };
        let what = match a.tests.as_slice() {
            _ if only => "while the test ran and failed".into(),
            [one] => format!("while {one} ran and failed"),
            many => format!("while {} of these tests ran and failed", many.len()),
        };
        text.push(format!("the machines from {} to {} UTC, {what}:", clock(a.ran.0), clock(a.ran.1)));
        text.extend(m.lines.iter().take(NAMED).map(|l| format!("  {l}")));
        if m.lines.len() > NAMED {
            text.push(format!("  and {} more machines", m.lines.len() - NAMED));
        }
        if !m.unread.is_empty() {
            let more = m.unread.len().saturating_sub(JOBS);
            let more = if more > 0 { format!("; and {more} more") } else { String::new() };
            text.push(format!(
                "  not known of {} jobs that ran then: {}{more}",
                m.unread.len(),
                m.unread[..m.unread.len().min(JOBS)].join("; ")
            ));
        }
        text.extend(m.sentence.iter().map(|s| format!("  {s}")));
    }
    let not_shown = at.iter().filter(|a| a.machines.is_none()).count();
    if not_shown > 0 {
        text.push(format!(
            "tests failed at {not_shown} more times; the machines are not shown for them"
        ));
    }
    text
}

/// [`at_red`] for a program.
pub fn json(at: &[AtRed]) -> Value {
    let row = |a: &AtRed| {
        let m = a.machines.as_ref()?;
        Some(json!({
            "fromMicros": a.ran.0, "toMicros": a.ran.1, "tests": a.tests, "machines": m.values, "notKnown": m.unread, "sentence": m.sentence,
        }))
    };
    at.iter().filter_map(row).collect()
}

/// What the numbers say in a sentence; `None` when they do not say it. `unseen`: for so long nobody looked at this machine.
fn sentence(mine: Was, unseen: Option<Micros>, full_others: &[&str]) -> Option<String> {
    match mine {
        Was::Full => Some("This machine was full at some of its readings.".into()),
        Was::NotFull if !full_others.is_empty() => {
            let named = full_others[..full_others.len().min(JOBS)].join(", ");
            Some(match unseen {
                None => format!("This machine was not full at any of its readings, but another one of this run was: {named}."),
                Some(long) => format!(
                    "This machine was not full at any of its readings, but for {} nobody looked at it. Another one of this run was full: {named}.",
                    human(long)
                ),
            })
        }
        Was::NotFull | Was::NotKnown => None,
    }
}

/// Every machine with a job that ran during `ran`, and the jobs that ran then and have no record.
fn side_by_side<'a>(all: &[JobOn<'a>], ran: (Micros, Micros)) -> (BTreeMap<String, Machine<'a>>, Vec<String>) {
    let mut machines: BTreeMap<String, Machine<'a>> = BTreeMap::new();
    let mut unread = Vec::new();
    for j in all {
        // A job without a start or an end may have run then.
        if j.ran.0.is_some_and(|at| at > ran.1) || j.ran.1.is_some_and(|at| at < ran.0) {
            continue;
        }
        let record = match j.record {
            Ok(record) => record,
            Err(why) => {
                unread.push(format!("{}: {why}", j.job));
                continue;
            }
        };
        let name = j.machine.map_or_else(|| format!("the machine of {}", j.job), String::from);
        let m = machines.entry(name).or_default();
        m.jobs.push(j.job);
        m.cut |= record.lacks_a_step();
        for step in &record.steps {
            m.add(step, ran);
        }
    }
    (machines, unread)
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_run::programs::{End, Judge, Left, Looks, Outcome, Unread, Used};

    const S: Micros = 1_000_000;

    /// How the machines were, as lines and for a program.
    fn at_red(all: &[JobOn<'_>], own: &str, red: &[RedTest]) -> (Vec<String>, Value) {
        let at = super::at_red(all, own, red);
        (lines(&at), super::json(&at))
    }

    /// A reading: its second, the busy processors in hundredths, the free GiB.
    type R = (Micros, Option<u32>, Option<u64>);

    fn sample(busy: Option<u32>, free: Option<u64>) -> Sample {
        let not = Err(Unread::NotOffered);
        Sample {
            cores_busy: busy.map(Hundredths).ok_or(Unread::Failed),
            free_bytes: free.map(|g| g << 30).ok_or(Unread::Failed),
            pressure: Err(Unread::NotOffered),
            other_cores: Err(Unread::NotOffered),
            disk_free_bytes: not,
            step_programs: not,
            step_threads: not,
            all_programs: not,
            all_threads: not,
            disk_answer: Err(Unread::NotOffered),
        }
    }

    /// A step that begins at second 0 and has no end in its record, with its readings.
    fn step(cores: Option<u64>, readings: &[R]) -> StepView {
        let mut step = StepView::empty("Tests", "test", Vec::new());
        step.cores = cores;
        step.readings = readings.iter().map(|(at, b, f)| (at * S, sample(*b, *f))).collect();
        step
    }

    /// The end of a step that ran `secs`.
    fn ended(secs: u64) -> End {
        End {
            left: Left::Code(0),
            outcome: Outcome::Ok,
            duration_ms: secs * 1000,
            used: Used {
                cpu_ms: Err(Unread::NotOffered),
                idle_ms: Err(Unread::NotOffered),
                peak_bytes: Err(Unread::NotOffered),
                read_bytes: Err(Unread::NotOffered),
                written_bytes: Err(Unread::NotOffered),
                output_bytes: Err(Unread::NotOffered),
                longest_quiet_ms: Err(Unread::NotOffered),
                last_sign: Err(Unread::NotOffered),
            },
            looks: Looks { taken: 1, not_measured: 0 },
            judge: Judge {
                found: Err(Unread::SwitchedOff),
                due: 0,
                looks: 0,
                not_measured: 0,
            },
        }
    }

    fn record(steps: Vec<StepView>) -> JobPrograms {
        let mut job = JobPrograms::default();
        job.steps = steps;
        job
    }

    fn on<'a>(job: &'a str, machine: &'a str, record: Result<&'a JobPrograms, &'a str>) -> JobOn<'a> {
        JobOn {
            job,
            machine: Some(machine),
            ran: (None, None),
            record,
        }
    }

    fn red(test: &str, from: Micros, to: Micros) -> RedTest {
        RedTest {
            test: test.into(),
            ran: (from * S, to * S),
        }
    }

    /// Run 12655 from 04:53:29 on, at second 100: the times and the processors as they stand in its records.
    #[test]
    fn run_12655_says_that_not_this_machine_but_another_one_was_full() {
        let red = [red("parts a", 135, 155)];
        let windows = [
            (118, Some(393), Some(22)),
            (129, Some(807), Some(22)),
            (150, Some(995), Some(22)),
            (160, Some(345), Some(22)),
        ];
        let linux = [
            (128, Some(2913), Some(30)),
            (138, Some(3066), Some(30)),
            (143, Some(3108), Some(30)),
            (153, Some(3092), Some(30)),
            (159, Some(3058), Some(30)),
        ];
        let (own, other) = (record(vec![step(Some(16), &windows)]), record(vec![step(Some(32), &linux)]));
        let all = [on("tests", "small", Ok(&own)), on("apps", "large", Ok(&other))];
        let (text, json) = at_red(&all, "tests", &red);
        assert_eq!(
            text,
            [
                "the machines from 00:02:15 to 00:02:35 UTC, while the test ran and failed:",
                "  small (this job): processors busy 3.5 to 9.9 of 16; memory free 22.0 GiB; the disk not measured; a step of it without a reading for 21.0s",
                "  large (apps): processors busy 30.6 to 31.1 of 32; memory free 30.0 GiB; the disk not measured; full (processors) at 4 of 4 readings",
                "  This machine was not full at any of its readings, but for 21.0s nobody looked at it. Another one of this run was full: large.",
            ]
        );
        assert_eq!(json[0]["machines"][0]["noReadingForMicros"], json!(21 * S));
        // The same record seen from the other job.
        let (text, _) = at_red(&all, "apps", &red);
        assert_eq!(text.last().unwrap(), "  This machine was full at some of its readings.");
    }

    /// What is said of this machine beside one that was full. A time that no reading is about, and a number that is missing, is never "not full".
    #[test]
    fn a_machine_is_called_not_full_only_by_readings_about_the_whole_time() {
        let calm = (10, Some(300), Some(20));
        type Case<'a> = (&'a str, Option<u64>, Vec<R>, Option<&'a str>);
        let cases: Vec<Case<'_>> = vec![
            (
                "calm all the time",
                Some(16),
                vec![calm, (20, Some(300), Some(20))],
                Some("not full"),
            ),
            (
                "one reading was full",
                Some(16),
                vec![calm, (20, Some(1590), Some(20))],
                Some("was full"),
            ),
            ("no memory left", Some(16), vec![calm, (20, Some(300), Some(1))], Some("was full")),
            ("no reading at all", Some(16), vec![], None),
            ("the readings stop before the end", Some(16), vec![calm], None),
            ("a reading without its processors", Some(16), vec![calm, (20, None, Some(20))], None),
            ("a reading without its memory", Some(16), vec![calm, (20, Some(300), None)], None),
            ("nobody knows how many there are", None, vec![calm, (20, Some(300), Some(20))], None),
        ];
        let full = record(vec![step(Some(4), &[(10, Some(400), Some(20)), (20, Some(400), Some(20))])]);
        for (name, cores, readings, want) in cases {
            let own = record(vec![step(cores, &readings)]);
            let all = [on("tests", "small", Ok(&own)), on("apps", "large", Ok(&full))];
            let (text, json) = at_red(&all, "tests", &[red("parts a", 5, 15)]);
            let said = json[0]["sentence"].as_str();
            match want {
                Some(words) => assert!(said.is_some_and(|s| s.contains(words)), "{name}: {text:?}"),
                None => assert_eq!(said, None, "{name}: {text:?}"),
            }
        }
        // Two calm machines: only the numbers.
        let own = record(vec![step(Some(16), &[calm, (20, Some(300), Some(20))])]);
        let all = [on("tests", "small", Ok(&own)), on("apps", "large", Ok(&own))];
        assert_eq!(at_red(&all, "tests", &[red("parts a", 5, 15)]).1[0]["sentence"], Value::Null);
    }

    /// "Nobody looked" is said of the machine, not of one step: a reading of another job on it counts.
    #[test]
    fn a_long_time_without_a_look_is_said_in_the_sentence() {
        let calm = |at| (at, Some(300), Some(20));
        let full = record(vec![step(Some(4), &[(10, Some(400), Some(20)), (40, Some(400), Some(20))])]);
        let own = record(vec![step(Some(16), &[calm(1), calm(31), calm(36)])]);
        let said = |beside: &[Micros]| {
            let readings: Vec<R> = beside.iter().map(|at| calm(*at)).collect();
            let beside = record(vec![step(Some(16), &readings)]);
            let all = [
                on("tests", "small", Ok(&own)),
                on("lint", "small", Ok(&beside)),
                on("apps", "large", Ok(&full)),
            ];
            let (_, json) = at_red(&all, "tests", &[red("parts a", 5, 33)]);
            json[0]["sentence"].as_str().unwrap().to_string()
        };
        assert!(said(&[]).contains("but for 30.0s nobody looked at it. Another one of this run was full: large."));
        assert!(said(&[15]).ends_with("but another one of this run was: large."), "{}", said(&[15]));
        // Nobody asks about a time before the test.
        let steady = record(vec![step(Some(16), &[calm(1), calm(31), calm(36), calm(41), calm(46)])]);
        let all = [on("tests", "small", Ok(&steady)), on("apps", "large", Ok(&full))];
        let (text, _) = at_red(&all, "tests", &[red("parts a", 37, 44)]);
        assert!(!text.join("\n").contains("nobody looked"), "{text:?}");
        // A look shortly before the test counts, also when another step is the only one with a look that began earlier.
        let beside = record(vec![step(Some(16), &[calm(40)])]);
        let all = [
            on("tests", "small", Ok(&steady)),
            on("lint", "small", Ok(&beside)),
            on("apps", "large", Ok(&full)),
        ];
        let (text, _) = at_red(&all, "tests", &[red("parts a", 37, 44)]);
        assert!(
            text.last().unwrap().ends_with("but another one of this run was: large."),
            "{text:?}"
        );
        // It begins in the middle of that time and looks only at its end: that is no look before.
        let mut late = step(Some(16), &[calm(31)]);
        late.at = 15 * S;
        let late = record(vec![late]);
        let all = [
            on("tests", "small", Ok(&own)),
            on("lint", "small", Ok(&late)),
            on("apps", "large", Ok(&full)),
        ];
        let (text, _) = at_red(&all, "tests", &[red("parts a", 5, 33)]);
        assert!(text.last().unwrap().contains("for 30.0s nobody looked at it"), "{text:?}");
    }

    /// The last look was minutes ago because no step ran; the test's own step is looked at from its begin on.
    #[test]
    fn a_pause_before_the_step_of_the_test_is_no_time_that_nobody_looked() {
        let calm = |at| (at, Some(300), Some(20));
        let full = record(vec![step(Some(4), &[(300, Some(400), Some(20)), (320, Some(400), Some(20))])]);
        let mut early = step(Some(16), &[calm(10)]);
        early.end = Some(ended(11));
        let mut own = step(Some(16), &[calm(310), calm(320)]);
        own.at = 300 * S;
        let own = record(vec![early, own]);
        let all = [on("tests", "small", Ok(&own)), on("apps", "large", Ok(&full))];
        let (text, _) = at_red(&all, "tests", &[red("parts a", 302, 315)]);
        assert!(
            text.last().unwrap().ends_with("but another one of this run was: large."),
            "{text:?}"
        );
    }

    /// Which of the two was full: the numbers alone look like a mistake when 7 GiB are free.
    #[test]
    fn what_was_full_is_said() {
        let (memory, processors) = ((8, Some(20), Some(7)), (16, Some(1600), Some(20)));
        for (readings, says) in [
            (vec![memory], "full (memory) at 1 of 1 readings"),
            (vec![processors], "full (processors) at 1 of 1 readings"),
            (vec![memory, processors], "full (memory and processors) at 2 of 2 readings"),
            (vec![(8, Some(1600), Some(7))], "full (memory and processors) at 1 of 1 readings"),
        ] {
            let own = record(vec![step(Some(16), &readings)]);
            let (text, json) = at_red(&[on("tests", "small", Ok(&own))], "tests", &[red("parts a", 5, 15)]);
            assert!(text[1].contains(says), "{text:?}");
            // None of these readings has it.
            assert_eq!(json[0]["machines"][0]["readingsWithoutPressure"], readings.len(), "{json}");
        }
    }

    /// Of every machine, not only of the one of the red job.
    #[test]
    fn a_machine_with_lines_missing_is_not_shown_as_calm() {
        let calm = [(10, Some(300), Some(20)), (20, Some(300), Some(20))];
        let own = record(vec![step(Some(16), &calm)]);
        let mut of = step(Some(32), &calm);
        of.lose_a_line();
        let other = record(vec![of]);
        let all = [on("tests", "small", Ok(&own)), on("apps", "large", Ok(&other))];
        let (text, json) = at_red(&all, "tests", &[red("parts a", 5, 15)]);
        let says = "a part of its record is missing, so it may have been fuller";
        assert!(!text[1].contains(says) && text[2].contains(says), "{text:?}");
        let machines = &json[0]["machines"];
        assert_eq!(
            (&machines[0]["recordNotWhole"], &machines[1]["recordNotWhole"]),
            (&json!(false), &json!(true))
        );
    }

    /// Run 12822: both jobs of the machine built the tool, which is not a step with a record. Without a part of the record it isn't known.
    #[test]
    fn a_machine_without_a_recorded_step_at_that_time_says_so() {
        let mut later = step(Some(16), &[(50, Some(300), Some(20))]);
        later.at = 40 * S;
        let mut own = record(vec![later]);
        let line = |own: &JobPrograms| at_red(&[on("tests", "small", Ok(own))], "tests", &[red("parts a", 5, 15)]).0[1].clone();
        let says = "no step with a record was under way on it then, so nobody looked at it";
        assert!(line(&own).ends_with(says), "{}", line(&own));
        own.lose_a_step();
        assert!(
            line(&own).contains("not measured: there is no reading of it; a part of its record is missing"),
            "{}",
            line(&own)
        );
        // One was under way, and it has no reading.
        let quick = record(vec![step(Some(16), &[])]);
        assert!(line(&quick).contains("not measured: there is no reading of it"), "{}", line(&quick));
    }

    /// A number that only some readings have says so; the others may have been the full ones.
    #[test]
    fn a_number_that_some_readings_lack_says_how_many() {
        let readings = [(8, Some(300), None), (12, None, Some(20)), (16, Some(300), Some(20))];
        let mut own = record(vec![step(Some(16), &readings)]);
        let line = |own: &JobPrograms| at_red(&[on("tests", "small", Ok(own))], "tests", &[red("parts a", 5, 15)]).0[1].clone();
        let part = "(not measured in 1 of 3 readings)";
        let want = format!("processors busy 3 of 16 {part}; memory free 20.0 GiB {part}; the disk not measured");
        assert!(line(&own).ends_with(&want), "{}", line(&own));
        // A step of which nothing is here can have had readings too.
        own.lose_a_step();
        assert!(line(&own).ends_with("; a part of its record is missing, so it may have been fuller"));
    }

    /// A record with lines missing may miss the reading that said "full".
    #[test]
    fn a_machine_is_not_called_not_full_by_a_record_with_lines_missing() {
        let calm = [(10, Some(300), Some(20)), (20, Some(300), Some(20))];
        let full = record(vec![step(Some(4), &[(10, Some(400), Some(20)), (20, Some(400), Some(20))])]);
        for (missing, want) in [(false, true), (true, false)] {
            let mut of = step(Some(16), &calm);
            if missing {
                of.lose_a_line();
            }
            let own = record(vec![of]);
            let all = [on("tests", "small", Ok(&own)), on("apps", "large", Ok(&full))];
            let (_, json) = at_red(&all, "tests", &[red("parts a", 5, 15)]);
            assert_eq!(json[0]["sentence"].is_string(), want, "{missing}");
        }
    }

    /// The readings of two jobs on one machine are read as one machine's.
    #[test]
    fn a_job_beside_this_one_fills_what_its_own_readings_leave_open() {
        let calm = |at| (at, Some(300), Some(20));
        let own = record(vec![step(Some(16), &[calm(8)])]);
        let beside = record(vec![step(Some(16), &[calm(8), calm(16)])]);
        let full = record(vec![step(Some(4), &[(8, Some(400), Some(20)), (16, Some(400), Some(20))])]);
        let mut all = vec![
            on("tests", "small", Ok(&own)),
            on("lint", "small", Ok(&beside)),
            on("apps", "large", Ok(&full)),
        ];
        let said = |all: &[JobOn<'_>]| at_red(all, "tests", &[red("parts a", 5, 15)]).1[0]["sentence"].clone();
        assert!(said(&all).as_str().is_some_and(|s| s.contains("not full at any")));
        all.remove(1);
        assert_eq!(said(&all), Value::Null);
    }

    /// The disk: the longest answer, and one that never came.
    #[test]
    fn a_disk_that_does_not_answer_is_said_as_that() {
        for (answers, says) in [
            (
                [Ok(DiskAnswer::After(4_000)), Ok(DiskAnswer::After(900))],
                "the disk answered within 4 ms",
            ),
            (
                [Ok(DiskAnswer::After(4_000)), Ok(DiskAnswer::NotYet(12_000_000))],
                "no answer of the disk for 12.0s",
            ),
            (
                [Err(Unread::NoLook), Ok(DiskAnswer::After(4_000))],
                "the disk answered within 4 ms (not measured in 1 of 2 readings)",
            ),
            ([Err(Unread::NotOffered); 2], "the disk not measured"),
        ] {
            let mut of = step(Some(16), &[(8, Some(300), Some(20)), (16, Some(300), Some(20))]);
            for ((_, s), answer) in of.readings.iter_mut().zip(answers) {
                s.disk_answer = answer;
            }
            let own = record(vec![of]);
            let (text, value) = at_red(&[on("tests", "small", Ok(&own))], "tests", &[red("parts a", 5, 15)]);
            assert!(text[1].split("; ").any(|part| part.trim() == says), "{text:?}");
            let without = answers.iter().filter(|a| a.is_err()).count();
            assert_eq!(value[0]["machines"][0]["disk"]["readingsWithoutDiskAnswer"], without, "{value}");
        }
    }

    #[test]
    fn a_job_without_a_record_is_named_and_one_that_did_not_run_then_is_not() {
        let own = record(vec![step(Some(16), &[(20, Some(300), Some(20))])]);
        let mut early = on("early", "large", Err("it sent no record"));
        early.ran = (Some(0), Some(4 * S));
        let mut late = on("late", "large", Err("it sent no record"));
        late.ran = (Some(16 * S), None);
        let all = [
            on("tests", "small", Ok(&own)),
            on("apps", "large", Err("it sent no record")),
            early,
            late,
        ];
        let (text, _) = at_red(&all, "tests", &[red("parts a", 5, 15)]);
        assert_eq!(text[2], "  not known of 1 jobs that ran then: apps: it sent no record");
    }

    /// Tests that failed together share their time, and only a few times are shown.
    #[test]
    fn tests_of_one_time_share_it_and_the_rest_is_counted() {
        let own = record(vec![step(Some(16), &[(200, Some(300), Some(20))])]);
        let all = [on("tests", "small", Ok(&own))];
        let mut of = vec![red("a", 5, 15), red("b", 10, 20)];
        of.extend((3..7).map(|n| red("c", n * 10, n * 10 + 5)));
        let (text, json) = at_red(&all, "tests", &of);
        assert!(
            text[0].ends_with("from 00:00:05 to 00:00:20 UTC, while 2 of these tests ran and failed:"),
            "{text:?}"
        );
        assert_eq!(json.as_array().unwrap().len(), MOMENTS);
        assert_eq!(
            text.last().unwrap(),
            "tests failed at 2 more times; the machines are not shown for them"
        );
    }
}
