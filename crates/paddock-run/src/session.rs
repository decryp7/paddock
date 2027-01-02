//! What one run has at hand: its settings, the clock, the machine's figures, its log and its identity. The program and
//! the shim make it in [`crate::boot`]; a test makes it by hand.

use crate::clock::Clock;
use crate::config::Config;
use crate::log::Logger;
use crate::machine::LoadSource;
use crate::safe::{Argv, Safe};
use crate::timefmt::oneline;
use std::path::Path;
use std::sync::Arc;

/// One run.
pub struct Session {
    /// Settings.
    pub cfg: Config,
    /// Wall clock.
    pub clock: Arc<dyn Clock>,
    /// The machine's load and memory.
    pub load: Arc<dyn LoadSource>,
    /// The troubleshooting log of this run.
    pub log: Arc<Logger>,
    /// Where human-readable lines go (stderr in the program).
    pub say: Arc<dyn Fn(&str) + Send + Sync>,
    /// Whether a signal to stop has arrived since this was asked last; a caller that cannot tell answers no.
    pub signalled: Arc<dyn Fn() -> bool + Send + Sync>,
    /// The turn to look for room, shared with the steps that run beside it in this program.
    pub(crate) turn: Arc<crate::room::Turn>,
}

/// What a request to run is.
#[derive(Debug, Clone)]
pub struct Request {
    /// The agent name.
    pub name: Safe,
    /// The working folder.
    pub cwd: Safe,
    /// The command line as it may be kept.
    pub cmdline: Safe,
    /// The row's key in the history (`DEVKIT_RUN_ROW`: the caller's name for the row plus its workspace); `None`: no history is kept.
    pub row: Option<Safe>,
}

impl Request {
    /// The request of `name` to run `args` in the folder `cwd`. Here, once, everything in it becomes a text that may be kept.
    pub fn new(cfg: &Config, name: &str, cwd: &Path, args: &Argv, row: Option<&str>) -> Request {
        let line = |s: &str| cfg.secrets.own(&oneline(s));
        Request {
            name: line(name),
            cwd: line(&cwd.to_string_lossy()),
            cmdline: cfg.secrets.command(args),
            row: row
                .map(|r| line(&crate::history::clean_key(r)))
                .filter(|r| !r.as_str().is_empty()),
        }
    }
}

impl Session {
    /// A run over the given ports. `say` receives the human-readable lines.
    pub fn new(
        cfg: Config,
        clock: Arc<dyn Clock>,
        load: Arc<dyn LoadSource>,
        log: Arc<Logger>,
        say: Arc<dyn Fn(&str) + Send + Sync>,
    ) -> Session {
        // Every line goes through here, whoever words it.
        let secrets = cfg.secrets.clone();
        let say = Arc::new(move |line: &str| say(secrets.own(line).as_str()));
        Session {
            cfg,
            clock,
            load,
            log,
            say,
            signalled: Arc::new(|| false),
            turn: Arc::default(),
        }
    }

    /// A small write into the state folder that does not hold the run ([`crate::disk`]).
    ///
    /// # Errors
    ///
    /// The write's own, and why there is no answer of it.
    pub(crate) fn on_disk(
        &self,
        write: impl FnOnce() -> std::io::Result<()> + Send + 'static,
    ) -> std::io::Result<()> {
        let why = |why: crate::disk::NoAnswer| Err(std::io::Error::other(why.to_string()));
        self.log.on_disk(write).unwrap_or_else(why)
    }

    /// Why the troubleshooting log may lack a line of this run: the disk did not answer, or it refused one. `None`: every line is there.
    pub(crate) fn log_lacks(&self) -> Option<String> {
        if self.log.is_silent() {
            return Some(format!(
                "a write into {} was not done in time (a slow disk or a busy machine)",
                self.cfg.root.display()
            ));
        }
        let why = self.log.fault()?;
        let file = self.log.file().map(|f| f.display().to_string());
        Some(format!("{}: {why}", file.unwrap_or_default()))
    }

    /// Now, in epoch seconds.
    pub fn now(&self) -> u64 {
        self.clock.now_secs()
    }

    /// A line or a path of our own as it may be kept.
    pub fn own(&self, text: &str) -> Safe {
        self.cfg.secrets.own(text)
    }
}
