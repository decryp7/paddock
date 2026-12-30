//! What a program for macOS needs when it starts, as `otool -l` prints it: its libraries, where it looks for them, and the oldest system.

use crate::manifest::SystemVersion;
use std::collections::BTreeSet;

/// What one program or library asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Linked {
    /// The libraries it asks for.
    pub libraries: Vec<String>,
    /// The folders that stand for `@rpath`.
    pub run_paths: Vec<String>,
    /// The oldest macOS it was built for.
    pub least_system: Option<SystemVersion>,
}

/// Reads what `otool -l` printed about one file.
///
/// # Errors
/// It holds nothing about a program, or something that we can't read. Then nothing is known about it.
pub fn read(printed: &str) -> Result<Linked, String> {
    let mut linked = Linked::default();
    let mut command = "";
    let mut commands = 0;
    // The command that has not said yet what it is about.
    let mut open = None;
    for line in printed.lines() {
        if line.contains(" (architecture ") && line.ends_with("):") {
            return Err(
                "it is made for several processors, and we look at programs for one".into(),
            );
        }
        let line = line.trim();
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        // `name /usr/lib/libobjc.A.dylib (offset 24)`
        let path = || {
            value
                .trim()
                .rsplit_once(" (offset ")
                .map(|(path, _)| path.to_string())
        };
        match (key, command) {
            ("cmd", _) => {
                if let Some(silent) = open.take() {
                    return Err(format!("otool doesn't say what its {silent} is about"));
                }
                command = value.trim();
                commands += 1;
                let speaks =
                    is_library(command) || command == "LC_RPATH" || is_system_version(command);
                open = speaks.then_some(command);
            }
            ("name", kind) if is_library(kind) => {
                open = None;
                linked
                    .libraries
                    .push(path().ok_or("a library without a name")?);
            }
            ("path", "LC_RPATH") => {
                open = None;
                linked
                    .run_paths
                    .push(path().ok_or("a run path without a name")?);
            }
            ("minos" | "version", kind) if is_system_version(kind) && open.is_some() => {
                open = None;
                linked.least_system = SystemVersion::parse(value.trim());
            }
            _ => {}
        }
    }
    if let Some(silent) = open {
        return Err(format!("otool doesn't say what its {silent} is about"));
    }
    if commands == 0 {
        return Err("otool names nothing in it".into());
    }
    Ok(linked)
}

/// Every way to ask for a library: at once, later, or only if it is there. `LC_ID_DYLIB` is a library's own name.
fn is_library(command: &str) -> bool {
    command.ends_with("_DYLIB") && command != "LC_ID_DYLIB"
}

fn is_system_version(command: &str) -> bool {
    matches!(command, "LC_BUILD_VERSION" | "LC_VERSION_MIN_MACOSX")
}

/// A folder or library that every Mac has.
fn is_system(path: &str) -> bool {
    path.starts_with("/usr/lib/") || path == "/usr/lib" || path.starts_with("/System/")
}

/// What is wrong with `linked`, a file in the folder `beside` of an app that holds `files`: a sentence about each fault.
///
/// `program` is the folder of the program that loads it, for `@executable_path`. Both are seen from the app.
pub fn problems(
    linked: &Linked,
    beside: &str,
    program: &str,
    files: &BTreeSet<&str>,
    least: SystemVersion,
) -> Vec<String> {
    // The place in the app that a path means. `None`: it means none in the app.
    let place = |path: &str| {
        let (start, rest) = match path.split_once('/').unwrap_or((path, "")) {
            ("@executable_path", rest) => (program, rest),
            ("@loader_path", rest) => (beside, rest),
            _ => return None,
        };
        let mut steps: Vec<&str> = start.split('/').collect();
        for step in rest.split('/').filter(|step| !matches!(*step, "" | ".")) {
            match step {
                ".." => drop(steps.pop()?),
                step => steps.push(step),
            }
        }
        Some(steps.join("/"))
    };
    let mut found = Vec::new();
    for folder in &linked.run_paths {
        if !is_system(folder) && place(folder).is_none() {
            // Most often a folder of the machine that built it: there it starts, and nowhere else.
            found.push(format!("looks for libraries in {folder}, outside the app"));
        }
    }
    for library in &linked.libraries {
        let there = |path: &str| place(path).is_some_and(|place| files.contains(place.as_str()));
        let known = match library.strip_prefix("@rpath/") {
            Some(name) => linked.run_paths.iter().any(|folder| {
                let path = format!("{}/{name}", folder.trim_end_matches('/'));
                // Of the system's folders only this one stands in run paths, and only for the system's own names. Whether one of
                // these is there can't be seen: macOS keeps its libraries in one file.
                let of_system = folder == "/usr/lib/swift" && name.starts_with("libswift");
                of_system || there(&path)
            }),
            None => is_system(library) || there(library),
        };
        if !known {
            found.push(format!("needs {library}, which is not in the app"));
        }
    }
    match linked.least_system {
        Some(built) if built > least => {
            found.push(format!(
                "needs macOS {built}, and bundle.toml promises {least}"
            ));
        }
        Some(_) => {}
        None => found.push("doesn't say which macOS it needs".into()),
    }
    found
}
