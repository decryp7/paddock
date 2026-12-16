//! Replay of a recorded throttle log against the slot rule (user decision 420): for every run that waited for a full slot, the
//! moments the log shows its wait at the head of the queue ("the lock is held by ... N running, M of at most 2 at once (14 cores,
//! 5-minute load L, CPU idle I%, memory available X MiB)"), and when the rule of [`crate::gate::allowed_slots`] would have let it in.
//!
//! The answer is a prediction per request with the others unchanged, and a lower bound on what the log can show: a wait line is written
//! every 60 s and only while the run is at the head of the queue, steps admitted a moment earlier are not known (no reservation), and a
//! quicker admission of one run changes the next run's queue, which is not simulated. It is the rule that ships (`allowed_slots_with`
//! reads the same `Pressure`), never a copy of it (ER-22). Pure: log text in, a report out; the example `replay` reads the file.

use crate::gate::{Pressure, allowed_slots_with};
use serde_json::Value;
use std::collections::BTreeMap;

/// One look at a waiting run, read from a "the lock is held" line.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    /// Seconds the run had waited.
    pub waited: u64,
    /// Steps running.
    pub running: u32,
    /// Slots the recorded rule allowed.
    pub allowed: u32,
    /// The cores the load was counted against.
    pub cpus: u32,
    /// 5-minute load.
    pub load5: f64,
    /// CPU idle share, 0 to 100.
    pub idle: f64,
    /// Memory available, MiB.
    pub memory_mb: u64,
}

/// One run that waited for a full slot and got it.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// The run's id.
    pub id: String,
    /// Seconds it waited in the end.
    pub waited: u64,
    /// The looks, in order.
    pub looks: Vec<Look>,
}

/// The numbers of one line: `None` when it is not a "held" wait line of the form above.
pub fn look_of(message: &str, waited: u64) -> Option<Look> {
    let (_, tail) = message.split_once("; ")?;
    let n = |s: &str| -> Option<(u32, u32)> {
        let (a, rest) = s.split_once(" running, ")?;
        let (b, _) = rest.split_once(" of at most")?;
        Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
    };
    let (running, allowed) = n(tail)?;
    let after = |key: &str| -> Option<&str> { tail.split_once(key).map(|(_, r)| r) };
    let num = |key: &str| -> Option<f64> {
        let r = after(key)?;
        let end = r
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(r.len());
        r[..end].parse().ok()
    };
    Some(Look {
        waited,
        running,
        allowed,
        cpus: num("(")? as u32,
        load5: num("5-minute load ")?,
        idle: num("CPU idle ")?,
        memory_mb: num("memory available ")? as u64,
    })
}

/// The runs of a log (one JSON object a line; a line that is not one is skipped), those that were admitted to a full slot.
pub fn runs_of(log: &str) -> Vec<Run> {
    let mut looks: BTreeMap<String, Vec<Look>> = BTreeMap::new();
    let mut done: Vec<(String, u64)> = Vec::new();
    for line in log.lines() {
        let Ok(j) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(id) = j.get("SessionId").and_then(Value::as_str) else {
            continue;
        };
        let waited = j.get("WaitedSeconds").and_then(Value::as_u64).unwrap_or(0);
        match j.get("SourceContext").and_then(Value::as_str) {
            Some("throttle.wait") if j.get("Reason").and_then(Value::as_str) == Some("held") => {
                if let Some(l) = j
                    .get("@m")
                    .and_then(Value::as_str)
                    .and_then(|m| look_of(m, waited))
                {
                    looks.entry(id.to_string()).or_default().push(l);
                }
            }
            Some("throttle.admit") if j.get("Lane").and_then(Value::as_str) == Some("slot") => {
                done.push((id.to_string(), waited))
            }
            _ => {}
        }
    }
    done.into_iter()
        .map(|(id, waited)| Run {
            looks: looks.remove(&id).unwrap_or_default(),
            id,
            waited,
        })
        .collect()
}

/// When the rule would have let `run` in: the wait of the first look at which this look and the one before both allow a step more than
/// run (the hysteresis), at the cost `step_cores` of a step; `None` when no look does. `recent_steps` is 0: the log does not say.
pub fn opens_at(run: &Run, step_cores: f64) -> Option<u64> {
    let open = |l: &Look, prev: &Look| {
        let p = Pressure {
            load1: None,
            load5: Some(l.load5),
            load15: None,
            idle: Some(l.idle),
            memory_mb: Some(l.memory_mb),
            idle_prev: Some(prev.idle),
            recent_steps: 0,
        };
        allowed_slots_with(2, l.cpus, &p, l.running, false, step_cores) > l.running
    };
    run.looks
        .windows(2)
        .find(|w| open(&w[1], &w[0]))
        .map(|w| w[1].waited)
}

