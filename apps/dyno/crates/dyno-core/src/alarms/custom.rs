//! Custom alert rules: "raise an alarm when this metric is above (or below) a limit for this long". Pure: the agent
//! passes each system sample and the time in; the evaluator returns the observations (raise and return) the alarm
//! engine turns into alarms. Rules ship none and every rule can be switched off.

use super::feed::{from_threshold, Condition, Observation, Source};
use super::Alarm;
use crate::health::Severity;
use crate::metrics::{MemoryPressure, Reading, SystemSample};
use crate::time::{Timestamp, SECOND};
use crate::widgets::Metric;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Most rules kept.
pub const MAX_RULES: usize = 50;
/// Longest rule name and id, in characters.
pub const MAX_NAME: usize = 80;
/// Longest "for" time, seconds.
pub const MAX_FOR_SECS: u32 = 3_600;

/// What a rule measures. Every value is a plain number: percent, or degrees Celsius for the temperature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CustomMetric {
    /// Total CPU load, percent.
    CpuTotal,
    /// Memory in use, percent of installed.
    MemoryUsed,
    /// The OS's memory pressure as 0 (normal), 50 (elevated) or 100 (critical).
    MemoryPressure,
    /// Swap or page file in use, percent of its size.
    Swap,
    /// Free space on the emptiest volume, percent.
    DiskFree,
    /// GPU load, percent.
    GpuLoad,
    /// The hottest sensor, degrees Celsius.
    Temperature,
    /// Battery charge, percent.
    Battery,
}

impl CustomMetric {
    /// The widget metric this rule's alarm charts.
    pub fn widget(self) -> Metric {
        match self {
            CustomMetric::CpuTotal => Metric::CpuTotal,
            CustomMetric::MemoryUsed => Metric::Memory,
            CustomMetric::MemoryPressure => Metric::MemoryPressure,
            CustomMetric::Swap => Metric::Swap,
            CustomMetric::DiskFree => Metric::DiskFree,
            CustomMetric::GpuLoad => Metric::GpuLoad,
            CustomMetric::Temperature => Metric::Temperature,
            CustomMetric::Battery => Metric::Battery,
        }
    }

    /// The metric's value in `s`. `Available(None)` was read too: this computer has none now (no swap, no battery).
    pub fn value(self, s: &SystemSample) -> Reading<Option<f64>> {
        let pct = |part: u64, whole: u64| (whole > 0).then(|| part as f64 * 100.0 / whole as f64);
        let read = |value: Option<f64>| value.map_or_else(|| Reading::unavailable("It could not be read"), |v| Reading::Available(Some(v)));
        match self {
            CustomMetric::CpuTotal => Reading::Available(Some(f64::from(s.cpu.total))),
            CustomMetric::MemoryUsed => read(pct(s.memory.used, s.memory.total)),
            CustomMetric::MemoryPressure => read(s.memory.pressure.value().map(|p| match p {
                MemoryPressure::Normal => 0.0,
                MemoryPressure::Elevated => 50.0,
                MemoryPressure::Critical => 100.0,
            })),
            CustomMetric::Swap => Reading::Available(pct(s.memory.swap_used, s.memory.swap_total)),
            CustomMetric::DiskFree => read(
                s.disks
                    .iter()
                    .filter(|d| !d.removable)
                    .filter_map(|d| pct(d.free, d.total))
                    .min_by(|a, b| a.total_cmp(b)),
            ),
            CustomMetric::GpuLoad => read(s.gpu.value().map(|g| f64::from(g.utilization))),
            CustomMetric::Temperature => read(s.hottest().map(|t| f64::from(t.celsius))),
            CustomMetric::Battery => match &s.battery {
                // The charge of one of two batteries is not that of the computer.
                Reading::Available(Some(crate::metrics::BatterySample { missing: Some(why), .. })) | Reading::Unavailable(why) => {
                    Reading::Unavailable(why.clone())
                }
                Reading::Available(battery) => Reading::Available(battery.as_ref().map(|b| f64::from(b.charge))),
            },
        }
    }
}

/// Which side of the limit raises the alarm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CustomOp {
    /// The value is above the limit.
    Above,
    /// The value is below the limit.
    Below,
}

