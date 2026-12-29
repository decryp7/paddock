//! What a push is, and so what the hook does with it: one table, one place (ER-22).
//!
//! git's pre-push lines (`<local ref> <local sha> <remote ref> <remote sha>`, githooks(5)) are read once into a [`Shape`]; the
//! shape's [`Shape::rule`] says whether the push needs a gate at all, whether the main guard looks at it, and which rows the gate
//! skips. A new kind of push is a new [`Shape`] and one arm of [`Shape::rule`], not another early return in `command_in`.
//!
//! | shape | gate | main guard | skipped rows |
//! |---|---|---|---|
//! | `Nothing` (git named no ref) | none | no | all |
//! | `Reservation` (only check-id blobs) | none | no | all |
//! | `DeleteOnly` (no commit is sent) | none | no | all |
//! | `Main` (any line names `refs/heads/main`) | only the rows CI does not run for their reach | yes | the rest ([`rows::runs_at_main_push`]) |
//! | `Scratch` (`sync/*`, `trial/sync/*` only) | fast rows | no | [`rows::scratch_leaves`] |
//! | `RedProof` (`measure/*` only) | rows that only read, with main's tool (`proof_guard`) | no | all but [`rows::runs_on_red_proof`] |
//! | `Developer` (commits to `refs/heads/*` only, none scratch) | fast rows | no | [`rows::is_slow`] (CI runs them) |
//! | `Branch` (anything else: an unreadable line, a tag, a mix) | full | no | none |
//!
//! A run by hand (`./dev check --pre-push`, no lines) is a `Developer` one, and a `Branch` one when it says itself which rows it wants
//! ([`by_hand`]; roadmap 1800): the full gate is `--set all`.
//!
//! A push to main (user decision 550, branch `perf/land-on-ci-verdict`) is judged by the guard (`ci landing-held`: the complete green CI run
//! on that exact commit, and rule 54 when due) and runs only the rows CI does not run for their reach and that are due (`text-audits`,
//! `goldens`, `member-audits` when CI plans no paddock-dev, the tests of a workspace CI does not test; [`rows::runs_at_main_push`]), measured from main's old tip, and
//! `conformance`, whose judgement of what ever stood on main CI leaves to the landing.
//! The rest ran on the branch and the train, so a second run of them at the push cost 7.5 to 10 minutes for nothing (ER-49). A row that is
//! due and not measured refuses the push (ER-33); a push that carries main and another ref is refused (`main_guard`).
//!
//! A `./dev land` push check (`--set land`) leaves a pass record of scope `land` for its commit (`known::Scope`): the `Developer` push of that
//! commit accepts it (it left the host tests and `conformance-tests` to the landing CI run, and `known::report` names them), and a push to main skips the rows it lists as passed ([`skip_for_landing_record`]), still judged
//! by the main guard; it is no full-set pass for any other push.
//!
//! A `Developer` push runs the fast rows and no host test: CI runs the host tests (`tests <ws>` with a [`rows::CI_HOMES`] entry) on the
//! landing commit. The detached run of decision 323 is not started any more (its record is no longer read by a landing); the push
//! names the workspaces whose tests it did not run, with the command to run them (`mod.rs`).
//!
//! A `Scratch` push (user decision 171, 2026-11-29) skips the slow rows (`member-audits` and the host tests) because the train's
//! member gate runs them on the merged tree minutes later and landing still needs the full green run (ER-49). The skipped rows are
//! shown as skipped with that reason (never as passes, ER-33), and such a run leaves no pass record (a record means every row passed).

use super::gates::Planned;
use super::main_guard::MAIN_REF;
use super::skip::{NotHere, SkipReason};
use crate::gate_rows as rows;
use crate::trailers::MEASURE_PREFIX;

/// The remote refs that get the fast rows only: the ones `./dev merge sync-member` creates for the integrator's trial (the sync tip and
/// the trial of it).
pub const SCRATCH_PREFIXES: &[&str] = &["refs/heads/sync/", "refs/heads/trial/sync/"];

