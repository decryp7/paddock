//! What a push is, and so what the hook does with it: one table, one place (ER-22).
//!
//! git's pre-push lines (`<local ref> <local sha> <remote ref> <remote sha>`, githooks(5)) are read once into a [`Shape`]; the
//! shape's [`Shape::rule`] says whether the push needs a gate at all, whether the main guard looks at it, and which rows the gate
//! skips. A new kind of push is a new [`Shape`] and one arm of [`Shape::rule`], not another early return in `command_in`.
//!
//! | shape | gate | main guard | skipped rows |
//! |---|---|---|---|
//! | `Reservation` (only check-id blobs) | none | no | all |
//! | `DeleteOnly` (no commit is sent) | none | no | all |
//! | `Main` (any line names `refs/heads/main`) | full | yes | none |
//! | `Scratch` (`sync/*`, `trial/sync/*` only) | fast rows | no | [`rows::scratch_leaves`] |
//! | `Branch` (anything else) | full | no | none |
//!
//! A `Scratch` push (user decision 171, 2026-11-29) skips the slow rows (`member-audits` and the host tests) because the train's
//! member gate runs them on the merged tree minutes later and landing still needs the full green run (ER-49). The skipped rows are
//! shown as skipped with that reason (never as passes, ER-33), and such a run leaves no pass record (a record means every row passed).

use super::gates::Planned;
use super::main_guard::MAIN_REF;
use super::skip::{NotHere, SkipReason};
use crate::gate_rows as rows;

/// The remote refs `./dev merge sync-member` creates for the integrator's trial: the sync tip and the trial of it.
pub const SCRATCH_PREFIXES: &[&str] = &["refs/heads/sync/", "refs/heads/trial/sync/"];

/// The prefix of the check-id reservation refs (blobs, no commit).
const RESERVATION_PREFIX: &str = "refs/paddock/check-ids/";

/// The kind of a push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    /// Only creates or deletes check-id reservation refs that hold a blob.
    Reservation,
    /// Only deletes refs; these are the remote refs.
    DeleteOnly(Vec<String>),
    /// Names `refs/heads/main` on any line (a delete of it included).
    Main,
    /// Sends commits only to scratch refs ([`SCRATCH_PREFIXES`]).
    Scratch,
    /// Every other push.
    Branch,
}

/// What a shape asks of the hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    /// Whether any gate runs.
    pub gate: bool,
    /// Whether the main guard looks at the push.
    pub main_guard: bool,
    /// Whether the slow rows are skipped ([`skipped_row`]).
    pub skip_slow: bool,
}

impl Rule {
    /// Whether a passing run of this shape may leave a pass record: only a complete run (every row ran or was skipped by the plan).
    pub fn leaves_record(&self) -> bool {
        self.gate && !self.skip_slow
    }
}

impl Shape {
    /// The shape's rule: the one table.
    pub fn rule(&self) -> Rule {
        let (gate, main_guard, skip_slow) = match self {
            Shape::Reservation | Shape::DeleteOnly(_) => (false, false, false),
            Shape::Main => (true, true, false),
            Shape::Scratch => (true, false, true),
            Shape::Branch => (true, false, false),
        };
        Rule {
            gate,
            main_guard,
            skip_slow,
        }
    }
}

/// The shape of the push in git's lines. `is_blob` says whether a sha is a blob (a reservation holds one). No line at all (a person's
/// run, no stdin) is a `Branch`: the full gate.
pub fn classify(input: &str, is_blob: &dyn Fn(&str) -> bool) -> Shape {
    let mut lines = Vec::new();
    let mut unreadable = false;
    for l in input.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = l.split_whitespace().collect();
        // A line this cannot read is checked by the full gate (fail closed, ER-33), unless a line it can read is a push to main:
        // that goes to the main guard, which refuses the unreadable line (decision 268).
        let [_, sha, remote_ref, _] = f[..] else {
            unreadable = true;
            continue;
        };
        lines.push((sha, remote_ref, sha.chars().all(|c| c == '0')));
    }
    if unreadable && !lines.iter().any(|(_, r, _)| *r == MAIN_REF) {
        return Shape::Branch;
    }
    if lines.is_empty() {
        return Shape::Branch;
    }
    if lines.iter().any(|(_, r, _)| *r == MAIN_REF) {
        return Shape::Main;
    }
    if lines
        .iter()
        .all(|(sha, r, del)| r.starts_with(RESERVATION_PREFIX) && (*del || is_blob(sha)))
    {
        return Shape::Reservation;
    }
    if lines.iter().all(|(_, _, del)| *del) {
        return Shape::DeleteOnly(lines.iter().map(|(_, r, _)| r.to_string()).collect());
    }
    if lines
        .iter()
        .filter(|(_, _, del)| !*del)
        .all(|(_, r, _)| SCRATCH_PREFIXES.iter().any(|p| r.starts_with(p)))
    {
        return Shape::Scratch;
    }
    Shape::Branch
}

/// Whether a scratch push leaves the row `id` to the train's member gate.
pub fn skipped_row(id: &str) -> bool {
    rows::scratch_leaves(id)
}

