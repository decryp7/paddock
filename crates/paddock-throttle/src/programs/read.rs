//! The record of a run: its steps, and for each whether every line it wrote is there.
//!
//! "Whole" is said of a step, never of the run: a step whose launcher wrote no file at all is missing without a trace. A view compares the
//! steps with the job's own list of them.

use super::{
    End, Event, FactLine, Id, Line, MAX_BYTES, Place, Refusal, Span, Start, file_of, span_of,
};
use std::collections::BTreeMap;
use std::path::Path;

/// The most files of one run that are read, and the most bytes in all of them: a landing has about a hundred steps.
pub const MAX_FILES: usize = 256;
/// See [`MAX_FILES`].
pub const MAX_RUN_BYTES: u64 = 64 << 20;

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

    /// The pid of its command, and when it started and ended.
    fn command(&self) -> Option<(u32, u64, u64)> {
        let (first, last) = (self.lines.first()?, self.lines.last()?);
        match &first.event {
            Event::StepStart(s, _) => Some((s.pid, first.at, last.at)),
            _ => None,
        }
    }

    /// Keeps the first reason.
    fn blame(&mut self, why: String) {
        self.why.get_or_insert(why);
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
/// is empty or too large, or a line has another format version.
pub fn read_step(trace: &Id, span: &Span, bytes: &[u8]) -> Result<StepRecord, String> {
    if bytes.is_empty() {
        return Err("the file is empty".into());
    }
    if bytes.len() > MAX_BYTES {
        return Err(format!(
            "the file has {} bytes, more than {MAX_BYTES}",
            bytes.len()
        ));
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

/// The record of a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunRecord {
    /// Its steps, by their file names. The order of time is in their lines.
    pub steps: Vec<StepRecord>,
    /// The files nothing could be read from, each with why.
    pub refused: Vec<String>,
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
        // The commands of the steps inside `outer`.
        let commands = |outer: &Span| -> Vec<(u32, u64, u64)> {
            whole()
                .filter(|(p, _)| around(&p.span).skip(1).any(|s| s == outer))
                .filter_map(|(_, s)| s.command())
                .collect()
        };
        let mut found: BTreeMap<(u32, u64), Vec<(usize, ProgramRecord<'_>)>> = BTreeMap::new();
        for (step, record) in whole() {
            let (depth, commands) = (around(&step.span).count(), commands(&step.span));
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
                let is_command = |(pid, from, to): &(u32, u64, u64)| {
                    *pid == start.pid && *from <= l.at && at <= *to
                };
                let Some((pid, began, _)) = l
                    .place
                    .span
                    .parts()
                    .filter(|_| !commands.iter().any(is_command))
                else {
                    continue;
                };
                let p = ProgramRecord {
                    step,
                    place: &l.place,
                    at,
                    start,
                    end,
                };
                let same = found.entry((pid, began % BOOT_STEP)).or_default();
                let near = |(_, q): &&mut (usize, ProgramRecord<'_>)| {
                    q.place
                        .span
                        .parts()
                        .is_some_and(|(_, other, _)| other.abs_diff(began) <= BOOT_STEP)
                };
                match same.iter_mut().find(near) {
                    None => same.push((depth, p)),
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
    let mut spans = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            out.refused
                .push("an entry of the folder could not be read".into());
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        match span_of(&name) {
            Some(Some(span)) => spans.push(span),
            Some(None) => out
                .refused
                .push(format!("{name}: no usable span in its name")),
            None => {}
        }
    }
    spans.sort();
    let (mut left, total) = (MAX_RUN_BYTES, spans.len());
    for (n, span) in spans.iter().enumerate() {
        let path = file_of(folder, trace, span);
        // Not a link and not a folder; its size is looked at before it is read.
        let size = match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() => m.len(),
            _ => {
                out.refused.push(format!("{}: not a file", span.as_str()));
                continue;
            }
        };
        // By its own size first: one huge file must not use up the room of the others.
        if size > MAX_BYTES as u64 {
            out.refused.push(format!(
                "{}: the file has {size} bytes, more than {MAX_BYTES}",
                span.as_str()
            ));
            continue;
        }
        if n >= MAX_FILES || size > left {
            out.refused.push(format!("{} of {total} files are past the limit of {MAX_FILES} files or {MAX_RUN_BYTES} bytes", total - n));
            break;
        }
        left -= size;
        let step = std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|b| read_step(trace, span, &b));
        match step {
            Ok(step) => out.steps.push(step),
            Err(e) => out.refused.push(format!("{}: {e}", span.as_str())),
        }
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
    /// Every line that is not in `facts`: the refused ones and those past [`MAX_BYTES`]. The launcher adds it to `Dropped`.
    pub lost: u64,
}

/// The facts of a facts file. Of one larger than [`MAX_BYTES`] the lines that begin and end below it are read, the others counted.
pub fn read_facts(bytes: &[u8]) -> Facts {
    let mut out = Facts::default();
    let (mut end, mut past) = (0, 0);
    for (n, text) in lines(bytes) {
        end += text.len() + 1;
        if end > MAX_BYTES {
            past += 1;
            continue;
        }
        match FactLine::parse(text) {
            Ok(f) => out.facts.push(f),
            Err(e) => out.refused.push(format!("line {n}: {e}")),
        }
    }
    out.lost = past + out.refused.len() as u64;
    if past > 0 {
        out.refused
            .push(format!("{past} lines past {MAX_BYTES} bytes"));
    }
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
