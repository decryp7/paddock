//! The events of `./dev land` (ER-27; user decisions 735 and 758): every step writes a start event and an end event that share one id,
//! with UTC times, the outcome and the duration, so a hung or killed step stays visible. One CLEF line per event (the format of
//! `paddock-log`, ADR 0036, as throttle writes it: `@t`, `@l` omitted for Information, `@m`, `SourceContext`, `Application`,
//! `SessionId`), to a kept file in the repository's state folder; a short line for each goes to standard error. No secrets and no user
//! content: commands, refs, shas, run ids and the tools' own error lines only.

use super::Step;
use serde_json::{Map, Value, json};
use std::io::Write;
use std::path::PathBuf;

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

/// The event writer of one `./dev land` run.
pub struct Events {
    id: String,
    seq: u32,
    clock: Box<dyn Fn() -> u64>,
    file: Option<PathBuf>,
    console: Box<dyn FnMut(&str)>,
    lines: Vec<String>,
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

impl Events {
    /// The writer of run `id`: `clock` gives UTC microseconds since the epoch, `file` the CLEF file (None: none), `console` takes each
    /// short line.
    pub fn new(id: String, clock: Box<dyn Fn() -> u64>, file: Option<PathBuf>, console: Box<dyn FnMut(&str)>) -> Events {
        Events {
            id,
            seq: 0,
            clock,
            file,
            console,
            lines: Vec::new(),
        }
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
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    fn write(&mut self, level: Option<&str>, msg: &str, props: &[(&str, Value)]) {
        let now = (self.clock)();
        let mut m = Map::new();
        m.insert("@t".into(), json!(paddock_throttle::timefmt::rfc3339_micros(now)));
        if let Some(l) = level {
            m.insert("@l".into(), json!(l));
        }
        m.insert("@m".into(), json!(cut(msg)));
        m.insert("SourceContext".into(), json!("land"));
        m.insert("Application".into(), json!("paddock-dev"));
        m.insert("Version".into(), json!(env!("CARGO_PKG_VERSION")));
        m.insert("ProcessId".into(), json!(std::process::id()));
        m.insert("SessionId".into(), json!(self.id));
        for (k, v) in props {
            m.insert((*k).to_string(), v.clone());
        }
        let line = Value::Object(m).to_string();
        if let Some(path) = &self.file {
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

    /// Opens `step` for `branch`: a start event and a console line.
    pub fn start(&mut self, step: Step, branch: &str, what: &str) -> Span {
        self.seq += 1;
        let id = format!("{}.{}", self.id, self.seq);
        let start_us = (self.clock)();
        let t = paddock_throttle::timefmt::rfc3339_micros(start_us);
        (self.console)(&format!("land[{id}] {branch} {step} start {t}: {what}"));
        self.write(
            None,
            &format!("{step} start: {what}"),
            &[
                ("Event", json!("start")),
                ("EventId", json!(id)),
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
        let now = (self.clock)();
        let ms = now.saturating_sub(span.start_us) / 1000;
        let Span { id, step, branch, .. } = span;
        let with = if tools.is_empty() {
            String::new()
        } else {
            format!(" [with {}]", tools.join("; "))
        };
        (self.console)(&format!(
            "land[{id}] {branch} {step} end {}: {} after {:.1} s{}{with}",
            paddock_throttle::timefmt::rfc3339_micros(now),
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
        self.write(
            level,
            &format!("{step} end: {}", outcome.word()),
            &[
                ("Event", json!("end")),
                ("EventId", json!(id)),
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
        (self.console)(&format!("land[{}] {msg}", self.id));
        self.write(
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

    /// A decision or a fact between steps: an Information event and a console line.
    pub fn note(&mut self, msg: &str) {
        (self.console)(&format!("land[{}] {msg}", self.id));
        self.write(None, msg, &[("Event", json!("note"))]);
    }
}
