//! What our own `./dev` writes into a job's log while it waits for another job of the same machine or for room on it, what the job that it
//! waited for writes, and what cargo writes when another cargo has its package cache. Pure: the lines come with their times. Our own words are
//! those of the script `dev` and of `paddock_run::room`; tests compare them.

use super::model::Micros;
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// What a job waited for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum On {
    /// What another job did (`building paddock-dev 08324d2e919f…`).
    Work(String),
    /// Room on the machine: its processors were in use, its memory was taken, or somebody else was to go first.
    Room,
}

/// A time in which a job waited while a machine had it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waited {
    /// When it began.
    pub from: Micros,
    /// When it was over: the log says so, or it is the next line that is not about the wait.
    pub to: Micros,
    /// `to` is given as the end. Of cargo's wait it is the latest one, and the words of the wait say so.
    pub said: bool,
    /// What for.
    pub on: On,
}

/// A piece of work that others may have waited for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Did {
    /// When it began.
    pub from: Micros,
    /// When it ended.
    pub to: Micros,
    /// What it was, in the words of [`On::Work`].
    pub what: String,
}

static BEGINS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^dev: another run is (.+?) on this host; waiting for it\b").ok());
static OVER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^dev: waited \d+ s for the other run\.").ok());
/// This wait has no line for its end; it says each minute that it goes on.
static INSTALL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^dev: waiting, \d+ min so far: another install of (the toolchain \S+) \(").ok());
static BUILT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^dev: built (\S+ [0-9a-f]{40}) in (\d+) s\b").ok());

/// A step that looks for room says so at once and each minute, and at the end how long it took. A short wait has only the line of its end.
static ROOM: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^run: (.+?) waits for room: ").ok());
// says-none: the words of the step that waited, read here
static ROOM_OVER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:::warning::)?run: (.+?) (?:waited (\d+) s for room\b|no room after (\d+) s: )").ok());

/// Cargo says when it begins to wait, and never when that is over.
static CARGO: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\s*Blocking waiting for file lock on package cache$").ok());
/// What the page says of it, after "was".
const PACKAGE_CACHE: &str = "using cargo's package cache (at most so long: cargo does not say when it was free)";
/// Cargo asks for it many times in a build, and most answers come at once.
const LEAST: Micros = 1_000_000;

fn word(pattern: &LazyLock<Option<Regex>>, line: &str, nth: usize) -> Option<String> {
    Some(pattern.as_ref()?.captures(line)?.get(nth)?.as_str().to_string())
}

/// The waits in a log, by their beginning. `end` is the end of the job: a wait that nothing ends lasts until then.
pub fn waits(lines: &[(Micros, String)], end: Micros) -> Vec<Waited> {
    let mut out = for_others(lines, end);
    out.extend(for_room(lines, end));
    out.extend(for_cargo(lines, end));
    out.sort_by_key(|w| w.from);
    out
}

fn for_room(lines: &[(Micros, String)], end: Micros) -> Vec<Waited> {
    let mut out = Vec::new();
    // The steps that wait now, with their first line.
    let mut open: BTreeMap<String, Micros> = BTreeMap::new();
    for (at, line) in lines {
        if let Some(step) = word(&ROOM, line, 1) {
            open.entry(step).or_insert(*at);
        } else if let Some(step) = word(&ROOM_OVER, line, 1) {
            let begun = open.remove(&step);
            let took = word(&ROOM_OVER, line, 2).or_else(|| word(&ROOM_OVER, line, 3));
            // A number too large to read is none that the step wrote; then its first line tells.
            let took = took.and_then(|t| t.parse::<i32>().ok()).map(|t| at - Micros::from(t) * 1_000_000);
            if let Some(from) = begun.into_iter().chain(took).min() {
                out.push(Waited {
                    from,
                    to: *at,
                    said: true,
                    on: On::Room,
                });
            }
        }
    }
    out.extend(open.into_values().map(|from| Waited {
        from,
        to: end.max(from),
        said: false,
        on: On::Room,
    }));
    out
}

/// Each lasts until cargo writes something else.
fn for_cargo(lines: &[(Micros, String)], end: Micros) -> Vec<Waited> {
    let mut out = Vec::new();
    let mut open: Option<Micros> = None;
    let mut over = |from: Option<Micros>, to: Micros| {
        if let Some(from) = from.filter(|from| to - from >= LEAST) {
            out.push(Waited {
                from,
                to,
                said: true,
                on: On::Work(PACKAGE_CACHE.into()),
            });
        }
    };
    for (at, line) in lines {
        if word(&CARGO, line, 0).is_some() {
            open.get_or_insert(*at);
        } else {
            over(open.take(), *at);
        }
    }
    over(open, end);
    out
}