/// One custom rule (`Settings.customAlerts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAlertRule {
    /// Stable id (the alarm's rule name): letters, digits, `-` and `_`.
    pub id: String,
    /// What the person calls it.
    pub name: String,
    /// What it measures.
    pub metric: CustomMetric,
    /// Above or below.
    pub op: CustomOp,
    /// The limit.
    pub limit: f64,
    /// Seconds the condition must hold before the alarm is raised (0..=3600).
    pub for_secs: u32,
    /// How bad.
    pub severity: Severity,
    /// Switched on.
    pub enabled: bool,
}

impl CustomAlertRule {
    /// Whether the rule is well formed (what `normalise_rules` keeps).
    fn is_valid(&self) -> bool {
        !self.id.is_empty()
            && self.id.chars().count() <= MAX_NAME
            && self.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && !self.name.trim().is_empty()
            && self.limit.is_finite()
    }

    /// What this rule says about its alarm.
    fn seen(&self, value: Option<f64>, condition: Condition) -> Observation {
        let side = match self.op {
            CustomOp::Above => "over",
            CustomOp::Below => "under",
        };
        Observation {
            severity: self.severity,
            title: format!("{} is {side} its limit", self.name),
            detail: value.map_or_else(String::new, |v| format!("The value is {v:.1}; the limit is {:.1}.", self.limit)),
            value,
            metric: Some(self.metric.widget()),
            ..from_threshold(&self.id, condition)
        }
    }

    fn crossed(&self, value: f64) -> bool {
        match self.op {
            CustomOp::Above => value > self.limit,
            CustomOp::Below => value < self.limit,
        }
    }
}

/// The rules with every value in range: malformed rules and duplicate ids are dropped, names trimmed and bounded,
/// times clamped, and at most [`MAX_RULES`] kept.
pub fn normalise_rules(rules: Vec<CustomAlertRule>) -> Vec<CustomAlertRule> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for mut r in rules {
        r.name = r.name.trim().chars().take(MAX_NAME).collect();
        r.for_secs = r.for_secs.min(MAX_FOR_SECS);
        if r.is_valid() && seen.insert(r.id.clone()) {
            out.push(r);
        }
        if out.len() >= MAX_RULES {
            break;
        }
    }
    out
}

/// Adds `rule`, or replaces the rule with the same id. The rule is checked (a malformed one is refused with what to fix)
/// and its name and time are bounded like `normalise_rules` does; at most [`MAX_RULES`] rules are kept.
pub fn upsert_rule(rules: &mut Vec<CustomAlertRule>, mut rule: CustomAlertRule) -> Result<(), String> {
    rule.name = rule.name.trim().chars().take(MAX_NAME).collect();
    rule.for_secs = rule.for_secs.min(MAX_FOR_SECS);
    if !rule.is_valid() {
        return Err("The rule needs a name, a limit that is a number, and an id of letters, digits, - and _.".to_string());
    }
    if let Some(i) = rules.iter().position(|r| r.id == rule.id) {
        rules[i] = rule;
    } else if rules.len() >= MAX_RULES {
        return Err(format!("There can be at most {MAX_RULES} custom rules; delete one first."));
    } else {
        rules.push(rule);
    }
    Ok(())
}

/// Removes the rule with `id`; refuses an id no rule has.
pub fn delete_rule(rules: &mut Vec<CustomAlertRule>, id: &str) -> Result<(), String> {
    let before = rules.len();
    rules.retain(|r| r.id != id);
    if rules.len() == before {
        return Err("That rule no longer exists.".to_string());
    }
    Ok(())
}

/// The own rules whose alarm still holds, by their id.
pub fn raised<'a>(alarms: impl Iterator<Item = &'a Alarm>) -> HashSet<String> {
    let holding = alarms.filter(|a| a.state.holds());
    holding
        .filter_map(|a| Source::Threshold.name_in(&a.rule))
        .map(str::to_string)
        .collect()
}

/// Remembers how long each rule's condition has held. Which rules are raised it is told each time (`raised`): the alarms know it, also
/// those of an earlier run.
#[derive(Debug, Default, Clone)]
pub struct CustomEvaluator {
    held_since: HashMap<String, Timestamp>,
}

impl CustomEvaluator {
    /// An evaluator with nothing held.
    pub fn new() -> CustomEvaluator {
        CustomEvaluator::default()
    }

    /// The system could not be measured at this tick: whether a condition still holds is not known, so the time it must hold begins
    /// again. What was raised stays raised, because nobody saw it end; the observations say so.
    pub fn not_measured(&mut self, rules: &[CustomAlertRule], raised: &HashSet<String>) -> Vec<Observation> {
        self.held_since.clear();
        let raised = rules.iter().filter(|r| r.enabled && raised.contains(&r.id));
        raised.map(|r| r.seen(None, Condition::NotKnown)).collect()
    }

