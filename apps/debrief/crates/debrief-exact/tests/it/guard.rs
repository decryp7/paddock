//! For a run on a machine where each start with .NET Framework leaves an entry in the event log: how many starts there may be, and when to stop.
//!
//! A test is a process of its own, so both stand in a folder that [`FOLDER`] names. Without that variable nothing is limited. The tests must then
//! run one after the other.

use std::io::Write;
use std::path::{Path, PathBuf};

/// Names an existing folder. It holds `entries`, a line for each start that leaves an entry, and `stopped.txt` with the reason.
pub const FOLDER: &str = "DEBRIEF_EXACT_RUN";
/// How many entries there may be in all.
pub const LIMIT: &str = "DEBRIEF_EXACT_ENTRIES";

pub struct Guard {
    folder: PathBuf,
    limit: usize,
}

impl Guard {
    /// The guard of this run, if it has one. A limit that can't be read is 0.
    pub fn of_this_run() -> Option<Guard> {
        let folder = std::env::var_os(FOLDER).filter(|f| !f.is_empty())?;
        let limit = std::env::var(LIMIT).ok().and_then(|n| n.parse().ok()).unwrap_or(0);
        Some(Guard {
            folder: PathBuf::from(folder),
            limit,
        })
    }

    fn stopped(&self) -> PathBuf {
        self.folder.join("stopped.txt")
    }

    /// Whether .NET may be started once more. What can't be read is a no.
    pub fn may_start(&self) -> Result<(), String> {
        if !self.folder.is_dir() {
            return Err(format!("{} is no folder", self.folder.display()));
        }
        if let Some(why) = read(&self.stopped())? {
            return Err(format!("stopped earlier, because {why}"));
        }
        let entries = read(&self.folder.join("entries"))?.map_or(0, |t| t.lines().count());
        if entries >= self.limit {
            let why = format!("the limit of {} entries is reached", self.limit);
            self.stop(&why);
            return Err(why);
        }
        Ok(())
    }

    /// Takes down one start that leaves an entry. Before the start, so that none is missing.
    pub fn entry(&self, what: &str) -> Result<(), String> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.folder.join("entries"));
        file.and_then(|mut f| writeln!(f, "{what}"))
            .map_err(|e| format!("a start can't be written down: {e}"))
    }

    /// Ends the run: no .NET is started any more. The first reason stays.
    pub fn stop(&self, why: &str) {
        let first = std::fs::OpenOptions::new().create_new(true).write(true).open(self.stopped());
        match first.and_then(|mut f| f.write_all(why.as_bytes())) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("the run can't be stopped ({e}), and it should be: {why}"),
        }
    }
}

/// A file's text; `None` when it isn't there.
fn read(file: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{} can't be read: {e}", file.display())),
    }
}

/// Whether a program ended in a fault that nobody planted. The sample catches each exception, a planted end has exit code 86, and the sample that
/// ends hard kills itself: on Windows that is -1, elsewhere signal 9.
pub fn is_a_fault(code: Option<i32>, signal: Option<i32>) -> bool {
    // Windows' codes for a fault and .NET's own begin with the highest bit: 0xC0000005, 0x80131506, 0xE0434352.
    code.is_some_and(|c| c < -1) || signal.is_some_and(|s| s != 9)
}

#[test]
fn when_a_program_ended_in_a_fault() {
    let code = |c: u32| is_a_fault(Some(c as i32), None);
    assert!(code(0xC000_0005) && code(0x8013_1506) && code(0xE043_4352));
    assert!(!code(0) && !code(86) && !code(1) && !code(u32::MAX));
    assert!(is_a_fault(None, Some(11)) && !is_a_fault(None, Some(9)));
}

#[test]
fn a_run_ends_at_its_limit_or_at_the_first_fault() {
    let guard = |folder: &Path| Guard {
        folder: folder.to_path_buf(),
        limit: 2,
    };
    let limit = tempfile::tempdir().unwrap();
    let g = guard(limit.path());
    for n in 0..2 {
        assert_eq!(g.may_start(), Ok(()), "{n}");
        g.entry("basic").unwrap();
    }
    assert!(g.may_start().unwrap_err().contains("limit of 2"));
    assert!(g.may_start().unwrap_err().contains("stopped earlier"), "and it stays so");

    let fault = tempfile::tempdir().unwrap();
    let g = guard(fault.path());
    g.stop("it crashed");
    g.stop("another");
    assert_eq!(g.may_start(), Err("stopped earlier, because it crashed".to_string()));

    assert!(
        guard(&fault.path().join("nothing")).may_start().is_err(),
        "a folder that isn't there"
    );
    let odd = tempfile::tempdir().unwrap();
    std::fs::create_dir(odd.path().join("entries")).unwrap();
    assert!(guard(odd.path()).may_start().is_err(), "a list that can't be read");
}
