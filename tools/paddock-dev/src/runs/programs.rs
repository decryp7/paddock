//! What the programs of a job did, from the records the launcher wrote ([`paddock_run::programs`]): the view behind
//! `./dev runs log --program`. Pure: an artifact's bytes go in, steps come out. A step whose record is not whole keeps what was read and says
//! what is missing; a number nobody could read is "not measured", never 0 (ER-33).

use super::model::{Micros, human};
use super::reused;
use crate::ci_runs::artifact::{unzip_one, zip_names};
use crate::ci_runs::job_record::{JobRecord, MAX_RECORD_BYTES, RECORD_FILE};
use paddock_run::programs::read::RunRecord;
use paddock_run::programs::{About, End, Event, Fact, Id, Left, MAX_BYTES, Outcome, Reading, Sample, Span, Unread, Version};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The programs of one name below a step. A program's processor time and memory hold everything it started, so the lines of a step are never
/// added up: `cargo` holds its `rustc`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Group {
    /// The program's name.
    pub program: String,
    /// How many ran.
    pub count: u64,
    /// How many are known to have failed. On Linux and macOS only a program's own parent learns its exit code, so most are not known.
    pub failed: u64,
    /// The longest one whose end was read.
    pub longest_ms: u64,
    /// For how many of them the end was not read: their time would be a guess.
    pub end_unread: u64,
    /// The processor time of all that could be read.
    pub cpu_ms: u64,
    /// For how many of them it could not.
    pub cpu_unread: u64,
    /// The most memory one of them held; `None` when it was read for none.
    pub peak_bytes: Option<u64>,
}

/// A step and what ran below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepView {
    /// Its name.
    pub title: String,
    /// What it is for.
    pub work: String,
    /// When it began.
    pub at: Micros,
    /// How it ended; `None` when the record does not say.
    pub end: Option<End>,
    /// Its programs, the longest first.
    pub groups: Vec<Group>,
    /// What its tools told about their work.
    pub facts: Vec<Fact>,
    /// Why its record is not whole.
    pub gap: Option<String>,
    /// Lines the launcher left out on purpose.
    pub dropped: u64,
    /// The machine while it ran; `None` when the step was over before the first reading.
    pub machine: Option<Tight>,
}

/// The tightest a machine was while a step ran. A number that was read for no sample is `None`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tight {
    /// The least memory a new program could use.
    pub memory: Option<u64>,
    /// The least room on the disk of the step's folder.
    pub disk: Option<u64>,
    /// The most programs of the step at once.
    pub programs: Option<u64>,
    /// The most threads of the step at once.
    pub threads: Option<u64>,
    /// The most threads of the whole machine at once.
    pub all_threads: Option<u64>,
}

impl Tight {
    fn of<'a>(samples: impl Iterator<Item = &'a Sample>) -> Option<Tight> {
        let least = |a: Option<u64>, b: Reading<u64>| a.into_iter().chain(b.ok()).min();
        let most = |a: Option<u64>, b: Reading<u64>| a.max(b.ok());
        samples.fold(None, |t, s| {
            let t = t.unwrap_or_default();
            Some(Tight {
                memory: least(t.memory, s.free_bytes),
                disk: least(t.disk, s.disk_free_bytes),
                programs: most(t.programs, s.step_programs),
                threads: most(t.threads, s.step_threads),
                all_threads: most(t.all_threads, s.all_threads),
            })
        })
    }

    fn text(&self) -> String {
        let room = |b: Option<u64>| b.map_or_else(|| "not measured".into(), size);
        let count = |n: Option<u64>| n.map_or_else(|| "not measured".into(), |n| n.to_string());
        format!(
            "least memory free {}, least disk free {}; at most: programs {}, their threads {}, threads of the machine {}",
            room(self.memory),
            room(self.disk),
            count(self.programs),
            count(self.threads),
            count(self.all_threads)
        )
    }
}

/// What a step's start says of the run and the machine, in one line; `None` for a record of version 1.
fn about_text(a: &About) -> Option<String> {
    let host = a.host.as_ref()?;
    let short = |c: &str| c.chars().take(10).collect::<String>();
    let run = [
        a.purpose.as_ref().map(|p| format!("for: {}", p.as_str())),
        a.commit.as_ref().map(|c| format!("commit {}", short(c.as_str()))),
        a.repeats.as_ref().map(|r| format!("repeats {}", r.as_str())),
        a.session.as_ref().map(|s| format!("session {}", s.as_str())),
    ];
    let os = host.os.as_ref().map_or("system not measured", Version::as_str);
    let cores = host.cores.map_or_else(unread, |n| n.to_string());
    let memory = host.memory_bytes.map_or_else(unread, size);
    let machine = format!("on {os}, processors {cores}, memory {memory}");
    Some(run.into_iter().flatten().chain([machine]).collect::<Vec<_>>().join("; "))
}

