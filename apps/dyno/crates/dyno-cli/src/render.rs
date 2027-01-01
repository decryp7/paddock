//! Output. `--json` prints data (stable, camelCase, the same shapes as the app's contract); the human form is a few
//! aligned lines. Neither includes command lines or file contents: names of programs, numbers and counter paths only.

use crate::args::TopBy;
use crate::connection::AgentInfo;
use dyno_core::alarms::{AlarmList, AlarmState};
use dyno_core::counters::{CounterHit, CounterObject, CounterObjectList, CounterReading, CounterUnit};
use dyno_core::diagnosis::Diagnosis;
use dyno_core::grouping::AppGroup;
use dyno_core::health::Severity;
use dyno_core::metrics::{MemoryPressure, Reading};
use dyno_core::protocol::LiveUpdate;
use dyno_core::time::{Timestamp, SECOND};
use dyno_core::units::{bytes, duration, storage};
use serde::Serialize;

/// Pretty JSON for any serialisable value (the structures here cannot fail to serialise; a failure prints `null`).
pub fn json<T: Serialize>(v: &T) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| "null".into())
}

/// `status --json`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusJson {
    /// The agent.
    pub agent: AgentJson,
    /// CPU load, percent of the machine.
    pub cpu_percent: f32,
    /// Memory in use, bytes.
    pub memory_used_bytes: u64,
    /// Installed memory, bytes.
    pub memory_total_bytes: u64,
    /// The OS's memory pressure, when it says.
    pub memory_pressure: Option<MemoryPressure>,
    /// Volumes.
    pub disks: Vec<DiskJson>,
    /// Network, bytes per second.
    pub network_down_bps: Option<f64>,
    /// Network, bytes per second.
    pub network_up_bps: Option<f64>,
    /// Seconds since boot. `None`: the system did not say it.
    pub uptime_secs: Option<u64>,
    /// Dyno's own cost.
    pub dyno_cpu_percent: Option<f32>,
}

/// The agent in `status --json`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentJson {
    /// Process id.
    pub pid: u32,
    /// Build.
    pub version: String,
    /// Protocol version.
    pub protocol: u32,
}

/// A volume in `status --json`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskJson {
    /// Display name.
    pub name: String,
    /// Free bytes.
    pub free_bytes: u64,
    /// Capacity.
    pub total_bytes: u64,
}

/// An app in `top --json`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopJson {
    /// Friendly name.
    pub name: String,
    /// How many processes.
    pub processes: usize,
    /// CPU, percent of the machine.
    pub cpu_percent: f32,
    /// Resident memory, bytes.
    pub memory_bytes: u64,
    /// Disk throughput, bytes per second.
    pub disk_bps: f64,
}

/// The status as data.
pub fn status_data(u: &LiveUpdate, agent: &AgentInfo) -> StatusJson {
    let s = &u.system;
    StatusJson {
        agent: AgentJson {
            pid: agent.pid,
            version: agent.version.clone(),
            protocol: agent.protocol,
        },
        cpu_percent: s.cpu.total,
        memory_used_bytes: s.memory.used,
        memory_total_bytes: s.memory.total,
        memory_pressure: s.memory.pressure.value().copied(),
        disks: s
            .disks
            .iter()
            .map(|d| DiskJson {
                name: d.name.clone(),
                free_bytes: d.free,
                total_bytes: d.total,
            })
            .collect(),
        network_down_bps: s.network_totals().value().map(|(down, _)| *down),
        network_up_bps: s.network_totals().value().map(|(_, up)| *up),
        uptime_secs: s.uptime_secs.value().copied(),
        dyno_cpu_percent: u.overhead.agent_cpu(),
    }
}

fn rate(bps: f64) -> String {
    format!("{}/s", bytes(bps.max(0.0) as u64))
}

fn pct(part: u64, whole: u64) -> String {
    if whole == 0 {
        "0%".into()
    } else {
        format!("{:.0}%", part as f64 * 100.0 / whole as f64)
    }
}

