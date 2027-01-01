//! What the person chose, as Debrief gives it to the program that it starts: variables of this one start, nothing for the account or the computer.
//!
//! A value that we don't know is refused with its reason. Counting something else than the person chose would be worse than not counting.

use crate::names::Name;
use crate::small::SmallMethods;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

/// The name under which .NET asks for this library (`CORECLR_PROFILER`, and `COR_PROFILER` on .NET Framework).
pub const CLSID: &str = "{9D3A6C0E-52B7-4E0B-8F1C-6A4E2D7B915F}";

/// The file for the results. Its folder exists already, and only this user can read it.
pub const OUT: &str = "DEBRIEF_EXACT_OUT";
/// The process number of the Debrief that starts the program.
pub const PARENT: &str = "DEBRIEF_EXACT_PARENT";
/// How much is recorded of each call: `off`, `count`, `stack` or `times` (the default).
pub const CALLS: &str = "DEBRIEF_EXACT_CALLS";
/// What happens to small methods: `as-always` (the default), `keep-counted` or `keep-all`.
pub const SMALL: &str = "DEBRIEF_EXACT_SMALL";
/// What is recorded of memory: `collections`, `allocations` and `pictures`, with commas between them.
pub const MEMORY: &str = "DEBRIEF_EXACT_MEMORY";
/// Modules whose methods are counted, such as `Shop.dll`, with semicolons between them. Nothing: all modules.
pub const MODULES: &str = "DEBRIEF_EXACT_MODULES";
/// Only types whose names begin like this are counted, with semicolons between them. Nothing: all types.
pub const TYPES: &str = "DEBRIEF_EXACT_TYPES";
/// A type whose objects are followed through all moves.
pub const FOLLOW: &str = "DEBRIEF_EXACT_FOLLOW";
/// A planted fault; only the checker's own build knows this one.
#[cfg(feature = "red-proof")]
pub const FAULT: &str = "DEBRIEF_EXACT_FAULT";

/// How much is recorded of each call. Each step costs more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Calls {
    /// Nothing.
    Off,
    /// How often, and how it ended.
    Count,
    /// Also which call is open, so that a new object has a maker.
    Stack,
    /// Also how long it took and who called it.
    #[default]
    Times,
}

impl Calls {
    /// Whether open calls are followed.
    pub fn follows_the_stack(self) -> bool {
        self >= Calls::Stack
    }
}

/// What is recorded of memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Memory {
    /// Each collection with its time and the sizes after it.
    pub collections: bool,
    /// Each new object, by type and by the method that made it.
    pub allocations: bool,
    /// Pictures of what is alive, when Debrief asks for one.
    pub pictures: bool,
}

/// A fault that the checker plants to see a check go red.
#[cfg(feature = "red-proof")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Exceptions are not followed.
    Exceptions,
    /// Tail calls don't close their call.
    TailCalls,
    /// The clock stands still.
    Clock,
    /// All threads write into one table.
    OneTable,
    /// No room for callers.
    NoCallers,
    /// The hook hands over a wrong number.
    Register,
    /// The hook damages the value that the method returns.
    Damage,
    /// New objects are not taken down.
    Allocations,
    /// Moves of objects are not followed.
    Moves,
    /// .NET's question about small methods is not written down.
    Small,
    /// The start fails.
    Fail,
    /// The start panics inside our guard.
    Panic,
    /// A fault of ours ends the program. With an exit code of its own, not with a crash: Windows would keep a report of that.
    Ends,
    /// No thread gets a table.
    NoTable,
    /// Nobody notices that code is unloaded.
    Unloads,
    /// .NET says no type's name.
    NoNames,
}

/// Everything that one start needs to know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The file for the results.
    pub out: PathBuf,
    /// The process that starts us.
    pub parent: u32,
    /// How much is recorded of each call.
    pub calls: Calls,
    /// What happens to small methods.
    pub small: SmallMethods,
    /// What is recorded of memory.
    pub memory: Memory,
    /// Counted modules, in small letters; empty for all.
    pub modules: Vec<String>,
    /// Beginnings of the names of counted types; empty for all.
    pub types: Vec<String>,
    /// A type whose objects are followed.
    pub follow: Option<String>,
    /// The planted fault.
    #[cfg(feature = "red-proof")]
    pub fault: Option<Fault>,
}

/// Why nothing is counted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Our variables are not there: somebody else set .NET's variables.
    NotStartedByDebrief,
    /// A variable that is needed is missing.
    Missing(&'static str),
    /// A variable holds something that is not text.
    NotText(&'static str),
    /// A value that we don't know.
    Unknown {
        /// The variable.
        variable: &'static str,
        /// What it holds.
        value: String,
    },
    /// This is not the program that Debrief started, but one that it started itself.
    AnotherProgram {
        /// Debrief's process number.
        expected: u32,
        /// Who started this program.
        found: u32,
    },
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::NotStartedByDebrief => write!(f, "{OUT} is not set: Debrief didn't start this program"),
            Refusal::Missing(variable) => write!(f, "{variable} is not set"),
            Refusal::NotText(variable) => write!(f, "{variable} holds something that is not text"),
            Refusal::Unknown { variable, value } => write!(f, "{variable} holds {value:?}, which this version doesn't know"),
            Refusal::AnotherProgram { expected, found } => {
                write!(
                    f,
                    "this program was started by process {found}, not by Debrief (process {expected}); it runs on and isn't counted"
                )
            }
        }
    }
}

