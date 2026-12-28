//! What only the record on a developer's machine holds, in a file of its own beside the step's record: the command line, masked, and what
//! else kept the machine busy, by name (decision 1677 of 2026-12-23). The record itself knows neither, so nothing that sends one can send these.
//! CI and everything that goes to a server get no such file: [`super::Record::local`] is `None` there.

use super::record::Lines;
use crate::programs::{Id, Span, file_of};
use crate::safe::{Repeat, Safe};
use crate::timefmt::rfc3339_micros;
use paddock_proc::ProcessId;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How many programs a list names.
const MOST: usize = 5;
/// How often the other programs are listed: that reads every process of the machine.
pub(super) const EVERY: Duration = Duration::from_secs(30);

/// The file of the step `span`, beside its record.
pub fn local_file_of(folder: &Path, trace: &Id, span: &Span) -> PathBuf {
    file_of(folder, trace, span).with_file_name(format!("local-{}.clef", span.as_str()))
}

/// The way to the file, and what the machine's processes had used at the last look. A thread of its own writes: no look waits for the disk. What
/// waits for a disk that hangs is a line each [`EVERY`].
pub(super) struct Local {
    lines: Lines,
    /// Every program of the machine; an empty list when they could not be read.
    list: Box<dyn FnMut() -> Table + Send>,
    /// `None`: it could not be read, so the next one has nothing to be compared with.
    before: Option<Table>,
    at: Instant,
}

/// Each process by its number and start, with its name, its processor time in milliseconds and its memory in bytes.
type Table = HashMap<(u32, u64), (String, u64, u64)>;

/// Program names, each with its amount.
type Named<T> = Vec<(String, T)>;

/// The command of a local file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalCommand {
    /// The command line as it is shown.
    pub shown: Safe,
    /// The line that does it again, or why there is none.
    pub repeat: Repeat,
}

impl Local {
    /// Makes the file and writes the command into it.
    ///
    /// # Errors
    ///
    /// When the file cannot be made.
    pub fn start(
        path: &Path,
        command: &LocalCommand,
        folder: &Path,
        at: u64,
    ) -> std::io::Result<Local> {
        #[cfg(test)]
        faults::at(path);
        let file = File::options().write(true).create_new(true).open(path)?;
        #[cfg(test)]
        let file = faults::filled(file, path);
        let mut local = Local {
            lines: Lines::start(file, "launch-local")?,
            list: programs_of_the_machine(),
            before: None,
            at: Instant::now(),
        };
        local.line(at, command_line(command, folder));
        local.before = local.table();
        Ok(local)
    }

    /// From now on its lines go there.
    #[cfg(test)]
    pub fn writes_to(&mut self, lines: Lines) {
        self.lines = lines;
    }

    /// Why lines are not in it. Waits up to `most` for the disk.
    pub fn end(self, most: Duration) -> Option<String> {
        self.lines.end(most).err()
    }

    fn line(&self, at: u64, mut line: Value) {
        line["@t"] = json!(rfc3339_micros(at));
        self.lines.write(line.to_string());
    }

    /// Writes which other programs were the busiest since the last time, when it is time for that. `own` are the step's.
    pub fn look(&mut self, at: u64, own: &[ProcessId]) {
        let passed = self.at.elapsed();
        if passed < EVERY {
            return;
        }
        let now = self.table();
        self.at = Instant::now();
        let (before, now) = match (self.before.take(), now) {
            (Some(before), Some(now)) => (before, now),
            // Without both lists nobody knows who worked in between.
            (_, now) => {
                self.before = now;
                self.line(at, json!({"Event": "busiest not measured"}));
                return;
            }
        };
        let own: HashSet<u32> = own
            .iter()
            .map(|id| id.pid())
            .chain([std::process::id()])
            .collect();
        let (cores, memory) = busiest(&before, &now, &own, passed);
        self.line(
            at,
            json!({"Event": "busiest", "Cores": cores, "Bytes": memory}),
        );
        self.before = Some(now);
    }

    /// Every program of the machine; `None` when they could not be read: this process is in every list that was.
    fn table(&mut self) -> Option<Table> {
        let all = (self.list)();
        (!all.is_empty()).then_some(all)
    }
}

/// The reader of [`Local::list`].
fn programs_of_the_machine() -> Box<dyn FnMut() -> Table + Send> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate};
    let mut system = crate::machine::system();
    Box::new(move || {
        let Some(system) = system.as_mut() else {
            return Table::new();
        };
        let what = ProcessRefreshKind::nothing().with_cpu().with_memory();
        system.refresh_processes_specifics(ProcessesToUpdate::All, true, what);
        let all = system.processes().iter();
        all.filter(|(_, p)| p.thread_kind().is_none())
            .map(|(pid, p)| {
                let name = p.name().to_string_lossy().into_owned();
                (
                    (pid.as_u32(), p.start_time()),
                    (name, p.accumulated_cpu_time(), p.memory()),
                )
            })
            .collect()
    })
}

