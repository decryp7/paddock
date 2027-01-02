//! Finds a runtime, compiles the sample for it and runs it, with the library inside or without.

use crate::guard::{is_a_fault, takes_turns, Guard, Turn};
use crate::judge::{faults, Control, Row};
use crate::results::{self, Results};
use debrief_exact::settings;
use paddock_proc::{run_bounded, Limits, Outcome, Output};
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    Modern,
    #[cfg(windows)]
    Framework64,
    #[cfg(windows)]
    Framework32,
}

/// A runtime with the compiled sample.
pub struct Cell {
    pub runtime: Runtime,
    /// How many bytes an address has there.
    pub word: u64,
    /// What starts the sample: the program and its first arguments.
    start: Vec<PathBuf>,
    /// The same, compiled without optimising.
    unoptimised: Vec<PathBuf>,
    library: PathBuf,
    work: TempDir,
    /// Starts with the library. .NET Framework leaves an entry in the event log of Windows for each of them.
    starts: std::cell::Cell<u32>,
    /// On a machine that counts its starts. It ends after the last look at the event log.
    turn: Option<Turn>,
}

impl Drop for Cell {
    fn drop(&mut self) {
        println!("STARTS {:?}: {} with the library", self.runtime, self.starts.get());
    }
}

/// One run of the sample.
pub struct Ran {
    pub stdout: String,
    /// Whether it came to its end with exit 0.
    pub well: bool,
    /// How it ended, in words.
    pub how: String,
    pub results: Result<Results, String>,
    /// What the library wrote when it refused to count.
    pub refused: Option<String>,
}

impl Ran {
    /// The results of a program that should have been counted. Where the library stayed silent, the whole run ends.
    pub fn whole(self) -> Result<Results, String> {
        if self.was_not_counted() {
            if let Some(guard) = Guard::of_this_run() {
                guard.stop(&format!("the library gave neither results nor a reason; {}", self.how));
            }
        }
        self.results_or_why()
    }
    /// The results of a program that came to its end. Everything else is a text with the whole reason.
    fn results_or_why(self) -> Result<Results, String> {
        let refused = match &self.refused {
            Some(why) => format!("the library refused: {}", why.trim_end()),
            None => "the library gave no reason".to_string(),
        };
        match self.results {
            Ok(results) if self.well => Ok(results),
            Ok(_) => Err(format!("{}; {refused}", self.how)),
            Err(why) => Err(format!("{why}; {}; {refused}", self.how)),
        }
    }
    /// The program ran on and the library was silent: most likely .NET could not load it.
    fn was_not_counted(&self) -> bool {
        self.well && self.results.is_err() && self.refused.is_none()
    }
    /// What the sample printed behind a word at the start of a line.
    pub fn said(&self, word: &str) -> Option<&str> {
        self.stdout.lines().find_map(|l| l.strip_prefix(word)?.strip_prefix(' '))
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "a test starts .NET and its sample directly; `run_bounded` opens no window and ends a hung one"
)]
pub fn command(program: &Path) -> Command {
    let mut c = Command::new(program);
    // What the machine or another profiler sets for .NET would change what is measured.
    for (name, _) in std::env::vars_os() {
        let upper = name.to_string_lossy().to_uppercase();
        let of_dotnet = ["COR_", "CORECLR_", "COMPLUS_", "DOTNET_", "DEBRIEF_EXACT_"]
            .iter()
            .any(|p| upper.starts_with(p));
        if of_dotnet && upper != "DOTNET_ROOT" {
            c.env_remove(name);
        }
    }
    c
}

pub fn output(c: Command) -> Result<Output, String> {
    run_bounded(c, Limits::hang_guarded()).map_err(|e| e.to_string())
}

fn text(c: Command) -> Result<String, String> {
    let o = output(c)?;
    if o.success() {
        o.stdout().text().map_err(|e| e.to_string())
    } else {
        let how = match o.outcome {
            Outcome::Exited(status) => status.to_string(),
            other => format!("{other:?}"),
        };
        Err(format!("{how}: {} {}", o.stdout().shown(), o.stderr().shown()))
    }
}

/// The `dotnet` that has .NET 10.
fn dotnet() -> Result<PathBuf, String> {
    let program = if cfg!(windows) { "dotnet.exe" } else { "dotnet" };
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|h| Path::new(&h).join(".dotnet").join(program));
    let named = std::env::var_os("DEBRIEF_DOTNET").map(PathBuf::from);
    for candidate in [named, Some(PathBuf::from(program)), home].into_iter().flatten() {
        let mut c = command(&candidate);
        c.arg("--list-runtimes");
        if text(c).is_ok_and(|t| t.lines().any(|l| l.starts_with("Microsoft.NETCore.App 10."))) {
            return Ok(candidate);
        }
    }
    Err("no .NET 10 runtime".to_string())
}