impl std::error::Error for Refusal {}

/// Whether this is the program that Debrief started itself. Programs that it starts inherit the variables, and they are not counted.
///
/// The process number alone is enough here: Debrief waits for the program, so its number can't belong to anybody else meanwhile.
pub fn is_ours(settings: &Settings, started_by: u32) -> Result<(), Refusal> {
    if settings.parent == started_by {
        Ok(())
    } else {
        Err(Refusal::AnotherProgram {
            expected: settings.parent,
            found: started_by,
        })
    }
}

/// Reads the settings. `variable` gives the value of a variable of this process.
pub fn read(variable: impl Fn(&str) -> Option<OsString>) -> Result<Settings, Refusal> {
    let out = variable(OUT).filter(|v| !v.is_empty()).ok_or(Refusal::NotStartedByDebrief)?;
    let text = |name: &'static str| match variable(name).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(v) => v.into_string().map(Some).map_err(|_| Refusal::NotText(name)),
    };
    let unknown = |variable, value: &str| Refusal::Unknown {
        variable,
        value: value.to_string(),
    };
    let out = PathBuf::from(out);
    if !out.is_absolute() {
        return Err(unknown(OUT, &out.to_string_lossy()));
    }
    let parent = text(PARENT)?.ok_or(Refusal::Missing(PARENT))?;
    let parent = parent.parse().map_err(|_| unknown(PARENT, &parent))?;
    let calls = match text(CALLS)?.as_deref() {
        None | Some("times") => Calls::Times,
        Some("stack") => Calls::Stack,
        Some("count") => Calls::Count,
        Some("off") => Calls::Off,
        Some(other) => return Err(unknown(CALLS, other)),
    };
    let small = match text(SMALL)?.as_deref() {
        None | Some("as-always") => SmallMethods::AsAlways,
        Some("keep-counted") => SmallMethods::KeepCounted,
        Some("keep-all") => SmallMethods::KeepAll,
        Some(other) => return Err(unknown(SMALL, other)),
    };
    let mut memory = Memory::default();
    for part in text(MEMORY)?.iter().flat_map(|v| v.split(',')) {
        match part {
            "collections" => memory.collections = true,
            "allocations" => memory.allocations = true,
            "pictures" => memory.pictures = true,
            other => return Err(unknown(MEMORY, other)),
        }
    }
    let list = |name| {
        Ok(text(name)?
            .iter()
            .flat_map(|v| v.split(';'))
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>())
    };
    Ok(Settings {
        out,
        parent,
        calls,
        small,
        memory,
        modules: list(MODULES)?.iter().map(|m| m.to_lowercase()).collect(),
        types: list(TYPES)?,
        follow: text(FOLLOW)?,
        #[cfg(feature = "red-proof")]
        fault: text(FAULT)?.map(|f| fault(&f).ok_or_else(|| unknown(FAULT, &f))).transpose()?,
    })
}

#[cfg(feature = "red-proof")]
fn fault(name: &str) -> Option<Fault> {
    Some(match name {
        "exceptions" => Fault::Exceptions,
        "tail-calls" => Fault::TailCalls,
        "clock" => Fault::Clock,
        "one-table" => Fault::OneTable,
        "no-callers" => Fault::NoCallers,
        "register" => Fault::Register,
        "damage" => Fault::Damage,
        "allocations" => Fault::Allocations,
        "moves" => Fault::Moves,
        "small" => Fault::Small,
        "fail" => Fault::Fail,
        "panic" => Fault::Panic,
        "ends" => Fault::Ends,
        "no-table" => Fault::NoTable,
        "unloads" => Fault::Unloads,
        "no-names" => Fault::NoNames,
        _ => return None,
    })
}

impl Settings {
    /// Whether methods of this module are counted. `path` is the module's path as .NET names it, of any system.
    pub fn counts_module(&self, path: &str) -> bool {
        if self.modules.is_empty() {
            return true;
        }
        let file = path.rsplit(['/', '\\']).next().unwrap_or(path).to_lowercase();
        self.modules.contains(&file)
    }

