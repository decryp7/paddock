//! What the programs of a job did, from the records the launcher wrote ([`paddock_run::programs`]): the view behind
//! `./dev runs log --program`. Pure: an artifact's bytes go in, steps come out. A step whose record is not whole keeps what was read and says
//! what is missing; a number nobody could read is "not measured", never 0 (ER-33).

use super::model::{Micros, human};
use super::reused;
use crate::ci_runs::artifact::{unzip_one, zip_names};
use crate::ci_runs::job_record::{JobRecord, MAX_RECORD_BYTES, RECORD_FILE};
use paddock_cli::outcome::Measured;
use paddock_run::programs::read::{Gap, RunRecord};
use paddock_run::programs::{About, DiskAnswer, End, Event, Fact, Id, Left, MAX_BYTES, Outcome, Reading, Sample, Span, Unread, Version};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The programs of one name below a step. A program's processor time and memory hold everything it started, so the lines of a step are never
/// added up: `cargo` holds its `rustc`. Each number is measured or is not, with why: one program that was not read is a gap in the
/// total of its group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// The program's name.
    program: String,
    /// How many ran.
    count: Measured<u64>,
    /// How many are known to have failed. On Linux and macOS only a program's own parent learns its exit code, so most are not known.
    failed: u64,
    /// The longest one.
    longest_ms: Measured<u64>,
    /// The processor time of all. That of one holds what it started, so one below another of its name is not added a second time.
    cpu_ms: Measured<u64>,
    /// The most memory one of them held.
    peak_bytes: Measured<u64>,
}

/// Why a group has no processor time although each of its programs has one. A program that stands in the record beside the one that started it is
/// counted twice, and the record does not say of which that is true. A launcher from before 30 December 2026 wrote such records in two cases: it
/// saw both programs in one look and the starter had the higher pid, which is usual on Windows; or it had seen the starter only once before and
/// had no line of it yet, which happens with short programs on every system.
const MORE_THAN_THE_STEP: &str = "together more than the whole step used, so the record counts some of them twice";

/// Why a group has no processor time when one of its programs went on after the one of its name that started it: the system adds a program's time
/// to its parent's only when it ends first, and the record does not say how much came later.
const OUTLIVED: &str = "one of them went on after the one of its name that had started it, so the sum would be too low";

/// It is that only when it used at least a tenth of the sum more than the one above. The two are read a moment apart, and that alone makes a
/// program that ended first look a little longer: in 5 of 8 runs from December 2026 that was so for 9 groups, by 0.01 to 4 % of their sum.
const MOMENT: u64 = 10;

/// Why nothing is known of a job whose record names no step.
// says-none: the record was read whole, and it names none
pub(super) const NO_STEP: &str = "no step of it ran through the launcher";

/// The programs of one name while they are counted.
#[derive(Default)]
struct Counted {
    count: u64,
    failed: u64,
    longest_ms: Vec<Measured<u64>>,
    cpu_ms: Vec<Measured<u64>>,
    /// What those below another of its name used more than that one.
    more_ms: u64,
    peak_bytes: Vec<Measured<u64>>,
}

impl Counted {
    /// `above`: how the nearest one of its name ended that started it, or what started it.
    fn add(&mut self, end: &End, above: Option<&End>) {
        self.count += 1;
        self.failed += u64::from(end.outcome == Outcome::Failed);
        let unread = Gap::of_end(end).map(|g| g.why());
        let read = |value: Reading<u64>| match &unread {
            Some(why) => Measured::not(why.clone()),
            None => value.map_or_else(|why| Measured::not(why.word()), Measured::Value),
        };
        self.longest_ms.push(read(Ok(end.duration_ms)));
        match above.map(|a| (a.used.cpu_ms, end.used.cpu_ms)) {
            None => self.cpu_ms.push(read(end.used.cpu_ms)),
            Some((Ok(above), Ok(own))) if own > above => self.more_ms += own - above,
            // conformance: dropped-error — its time is in that of the one above; where that one's was not read, the sum says so already
            Some(_) => {}
        }
        self.peak_bytes.push(read(end.used.peak_bytes));
    }