/// `planned` with the rows a scratch push leaves out turned into skips that say why; the other rows as they were. Returns how many
/// rows it turned (0: nothing was left out, so the run is still a complete one).
pub fn skip_for_scratch(planned: Vec<Planned>) -> (Vec<Planned>, usize) {
    let mut n = 0;
    let out = planned
        .into_iter()
        .map(|p| match p {
            Planned::Run(g) if skipped_row(&g.id) => {
                n += 1;
                Planned::Skip {
                    id: g.id,
                    reason: SkipReason::NotHere(NotHere::ScratchPush),
                }
            }
            other => other,
        })
        .collect();
    (out, n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z() -> String {
        "0".repeat(40)
    }
    fn sha() -> String {
        "a".repeat(40)
    }
    fn line(remote_ref: &str, local: &str) -> String {
        format!("refs/heads/x {local} {remote_ref} {}\n", z())
    }
    fn blob(s: &str) -> bool {
        s == "b".repeat(40)
    }

    #[test]
    fn every_shape_is_found_and_has_its_one_rule() {
        let b = "b".repeat(40);
        let del = |r: &str| format!("(delete) {} {r} {}\n", z(), sha());
        let cases: Vec<(String, Shape, Rule)> = vec![
            (
                line("refs/paddock/check-ids/C9", &b),
                Shape::Reservation,
                Rule {
                    gate: false,
                    main_guard: false,
                    skip_slow: false,
                },
            ),
            (
                del("refs/heads/old"),
                Shape::DeleteOnly(vec!["refs/heads/old".into()]),
                Rule {
                    gate: false,
                    main_guard: false,
                    skip_slow: false,
                },
            ),
            (
                line(MAIN_REF, &sha()),
                Shape::Main,
                Rule {
                    gate: true,
                    main_guard: true,
                    skip_slow: false,
                },
            ),
            (
                del(MAIN_REF),
                Shape::Main,
                Rule {
                    gate: true,
                    main_guard: true,
                    skip_slow: false,
                },
            ),
            (
                line("refs/heads/sync/feat/x/abcdef123", &sha()),
                Shape::Scratch,
                Rule {
                    gate: true,
                    main_guard: false,
                    skip_slow: true,
                },
            ),
            (
                line("refs/heads/trial/sync/feat/x/abcdef123", &sha()),
                Shape::Scratch,
                Rule {
                    gate: true,
                    main_guard: false,
                    skip_slow: true,
                },
            ),
            (
                line("refs/heads/feat/x", &sha()),
                Shape::Branch,
                Rule {
                    gate: true,
                    main_guard: false,
                    skip_slow: false,
                },
            ),
            (
                String::new(),
                Shape::Branch,
                Rule {
                    gate: true,
                    main_guard: false,
                    skip_slow: false,
                },
            ),
        ];
        for (input, shape, rule) in cases {
            assert_eq!(classify(&input, &blob), shape, "{input:?}");
            assert_eq!(shape.rule(), rule, "{shape:?}");
            // Only a complete run leaves a record: a scratch run skipped rows, a no-gate shape ran none.
            assert_eq!(
                shape.rule().leaves_record(),
                matches!(shape, Shape::Main | Shape::Branch),
                "{shape:?}"
            );
        }
    }

    /// A push that mixes shapes takes the stricter one: a scratch ref beside a normal branch, a commit beside a delete, a main line
    /// anywhere, a reservation ref that holds a commit, or a line it cannot read all get the full gate.
    #[test]
    fn a_mixed_or_unreadable_push_gets_the_stricter_shape() {
        let scratch = line("refs/heads/sync/m/abcdef123", &sha());
        let branch = line("refs/heads/feat/x", &sha());
        let del = format!("(delete) {} refs/heads/old {}\n", z(), sha());
        assert_eq!(classify(&(scratch.clone() + &branch), &blob), Shape::Branch);
        assert_eq!(classify(&(scratch.clone() + &del), &blob), Shape::Scratch, "a delete sends nothing");
        assert_eq!(classify(&(branch.clone() + &del), &blob), Shape::Branch);
        assert_eq!(classify(&(scratch + &line(MAIN_REF, &sha())), &blob), Shape::Main);
        assert_eq!(classify(&line("refs/paddock/check-ids/C9", &sha()), &blob), Shape::Branch);
        assert_eq!(classify("refs/heads/x only three\n", &blob), Shape::Branch);
        // Decision 268: an unreadable line beside a main line still sends the push through the main guard, which refuses it.
        assert_eq!(
            classify(&(line(MAIN_REF, &sha()) + "refs/heads/x only three\n"), &blob),
            Shape::Main
        );
        // A ref that merely contains the scratch name is not one.
        assert_eq!(classify(&line("refs/heads/feat/sync/x", &sha()), &blob), Shape::Branch);
    }

    #[test]
    fn a_scratch_push_leaves_out_member_audits_and_the_host_tests_and_nothing_else() {
        for id in ["member-audits", "tests", "tests crates", "tests apps/dyno"] {
            assert!(skipped_row(id), "{id}");
        }
        for id in [
            "fmt crates",
            "clippy crates",
            "clippy-windows crates",
            "conformance",
            "conformance-tests",
            "gates-register",
            "commit-lint",
            "overlap-tests crates",
        ] {
            assert!(!skipped_row(id), "{id}");
        }
    }
}