    /// Whether methods of this type are counted. `None`: .NET didn't say its whole name, so nobody knows whether it was chosen.
    pub fn counts_type(&self, name: &Name) -> Option<bool> {
        let chosen = self.types.is_empty() || self.types.iter().any(|t| name.text().starts_with(t.as_str()));
        (chosen || name.whole()).then_some(chosen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = if cfg!(windows) {
        r"C:\results\run.nettrace"
    } else {
        "/results/run.nettrace"
    };

    fn with(more: &[(&str, &str)]) -> Result<Settings, Refusal> {
        let all: Vec<(&str, &str)> = [(OUT, FILE), (PARENT, "42")].iter().chain(more).copied().collect();
        read(|name| all.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| OsString::from(v)))
    }

    #[test]
    fn what_stands_without_any_choice() {
        let s = with(&[]).unwrap();
        assert_eq!((s.out.as_path(), s.parent), (std::path::Path::new(FILE), 42));
        assert_eq!(
            (s.calls, s.small, s.memory),
            (Calls::Times, SmallMethods::AsAlways, Memory::default())
        );
        assert!(s.modules.is_empty() && s.types.is_empty() && s.follow.is_none());
    }

    #[test]
    fn every_choice() {
        let s = with(&[
            (CALLS, "count"),
            (SMALL, "keep-counted"),
            (MEMORY, "collections,pictures"),
            (MODULES, "Shop.dll;Shop.Core.dll;"),
            (TYPES, "Shop."),
            (FOLLOW, "Shop.Order"),
        ])
        .unwrap();
        assert_eq!((s.calls, s.small), (Calls::Count, SmallMethods::KeepCounted));
        assert!(s.memory.collections && s.memory.pictures && !s.memory.allocations);
        assert_eq!(s.modules, ["shop.dll", "shop.core.dll"]);
        assert_eq!(s.follow.as_deref(), Some("Shop.Order"));
        assert_eq!(with(&[(CALLS, "off")]).unwrap().calls, Calls::Off);
        assert_eq!(with(&[(CALLS, "stack")]).unwrap().calls, Calls::Stack);
        assert_eq!(with(&[(SMALL, "keep-all")]).unwrap().small, SmallMethods::KeepAll);
    }

    #[test]
    fn what_is_not_known_is_refused() {
        assert_eq!(read(|_| None), Err(Refusal::NotStartedByDebrief));
        assert_eq!(
            read(|n| (n == OUT).then(|| OsString::from(FILE))),
            Err(Refusal::Missing(PARENT)),
            "without the parent nobody can tell whose program this is"
        );
        for (variable, value) in [
            (PARENT, "me"),
            (PARENT, "-1"),
            (CALLS, "Times"),
            (SMALL, "yes"),
            (MEMORY, "collections,all"),
            (OUT, "run.nettrace"),
        ] {
            let refused = with(&[(variable, value)]).unwrap_err();
            assert!(
                matches!(&refused, Refusal::Unknown { variable: v, .. } if *v == variable),
                "{refused}"
            );
            assert!(refused.to_string().contains(variable));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_value_that_is_not_text() {
        use std::os::unix::ffi::OsStringExt;
        let found = read(|n| match n {
            OUT => Some(FILE.into()),
            PARENT => Some("1".into()),
            TYPES => Some(OsString::from_vec(vec![0xff])),
            _ => None,
        });
        assert_eq!(found, Err(Refusal::NotText(TYPES)));
    }

    #[test]
    fn only_the_program_that_debrief_started() {
        let s = with(&[]).unwrap();
        assert_eq!(is_ours(&s, 42), Ok(()));
        assert_eq!(is_ours(&s, 43), Err(Refusal::AnotherProgram { expected: 42, found: 43 }));
    }

    #[test]
    fn which_modules_and_types() {
        let all = with(&[]).unwrap();
        assert!(all.counts_module("anything") && all.counts_type(&Name::Unknown) == Some(true));
        let some = with(&[(MODULES, "Shop.dll"), (TYPES, "Shop.Orders")]).unwrap();
        assert!(some.counts_module("/app/shop.DLL"));
        assert!(some.counts_module(r"C:\app\Shop.dll"));
        assert!(some.counts_module("Shop.dll"));
        assert!(!some.counts_module("/Shop.dll/Other.dll"));
        assert!(!some.counts_module("/app/MyShop.dll"), "the whole file name, not a part of it");
        let whole = |name: &str| some.counts_type(&Name::Whole(name.to_string()));
        assert_eq!((whole("Shop.OrdersList"), whole("Shop.Invoice")), (Some(true), Some(false)));
        let part = |name: &str| some.counts_type(&Name::Part(name.to_string()));
        assert_eq!((part("Shop.Orders<?>"), part("?<Shop.Orders>")), (Some(true), None));
        assert_eq!(some.counts_type(&Name::Unknown), None, "not known is not \"not chosen\"");
    }

    #[cfg(feature = "red-proof")]
    #[test]
    fn planted_faults_have_names() {
        assert_eq!(with(&[(FAULT, "clock")]).unwrap().fault, Some(Fault::Clock));
        assert!(with(&[(FAULT, "nothing")]).is_err());
    }
}