/// The refs of remote gate rows (user decision 481a): `gate/<branch>/<short sha>`, pushed by the tool from inside a gate run, carrying a
/// commit whose rows that run already judges. A push of nothing else runs no gate (a nested gate would queue behind its own parent); a
/// gate ref beside any other ref is the full gate (fail closed, ER-33). Such a ref never lands: the main guard and landing-held read none.
pub const GATE_PREFIX: &str = "refs/heads/gate/";

/// The prefixes of the reservation refs (blobs, no commit): the check ids of `check new-id` and the port claims of `port claim`, both taken
/// with a push that only one builder can make ([`crate::check_ids::take_ref`]).
const RESERVATION_PREFIXES: &[&str] = &["refs/paddock/check-ids/", "refs/paddock/ports/"];

/// The kind of a push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    /// Sends and deletes nothing: git named no ref.
    Nothing,
    /// Only creates or deletes reservation refs (check ids, port claims) that hold a blob.
    Reservation,
    /// Only deletes refs; these are the remote refs.
    DeleteOnly(Vec<String>),
    /// Names `refs/heads/main` on any line (a delete of it included).
    Main,
    /// Sends commits only to scratch refs ([`SCRATCH_PREFIXES`]).
    Scratch,
    /// Sends commits only to measurement branches ([`MEASURE_PREFIX`], decision 939), which never land and may have guards taken out.
    RedProof,
    /// Sends commits only to `gate/*` refs ([`GATE_PREFIX`]): the tool's own push for a remote gate job; no gate runs.
    Gate,
    /// Sends commits only to `refs/heads/*` branches that are neither `main` nor scratch: the fast rows only; the host tests are CI's (decision 550).
    Developer,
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
            Shape::Nothing | Shape::Reservation | Shape::DeleteOnly(_) | Shape::Gate => (false, false, false),
            Shape::Main => (true, true, true),
            Shape::Scratch | Shape::RedProof => (true, false, true),
            Shape::Developer => (true, false, true),
            Shape::Branch => (true, false, false),
        };
        Rule {
            gate,
            main_guard,
            skip_slow,
        }
    }
}

/// Why git's lines are not all there, so that nothing can be said of the push; `None` when they are. No line at all is an answer: the push
/// sends nothing.
pub fn cut(input: &str) -> Option<&'static str> {
    if input.is_empty() {
        None
    } else if !input.ends_with('\n') {
        Some("the last line of git's pre-push input was cut")
    } else if input.trim().is_empty() {
        Some("git's pre-push input holds empty lines and no ref")
    } else {
        None
    }
}

/// The shape of a run by hand: what a developer's push runs, or what the run asks for itself (`names_its_rows`: `--set`, `--only`,
/// `--member-gate`).
pub fn by_hand(names_its_rows: bool) -> Shape {
    if names_its_rows { Shape::Branch } else { Shape::Developer }
}

/// The shape of the push in git's lines. `is_blob` says whether a sha is a blob (a reservation holds one). Lines that say nothing are a
/// `Branch`: the full gate.
pub fn classify(input: &str, is_blob: &dyn Fn(&str) -> bool) -> Shape {
    if input.is_empty() {
        return Shape::Nothing;
    }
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
        .all(|(sha, r, del)| RESERVATION_PREFIXES.iter().any(|p| r.starts_with(p)) && (*del || is_blob(sha)))
    {
        return Shape::Reservation;
    }
    if lines.iter().all(|(_, _, del)| *del) {
        return Shape::DeleteOnly(lines.iter().map(|(_, r, _)| r.to_string()).collect());
    }
    if lines.iter().filter(|(_, _, del)| !*del).all(|(_, r, _)| r.starts_with(GATE_PREFIX)) {
        return Shape::Gate;
    }
    if lines
        .iter()
        .filter(|(_, _, del)| !*del)
        .all(|(_, r, _)| SCRATCH_PREFIXES.iter().any(|p| r.starts_with(p)))
    {
        return Shape::Scratch;
    }
    if lines
        .iter()
        .filter(|(_, _, del)| !*del)
        .all(|(_, r, _)| r.starts_with(MEASURE_PREFIX))
    {
        return Shape::RedProof;
    }
    // A branch of `refs/heads/` that is not scratch, on every commit line (a tag, a reservation ref that holds a commit or a scratch
    // ref beside a branch is the full gate: fail closed, ER-33).
    let sends: Vec<&str> = lines.iter().filter(|(_, _, del)| !*del).map(|(_, r, _)| *r).collect();
    if !sends.is_empty()
        && sends.iter().all(|r| {
            let own = [GATE_PREFIX, MEASURE_PREFIX].iter().chain(SCRATCH_PREFIXES);
            r.starts_with("refs/heads/") && !own.into_iter().any(|p| r.starts_with(p))
        })
    {
        return Shape::Developer;
    }
    Shape::Branch
}

