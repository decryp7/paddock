//! Writes down a command that throttle starts and waits for itself, on this machine. The record is the launcher's own; what throttle does with
//! the command stays as it is.

use super::*;
use crate::programs::{Answer, AnswerWord, Service, Slug, tell_to};
use std::sync::atomic::AtomicU64;

/// A command that is about to start.
pub struct Observer {
    record: Record,
    files: Files,
    span: Span,
}

/// Bytes counted by somebody else.
struct Counted(Arc<AtomicU64>);

impl Printed for Counted {
    fn bytes(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn build(&self, _: &dyn Fn(&str) -> bool) -> Option<crate::programs::Build> {
        None
    }
}

impl Observer {
    /// Makes the files of `record` for `program`. `Err` says why the command goes unrecorded.
    pub fn new(record: Record, program: &str) -> Result<Observer, String> {
        let own =
            ProcessId::of(std::process::id()).ok_or("this process cannot read its own start")?;
        let span = next_span(own);
        let files = files(&record, program, &span)?;
        Ok(Observer {
            record,
            files,
            span,
        })
    }

    /// Tells the command which step it runs in and where its tools write their facts.
    pub fn tell(&self, command: &mut Command) {
        command.env(PARENT_ID_VAR, self.span.as_str());
        command.env(FACTS_FILE_VAR, &self.files.facts);
    }

    /// Takes the files away again: nothing ran.
    pub fn discard(self) {
        self.files.writer.discard(&self.files.path);
    }

    /// Begins to look at the started command `root`; `printed` is counted by who reads its output.
    pub fn start(
        self,
        root: ProcessId,
        title: Title,
        work: Work,
        printed: Arc<AtomicU64>,
    ) -> Observing {
        let Observer {
            record,
            files,
            span,
        } = self;
        let place = Place {
            trace: record.trace,
            span,
            parent: record.parent,
            job: record.job,
            step: title,
        };
        let mut writer = files.writer;
        writer.line(&first(place.clone(), files.named.clone(), root, work));
        let at = SystemClock.now_micros();
        let facts = files.facts.clone();
        let watch = Watcher {
            looker: Looker::of(root),
            program: files.named,
            place,
            sample: record.sample,
            listed: record.listed,
            printed: Arc::new(Counted(printed)),
            facts: files.facts,
            key: record.key,
            writer,
            local: record
                .local
                .and_then(|c| Local::start(&files.local, &c, at)),
        }
        .start();
        Observing {
            watch,
            facts,
            begun: Instant::now(),
        }
    }
}

/// A command that runs.
pub struct Observing {
    watch: Watch,
    facts: PathBuf,
    begun: Instant,
}

/// The service a step waited for while its log's disk was behind.
const LOG: &str = "run-log";

impl Observing {
    /// The step stood still for `held` because its log's disk was behind.
    pub fn held(&self, held: Duration) {
        let duration_ms = ms(held);
        if let Some(service) = Slug::new(LOG).filter(|_| duration_ms > 0) {
            let fact = Fact::Service(Service {
                service,
                tries: 1,
                duration_ms,
                answer: Answer::Word(AnswerWord::Ok),
            });
            // A record without it is still right about everything it says.
            let _ = tell_to(&self.facts, [fact]);
        }
    }

    /// Writes the end. `by` is who ended it; `status` is `None` when the system did not say.
    pub fn finish(self, status: Option<ExitStatus>, by: By) -> Result<(), String> {
        let end = Finish {
            end: end_of(status, by, self.begun.elapsed()),
            left: Vec::new(),
            left_as: Outcome::Released,
            totals: None,
        };
        self.watch.finish(end)
    }
}
