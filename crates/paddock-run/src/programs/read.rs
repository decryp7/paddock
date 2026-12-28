//! The record of a run: its steps, and for each whether every line it wrote is there.
//!
//! "Whole" is said of a step, never of the run: a step whose launcher wrote no file at all is missing without a trace. A view compares the
//! steps with the job's own list of them.

use super::{
    End, Event, Fact, FactLine, Id, Left, Line, MAX_BYTES, Place, Refusal, Span, Start, Unread,
    span_of,
};
use paddock_proc::ProcessId;
use std::collections::BTreeMap;
use std::path::Path;

/// The record of one step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StepRecord {
    /// The lines that were read, `record.end` left out, in the order of the file.
    pub lines: Vec<Line>,
    /// Lines the writer left out on purpose and counted. The rest is still right; a view says how many are not shown.
    pub dropped: u64,
    /// Why the record is not whole; `None` when it is. What such a step says is shown as "not measured", never as 0 (ER-33).
    pub why: Option<String>,
}

impl StepRecord {
    /// Whether every line the step wrote is there.
    pub fn whole(&self) -> bool {
        self.why.is_none()
    }

    /// Where the step belongs, by the first line that carries its place; also of a step that is not whole.
    pub fn place(&self) -> Option<&Place> {
        let own = |l: &&Line| !l.place.span.is_program();
        self.lines.iter().find(own).map(|l| &l.place)
    }

    /// The process its command ran as.
    fn command(&self) -> Option<ProcessId> {
        match &self.lines.first()?.event {
            Event::StepStart(s, ..) => Some(s.process),
            _ => None,
        }
    }

    /// Keeps the first reason.
    fn blame(&mut self, why: String) {
        self.why.get_or_insert(why);
    }
}

/// The lines of a record that a reader could not take, for a view that reads on without them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Untaken {
    lines: u64,
    /// How many are of a version that this reader does not know, and the first such version.
    version: Option<(u64, u64)>,
}

impl Untaken {
    /// Counts a line that was refused because of `why`.
    pub fn add(&mut self, why: &Refusal) {
        self.lines += 1;
        if let Refusal::Version(v) = why {
            self.version.get_or_insert((0, *v)).0 += 1;
        }
    }

    /// `3 lines of <what> cannot be read`, with the version when that is the reason; `None` when all were taken.
    pub fn text(&self, what: &str) -> Option<String> {
        let version = self.version.map_or_else(String::new, |(n, v)| {
            let some = if n < self.lines {
                format!("{n} of them: ")
            } else {
                String::new()
            };
            format!(" ({some}{})", Refusal::Version(v))
        });
        (self.lines > 0).then(|| format!("{} lines of {what} cannot be read{version}", self.lines))
    }
}

/// What of a record is not there. Every kind is one variant here, and what builds them takes the record apart field by field without
/// `..`: a new field or a new kind of gap does not compile until it is handled, here and in every total that reads them (ER-33).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gap {
    /// Nothing of a step or of a file is here.
    Unrecorded(String),
    /// A step's record is not whole, and why.
    Cut(String),
    /// Lines the writer left out.
    Dropped(u64),
    /// The end of a program was never read: its time and what it used are a guess.
    EndUnread,
}

impl Gap {
    /// Why something is not measured because of it.
    pub fn why(&self) -> String {
        match self {
            Gap::Unrecorded(what) => what.clone(),
            Gap::Cut(why) => format!("the record is not whole: {why}"),
            Gap::Dropped(n) => format!(
                "{n} lines are not in this record (the disk was too slow, or what belongs in them could not be read; the output of the step says which)"
            ),
            Gap::EndUnread => "the end of a program was not read".into(),
        }
    }

    /// The gap that the end of a program leaves; `None` when it was read.
    pub fn of_end(end: &End) -> Option<Gap> {
        let End {
            left,
            outcome: _,
            duration_ms: _,
            used: _,
            looks: _,
            judge: _,
        } = end;
        (*left == Left::Unread(Unread::Failed)).then_some(Gap::EndUnread)
    }
}