#[cfg(not(windows))]
/// The newest entry of a listing of `dotnet`, `version [folder]`, as a path.
fn newest(listing: &str) -> Option<PathBuf> {
    let line = listing.lines().rfind(|l| l.starts_with("10."))?;
    let (version, folder) = line.split_once(" [")?;
    Some(Path::new(folder.strip_suffix(']')?).join(version))
}

fn compile(runtime: Runtime, dotnet: Option<&Path>, to: &Path, optimise: bool) -> Result<(), String> {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/samples");
    let mut c;
    #[cfg(windows)]
    {
        let folder = if runtime == Runtime::Framework32 {
            "Framework"
        } else {
            "Framework64"
        };
        let windows = std::env::var_os("SystemRoot").ok_or("Windows doesn't say where it is")?;
        let compiler = Path::new(&windows)
            .join("Microsoft.NET")
            .join(folder)
            .join("v4.0.30319")
            .join("csc.exe");
        if !compiler.exists() {
            return Err("this Windows has no compiler of .NET Framework 4".to_string());
        }
        let _ = dotnet;
        c = command(&compiler);
        c.arg(match runtime {
            Runtime::Modern => "/platform:anycpu",
            Runtime::Framework64 => "/platform:x64",
            Runtime::Framework32 => "/platform:x86",
        });
    }
    #[cfg(not(windows))]
    {
        let _ = runtime;
        let dotnet = dotnet.ok_or("no dotnet")?;
        let mut list = command(dotnet);
        list.arg("--list-sdks");
        let sdk = newest(&text(list)?).ok_or("no SDK of .NET 10 to compile the sample with")?;
        let packs = sdk.join("../../packs/Microsoft.NETCore.App.Ref");
        let pack = std::fs::read_dir(&packs).map_err(|e| format!("no reference files of .NET 10: {e}"))?;
        let mut versions: Vec<PathBuf> = pack
            .flatten()
            .map(|e| e.path().join("ref/net10.0"))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        let references = versions.pop().ok_or("no reference files of .NET 10")?;
        c = command(dotnet);
        c.arg(sdk.join("Roslyn/bincore/csc.dll"))
            .args(["/noconfig", "/nostdlib", "/langversion:5"]);
        for file in std::fs::read_dir(references)
            .map_err(|e| e.to_string())?
            .flatten()
            .filter(|f| f.path().extension().is_some_and(|e| e == "dll"))
        {
            c.arg(format!("/r:{}", file.path().display()));
        }
    }
    c.args(["/nologo", "/target:exe"]);
    c.args(if optimise {
        &["/optimize+"][..]
    } else {
        &["/optimize-", "/define:UNOPTIMISED"]
    });
    c.arg(format!("/out:{}", to.display()));
    c.args([samples.join("Calls.cs"), samples.join("Memory.cs")]);
    text(c).map(|_warnings| ())
}

/// Tells Windows to show no window and to keep no report when a program that we start from here crashes. The planted faults don't crash; this is for
/// a real one. The programs inherit it. What .NET Framework or a fail-fast reports on its own isn't covered.
fn no_windows_of_the_system() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn SetErrorMode(mode: u32) -> u32;
        }
        // No box for critical errors (1), none for crashes (2), none for a missing file (0x8000).
        #[allow(unsafe_code, reason = "one call of Windows with a number, and no pointer")]
        // SAFETY: it changes a setting of this test process only.
        let _before = unsafe { SetErrorMode(0x8003) };
    }
}

