//! The events of `./dev land` (ER-27; user decisions 735 and 758): every step writes a start event and an end event that share one id,
//! with UTC times, the outcome and the duration, so a hung or killed step stays visible. One CLEF line per event (the format of
//! `paddock-log`, ADR 0036, as `run` writes it: `@t`, `@l` omitted for Information, `@m`, `SourceContext`, `Application`,
//! `SessionId`), to a kept file in the repository's state folder; a short line for each goes to standard error. No secrets and no user
//! content: commands, refs, shas, run ids and the tools' own error lines only.

use super::Step;
use crate::runs::landing_events::BRANCH_OVER;
use serde_json::{Map, Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The most bytes one event's text keeps (a long error line is cut, never the whole log).
pub const MAX_TEXT: usize = 4000;

/// How a step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It did what it was asked.
    Ok,
    /// It failed: a red, a refusal.
    Failed,
    /// Nothing was measured.
    NotMeasured,
    /// Set aside, and the queue goes on (a conflict with main).
    Skipped,
}

impl Outcome {
    fn word(self) -> &'static str {
        match self {
            Outcome::Ok => "ok",
            Outcome::Failed => "failed",
            Outcome::NotMeasured => "not measured",
            Outcome::Skipped => "skipped",
        }
    }
}

/// An open step: its id, name and start.
#[derive(Debug)]
pub struct Span {
    id: String,
    step: Step,
    branch: String,
    start_us: u64,
}

/// What the writers of one run share: the counter of event ids, the clock, the console and the lines written so far.
struct Inner {
    seq: u32,
    clock: Box<dyn Fn() -> u64 + Send>,
    console: Box<dyn FnMut(&str) + Send>,
    lines: Vec<String>,
    /// Per branch: (rounds started, CI runs dispatched), the numbers a landing record keeps.
    tally: std::collections::HashMap<String, (u32, u32)>,
    /// The file the landing records go to (`None`: none are written).
    records: Option<PathBuf>,
}

/// The event writer of one `./dev land` run. Cloning gives another handle on the same run (one id, one counter, one file): the overlap
/// of the next branch's preparation writes its steps from its own thread (decision 788 a).
#[derive(Clone)]
pub struct Events {
    id: String,
    file: Option<PathBuf>,
    inner: Arc<Mutex<Inner>>,
}

fn cut(s: &str) -> String {
    if s.len() <= MAX_TEXT {
        return s.to_string();
    }
    let mut end = MAX_TEXT;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}... ({} bytes cut)", &s[..end], s.len() - end)
}

impl Inner {
    fn write(&mut self, id: &str, file: Option<&PathBuf>, level: Option<&str>, msg: &str, props: &[(&str, Value)]) {
        let now = (self.clock)();
        let mut m = Map::new();
        m.insert("@t".into(), json!(paddock_run::timefmt::rfc3339_micros(now)));
        if let Some(l) = level {
            m.insert("@l".into(), json!(l));
        }
        m.insert("@m".into(), json!(cut(msg)));
        m.insert("SourceContext".into(), json!("land"));
        m.insert("Application".into(), json!("paddock-dev"));
        m.insert("Version".into(), json!(env!("CARGO_PKG_VERSION")));
        m.insert("ProcessId".into(), json!(std::process::id()));
        m.insert("SessionId".into(), json!(id));
        for (k, v) in props {
            m.insert((*k).to_string(), v.clone());
        }
        let line = Value::Object(m).to_string();
        if let Some(path) = file {
            if let Some(dir) = path.parent() {
                // silent: the console line below still says it; a log that cannot be written never stops a landing
                let _ = std::fs::create_dir_all(dir);
            }
            match std::fs::OpenOptions::new().create(true).append(true).open(path) {
                Ok(mut f) => {
                    if let Err(e) = writeln!(f, "{line}") {
                        (self.console)(&format!("::warning::land: the event log {} cannot be written: {e}", path.display()));
                    }
                }
                Err(e) => (self.console)(&format!("::warning::land: the event log {} cannot be opened: {e}", path.display())),
            }
        }
        self.lines.push(line);
    }
}

impl Events {
    /// The writer of run `id`: `clock` gives UTC microseconds since the epoch, `file` the CLEF file (None: none), `console` takes each
    /// short line.
    pub fn new(id: String, clock: Box<dyn Fn() -> u64 + Send>, file: Option<PathBuf>, console: Box<dyn FnMut(&str) + Send>) -> Events {
        Events {
            id,
            file,
            inner: Arc::new(Mutex::new(Inner {
                seq: 0,
                clock,
                console,
                lines: Vec::new(),
                tally: std::collections::HashMap::new(),
                records: None,
            })),
        }
    }

    /// Sets the file the landing records of this run go to ([`super::records`]); none is written without it.
    #[must_use]
    pub fn with_records(self, path: PathBuf) -> Events {
        self.lock().records = Some(path);
        self
    }

    /// The records file, if one was set.
    pub fn records_file(&self) -> Option<PathBuf> {
        self.lock().records.clone()
    }

    /// Counts a round of `branch`'s landing (a merge of the newest main and a full run).
    pub fn round(&self, branch: &str) {
        self.lock().tally.entry(branch.to_string()).or_default().0 += 1;
    }

    /// Counts a CI run dispatched for `branch` (a full run or a failed-only round; a rerun of failed jobs is no new run).
    pub fn ci_run(&self, branch: &str) {
        self.lock().tally.entry(branch.to_string()).or_default().1 += 1;
    }

    /// `(rounds, ci_runs)` counted for `branch` so far.
    pub fn tally(&self, branch: &str) -> (u32, u32) {
        self.lock().tally.get(branch).copied().unwrap_or_default()
    }

