//! What a build did, from the lines cargo prints about it. The one place here that knows a tool: another build program gets a reader of
//! its own beside this one.

use crate::programs::{Build, Program, Stale, Unread};
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The start of a line that is looked at; the words that count stand there, behind a colour.
const START: usize = 160;

/// How cargo says that it waits for another cargo: for its package cache, its build folder and others.
const WAITS: &str = "Blocking waiting for file lock";

/// The packages cargo built, over everything the step printed.
#[derive(Default)]
pub(super) struct Builds {
    built: AtomicU64,
    /// Whether cargo said anything about a build at all.
    seen: AtomicBool,
    /// Whether the last thing the step printed is [`WAITS`].
    waits: AtomicBool,
}

impl Builds {
    /// The build of this step; `None` when nothing was said about one.
    pub fn fact(&self, listed: impl Fn(&str) -> bool) -> Option<Build> {
        let built = self.built.load(Ordering::SeqCst);
        self.seen.load(Ordering::SeqCst).then(|| Build {
            program: Program::of("cargo", listed),
            built: Ok(built),
            // Only its verbose output has these, a line for each package.
            fresh: Err(Unread::NotOffered),
            // Nor this: the cache's own counters are of everybody who uses it.
            from_cache: Err(Unread::NotOffered),
            stale: match built {
                0 => Ok(Stale::Nothing),
                _ => Err(Unread::NotOffered),
            },
        })
    }

    /// Whether cargo waits for a lock, as far as the step's output says: that line is the last thing it printed.
    pub fn waits(&self) -> bool {
        self.waits.load(Ordering::SeqCst)
    }

    /// Something was printed that is no whole line yet.
    fn more(&self) {
        self.waits.store(false, Ordering::SeqCst);
    }

    fn line(&self, start: &[u8]) {
        let text = plain(start);
        self.waits
            .store(text.trim_start().starts_with(WAITS), Ordering::SeqCst);
        let mut words = text.split_ascii_whitespace();
        let verb = words.next();
        let version = words
            .nth(1)
            .and_then(|v| v.strip_prefix('v'))
            .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()));
        // `Checking` builds what a check or a lint needs of a package.
        let package = version && matches!(verb, Some("Compiling" | "Checking"));
        if package {
            self.built.fetch_add(1, Ordering::SeqCst);
        }
        if package || (verb == Some("Finished") && text.contains("profile")) {
            self.seen.store(true, Ordering::SeqCst);
        }
    }
}

/// A line's start without the codes of its colours.
fn plain(start: &[u8]) -> String {
    let text = String::from_utf8_lossy(start);
    let mut parts = text.split('\u{1b}');
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        // `[1;32m`: up to the first letter.
        let end = part.find(|c: char| c.is_ascii_alphabetic());
        out += end.and_then(|e| part.get(e + 1..)).unwrap_or_default();
    }
    out
}

/// Passes an output stream on unchanged and looks at its lines.
pub(super) struct Watched<R> {
    from: R,
    builds: Arc<Builds>,
    start: Vec<u8>,
}

impl<R> Watched<R> {
    pub fn new(from: R, builds: &Arc<Builds>) -> Watched<R> {
        Watched {
            from,
            builds: Arc::clone(builds),
            start: Vec::with_capacity(START),
        }
    }
}

impl<R: Read> Read for Watched<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.from.read(buf)?;
        let mut rest = &buf[..n];
        // A progress bar ends its lines with a carriage return.
        while let Some(at) = rest.iter().position(|b| matches!(b, b'\n' | b'\r')) {
            self.keep(&rest[..at]);
            self.builds.line(&self.start);
            self.start.clear();
            rest = &rest[at + 1..];
        }
        self.keep(rest);
        if !rest.is_empty() {
            self.builds.more();
        }
        Ok(n)
    }
}

impl<R> Watched<R> {
    fn keep(&mut self, part: &[u8]) {
        let more = part.len().min(START - self.start.len());
        self.start.extend_from_slice(&part[..more]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads `text` in pieces of `size`, as a pipe gives it.
    fn read(text: &str, size: usize) -> Option<Build> {
        let builds = Arc::new(Builds::default());
        let mut from = Watched::new(text.as_bytes(), &builds);
        let (mut buf, mut out) = (vec![0; size], Vec::new());
        while let Ok(n @ 1..) = from.read(&mut buf) {
            out.extend_from_slice(&buf[..n]);
        }
        assert_eq!(out, text.as_bytes(), "the output passes unchanged");
        builds.fact(|p| p == "cargo")
    }

    /// The proof of a wait holds only while that line is the last thing printed, whatever comes after it.
    #[test]
    fn a_wait_for_cargos_lock_is_known_until_something_else_is_printed() {
        let lock =
            "\u{1b}[1m\u{1b}[96m    Blocking\u{1b}[0m waiting for file lock on build directory\n";
        for (text, waits) in [
            (lock.to_string(), true),
            (format!("   Compiling a v1.0.0\n{lock}"), true),
            (format!("{lock}   Compiling a v1.0.0\n"), false),
            (format!("{lock}Password: "), false),
            (format!("{lock}\n"), false),
            ("test Blocking waiting for file lock ... ok\n".into(), false),
            (String::new(), false),
        ] {
            for size in [1, 7, 4096] {
                let builds = Arc::new(Builds::default());
                let mut from = Watched::new(text.as_bytes(), &builds);
                let mut buf = vec![0; size];
                while let Ok(1..) = from.read(&mut buf) {}
                assert_eq!(builds.waits(), waits, "{text:?} in pieces of {size}");
            }
        }
    }

    #[test]
    fn cargos_own_lines_say_how_many_packages_were_built() {
        let coloured = "\u{1b}[1m\u{1b}[92m   Compiling\u{1b}[0m libc v0.2.1\n\u{1b}[1m\u{1b}[96m    Building\u{1b}[0m [==> ] 1/3: libc\r    Checking tool v0.1.0 (/a/b)\n   Compiling nothing here\n    Finished `dev` profile [unoptimized] target(s) in 1.2s\n";
        for size in [1, 7, 4096] {
            let b = read(coloured, size).unwrap();
            assert_eq!((b.program.as_str(), b.built), ("cargo", Ok(2)));
            assert_eq!(
                (b.fresh, b.stale),
                (Err(Unread::NotOffered), Err(Unread::NotOffered))
            );
        }
        let fresh = read(
            "    Finished `dev` profile [unoptimized] target(s) in 0.1s\n",
            9,
        )
        .unwrap();
        assert_eq!((fresh.built, fresh.stale), (Ok(0), Ok(Stale::Nothing)));
        let long = format!("{}\n   Compiling a v1.0.0\n", "x".repeat(5000));
        assert_eq!(read(&long, 100).unwrap().built, Ok(1));
        assert_eq!(read("Finished in 3 s\ntest Compiling ... ok\n", 100), None);
    }
}
