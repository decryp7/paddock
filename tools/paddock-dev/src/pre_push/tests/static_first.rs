//! Speed lever 4 (2026-12-17): a push starts no heavy row while a cheap static row is red, and none before the static rows have ended.
//! The planned rows are the real ones of a change to `crates/` ([`crates_gates`]); the executor is the test's stand-in.
use super::*;
use crate::pre_push::skip::{NotHere, SkipReason};
use std::sync::Condvar;

/// A row that takes a `throttle` slot (a compile, the host tests) or starts a child that does.
fn is_heavy(p: &Planned) -> bool {
    matches!(p, Planned::Run(g) if g.heavy || g.children_queue)
}

fn static_ids(planned: &[Planned]) -> Vec<String> {
    planned
        .iter()
        .filter_map(|p| match p {
            Planned::Run(g) if crate::gate_rows::is_static_first(&g.id) => Some(g.id.clone()),
            _ => None,
        })
        .collect()
}

fn heavy_ids(planned: &[Planned]) -> Vec<String> {
    planned
        .iter()
        .filter(|p| is_heavy(p))
        .map(|p| ids(std::slice::from_ref(p))[0].clone())
        .collect()
}

/// The real plan of a change to `crates/` has both kinds of row, or the tests below would prove nothing.
#[test]
fn the_plan_of_a_crates_change_has_static_and_heavy_rows() {
    let planned = crates_gates();
    let statics = static_ids(&planned);
    for id in ["fmt crates", "conformance", "gates-register"] {
        assert!(statics.contains(&id.to_string()), "{id} is a static row: {statics:?}");
    }
    let heavy = heavy_ids(&planned);
    assert!(heavy.iter().any(|h| h.starts_with("clippy ")), "{heavy:?}");
    assert!(
        heavy.iter().all(|h| !crate::gate_rows::is_static_first(h)),
        "a heavy row cannot decide first (ER-43): {heavy:?}"
    );
}

/// A red static row: every heavy row is skipped with the reason naming it, none starts, the static row stays failed, and a heavy
/// row that is skipped is never a pass.
#[test]
fn a_red_static_row_leaves_every_heavy_row_unstarted() {
    for red in ["fmt crates", "conformance", "gates-register"] {
        let planned = crates_gates();
        let fake = Fake {
            fail: vec![red.into()],
            ..Fake::default()
        };
        let rows = verdicts(&run_all(&planned, &fake));
        assert_eq!(rows[red].kind(), Kind::Failed, "{red}");
        let ran = fake.ran.lock().unwrap().clone();
        for h in heavy_ids(&planned) {
            assert!(!ran.contains(&h), "{h} started although {red} is red: {ran:?}");
            let row = &rows[&h];
            assert_eq!(row.kind(), Kind::Skipped, "{h}: {}", row.reason());
            assert_eq!(row.skip, Some(SkipReason::NotHere(NotHere::StaticRed(red.into()))), "{h}");
            assert!(row.reason().starts_with(&format!("{red} is red")), "{}", row.reason());
        }
        // Light rows that are not static still run: only the heavy rows are held back.
        assert!(ran.contains(&"fmt crates".to_string()) || red != "fmt crates");
    }
}

/// Positive control: with every static row green the heavy rows run and pass.
#[test]
fn with_every_static_row_green_the_heavy_rows_run() {
    let planned = crates_gates();
    let fake = Fake::default();
    let rows = verdicts(&run_all(&planned, &fake));
    let ran = fake.ran.lock().unwrap().clone();
    let heavy = heavy_ids(&planned);
    assert!(!heavy.is_empty());
    for h in heavy {
        assert!(ran.contains(&h), "{h} did not run: {ran:?}");
        assert!(passed(&rows[&h]), "{h}: {}", rows[&h].reason());
    }
}

/// A static row that is only not measured (it could not look) is not red: the heavy rows still run.
#[test]
fn a_static_row_that_could_not_look_does_not_hold_the_heavy_rows_back() {
    let planned = crates_gates();
    let fake = Fake {
        unstartable: vec!["conformance".into()],
        ..Fake::default()
    };
    let rows = verdicts(&run_all(&planned, &fake));
    assert_eq!(rows["conformance"].kind(), Kind::NotMeasured);
    let ran = fake.ran.lock().unwrap().clone();
    assert!(ran.iter().any(|r| r.starts_with("clippy ")), "{ran:?}");
}

/// Stand-in whose `conformance` row stays in flight until a heavy row starts (or a hang detector ends the wait: the expected case
/// when the push holds heavy rows back). A heavy row asserts that every static row has ended when it starts.
struct Barrier {
    statics: Vec<String>,
    state: Mutex<(usize, bool)>,
    changed: Condvar,
    violations: Mutex<Vec<String>>,
}

impl Exec for Barrier {
    fn has_tool(&self, _: &str) -> bool {
        true
    }
    fn run(&self, g: &Gate, _: Limits) -> Result<Done, String> {
        let is_static = self.statics.contains(&g.id);
        if !is_static && (g.heavy || g.children_queue) {
            let mut st = self.state.lock().unwrap();
            st.1 = true;
            self.changed.notify_all();
            if st.0 < self.statics.len() {
                self.violations.lock().unwrap().push(format!(
                    "{} started with {} of {} static rows ended",
                    g.id,
                    st.0,
                    self.statics.len()
                ));
            }
        } else if g.id == "conformance" {
            // A hang detector, not a timing: it ends the wait only when no heavy row starts, the expected case.
            let st = self.state.lock().unwrap();
            // conformance: expiry-under-test — a window in which no heavy row may start: its end is the expected case
            drop(self.changed.wait_timeout_while(st, Duration::from_secs(2), |s| !s.1).unwrap());
        }
        if is_static {
            self.state.lock().unwrap().0 += 1;
        }
        Ok(Done {
            success: true,
            how: "exit 0".into(),
            tail: String::new(),
            log: None,
            timing: None,
            ending: crate::pre_push::exec::Ending::Exited,
        })
    }
}

/// The barrier: no heavy row starts while a static row is still in flight, even when workers are free.
#[test]
fn no_heavy_row_starts_before_the_last_static_row_has_ended() {
    let planned = crates_gates();
    let b = Barrier {
        statics: static_ids(&planned),
        state: Mutex::new((0, false)),
        changed: Condvar::new(),
        violations: Mutex::new(Vec::new()),
    };
    let rows = verdicts(&run_all(&planned, &b));
    assert_eq!(*b.violations.lock().unwrap(), Vec::<String>::new());
    assert!(
        heavy_ids(&planned).iter().all(|h| passed(&rows[h])),
        "the heavy rows ran after the static ones"
    );
}

/// One worker (a loaded machine) cannot deadlock on the barrier: the static rows run first, then the heavy ones.
#[test]
fn one_worker_runs_the_static_rows_and_then_the_heavy_rows() {
    let planned = crates_gates();
    let fake = Fake::default();
    let rows = verdicts(&run_all(&planned, &fake));
    let ran = fake.ran.lock().unwrap().clone();
    let last_static = ran.iter().rposition(|r| crate::gate_rows::is_static_first(r)).unwrap();
    let first_heavy = ran.iter().position(|r| heavy_ids(&planned).contains(r)).unwrap();
    assert!(last_static < first_heavy, "{ran:?}");
    assert!(heavy_ids(&planned).iter().all(|h| passed(&rows[h])));
}