/// The totals of a replay at one step size.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Totals {
    /// Runs that waited at least [`MIN_WAIT`] seconds.
    pub runs: usize,
    /// Their recorded wait, seconds.
    pub recorded: u64,
    /// Their wait under the rule (the recorded one when it would not have opened earlier), seconds.
    pub predicted: u64,
    /// Runs the rule would have let in earlier.
    pub earlier: usize,
    /// The longest recorded wait and the longest predicted one.
    pub longest: (u64, u64),
}

/// Runs that waited less than this are left out (a poll or two, not a queue).
pub const MIN_WAIT: u64 = 60;

/// The replay of `runs` with a step costing `step_cores`.
pub fn totals(runs: &[Run], step_cores: f64) -> Totals {
    let mut t = Totals::default();
    for r in runs.iter().filter(|r| r.waited >= MIN_WAIT) {
        let p = opens_at(r, step_cores).map_or(r.waited, |w| w.min(r.waited));
        t.runs += 1;
        t.recorded += r.waited;
        t.predicted += p;
        t.earlier += usize::from(p < r.waited);
        t.longest = (t.longest.0.max(r.waited), t.longest.1.max(p));
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(waited: u64, running: u32, load5: f64, idle: u32) -> String {
        let m = format!(
            "waiting: the lock is held by x (pid 1) for 0 min, running: cargo; {running} running, 1 of at most 2 at once (14 cores, 5-minute load {load5}, CPU idle {idle}%, memory available 50000 MiB)"
        );
        format!(
            r#"{{"@m":{m:?},"SessionId":"r1","SourceContext":"throttle.wait","Reason":"held","WaitedSeconds":{waited}}}"#
        )
    }

    fn admit(waited: u64) -> String {
        format!(
            r#"{{"SessionId":"r1","SourceContext":"throttle.admit","Lane":"slot","WaitedSeconds":{waited}}}"#
        )
    }

    #[test]
    fn a_wait_line_is_read_into_its_numbers() {
        let l = look_of(
            "waiting: the lock is held by x (pid 1) for 0 min, running: cargo test; 1 running, 1 of at most 2 at once (14 cores, 5-minute load 12.7, CPU idle 85%, memory available 56976 MiB)",
            120,
        )
        .unwrap();
        assert_eq!(
            l,
            Look {
                waited: 120,
                running: 1,
                allowed: 1,
                cpus: 14,
                load5: 12.7,
                idle: 85.0,
                memory_mb: 56976
            }
        );
        assert_eq!(
            look_of("queued, position 3 of 5, behind x", 1),
            None,
            "not a head line"
        );
    }

    #[test]
    fn a_run_on_an_idle_machine_is_let_in_at_its_second_quiet_look_and_a_busy_one_is_not() {
        let log = [
            held(60, 1, 12.0, 85),
            held(120, 1, 12.0, 85),
            held(180, 1, 12.0, 85),
            admit(240),
        ]
        .join("\n");
        let runs = runs_of(&log);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].waited, 240);
        assert_eq!(
            opens_at(&runs[0], 7.0),
            Some(120),
            "the second look confirms the first"
        );
        // The control: the same wait on a machine with the CPU busy never opens.
        let busy = [held(60, 1, 12.0, 20), held(120, 1, 12.0, 20), admit(240)].join("\n");
        assert_eq!(opens_at(&runs_of(&busy)[0], 7.0), None);
        // A load at the brake never opens, however idle.
        let braked = [held(60, 1, 30.0, 90), held(120, 1, 30.0, 90), admit(240)].join("\n");
        assert_eq!(opens_at(&runs_of(&braked)[0], 7.0), None);
        // The cost of a step moves the answer: 3 free of 14 cores is enough for a 2-core step, not a 7-core one.
        let few = [held(60, 1, 5.0, 25), held(120, 1, 5.0, 25), admit(240)].join("\n");
        assert_eq!(opens_at(&runs_of(&few)[0], 2.0), Some(120));
        assert_eq!(opens_at(&runs_of(&few)[0], 7.0), None);
    }

    #[test]
    fn the_totals_count_only_real_waits_and_never_predict_longer_than_recorded() {
        let log = [
            held(60, 1, 12.0, 85),
            held(120, 1, 12.0, 85),
            admit(600),
            admit(5),
        ]
        .join("\n");
        let t = totals(&runs_of(&log), 7.0);
        assert_eq!(
            (t.runs, t.recorded, t.predicted, t.earlier),
            (1, 600, 120, 1)
        );
        assert_eq!(t.longest, (600, 120));
    }
}