    /// The group, in a step with the gaps `of_step` and the end `step`, when that is in the record.
    fn group(self, program: &str, of_step: &[Gap], step: Option<&End>) -> Group {
        let whole_ms = step.map_or(u64::MAX, |e| e.duration_ms);
        // conformance: dropped-error — without the step's own time there is nothing to compare with
        let whole_cpu = step.and_then(|e| e.used.cpu_ms.ok()).unwrap_or(u64::MAX);
        let most = |all: Vec<Measured<u64>>| Measured::all(all).map(|v| v.into_iter().max().unwrap_or(0));
        let group = Group {
            program: program.into(),
            count: Measured::Value(self.count),
            failed: self.failed,
            // On Linux a start is counted from a boot time in whole seconds, so a program can seem older than its step.
            longest_ms: most(self.longest_ms).map(|ms| ms.min(whole_ms)),
            cpu_ms: match self.cpu_ms.into_iter().sum() {
                Measured::Value(ms) if ms > whole_cpu => Measured::not(MORE_THAN_THE_STEP),
                Measured::Value(ms) if self.more_ms > 0 && self.more_ms.saturating_mul(MOMENT) >= ms => Measured::not(OUTLIVED),
                ms => ms,
            },
            peak_bytes: most(self.peak_bytes),
        };
        // Any line that is missing from the step can be one of these programs.
        let Some(gap) = of_step.iter().find(|g| matches!(g, Gap::Dropped(_))) else {
            return group;
        };
        let not = || Measured::not(gap.why());
        Group {
            count: not(),
            longest_ms: not(),
            cpu_ms: not(),
            peak_bytes: not(),
            ..group
        }
    }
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
    /// Another step of the record started it, and what it used is in that one's numbers too.
    pub inside: bool,
    /// How it ended; `None` when the record does not say.
    pub end: Option<End>,
    /// Its programs, the longest first.
    pub groups: Vec<Group>,
    /// What its tools told about their work.
    pub facts: Vec<Fact>,
    /// What of its record is not there.
    gaps: Vec<Gap>,
    /// The machine while it ran, reading by reading; none when the step was over before the first one.
    pub readings: Vec<(Micros, Sample)>,
    /// The processors of the machine, and its memory in bytes; `None` when the record does not say.
    pub cores: Option<u64>,
    /// See `cores`.
    pub memory: Option<u64>,
}

#[cfg(test)]
impl StepView {
    /// A step with a whole record and nothing in it.
    pub(super) fn empty(title: &str, work: &str, facts: Vec<Fact>) -> StepView {
        StepView {
            title: title.into(),
            work: work.into(),
            at: 0,
            inside: false,
            end: None,
            groups: Vec::new(),
            facts,
            gaps: Vec::new(),
            readings: Vec::new(),
            cores: None,
            memory: None,
        }
    }

    /// The writer left a line out.
    pub(super) fn lose_a_line(&mut self) {
        self.gaps.push(Gap::Dropped(1));
    }
}

#[cfg(test)]
impl JobPrograms {
    /// Nothing of a step is here.
    pub(super) fn lose_a_step(&mut self) {
        self.unrecorded.push(Gap::Unrecorded("a step".into()));
    }
}

/// The tightest a machine was while a step ran. A number that was read for no sample is `None`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tight {
    /// The least memory a new program could use.
    pub memory: Option<u64>,
    /// The least room on the disk of the step's folder.
    pub disk: Option<u64>,
    /// How many readings do not say it: while the disk does not answer, none does.
    pub without_disk: usize,
    /// How many readings do not say the memory, the step's programs, their threads, and the threads of the machine.
    pub without: [usize; 4],
    /// The most programs of the step at once.
    pub programs: Option<u64>,
    /// The most threads of the step at once.
    pub threads: Option<u64>,
    /// The most threads of the whole machine at once.
    pub all_threads: Option<u64>,
    /// The longest the disk of the record needed for a small file.
    pub disk_answer: DiskAnswers,
}