/// The status as lines.
pub fn status_text(u: &LiveUpdate, agent: &AgentInfo) -> String {
    let s = &u.system;
    let mut out = format!("Dyno {} (agent {}, protocol {})\n", agent.version, agent.pid, agent.protocol);
    out += &format!("CPU       {:.0}%\n", s.cpu.total);
    let pressure = match &s.memory.pressure {
        Reading::Available(MemoryPressure::Normal) => ", pressure normal",
        Reading::Available(MemoryPressure::Elevated) => ", pressure elevated",
        Reading::Available(MemoryPressure::Critical) => ", pressure critical",
        Reading::Unavailable(_) => "",
    };
    out += &format!(
        "Memory    {} of {} ({}){}\n",
        bytes(s.memory.used),
        bytes(s.memory.total),
        pct(s.memory.used, s.memory.total),
        pressure
    );
    if s.memory.swap_total > 0 {
        out += &format!("Swap      {} of {}\n", bytes(s.memory.swap_used), bytes(s.memory.swap_total));
    }
    for d in &s.disks {
        out += &format!("Disk      {}: {} free of {}\n", d.name, storage(d.free), storage(d.total));
    }
    out += &match s.network_totals() {
        Reading::Available((down, up)) => format!("Network   down {}, up {}\n", rate(down), rate(up)),
        Reading::Unavailable(why) => format!("Network   not known: {why}\n"),
    };
    if let Ok(b) = s.battery() {
        let missing = b.missing.as_ref().map(|why| format!(" ({why})")).unwrap_or_default();
        out += &format!("Battery   {:.0}%{missing}\n", b.charge);
    }
    out += &match &s.uptime_secs {
        Reading::Available(secs) => format!("Uptime    {}\n", duration(*secs)),
        Reading::Unavailable(why) => format!("Uptime    not known: {why}\n"),
    };
    let cpu = u.overhead.agent_cpu();
    let cpu = cpu.map_or_else(|| "CPU not known".into(), |cpu| format!("{cpu:.1}% CPU"));
    let memory = u.overhead.agent_memory().map_or_else(|| "memory not known".into(), bytes);
    out += &format!("Dyno      {cpu}, {memory}\n");
    out
}

/// The busiest apps, sorted and cut to `count`.
pub fn top_rows(u: &LiveUpdate, by: TopBy, count: usize) -> Vec<TopJson> {
    let list: &[AppGroup] = match by {
        TopBy::Cpu => &u.top_cpu,
        TopBy::Memory => &u.top_memory,
    };
    list.iter()
        .take(count)
        .map(|g| TopJson {
            name: g.name.clone(),
            processes: g.pids.len(),
            cpu_percent: g.cpu_read(),
            memory_bytes: g.memory_read(),
            disk_bps: g.disk_read(),
        })
        .collect()
}

/// A table of the busiest apps.
pub fn top_text(rows: &[TopJson]) -> String {
    if rows.is_empty() {
        return "Nothing is using noticeable resources right now.\n".into();
    }
    let w = rows.iter().map(|r| r.name.chars().count()).max().unwrap_or(4).clamp(4, 40);
    let mut out = format!("{:<w$}  {:>6}  {:>10}  {:>4}\n", "App", "CPU", "Memory", "Procs");
    for r in rows {
        let name: String = r.name.chars().take(w).collect();
        out += &format!(
            "{name:<w$}  {:>5.1}%  {:>10}  {:>4}\n",
            r.cpu_percent,
            bytes(r.memory_bytes),
            r.processes
        );
    }
    out
}

/// The diagnosis in words.
pub fn why_slow_text(d: &Diagnosis) -> String {
    let mut out = format!("{}\n", d.headline);
    for c in &d.causes {
        out += &format!("\n{} ({:.0}% sure)\n  {}\n", c.title, c.confidence * 100.0, c.explanation);
        if !c.involved.is_empty() {
            let who: Vec<String> = c.involved.iter().map(|i| format!("{} ({})", i.name, i.share)).collect();
            out += &format!("  Mostly: {}\n", who.join(", "));
        }
        for h in &c.hints {
            out += &format!("  You could: {}\n", h.text);
        }
    }
    out
}

