//! The record of a typed command (decision 1677 of 2026-12-23): a run log that holds no output, and beside it the local record with the
//! command line, masked. `./dev runs` reads both, as it does for a command run through `run`. It stays on this machine: a front writes
//! none in CI, where the machine's settings record nothing.
//!
//! **A record never stops a typed command.** Everything that reads or writes for it is done [`Beside`] the command, on a thread of its own
//! (on Unix in a process of its own, `helper`): a panic there, a disk that does not answer or a full one costs the record, and the command
//! starts and ends as it would without. Only on Windows, where the front waits for the command, it can end a moment later (`shim`).

use crate::capture::{self, Keep, RunEnd, RunLog};
use crate::launch::{self, LocalCommand};
use crate::programs::{Id, Span};
use crate::runner::{LOCAL_CMD, clean_run_logs};
use crate::safe::{Argv, Repeat};
use crate::session::Session;
use crate::timefmt::stamp_text;
use paddock_proc::ProcessId;
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// The options of git that take the next word, so that it is not taken for the subcommand.
const GIT_WITH_VALUE: &[&str] = &[
    "-C",
    "-c",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--exec-path",
    "--config-env",
];
/// A longer word is no subcommand.
const LONGEST_SUBCOMMAND: usize = 30;

/// git's subcommand among `args`; `None` when there is none, or the word in its place is no plain name.
fn git_subcommand(args: &[String]) -> Option<&str> {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        if GIT_WITH_VALUE.contains(&word.as_str()) {
            words.next();
        } else if !word.starts_with('-') {
            let plain = word.len() <= LONGEST_SUBCOMMAND
                && word.chars().all(|c| c.is_ascii_lowercase() || c == '-');
            return plain.then_some(word.as_str());
        }
    }
    None
}

/// The words of a typed command that a record may hold: all of them, or of git its name and subcommand.
fn words(tool: &str, args: &[String]) -> Vec<String> {
    let kept: Vec<String> = match tool {
        "git" => git_subcommand(args).map(String::from).into_iter().collect(),
        _ => args.to_vec(),
    };
    std::iter::once(tool.to_string()).chain(kept).collect()
}

/// The thread of the record.
const THREAD: &str = "front-record";

/// How a typed command ended.
pub struct Ended {
    /// Its exit code as a shell tells it, or why nobody can say it.
    pub how: Result<i32, String>,
    /// How long it ran.
    pub took: Duration,
}

/// What a record lacks, and why.
#[derive(Debug, PartialEq, Eq)]
pub enum Gap {
    /// All of it, or its end.
    Missing(String),
    /// The exit code alone: nobody can say it.
    NoCode(String),
}

impl<T: Into<String>> From<T> for Gap {
    fn from(why: T) -> Gap {
        Gap::Missing(why.into())
    }
}

/// The record in the making, beside the command.
pub struct Beside {
    end: Sender<Ended>,
    done: Receiver<Result<Result<(), Gap>, String>>,
}

/// Runs `work` on a thread of the record; [`answer`] asks for what it answers.
pub(super) fn on_its_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Receiver<Result<T, String>> {
    on(std::thread::Builder::new().name(THREAD.into()), work)
}

/// [`on_its_thread`], on `thread`.
fn on<T: Send + 'static>(
    thread: std::thread::Builder,
    work: impl FnOnce() -> T + Send + 'static,
) -> Receiver<Result<T, String>> {
    let (say, done) = channel();
    let not_started = say.clone();
    // Whoever does not wait for the answer any more has said so.
    let started = thread.spawn(move || paddock_env::nobody_waits(say.send(Ok(work()))));
    if let Err(why) = started {
        let why = format!("the system gave no thread for it: {why}");
        paddock_env::nobody_waits(not_started.send(Err(why)));
    }
    done
}

