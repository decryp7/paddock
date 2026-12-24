//! The record of a typed command (decision 1677 of 2026-12-23): a run log that holds no output, and beside it the local record with the
//! command line, masked. `./dev runs` reads both, as it does for a command run through `run`. It stays on this machine: a front writes
//! none in CI, where the machine's settings record nothing. A record that cannot be made costs the command nothing.

use crate::capture::{self, Keep, RunEnd, RunLog};
use crate::launch::{self, LocalCommand};
use crate::log::Field;
use crate::programs::{Id, Span};
use crate::runner::LOCAL_CMD;
use crate::safe::{Argv, Repeat};
use crate::session::Session;
use crate::timefmt::stamp_text;
use paddock_proc::ProcessId;
use std::path::Path;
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

/// The record of one typed command, from its start to its end.
pub struct Typed {
    log: RunLog,
}

impl Typed {
    /// Writes the start of `tool args` in `cwd`. `None` when this machine records nothing, or it cannot be written (logged).
    pub fn begin(h: &Session, tool: &str, args: &[String], cwd: &Path) -> Option<Typed> {
        if !h.cfg.record {
            return None;
        }
        Typed::make(h, tool, args, cwd)
            .inspect_err(|why| {
                h.log.warn(
                    "run.shim",
                    "this command is not recorded",
                    &[("Error", Field::from(h.own(why)))],
                );
            })
            .ok()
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
        let path =
            launch::local_file_of(&capture::record_of(log.path()), &trace, &Span::step(own, 1));
        launch::write_command(&path, &command, cwd, now)
            .map_err(|e| format!("no record of the command: {e}"))?;
        Ok(Typed { log })
    }

    /// Writes the end.
    pub fn end(self, code: i32, took: Duration, hung: bool) {
        let end = RunEnd {
            exit: code,
            seconds: took.as_secs_f64(),
            hung,
            class: None,
            quiet_max_secs: None,
            held_secs: None,
        };
        // What it could not take is output, and none is kept.
        let _ = self.log.finish(&Default::default(), &end);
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
}
