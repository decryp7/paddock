//! What one run has at hand: its settings, the clock, the process table, the machine's figures, its log and its identity. The program and
//! the shim make it in [`crate::boot`]; a test makes it by hand.

use crate::clock::Clock;
use crate::config::Config;
use crate::log::Logger;
use crate::machine::LoadSource;
use crate::procs::Procs;
use crate::safe::Safe;
use std::sync::Arc;

/// One run.
pub struct Session {
    /// Settings.
    pub cfg: Config,
    /// Wall clock.
    pub clock: Arc<dyn Clock>,
    /// The process table.
    pub procs: Arc<dyn Procs>,
    /// The machine's load and memory.
    pub load: Arc<dyn LoadSource>,
    /// The troubleshooting log of this run.
    pub log: Arc<Logger>,
    /// This run's pid (the real one, or a made-up one in tests).
    pub pid: u32,
    /// Where human-readable lines go (stderr in the program).
    pub say: Arc<dyn Fn(&str) + Send + Sync>,
}

/// What a request to run is.
#[derive(Debug, Clone)]
pub struct Request {
    /// The agent name (one line).
    pub name: String,
    /// The working folder (one line).
    pub cwd: String,
    /// The command line as it may be kept.
    pub cmdline: Safe,
    /// The row's key in the history (`THROTTLE_ROW`: the caller's name for the row plus its workspace); `None`: no history is kept.
    pub row: Option<String>,
}

impl Session {
    /// A run over the given ports. `say` receives the human-readable lines.
    pub fn new(
        cfg: Config,
        clock: Arc<dyn Clock>,
        procs: Arc<dyn Procs>,
        load: Arc<dyn LoadSource>,
        log: Arc<Logger>,
        pid: u32,
        say: Arc<dyn Fn(&str) + Send + Sync>,
    ) -> Session {
        // Every line goes through here, whoever words it.
        let secrets = cfg.secrets.clone();
        let say = Arc::new(move |line: &str| say(secrets.own(line).as_str()));
        Session {
            cfg,
            clock,
            procs,
            load,
            log,
            pid,
            say,
        }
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