/// The first line of a local file.
fn command_line(command: &LocalCommand, folder: &Path) -> Value {
    let mut line = json!({"Event": "command", "Command": command.shown.as_str(), "Folder": folder.to_string_lossy()});
    match &command.repeat {
        Repeat::Line(again) => line["Again"] = json!(again.as_str()),
        other => line["NoAgain"] = json!(other.why_not()),
    }
    line
}

/// Makes the local file of a command that no launcher watches, which holds the command alone, with the folders above it.
///
/// # Errors
///
/// When it cannot be written, or is there already.
pub fn write_command(
    path: &Path,
    command: &LocalCommand,
    folder: &Path,
    at: u64,
) -> std::io::Result<()> {
    if let Some(above) = path.parent() {
        std::fs::create_dir_all(above)?;
    }
    let mut line = command_line(command, folder);
    line["@t"] = json!(rfc3339_micros(at));
    File::options()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(format!("{line}\n").as_bytes())
}

/// The names with the most cores used and those with the most memory held, each summed over all processes of the name. Pure.
fn busiest(
    before: &Table,
    now: &Table,
    own: &HashSet<u32>,
    passed: Duration,
) -> (Named<f64>, Named<u64>) {
    let mut cpu: BTreeMap<&str, u64> = BTreeMap::new();
    let mut memory: BTreeMap<&str, u64> = BTreeMap::new();
    for (id, (name, ms, bytes)) in now.iter().filter(|(id, _)| !own.contains(&id.0)) {
        // One that is new since then has used all of its time since then.
        let had = before.get(id).map_or(0, |b| b.1);
        *cpu.entry(name).or_default() += ms.saturating_sub(had);
        *memory.entry(name).or_default() += bytes;
    }
    let top = |all: BTreeMap<&str, u64>| {
        let mut all: Vec<(String, u64)> = all
            .into_iter()
            .filter(|(_, v)| *v > 0)
            .map(|(n, v)| (n.into(), v))
            .collect();
        all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        all.truncate(MOST);
        all
    };
    let cores = |ms: u64| (ms as f64 / passed.as_millis().max(1) as f64 * 100.0).round() / 100.0;
    (
        top(cpu).into_iter().map(|(n, ms)| (n, cores(ms))).collect(),
        top(memory),
    )
}

/// What a local file says: the command and the last list of the busiest other programs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalFacts {
    /// The command, masked.
    pub command: Option<String>,
    /// The line that does it again, or why there is none; `None` when the file does not say.
    pub again: Option<Result<String, String>>,
    /// The folder it ran in.
    pub folder: Option<String>,
    /// The programs that used the most cores.
    pub cores: Vec<(String, f64)>,
    /// The programs that held the most bytes.
    pub bytes: Vec<(String, u64)>,
}

/// Reads a local file. Lines that cannot be read, as a last one that is only half written, are passed over.
pub fn read_local(text: &str) -> LocalFacts {
    let mut out = LocalFacts::default();
    for line in text
        .lines()
        // conformance: dropped-error — a step that was killed leaves its last line half written, and each line here stands for itself
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let pairs = |key: &str| {
            let list = line[key].as_array().cloned().unwrap_or_default();
            list.into_iter()
                .filter_map(|p| Some((p[0].as_str()?.to_string(), p[1].clone())))
                .collect::<Vec<_>>()
        };
        match line["Event"].as_str() {
            Some("command") => {
                out.command = line["Command"].as_str().map(String::from);
                out.folder = line["Folder"].as_str().map(String::from);
                let why = || line["NoAgain"].as_str().map(|w| Err(w.to_string()));
                out.again = line["Again"]
                    .as_str()
                    .map(|a| Ok(a.to_string()))
                    .or_else(why);
            }
            Some("busiest") => {
                out.cores = pairs("Cores")
                    .into_iter()
                    .filter_map(|(n, v)| Some((n, v.as_f64()?)))
                    .collect();
                out.bytes = pairs("Bytes")
                    .into_iter()
                    .filter_map(|(n, v)| Some((n, v.as_u64()?)))
                    .collect();
            }
            _ => {}
        }
    }
    out
}