fn for_others(lines: &[(Micros, String)], end: Micros) -> Vec<Waited> {
    let mut out: Vec<Waited> = Vec::new();
    // Whether the last wait still goes on, and whether its log will say when it is over.
    let (mut open, mut will_say) = (false, false);
    for (at, line) in lines {
        let install = word(&INSTALL, line, 1).map(|what| format!("installing {what}"));
        if open && !will_say && install.is_none() {
            close(&mut out, *at, false);
            open = false;
        }
        if open && will_say && word(&OVER, line, 0).is_some() {
            close(&mut out, *at, true);
            open = false;
        }
        if open {
            continue;
        }
        let begins = word(&BEGINS, line, 1);
        will_say = begins.is_some();
        if let Some(on) = begins.or(install) {
            open = true;
            out.push(Waited {
                from: *at,
                to: end.max(*at),
                said: false,
                on: On::Work(on),
            });
        }
    }
    out
}

fn close(waits: &mut [Waited], at: Micros, said: bool) {
    if let Some(w) = waits.last_mut() {
        (w.to, w.said) = (at.max(w.from), said);
    }
}

/// What a job did that others may have waited for. The line stands at its end and names its length.
pub fn did(lines: &[(Micros, String)]) -> Vec<Did> {
    let of = |(at, line): &(Micros, String)| {
        let secs: Micros = word(&BUILT, line, 2)?.parse().ok()?;
        Some(Did {
            from: at - secs * 1_000_000,
            to: *at,
            what: format!("building {}", word(&BUILT, line, 1)?),
        })
    };
    lines.iter().filter_map(of).collect()
}

/// Whether some log could tell who held it up: only the end of a build is written down with its length.
pub fn may_be_told(waited: &Waited) -> bool {
    matches!(&waited.on, On::Work(on) if on.starts_with("building "))
}

/// Whether it is something that could have been there before the run began: a build or an install, and not the use of a thing.
pub fn may_be_there_before(work: &str) -> bool {
    ["building ", "installing "].iter().any(|w| work.starts_with(w))
}