/// The library for a runtime: the one that was built with this test, or for 32 bits the one that a variable names.
fn library(runtime: Runtime) -> Result<PathBuf, String> {
    #[cfg(windows)]
    if runtime == Runtime::Framework32 {
        let named = std::env::var_os("DEBRIEF_EXACT_LIB_32").ok_or("DEBRIEF_EXACT_LIB_32 names no library for 32 bits")?;
        return Ok(PathBuf::from(named));
    }
    let _ = runtime;
    let name = format!("{}exact_for_checks{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
    let file = paddock_testkit::cargo_layout::profile_dir().join("examples").join(name);
    if file.exists() {
        Ok(file)
    } else {
        Err(format!("{} is not there", file.display()))
    }
}

impl Cell {
    /// Gets a runtime ready. The error says what this machine lacks.
    pub fn new(runtime: Runtime) -> Result<Cell, String> {
        paddock_testkit::build_cost::charge("the C# compiler");
        if let Err(why) = takes_turns(std::env::var("NEXTEST_TEST_GROUP").ok().as_deref()) {
            panic!("NOT STARTED: {why}");
        }
        let turn = Guard::of_this_run()
            .map(Guard::begin)
            .transpose()
            .map_err(|why| format!("not started: {why}"))?;
        no_windows_of_the_system();
        let library = library(runtime)?;
        let work = tempfile::tempdir().map_err(|e| e.to_string())?;
        let host = if runtime == Runtime::Modern { Some(dotnet()?) } else { None };
        let mut starts = Vec::new();
        for (folder, optimise) in [("optimised", true), ("unoptimised", false)] {
            let folder = work.path().join(folder);
            std::fs::create_dir(&folder).map_err(|e| e.to_string())?;
            let program = folder.join("Sample.exe");
            compile(runtime, host.as_deref(), &program, optimise).map_err(|e| format!("the sample can't be compiled: {e}"))?;
            if host.is_some() {
                let config = r#"{"runtimeOptions":{"tfm":"net10.0","framework":{"name":"Microsoft.NETCore.App","version":"10.0.0"}}}"#;
                std::fs::write(folder.join("Sample.runtimeconfig.json"), config).map_err(|e| e.to_string())?;
            }
            starts.push(host.iter().cloned().chain([program]).collect::<Vec<_>>());
        }
        let unoptimised = starts.pop().unwrap_or_default();
        let mut cell = Cell {
            runtime,
            word: 8,
            start: starts.pop().unwrap_or_default(),
            unoptimised,
            library,
            work,
            starts: std::cell::Cell::new(0),
            turn,
        };
        // Without the library first: what fails here is the machine's or the sample's fault, not the library's.
        let plain = cell.plain("basic", 1)?;
        let bits = plain
            .split("-bit")
            .next()
            .and_then(|t| t.rsplit(' ').next())
            .and_then(|t| t.parse::<u64>().ok());
        let word = bits.ok_or("the sample doesn't say how many bits it has")? / 8;
        #[cfg(windows)]
        if runtime != Runtime::Modern && word != if runtime == Runtime::Framework32 { 4 } else { 8 } {
            return Err(format!("the sample runs with {} bits", word * 8));
        }
        cell.word = word;
        Ok(cell)
    }

    /// Runs the sample without the library and gives what it prints.
    pub fn plain(&self, what: &str, n: u64) -> Result<String, String> {
        Self::without_library(&self.start, what, n)
    }

    fn without_library(start: &[PathBuf], what: &str, n: u64) -> Result<String, String> {
        let mut c = command(&start[0]);
        c.args(&start[1..]).arg(what).arg(n.to_string());
        text(c)
    }

    /// Reads from both built samples whether .NET may optimise them. The error says which one isn't what its name says.
    pub fn samples_say_how_they_run(&self) -> Result<(), String> {
        for (start, name, expected) in [(&self.start, "optimised", "on"), (&self.unoptimised, "unoptimised", "off")] {
            let said = Self::without_library(start, "mark", 0)?;
            if !said.lines().any(|l| l == format!("optimising {expected}")) {
                return Err(format!(
                    "the {name} sample should tell .NET \"optimising {expected}\", and it says: {said}"
                ));
            }
        }
        Ok(())
    }

    /// Runs the sample with the library.
    pub fn run(&self, what: &str, n: u64, variables: &[(&str, &str)]) -> Ran {
        self.run_this(&self.start, &self.library, what, n, variables)
    }

    /// Runs the sample that was compiled without optimising.
    pub fn run_unoptimised(&self, what: &str, n: u64, variables: &[(&str, &str)]) -> Ran {
        self.run_this(&self.unoptimised, &self.library, what, n, variables)
    }

    /// Runs the sample with a library that isn't there.
    pub fn run_without_file(&self, what: &str, n: u64) -> Ran {
        self.run_this(&self.start, &self.work.path().join("nothing.dll"), what, n, &[])
    }

    fn run_this(&self, start: &[PathBuf], library: &Path, what: &str, n: u64, variables: &[(&str, &str)]) -> Ran {
        if let Some(turn) = &self.turn {
            if let Err(why) = turn.start(what, self.runtime != Runtime::Modern) {
                panic!("NOT STARTED: {why}");
            }
        }
        self.starts.set(self.starts.get() + 1);
        // A folder of its own for each run, as Debrief makes one.
        let folder = tempfile::tempdir_in(self.work.path()).unwrap();
        let out = folder.path().join("run.nettrace");
        let mut c = command(&start[0]);
        c.args(&start[1..]).arg(what).arg(n.to_string());
        let prefix = if self.runtime == Runtime::Modern { "CORECLR" } else { "COR" };
        c.env(format!("{prefix}_ENABLE_PROFILING"), "1");
        c.env(format!("{prefix}_PROFILER"), settings::CLSID);
        c.env(format!("{prefix}_PROFILER_PATH"), library);
        c.env(settings::OUT, &out);
        c.env(settings::PARENT, std::process::id().to_string());
        c.env(settings::MODULES, "Sample.exe");
        c.envs(variables.iter().copied());
        match output(c) {
            Err(why) => Ran {
                stdout: String::new(),
                well: false,
                how: format!("the sample \"{what}\" could not start: {why}"),
                results: Err(why),
                refused: None,
            },
            Ok(o) => {
                let stdout = o.stdout().shown();
                let fault = match &o.outcome {
                    Outcome::Exited(status) => is_a_fault(status.code(), signal(status)),
                    _ => true,
                };
                if let (true, Some(turn)) = (fault, &self.turn) {
                    turn.stop(&format!("the sample \"{what}\" ended in a fault: {:?}", o.outcome));
                }
                Ran {
                    well: o.success() && stdout.contains(&format!("done {what}")),
                    how: match o.outcome {
                        Outcome::Exited(status) => format!(
                            "the sample \"{what}\" ended with {status}: {}",
                            o.stderr().shown().chars().take(400).collect::<String>()
                        ),
                        other => format!("the sample \"{what}\": {other:?}"),
                    },
                    stdout,
                    results: results::read(&out),
                    refused: std::fs::read_to_string(folder.path().join("run.nettrace.refused")).ok(),
                }
            }
        }
    }
}

/// The signal that ended a program. Windows has none.
fn signal(status: &std::process::ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        std::os::unix::process::ExitStatusExt::signal(status)
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

#[test]
fn a_program_that_was_not_counted_says_why() {
    let ran = |well, results, refused: Option<&str>| Ran {
        stdout: String::new(),
        well,
        how: "ended with 0".to_string(),
        results,
        refused: refused.map(str::to_string),
    };
    let none = || Err("no file".to_string());
    let refused = ran(true, none(), Some("DEBRIEF_EXACT_CALLS says \"many\"\n"));
    assert!(!refused.was_not_counted());
    let text = refused.results_or_why().err().unwrap();
    assert!(
        ["no file", "ended with 0", "\"many\""].iter().all(|part| text.contains(part)),
        "{text}"
    );
    let silent = ran(true, none(), None);
    assert!(silent.was_not_counted());
    assert!(silent.results_or_why().err().unwrap().contains("gave no reason"));
}

/// A way to break the counting: what is broken, the sample's number and the variables that do it.
pub type Broken<'a> = (&'static str, u64, &'a [(&'a str, &'a str)]);

/// Runs a group once as it should be and once for each broken way. `look` gives the checks, or why it could not look.
pub fn group(name: &str, n: u64, look: impl Fn(u64, &[(&str, &str)]) -> Result<Vec<Row>, String>, broken: &[Broken<'_>]) {
    group_then(name, n, look, || broken.to_vec());
}

/// The same, but `broken` is asked after the first look: what .NET didn't do can't be broken.
pub fn group_then<'a>(
    name: &str,
    n: u64,
    look: impl Fn(u64, &[(&str, &str)]) -> Result<Vec<Row>, String>,
    broken: impl FnOnce() -> Vec<Broken<'a>>,
) {
    let rows = match look(n, &[]) {
        Ok(rows) => rows,
        Err(why) => panic!("{name}: WRONG: {why}"),
    };
    let controls: Vec<Control> = broken()
        .into_iter()
        .map(|(what, n, variables)| Control {
            broken: what,
            rows: look(n, variables),
        })
        .collect();
    for r in &rows {
        println!(
            "{} {name}: {}: expected {}, measured {}",
            if r.ok { "right" } else { "WRONG" },
            r.what,
            r.expected,
            r.measured
        );
    }
    for c in &controls {
        match &c.rows {
            Ok(all) => {
                let red: Vec<&Row> = all.iter().filter(|r| !r.ok).collect();
                let example = red.first().map_or(String::new(), |r| format!("; {}: {}", r.what, r.measured));
                println!("  broken: {}: {} of {} checks red{example}", c.broken, red.len(), all.len());
            }
            Err(why) => println!("  broken: {}: {why}", c.broken),
        }
    }
    let faults = faults(&rows, &controls);
    assert!(faults.is_empty(), "{name}:\n{}", faults.join("\n"));
}

/// Gets a runtime ready and runs a group on it; a runtime that isn't there is "not measured".
macro_rules! check {
    ($runtime:expr, $group:path) => {
        match $crate::runtimes::Cell::new($runtime) {
            Ok(cell) => $group(&cell),
            Err(why) => paddock_testkit::not_measured!(&why),
        }
    };
}
pub(crate) use check;