/// Whether a scratch push leaves the row `id` to the train's member gate.
pub fn skipped_row(id: &str) -> bool {
    rows::scratch_leaves(id)
}

/// Whether a developer's push leaves the row `id` to CI: exactly the slow rows (`member-audits` stays in the push).
pub fn detached_row(id: &str) -> bool {
    rows::is_slow(id)
}

/// `planned` for a push to main: every row CI runs on the landing commit is a skip that says so (a `NotMeasured` or `Broken` one too: a
/// check CI covers cannot refuse the push); the rows [`rows::runs_at_main_push`] names stay, `member-audits` only when CI does not plan
/// paddock-dev (`paddock_dev_in_ci`).
pub fn skip_for_main(planned: Vec<Planned>, paddock_dev_in_ci: bool) -> Vec<Planned> {
    let keep = |id: &str| rows::runs_at_main_push(id) && !(paddock_dev_in_ci && id == "member-audits");
    planned
        .into_iter()
        .map(|p| {
            let id = match &p {
                Planned::Run(g) => g.id.clone(),
                Planned::Skip { id, .. } | Planned::NotMeasured { id, .. } | Planned::Broken { id, .. } => id.clone(),
            };
            match p {
                Planned::Skip { .. } => p,
                _ if keep(&id) => p,
                _ => Planned::Skip {
                    id,
                    reason: SkipReason::NotHere(NotHere::CiRunsIt),
                },
            }
        })
        .collect()
}

/// `planned` with the rows a scratch push leaves out turned into skips that say why; the other rows as they were. Returns how many
/// rows it turned (0: nothing was left out, so the run is still a complete one).
pub fn skip_for_scratch(planned: Vec<Planned>) -> (Vec<Planned>, usize) {
    skip_rows(planned, skipped_row, NotHere::ScratchPush)
}

/// [`skip_for_scratch`] for a developer's push: the slow rows only, with the reason that names CI.
pub fn skip_for_developer(planned: Vec<Planned>) -> (Vec<Planned>, usize) {
    skip_rows(planned, detached_row, NotHere::DeveloperPush)
}

