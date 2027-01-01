//! One run on Windows, which never lands: what Windows says of a program that is just ending, and what `stop_all` makes of it with the
//! repair and without it. The programs are this test's own; stop_all is asked about a folder that isn't there, so it ends nothing.

use super::native::{HeldProcess, WindowsMachine, stop_all_with};
use super::{Bounds, Candidate, Held, Machine, OpenFailure, Outcome, RmProcess, StopError};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

type Seen = BTreeMap<String, (usize, Duration)>;

/// As the stand-in of the installer's tests: without the privilege. `moment` false takes the repair away: no wait for an end.
struct Own {
    real: WindowsMachine,
    moment: bool,
}

impl Machine for Own {
    type Held = HeldProcess;
    fn rm_list(&mut self, files: &[PathBuf]) -> Result<Vec<RmProcess>, StopError> {
        self.real.rm_list(files)
    }
    fn processes(&mut self) -> Result<Vec<Candidate>, StopError> {
        self.real.processes()
    }
    fn enable_privilege(&mut self) -> Result<(), StopError> {
        Ok(())
    }
    fn drop_privilege(&mut self) {}
    fn open(&mut self, pid: u32, for_end: bool) -> Result<HeldProcess, OpenFailure> {
        self.real.open(pid, for_end)
    }
    fn terminate(&mut self, _held: &HeldProcess) -> Result<(), StopError> {
        panic!("nothing runs from a folder that isn't there");
    }
    fn wait_exit(&mut self, held: &HeldProcess, bound: Duration) -> (bool, Duration) {
        self.real
            .wait_exit(held, if self.moment { bound } else { Duration::ZERO })
    }
}

fn count(seen: &mut Seen, what: String, took: Duration) {
    let e = seen.entry(what).or_default();
    e.0 += 1;
    e.1 = e.1.max(took);
}

/// What Windows says of each `cmd.exe`, until its end shows.
fn windows_says(seen: &mut Seen) {
    let mut m = WindowsMachine::default();
    for c in m.processes().unwrap() {
        if !c.image.eq_ignore_ascii_case("cmd.exe") {
            continue;
        }
        let began = Instant::now();
        let what = match m.open(c.pid, false) {
            Err(OpenFailure::Gone) => "gone".to_string(),
            Err(OpenFailure::Denied(code)) => format!("first open refused (error {code})"),
            Ok(h) => {
                let path = h.image().is_some();
                let ended = m.wait_exit(&h, Duration::ZERO).0;
                let later = m.wait_exit(&h, Duration::from_secs(2)).0;
                format!("opened, path={path}, ended={ended}, ended within 2 s={later}")
            }
        };
        count(seen, what, began.elapsed());
    }
}

fn stop_all_says(seen: &mut Seen, moment: bool) {
    let mut m = Own {
        real: WindowsMachine::default(),
        moment,
    };
    let began = Instant::now();
    let dir = Path::new(r"C:\Program Files\paddock-no-such-folder-2058");
    let r = stop_all_with(&mut m, dir, &["cmd.exe".into()], &Bounds::default());
    let why = r.actions.iter().find_map(|a| match &a.outcome {
        Outcome::Failed(why) => Some(why.clone()),
        _ => None,
    });
    let what = format!("repair={moment}: exit {} {why:?}", r.exit_code());
    count(seen, what, began.elapsed());
}

#[test]
fn what_is_said_of_a_program_that_is_just_ending() {
    const STARTERS: usize = 6;
    let working = AtomicUsize::new(STARTERS);
    let seen = std::thread::scope(|s| {
        for _ in 0..STARTERS {
            s.spawn(|| {
                let until = Instant::now() + Duration::from_secs(40);
                while Instant::now() < until {
                    let asked = std::process::Command::new("cmd.exe")
                        .args(["/c", "exit"])
                        .status();
                    asked.unwrap();
                }
                working.fetch_sub(1, Ordering::SeqCst);
            });
        }
        let looks: [fn(&mut Seen); 3] = [
            windows_says,
            |seen| stop_all_says(seen, false),
            |seen| stop_all_says(seen, true),
        ];
        let working = &working;
        let looks = looks.map(|look| {
            s.spawn(move || {
                let mut seen = Seen::new();
                while working.load(Ordering::SeqCst) > 0 {
                    look(&mut seen);
                }
                seen
            })
        });
        looks.map(|l| l.join().unwrap())
    });
    panic!("MEASURED (how often, longest): {seen:#?}");
}
