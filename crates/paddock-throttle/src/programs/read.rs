//! A whole record: its steps, and for each whether every line it wrote is there.

use super::{Event, FactLine, Line, MAX_BYTES, Refusal};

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

/// The steps of a record, in the order of the file. `Err` when nothing in it can be used: it is empty, too large, or a line has another
/// format version.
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
    // The open step and the lines it has so far, the refused ones too.
    let mut open: Option<(StepRecord, u64)> = None;
    for (n, text) in lines(bytes) {
        let line = match Line::parse(text) {
            Err(e @ Refusal::Version(_)) => return Err(format!("line {n}: {e}")),
            other => other,
        };
        if matches!(&line, Ok(l) if matches!(l.event, Event::StepStart(_))) {
            steps.extend(open.take().map(unfinished));
        }
        let (step, count) = open.get_or_insert_with(Default::default);
        match line {
            Ok(Line {
                event: Event::RecordEnd { lines, dropped },
                place,
                ..
            }) => {
                if lines != *count {
                    step.blame(format!(
                        "line {n}: the step wrote {lines} lines and {count} are here"
                    ));
                }
                match step.lines.first() {
                    Some(l)
                        if matches!(l.event, Event::StepStart(_)) && l.place.span == place.span => {
                    }
                    _ => step.blame(format!(
                        "line {n}: this end belongs to no `step.start` before it"
                    )),
                }
                step.dropped = dropped;
                steps.extend(open.take().map(|(s, _)| s));
            }
            Ok(l) => {
                *count += 1;
                step.lines.push(l);
            }
            Err(e) => {
                step.blame(format!("line {n}: {e}"));
                *count += 1;
            }
        }
    }
    steps.extend(open.take().map(unfinished));
    Ok(steps)
}

/// The facts of a facts file, and the lines that were refused with their reason. The launcher counts those as dropped.
pub fn read_facts(bytes: &[u8]) -> (Vec<FactLine>, Vec<String>) {
    let (mut facts, mut refused) = (Vec::new(), Vec::new());
    for (n, text) in lines(&bytes[..bytes.len().min(MAX_BYTES)]) {
        match FactLine::parse(text) {
            Ok(f) => facts.push(f),
            Err(e) => refused.push(format!("line {n}: {e}")),
        }
    }
    if bytes.len() > MAX_BYTES {
        refused.push(format!(
            "the facts file has {} bytes, more than {MAX_BYTES}",
            bytes.len()
        ));
    }
    (facts, refused)
}

/// A step whose `record.end` is missing: its launcher was killed, or the file is cut.
fn unfinished((mut step, _): (StepRecord, u64)) -> StepRecord {
    step.blame("the step has no `record.end`: its launcher was ended, or the file is cut".into());
    step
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