/// [`skip_for_scratch`] for a red proof: every row that may start something of the checked tree, with the line that names them.
pub fn skip_for_red_proof(planned: Vec<Planned>) -> (Vec<Planned>, String) {
    let (planned, _) = skip_rows(planned, |id| !rows::runs_on_red_proof(id), NotHere::RedProof);
    let left_out: Vec<&str> = planned
        .iter()
        .filter_map(|p| match p {
            Planned::Skip {
                id,
                reason: SkipReason::NotHere(NotHere::RedProof),
            } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    let line = format!(
        "red proof (measure/*): NOT run here: {}. They start something of the checked tree, whose guards may be taken out. Run them on a CI machine: ./dev ci run-test. This run leaves no pass record",
        if left_out.is_empty() {
            "nothing".to_string()
        } else {
            left_out.join(", ")
        }
    );
    (planned, line)
}

/// The one line a developer's push prints for the host tests it left to CI: each workspace whose tests did NOT run here and the command
/// that runs them now. `None` when no test row was left out (a docs-only change, an inactive app).
pub fn untested_line(planned: &[Planned]) -> Option<String> {
    let ids: Vec<&str> = planned
        .iter()
        .filter_map(|p| match p {
            Planned::Skip {
                id,
                reason: SkipReason::NotHere(NotHere::DeveloperPush),
            } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    if ids.is_empty() {
        return None;
    }
    let only: Vec<String> = ids.iter().map(|id| format!("--only '{id}'")).collect();
    Some(format!(
        "developer push: NOT tested here: {} (CI runs them on the landing commit, user decision 550). Run them now: ./dev check --pre-push --set slow {}",
        ids.join(", "),
        only.join(" ")
    ))
}

/// The rows `./dev land`'s push check leaves to the landing CI run: the slow rows and the rows of [`rows::LANDING_CI_HOMES`].
fn landing_ci_row(id: &str) -> bool {
    detached_row(id) || rows::left_to_landing_ci(id)
}

/// `./dev land`'s push check (`--set land`): the slow rows (the host tests) and the rows of [`rows::LANDING_CI_HOMES`]
/// (`conformance-tests`) turned into skips that say the landing CI run runs them once (ER-8, ER-33).
pub fn skip_for_landing(planned: Vec<Planned>) -> (Vec<Planned>, usize) {
    skip_rows(planned, landing_ci_row, NotHere::LandingCi)
}

/// `planned` for a push to main with the rows a `--set land` pass record (`record`) lists as passed on this exact commit turned into
/// skips that name it; every other row as it was (ER-8: a check runs once per input; ER-33: a row the record did not pass is not skipped).
pub fn skip_for_landing_record(planned: Vec<Planned>, passed: &[String], record: &str) -> (Vec<Planned>, usize) {
    let mut n = 0;
    let out = planned
        .into_iter()
        .map(|p| match p {
            Planned::Run(g) if passed.contains(&g.id) => {
                n += 1;
                Planned::Skip {
                    id: g.id,
                    reason: SkipReason::NotHere(NotHere::LandingRecord(record.to_string())),
                }
            }
            other => other,
        })
        .collect();
    (out, n)
}

fn skip_rows(planned: Vec<Planned>, left_out: fn(&str) -> bool, why: NotHere) -> (Vec<Planned>, usize) {
    let mut n = 0;
    let out = planned
        .into_iter()
        .map(|p| match p {
            Planned::Run(g) if left_out(&g.id) => {
                n += 1;
                Planned::Skip {
                    id: g.id,
                    reason: SkipReason::NotHere(why.clone()),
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

    /// `./dev port claim` takes its claim the way `check new-id` takes an id: a blob pushed to a ref that only one builder can create,
    /// here under `refs/paddock/ports/`. It carries no commit, so it needs no gate; before this the hook measured the blob as a branch
    /// ("There is no merge base ..."), and no port could be claimed on a real tree (decision 402's claim, found 2026-12-15).
    #[test]
    fn a_port_claim_is_a_reservation_like_a_check_id() {
        let b = "b".repeat(40);
        assert_eq!(
            classify(&line("refs/paddock/ports/scripts-svg-drift.mjs", &b), &blob),
            Shape::Reservation
        );
        assert_eq!(classify(&line("refs/paddock/ports/C06", &b), &blob), Shape::Reservation);
        // The same ref holding a commit is a full push, and another ref under refs/paddock/ is not exempt.
        assert_eq!(classify(&line("refs/paddock/ports/x", &sha()), &blob), Shape::Branch);
        assert_eq!(classify(&line("refs/paddock/other/x", &b), &blob), Shape::Branch);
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
                    skip_slow: true,
                },
            ),
            (
                del(MAIN_REF),
                Shape::Main,
                Rule {
                    gate: true,
                    main_guard: true,
                    skip_slow: true,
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
                // Remote gate rows (decision 481a): the tool's own `gate/<branch>/<sha>` ref carries a commit the push gate already judged.
                line("refs/heads/gate/feat/x/abcdef123456", &sha()),
                Shape::Gate,
                Rule {
                    gate: false,
                    main_guard: false,
                    skip_slow: false,
                },
            ),
            (
                line("refs/heads/feat/x", &sha()),
                Shape::Developer,
                Rule {
                    gate: true,
                    main_guard: false,
                    skip_slow: true,
                },
            ),
            (
                line("refs/tags/x-v1.0.0", &sha()),
                Shape::Branch,
                Rule {
                    gate: true,
                    main_guard: false,
                    skip_slow: false,
                },
            ),
            (
                String::new(),
                Shape::Nothing,
                Rule {
                    gate: false,
                    main_guard: false,
                    skip_slow: false,
                },
            ),
        ];
        for (input, shape, rule) in cases {
            assert_eq!(classify(&input, &blob), shape, "{input:?}");
            assert_eq!(shape.rule(), rule, "{shape:?}");
            // Only a complete run leaves a record: a scratch run skipped rows, a no-gate shape ran none.
            assert_eq!(shape.rule().leaves_record(), matches!(shape, Shape::Branch), "{shape:?}");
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
        assert_eq!(
            classify(&(branch.clone() + &del), &blob),
            Shape::Developer,
            "a delete sends nothing"
        );
        assert_eq!(
            classify(&(branch.clone() + &line("refs/tags/v1", &sha())), &blob),
            Shape::Branch,
            "a tag beside a branch is the full gate"
        );
        // A gate ref beside any other ref is the full gate; a gate ref and a delete is still a gate ref.
        let gate = line("refs/heads/gate/feat/x/abcdef123456", &sha());
        assert_eq!(classify(&(gate.clone() + &branch), &blob), Shape::Branch);
        assert_eq!(classify(&(gate.clone() + &scratch), &blob), Shape::Branch);
        assert_eq!(classify(&(gate + &del), &blob), Shape::Gate);
        assert_eq!(classify(&(scratch + &line(MAIN_REF, &sha())), &blob), Shape::Main);
        assert_eq!(classify(&line("refs/paddock/check-ids/C9", &sha()), &blob), Shape::Branch);
        assert_eq!(classify("refs/heads/x only three\n", &blob), Shape::Branch);
        // Decision 268: an unreadable line beside a main line still sends the push through the main guard, which refuses it.
        assert_eq!(
            classify(&(line(MAIN_REF, &sha()) + "refs/heads/x only three\n"), &blob),
            Shape::Main
        );
        // A ref that merely contains the scratch name is not one.
        assert_eq!(classify(&line("refs/heads/feat/sync/x", &sha()), &blob), Shape::Developer);
    }

    /// Decision 550: a developer's push leaves out the slow rows and nothing else (member-audits and text-audits stay),
    /// each skip names the detached run, and a scratch push still leaves the wider set.
    #[test]
    fn a_developer_push_lists_only_the_fast_rows_and_names_the_detached_run() {
        use crate::pre_push::gates::gate as make;
        let gate = |id: &str| Planned::Run(make(id.into(), "", "true", &[], 0, String::new()));
        let plan = vec![
            gate("fmt crates"),
            gate("tests crates"),
            gate("text-audits apps/pitwall"),
            gate("member-audits"),
            gate("overlap-tests crates"),
        ];
        let (out, n) = skip_for_developer(plan.clone());
        let line = untested_line(&out).unwrap();
        assert!(
            line.contains("NOT tested here: tests crates") && line.contains("--only 'tests crates'"),
            "{line}"
        );
        assert_eq!(untested_line(&plan), None, "nothing left out, nothing to say");
        assert_eq!(n, 1, "text-audits has no CI home, so it stays in the push");
        let ran: Vec<&str> = out
            .iter()
            .filter_map(|p| if let Planned::Run(g) = p { Some(g.id.as_str()) } else { None })
            .collect();
        assert_eq!(
            ran,
            ["fmt crates", "text-audits apps/pitwall", "member-audits", "overlap-tests crates"]
        );
        assert!(out.iter().any(|p| matches!(
            p,
            Planned::Skip { id, reason: SkipReason::NotHere(NotHere::DeveloperPush) } if id == "tests crates"
        )));
        let (scratch, m) = skip_for_scratch(plan);
        assert_eq!(m, 3, "a scratch push also leaves member-audits to the train");
        assert!(scratch.iter().all(|p| !matches!(
            p,
            Planned::Skip {
                reason: SkipReason::NotHere(NotHere::DeveloperPush),
                ..
            }
        )));
    }

    /// `member-audits` is CI's only when CI plans paddock-dev: dropping that condition would drop it for a change CI does not test, so this
    /// goes red; the other CI-run rows are always dropped and the ones CI never runs always kept.
    #[test]
    fn a_push_to_main_keeps_member_audits_only_when_ci_does_not_plan_paddock_dev() {
        use crate::pre_push::gates::gate as make;
        let gate = |id: &str| Planned::Run(make(id.into(), "", "true", &[], 0, String::new()));
        let plan = || {
            vec![
                gate("member-audits"),
                gate("goldens"),
                gate("fmt crates"),
                gate("tests tools/x"),
                gate("tests crates"),
            ]
        };
        let ran = |out: Vec<Planned>| -> Vec<String> {
            out.iter()
                .filter_map(|p| if let Planned::Run(g) = p { Some(g.id.clone()) } else { None })
                .collect()
        };
        assert_eq!(ran(skip_for_main(plan(), false)), ["member-audits", "goldens", "tests tools/x"]);
        assert_eq!(
            ran(skip_for_main(plan(), true)),
            ["goldens", "tests tools/x"],
            "CI runs the audits when it plans paddock-dev"
        );
    }

    /// A push to main does not run again a row the landing check passed on that exact commit; any other row still runs.
    #[test]
    fn a_push_to_main_skips_the_rows_a_landing_record_passed() {
        use crate::pre_push::gates::gate as make;
        let gate = |id: &str| Planned::Run(make(id.into(), "", "true", &[], 0, String::new()));
        let plan = vec![gate("goldens"), gate("member-audits"), gate("tests tools/x")];
        let passed = ["goldens".to_string(), "member-audits".to_string()];
        let (out, n) = skip_for_landing_record(plan, &passed, "abc@1");
        assert_eq!(n, 2);
        assert!(
            matches!(&out[0], Planned::Skip { id, reason: SkipReason::NotHere(NotHere::LandingRecord(r)) } if id == "goldens" && r == "abc@1")
        );
        assert!(matches!(&out[2], Planned::Run(g) if g.id == "tests tools/x"));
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

#[cfg(test)]
mod measure_tests {
    use super::*;

    /// Decision 939, amended on 27 December 2026 (roadmap 1810): a push of measurement branches only runs the rows that read, and a new row
    /// joins them only when somebody marks it. Every other push runs a new row without a mark.
    #[test]
    fn a_push_of_measurement_branches_only_is_a_red_proof() {
        let line = |r: &str| format!("refs/heads/x {} {r} {}\n", "1".repeat(40), "0".repeat(40));
        let shape = classify(&line("refs/heads/measure/load"), &|_| false);
        assert_eq!(shape, Shape::RedProof);
        assert!(shape.rule().gate && shape.rule().skip_slow && !shape.rule().leaves_record());
        let mixed = classify(&format!("{}{}", line("refs/heads/measure/load"), line("refs/heads/fix/x")), &|_| {
            false
        });
        assert_eq!(mixed, Shape::Branch);

        use crate::pre_push::gates::gate as make;
        let gate = |id: &str| Planned::Run(make(id.into(), "", "true", &[], 0, String::new()));
        let plan = || vec![gate("secrets"), gate("a-new-row"), gate("clippy crates")];
        let ran = |out: Vec<Planned>| out.iter().map(|p| matches!(p, Planned::Run(_))).collect::<Vec<_>>();
        let (proof, line) = skip_for_red_proof(plan());
        assert_eq!(ran(proof), [true, false, false]);
        assert!(line.contains("NOT run here: a-new-row, clippy crates."), "{line}");
        assert_eq!(ran(skip_for_scratch(plan()).0), [true, true, true]);
        assert_eq!(ran(skip_for_developer(plan()).0), [true, true, true]);
    }
}
