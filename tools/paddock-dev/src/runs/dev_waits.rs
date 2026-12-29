//! What our own `./dev` writes into a job's log while it waits for another job of the same machine, and what the job that it waited for writes.
//! Pure: the lines come with their times. The words are those of the script `dev`; a test compares them with it.

use super::model::Micros;
use regex::Regex;
use std::sync::LazyLock;

/// A time in which a job waited for another one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waited {
    /// When it began.
    pub from: Micros,
    /// When it was over: the log says so, or it is the next line that is not about the wait.
    pub to: Micros,
    /// The log says when it was over.
    pub said: bool,
    /// What the other one did (`building paddock-dev 08324d2e919f…`).
    pub on: String,
}

/// A piece of work that others may have waited for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Did {
    /// When it began.
    pub from: Micros,
    /// When it ended.
    pub to: Micros,
    /// What it was, in the words of [`Waited::on`].
    pub what: String,
}

static BEGINS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^dev: another run is (.+?) on this host; waiting for it\b").ok());
static OVER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^dev: waited \d+ s for the other run\.").ok());
/// This wait has no line for its end; it says each minute that it goes on.
static INSTALL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^dev: waiting, \d+ min so far: another install of (the toolchain \S+) \(").ok());
static BUILT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^dev: built (\S+ [0-9a-f]{40}) in (\d+) s\b").ok());

fn word(pattern: &LazyLock<Option<Regex>>, line: &str, nth: usize) -> Option<String> {
    Some(pattern.as_ref()?.captures(line)?.get(nth)?.as_str().to_string())
}

/// The waits in a log, in their order. `end` is the end of the job: a wait that nothing ends lasts until then.
pub fn waits(lines: &[(Micros, String)], end: Micros) -> Vec<Waited> {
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
                on,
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

/// Whether `did` is what held up `waited`: the same work, and it went on when the wait began. The two clocks are one machine's, and the line
/// about the work is written a moment after it.
pub fn held(waited: &Waited, did: &Did) -> bool {
    waited.on == did.what && (did.from - 5_000_000..=did.to).contains(&waited.from)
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
        let of = |w: &Waited| (w.from / S, w.to / S, w.said, w.on.replace(KEY, "KEY"));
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
    }
}
