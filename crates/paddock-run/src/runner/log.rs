//! What a run keeps of its command: the run log with its output, the end of its errors, and its record.

use crate::capture::{self, RunLog, Stream};
use crate::exit::tail_text as tail_of;
use crate::launch::{Record, Target, cut_by};
use crate::log::{Field, Level};
use crate::programs::Id;
use crate::safe::{Argv, Safe};
use crate::session::Session;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

/// The longest masked command line in a record that stays on this machine (decision 1677 of 2026-12-23).
pub(crate) const LOCAL_CMD: usize = 1000;
/// How often the machine's state is written into such a record.
const SAMPLE: Duration = Duration::from_secs(5);

/// The record of a command on this machine, beside its run log. `None` when it is off or cannot be made: the command runs without.
pub(super) fn record(h: &Session, args: &Argv, log: &RunLog) -> Option<Record> {
    if !h.cfg.record {
        return None;
    }
    let Some(trace) = Id::new(h.log.run_id()) else {
        not_recorded(h, "the run's id cannot name a folder");
        return None;
    };
    Some(Record {
        folder: capture::record_of(log.path()),
        trace,
        parent: h.cfg.parent.clone(),
        job: None,
        sample: SAMPLE,
        judge: Some(h.cfg.judge),
        // Every name may stand here: the record stays on this machine.
        listed: Arc::new(|_| true),
        key: None,
        local: Some(crate::launch::LocalCommand {
            shown: h.cfg.secrets.command(args).cut(LOCAL_CMD),
            repeat: h.cfg.secrets.repeat(args, LOCAL_CMD),
        }),
        about: h.cfg.about.clone(),
        made: None,
    })
}

pub(super) fn not_recorded(h: &Session, why: &str) {
    h.log.warn(
        "run.record",
        h.own(&format!("this command is not recorded: {why}")),
        &[],
    );
}

/// The thread of the clean-up.
pub(crate) const CLEANER: &str = "run-clean";

/// Cleans the folders of the run logs and of the troubleshooting log when that is due, beside the command: nothing waits for it, and a
/// command that ends first leaves the rest to the next. Whoever adds a log starts it: a run, and the front of a tool.
pub(crate) fn clean_run_logs(h: &Session, now_micros: u64) {
    let runs = h.cfg.runs_dir();
    let now = std::time::UNIX_EPOCH + Duration::from_micros(now_micros);
    let log = Arc::clone(&h.log);
    let secrets = h.cfg.secrets.clone();
    let own_logs = h.cfg.logs_dir();
    let clean = move || {
        let Some(mut c) = capture::clean_when_due(&runs, now) else {
            return;
        };
        capture::clean_own_logs(&own_logs, now, &mut c);
        let (level, what) = if c.failed.is_empty() {
            (Level::Info, "old run logs removed")
        } else {
            (Level::Warn, "the clean-up of the old run logs is not whole")
        };
        log.event(
            level,
            "run.capture",
            what,
            &[
                ("Removed", Field::from(c.logs)),
                ("Folders", Field::from(c.folders)),
                ("NotRemoved", Field::from(c.failed.len())),
                (
                    "FirstError",
                    Field::from(
                        c.failed
                            .first()
                            .map(|(p, e)| secrets.own(&format!("{}: {e}", p.display()))),
                    ),
                ),
            ],
        );
    };
    let started = std::thread::Builder::new()
        .name(CLEANER.into())
        .spawn(clean);
    has_started(h, started);
}

/// Nothing waits for the clean-up; one that did not start is a warning.
fn has_started(h: &Session, started: std::io::Result<std::thread::JoinHandle<()>>) {
    if let Err(why) = started {
        h.log.warn(
            "run.capture",
            "the clean-up of the old run logs could not start; the next run tries again",
            &[("Error", Field::from(h.own(&why.to_string())))],
        );
    }
}

/// Opens the run's log in `<runs>/<agent>/` ([`crate::capture`]) and says where it is. `None` (said, never a
/// failure of the run) when it cannot be written: the output still reaches the terminal.
pub(super) fn open_run_log(h: &Session, name: &Safe, args: &Argv) -> Option<Arc<RunLog>> {
    let runs = h.cfg.runs_dir();
    let agent = h.cfg.secrets.folder_name(name.as_str());
    let now = h.clock.now_micros();
    let stamp = crate::timefmt::stamp_text(now);
    match RunLog::create(
        h.log.run_id(),
        &runs,
        &agent,
        &stamp,
        &h.cfg.secrets.log_name(args),
        if h.cfg.copy {
            capture::Keep::Masked(h.cfg.secrets.clone())
        } else {
            capture::Keep::Off
        },
    ) {
        Ok(l) => {
            clean_run_logs(h, now);
            (h.say)(&format!("{name} run log {}", l.path().display()));
            h.log.info(
                "run.capture",
                "run log opened",
                &[("Path", Field::from(h.own(&l.path().to_string_lossy())))],
            );
            Some(Arc::new(l))
        }
        Err(e) => {
            let msg = format!(
                "no run log in {}: {e}; the output goes to the terminal only. Next: name a writable folder in DEVKIT_RUN_LOGS",
                runs.join(agent.as_str()).display()
            );
            (h.say)(&msg);
            h.log.warn("run.capture", h.own(&msg), &[]);
            None
        }
    }
}