fn severity(s: Severity) -> &'static str {
    match s {
        Severity::Info => "info",
        Severity::Warning => "warning",
        Severity::Critical => "critical",
    }
}

/// Alarms as a list.
pub fn alarms_text(list: &AlarmList) -> String {
    if list.alarms.is_empty() {
        return "No alarms need attention.\n".into();
    }
    let mut out = String::new();
    for a in &list.alarms {
        let state = match a.state {
            AlarmState::Active => "active",
            AlarmState::Acknowledged => "acknowledged",
            AlarmState::Cleared => "cleared",
            AlarmState::ClearedUnacknowledged => "cleared, not acknowledged",
        };
        let known = a.not_known_since.map_or("", |_| "; not known whether it still is");
        out += &format!("#{:<5} {:<9} {} ({state}{known})\n", a.id, severity(a.severity), a.title);
    }
    for why in &list.not_read {
        out += &format!("{why}\n");
    }
    out
}

fn unit(u: CounterUnit) -> &'static str {
    match u {
        CounterUnit::Percent => "%",
        CounterUnit::Bytes => "B",
        CounterUnit::BytesPerSec => "B/s",
        CounterUnit::PerSec => "/s",
        CounterUnit::Milliseconds => "ms",
        CounterUnit::Seconds => "s",
        CounterUnit::Count | CounterUnit::Number => "",
    }
}

/// The counter objects.
pub fn objects_text(l: &CounterObjectList) -> String {
    let w = l.objects.iter().map(|o| o.name.chars().count()).max().unwrap_or(6).clamp(6, 50);
    let mut out = format!("{:<w$}  {:>8}  {:>9}\n", "Object", "Counters", "Instances");
    for o in &l.objects {
        out += &format!("{:<w$}  {:>8}  {:>9}\n", o.name, o.counters, o.instances_total);
    }
    if l.truncated {
        out += "(The list was cut to keep it small; search by name to find the rest.)\n";
    }
    out
}

/// "(Dyno read this 12m ago.)"; nothing for a list of the last minute.
pub fn read_ago(at: Timestamp, now: Timestamp) -> String {
    let secs = now.since(at) / SECOND;
    if secs < 60 {
        return String::new();
    }
    format!("(Dyno read this {} ago.)\n", duration(secs.unsigned_abs()))
}

/// One object's counters and instances.
pub fn object_text(o: &CounterObject) -> String {
    let mut out = format!("{}\n", o.name);
    for c in &o.counters {
        let u = unit(c.unit);
        out += &format!("  \\{}\\{}  [{}]\n", o.name, c.name, if u.is_empty() { "number" } else { u });
    }
    if !o.instances.is_empty() {
        out += &format!("Instances ({}): {}\n", o.instances_total, o.instances.join(", "));
    }
    out
}

/// Search results.
pub fn hits_text(h: &[CounterHit]) -> String {
    if h.is_empty() {
        return "No counter matches those words.\n".into();
    }
    h.iter().map(|x| format!("{}\n", x.path)).collect()
}

/// Counter readings.
pub fn values_text(v: &[CounterReading]) -> String {
    v.iter()
        .map(|r| match &r.value {
            Reading::Available(x) => format!(
                "{}  {}{}{}\n",
                r.path,
                trim_number(*x),
                if unit(r.unit).is_empty() { "" } else { " " },
                unit(r.unit)
            ),
            Reading::Unavailable(why) => format!("{}  not available: {why}\n", r.path),
        })
        .collect()
}

fn trim_number(x: f64) -> String {
    if x.abs() >= 100.0 || x.fract() == 0.0 {
        format!("{x:.0}")
    } else {
        format!("{x:.2}")
    }
}