    /// The time now, as the run's clock reads it, in UTC microseconds since the epoch.
    pub fn now_us(&self) -> u64 {
        (self.lock().clock)()
    }

    /// The correlation id of this run.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The CLEF file, if any.
    pub fn file(&self) -> Option<&PathBuf> {
        self.file.as_ref()
    }

    /// Every CLEF line written so far (tests read them).
    pub fn lines(&self) -> Vec<String> {
        self.lock().lines.clone()
    }

    /// The shared state; a thread that panicked while writing leaves it usable (the lines are plain text).
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Opens `step` for `branch`: a start event and a console line.
    pub fn start(&mut self, step: Step, branch: &str, what: &str) -> Span {
        let mut g = self.lock();
        g.seq += 1;
        let id = format!("{}.{}", self.id, g.seq);
        let start_us = (g.clock)();
        let t = paddock_run::timefmt::rfc3339_micros(start_us);
        (g.console)(&format!("land[{id}] {branch} {step} start {t}: {what}"));
        g.write(
            &self.id,
            self.file.as_ref(),
            None,
            &format!("{step} start: {what}"),
            &[
                ("Event", json!("start")),
                ("SpanId", json!(id)),
                ("Step", json!(step.name())),
                ("Branch", json!(branch)),
                ("What", json!(cut(what))),
            ],
        );
        Span {
            id,
            step,
            branch: branch.to_string(),
            start_us,
        }
    }

    /// Closes `span` with `outcome` and `detail`: an end event with the duration and a console line.
    pub fn end(&mut self, span: Span, outcome: Outcome, detail: &str) {
        self.end_with_tools(span, outcome, detail, &[]);
    }

    /// [`Events::end`], naming the tool binaries the step ran (which tool and its hash, decision 766 a) in a `Tools` field.
    pub fn end_with_tools(&mut self, span: Span, outcome: Outcome, detail: &str, tools: &[String]) {
        let mut g = self.lock();
        let now = (g.clock)();
        let ms = now.saturating_sub(span.start_us) / 1000;
        let Span { id, step, branch, .. } = span;
        let with = if tools.is_empty() {
            String::new()
        } else {
            format!(" [with {}]", tools.join("; "))
        };
        (g.console)(&format!(
            "land[{id}] {branch} {step} end {}: {} after {:.1} s{}{with}",
            paddock_run::timefmt::rfc3339_micros(now),
            outcome.word(),
            ms as f64 / 1000.0,
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {}", cut(detail))
            }
        ));
        let level = match outcome {
            Outcome::Ok => None,
            Outcome::NotMeasured | Outcome::Skipped => Some("Warning"),
            Outcome::Failed => Some("Error"),
        };
        g.write(
            &self.id,
            self.file.as_ref(),
            level,
            &format!("{step} end: {}", outcome.word()),
            &[
                ("Event", json!("end")),
                ("SpanId", json!(id)),
                ("Step", json!(step.name())),
                ("Branch", json!(branch)),
                ("Outcome", json!(outcome.word())),
                ("DurationMs", json!(ms)),
                ("Detail", json!(cut(detail))),
                ("Tools", json!(tools)),
            ],
        );
    }

    /// A rule number given to a `NEW-<slug>` placeholder at landing: an Information event of its own, so the history says which rule
    /// got which number on which landing.
    pub fn assignment(&mut self, branch: &str, slug: &str, number: u32) {
        let msg = format!("rule NEW-{slug} numbered {number}");
        let mut g = self.lock();
        (g.console)(&format!("land[{}] {msg}", self.id));
        g.write(
            &self.id,
            self.file.as_ref(),
            None,
            &msg,
            &[
                ("Event", json!("rule-number")),
                ("Branch", json!(branch)),
                ("Slug", json!(slug)),
                ("Number", json!(number)),
            ],
        );
    }

    /// A used-up growth approval removed from the landing tree (decision 811): an Information event of its own, with the check and the
    /// digest of the record, so the history says which approval went with which landing.
    pub fn growth_removed(&mut self, branch: &str, check: &str, digest: &str) {
        let msg = format!("growth approval of {check} ({digest}) removed: main already carries it");
        let mut g = self.lock();
        (g.console)(&format!("land[{}] {msg}", self.id));
        g.write(
            &self.id,
            self.file.as_ref(),
            None,
            &msg,
            &[
                ("Event", json!("growth-approval-removed")),
                ("Branch", json!(branch)),
                ("Check", json!(check)),
                ("Digest", json!(digest)),
            ],
        );
    }

    /// The CI run this landing waits on: an Information event of its own with the id as the `Run` field, so the run's timeline finds
    /// the landing's events by it (`./dev runs open`).
    pub fn run(&mut self, branch: &str, run: u64) {
        let msg = format!("waits on run {run}");
        let mut g = self.lock();
        (g.console)(&format!("land[{}] {msg}", self.id));
        g.write(
            &self.id,
            self.file.as_ref(),
            None,
            &msg,
            &[("Event", json!("run")), ("Branch", json!(branch)), ("Run", json!(run))],
        );
    }

    /// The landing is done with `branch`, whatever came of it. A branch without this event and without a record was cut short.
    pub fn branch_over(&mut self, branch: &str, how: &str) {
        let g = &mut *self.lock();
        let props = [("Event", json!(BRANCH_OVER)), ("Branch", json!(branch)), ("Outcome", json!(how))];
        g.write(&self.id, self.file.as_ref(), None, &format!("{branch} is over: {how}"), &props);
    }

    /// A decision or a fact between steps: an Information event and a console line.
    pub fn note(&mut self, msg: &str) {
        let mut g = self.lock();
        (g.console)(&format!("land[{}] {msg}", self.id));
        g.write(&self.id, self.file.as_ref(), None, msg, &[("Event", json!("note"))]);
    }
}