/// Where the output of `run`'s command goes: on to the caller, the end of the errors into memory, and into the run log. The log is last: it is
/// the one that can hold the output up.
pub(super) struct Passed {
    pub on: Arc<dyn Target>,
    pub log: Option<Arc<RunLog>>,
    /// The end of the errors, when it is asked for.
    pub tail: Option<Mutex<Vec<u8>>>,
    /// Why the caller did not get all of it.
    pub cut: OnceLock<String>,
}

impl Passed {
    /// A caller that reads no more costs its own copy only: the log goes on. Any other reason is said at the end.
    fn passed_on(&self, written: std::io::Result<()>) {
        if let Some(why) = written.err().and_then(|e| cut_by(&e)) {
            // The first one is the cause.
            self.cut.get_or_init(|| why);
        }
    }

    fn keep(&self, from: Stream, piece: &[u8]) {
        if let Some(l) = &self.log {
            l.write(from, piece);
        }
    }
}

impl Target for Passed {
    fn out(&self, piece: &[u8]) -> std::io::Result<()> {
        self.passed_on(self.on.out(piece));
        self.keep(Stream::Out, piece);
        Ok(())
    }
    fn err(&self, piece: &[u8]) -> std::io::Result<()> {
        self.passed_on(self.on.err(piece));
        if let Some(t) = &self.tail {
            let mut t = t.lock().unwrap_or_else(PoisonError::into_inner);
            t.extend_from_slice(piece);
            let over = t.len().saturating_sub(TAIL_BYTES + TAIL_BEFORE);
            t.drain(..over);
        }
        self.keep(Stream::Err, piece);
        Ok(())
    }
    /// The log tells the two apart.
    fn one_place(&self) -> bool {
        false
    }
    fn cut(&self) -> Option<String> {
        let log = || self.log.as_ref().and_then(|l| l.cut());
        self.cut
            .get()
            .cloned()
            .or_else(|| self.on.cut())
            .or_else(log)
    }
    fn held(&self) -> Duration {
        self.log.as_ref().map_or(Duration::ZERO, |l| l.held())
    }
    fn let_go(&self) {
        if let Some(l) = &self.log {
            l.let_go();
        }
    }
}

pub(super) const TAIL_BYTES: usize = 16 * 1024;
/// What is kept of the errors beyond the shown part, so that a secret that lies across its beginning is still found. As long as
/// [`crate::mask`] holds back of a line.
pub(super) const TAIL_BEFORE: usize = 8 * 1024;