/// Whether `did` is what held up `waited`: the same work, and it went on when the wait began. The two clocks are one machine's, and the line
/// about the work is written a moment after it.
pub fn held(waited: &Waited, did: &Did) -> bool {
    matches!(&waited.on, On::Work(on) if *on == did.what) && (did.from - 5_000_000..=did.to).contains(&waited.from)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Micros = 1_000_000;
    const KEY: &str = "08324d2e919f4c2a8fdfa11a2d8aa1769fee5aec";

    fn at(lines: &[(Micros, &str)]) -> Vec<(Micros, String)> {
        lines.iter().map(|(t, l)| (t * S, l.replace("KEY", KEY))).collect()
    }

    fn short(all: &[Waited]) -> Vec<(Micros, Micros, bool, String)> {
        let on = |w: &Waited| match &w.on {
            On::Work(on) => on.replace(KEY, "KEY"),
            On::Room => "room".into(),
        };
        let of = |w: &Waited| (w.from / S, w.to / S, w.said, on(w));
        all.iter().map(of).collect()
    }

    const BEGIN: &str = "dev: another run is building paddock-dev KEY on this host; waiting for it (lock /x.lock, at most 3600 s).";
    const STILL: &str = "dev: still waiting for the run that is building paddock-dev KEY, 1 min so far. Process 20388 holds it.";
    const END: &str = "dev: waited 217 s for the other run.";
    const INSTALL: &str = "dev: waiting, 0 min so far: another install of the toolchain 1.100.0 (process 9) holds /x.flock. It is free when that process and what it started have ended.";

    #[test]
    fn a_wait_lasts_until_the_log_says_that_it_is_over() {
        let build = || "building paddock-dev KEY".to_string();
        let install = || "installing the toolchain 1.100.0".to_string();
        for (lines, expected) in [
            (
                vec![(1, "a"), (2, BEGIN), (62, STILL), (219, END), (220, "b")],
                vec![(2, 219, true, build())],
            ),
            // Its log ends before it does.
            (vec![(2, BEGIN), (62, STILL)], vec![(2, 900, false, build())]),
            // Another program writes in between: that is not the end.
            (vec![(2, BEGIN), (5, "warning: x"), (9, END)], vec![(2, 9, true, build())]),
            // This one says only that it waits.
            (
                vec![(2, INSTALL), (62, INSTALL), (64, "info: syncing")],
                vec![(2, 64, false, install())],
            ),
            (vec![(2, INSTALL)], vec![(2, 900, false, install())]),
            // One begins with the line that ends the other.
            (
                vec![(2, INSTALL), (4, BEGIN), (9, END)],
                vec![(2, 4, false, install()), (4, 9, true, build())],
            ),
            (vec![(1, END), (2, STILL)], vec![]),
        ] {
            assert_eq!(short(&waits(&at(&lines), 900 * S)), expected, "{lines:?}");
        }
    }

    /// The end is what the program itself writes. Its first line comes from a run: 13367, job 94348.
    #[test]
    fn a_wait_for_room_is_none_for_another_job() {
        use paddock_run::room::{Room, Why};
        let over = |secs, why, late| {
            let mut room = Room::default();
            (room.waited, room.why, room.late) = (std::time::Duration::from_secs(secs), why, late);
            room.text().unwrap_or_default()
        };
        let log = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/runs/run-page-failed/log-94348.txt");
        let log = std::fs::read_to_string(log).unwrap();
        let first = log
            .lines()
            .find_map(|l| Some(l.split_once(" run: Clippy waits for room: ")?.1))
            .unwrap();
        let begins = |step: &str| format!("run: {step} waits for room: {first}");
        let ended = |step: &str| format!("run: {step} {}", over(87, Some(Why::Behind), None));
        let late = format!("::warning::run: Clippy {}", over(600, Some(Why::Behind), Some(Why::Behind)));
        let room = |from, to, said| (from, to, said, "room".to_string());
        for (lines, expected) in [
            (
                vec![(9, begins("Clippy")), (70, begins("Clippy")), (97, ended("Clippy"))],
                vec![room(9, 97, true)],
            ),
            (vec![(97, ended("Clippy"))], vec![room(10, 97, true)]),
            // Its first line came late.
            (vec![(12, begins("Clippy")), (97, ended("Clippy"))], vec![room(10, 97, true)]),
            (vec![(9, begins("Clippy")), (610, late)], vec![room(9, 610, true)]),
            // Its job ended, or was stopped, while it waited.
            (vec![(9, begins("Clippy"))], vec![room(9, 900, false)]),
            (
                vec![(9, begins("a b")), (20, begins("c")), (97, ended("a b")), (120, ended("c"))],
                vec![room(9, 97, true), room(20, 120, true)],
            ),
            (vec![(5, format!("run: Clippy {}", over(0, None, None)))], vec![]),
            // Nothing was in its way: it only paused between its two looks.
            (vec![(5, format!("run: Clippy {}", over(3, None, None)))], vec![]),
        ] {
            let lines: Vec<(Micros, String)> = lines.into_iter().map(|(t, l)| (t * S, l)).collect();
            assert_eq!(short(&waits(&lines, 900 * S)), expected, "{lines:?}");
        }
    }

    /// The words are those of run 13367, job 94391. Most of these waits are short.
    #[test]
    fn a_wait_for_cargos_package_cache_lasts_to_the_next_other_line() {
        const BLOCKING: &str = "    Blocking waiting for file lock on package cache";
        let cache = |from, to| (from, to, true, PACKAGE_CACHE.to_string());
        for (lines, expected) in [
            (
                vec![(2, BLOCKING), (3, BLOCKING), (12, "    Checking paddock-env v0.1.0")],
                vec![cache(2, 12)],
            ),
            (vec![(2, BLOCKING), (2, "    Checking paddock-env v0.1.0")], vec![]),
            (vec![(2, BLOCKING)], vec![cache(2, 900)]),
            // This lock is the build folder's: the job's own cargo has it.
            (vec![(2, "    Blocking waiting for file lock on build directory"), (9, "a")], vec![]),
        ] {
            assert_eq!(short(&waits(&at(&lines), 900 * S)), expected, "{lines:?}");
        }
        assert!(!may_be_told(&waits(&at(&[(2, BLOCKING)]), 900 * S)[0]), "no log tells who had it");
    }

    #[test]
    fn who_built_it_while_the_other_waited_held_it_up() {
        let waited = waits(&at(&[(300, BEGIN), (517, END)]), 900 * S).remove(0);
        let built = |lines: &[(Micros, &str)]| did(&at(lines));
        let held_by = |lines: &[(Micros, &str)]| built(lines).iter().any(|d| held(&waited, d));
        // Its line comes a moment after the wait is over.
        assert!(held_by(&[(520, "dev: built paddock-dev KEY in 402 s (not downloaded).")]));
        assert!(
            !held_by(&[(290, "dev: built paddock-dev KEY in 60 s (not downloaded).")]),
            "over before"
        );
        assert!(
            !held_by(&[(900, "dev: built paddock-dev KEY in 60 s (not downloaded).")]),
            "begun after"
        );
        let other = "dev: built paddock-dev 1111111111111111111111111111111111111111 in 402 s (not downloaded).";
        assert!(!held_by(&[(520, other)]), "another one");
        assert_eq!(
            built(&[(5, "built=$(grep -m1 \"built paddock-dev [0-9a-f]\\{40\\} in\" \"$blog\")")]),
            []
        );
    }

    /// The words come from the script; when they change there, no wait would be found here any more.
    #[test]
    fn the_words_are_those_of_the_script() {
        let script = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dev")).unwrap();
        for words in [
            "dev: another run is $what on this host; waiting for it",
            "dev: waited \", time - $since, \" s for the other run.",
            "another install of the toolchain $2 (process",
            "min so far: $_by.",
            "dev: built paddock-dev $",
        ] {
            assert!(script.contains(words), "{words}");
        }
        let room = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/paddock-run/src/room.rs");
        assert!(std::fs::read_to_string(room).unwrap().contains("\"waits for room: {why}; "));
    }
}
