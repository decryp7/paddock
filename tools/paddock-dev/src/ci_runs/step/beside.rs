//! A second command that runs at the same time as the step's own (`ci step --beside`, roadmap 1924): CI's Clippy and its look by type read
//! the same code, and most of the time each uses one processor.
//!
//! Each of the two waits for room by itself: here when its kind or its own words say that it compiles, else the command asks when it starts a
//! compiler (`dev check dropped-errors` does, `run_step::after_room`; tests/it/room_in_ci.rs reads every step line of CI). Each has a record, a name and a result of its own. Both results count, and a stop reaches both. The
//! first prints as it goes; what the second prints comes whole after it, so that the two don't mix.

use super::{Recorder, StepArgs, code_of, command_of, find_recorder, launched, room_or_stop};
use crate::log_text::{eline, or_warn};
use crate::stop_signals::Told;
use paddock_run::launch::{self, By, LogFile, NotRun, Own, Step, Target};
use paddock_run::programs::Title;
use paddock_run::room::Admission;
use std::fs::File;
use std::io::Seek;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// The second command, as `--beside` names it: `<name>=<words>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Beside {
    /// Its name in the record and in the log.
    pub name: String,
    /// The command and its arguments.
    pub words: Vec<String>,
}

impl Beside {
    /// Reads `<name>=<words>`. The words are parted at spaces, and no shell reads them: a quote would be a part of a word, so it is refused.
    ///
    /// # Errors
    /// What is missing or can't be read.
    pub fn read(given: &str) -> Result<Beside, String> {
        let (name, command) = given.split_once('=').ok_or("write it as <name>=<command>")?;
        if command.contains(['"', '\'', '\\']) {
            return Err("its command is parted at spaces alone, so it can't hold a quote or a backslash".into());
        }
        let words: Vec<String> = command.split_whitespace().map(String::from).collect();
        if name.trim().is_empty() || words.is_empty() {
            return Err("it needs a name and a command: <name>=<command>".into());
        }
        Ok(Beside {
            name: name.trim().into(),
            words,
        })
    }
}

/// How one of the two ended.
struct Done {
    name: String,
    code: i32,
    took: Option<Duration>,
    stopped: Option<i32>,
}

impl Done {
    fn line(&self) -> String {
        let took = self.took.map(|t| format!(" after {:.0} s", t.as_secs_f64())).unwrap_or_default();
        match self.code {
            0 => format!("{} ended well{took}", self.name),
            code => format!("::error::{} failed (exit {code}){took}", self.name),
        }
    }
}

/// What both are started with.
struct Two<'a> {
    args: &'a StepArgs,
    recorder: Option<&'a Recorder>,
    dir: &'a Path,
}

impl Two<'_> {
    /// Runs one of them to its end, once there is room for it. `words` is its command as it was given: the record's key is made of that.
    fn one(&self, title: Title, words: &[String], target: Arc<dyn Target>, told: &Told) -> Done {
        let name = title.as_str().to_string();
        let room = match self.recorder.map(|r| room_or_stop(r, &title, self.args.kind, words, told)) {
            Some(Ok(room)) => room,
            Some(Err(signal)) => {
                return Done {
                    name,
                    code: paddock_run::exit::SIGNAL + signal,
                    took: None,
                    stopped: Some(signal),
                };
            }
            None => Admission::default(),
        };
        let argv = room.words().unwrap_or(words);
        let step = Step {
            target,
            ..Step::new(command_of(argv), argv.first().cloned().unwrap_or_default(), title, self.args.kind)
        };
        let ended = match self.recorder {
            Some(recorder) => {
                let record = recorder.record(&step.title, words.to_vec(), self.dir);
                recorder.admitted(&room, step, record, &mut || told.next())
            }
            None => launched(step, None, &mut || told.next()),
        };
        let ended = match ended {
            Err(NotRun::Unrecorded(step, why)) if self.recorder.is_some() => {
                launch::say(&format!("{name} is not recorded: {why}"));
                launched(*step, None, &mut || told.next())
            }
            other => other,
        };
        let (code, took, stopped) = match ended {
            Ok(ended) => {
                let stopped = if let By::Stop(signal) = ended.by { Some(signal) } else { None };
                (code_of(&ended), Some(ended.took), stopped)
            }
            Err(NotRun::NoStart(code, why)) => {
                launch::say(&why);
                (code, None, None)
            }
            Err(NotRun::Unrecorded(_, why)) => {
                launch::say(&format!("{name} did not run: {why}"));
                (1, None, None)
            }
        };
        Done { name, code, took, stopped }
    }
}

/// Runs both and answers with the code of the first one that failed, the step's own before the other.
pub(super) fn run(args: &StepArgs, beside: &Beside) -> i32 {
    let get = crate::process_env::var;
    let dir = or_warn(std::env::current_dir(), "the folder of this step is not known").unwrap_or_default();
    let title = Title::given(args.name.as_deref());
    let recorder = find_recorder(&get, &dir, title.as_str());
    let (told, also_told) = (Told::listen(), Told::listen());
    let kept = or_warn(
        tempfile::tempfile().and_then(|file| Ok((file.try_clone()?, Arc::new(LogFile::new(file))))),
        &format!(
            "what {} prints can't be kept, so it stands between the lines of this step",
            beside.name
        ),
    );
    let target: Arc<dyn Target> = match &kept {
        Some((_, log)) => Arc::clone(log) as Arc<dyn Target>,
        None => Arc::new(Own),
    };
    let two = Two {
        args,
        recorder: recorder.as_ref(),
        dir: &dir,
    };
    let (first, second) = std::thread::scope(|scope| {
        let second = scope.spawn(|| {
            let title = Title::given(Some(&beside.name));
            two.one(title, &beside.words, target, &also_told)
        });
        let first = two.one(title, &args.command, Arc::new(Own), &told);
        (first, second.join())
    });
    // Its thread failed, and said so itself.
    let second = second.unwrap_or_else(|_| Done {
        name: beside.name.clone(),
        code: 1,
        took: None,
        stopped: None,
    });
    if let Some((file, log)) = kept {
        eline(&format!("---- {}, which ran at the same time:", second.name));
        or_warn(print(file), &format!("what {} printed can't be shown", second.name));
        if let Some(why) = log.fault() {
            eline(&format!("::warning::the rest of what {} printed is lost: {why}", second.name));
        }
    }
    eline(&first.line());
    eline(&second.line());
    if let Some(signal) = first.stopped.or(second.stopped) {
        Told::end_by(signal);
    }
    if first.code == 0 { second.code } else { first.code }
}

fn print(mut file: File) -> std::io::Result<()> {
    file.rewind()?;
    std::io::copy(&mut file, &mut std::io::stdout().lock())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_command_is_read_as_a_name_and_words() {
        let read = Beside::read("Dropped errors, by type=bash ../dev check  dropped-errors --kit").unwrap();
        assert_eq!(read.name, "Dropped errors, by type");
        assert_eq!(read.words, ["bash", "../dev", "check", "dropped-errors", "--kit"]);
        assert_eq!(Beside::read("a=x --y=z").unwrap().words, ["x", "--y=z"]);
        for wrong in ["", "a", "a=", "a= ", "=x", "a=x 'y z'", "a=x \"y\"", "a=x\\y"] {
            assert!(Beside::read(wrong).is_err(), "{wrong:?}");
        }
    }
}