/// What the work of [`on_its_thread`] answers until `until`, or why there is no answer.
pub(super) fn answer<T>(done: &Receiver<Result<T, String>>, until: Instant) -> Result<T, String> {
    let left = until.saturating_duration_since(Instant::now());
    // clock: matter — a disk that does not answer must not hold a command that a person typed; what may be missing is said
    match done.recv_timeout(left) {
        Ok(answer) => answer,
        Err(RecvTimeoutError::Timeout) => {
            Err("it was not written in time (a slow disk or a busy machine)".into())
        }
        Err(RecvTimeoutError::Disconnected) => Err("the part that writes it failed".into()),
    }
}

impl Beside {
    /// Runs `record` on a thread of its own. It is handed the command's end when that comes, and answers why there is no whole record.
    pub fn start(
        record: impl FnOnce(&Receiver<Ended>) -> Result<(), Gap> + Send + 'static,
    ) -> Beside {
        let (end, ended) = channel();
        let done = on_its_thread(move || record(&ended));
        Beside { end, done }
    }

    /// Tells the end, and waits until `until` at most until it is written.
    ///
    /// # Errors
    ///
    /// What the record lacks, as far as that is known by then.
    pub fn finish(self, end: Ended, until: Instant) -> Result<(), Gap> {
        // Whoever is not there any more says so below.
        paddock_env::nobody_waits(self.end.send(end));
        answer(&self.done, until)?
    }
}

/// Keeps a panic of the record's threads off the command's errors, where the two share them: [`Beside::finish`] tells the record's own in plain
/// words, and the clean-up is done again by the next command.
#[cfg(any(not(unix), test))]
pub fn quiet_panics() {
    let others = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !matches!(
            std::thread::current().name(),
            Some(THREAD | crate::runner::CLEANER)
        ) {
            others(info);
        }
    }));
}

/// The record of one typed command, from its start to its end.
pub struct Typed {
    log: RunLog,
}

impl Typed {
    /// Writes the start of `tool args` in `cwd`, which runs as the process `me`.
    ///
    /// # Errors
    ///
    /// Why it cannot be written.
    pub fn begin(
        h: &Session,
        tool: &str,
        args: &[String],
        cwd: &Path,
        me: ProcessId,
    ) -> Result<Typed, String> {
        let argv = Argv::new(words(tool, args));
        let secrets = &h.cfg.secrets;
        let command = LocalCommand {
            shown: secrets.command(&argv).cut(LOCAL_CMD),
            // A line without its arguments would do something else.
            repeat: if tool == "git" {
                Repeat::Masked
            } else {
                secrets.repeat(&argv, LOCAL_CMD)
            },
        };
        let trace = Id::new(h.log.run_id()).ok_or("the run's id cannot name a folder")?;
        let now = h.clock.now_micros();
        let log = RunLog::create(
            h.log.run_id(),
            &h.cfg.runs_dir(),
            &secrets.folder_name(tool),
            &stamp_text(now),
            &secrets.log_name(&argv),
            Keep::Off,
        )
        .map_err(|e| format!("no run log: {e}"))?;
        clean_run_logs(h, now);
        let path =
            launch::local_file_of(&capture::record_of(log.path()), &trace, &Span::step(me, 1));
        launch::write_command(&path, &command, cwd, now)
            .map_err(|e| format!("no record of the command: {e}"))?;
        Ok(Typed { log })
    }

