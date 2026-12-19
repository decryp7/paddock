//! The commands declared light (user decision 418, 2026-12-14; ER-43): ONE table, read by every caller that puts a command through the
//! machine-wide `throttle` (`./dev throttle`, a CI line run by `./dev ci run`), so a light command is told the same way everywhere.
//!
//! A light command is one measured under about a CPU-minute (config loads, a Playwright `--list`, one project's `tsc --noEmit`, an eslint
//! of explicit files, a `command -v` probe). `throttle run --light` gives it a place in the quick lane beside the full slots, so it does not
//! queue behind a build that takes minutes. A light command that runs over the class limit is reported by throttle
//! (`gate::LIGHT_LIMIT_SECS`), never silently allowed. The measured cost of each kind is in docs/benchmarks.md, "Throttle: nested `./dev`
//! entries and the light lane". A kind is added here only with a measurement there, and a cost that grew is a reason to remove it.
//!
//! Pure: argv in, a yes or no out. A command that is not recognised is heavy (it queues as before), never light.

/// One kind of light command.
#[derive(Debug, Clone, Copy)]
pub struct LightKind {
    /// The name the measurement in docs/benchmarks.md carries.
    pub name: &'static str,
    /// Whether an argv (the program first, `npx` and a path already stripped by [`program_and_args`]) is this kind.
    matches: fn(program: &str, args: &[&str]) -> bool,
}

/// THE table of light kinds.
pub const KINDS: &[LightKind] = &[
    LightKind {
        name: "playwright-list",
        matches: |p, a| p == "playwright" && a.contains(&"test") && a.contains(&"--list"),
    },
    LightKind {
        name: "tsc-no-emit",
        // One project, not a build of many: `-b` and `--build` take references along.
        matches: |p, a| {
            p == "tsc"
                && a.contains(&"--noEmit")
                && !a.iter().any(|x| matches!(*x, "-b" | "--build" | "-w" | "--watch"))
                && a.iter().filter(|x| matches!(**x, "-p" | "--project")).count() <= 1
        },
    },
    LightKind {
        name: "eslint-files",
        // Explicit files (the touched ones), never a folder or `.`: every argument that is not a flag names a source file.
        matches: |p, a| {
            let files: Vec<&&str> = a.iter().filter(|x| !x.starts_with('-')).collect();
            p == "eslint" && !files.is_empty() && files.iter().all(|f| is_source_file(f))
        },
    },
];

/// Source files an eslint of touched files names.
fn is_source_file(path: &str) -> bool {
    [".ts", ".tsx", ".js", ".mjs", ".cjs", ".html"].iter().any(|e| path.ends_with(e))
}

/// The program's own name and its arguments, `npx`, a folder and `--no-install` left off: `npx --no-install tsc --noEmit` and
/// `./node_modules/.bin/tsc --noEmit` are both `tsc` with `["--noEmit"]`.
fn program_and_args(argv: &[String]) -> Option<(String, Vec<&str>)> {
    let mut it = argv.iter().map(String::as_str).peekable();
    let mut program = it.next()?;
    if program == "npx" {
        while it.peek().is_some_and(|a| matches!(*a, "--no-install" | "--no" | "-y" | "--yes")) {
            it.next();
        }
        program = it.next()?;
    }
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program).to_string();
    Some((name, it.collect()))
}

/// The kind of light command `argv` is, or `None`: heavy.
pub fn kind_of(argv: &[String]) -> Option<&'static str> {
    let (program, args) = program_and_args(argv)?;
    KINDS.iter().find(|k| (k.matches)(&program, &args)).map(|k| k.name)
}

/// Whether a command is declared light.
pub fn is_light(argv: &[String]) -> bool {
    kind_of(argv).is_some()
}

/// Whether one line of a CI job's `run:` text is a probe that only looks for a tool (`command -v rustup || { ...; exit 1; }`).
pub fn is_light_line(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with("command -v ") && !t.contains('\n')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn the_declared_kinds_are_light_by_any_way_of_naming_the_program() {
        for (line, kind) in [
            ("npx playwright test --list", "playwright-list"),
            ("npx playwright test --list --project=gallery", "playwright-list"),
            ("npx tsc --noEmit -p tsconfig.spec.json", "tsc-no-emit"),
            ("./node_modules/.bin/tsc --noEmit", "tsc-no-emit"),
            ("npx --no-install eslint ui/a.ts ui/b.html", "eslint-files"),
        ] {
            assert_eq!(kind_of(&v(line)), Some(kind), "{line}");
        }
    }

    /// The control: what looks alike but costs more is heavy and queues as before (a build of many projects, a whole-tree lint, a
    /// Playwright run that is not a listing, cargo).
    #[test]
    fn what_is_not_declared_stays_heavy() {
        for line in [
            "npx playwright test",
            "npx playwright test --project=gallery",
            "npx tsc -b --noEmit",
            "npx tsc --noEmit -p a -p b",
            "npx tsc -p tsconfig.json",
            "npx eslint .",
            "npx eslint ui",
            "npx eslint --fix",
            "cargo clippy --workspace",
            "npm ci",
            "",
        ] {
            assert!(!is_light(&v(line)), "{line}");
        }
    }

    #[test]
    fn a_tool_probe_line_is_light_and_a_longer_script_is_not() {
        assert!(is_light_line(
            "command -v rustup >/dev/null || { echo \"::error::no rustup\"; exit 1; }"
        ));
        assert!(!is_light_line("cargo build"));
        assert!(!is_light_line("command -v x\ncargo build"));
    }

    #[test]
    fn every_kind_has_its_own_name_for_the_measurement() {
        let mut names: Vec<_> = KINDS.iter().map(|k| k.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), KINDS.len());
    }
}