    /// Evaluates `rules` against `sample` at `now`: a rule whose condition has held for its time raises (every tick,
    /// which the alarm engine counts as a repeat), one whose condition ended (or that was switched off or removed)
    /// returns. A value that this computer doesn't have ends the condition. One that can't be read never raises and never returns:
    /// what was raised is not known then.
    pub fn evaluate(
        &mut self,
        now: Timestamp,
        rules: &[CustomAlertRule],
        sample: &SystemSample,
        raised: &HashSet<String>,
    ) -> Vec<Observation> {
        let mut out = Vec::new();
        let active: HashSet<&str> = rules.iter().filter(|r| r.enabled).map(|r| r.id.as_str()).collect();
        for r in rules.iter().filter(|r| r.enabled) {
            let is_raised = raised.contains(&r.id);
            match r.metric.value(sample) {
                Reading::Available(Some(v)) if r.crossed(v) => {
                    let since = *self.held_since.entry(r.id.clone()).or_insert(now);
                    // The time counts until the alarm is there. After that a value over the limit is enough.
                    if is_raised || now.since(since) >= i64::from(r.for_secs) * SECOND {
                        out.push(r.seen(Some(v), Condition::Holds));
                    }
                }
                Reading::Available(value) => {
                    self.held_since.remove(&r.id);
                    if is_raised {
                        out.push(r.seen(value, Condition::Over));
                    }
                }
                Reading::Unavailable(_) => {
                    self.held_since.remove(&r.id);
                    if is_raised {
                        out.push(r.seen(None, Condition::NotKnown));
                    }
                }
            }
        }
        // Rules switched off or deleted while raised: let their alarms return.
        self.held_since.retain(|id, _| active.contains(id.as_str()));
        let gone = raised.iter().filter(|id| !active.contains(id.as_str()));
        out.extend(gone.map(|id| from_threshold(id, Condition::Over)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{CpuSample, DiskIo, MemorySample};

    fn sample(cpu: f32) -> SystemSample {
        SystemSample {
            at: Timestamp(0),
            cpu: CpuSample {
                total: cpu,
                ..Default::default()
            },
            memory: MemorySample {
                total: 1000,
                used: 900,
                available: 100,
                commit: Reading::Unavailable("n".into()),
                swap_used: 10,
                swap_total: 0,
                pressure: Reading::Available(MemoryPressure::Elevated),
            },
            disks: vec![],
            disk_io: DiskIo {
                rates: Reading::Available(crate::metrics::DiskRates::default()),
                queue: Reading::Unavailable("n".into()),
                busy: Reading::Unavailable("n".into()),
            },
            network: Reading::Available(vec![]),
            gpu: Reading::Unavailable("none".into()),
            battery: Reading::Unavailable("none".into()),
            temperatures: Reading::Unavailable("none".into()),
            fans: Reading::Unavailable("none".into()),
            uptime_secs: Reading::Available(0),
        }
    }

    /// The evaluator with the alarms that its observations make.
    #[derive(Default)]
    struct Rules {
        evaluator: CustomEvaluator,
        raised: HashSet<String>,
    }

    impl Rules {
        fn kept(&mut self, out: Vec<Observation>) -> Vec<Observation> {
            for o in &out {
                match o.condition {
                    Condition::Holds => drop(self.raised.insert(o.name.clone())),
                    Condition::Over => drop(self.raised.remove(&o.name)),
                    Condition::NotKnown => {}
                }
            }
            out
        }

        fn evaluate(&mut self, now: Timestamp, rules: &[CustomAlertRule], sample: &SystemSample) -> Vec<Observation> {
            let out = self.evaluator.evaluate(now, rules, sample, &self.raised);
            self.kept(out)
        }

        fn not_measured(&mut self, rules: &[CustomAlertRule]) -> Vec<Observation> {
            let out = self.evaluator.not_measured(rules, &self.raised);
            self.kept(out)
        }
    }

    fn rule(id: &str, metric: CustomMetric, op: CustomOp, limit: f64, for_secs: u32) -> CustomAlertRule {
        CustomAlertRule {
            id: id.into(),
            name: format!("Rule {id}"),
            metric,
            op,
            limit,
            for_secs,
            severity: Severity::Warning,
            enabled: true,
        }
    }

    #[test]
    fn upserting_adds_replaces_and_refuses_what_is_malformed() {
        let mut rules = Vec::new();
        upsert_rule(&mut rules, rule("a", CustomMetric::CpuTotal, CustomOp::Above, 90.0, 5)).unwrap();
        let mut again = rule("a", CustomMetric::CpuTotal, CustomOp::Above, 80.0, 99_999);
        again.name = "  Busy  ".into();
        upsert_rule(&mut rules, again).unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(
            (rules[0].limit, rules[0].name.as_str(), rules[0].for_secs),
            (80.0, "Busy", MAX_FOR_SECS)
        );
        assert!(upsert_rule(&mut rules, rule("bad id", CustomMetric::CpuTotal, CustomOp::Above, 1.0, 0)).is_err());
        assert!(upsert_rule(&mut rules, rule("n", CustomMetric::CpuTotal, CustomOp::Above, f64::NAN, 0)).is_err());
        assert_eq!(rules.len(), 1);
        for i in 0..MAX_RULES {
            let _ = upsert_rule(&mut rules, rule(&format!("r{i}"), CustomMetric::CpuTotal, CustomOp::Above, 1.0, 0));
        }
        assert_eq!(rules.len(), MAX_RULES);
        assert!(upsert_rule(&mut rules, rule("one-more", CustomMetric::CpuTotal, CustomOp::Above, 1.0, 0)).is_err());
    }

    #[test]
    fn deleting_removes_one_rule_and_refuses_an_unknown_id() {
        let mut rules = vec![rule("a", CustomMetric::CpuTotal, CustomOp::Above, 1.0, 0)];
        assert!(delete_rule(&mut rules, "b").is_err());
        delete_rule(&mut rules, "a").unwrap();
        assert!(rules.is_empty());
    }

    #[test]
    fn a_rule_raises_only_after_the_condition_held_long_enough_and_returns_when_it_ends() {
        let rules = [rule("hot-cpu", CustomMetric::CpuTotal, CustomOp::Above, 90.0, 10)];
        let mut e = Rules::default();
        assert!(e.evaluate(Timestamp(0), &rules, &sample(95.0)).is_empty(), "just started holding");
        assert!(e.evaluate(Timestamp(9_000), &rules, &sample(95.0)).is_empty());
        let raised = e.evaluate(Timestamp(10_000), &rules, &sample(96.0));
        assert_eq!(raised.len(), 1);
        assert_eq!(raised[0].condition, Condition::Holds);
        assert_eq!(raised[0].title, "Rule hot-cpu is over its limit");
        assert_eq!(raised[0].detail, "The value is 96.0; the limit is 90.0.");
        assert_eq!(raised[0].value, Some(96.0));
        assert_eq!(
            e.evaluate(Timestamp(11_000), &rules, &sample(97.0)).len(),
            1,
            "still raised: a repeat"
        );
        let back = e.evaluate(Timestamp(12_000), &rules, &sample(10.0));
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].condition, Condition::Over);
        assert!(e.evaluate(Timestamp(13_000), &rules, &sample(10.0)).is_empty());
        // A dip resets the clock.
        e.evaluate(Timestamp(20_000), &rules, &sample(95.0));
        e.evaluate(Timestamp(25_000), &rules, &sample(5.0));
        assert!(e.evaluate(Timestamp(31_000), &rules, &sample(95.0)).is_empty());
    }

    #[test]
    fn a_tick_without_a_reading_is_not_time_that_the_condition_held() {
        let rules = [rule("hot-cpu", CustomMetric::CpuTotal, CustomOp::Above, 90.0, 10)];
        let mut e = Rules::default();
        e.evaluate(Timestamp(0), &rules, &sample(95.0));
        assert_eq!(e.not_measured(&rules), [], "nothing is raised yet");
        assert!(e.evaluate(Timestamp(11_000), &rules, &sample(95.0)).is_empty(), "it begins again");
        assert_eq!(e.evaluate(Timestamp(21_000), &rules, &sample(95.0)).len(), 1);
        assert_eq!(e.not_measured(&rules)[0].condition, Condition::NotKnown);
        assert_eq!(
            e.evaluate(Timestamp(22_000), &rules, &sample(10.0))[0].condition,
            Condition::Over,
            "what was raised still returns"
        );
    }

    /// A sensor that stops answering is no sensor that says "normal".
    #[test]
    fn a_raised_rule_whose_value_cannot_be_read_is_not_known_and_not_over() {
        let rules = [
            rule("load", CustomMetric::GpuLoad, CustomOp::Below, 20.0, 0),
            rule("off", CustomMetric::CpuTotal, CustomOp::Above, 1.0, 0),
        ];
        let gpu = |load| {
            let mut s = sample(0.0);
            s.gpu = Reading::Available(crate::metrics::GpuSample {
                name: String::new(),
                utilization: load,
                memory_used: 0,
                memory_total: 0,
            });
            s
        };
        let mut e = Rules::default();
        assert_eq!(e.evaluate(Timestamp(0), &rules, &sample(0.0)), [], "an unread value raises nothing");
        assert_eq!(e.evaluate(Timestamp(1), &rules, &gpu(5.0))[0].title, "Rule load is under its limit");
        for t in 2..4 {
            let out = e.evaluate(Timestamp(t), &rules, &sample(0.0));
            assert_eq!((out.len(), out[0].condition, out[0].value), (1, Condition::NotKnown, None));
        }
        assert_eq!(e.evaluate(Timestamp(5), &rules, &gpu(6.0))[0].condition, Condition::Holds);
        assert_eq!(e.evaluate(Timestamp(6), &rules, &gpu(60.0))[0].condition, Condition::Over);
    }

    /// Without this the alarm would stay open for ever when its condition ended while Dyno didn't run.
    #[test]
    fn an_alarm_of_an_earlier_run_can_still_return() {
        use crate::alarms::{AlarmConfig, AlarmEngine};
        let rules = [rule("a", CustomMetric::CpuTotal, CustomOp::Above, 90.0, 0)];
        let mut engine = AlarmEngine::new(AlarmConfig::default(), crate::time::FixedZone::shared(0));
        for o in Rules::default().evaluate(Timestamp(0), &rules, &sample(95.0)) {
            engine.apply(o.into_event(Timestamp(0)));
        }
        let mut again = |t, cpu| {
            let open = raised(engine.alarms().iter());
            let out = CustomEvaluator::new().evaluate(Timestamp(t), &rules, &sample(cpu), &open);
            for o in out.clone() {
                engine.apply(o.into_event(Timestamp(t)));
            }
            out
        };
        assert_eq!(again(1, 5.0)[0].condition, Condition::Over);
        assert_eq!(again(2, 5.0), []);
    }

    /// A raised alarm waits no second time: not after a value that could not be read, and not after a restart.
    #[test]
    fn a_raised_rule_over_its_limit_holds_without_waiting_again() {
        let rules = [rule("hot-cpu", CustomMetric::CpuTotal, CustomOp::Above, 90.0, 10)];
        let mut e = Rules::default();
        e.evaluate(Timestamp(0), &rules, &sample(95.0));
        assert_eq!(e.evaluate(Timestamp(10_000), &rules, &sample(95.0)).len(), 1);
        assert_eq!(e.not_measured(&rules)[0].condition, Condition::NotKnown);
        let next = &e.evaluate(Timestamp(11_000), &rules, &sample(97.0))[0];
        assert_eq!((next.condition, next.value), (Condition::Holds, Some(97.0)));
    }

    /// No swap and no battery were read: they are none. That ends an alarm and raises none.
    #[test]
    fn what_this_computer_does_not_have_ends_the_alarm() {
        let rules = [
            rule("swap", CustomMetric::Swap, CustomOp::Above, 80.0, 0),
            rule("battery", CustomMetric::Battery, CustomOp::Below, 20.0, 0),
        ];
        let of = |swap, battery: Reading<Option<u32>>| {
            let mut s = sample(0.0);
            (s.memory.swap_used, s.memory.swap_total) = (swap, swap);
            s.battery = match battery {
                Reading::Available(charge) => Reading::Available(charge.map(|charge| crate::metrics::BatterySample {
                    charge: charge as f32,
                    source: crate::metrics::PowerSource::Battery,
                    health: 100.0,
                    cycles: None,
                    seconds_to_empty: None,
                    missing: None,
                })),
                Reading::Unavailable(why) => Reading::Unavailable(why),
            };
            s
        };
        let mut e = Rules::default();
        assert_eq!(e.evaluate(Timestamp(0), &rules, &of(0, Reading::Available(None))), []);
        let both = e.evaluate(Timestamp(1), &rules, &of(9, Reading::Available(Some(5))));
        assert_eq!(both.len(), 2);
        let unread = &e.evaluate(Timestamp(2), &rules, &of(9, Reading::unavailable("no answer")))[1];
        assert_eq!(unread.condition, Condition::NotKnown, "not read is not none");
        let mut half = of(9, Reading::Available(Some(5)));
        if let Reading::Available(Some(battery)) = &mut half.battery {
            battery.missing = Some("1 of 2 could not be read".into());
        }
        let half = &e.evaluate(Timestamp(2), &rules, &half)[1];
        assert_eq!(half.condition, Condition::NotKnown, "one of two batteries is not the charge");
        let out = e.evaluate(Timestamp(3), &rules, &of(0, Reading::Available(None)));
        assert_eq!(
            out.iter().map(|o| o.condition).collect::<Vec<_>>(),
            [Condition::Over, Condition::Over]
        );
    }

    #[test]
    fn below_rules_unreported_metrics_and_zero_wait() {
        let rules = [
            rule("low-mem", CustomMetric::MemoryUsed, CustomOp::Below, 95.0, 0),
            rule("gpu", CustomMetric::GpuLoad, CustomOp::Above, 1.0, 0),
            rule("pressure", CustomMetric::MemoryPressure, CustomOp::Above, 40.0, 0),
            rule("swap", CustomMetric::Swap, CustomOp::Above, 0.0, 0),
        ];
        let out = Rules::default().evaluate(Timestamp(0), &rules, &sample(1.0));
        let names: Vec<_> = out.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["low-mem", "pressure"],
            "no GPU reading and no swap size: those never raise"
        );
        let titles: Vec<_> = out.iter().map(|o| o.title.as_str()).collect();
        assert_eq!(titles, ["Rule low-mem is under its limit", "Rule pressure is over its limit"]);
    }