impl StepRecord {
    /// What of the step's record is not there.
    pub fn gaps(&self) -> Vec<Gap> {
        let StepRecord {
            lines: _,
            dropped,
            why,
        } = self;
        let cut = why.clone().map(Gap::Cut);
        let dropped = (*dropped > 0).then_some(Gap::Dropped(*dropped));
        cut.into_iter().chain(dropped).collect()
    }
}

/// What the lines so far say about the next one.
#[derive(Default)]
struct Seen {
    /// The place of `step.start`.
    own: Option<Place>,
    /// Each program that started, and whether it has ended.
    programs: BTreeMap<Span, (Place, bool)>,
    step_end: bool,
    record_end: bool,
}

impl Seen {
    /// Why `line` does not belong here; `count` lines were before it.
    fn fault(&mut self, line: &Line, count: u64) -> Option<String> {
        if self.record_end {
            return Some("a line after `record.end`".into());
        }
        let Some(own) = &self.own else {
            self.own = Some(line.place.clone());
            let start = matches!(line.event, Event::StepStart(..));
            return (!start).then(|| "the record does not begin with `step.start`".into());
        };
        if let Some(key) = foreign(own, line) {
            return Some(format!("`{key}` is not the step's own"));
        }
        let program = || format!("the program {}", line.place.span.as_str());
        match &line.event {
            Event::RecordEnd { lines, .. } => {
                self.record_end = true;
                let open = self.programs.iter().find(|(_, (_, ended))| !ended);
                if *lines != count {
                    Some(format!("the step wrote {lines} lines and {count} are here"))
                } else if !self.step_end {
                    Some("the step has no `step.end`: its result is not known".into())
                } else {
                    open.map(|(span, _)| format!("the program {} has no end", span.as_str()))
                }
            }
            // What the step made is measured after its end is written: that can take long.
            Event::Fact(Fact::Output(_)) => None,
            _ if self.step_end => Some("a line after `step.end`".into()),
            Event::StepStart(..) => Some("a second `step.start`".into()),
            Event::StepEnd(_) => {
                self.step_end = true;
                None
            }
            Event::ProgramStart(_) => {
                let new = (line.place.clone(), false);
                let before = self.programs.insert(line.place.span.clone(), new);
                before.map(|_| format!("{} starts twice", program()))
            }
            Event::ProgramEnd(_) => match self.programs.get_mut(&line.place.span) {
                None => Some(format!("{} ends without a start", program())),
                Some((_, true)) => Some(format!("{} ends twice", program())),
                Some((place, ended)) => {
                    *ended = true;
                    (*place != line.place)
                        .then(|| format!("{} has another parent at its end", program()))
                }
            },
            Event::Sample(_) | Event::Fact(_) => None,
        }
    }
}

/// The key by which `line` does not belong to the step that `step.start` placed at `own`. A program has a span of its own and names the
/// one that started it; every other line has the step's.
fn foreign(own: &Place, line: &Line) -> Option<&'static str> {
    let p = &line.place;
    let program = matches!(line.event, Event::ProgramStart(_) | Event::ProgramEnd(_));
    let wrong = [
        ("TraceId", p.trace != own.trace),
        ("Job", p.job != own.job),
        ("Step", p.step != own.step),
        ("SpanId", !program && p.span != own.span),
        ("ParentSpanId", !program && p.parent != own.parent),
    ];
    wrong
        .into_iter()
        .find(|(_, wrong)| *wrong)
        .map(|(key, _)| key)
}

/// The step of one file, which stands in the folder of the run `trace` under the name of `span`. `Err` when nothing in it can be used: it
/// is empty, or a line has another format version.
pub fn read_step(trace: &Id, span: &Span, bytes: &[u8]) -> Result<StepRecord, String> {
    if bytes.is_empty() {
        return Err("the file is empty".into());
    }
    let (mut step, mut seen) = (StepRecord::default(), Seen::default());
    for (n, text) in lines(bytes) {
        let line = match Line::parse(text) {
            Err(e @ Refusal::Version(_)) => return Err(format!("line {n}: {e}")),
            Err(e) => {
                step.blame(format!("line {n}: {e}"));
                continue;
            }
            Ok(l) => l,
        };
        if let Some(why) = seen.fault(&line, n as u64 - 1) {
            step.blame(format!("line {n}: {why}"));
        }
        match line.event {
            Event::RecordEnd { dropped, .. } => step.dropped = dropped,
            _ => step.lines.push(line),
        }
    }
    if !seen.record_end {
        step.blame(
            "the step has no `record.end`: its launcher was ended, or the file is cut".into(),
        );
    }
    if let Some(own) = &seen.own {
        for (key, got, name) in [
            ("TraceId", own.trace.as_str(), trace.as_str()),
            ("SpanId", own.span.as_str(), span.as_str()),
        ] {
            if got != name {
                step.blame(format!(
                    "`{key}` is {got} in the file and {name} in its name"
                ));
            }
        }
    }
    Ok(step)
}

