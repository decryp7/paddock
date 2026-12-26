//! A made-up machine: a clock that only moves when told to and a load made by hand. The files are real, in a temp folder.
#![allow(dead_code)]

use paddock_run::clock::{Clock, FakeClock};
use paddock_run::config::Config;
use paddock_run::machine::FakeLoad;
use paddock_run::session::{Request, Session};
use paddock_run::testing::Logger;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub struct Rig {
    pub dir: tempfile::TempDir,
    pub clock: Arc<FakeClock>,
    pub load: Arc<FakeLoad>,
}

pub struct Agent {
    pub h: Session,
    pub said: Arc<Mutex<Vec<String>>>,
}

impl Agent {
    pub fn said(&self) -> String {
        self.said.lock().map(|s| s.join("\n")).unwrap_or_default()
    }
}

/// A folder of its own whose name has figures only. The usual random letters now and then make a word such as `Pw`, and a command with such
/// a word in it is hidden.
fn folder() -> tempfile::TempDir {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    // clock: data — it only makes the name a new one
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let name = format!("{}-{n}-{}", std::process::id(), at.unwrap().as_nanos());
    let made = tempfile::Builder::new()
        .prefix(&name)
        .rand_bytes(0)
        .tempdir();
    made.expect("a folder for the test")
}

impl Rig {
    pub fn new() -> Rig {
        let now = std::time::SystemTime::now()
            // clock: data — where the fake clock starts
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1_800_000_000, |d| d.as_secs());
        Rig {
            dir: folder(),
            clock: Arc::new(FakeClock::at_secs(now)),
            load: Arc::new(FakeLoad::new(1.0)),
        }
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn cfg(&self) -> Config {
        let (mut c, _) = Config::from_env(&|_| None, &paddock_run::testing::Host::none());
        c.root = self.root().to_path_buf();
        c
    }

    pub fn now(&self) -> u64 {
        self.clock.now_secs()
    }

    /// A run with a made-up pid.
    pub fn agent(&self, pid: u32) -> Agent {
        self.agent_with(pid, self.cfg())
    }

    pub fn agent_with(&self, pid: u32, cfg: Config) -> Agent {
        let said = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&said);
        let file = self.root().join(format!("log-{pid}.clef"));
        let log = Logger::new(
            format!("run-{pid}"),
            pid,
            self.clock.clone(),
            Some(file),
            false,
        );
        let log = Arc::new(log.waiting(paddock_testkit::HANG_GUARD));
        let h = Session::new(
            cfg,
            self.clock.clone(),
            self.load.clone(),
            log,
            Arc::new(move |m: &str| {
                if let Ok(mut v) = kept.lock() {
                    v.push(m.to_string());
                }
            }),
        );
        Agent { h, said }
    }
}

pub fn req(name: &'static str) -> Request {
    Request {
        name: name.into(),
        cwd: "/work".into(),
        cmdline: "cargo test".into(),
        row: None,
    }
}
