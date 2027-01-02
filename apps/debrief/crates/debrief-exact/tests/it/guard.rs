//! For a run on a machine where each start with .NET Framework leaves an entry in the event log: how many starts there may be, and when to stop.
//!
//! A test is a process of its own, so both stand in a folder that [`FOLDER`] names. Without that variable no test starts .NET on Windows
//! ([`only_when_begun`]): the landing, the nightly or anybody's `cargo nextest run` leaves nothing in the event log there. On other systems
//! nothing is limited then.
//!
//! The tests take turns through the nextest group [`GROUP`]: a start is counted and its end is looked at before another test starts anything. The
//! file `running` shows that they do, and it stays behind when a test is ended hard.

use debrief_exact::settings;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Names an existing folder. It holds `since`, when the run began (UTC, as the event log writes it), `entries`, a line for each start that leaves an
/// entry, `starts`, a line for each start, `running` while a test has its turn, and `stopped.txt` with the reason.
pub const FOLDER: &str = "DEBRIEF_EXACT_RUN";
/// How many entries there may be in all.
pub const LIMIT: &str = "DEBRIEF_EXACT_ENTRIES";

/// The nextest group of the tests that start .NET (apps/debrief/.config/nextest.toml).
pub const GROUP: &str = "counted-dotnet";

/// Whether a test may start .NET, given the group that nextest tells it. Outside nextest there is none.
pub fn takes_turns(group: Option<&str>) -> Result<(), String> {
    if group == Some(GROUP) {
        return Ok(());
    }
    Err(format!(
        "this test starts .NET and is in nextest's group {group:?}, not in {GROUP:?}. Next: start it with `cargo nextest run` in apps/debrief. If \
         that says the same, its name isn't in the filter of that group in .config/nextest.toml"
    ))
}

/// On Windows .NET starts only in a run that a person has agreed to and that has its limits. Elsewhere a start leaves nothing behind.
pub fn only_when_begun(on_windows: bool, begun: bool) -> Result<(), String> {
    if begun || !on_windows {
        return Ok(());
    }
    Err(format!(
        "on Windows this test starts .NET only in a run that a person has agreed to, because each start can leave an entry in the event log. \
         {FOLDER} names no folder of such a run"
    ))
}

/// What the event log holds of ours. Only numbers: nobody prints or keeps its texts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    entries: usize,
    errors: usize,
}

/// Counts what the event log says about our library or our sample. .NET names the library by its number, and Windows names a program that crashed.
fn ours(events: &str) -> Seen {
    let mut seen = Seen { entries: 0, errors: 0 };
    for event in events.split_inclusive("</Event>") {
        let event = event.to_ascii_lowercase();
        if event.contains(&settings::CLSID.to_ascii_lowercase()) || event.contains("sample.exe") {
            seen.entries += 1;
            seen.errors += usize::from(event.contains("<level>1</level>") || event.contains("<level>2</level>"));
        }
    }
    seen
}

/// Whether the starts explain the entries: at most one each, and none of them an error.
fn explained(seen: Seen, starts: usize) -> Result<(), String> {
    if seen.errors == 0 && seen.entries <= starts {
        return Ok(());
    }
    Err(format!(
        "the event log has {} entries of ours after {starts} starts, and {} of them are errors",
        seen.entries, seen.errors
    ))
}

/// The entries of .NET Framework and of Windows' crash reports since a moment. It only reads.
#[cfg(windows)]
fn event_log(since: &str) -> Result<String, String> {
    let windows = std::env::var_os("SystemRoot").ok_or("Windows doesn't say where it is")?;
    let query = format!(
        "*[System[Provider[@Name='.NET Runtime' or @Name='Application Error' or @Name='Windows Error Reporting'] and TimeCreated[@SystemTime>='{since}']]]"
    );
    let mut c = crate::runtimes::command(&Path::new(&windows).join("System32").join("wevtutil.exe"));
    c.args(["qe", "Application", "/f:xml"]).arg(format!("/q:{query}"));
    let o = crate::runtimes::output(c)?;
    if !o.success() {
        // Not its words: they may name an account.
        return Err(format!("wevtutil ended with {:?}", o.outcome));
    }
    let bytes = o.stdout().bytes().map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(not(windows))]
