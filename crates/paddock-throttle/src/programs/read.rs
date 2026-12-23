//! A whole record: its steps, and for each whether every line it wrote is there.
//!
//! "Whole" is said of a step, never of the file: a file cut between two steps looks like a shorter one. A view compares the steps with the
//! job's own list of them.

use super::{Event, FactLine, Line, MAX_BYTES, Place, Refusal};

/// The record of one step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StepRecord {
    /// The lines that were read, `record.end` left out.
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

    /// Keeps the first reason.
    fn blame(&mut self, why: String) {
        self.why.get_or_insert(why);
    }
}

/// The step that is being read.
#[derive(Default)]
struct Open {
    record: StepRecord,
    /// The lines so far, the refused ones too.
    count: u64,
}

impl Open {
    /// Judges a line that is not `record.end` by the step's first line and by what must not come after its end.
    fn take(&mut self, n: usize, line: Line) {
        let why = match self.record.lines.first() {
            None if matches!(line.event, Event::StepStart(..)) => None,
            None => Some("this line belongs to no `step.start` before it".to_string()),
            Some(first) => {
                foreign(&first.place, &line).map(|key| format!("`{key}` is not the step's own"))
            }
        };
        if let Some(why) = why {
            self.record.blame(format!("line {n}: {why}"));
        }
        if self.ended() {
            self.record
                .blame(format!("line {n}: a line after `step.end`"));
        }
        self.record.lines.push(line);
    }

    /// Whether the newest line is the step's end.
    fn ended(&self) -> bool {
        matches!(self.record.lines.last(), Some(l) if matches!(l.event, Event::StepEnd(_)))
    }

    fn close(mut self, n: usize, line: &Line, (lines, dropped): (u64, u64)) -> StepRecord {
        let step = &mut self.record;
        if lines != self.count {
            step.blame(format!(
                "line {n}: the step wrote {lines} lines and {} are here",
                self.count
            ));
        }
        match step.lines.first().map(|first| foreign(&first.place, line)) {
            None => step.blame(format!(
                "line {n}: this end belongs to no `step.start` before it"
            )),
            Some(Some(key)) => step.blame(format!("line {n}: `{key}` is not the step's own")),
            Some(None) => {}
        }
        if !self.ended() {
            self.record.blame(format!(
                "line {n}: the step has no `step.end`: its result is not known"
            ));
        }
        self.record.dropped = dropped;
        self.record
    }

    /// A step whose `record.end` is missing.
    fn unfinished(mut self) -> StepRecord {
        self.record.blame(
            "the step has no `record.end`: its launcher was ended, or the file is cut".into(),
        );
        self.record
    }
}

/// The key by which `line`, of the same run, does not belong to the step that `step.start` placed at `own`. A program has a span of its own and names the
/// one that started it; every other line has the step's.
fn foreign(own: &Place, line: &Line) -> Option<&'static str> {
    let p = &line.place;
    let program = matches!(line.event, Event::ProgramStart(_) | Event::ProgramEnd(_));
    let wrong = [
        ("Job", p.job != own.job),
        ("Step", p.step != own.step),
        ("SpanId", (p.span == own.span) == program),
        ("ParentSpanId", !program && p.parent != own.parent),
    ];
    wrong
        .into_iter()
        .find(|(_, wrong)| *wrong)
        .map(|(key, _)| key)
}

/// The steps of a record, in the order of the file. `Err` when nothing in it can be used: it is empty, too large, holds lines of two runs
/// (a file left behind by an earlier job), or a line has another format version.
pub fn read_all(bytes: &[u8]) -> Result<Vec<StepRecord>, String> {
    if bytes.is_empty() {
        return Err("the record is empty".into());
    }
    if bytes.len() > MAX_BYTES {
        return Err(format!(
            "the record has {} bytes, more than {MAX_BYTES}",
            bytes.len()
        ));
    }
    let mut steps = Vec::new();
    let mut open: Option<Open> = None;
    let mut trace = None;
    for (n, text) in lines(bytes) {
        let line = match Line::parse(text) {
            Err(e @ Refusal::Version(_)) => return Err(format!("line {n}: {e}")),
            other => other,
        };
        if let Ok(l) = &line {
            let first = trace.get_or_insert_with(|| l.place.trace.clone());
            if *first != l.place.trace {
                return Err(format!(
                    "line {n}: the file holds lines of two runs, {} and {}",
                    first.as_str(),
                    l.place.trace.as_str()
                ));
            }
        }
        if matches!(&line, Ok(l) if matches!(l.event, Event::StepStart(..))) {
            steps.extend(open.take().map(Open::unfinished));
        }
        let mut step = open.take().unwrap_or_default();
        match line {
            Ok(l) => {
                if let Event::RecordEnd { lines, dropped } = l.event {
                    steps.push(step.close(n, &l, (lines, dropped)));
                    continue;
                }
                step.take(n, l);
            }
            Err(e) => step.record.blame(format!("line {n}: {e}")),
        }
        step.count += 1;
        open = Some(step);
    }
    steps.extend(open.take().map(Open::unfinished));
    Ok(steps)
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
