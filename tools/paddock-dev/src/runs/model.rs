//! The generic timeline: spans on lanes of groups, each measured or "not measured". It names no project, host, server or CI product
//! and uses nothing from outside the `runs` folder (a test reads this file and `trace.rs` for such names), so it moves into a crate as
//! a file move.

/// Microseconds since the Unix epoch (UTC).
pub type Micros = i64;

/// Whether the data for a span exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Measure {
    /// The start and the end are data.
    Measured,
    /// No data for this phase: the span still has its length (what the neighbours say), and the reason says why it is not measured.
    NotMeasured(String),
}

/// One phase of a run: it starts and ends on a lane of a group (a group is a track of its own in the viewer; a lane is a row in it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// The group (a job, the run).
    pub group: String,
    /// The row inside the group (`steps`, `waiting`).
    pub lane: String,
    /// What it is.
    pub name: String,
    /// Its start.
    pub start: Micros,
    /// Its end (not before the start).
    pub end: Micros,
    /// Measured or not.
    pub measure: Measure,
    /// How it ended, in the words of its source (`success`, `failure`, `ok`...), when the source says.
    pub outcome: Option<String>,
    /// More facts, shown with the span (the attributes).
    pub args: Vec<(String, String)>,
    /// What produced the span (a reader or a recorder: `ci`, `landing`, later `shim` or `test`): spans from different sources share
    /// this one type, so a new source needs no new format.
    pub source: String,
    /// This span's number in its timeline, given when it is pushed ([`Timeline::push`]); `parent` of another span refers to it.
    pub id: Option<usize>,
    /// The `id` of the span that contains this one, when the source says: a step's job, a program's step.
    pub parent: Option<usize>,
}

impl Span {
    /// A measured span; an end before the start is made equal to the start.
    pub fn measured(group: &str, lane: &str, name: &str, start: Micros, end: Micros) -> Span {
        Span {
            group: group.into(),
            lane: lane.into(),
            name: name.into(),
            start,
            end: end.max(start),
            measure: Measure::Measured,
            outcome: None,
            args: Vec::new(),
            source: String::new(),
            id: None,
            parent: None,
        }
    }

    /// A phase with no data, with the length the neighbours leave for it.
    pub fn not_measured(group: &str, lane: &str, name: &str, start: Micros, end: Micros, reason: &str) -> Span {
        Span {
            measure: Measure::NotMeasured(reason.into()),
            ..Span::measured(group, lane, name, start, end)
        }
    }

    /// How it ended.
    pub fn with_outcome(mut self, outcome: &str) -> Span {
        if !outcome.is_empty() {
            self.outcome = Some(outcome.into());
        }
        self
    }

    /// What produced it.
    pub fn with_source(mut self, source: &str) -> Span {
        self.source = source.into();
        self
    }

    /// The span that contains it, by the id [`Timeline::push`] gave it.
    pub fn with_parent(mut self, parent: usize) -> Span {
        self.parent = Some(parent);
        self
    }

    /// One more fact.
    pub fn with_arg(mut self, key: &str, value: &str) -> Span {
        self.args.push((key.into(), value.into()));
        self
    }

    /// The length in microseconds.
    pub fn duration(&self) -> Micros {
        self.end - self.start
    }

    /// Whether the span has data.
    pub fn is_measured(&self) -> bool {
        self.measure == Measure::Measured
    }
}

/// A titled set of spans.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Timeline {
    /// What the timeline shows.
    pub title: String,
    /// The spans, in the order they were added.
    pub spans: Vec<Span>,
}

impl Timeline {
    /// An empty timeline.
    pub fn new(title: &str) -> Timeline {
        Timeline {
            title: title.into(),
            spans: Vec::new(),
        }
    }

    /// Adds a span and returns its id (its number in this timeline, from 1): the `parent` of the spans it contains.
    pub fn push(&mut self, mut span: Span) -> usize {
        let id = self.spans.len() + 1;
        span.id = Some(id);
        self.spans.push(span);
        id
    }

    /// The spans without data, with their lengths: what the summary says "not measured" about.
    pub fn not_measured(&self) -> Vec<&Span> {
        self.spans.iter().filter(|s| !s.is_measured()).collect()
    }
}

/// `1h02m03s`, `2m05s`, `4.2s` or `0.3s`: a length for a person.
pub fn human(us: Micros) -> String {
    let secs = us.max(0) as f64 / 1_000_000.0;
    if secs < 60.0 {
        return format!("{secs:.1}s");
    }
    let total = secs.round() as i64;
    let (h, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    if h > 0 {
        format!("{h}h{m:02}m{s:02}s")
    } else {
        format!("{m}m{s:02}s")
    }
}