fn event_log(_since: &str) -> Result<String, String> {
    Err("this system has no event log".to_string())
}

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

    fn running(&self) -> PathBuf {
        self.folder.join("running")
    }

    /// Begins a test's turn. A test that was ended hard couldn't look at what its last start left behind, so the run ends with it.
    pub fn begin(self) -> Result<Turn, String> {
        self.may_start()?;
        // Windows may name another reason than "it exists", so each one ends the run.
        if let Err(e) = std::fs::OpenOptions::new().create_new(true).write(true).open(self.running()) {
            let why = format!("the test before this one was ended hard, still runs, or could not remove its file `running` ({e})");
            self.stop(&why);
            return Err(why);
        }
        Ok(Turn { guard: self })
    }

    /// Whether .NET may be started once more. What can't be read is a no.
    fn may_start(&self) -> Result<(), String> {
        if !self.folder.is_dir() {
            return Err(format!("{} is no folder", self.folder.display()));
        }
        if let Some(why) = read(&self.stopped())? {
            return Err(format!("stopped earlier, because {why}"));
        }
        let entries = self.starts()?;
        // A log that can't be read stops nothing: the limit below still holds, and the line at each test's end says so.
        if let Ok(seen) = self.seen() {
            if let Err(why) = explained(seen, entries) {
                self.stop(&why);
                return Err(why);
            }
        }
        if entries >= self.limit {
            let why = format!("the limit of {} entries is reached", self.limit);
            self.stop(&why);
            return Err(why);
        }
        Ok(())
    }

    /// How many starts were taken down.
    fn starts(&self) -> Result<usize, String> {
        Ok(read(&self.folder.join("entries"))?.map_or(0, |t| t.lines().count()))
    }

    fn seen(&self) -> Result<Seen, String> {
        let since = read(&self.folder.join("since"))?.ok_or("nobody wrote down when the run began")?;
        event_log(since.trim()).map(|events| ours(&events))
    }

    /// Looks at the event log after a test's last start, and says what it holds.
    fn closing(&self) -> String {
        match (self.seen(), self.starts()) {
            (Ok(seen), Ok(starts)) => {
                if let Err(why) = explained(seen, starts) {
                    self.stop(&why);
                }
                let blind = if seen.entries == 0 && starts > 0 {
                    ". NOT KNOWN whether this look can see them at all"
                } else {
                    ""
                };
                format!(
                    "{} entries of ours, {} of them errors, after {starts} starts{blind}",
                    seen.entries, seen.errors
                )
            }
            (Err(why), _) | (_, Err(why)) => format!("NOT KNOWN: {why}"),
        }
    }

    /// Adds a line to one of the lists.
    fn add(&self, list: &str, what: &str) -> Result<(), String> {
        let file = std::fs::OpenOptions::new().create(true).append(true).open(self.folder.join(list));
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

/// A test's turn. Only it allows a start.
pub struct Turn {
    guard: Guard,
}

impl Turn {
    /// Asks for one start and takes it down. Before the start, so that none is missing.
    pub fn start(&self, what: &str, leaves_an_entry: bool) -> Result<(), String> {
        self.guard.may_start()?;
        if leaves_an_entry {
            self.guard.add("entries", what)?;
        }
        self.guard.add("starts", what)
    }

    pub fn stop(&self, why: &str) {
        self.guard.stop(why);
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        println!("EVENT LOG: {}", self.guard.closing());
        // If it stays, the next test ends the run.
        if let Err(e) = std::fs::remove_file(self.guard.running()) {
            println!("the turn can't be given back: {e}");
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
fn what_the_event_log_holds_of_ours() {
    let event = |provider: &str, level: u8, text: &str| {
        let system = format!("<System><Provider Name='{provider}'/><Level>{level}</Level></System>");
        format!("<Event xmlns='x'>{system}<EventData><Data>{text}</Data></EventData></Event>\n")
    };
    // The words are .NET's (mscorrc.rc, v10.0.0); it writes the number in capitals.
    let id = settings::CLSID.to_ascii_uppercase();
    let loaded = event(
        ".NET Runtime",
        4,
        &format!("The profiler was loaded successfully.  Profiler CLSID: '{id}'."),
    );
    let failed = event(
        ".NET Runtime",
        2,
        &format!("Loading profiler failed during instantiation.  Profiler CLSID: '{id}'."),
    );
    let crash = event("Application Error", 2, "Sample.exe");
    let other = event(".NET Runtime", 2, "Application: Other.exe");
    let seen = |events: &[&str]| {
        let s = ours(&events.concat());
        (s.entries, s.errors)
    };
    assert_eq!(seen(&[]), (0, 0));
    assert_eq!(seen(&[&loaded, &other, &loaded]), (2, 0));
    assert_eq!(seen(&[&loaded, &failed, &crash]), (3, 2));

    let fits = |entries, errors, starts| explained(Seen { entries, errors }, starts).is_ok();
    assert!(fits(0, 0, 0) && fits(3, 0, 3) && fits(2, 0, 3), "an entry may come late");
    assert!(!fits(4, 0, 3) && !fits(1, 1, 3) && !fits(1, 0, 0));
}

#[test]
fn a_run_ends_at_its_limit_or_at_the_first_fault() {
    let guard = |folder: &Path| Guard {
        folder: folder.to_path_buf(),
        limit: 2,
    };
    let limit = tempfile::tempdir().unwrap();
    let turn = guard(limit.path()).begin().unwrap();
    for n in 0..2 {
        assert_eq!(turn.start("without an entry", false), Ok(()), "{n}");
        assert_eq!(turn.start("basic", true), Ok(()), "{n}");
    }
    assert!(turn.start("basic", true).unwrap_err().contains("limit of 2"));
    assert!(
        turn.start("basic", true).unwrap_err().contains("stopped earlier"),
        "and it stays so"
    );
    assert_eq!(read(&limit.path().join("starts")).unwrap().unwrap().lines().count(), 4);

    let fault = tempfile::tempdir().unwrap();
    let g = guard(fault.path());
    g.stop("it crashed");
    g.stop("another");
    assert_eq!(g.may_start(), Err("stopped earlier, because it crashed".to_string()));

    assert!(
        guard(&fault.path().join("nothing")).may_start().is_err(),
        "a folder that isn't there"
    );
    assert!(g.closing().starts_with("NOT KNOWN"), "nobody wrote down when it began");
    let odd = tempfile::tempdir().unwrap();
    std::fs::create_dir(odd.path().join("entries")).unwrap();
    assert!(guard(odd.path()).may_start().is_err(), "a list that can't be read");
}

#[test]
fn a_test_that_was_ended_hard_ends_the_run() {
    let folder = tempfile::tempdir().unwrap();
    let begin = || {
        Guard {
            folder: folder.path().to_path_buf(),
            limit: 2,
        }
        .begin()
    };
    drop(begin().unwrap());
    let turn = begin().expect("the test before gave its turn back");
    // What ends a test from outside runs none of its clean-up.
    std::mem::forget(turn);
    assert!(begin().err().unwrap().contains("ended hard"));
    std::fs::remove_file(folder.path().join("running")).unwrap();
    assert!(begin().err().unwrap().contains("stopped earlier"), "and it stays so");
}

#[test]
fn only_a_test_in_the_group_starts_dotnet() {
    assert_eq!(takes_turns(Some(GROUP)), Ok(()));
    // Outside nextest, and a test that no group's filter names.
    assert!(takes_turns(None).is_err() && takes_turns(Some("@global")).is_err());
}