    #[test]
    fn switching_a_raised_rule_off_or_deleting_it_returns_its_alarm() {
        let mut rules = vec![rule("a", CustomMetric::CpuTotal, CustomOp::Above, 1.0, 0)];
        let mut e = Rules::default();
        assert_eq!(e.evaluate(Timestamp(0), &rules, &sample(50.0)).len(), 1);
        rules[0].enabled = false;
        let out = e.evaluate(Timestamp(1_000), &rules, &sample(50.0));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].condition, Condition::Over);
        assert!(e.evaluate(Timestamp(2_000), &[], &sample(50.0)).is_empty());
        rules[0].enabled = true;
        e.evaluate(Timestamp(3_000), &rules, &sample(50.0));
        let out = e.evaluate(Timestamp(4_000), &[], &sample(50.0));
        assert_eq!(out[0].condition, Condition::Over, "a deleted rule's alarm returns");
    }

    #[test]
    fn rules_are_normalised() {
        let mut long = rule("ok", CustomMetric::Battery, CustomOp::Below, 20.0, 99_999);
        long.name = format!("  {}  ", "n".repeat(200));
        let mut rules = vec![
            long,
            rule("ok", CustomMetric::Battery, CustomOp::Below, 5.0, 0),
            rule("bad id!", CustomMetric::Battery, CustomOp::Below, 5.0, 0),
            rule("nan", CustomMetric::Battery, CustomOp::Below, f64::NAN, 0),
            rule("", CustomMetric::Battery, CustomOp::Below, 5.0, 0),
        ];
        rules.push(CustomAlertRule {
            name: "  ".into(),
            ..rule("blank", CustomMetric::CpuTotal, CustomOp::Above, 1.0, 0)
        });
        let n = normalise_rules(rules);
        assert_eq!(n.len(), 1);
        assert_eq!((n[0].for_secs, n[0].name.chars().count()), (MAX_FOR_SECS, MAX_NAME));
        let many: Vec<_> = (0..80)
            .map(|i| rule(&format!("r{i}"), CustomMetric::CpuTotal, CustomOp::Above, 1.0, 0))
            .collect();
        assert_eq!(normalise_rules(many).len(), MAX_RULES);
    }

    #[test]
    fn serde_names_match_the_ui() {
        let r = rule("x", CustomMetric::GpuLoad, CustomOp::Below, 1.0, 5);
        let j = serde_json::to_value(&r).unwrap();
        assert_eq!(j["metric"], "gpuLoad");
        assert_eq!(j["op"], "below");
        assert_eq!(j["forSecs"], 5);
        assert_eq!(serde_json::from_value::<CustomAlertRule>(j).unwrap(), r);
    }
}