/// ` (not measured in 119 of 120 readings)` behind a number that only some readings have. Empty when all have it, or none: then there is no
/// number.
pub(super) fn partly(without: usize, readings: usize) -> String {
    if without == 0 || without == readings {
        return String::new();
    }
    format!(" (not measured in {without} of {readings} readings)")
}

/// The longest answer of the record's disk in some readings, and how many of them have none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiskAnswers {
    /// The longest, or the one that has not come for the longest time.
    pub longest: Option<DiskAnswer>,
    readings: usize,
    without: usize,
}

impl DiskAnswers {
    pub(super) fn add(&mut self, answer: Reading<DiskAnswer>) {
        self.readings += 1;
        self.without += usize::from(answer.is_err());
        // conformance: dropped-error — a reading without an answer is counted above, and the line and the JSON say how many there are
        self.longest = self.longest.into_iter().chain(answer.ok()).max_by_key(|a| disk_micros(*a));
    }

    /// ` (not measured in 119 of 120 readings)`; empty when every reading has one, or none: then the caller says "not measured".
    pub(super) fn gaps(&self) -> String {
        partly(self.without, self.readings)
    }

    /// Its keys for a program.
    pub(super) fn json(&self) -> Value {
        json!({
            "longestDiskAnswerMicros": self.longest.map(disk_micros),
            "diskAnswered": self.longest.map(|a| matches!(a, DiskAnswer::After(_))),
            "readings": self.readings, "readingsWithoutDiskAnswer": self.without,
        })
    }
}

/// How long the disk took to answer: `12 s`, or that it has not yet.
pub(super) fn disk_text(answer: DiskAnswer) -> String {
    let long = |micros: u64| match micros / 1000 {
        0 => "under 1 ms".into(),
        ms @ 1..100 => format!("{ms} ms"),
        ms => time(ms),
    };
    match answer {
        DiskAnswer::After(micros) => long(micros),
        // says-none: the reading itself says that a test of the disk was open
        DiskAnswer::NotYet(micros) => format!("none after {}", long(micros)),
    }
}

/// The time of an answer, or the time without one.
pub(super) fn disk_micros(answer: DiskAnswer) -> u64 {
    match answer {
        DiskAnswer::After(micros) | DiskAnswer::NotYet(micros) => micros,
    }
}

