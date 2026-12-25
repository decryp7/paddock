//! Built-in troubleshooting log (rule 56 / ER-27). One CLEF JSON line per event (`@t`,
//! `@l` omitted for Information, `@m`, `SourceContext`, `Application`, `Process`, `Version`, `ProcessId`, `Os`, `SessionId`),
//! written to `<state folder>/logs/run.<day>.log` or `--log-file`. `SessionId` is the correlation id of one run.
//! A field takes numbers, words that stand in the code and [`Safe`] text only, and the message too, so no raw text gets in.
//! A logging framework is too large for a program that starts in milliseconds, so only the line format is shared with the apps.

use crate::clock::Clock;
use crate::disk::{Disk, Undone};
use crate::safe::Safe;
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

/// Event severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Detail shown with `--verbose` on stderr (still always in the file).
    Debug,
    /// Normal events (no `@l` in CLEF).
    Info,
    /// Something to look at: a break, a stale removal, a refusal.
    Warn,
    /// A failure.
    Error,
}

/// The value of an event's field.
#[derive(Debug, Clone)]
pub struct Field(Value);

macro_rules! fields {
    ($($t:ty),*) => {
        $(impl From<$t> for Field {
            fn from(v: $t) -> Field {
                Field(json!(v))
            }
        })*
    };
}
fields!(bool, i32, u32, u64, usize, f64, [f64; 3], &'static str);

impl From<Safe> for Field {
    fn from(v: Safe) -> Field {
        Field(json!(v.as_str()))
    }
}

impl From<&Safe> for Field {
    fn from(v: &Safe) -> Field {
        Field(json!(v.as_str()))
    }
}

impl<T: Into<Field>> From<Option<T>> for Field {
    fn from(v: Option<T>) -> Field {
        Field(v.map_or(Value::Null, |v| v.into().0))
    }
}

impl<T: Into<Field>> From<Vec<T>> for Field {
    fn from(v: Vec<T>) -> Field {
        Field(v.into_iter().map(|v| v.into().0).collect())
    }
}

/// Keeps `why` unless there is an earlier one.
fn first_of(fault: &Mutex<Option<String>>, why: impl FnOnce() -> String) {
    let mut first = fault.lock().unwrap_or_else(PoisonError::into_inner);
    first.get_or_insert_with(why);
}

/// Lines kept in memory (for tests and the failure summary); older ones are dropped.
const MEM_LINES: usize = 4000;

/// The log of one run.
pub struct Logger {
    run_id: String,
    pid: u32,
    clock: Arc<dyn Clock>,
    file: Option<PathBuf>,
    verbose: bool,
    mem: Mutex<Vec<String>>,
    disk: Disk,
    /// Why the first line that is not in the file is not.
    fault: Arc<Mutex<Option<String>>>,
}

impl Logger {
    /// A logger for run `run_id`. `file` is the CLEF file (None: no file); `verbose` echoes every event to stderr.
    pub fn new(
        run_id: String,
        pid: u32,
        clock: Arc<dyn Clock>,
        file: Option<PathBuf>,
        verbose: bool,
    ) -> Logger {
        Logger {
            run_id,
            pid,
            clock,
            file,
            verbose,
            mem: Mutex::new(Vec::new()),
            disk: Disk::default(),
            fault: Arc::default(),
        }
    }

    /// The same log, whose small writes are waited for `most` long. For a test, which reads a file right after the write: the short wait of a
    /// run is over first on a machine that is held up.
    #[must_use]
    pub fn waiting(self, most: std::time::Duration) -> Logger {
        Logger {
            disk: Disk::waiting(most),
            ..self
        }
    }

    /// The same log on a disk that leaves every write out, for that reason.
    #[cfg(test)]
    pub(crate) fn stuck(self, why: Undone) -> Logger {
        Logger {
            disk: Disk::stuck(why),
            ..self
        }
    }

    /// The correlation id of this run.
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// The CLEF file, if any.
    pub fn file(&self) -> Option<&PathBuf> {
        self.file.as_ref()
    }

    /// Does another small write into the state folder without holding the run ([`crate::disk`]).
    pub fn on_disk<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        self.disk.run(work).ok()
    }

    /// Whether the disk of the state folder does not answer.
    pub fn is_silent(&self) -> bool {
        self.disk.is_silent()
    }

    /// Why the first event that could not be written into the file was not.
    pub fn fault(&self) -> Option<String> {
        let fault = self.fault.lock();
        fault.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Records one event. Never fails and never panics: a log that cannot be written is skipped ([`Logger::fault`]), and one that does not answer
    /// is not waited for ([`Logger::is_silent`]).
    pub fn event(
        &self,
        level: Level,
        context: &str,
        msg: impl Into<Safe>,
        props: &[(&str, Field)],
    ) {
        let msg: Safe = msg.into();
        let mut m = Map::new();
        m.insert(
            "@t".into(),
            json!(crate::timefmt::rfc3339_micros(self.clock.now_micros())),
        );
        match level {
            Level::Debug => m.insert("@l".into(), json!("Debug")),
            Level::Info => None,
            Level::Warn => m.insert("@l".into(), json!("Warning")),
            Level::Error => m.insert("@l".into(), json!("Error")),
        };
        m.insert("@m".into(), json!(msg.as_str()));
        m.insert("SourceContext".into(), json!(context));
        m.insert("Application".into(), json!("run"));
        m.insert("Process".into(), json!("cli"));
        m.insert("Version".into(), json!(env!("CARGO_PKG_VERSION")));
        m.insert("ProcessId".into(), json!(self.pid));
        m.insert("Os".into(), json!(std::env::consts::OS));
        m.insert("SessionId".into(), json!(self.run_id));
        for (k, v) in props {
            let key = if k.starts_with('@') {
                format!("@{k}")
            } else {
                (*k).to_string()
            };
            m.insert(key, v.0.clone());
        }
        let line = Value::Object(m).to_string();
        if let Some(path) = &self.file {
            let (path, line) = (path.clone(), line.clone());
            let fault = Arc::clone(&self.fault);
            let done = self.disk.run(move || {
                let folder = path.parent().map_or(Ok(()), std::fs::create_dir_all);
                // The threads and the programs of a run share the file.
                let written = folder.and_then(|()| paddock_env::append_line(&path, &line));
                if let Err(why) = written {
                    first_of(&fault, || why.to_string());
                }
            });
            match done {
                // One that comes late is written when the disk answers.
                Ok(()) | Err(Undone::Late) => {}
                Err(Undone::NoThread) => first_of(&self.fault, || {
                    "the system gives no thread to write it".into()
                }),
                Err(Undone::Broken) => {
                    first_of(&self.fault, || "a write broke off with a panic".into())
                }
                Err(Undone::Full) => first_of(&self.fault, || {
                    "lines were left out, too many waited for a disk that did not answer".into()
                }),
            }
        }
        if self.verbose {
            let extra: Vec<String> = props.iter().map(|(k, v)| format!("{k}={}", v.0)).collect();
            eprintln!("run[{}] {msg} {}", self.run_id, extra.join(" "));
        }
        if let Ok(mut mem) = self.mem.lock() {
            if mem.len() >= MEM_LINES {
                mem.drain(..MEM_LINES / 2);
            }
            mem.push(line);
        }
    }

    /// Shorthand: an Info event.
    pub fn info(&self, context: &str, msg: impl Into<Safe>, props: &[(&str, Field)]) {
        self.event(Level::Info, context, msg, props);
    }

    /// Shorthand: a Warning event.
    pub fn warn(&self, context: &str, msg: impl Into<Safe>, props: &[(&str, Field)]) {
        self.event(Level::Warn, context, msg, props);
    }

    /// Every line recorded by this logger so far.
    pub fn lines(&self) -> Vec<String> {
        self.mem.lock().map(|m| m.clone()).unwrap_or_default()
    }

    /// Whether some recorded line contains `needle`.
    pub fn has(&self, needle: &str) -> bool {
        self.lines().iter().any(|l| l.contains(needle))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The threads of a run write one log: each event is one line of its own.
    #[test]
    fn events_of_many_threads_keep_their_own_lines() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("log.clef");
        let log = Logger::new(
            "r-1".into(),
            1,
            std::sync::Arc::new(crate::clock::SystemClock),
            Some(file.clone()),
            false,
        )
        .waiting(paddock_testkit::HANG_GUARD);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..200 {
                        log.info("run.test", "an event", &[]);
                    }
                });
            }
        });
        let said = std::fs::read_to_string(&file).unwrap();
        let broken: Vec<&str> = said
            .lines()
            .filter(|l| serde_json::from_str::<serde_json::Value>(l).is_err())
            .collect();
        assert!(
            broken.is_empty(),
            "{} broken lines, first {:?}",
            broken.len(),
            broken.first()
        );
        assert_eq!(said.lines().count(), 8 * 200);
    }
}