/// The keep-awake state in words (the CLI's `dyno awake`).
pub fn awake_text(v: &dyno_core::power::PowerView) -> String {
    use dyno_core::power::awake::{AwakeScope, AwakeUntil, AwakeView};
    let display = |s: AwakeScope| {
        if s == AwakeScope::SystemAndDisplay {
            ", display kept on"
        } else {
            ""
        }
    };
    let until = |u: &AwakeUntil| match u {
        AwakeUntil::Indefinite => "until `dyno awake off`".to_string(),
        AwakeUntil::For { minutes } => format!("for {minutes} min"),
        AwakeUntil::At { minute_of_day } => format!("until {:02}:{:02}", minute_of_day / 60, minute_of_day % 60),
        AwakeUntil::WhileProcess { .. } => "while the program you chose runs".to_string(),
        AwakeUntil::WhileBusy { .. } => "while the computer is busy".to_string(),
    };
    let mut text = match &v.awake {
        AwakeView::Off => "Not keeping the computer awake.\n".to_string(),
        AwakeView::Holding { spec, os_ref, .. } => format!(
            "Keeping the computer awake {}{} ({os_ref}).\n",
            until(&spec.until),
            display(spec.scope)
        ),
        AwakeView::Waiting { why, .. } => format!("Keep awake is paused: {why}. It is taken again when the computer wakes.\n"),
        AwakeView::Ended { why, .. } => format!("Keep awake ended: {why}. Turn it on again with: dyno awake on\n"),
    };
    if let dyno_core::power::Capability::CantTell { reason } = &v.caps.keep_awake {
        text.push_str(&format!("Keep awake is not available here: {reason}.\n"));
    }
    text
}

/// The idle and timed rules' state in words (the CLI's `dyno idle`).
pub fn idle_text(v: &dyno_core::power::idle::IdleView) -> String {
    use dyno_core::power::idle::{Cause, IdleView};
    match v {
        IdleView::Disabled => "Sleep and shut down rules are off.\n".to_string(),
        IdleView::Unavailable { reason } => format!("The idle rule cannot work here: {reason}\n"),
        IdleView::Watching {
            idle_secs,
            blockers,
            snoozed_until,
        } => {
            let mut t = format!("Watching: idle for {idle_secs} s.\n");
            if snoozed_until.is_some() {
                t.push_str("Snoozed for now.\n");
            }
            for b in blockers {
                t.push_str(&format!("Waiting because {}.\n", b.reason));
            }
            t
        }
        IdleView::Countdown { action, cause, .. } => format!(
            "Counting down to {} ({}). Stop it with: dyno idle cancel\n",
            action.verb(),
            if *cause == Cause::Timed {
                "a timed action"
            } else {
                "the computer is idle"
            }
        ),
        IdleView::Acting { action, .. } => format!("Asked the system to {}; waiting for it.\n", action.verb()),
        IdleView::Stopped { why } => format!("{}. It will not try again until the computer is used.\n", why.trim_end_matches('.')),
    }
}

/// `idle --json`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RulesJson<'a> {
    /// The rule for a computer that nobody uses, and the countdown that runs.
    pub idle: &'a dyno_core::power::idle::IdleView,
    /// The actions at a time of day.
    pub timed: &'a dyno_core::power::timed::TimedView,
}