/// A disk that a test makes: files below a folder of one of these names.
#[cfg(test)]
pub(crate) mod faults {
    use std::fs::File;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    /// What is done there panics.
    pub const PANICS: &str = "a-folder-that-panics";
    /// Nothing below such a folder answers until [`answer`].
    pub const STALLS: &str = "a-folder-that-stalls";
    /// A new file there takes no line.
    pub const FULL: &str = "a-folder-that-is-full";
    static ANSWERS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    /// From now on what lies below `folder` answers: another test's folder doesn't.
    pub fn answer(folder: &Path) {
        ANSWERS.lock().unwrap().push(folder.into());
    }

    /// `file`, or one that takes no line.
    pub fn filled(file: File, path: &Path) -> File {
        if path.iter().any(|part| part == FULL) {
            return File::open(path).unwrap();
        }
        file
    }

    pub fn at(path: &Path) {
        let below = |name: &str| path.iter().any(|part| part == name);
        assert!(!below(PANICS), "the test's own panic");
        if below(STALLS) {
            paddock_testkit::wait::wait_until("the test lets the folder answer", || {
                ANSWERS.lock().unwrap().iter().any(|a| path.starts_with(a))
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_testkit::HANG_GUARD;

    #[test]
    fn the_busiest_are_summed_by_name_without_the_steps_own() {
        let row = |name: &str, ms, bytes| (name.to_string(), ms, bytes);
        let before = Table::from([
            ((1, 10), row("browser", 1_000, 5)),
            ((2, 10), row("browser", 0, 5)),
            ((9, 1), row("old", 9_000, 1)),
        ]);
        let now = Table::from([
            ((1, 10), row("browser", 31_000, 50)),
            ((2, 10), row("browser", 30_000, 60)),
            // The number was handed on: this one began at nothing.
            ((9, 2), row("new", 15_000, 1)),
            ((3, 10), row("step", 900_000, 900)),
            ((4, 10), row("a", 40, 0)),
            ((5, 10), row("b", 30, 0)),
            ((6, 10), row("c", 20, 0)),
            ((7, 10), row("d", 10, 0)),
            ((8, 10), row("idle", 0, 70)),
        ]);
        let (cores, bytes) = busiest(&before, &now, &HashSet::from([3]), Duration::from_secs(30));
        let names: Vec<&str> = cores.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["browser", "new", "a", "b", "c"]);
        assert_eq!((cores[0].1, cores[1].1), (2.0, 0.5));
        assert_eq!(
            bytes,
            [
                ("browser".into(), 110),
                ("idle".into(), 70),
                ("new".into(), 1)
            ]
        );
    }

    #[test]
    fn the_file_reads_back_and_a_half_line_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local-1-1-1.clef");
        let mut local = Local::start(
            &path,
            &LocalCommand {
                shown: "cargo test --token ***".into(),
                repeat: Repeat::Masked,
            },
            dir.path(),
            5,
        )
        .unwrap();
        assert!(
            local.before.is_some(),
            "this machine's processes can be listed"
        );
        local.at = Instant::now().checked_sub(EVERY).unwrap_or(local.at);
        local.look(6, &[]);
        local.look(7, &[]);
        // A thread of its own writes.
        let whole = |lines: usize| {
            paddock_testkit::wait::wait_for("the lines are in the file", || {
                let text = std::fs::read_to_string(&path).unwrap();
                (text.matches('\n').count() >= lines).then_some(text)
            })
        };
        let text = whole(2) + "{\"Event\":\"comm";
        assert_eq!(
            text.matches("\"busiest\"").count(),
            1,
            "not before it is time again"
        );
        // A list that could not be read is said, and the next one is not compared with nothing: every program would seem to have worked since.
        for read in [false, true] {
            local.list = if read {
                programs_of_the_machine()
            } else {
                Box::new(Table::new)
            };
            local.at = Instant::now().checked_sub(EVERY).unwrap_or(local.at);
            local.look(8, &[]);
            assert_eq!(local.before.is_some(), read);
        }
        let all = whole(4);
        assert_eq!(local.end(HANG_GUARD), None);
        assert_eq!(all.matches("busiest not measured").count(), 2, "{all}");
        assert_eq!(all.matches("\"busiest\"").count(), 1, "{all}");
        assert_eq!(read_local(&all).bytes, read_local(&text).bytes);
        let read = read_local(&text);
        assert_eq!(read.command.as_deref(), Some("cargo test --token ***"));
        assert_eq!(read.folder.as_deref(), dir.path().to_str());
        assert!(!read.bytes.is_empty() && read.bytes.len() <= MOST);
        assert!(
            Local::start(
                &path,
                &LocalCommand {
                    shown: "x".into(),
                    repeat: Repeat::Cut
                },
                dir.path(),
                5
            )
            .is_err(),
            "never into a file that is there"
        );
    }
}