impl Tight {
    fn of<'a>(samples: impl Iterator<Item = &'a Sample>) -> Option<Tight> {
        // conformance: dropped-error — `without` and `without_disk` count the readings that are missing, and the text names them
        let least = |a: Option<u64>, b: Reading<u64>| a.into_iter().chain(b.ok()).min();
        // conformance: dropped-error — as above
        let most = |a: Option<u64>, b: Reading<u64>| a.max(b.ok());
        samples.fold(None, |t, s| {
            let t = t.unwrap_or_default();
            let mut disk_answer = t.disk_answer;
            disk_answer.add(s.disk_answer);
            let not = [&s.free_bytes, &s.step_programs, &s.step_threads, &s.all_threads].map(Result::is_err);
            Some(Tight {
                memory: least(t.memory, s.free_bytes),
                disk: least(t.disk, s.disk_free_bytes),
                without_disk: t.without_disk + usize::from(s.disk_free_bytes.is_err()),
                without: std::array::from_fn(|n| t.without[n] + usize::from(not[n])),
                programs: most(t.programs, s.step_programs),
                threads: most(t.threads, s.step_threads),
                all_threads: most(t.all_threads, s.all_threads),
                disk_answer,
            })
        })
    }

    fn text(&self) -> String {
        let room = |b: Option<u64>| b.map_or_else(|| "not measured".into(), size);
        let count = |n: Option<u64>| n.map_or_else(|| "not measured".into(), |n| n.to_string());
        let part = |n: usize| partly(self.without[n], self.disk_answer.readings);
        format!(
            "least memory free {}{}, least disk free {}{}; longest answer of the record's disk {}{}; at most: programs {}{}, their threads {}{}, threads of the machine {}{}",
            room(self.memory),
            part(0),
            room(self.disk),
            partly(self.without_disk, self.disk_answer.readings),
            self.disk_answer.longest.map_or_else(|| "not measured".into(), disk_text),
            self.disk_answer.gaps(),
            count(self.programs),
            part(1),
            count(self.threads),
            part(2),
            count(self.all_threads),
            part(3)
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobPrograms {
    /// Its steps, by their start.
    pub steps: Vec<StepView>,
    /// The run and the machine, as its first step says.
    pub about: Option<String>,
    /// The steps and files of which nothing is here.
    unrecorded: Vec<Gap>,
    /// What the job kept at its end: its compile cache's answers, its build folder.
    pub at_end: Vec<String>,
    /// What its compile cache was asked for, when the job kept the numbers.
    pub cache: Option<reused::Asked>,
    /// That the system ended programs of it because its memory was full.
    pub out_of_memory: Option<String>,
    /// Why that is not known. It is a gap of the job and of none of its steps: these are measured without it.
    memory_unread: Option<String>,
    /// The tools of the job with their versions, or why nobody knows them. One that is there and named no version has its own reason.
    pub tools: Result<BTreeMap<String, Result<String, String>>, String>,
}

impl Default for JobPrograms {
    /// A job of which nothing was recorded.
    fn default() -> JobPrograms {
        JobPrograms {
            steps: Vec::new(),
            about: None,
            unrecorded: Vec::new(),
            at_end: Vec::new(),
            cache: None,
            out_of_memory: None,
            memory_unread: None,
            tools: Err(reused::NO_TOOLS.into()),
        }
    }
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
    let record = unzip_one(zip, RECORD_FILE, MAX_RECORD_BYTES).and_then(|text| JobRecord::parse(&String::from_utf8_lossy(&text)));
    let metrics = match record {
        Ok(record) => record.metrics,
        Err(why) => {
            out.memory_unread = Some(format!(
                "whether the system ended programs of it because its memory was full: {why}"
            ));
            out.tools = Err(why);
            None
        }
    };
    if let Some(m) = metrics {
        out.tools = reused::tools(&m);
        out.cache = reused::asked(&m);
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
    let mut of_step: BTreeMap<&Span, BTreeMap<&str, Counted>> = BTreeMap::new();
    let programs = run.programs();
    let by_span: BTreeMap<&Span, (&str, Option<&Span>, &End)> = programs
        .iter()
        .map(|p| (&p.place.span, (p.start.program.as_str(), p.place.parent.as_ref(), p.end)))
        .collect();
    for p in &programs {
        let name = p.start.program.as_str();
        // Those above it, up to the step. Parents in a circle end at the number of programs.
        let first = p.place.parent.as_ref().and_then(|s| by_span.get(s));
        let above = std::iter::successors(first, |(_, parent, _)| by_span.get((*parent)?)).take(programs.len());
        let above = above.into_iter().find(|(other, ..)| *other == name).map(|(.., end)| *end);
        let groups = of_step.entry(&p.step.span).or_default();
        groups.entry(name).or_default().add(p.end, above);
    }
    let spans: BTreeSet<&Span> = recorded.iter().filter_map(|s| Some(&s.place()?.span)).collect();
    let mut steps: Vec<StepView> = recorded
        .iter()
        .filter_map(|s| {
            let place = s.place()?;
            let (at, work, host) = s.lines.iter().find_map(|l| match &l.event {
                Event::StepStart(_, work, about) => Some((l.at, work.word(), about.host.as_ref())),
                _ => None,
            })?;
            let end: Option<End> = s.lines.iter().find_map(|l| match &l.event {
                Event::StepEnd(end) => Some(end.clone()),
                _ => None,
            });
            let gaps = s.gaps();
            let counted = of_step.remove(&place.span).unwrap_or_default();
            let mut groups: Vec<Group> = counted.into_iter().map(|(name, c)| c.group(name, &gaps, end.as_ref())).collect();
            // The longest first; one whose time is not measured may be the longest of all.
            let order = |g: &Group| match g.longest_ms {
                Measured::Value(ms) => ms,
                Measured::Not(_) => u64::MAX,
            };
            groups.sort_by(|a, b| order(b).cmp(&order(a)).then(a.program.cmp(&b.program)));
            Some(StepView {
                title: place.step.as_str().into(),
                work: work.into(),
                at: micros(at),
                inside: place.parent.as_ref().is_some_and(|p| spans.contains(p)),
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
                gaps,
                readings: s
                    .lines
                    .iter()
                    .filter_map(|l| match &l.event {
                        Event::Sample(sample) => Some((micros(l.at), *sample)),
                        _ => None,
                    })
                    .collect(),
                // conformance: dropped-error — `None` says that the machine did not tell
                cores: host.and_then(|h| h.cores.ok()),
                // conformance: dropped-error — as above
                memory: host.and_then(|h| h.memory_bytes.ok()),
            })
        })
        .collect();
    steps.sort_by_key(|s| s.at);
    let unplaced = recorded.len() - steps.len();
    let mut unrecorded: Vec<Gap> = missing.iter().cloned().map(Gap::Unrecorded).collect();
    if unplaced > 0 {
        unrecorded.push(Gap::Unrecorded(format!("{unplaced} records do not say which step they are")));
    }
    let about = recorded.iter().flat_map(|s| &s.lines).find_map(|l| match &l.event {
        Event::StepStart(_, _, about) => about_text(about),
        _ => None,
    });
    JobPrograms {
        steps,
        about,
        unrecorded,
        ..JobPrograms::default()
    }
}

fn micros(at: u64) -> Micros {
    Micros::try_from(at).unwrap_or(Micros::MAX)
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
    /// Its programs: the name, how many ran, and the processor time of all in milliseconds.
    pub(super) fn used(&self) -> impl Iterator<Item = (&str, &Measured<u64>, &Measured<u64>)> {
        self.groups.iter().map(|g| (g.program.as_str(), &g.count, &g.cpu_ms))
    }

    /// Whether every line of its record is here.
    pub(super) fn whole(&self) -> bool {
        self.gaps.is_empty()
    }

    /// Whether lines of its record are missing: a reading can be among them.
    pub(super) fn lines_missing(&self) -> bool {
        self.gaps.iter().any(|g| !matches!(g, Gap::EndUnread))
    }

    /// The tightest its machine was; `None` when the step was over before the first reading.
    fn tight(&self) -> Option<Tight> {
        Tight::of(self.readings.iter().map(|(_, s)| s))
    }

    /// How long it took.
    pub fn took(&self) -> Measured<u64> {
        match &self.end {
            Some(end) => Measured::Value(end.duration_ms),
            None => Measured::not(format!("the end of {} is not in the record", self.title)),
        }
    }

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
        // Without the count nothing of the group is measured, and the one reason is said once.
        let Measured::Value(count) = self.count else {
            return format!("{}: {}", self.program, self.count.text(u64::to_string));
        };
        let failed = if self.failed > 0 {
            format!(", {} failed", self.failed)
        } else {
            String::new()
        };
        format!(
            "{} x{count}{failed}: longest {}, processor {}, most memory {}",
            self.program,
            self.longest_ms.text(|ms| time(*ms)),
            self.cpu_ms.text(|ms| time(*ms)),
            self.peak_bytes.text(|b| size(*b))
        )
    }

    /// A number that is not measured is `null`, with why beside it.
    fn json(&self) -> Value {
        let numbers = [
            ("count", &self.count),
            ("longestMs", &self.longest_ms),
            ("cpuMs", &self.cpu_ms),
            ("peakBytes", &self.peak_bytes),
        ];
        let mut out = json!({"program": self.program, "failed": self.failed});
        let mut not = Vec::new();
        for (key, number) in numbers {
            out[key] = match number {
                Measured::Value(v) => json!(v),
                Measured::Not(why) => {
                    not.push(format!("{key}: {}", why.as_str()));
                    Value::Null
                }
            };
        }
        out["notMeasured"] = json!(not);
        out
    }
}

/// The reason why the record of a step is not whole, when it is not.
fn cut(gaps: &[Gap]) -> Option<&Gap> {
    gaps.iter().find(|g| matches!(g, Gap::Cut(_)))
}

impl JobPrograms {
    /// Everything that is missing of the job: of nothing here, then of the steps that are.
    fn missing(&self) -> impl Iterator<Item = &Gap> {
        self.unrecorded.iter().chain(self.steps.iter().flat_map(|s| &s.gaps))
    }

    /// Whether a step or a file of it is not here at all.
    pub(super) fn lacks_a_step(&self) -> bool {
        !self.unrecorded.is_empty()
    }

    /// Whether all of the job's steps are here, each with all of its record. A sum over the steps of a job that is not whole leaves out
    /// work without a word.
    pub fn whole(&self) -> bool {
        self.missing().next().is_none()
    }

    /// Why nothing can be said of the whole job, in one line: what is missing of its record, or that it names no step.
    pub(super) fn gap(&self) -> Option<String> {
        if self.steps.is_empty() && self.whole() {
            return Some(NO_STEP.into());
        }
        let mut gaps: Vec<String> = self.missing().map(Gap::why).collect();
        gaps.dedup();
        (!gaps.is_empty()).then(|| gaps.join("; "))
    }

    /// How long its steps took that compile, tests that build first included.
    pub fn compile_ms(&self) -> Measured<u64> {
        let gaps: Vec<String> = self.missing().map(Gap::why).collect();
        if !gaps.is_empty() {
            return Measured::not(gaps.join("; "));
        }
        let compiles = |s: &&StepView| s.work == "compile" || s.facts.iter().any(|f| matches!(f, Fact::Build(_)));
        self.steps.iter().filter(compiles).map(StepView::took).sum()
    }

    /// The steps and their programs as lines, the programs indented.
    pub fn text(&self) -> Vec<String> {
        let mut out: Vec<String> = self.out_of_memory.iter().chain(&self.about).chain(&self.at_end).cloned().collect();
        // One reason for all of them stands once, above.
        let first = self.steps.first().and_then(|s| cut(&s.gaps));
        let common = first.filter(|g| self.steps.len() > 1 && self.steps.iter().all(|s| cut(&s.gaps) == Some(g)));
        if let Some(gap) = common {
            out.push(format!("the programs of its steps are not measured, {}", gap.why()));
        }
        for s in &self.steps {
            out.push(s.head());
            if let Some(gap) = cut(&s.gaps).filter(|_| common.is_none()) {
                out.push(format!("  its programs are not measured, {}", gap.why()));
            }
            out.extend(reused::lines(&s.facts).into_iter().map(|l| format!("  {l}")));
            out.extend(s.tight().iter().map(|m| format!("  {}", m.text())));
            out.extend(s.groups.iter().map(|g| format!("  {}", g.text())));
            // What else is missing, each in its line.
            for gap in &s.gaps {
                match gap {
                    Gap::Cut(_) => {}
                    Gap::Unrecorded(_) | Gap::Dropped(_) | Gap::EndUnread => out.push(format!("  {}", gap.why())),
                }
            }
        }
        out.extend(self.unrecorded());
        if self.steps.is_empty() && self.whole() {
            out.push(format!("not measured: {NO_STEP}"));
        }
        out
    }

    /// The steps and files of which nothing is here, each in a line.
    fn unrecorded(&self) -> impl Iterator<Item = String> + '_ {
        self.refused().map(|why| format!("not measured: {why}"))
    }

    fn refused(&self) -> impl Iterator<Item = String> + '_ {
        self.unrecorded.iter().map(Gap::why).chain(self.memory_unread.clone())
    }

    /// Everything of the job that is missing, for a view that shows only some of its steps: a step nobody saw may be the one it looks for.
    pub fn gaps(&self) -> Vec<String> {
        let of_steps = self
            .steps
            .iter()
            .flat_map(|s| s.gaps.iter().map(|g| format!("{}: not measured, {}", s.title, g.why())));
        of_steps.chain(self.unrecorded()).collect()
    }

    /// The same for a program.
    pub fn json(&self) -> Value {
        json!({
            "steps": self.steps.iter().map(|s| json!({
                "step": s.title, "kind": s.work, "atMicros": s.at, "notWhole": cut(&s.gaps).map(Gap::why),
                "gaps": s.gaps.iter().map(Gap::why).collect::<Vec<_>>(), "facts": reused::lines(&s.facts),
                "machine": s.tight().map(|m| json!({
                    "leastFreeBytes": m.memory, "leastDiskFreeBytes": m.disk, "readingsWithoutDiskFree": m.without_disk,
                    "readingsWithout": {
                        "freeBytes": m.without[0], "programs": m.without[1], "threads": m.without[2], "threadsOfTheMachine": m.without[3],
                    },
                    "mostPrograms": m.programs, "mostThreads": m.threads,
                    "mostThreadsOfTheMachine": m.all_threads, "disk": m.disk_answer.json(),
                })),
                "end": s.end.as_ref().map(|e| json!({
                    // Beside a number that is not there stands why.
                    "outcome": e.outcome.word(), "durationMs": e.duration_ms, "cpuMs": e.used.cpu_ms.as_ref().ok(),
                    "idleMs": e.used.idle_ms.as_ref().ok(), "peakBytes": e.used.peak_bytes.as_ref().ok(),
                    "notMeasured": {
                        "cpuMs": e.used.cpu_ms.as_ref().err().map(|why| why.word()), "idleMs": e.used.idle_ms.as_ref().err().map(|why| why.word()),
                        "peakBytes": e.used.peak_bytes.as_ref().err().map(|why| why.word()),
                    },
                    "exitCode": match e.left { Left::Code(c) => Some(c), _ => None },
                })),
                "programs": s.groups.iter().map(Group::json).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "about": self.about, "refused": self.refused().collect::<Vec<_>>(), "atEnd": self.at_end, "outOfMemory": self.out_of_memory,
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
        let job = of_zip(&zip).unwrap();
        assert!(job.tools.is_err(), "{:?}", job.tools);
        assert_eq!(
            job.unrecorded,
            [Gap::Unrecorded("a step is not recorded: Test the parts: no thread more".into())]
        );
        // A sum over the steps that are there would leave that one out.
        assert!(matches!(job.compile_ms(), Measured::Not(_)));
    }

    /// The job's own record says whether its memory was full, and nothing of its steps: without it these are measured all the same.
    #[test]
    fn a_job_record_that_cannot_be_read_costs_no_step_its_measure() {
        let damaged = crate::ci_runs::testutil::zip_of(RECORD_FILE, b"{\"version\":", false);
        let other = crate::ci_runs::testutil::zip_of("notes.txt", b"", false);
        for zip in [damaged, other] {
            let job = of_zip(&zip).unwrap();
            let said = "not measured: whether the system ended programs of it because its memory was full: ";
            for lines in [job.text(), job.gaps()] {
                assert_eq!(lines.iter().filter(|l| l.starts_with(said)).count(), 1, "{lines:?}");
            }
            assert!(job.whole() && matches!(job.compile_ms(), Measured::Value(_)));
        }
    }
}