/// `idle`: the actions at a time of day, those with something to say.
pub fn timed_text(v: &dyno_core::power::timed::TimedView, now: dyno_core::time::Timestamp) -> String {
    let until = |at: dyno_core::time::Timestamp| duration(u64::try_from(at.since(now) / 1000).unwrap_or(0));
    let name = |action: dyno_core::power::idle::IdleAction| action.verb();
    let mut t = String::new();
    if let Some(s) = &v.snoozed {
        let (what, rest) = (name(s.action), until(s.until));
        t.push_str(&format!(
            "Snoozed: {what}. The warning comes back in {rest}. Stop it with: dyno idle cancel\n"
        ));
    }
    if let Some(w) = &v.waiting {
        t.push_str(&format!(
            "Not begun: {}. {} Dyno tries for {} more.\n",
            name(w.action),
            w.why,
            until(w.until)
        ));
    }
    for e in &v.entries {
        if let Some(at) = e.next_at {
            t.push_str(&format!("{}: next in {}.\n", e.title(), until(at)));
        }
        if let Some(run) = e.last_run.as_ref().filter(|run| run.end.is_news()) {
            t.push_str(&format!("{} was not carried out the last time. {}\n", e.title(), run.words));
        }
    }
    if let Some(run) = &v.idle_missed {
        t.push_str(&format!("The idle rule did not act the last time. {}\n", run.words));
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::counters::{CounterInfo, CounterKind, CounterObjectSummary};
    use dyno_core::protocol::Overhead;
    use dyno_platform::fake::quiet_sample as sample;

    #[test]
    fn a_kept_list_says_how_old_it_is() {
        let ago = |secs: i64| read_ago(Timestamp(10_000_000), Timestamp(10_000_000 + secs * SECOND));
        assert_eq!((ago(0), ago(59)), (String::new(), String::new()));
        assert_eq!(ago(12 * 60), "(Dyno read this 12m ago.)\n");
        assert_eq!(ago(-5), "", "the clock was set back");
    }

    fn live() -> LiveUpdate {
        let mut system = sample(dyno_core::time::Timestamp(1));
        system.cpu.total = 34.4;
        system.memory.total = 8 << 30;
        system.memory.used = 2 << 30;
        LiveUpdate {
            system,
            pressure: MemoryPressure::Normal,
            top_cpu: vec![AppGroup {
                id: "a".into(),
                name: "Compiler".into(),
                exe: None,
                pids: vec![1, 2],
                started: None,
                cpu: dyno_core::process::Measured::Value(40.0),
                memory: dyno_core::process::Measured::Value(1 << 30),
                disk_bps: dyno_core::process::Measured::Value(0.0),
                partial: false,
            }],
            top_memory: vec![],
            overhead: Overhead::default(),
            processes: None,
            groups: None,
            other_users: None,
            via: Default::default(),
        }
    }

    fn info() -> AgentInfo {
        AgentInfo {
            pid: 42,
            version: "0.1.0".into(),
            protocol: 1,
        }
    }

    #[test]
    fn status_in_words_and_as_stable_json() {
        let text = status_text(&live(), &info());
        assert!(text.contains("CPU       34%"));
        assert!(text.contains("Memory    2.0 GB of 8.0 GB (25%)"));
        let j: serde_json::Value = serde_json::from_str(&json(&status_data(&live(), &info()))).unwrap();
        assert_eq!(j["agent"]["pid"], 42);
        assert_eq!(j["memoryTotalBytes"], 8u64 << 30);
        assert!(j["cpuPercent"].is_number() && j["disks"].is_array());
        assert!(text.contains("Uptime    1m\n") && j["uptimeSecs"] == 60, "{text}");
    }

    #[test]
    fn an_uptime_that_nobody_knows_is_no_number() {
        let mut live = live();
        live.system.uptime_secs = Reading::unavailable("no answer");
        assert!(status_text(&live, &info()).contains("Uptime    not known: no answer\n"));
        let j: serde_json::Value = serde_json::from_str(&json(&status_data(&live, &info()))).unwrap();
        assert_eq!(j.get("uptimeSecs"), Some(&serde_json::Value::Null));
    }

    #[test]
    fn top_sorts_by_the_chosen_key_and_cuts() {
        let rows = top_rows(&live(), TopBy::Cpu, 5);
        assert_eq!((rows[0].name.as_str(), rows[0].processes), ("Compiler", 2));
        assert!(top_rows(&live(), TopBy::Memory, 5).is_empty());
        assert!(top_text(&rows).contains("Compiler"));
        assert!(top_text(&[]).contains("Nothing"));
        assert_eq!(top_rows(&live(), TopBy::Cpu, 0).len(), 0);
    }

    #[test]
    fn alarms_and_counters_read_as_lines() {
        assert!(alarms_text(&AlarmList::default()).contains("No alarms"));
        let mut e = dyno_core::alarms::AlarmEngine::new(Default::default(), dyno_core::time::FixedZone::shared(0));
        let seen = |condition| {
            let o = dyno_core::alarms::feed::from_threshold("busy", condition);
            o.into_event(Timestamp(1))
        };
        e.apply(seen(dyno_core::alarms::feed::Condition::Holds));
        e.apply(seen(dyno_core::alarms::feed::Condition::NotKnown));
        let partly = alarms_text(&AlarmList {
            alarms: e.alarms(),
            not_read: vec!["Damaged: 1.".into()],
            tries_again: false,
        });
        assert!(
            partly.contains("(active; not known whether it still is)") && partly.ends_with("Damaged: 1.\n"),
            "{partly}"
        );
        let objects = CounterObjectList {
            objects: vec![CounterObjectSummary {
                name: "Memory".into(),
                counters: 4,
                instances_total: 0,
            }],
            truncated: true,
        };
        let t = objects_text(&objects);
        assert!(t.contains("Memory") && t.contains("cut"));
        let o = CounterObject {
            name: "Disk".into(),
            counters: vec![CounterInfo {
                name: "Reads".into(),
                unit: CounterUnit::PerSec,
                kind: CounterKind::Cumulative,
                help: None,
            }],
            instances: vec!["sda".into()],
            instances_total: 1,
        };
        let t = object_text(&o);
        assert!(t.contains("\\Disk\\Reads") && t.contains("sda"));
        assert!(hits_text(&[]).contains("No counter"));
        let vals = values_text(&[
            CounterReading::new("\\M\\F".into(), CounterUnit::Bytes, Reading::Available(1234.5)),
            CounterReading::new("\\M\\G".into(), CounterUnit::Percent, Reading::Unavailable("gone".into())),
            CounterReading::new("\\M\\H".into(), CounterUnit::Count, Reading::Available(0.5)),
        ]);
        assert!(vals.contains("\\M\\F  1234 B"));
        assert!(vals.contains("not available: gone"));
        assert!(vals.contains("\\M\\H  0.50"));
    }

    #[test]
    fn a_stopped_idle_rule_reads_with_one_full_stop() {
        use dyno_core::power::idle::IdleView;
        let t = idle_text(&IdleView::Stopped {
            why: "Windows did not go to sleep.".into(),
        });
        assert_eq!(
            t,
            "Windows did not go to sleep. It will not try again until the computer is used.\n"
        );
        let t = idle_text(&IdleView::Stopped {
            why: "Shutdown did not happen: an app may be asking you to save".into(),
        });
        assert!(t.starts_with("Shutdown did not happen: an app may be asking you to save. It will not"));
    }

    #[test]
    fn a_timed_action_says_what_becomes_of_it() {
        use dyno_core::power::idle::IdleAction;
        use dyno_core::power::timed::{Repeat, TimedAction, TimedEnd, TimedRun, TimedSnooze, TimedView, TimedWait};
        use dyno_core::time::{Timestamp, HOUR, MINUTE};
        let now = Timestamp(1_700_000_000_000);
        assert_eq!(timed_text(&TimedView::default(), now), "");
        let not_seen = TimedRun {
            at: now,
            end: TimedEnd::NotShown,
            words: "The warning was not shown.".into(),
        };
        let view = TimedView {
            entries: vec![TimedAction {
                next_at: Some(now.plus(2 * HOUR)),
                last_run: Some(not_seen.clone()),
                ..TimedAction::new(1, IdleAction::ShutDown, 1410, Repeat::Daily)
            }],
            snoozed: Some(TimedSnooze {
                action: IdleAction::Sleep,
                until: now.plus(12 * MINUTE),
            }),
            waiting: Some(TimedWait {
                action: IdleAction::ShutDown,
                why: "The disk is full.".into(),
                until: now.plus(5 * MINUTE),
            }),
            idle_missed: Some(not_seen),
        };
        let text = timed_text(&view, now);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "Snoozed: sleep. The warning comes back in 12m. Stop it with: dyno idle cancel",
                "Not begun: shut down. The disk is full. Dyno tries for 5m more.",
                "Shut down at 23:30: next in 2h.",
                "Shut down at 23:30 was not carried out the last time. The warning was not shown.",
                "The idle rule did not act the last time. The warning was not shown.",
            ]
        );
    }
}