/// The records of one job.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobPrograms {
    /// Its steps, by their start.
    pub steps: Vec<StepView>,
    /// The run and the machine, as its first step says.
    pub about: Option<String>,
    /// Files nothing could be read from, and why. Private: [`JobPrograms::whole`] is how a caller asks whether something is missing.
    refused: Vec<String>,
    /// What the job kept at its end: its compile cache's answers, its build folder.
    pub at_end: Vec<String>,
    /// That the system ended programs of it because its memory was full.
    pub out_of_memory: Option<String>,
}

/// The records in the zip of a job's artifact; the other files in it are left alone.
pub fn of_zip(zip: &[u8]) -> Result<JobPrograms, String> {
    let mut run = RunRecord::default();
    let names = zip_names(zip)?;
    for name in &names {
        let Some((trace, file)) = name.split_once('/') else { continue };
        run.take(Id::new(trace).as_ref(), file, || unzip_one(zip, name, MAX_BYTES as u64));
    }
    let mut out = view(&run);
    let record = unzip_one(zip, RECORD_FILE, MAX_RECORD_BYTES).ok();
    let record = record.and_then(|text| JobRecord::parse(&String::from_utf8_lossy(&text)).ok());
    if let Some(m) = record.and_then(|r| r.metrics) {
        out.out_of_memory = reused::out_of_memory(&m);
        out.at_end = [
            reused::named(&m, "tools", "tools"),
            reused::named(&m, "caches", "caches of the CI's server and of the machine"),
            reused::compile_cache(&m),
            reused::build_folder(&m),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    Ok(out)
}

/// The steps of a record with their programs, each counted once, in the innermost step.
pub fn view(run: &RunRecord) -> JobPrograms {
    let (recorded, missing) = run.parts();
    let mut of_step: BTreeMap<&Span, BTreeMap<&str, Group>> = BTreeMap::new();
    for p in run.programs() {
        let groups = of_step.entry(&p.step.span).or_default();
        let name = p.start.program.as_str();
        let g = groups.entry(name).or_insert_with(|| Group {
            program: name.into(),
            ..Group::default()
        });
        g.count += 1;
        g.failed += u64::from(p.end.outcome == Outcome::Failed);
        if p.end.left == Left::Unread(Unread::Failed) {
            g.end_unread += 1;
        } else {
            g.longest_ms = g.longest_ms.max(p.end.duration_ms);
        }
        match p.end.used.cpu_ms {
            Ok(ms) => g.cpu_ms += ms,
            Err(_) => g.cpu_unread += 1,
        }
        g.peak_bytes = g.peak_bytes.max(p.end.used.peak_bytes.ok());
    }
    let mut steps: Vec<StepView> = recorded
        .iter()
        .filter_map(|s| {
            let place = s.place()?;
            let (at, work) = s.lines.iter().find_map(|l| match &l.event {
                Event::StepStart(_, work, _) => Some((l.at, work.word())),
                _ => None,
            })?;
            let end: Option<End> = s.lines.iter().find_map(|l| match &l.event {
                Event::StepEnd(end) => Some(end.clone()),
                _ => None,
            });
            let mut groups: Vec<Group> = of_step.remove(&place.span).unwrap_or_default().into_values().collect();
            // On Linux a start is counted from a boot time in whole seconds, so a program can seem older than its step.
            let whole = end.as_ref().map_or(u64::MAX, |e| e.duration_ms);
            groups.iter_mut().for_each(|g| g.longest_ms = g.longest_ms.min(whole));
            groups.sort_by(|a, b| b.longest_ms.cmp(&a.longest_ms).then(a.program.cmp(&b.program)));
            Some(StepView {
                title: place.step.as_str().into(),
                work: work.into(),
                at: Micros::try_from(at).unwrap_or(Micros::MAX),
                end,
                groups,
                facts: s
                    .lines
                    .iter()
                    .filter_map(|l| match &l.event {
                        Event::Fact(f) => Some(f.clone()),
                        _ => None,
                    })
                    .collect(),
                gap: s.why.clone(),
                dropped: s.dropped,
                machine: Tight::of(s.lines.iter().filter_map(|l| match &l.event {
                    Event::Sample(sample) => Some(sample),
                    _ => None,
                })),
            })
        })
        .collect();
    steps.sort_by_key(|s| s.at);
    let unplaced = recorded.len() - steps.len();
    let mut refused = missing.to_vec();
    if unplaced > 0 {
        refused.push(format!("{unplaced} records do not say which step they are"));
    }
    let about = recorded.iter().flat_map(|s| &s.lines).find_map(|l| match &l.event {
        Event::StepStart(_, _, about) => about_text(about),
        _ => None,
    });
    JobPrograms {
        steps,
        about,
        refused,
        at_end: Vec::new(),
        out_of_memory: None,
    }
}

pub(super) fn time(ms: u64) -> String {
    human(Micros::try_from(ms.saturating_mul(1000)).unwrap_or(Micros::MAX))
}

fn read_time(ms: &Reading<u64>) -> String {
    match ms {
        Ok(ms) => time(*ms),
        Err(why) => unread(*why),
    }
}

fn unread(why: Unread) -> String {
    format!("not measured ({})", why.word())
}

pub(super) fn size(bytes: u64) -> String {
    let mib = bytes as f64 / f64::from(1 << 20);
    if mib < 1.0 {
        "under 1 MiB".into()
    } else if mib < 1024.0 {
        format!("{mib:.0} MiB")
    } else {
        format!("{:.1} GiB", mib / 1024.0)
    }
}

/// How something ended, for a person: `ok`, `failed, exit 101`, `cancelled`.
pub fn ending(end: &End) -> String {
    let word = end.outcome.word();
    match (end.outcome, end.left) {
        (Outcome::Ok, _) => word.into(),
        (_, Left::Code(code)) => format!("{word}, {}", crate::log_text::describe_code(code)),
        (_, Left::Signal(n)) => format!("{word}, signal {n}"),
        (_, Left::Unread(why)) => format!("{word}, exit code {}", unread(why)),
    }
}

impl StepView {
    /// The step in one line.
    fn head(&self) -> String {
        let Some(end) = &self.end else {
            return format!("{} ({}): its end is not in the record", self.title, self.work);
        };
        let peak = match end.used.peak_bytes {
            Ok(b) => size(b),
            Err(why) => unread(why),
        };
        format!(
            "{} ({}): {}, {}; processor {}, idle {}, most memory {peak}",
            self.title,
            self.work,
            time(end.duration_ms),
            ending(end),
            read_time(&end.used.cpu_ms),
            read_time(&end.used.idle_ms)
        )
    }
}

impl Group {
    fn text(&self) -> String {
        let cpu = match (self.cpu_ms, self.cpu_unread) {
            (_, n) if n == self.count => "not measured".into(),
            (ms, 0) => time(ms),
            (ms, n) => format!("{} (not measured for {n})", time(ms)),
        };
        let failed = if self.failed > 0 {
            format!(", {} failed", self.failed)
        } else {
            String::new()
        };
        let longest = match self.end_unread {
            0 => time(self.longest_ms),
            n if n == self.count => "not measured".into(),
            n => format!("{} (end not measured for {n})", time(self.longest_ms)),
        };
        format!(
            "{} x{}{failed}: longest {longest}, processor {cpu}, most memory {}",
            self.program,
            self.count,
            self.peak_bytes.map_or_else(|| "not measured".into(), size)
        )
    }
}

impl JobPrograms {
    /// Whether all of the job's steps are here, each with all of its record. A sum over the steps of a job that is not whole leaves out
    /// work without a word.
    pub fn whole(&self) -> bool {
        self.refused.is_empty() && self.steps.iter().all(|s| s.gap.is_none())
    }

    /// How long its steps took that compile, tests that build first included; `None` when the job is not whole.
    pub fn compile_ms(&self) -> Option<u64> {
        let compiles = |s: &&StepView| s.work == "compile" || s.facts.iter().any(|f| matches!(f, Fact::Build(_)));
        let ends = self.steps.iter().filter(compiles).filter_map(|s| s.end.as_ref());
        self.whole().then(|| ends.map(|e| e.duration_ms).sum())
    }

    /// The steps and their programs as lines, the programs indented.
    pub fn text(&self) -> Vec<String> {
        let mut out: Vec<String> = self.out_of_memory.iter().chain(&self.about).chain(&self.at_end).cloned().collect();
        // One reason for all of them stands once, above.
        let first = self.steps.first().and_then(|s| s.gap.as_ref());
        let common = first.filter(|g| self.steps.len() > 1 && self.steps.iter().all(|s| s.gap.as_ref() == Some(g)));
        if let Some(gap) = common {
            out.push(format!(
                "the programs of its steps are not measured, the record is not whole: {gap}"
            ));
        }
        for s in &self.steps {
            out.push(s.head());
            if let Some(gap) = s.gap.as_ref().filter(|_| common.is_none()) {
                out.push(format!("  its programs are not measured, the record is not whole: {gap}"));
            }
            out.extend(reused::lines(&s.facts).into_iter().map(|l| format!("  {l}")));
            out.extend(s.machine.iter().map(|m| format!("  {}", m.text())));
            out.extend(s.groups.iter().map(|g| format!("  {}", g.text())));
            if s.dropped > 0 {
                out.push(format!(
                    "  {} lines are not in this record (the disk was too slow, or a tool wrote one that cannot be read)",
                    s.dropped
                ));
            }
        }
        out.extend(self.unrecorded());
        out
    }

    /// The steps and files of which nothing is here, each in a line.
    fn unrecorded(&self) -> impl Iterator<Item = String> + '_ {
        self.refused.iter().map(|r| format!("not measured: {r}"))
    }

    /// Everything of the job that is missing, for a view that shows only some of its steps: a step nobody saw may be the one it looks for.
    pub fn gaps(&self) -> Vec<String> {
        let cut = self.steps.iter().filter_map(|s| {
            let gap = s.gap.as_ref()?;
            Some(format!("{}: not measured, the record is not whole: {gap}", s.title))
        });
        cut.chain(self.unrecorded()).collect()
    }

    /// The same for a program.
    pub fn json(&self) -> Value {
        json!({
            "steps": self.steps.iter().map(|s| json!({
                "step": s.title, "kind": s.work, "atMicros": s.at, "notWhole": s.gap, "dropped": s.dropped, "facts": reused::lines(&s.facts),
                "machine": s.machine.map(|m| json!({
                    "leastFreeBytes": m.memory, "leastDiskFreeBytes": m.disk, "mostPrograms": m.programs, "mostThreads": m.threads,
                    "mostThreadsOfTheMachine": m.all_threads,
                })),
                "end": s.end.as_ref().map(|e| json!({
                    "outcome": e.outcome.word(), "durationMs": e.duration_ms, "cpuMs": e.used.cpu_ms.ok(), "idleMs": e.used.idle_ms.ok(),
                    "peakBytes": e.used.peak_bytes.ok(),
                    "exitCode": match e.left { Left::Code(c) => Some(c), _ => None },
                })),
                "programs": s.groups.iter().map(|g| json!({
                    "program": g.program, "count": g.count, "failed": g.failed, "longestMs": g.longest_ms, "cpuMs": g.cpu_ms,
                    "cpuNotMeasured": g.cpu_unread, "endNotMeasured": g.end_unread, "peakBytes": g.peak_bytes,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "about": self.about, "refused": self.refused, "atEnd": self.at_end, "outOfMemory": self.out_of_memory,
        })
    }
}

#[cfg(test)]
mod unrecorded_tests {
    use super::*;

    /// The reader of a job's artifact shows a step that has no record as not measured.
    #[test]
    fn a_step_without_a_record_is_said_to_be_not_measured() {
        let zip = crate::ci_runs::testutil::zip_of("ci-3-1-parts/unrecorded-7-9.txt", b"Test the parts: no thread\nmore", false);
        assert_eq!(
            of_zip(&zip).unwrap().refused,
            ["a step is not recorded: Test the parts: no thread more"]
        );
        // A sum over the steps that are there would leave that one out.
        assert_eq!(of_zip(&zip).unwrap().compile_ms(), None);
    }
}

#[cfg(test)]
mod unread_end_tests {
    use super::*;

    /// The time of a program whose end was never read is a guess, and is not shown as measured.
    #[test]
    fn a_program_whose_end_was_not_read_has_no_measured_longest_time() {
        let group = |count, end_unread| Group {
            program: "node".into(),
            count,
            end_unread,
            longest_ms: 2000,
            ..Group::default()
        };
        assert!(group(1, 1).text().contains("longest not measured,"));
        assert!(group(3, 1).text().contains("(end not measured for 1)"));
        assert!(!group(3, 0).text().contains("not measured for"));
    }
}