/// The start of the name of a file that says a step of the run has no record ([`crate::launch::not_recorded`]).
pub const UNRECORDED: &str = "unrecorded-";

/// What a view says for such a file.
fn unrecorded(note: &[u8]) -> String {
    let text = String::from_utf8_lossy(&note[..note.len().min(2000)]);
    let words: Vec<&str> = text.split_whitespace().collect();
    let text: String = words.join(" ").chars().take(300).collect();
    format!("a step is not recorded: {text}")
}

/// The record of a run: its steps, and what of it is not there. The two come out only together ([`RunRecord::parts`]), so that no view
/// shows the steps and forgets what is missing (ER-33).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunRecord {
    steps: Vec<StepRecord>,
    missing: Vec<String>,
}

impl RunRecord {
    /// A record that came another way than as files.
    pub fn new(steps: Vec<StepRecord>, missing: Vec<String>) -> RunRecord {
        RunRecord { steps, missing }
    }

    /// Its steps, by their file names (the order of time is in their lines), and what of the run is not recorded or cannot be read.
    pub fn parts(&self) -> (&[StepRecord], &[String]) {
        (&self.steps, &self.missing)
    }

    /// Takes the file `name` of the folder of the run `trace`, which `read` reads: a step's record or the note that a step has none.
    /// Every other file is left alone.
    pub fn take(
        &mut self,
        trace: Option<&Id>,
        name: &str,
        read: impl FnOnce() -> Result<Vec<u8>, String>,
    ) {
        if name.starts_with(UNRECORDED) {
            let said = read().map_or_else(
                |why| format!("{name}: not readable: {why}"),
                |note| unrecorded(&note),
            );
            self.missing.push(said);
            return;
        }
        let Some(span) = span_of(name) else { return };
        let Some(span) = span else {
            self.missing
                .push(format!("{name}: no usable span in its name"));
            return;
        };
        let Some(trace) = trace else {
            self.missing
                .push(format!("{name}: its folder names no run"));
            return;
        };
        match read().and_then(|b| read_step(trace, &span, &b)) {
            Ok(step) => self.steps.push(step),
            Err(e) => self.missing.push(format!("{}: {e}", span.as_str())),
        }
    }
}

/// The bytes of a file of a record: not a link and not a folder, and its size is looked at before it is read.
pub fn file_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let size = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => m.len(),
        Ok(_) => return Err("not a file".into()),
        Err(why) => return Err(why.to_string()),
    };
    if size > MAX_BYTES as u64 {
        return Err(format!("the file has {size} bytes, more than {MAX_BYTES}"));
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

/// A program of a run, from its start to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramRecord<'a> {
    /// The place of the step it is counted in.
    pub step: &'a Place,
    /// Its own.
    pub place: &'a Place,
    /// When it started, in epoch microseconds.
    pub at: u64,
    /// Its start.
    pub start: &'a Start,
    /// Its end.
    pub end: &'a End,
}

/// On Linux each launcher counts a start from a boot time it reads in whole seconds, and two readings can be one second apart
/// (`paddock_proc::StartTime::is_near`). Then the same start differs by exactly this.
const BOOT_STEP: u64 = 1_000_000;

/// Whether two launchers mean one process.
fn same(a: ProcessId, b: ProcessId) -> bool {
    let apart = a.started().as_micros().abs_diff(b.started().as_micros());
    a.pid() == b.pid() && (apart == 0 || apart == BOOT_STEP)
}