/// The end of what a command wrote as errors, as it may be kept: masked first and cut afterwards. `kept` is the last of it, up to
/// [`TAIL_BYTES`] and [`TAIL_BEFORE`]: when it is as long as that, it may begin with the rest of a secret, so its first part is only read.
pub(super) fn safe_tail(kept: &[u8], secrets: &crate::mask::Secrets) -> Safe {
    let text = secrets.text(&String::from_utf8_lossy(kept));
    let was_cut = kept.len() >= TAIL_BYTES + TAIL_BEFORE;
    let text = text.as_str().as_bytes();
    let from = if was_cut {
        TAIL_BEFORE.min(text.len())
    } else {
        0
    };
    secrets.own(&tail_of(&text[from..], 40, TAIL_BYTES))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mask::Secrets;

    /// A clean-up that never starts leaves the old logs, run after run: that stands in the log, once for each try.
    #[test]
    fn a_clean_up_that_gets_no_thread_is_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let (mut cfg, _) = crate::config::Config::from_env(&|_| None, &crate::places::Host::none());
        cfg.root = dir.path().to_path_buf();
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
        let log = crate::log::Logger::new("r-1".into(), 1, Arc::clone(&clock), None, false);
        let load = Arc::new(crate::machine::FakeLoad::new(1.0));
        let h = Session::new(cfg, clock, load, Arc::new(log), Arc::new(|_: &str| {}));
        has_started(&h, std::thread::Builder::new().spawn(|| ()));
        assert!(h.log.lines().is_empty(), "the control");
        has_started(&h, Err(std::io::ErrorKind::WouldBlock.into()));
        let lines = h.log.lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains("Warning") && lines[0].contains("could not start"),
            "{lines:?}"
        );
    }

    /// A caller that takes nothing, for the reason it has.
    struct Refuses(std::io::ErrorKind);
    impl Target for Refuses {
        fn out(&self, _: &[u8]) -> std::io::Result<()> {
            Err(self.0.into())
        }
        fn err(&self, _: &[u8]) -> std::io::Result<()> {
            Err(self.0.into())
        }
        fn one_place(&self) -> bool {
            false
        }
    }

    /// The command goes on when its caller takes nothing, and the reason is kept; a caller that reads no more wanted no more.
    #[test]
    fn why_the_caller_did_not_get_all_of_it_is_kept() {
        use std::io::ErrorKind::{BrokenPipe, StorageFull};
        let to = |on: Arc<dyn Target>| Passed {
            on,
            log: None,
            tail: None,
            cut: OnceLock::new(),
        };
        for (why, said) in [(StorageFull, true), (BrokenPipe, false)] {
            for errors in [false, true] {
                let one = Arc::new(to(Arc::new(Refuses(why))));
                let sent = if errors { one.err(b"a") } else { one.out(b"a") };
                assert!(sent.is_ok());
                assert_eq!(one.cut().is_some(), said, "{why:?}, errors: {errors}");
                // The caller can be such a one itself.
                assert_eq!(to(one).cut().is_some(), said, "{why:?}, errors: {errors}");
            }
        }
    }

    /// The run log is a copy of the output too: when its disk takes no more, the step hears of it.
    #[test]
    fn why_the_run_log_did_not_get_all_of_it_is_told() {
        struct Everything;
        impl Target for Everything {
            fn out(&self, _: &[u8]) -> std::io::Result<()> {
                Ok(())
            }
            fn err(&self, _: &[u8]) -> std::io::Result<()> {
                Ok(())
            }
            fn one_place(&self) -> bool {
                false
            }
        }
        struct Full;
        impl std::io::Write for Full {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::StorageFull.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let passed = |log: RunLog| Passed {
            on: Arc::new(Everything),
            log: Some(Arc::new(log)),
            tail: None,
            cut: OnceLock::new(),
        };
        let full = passed(RunLog::over("x".into(), true, Full, Secrets::default()).unwrap());
        assert_eq!(full.cut(), None, "nothing has been written yet");
        full.out(b"a line\n").unwrap();
        let why = paddock_testkit::wait::wait_for("the disk has refused it", || full.cut());
        assert_eq!(
            why,
            std::io::Error::from(std::io::ErrorKind::StorageFull).to_string()
        );
        let sink = std::io::sink();
        let well = passed(RunLog::over("x".into(), true, sink, Secrets::default()).unwrap());
        well.out(b"a line\n").unwrap();
        assert_eq!(well.cut(), None);
    }

    /// The secret stands across the beginning of what is shown, and across the beginning of what is kept at all.
    #[test]
    fn the_tail_of_the_errors_is_masked_before_it_is_cut() {
        let value = ["quiet", "Harbour", "of", "72"].concat();
        let secrets = Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
        let all = TAIL_BYTES + TAIL_BEFORE;
        for (behind, before) in [(TAIL_BYTES - 9, 100), (TAIL_BYTES - 9, all), (all - 9, all)] {
            let mut said = [
                vec![b'.'; before],
                value.clone().into_bytes(),
                vec![b'x'; behind],
            ]
            .concat();
            said.drain(..said.len().saturating_sub(all));
            let tail = safe_tail(&said, &secrets);
            assert!(tail.as_str().ends_with("xxx"), "{behind} {before}");
            for from in 0..value.len() - 4 {
                assert!(
                    !tail.as_str().contains(&value[from..from + 4]),
                    "{behind} {before}: {}",
                    &tail.as_str()[..40]
                );
            }
        }
    }

    /// Many hidden values make the text shorter than what is shown, so the beginning of what is kept would come into view.
    #[test]
    fn a_tail_full_of_secrets_does_not_show_the_half_one_it_begins_with() {
        let value = ["quiet", "Harbour", "of", "72"].concat();
        let secrets = Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
        let mut said = format!("{value} ").repeat(2000).into_bytes();
        let all = TAIL_BYTES + TAIL_BEFORE;
        said.drain(..said.len() - all);
        assert!(
            !said.starts_with(value.as_bytes()),
            "it begins inside a value"
        );
        let tail = safe_tail(&said, &secrets);
        assert!(
            !tail.as_str().contains("72 ")
                && !tail.as_str().starts_with(|c: char| c.is_alphanumeric()),
            "{tail}"
        );
    }

    #[test]
    fn a_known_value_of_no_shape_is_not_in_the_tail() {
        let value = ["quiet", "Harbour", "72"].concat();
        let secrets = Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
        let tail = safe_tail(
            format!("could not sign in as {value}\nend").as_bytes(),
            &secrets,
        );
        assert_eq!(tail.as_str(), "could not sign in as ***\nend");
    }
}