    /// Writes the end.
    ///
    /// # Errors
    ///
    /// Why it could not be written, or that it has no exit code.
    pub fn end(self, end: &Ended) -> Result<(), Gap> {
        let exit = match &end.how {
            Ok(code) => *code,
            Err(why) => {
                // No end record: that one says how a command ended.
                self.log
                    .note(&"front: the command has ended, and its exit code is not known".into());
                return Err(Gap::NoCode(why.clone()));
            }
        };
        let end = RunEnd {
            exit,
            seconds: end.took.as_secs_f64(),
            hung: false,
            class: None,
            quiet_max_secs: None,
            held_secs: None,
        };
        let lost = self.log.finish(&Default::default(), &end);
        lost.why.map_or(Ok(()), |why| {
            Err(format!("its end could not be written: {why}").into())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No system gives a thread a stack of an exbibyte.
    #[test]
    fn work_that_gets_no_thread_says_so_at_once() {
        let thread = std::thread::Builder::new().stack_size(1 << 60);
        let until = Instant::now() + paddock_testkit::HANG_GUARD;
        let why = answer(&on(thread, || ()), until).unwrap_err();
        assert!(
            why.starts_with("the system gave no thread for it: "),
            "{why}"
        );
    }

    #[test]
    fn of_git_the_subcommand_is_all_that_is_kept() {
        let said = |line: &str| {
            let args: Vec<String> = line.split(' ').map(String::from).collect();
            words("git", &args).join(" ")
        };
        assert_eq!(said("commit -m a-message"), "git commit");
        assert_eq!(
            said("-C /a/folder -c user.name=someone --no-pager log -1"),
            "git log"
        );
        assert_eq!(said("--version"), "git");
        // What stands where a subcommand would, and is none.
        assert_eq!(said("ghp_NotACommand1234"), "git");
    }

    /// A disk that is full by the time the command ends.
    #[test]
    fn an_end_that_cannot_be_written_is_said() {
        struct Full;
        impl std::io::Write for Full {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::StorageFull.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let end = Ended {
            how: Ok(0),
            took: Duration::ZERO,
        };
        let ends_on = |disk: Box<dyn std::io::Write + Send>| {
            let log = RunLog::over("x.log".into(), false, disk, Default::default()).unwrap();
            Typed { log }.end(&end)
        };
        assert!(matches!(ends_on(Box::new(Full)), Err(Gap::Missing(why)) if why.contains("end")));
        assert_eq!(ends_on(Box::new(std::io::sink())), Ok(()));
    }

    /// Linux before 6.15 tells no exit code of a program that is somebody else's child: the command is on record all the same.
    #[test]
    fn a_record_without_an_exit_code_is_not_a_missing_one() {
        let log = RunLog::over("x.log".into(), false, std::io::sink(), Default::default()).unwrap();
        let end = Ended {
            how: Err("the kernel does not tell it".into()),
            took: Duration::ZERO,
        };
        assert_eq!(
            Typed { log }.end(&end),
            Err(Gap::NoCode("the kernel does not tell it".into()))
        );
    }

    /// What the end tells a view when there is no whole record; the limit is only waited for by the one that never answers.
    #[test]
    fn a_record_that_fails_or_never_answers_ends_all_the_same_and_says_why() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static SAID: AtomicBool = AtomicBool::new(false);
        let others = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let here = std::thread::current().name() == Some(THREAD);
            SAID.fetch_or(here, Ordering::SeqCst);
            others(info);
        }));
        quiet_panics();
        let long = paddock_testkit::HANG_GUARD;
        type Record = Box<dyn FnOnce(&Receiver<Ended>) -> Result<(), Gap> + Send>;
        let gap = |limit, record: Record| {
            let end = Ended {
                how: Ok(7),
                took: Duration::ZERO,
            };
            match Beside::start(record).finish(end, Instant::now() + limit) {
                Ok(()) => None,
                Err(Gap::Missing(why)) => Some(why),
                Err(Gap::NoCode(_)) => unreachable!("no record here lacks its code alone"),
            }
        };
        let failed = gap(long, Box::new(|_| panic!("the test's own panic")));
        assert_eq!(failed.unwrap(), "the part that writes it failed");
        // The words of a panic are for who mends it, not for who reads what the command wrote.
        assert!(!SAID.load(Ordering::SeqCst));
        let not_whole = gap(long, Box::new(|_| Err("no room".into())));
        assert_eq!(not_whole.unwrap(), "no room");
        let (answer, asked) = channel::<()>();
        let silent = gap(
            Duration::ZERO,
            Box::new(move |_| {
                let _ = asked.recv();
                Ok(())
            }),
        );
        assert_eq!(
            silent.unwrap(),
            "it was not written in time (a slow disk or a busy machine)"
        );
        drop(answer);
        // The control: a record that is made hears the end, and there is nothing to tell.
        let whole = gap(
            long,
            Box::new(|ended| match ended.recv() {
                Ok(Ended { how: Ok(7), .. }) => Ok(()),
                _ => Err("another end".into()),
            }),
        );
        assert_eq!(whole, None);
    }
}