impl RunRecord {
    /// Every program below the whole steps, once. A launcher sees the programs of the launchers inside it too, so one program can stand in
    /// several files: the innermost step has it. The command of a step inside another is that step, not a program of the outer one.
    pub fn programs(&self) -> Vec<ProgramRecord<'_>> {
        let placed: Vec<(&Place, &StepRecord)> = self
            .steps
            .iter()
            .filter_map(|s| Some((s.place()?, s)))
            .collect();
        // Every step that says where it belongs, whole or not: a cut file in the middle does not part the ones around it.
        let parent: BTreeMap<&Span, Option<&Span>> = placed
            .iter()
            .map(|(p, _)| (&p.span, p.parent.as_ref()))
            .collect();
        // A step and the steps around it, itself first. Parents in a circle end at the number of steps.
        let around = |span| {
            let up = |s: &&Span| {
                parent
                    .get(*s)
                    .copied()
                    .flatten()
                    .filter(|p| parent.contains_key(*p))
            };
            std::iter::successors(Some(span), up).take(parent.len())
        };
        let whole = || placed.iter().filter(|(_, s)| s.whole());
        let commands: Vec<_> = whole().filter_map(|(_, s)| s.command()).collect();
        let mut found: BTreeMap<u32, Vec<(usize, ProgramRecord<'_>)>> = BTreeMap::new();
        for (step, record) in whole() {
            let depth = around(&step.span).count();
            let mut starts = BTreeMap::new();
            for l in &record.lines {
                let (end, (at, start)) = match &l.event {
                    Event::ProgramStart(start) => {
                        starts.insert(&l.place.span, (l.at, start));
                        continue;
                    }
                    Event::ProgramEnd(end) => match starts.remove(&l.place.span) {
                        Some(start) => (end, start),
                        None => continue,
                    },
                    _ => continue,
                };
                let process = start.process;
                if commands.iter().any(|c| same(*c, process)) {
                    continue;
                }
                let p = ProgramRecord {
                    step,
                    place: &l.place,
                    at,
                    start,
                    end,
                };
                let of_pid = found.entry(process.pid()).or_default();
                match of_pid
                    .iter_mut()
                    .find(|(_, q)| same(q.start.process, process))
                {
                    None => of_pid.push((depth, p)),
                    Some(q) if q.0 < depth => *q = (depth, p),
                    Some(_) => {}
                }
            }
        }
        found.into_values().flatten().map(|(_, p)| p).collect()
    }
}

/// The record of the run `trace` from its own folder below `folder`; the folders of other runs are not looked at. One bad file never hides
/// the others. `Err` when the run has no folder.
pub fn read_folder(folder: &Path, trace: &Id) -> Result<RunRecord, String> {
    let dir = folder.join(trace.as_str());
    let entries = std::fs::read_dir(&dir)
        .map_err(|e| format!("the run {} has no record: {e}", trace.as_str()))?;
    let mut out = RunRecord::default();
    let mut names = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => names.push(entry.file_name().to_string_lossy().into_owned()),
            Err(why) => out
                .missing
                .push(format!("an entry of the folder could not be read: {why}")),
        }
    }
    names.sort();
    for name in names {
        out.take(Some(trace), &name, || file_bytes(&dir.join(&name)));
    }
    Ok(out)
}

/// What a facts file held.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// The facts.
    pub facts: Vec<FactLine>,
    /// Why a line was refused, for the launcher's own log.
    pub refused: Vec<String>,
    /// Every line that is not in `facts`: the refused ones. The launcher adds it to `Dropped`.
    pub lost: u64,
}

/// The facts of a facts file.
pub fn read_facts(bytes: &[u8]) -> Facts {
    let mut out = Facts::default();
    for (n, text) in lines(bytes) {
        match FactLine::parse(text) {
            Ok(f) => out.facts.push(f),
            Err(e) => out.refused.push(format!("line {n}: {e}")),
        }
    }
    out.lost = out.refused.len() as u64;
    out
}

/// The lines with their numbers. A file ends with a line break, so the last piece counts only when something stands in it.
fn lines(bytes: &[u8]) -> impl Iterator<Item = (usize, &[u8])> {
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let empty = bytes.is_empty();
    bytes
        .split(|b| *b == b'\n')
        .enumerate()
        .filter(move |_| !empty)
        .map(|(i, l)| (i + 1, l))
}
