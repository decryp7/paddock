//! The warnings of the crates below this one. They are written through the `log` crate, and a program without a logger writes them for nobody:
//! "the list of processes could not be read" would be known to no one.
//!
//! One logger for the whole process. While a run goes on, a warning goes into the run's log and to the person; otherwise to the errors.

use crate::log::Logger;
use crate::mask::Secrets;
use log::kv::{Key, Value, VisitSource};
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// Where the lines of the run that goes on are said.
type Say = Arc<dyn Fn(&str) + Send + Sync>;

/// The run that goes on. Its log is not held here: a run that has ended gets no more lines.
struct Route {
    log: Weak<Logger>,
    secrets: Secrets,
    say: Say,
}

static ROUTE: Mutex<Option<Route>> = Mutex::new(None);

struct Warnings;

/// Starts to listen. A program calls it first of all; a second call changes nothing.
pub fn hear() {
    // One who listens already hears them too: a program that has a logger of its own keeps it.
    if log::set_logger(&Warnings).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
}

/// From here on they belong to the run with this log.
pub(crate) fn belong_to(log: &Arc<Logger>, secrets: &Secrets, say: &Say) {
    hear();
    *ROUTE.lock().unwrap_or_else(PoisonError::into_inner) = Some(Route {
        log: Arc::downgrade(log),
        secrets: secrets.clone(),
        say: Arc::clone(say),
    });
}

/// The values beside a line, as text.
#[derive(Default)]
struct Beside {
    text: String,
    /// The person knows it: how one call of a tool ended, or a state that was decided.
    known: bool,
}

impl<'a> VisitSource<'a> for Beside {
    fn visit_pair(&mut self, key: Key<'a>, value: Value<'a>) -> Result<(), log::kv::Error> {
        self.known |= ["Tool", "Decided"].contains(&key.as_str());
        self.text.push_str(&format!(", {key}: {value}"));
        Ok(())
    }
}

impl log::Log for Warnings {
    fn enabled(&self, of: &log::Metadata<'_>) -> bool {
        of.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let mut beside = Beside::default();
        // A value that cannot be shown costs itself and those after it, not the line.
        if let Err(why) = record.key_values().visit(&mut beside) {
            beside.text += &format!(", and a value that cannot be shown: {why}");
        }
        let line = format!("{}{}", record.args(), beside.text);
        // The lock is not held while the line is written: writing it may take as long as the disk does.
        let run = {
            let route = ROUTE.lock().unwrap_or_else(PoisonError::into_inner);
            let of = |r: &Route| Some((r.log.upgrade()?, r.secrets.clone(), Arc::clone(&r.say)));
            route.as_ref().and_then(of)
        };
        let run = run.map(|(log, secrets, say)| (log, secrets.own(&line), say));
        if let Some((log, line, _)) = &run {
            log.warn("run.below", line.clone(), &[]);
        }
        // How a tool's call ended is the answer its caller got, and many ask with one that may fail (`git merge-base --is-ancestor`). And
        // `ci step` promises the command's output as it is: a decided state of the machine would stand before it at every step.
        if beside.known {
            return;
        }
        match run {
            Some((_, line, say)) => say(line.as_str()),
            None => crate::boot::to_errors(&format!("warning: {line}")),
        }
    }

    fn flush(&self) {}
}

#[cfg(test)]
mod tests {
    use super::Secrets;
    use crate::config::Config;
    use crate::places::Host;
    use std::sync::{Arc, Mutex};

    /// What the crates below warn of reaches the person and the run's log, with its values and without a secret; how a tool's call ended
    /// and a decided state only the log; and what is no warning, nobody.
    #[test]
    fn a_warning_from_below_reaches_the_person_and_the_log_of_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().to_string_lossy().into_owned();
        let get = |k: &str| (k == "DEVKIT_RUN_DIR").then(|| state.clone());
        let (mut cfg, _) = Config::from_env(&get, &Host::none());
        cfg.secrets = Secrets::of([("SOME_TOKEN".into(), "hush-hush-1234".into())]);
        let said = Arc::new(Mutex::new(Vec::<String>::new()));
        let to = Arc::clone(&said);
        let session = crate::boot::session_with(
            cfg,
            &[],
            "one",
            Arc::new(move |m: &str| to.lock().unwrap().push(m.into())),
        );
        log::warn!(Pid = 7; "the list could not be read: hush-hush-1234");
        log::warn!(Tool = "git"; "tool.run failed");
        log::warn!(Decided = "somewhere"; "the guard is off");
        log::info!("nobody asked");
        struct Broken;
        impl log::kv::Source for Broken {
            fn visit<'a>(
                &'a self,
                _: &mut dyn log::kv::VisitSource<'a>,
            ) -> Result<(), log::kv::Error> {
                Err(log::kv::Error::msg("half a value"))
            }
        }
        let broken = log::Record::builder()
            .level(log::Level::Warn)
            .args(format_args!("a name was lost"))
            .key_values(&Broken)
            .build();
        log::logger().log(&broken);
        let said = said.lock().unwrap().join("\n");
        assert!(
            said.contains("the list could not be read") && said.contains("Pid: 7"),
            "{said}"
        );
        assert!(
            !said.contains("hush-hush")
                && !said.contains("git")
                && !said.contains("guard")
                && !said.contains("nobody"),
            "{said}"
        );
        let kept = [
            "the list could not be read",
            "tool.run failed, Tool: git",
            "a name was lost, and a value that cannot be shown: half a value",
            "the guard is off, Decided: somewhere",
        ];
        for part in kept {
            assert!(session.log.has(part), "{part}");
        }
        assert!(!session.log.has("hush-hush") && !session.log.has("nobody"));
    }
}
