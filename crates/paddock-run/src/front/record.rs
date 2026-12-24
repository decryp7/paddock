//! The record of a typed command (decision 1677 of 2026-12-23): a run log that holds no output, and beside it the local record with the
//! command line, masked. `./dev runs` reads both, as it does for a command run through `run`. It stays on this machine: a front writes
//! none in CI, where the machine's settings record nothing.
//!
//! **A record never stops a typed command.** Everything that reads or writes for it is done [`Beside`] the command, on a thread of its own:
//! a panic there, a disk that does not answer or a full one costs the record, and the command starts and ends as it would without.

use crate::capture::{self, Keep, RunEnd, RunLog};
use crate::launch::{self, LocalCommand};
use crate::log::Field;
use crate::programs::{Id, Span};
use crate::runner::{CLEANER, LOCAL_CMD, clean_run_logs};
use crate::safe::{Argv, Repeat};
use crate::session::Session;
use crate::timefmt::stamp_text;
use paddock_proc::ProcessId;
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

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

/// What the end of a typed command may wait for its record.
const LAST_LINES: Duration = Duration::from_secs(1);
/// The thread of the record.
pub(super) const THREAD: &str = "front-record";

/// How a typed command ended.
pub struct Ended {
    /// The exit code the front leaves with.
    pub code: i32,
    /// How long it ran.
    pub took: Duration,
}

/// The record in the making, beside the command.
pub struct Beside {
    end: Sender<Ended>,
    done: Receiver<Result<(), String>>,
}

impl Beside {
    /// Runs `record` on a thread of its own. It is handed the command's end when that comes, and answers why there is no whole record.
    pub fn start(
        record: impl FnOnce(&Receiver<Ended>) -> Result<(), String> + Send + 'static,
    ) -> Beside {
        let (end, ended) = channel();
        let (say, done) = channel();
        // Without the thread nobody answers, and the end says so.
        let thread = std::thread::Builder::new().name(THREAD.into());
        drop(thread.spawn(move || say.send(record(&ended))));
        Beside { end, done }
    }

    /// Tells the end, and waits [`LAST_LINES`] at most until it is written.
    ///
    /// # Errors
    ///
    /// Why the command is not on record.
    pub fn finish(self, end: Ended) -> Result<(), String> {
        // Whoever is not there any more says so below.
        let _ = self.end.send(end);
        self.done
            .recv_timeout(LAST_LINES)
            .unwrap_or_else(|e| match e {
                RecvTimeoutError::Timeout => Err("the disk of the run logs does not answer".into()),
                RecvTimeoutError::Disconnected => Err("the part that writes it failed".into()),
            })
    }
}

/// Keeps a panic of the record's threads off the command's errors: [`Beside::finish`] tells the record's own in plain words, and the clean-up
/// is done again by the next command.
pub fn quiet_panics() {
    let others = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !matches!(std::thread::current().name(), Some(THREAD | CLEANER)) {
            others(info);
        }
    }));
}

/// The line to a person whose typed command is not on record.
pub fn unrecorded(tool: &str, why: &str) -> String {
    format!(
        "front: `{tool}` ran as usual, but it is not on record: {why}. Next: check that the disk of the run logs is there and has room; DEVKIT_FRONT=off runs the tools without a record"
    )
}

/// The record of one typed command, from its start to its end.
pub struct Typed {
    log: RunLog,
}

impl Typed {
    /// Writes the start of `tool args` in `cwd`. `None` when this machine records nothing.
    ///
    /// # Errors
    ///
    /// Why it cannot be written, with the secrets of the environment taken out (logged too).
    pub fn begin(
        h: &Session,
        tool: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<Option<Typed>, String> {
        if !h.cfg.record {
            return Ok(None);
        }
        Typed::make(h, tool, args, cwd).map(Some).map_err(|why| {
            let why = h.own(&why);
            h.log.warn(
                "run.front",
                "this command is not recorded",
                &[("Error", Field::from(why.clone()))],
            );
            why.to_string()
        })
    }

    fn make(h: &Session, tool: &str, args: &[String], cwd: &Path) -> Result<Typed, String> {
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
        let own = ProcessId::of(std::process::id()).ok_or("this process cannot be looked at")?;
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
            launch::local_file_of(&capture::record_of(log.path()), &trace, &Span::step(own, 1));
        launch::write_command(&path, &command, cwd, now)
            .map_err(|e| format!("no record of the command: {e}"))?;
        Ok(Typed { log })
    }

    /// Writes the end.
    ///
    /// # Errors
    ///
    /// Why it could not be written.
    pub fn end(self, end: &Ended) -> Result<(), String> {
        let end = RunEnd {
            exit: end.code,
            seconds: end.took.as_secs_f64(),
            hung: false,
            class: None,
            quiet_max_secs: None,
            held_secs: None,
        };
        let lost = self.log.finish(&Default::default(), &end);
        lost.why.map_or(Ok(()), |why| {
            Err(format!("its end could not be written: {why}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            code: 0,
            took: Duration::ZERO,
        };
        let ends_on = |disk: Box<dyn std::io::Write + Send>| {
            let log = RunLog::over("x.log".into(), false, disk, Default::default()).unwrap();
            Typed { log }.end(&end)
        };
        assert!(ends_on(Box::new(Full)).unwrap_err().contains("end"));
        assert_eq!(ends_on(Box::new(std::io::sink())), Ok(()));
    }
}
