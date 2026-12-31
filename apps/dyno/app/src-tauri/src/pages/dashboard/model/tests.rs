use super::super::facts::Answer;
use super::*;
use crate::testrig::{alert, live};
use dyno_core::activity::ActivityEntry;
use dyno_core::anomaly::Evidence;
use dyno_core::baseline::{BaselineMetric, Judgement};
use dyno_core::diagnosis::CauseKind;
use dyno_core::forecast::{DiskTrend, DiskTrendPoint};
use dyno_core::hardware::Confidence;
use dyno_core::health::{HealthReason, NotChecked};
use dyno_core::history::Consumer;
use dyno_core::metrics::Reading;
use dyno_core::process::{Measured, UnavailableReason};
use dyno_core::protocol::TimelineEvent;
use dyno_core::time::Timestamp;
use dyno_core::widgets::Thresholds;

/// A thousand seconds after the beginning of time.
const NOW: i64 = 1_000_000;

fn known(change: impl FnOnce(&mut LiveUpdate)) -> Known {
    let mut update = live(1.0);
    update.system.at = Timestamp(NOW);
    change(&mut update);
    let mut known = Known::default();
    known.heard(update);
    known
}

fn region() -> Region {
    Region::new("en-GB").unwrap()
}

fn stands(kind: DashboardKind, metric: Metric, known: &Known) -> Stands {
    state(&DashboardWidget::new(kind, metric), known, &region())
}

fn shown(kind: DashboardKind, known: &Known) -> Shown {
    match stands(kind, Metric::CpuTotal, known) {
        Some(WidgetState::Ready { value, .. }) => value,
        _ => panic!("{kind:?} has no value"),
    }
}

/// The words of a widget without a value.
fn words_of(state: Stands) -> (String, String) {
    match state {
        Some(WidgetState::Empty { title, detail, .. }) => (title, detail),
        Some(WidgetState::Error { title, cause, .. }) => (title, cause.unwrap_or_default()),
        _ => panic!("it has a value, or nothing is known"),
    }
}

fn came(known: &mut Known, topic: Topic, answer: Answer) {
    known.came(topic, HistoryRange::Day, Ok(answer));
}

fn plain(text: impl AsRef<str>) -> String {
    text.as_ref().replace('\u{a0}', " ")
}

#[test]
fn a_widget_without_a_reading_says_why() {
    let nothing = Known::default();
    for kind in [
        DashboardKind::Graph,
        DashboardKind::Cpu,
        DashboardKind::Health,
        DashboardKind::Events,
    ] {
        assert!(stands(kind, Metric::CpuTotal, &nothing).is_none(), "{kind:?}");
    }
    let known = known(|_| {});
    let gpu = stands(DashboardKind::Ring, Metric::GpuLoad, &known);
    let want = ("Not available on this computer", "No GPU load is reported here.");
    assert_eq!(words_of(gpu), (want.0.into(), want.1.into()));
}

#[test]
fn a_question_without_an_answer_says_so_and_asks_again() {
    let mut known = known(|_| {});
    let refused = || Err(CommandError::unavailable());
    known.came(Topic::Anomalies, HistoryRange::Day, refused());
    let state = stands(DashboardKind::Issues, Metric::CpuTotal, &known);
    let Some(WidgetState::Error {
        title, next: Some(next), ..
    }) = state
    else {
        panic!("it says what is wrong")
    };
    assert_eq!(
        (title, next.action),
        (CommandError::unavailable().message, Act::Ask(Topic::Anomalies))
    );
    // An answer from before stays, and is said to be old.
    came(&mut known, Topic::Alerts, Answer::Alerts(vec![alert("a")]));
    came(&mut known, Topic::Activities, Answer::Activities(Vec::new()));
    known.came(Topic::Alerts, HistoryRange::Day, refused());
    let state = stands(DashboardKind::Events, Metric::CpuTotal, &known);
    assert!(matches!(
        state,
        Some(WidgetState::Ready {
            stale_since: Some(NOW),
            ..
        })
    ));
}

#[test]
fn a_value_stands_with_its_unit_its_part_and_its_warning() {
    let known = known(|u| u.system.cpu.total = 91.4);
    let mut widget = DashboardWidget::new(DashboardKind::BigNumber, Metric::CpuTotal);
    let number = |widget: &DashboardWidget| match state(widget, &known, &Region::new("de-DE").unwrap()) {
        Some(WidgetState::Ready {
            value: Shown::Number(number),
            ..
        }) => number,
        _ => panic!("a number"),
    };
    widget.thresholds = Thresholds {
        warning: Some(80.0),
        critical: Some(95.0),
    };
    let one = number(&widget);
    assert_eq!((one.name.as_str(), one.text.as_str(), one.unit.as_str()), ("CPU", "91", "%"));
    assert_eq!(one.tone, Some((Tone::Warning, "Warning")));
    assert!((one.part.unwrap() - 0.914).abs() < 0.001);
    widget.thresholds.critical = Some(90.0);
    assert_eq!(number(&widget).tone, Some((Tone::Danger, "Critical")));
}

fn counter(unit: CounterUnit, value: Reading<f64>) -> CounterReading {
    CounterReading {
        path: r"\Disk(C:)\Queue".into(),
        unit,
        value,
        percent: None,
        tone: ValueTone::Ok,
    }
}

#[test]
fn a_counter_is_shown_in_its_unit_or_says_why_not() {
    let text = |unit, value| {
        let number = counted(&counter(unit, Reading::Available(value)), "x".into(), &region()).unwrap();
        plain(format!("{} {}", number.text, number.unit))
    };
    assert_eq!(text(CounterUnit::Percent, 12.5), "12.5 %");
    assert_eq!(text(CounterUnit::BytesPerSec, 1_500_000.0), "1.5 MB/s");
    assert_eq!(text(CounterUnit::Count, 3.0), "3 ");
    let why = |value| counted(&counter(CounterUnit::Count, value), "x".into(), &region()).unwrap_err();
    assert_eq!(why(Reading::unavailable("It is gone.")), "It is gone.");
    assert_eq!(why(Reading::Available(f64::NAN)), "The counter gave no number.");
    let widget = DashboardWidget::new(DashboardKind::Bars, Metric::PerfCounter(r"\Disk(C:)\Queue".into()));
    assert_eq!(title(&widget, "Bars"), "Queue (C:)");
}

#[test]
fn a_ranked_app_without_a_value_says_why() {
    let app = |name: &str, cpu| AppGroup {
        id: name.into(),
        name: name.into(),
        exe: None,
        pids: vec![1],
        cpu,
        memory: Measured::Value(3 << 30),
        disk_bps: Measured::Value(0.0),
        partial: false,
    };
    let refused = Measured::Unavailable {
        reason: UnavailableReason::NotPermitted,
    };
    let known = known(|u| u.top_cpu = vec![app("a", Measured::Value(12.0)), app("b", refused)]);
    let Shown::Apps(apps) = shown(DashboardKind::TopProcesses, &known) else {
        panic!("apps")
    };
    assert_eq!((apps[0].value, plain(&apps[0].says)), (Some(12.0), "12 %".into()));
    let why = words::why(UnavailableReason::NotPermitted);
    assert_eq!((apps[1].value, apps[1].says.as_str()), (None, why));
    let by = |metric| title(&DashboardWidget::new(DashboardKind::TopProcesses, metric), "Top processes");
    assert_eq!(by(Metric::Memory), "Top processes by memory");
    assert_eq!(by(Metric::CpuTotal), "Top processes by CPU");
}

fn reason(title: &str, impact: u32, since: Option<i64>) -> HealthReason {
    HealthReason {
        id: title.into(),
        title: title.into(),
        detail: "More.".into(),
        impact,
        severity: Severity::Warning,
        since: since.map(Timestamp),
    }
}

fn report() -> HealthReport {
    let missing = |what: &[&str], why: &str, kind| NotChecked {
        what: what.iter().map(|w| (*w).to_owned()).collect(),
        why: why.into(),
        kind,
    };
    let costs = [1, 9, 5, 7].map(|n| reason(&n.to_string(), n, None));
    HealthReport {
        at: Timestamp(NOW),
        score: 60,
        grade: Grade::Fair,
        performance_score: 88,
        capped_by: Some(Severity::Warning),
        reasons: costs.into_iter().chain([reason("alarm", 0, Some(NOW - 300_000))]).collect(),
        not_checked: vec![
            missing(&["Disk health", "Battery"], "They did not answer.", NotCheckedKind::CouldNotRead),
            missing(&["Fans"], "No.", NotCheckedKind::NotReadHere),
        ],
    }
}

fn week(score: Option<u32>, score_change: i32) -> WeeklyReport {
    WeeklyReport {
        from: Timestamp(0),
        to: Timestamp(NOW),
        score,
        score_change,
        avg_cpu: 0.0,
        peak_cpu: 0.0,
        avg_memory: 0.0,
        top_apps: Vec::new(),
        crashes: 0,
        alerts: 0,
        highlights: Vec::new(),
        score_trend: Vec::new(),
        disks: Vec::new(),
        issues: Vec::new(),
        hardware: Vec::new(),
        nothing_to_report: true,
    }
}

#[test]
fn the_health_says_what_holds_it_back_and_what_was_not_looked_at() {
    let of = |report: &HealthReport, week: Option<&WeeklyReport>| score(report, week, Timestamp(NOW), &region());
    let score = of(&report(), Some(&week(Some(70), -4)));
    assert_eq!(plain(&score.said), "Health score 60 of 100, Fair, 2 facts not checked");
    let trend = "−4 vs last week. Held at fair by an active warning alarm. Performance alone: 88.";
    assert_eq!(score.trend.as_deref(), Some(trend));
    // Each alarm first, then what costs the most.
    let titles: Vec<_> = score.reasons.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["alarm", "9", "7", "5"]);
    assert_eq!(score.reasons[0].detail, "Active alarm since 5 minutes ago. More.");
    assert_eq!(score.reasons[0].costs, None);
    assert_eq!(score.reasons[1].costs, Some(("−9".into(), "Costs 9\u{a0}points".into())));
    assert_eq!(score.gaps, [("Disk health and battery".into(), "They did not answer.".into())]);
    assert_eq!(score.cover.as_deref(), Some("Dyno does not check fans on this system."));
    // Without a score of last week there is nothing to compare with.
    let mut good = report();
    good.capped_by = None;
    good.reasons.clear();
    let score = of(&good, Some(&week(None, -4)));
    let calm = (Tone::Info, "Nothing found in what Dyno could check.");
    assert_eq!((score.trend, score.calm), (None, Some(calm)));
    good.not_checked.clear();
    assert_eq!(of(&good, None).calm, Some((Tone::Good, "Nothing needs your attention.")));
}

#[test]
fn a_diagnosis_runs_only_when_asked_for_and_keeps_its_last_answer() {
    let mut known = known(|_| {});
    let Shown::Diagnosis(None, figures) = shown(DashboardKind::Diagnosis, &known) else {
        panic!("nobody asked yet")
    };
    let figures: Vec<_> = figures.iter().map(|(name, value)| plain(format!("{name}: {value}"))).collect();
    assert_eq!(
        figures,
        ["CPU: 5 %", "Memory: 50 %", "Disk, read and write: 0 B/s", "Busiest app: –"]
    );
    let cause = |title: &str| Cause {
        kind: CauseKind::CpuHog,
        title: title.into(),
        explanation: String::new(),
        confidence: 0.8,
        evidence: vec![Evidence {
            label: "CPU".into(),
            value: "91 %".into(),
        }],
        hints: Vec::new(),
        involved: Vec::new(),
    };
    let answer = Diagnosis {
        at: Timestamp(NOW),
        window_secs: 60,
        headline: "Too busy".into(),
        causes: vec![cause("One"), cause("Two")],
    };
    came(&mut known, Topic::Diagnosis, Answer::Diagnosis(answer));
    known.soon(Topic::Diagnosis);
    assert!(known.due(std::time::Instant::now()).contains(&Topic::Diagnosis));
    let state = stands(DashboardKind::Diagnosis, Metric::CpuTotal, &known);
    let Some(WidgetState::Working {
        last: Some(Shown::Diagnosis(Some(verdict), _)),
        ..
    }) = state
    else {
        panic!("it looks again, and the last answer stays")
    };
    assert_eq!((verdict.headline.as_str(), verdict.others.len()), ("Too busy", 1));
}

#[test]
fn events_stand_with_the_newest_first() {
    let mut known = known(|_| {});
    let note = |at, title: &str| ActivityEntry {
        id: title.into(),
        at: Timestamp(at),
        kind: ActivityKind::System,
        title: title.into(),
        detail: String::new(),
    };
    came(&mut known, Topic::Activities, Answer::Activities(Vec::new()));
    let half = stands(DashboardKind::Events, Metric::CpuTotal, &known);
    assert!(half.is_none(), "the alerts are not known yet");
    came(&mut known, Topic::Alerts, Answer::Alerts(Vec::new()));
    let none = words_of(stands(DashboardKind::Events, Metric::CpuTotal, &known));
    assert_eq!(none.0, "Nothing has happened yet");
    came(
        &mut known,
        Topic::Activities,
        Answer::Activities(vec![note(5, "old"), note(9, "new")]),
    );
    let mut full = alert("full");
    (full.at, full.title) = (Timestamp(7), "full".into());
    came(&mut known, Topic::Alerts, Answer::Alerts(vec![full]));
    let Shown::Events(all, more) = shown(DashboardKind::Events, &known) else {
        panic!("events")
    };
    let titles: Vec<_> = all.iter().map(|e| e.title.as_str()).collect();
    assert_eq!((titles, more), (vec!["new", "full", "old"], false));
}

fn history(change: impl FnOnce(&mut History)) -> History {
    let mut history = History {
        range: HistoryRange::Day,
        from: Timestamp(0),
        to: Timestamp(NOW),
        resolution_ms: 1000,
        points: Vec::new(),
        events: Vec::new(),
        top_consumers: Vec::new(),
        disk_trends: Vec::new(),
        boots: Vec::new(),
        crashes: Vec::new(),
        core_points: Vec::new(),
    };
    change(&mut history);
    history
}

#[test]
fn the_history_says_what_happened_and_which_drive_fills_up() {
    let event = |kind| TimelineEvent {
        at: Timestamp(1),
        kind,
        label: String::new(),
    };
    let quiet = history(|_| {});
    assert_eq!(happened(&quiet, &region()), "No alerts, restarts or network changes in this range.");
    use TimelineEventKind as K;
    let busy = history(|h| h.events = [K::Boot, K::Alert, K::Alert].map(event).into());
    assert_eq!(plain(happened(&busy, &region())), "2 alerts and 1 restart in this range.");
    assert_eq!(words_of(trend(&quiet, 0, &region()).err().map(Into::into)).0, "No drives measured");
    let drive = |disk: &str, forecast| DiskTrend {
        disk: disk.into(),
        total: 2_000_000_000,
        points: vec![DiskTrendPoint {
            at: Timestamp(1),
            free: 500_000_000,
        }],
        forecast,
    };
    let drives = history(|h| {
        h.disk_trends = vec![drive("A", Forecast::NotFilling), drive("B", Forecast::FullInDays(11.6))];
    });
    let shown = |at| match trend(&drives, at, &region()) {
        Ok(Shown::Trend(drive)) => (drive.at, drive.forecast.clone(), drive.tone, plain(&drive.free)),
        _ => panic!("a drive"),
    };
    let free = "500 MB free of 2 GB";
    assert_eq!(shown(1), (1, "Full in about 12\u{a0}days".into(), Tone::Warning, free.into()));
    // The chosen drive was taken away.
    assert_eq!(shown(5), (0, "Not filling up".into(), Tone::Good, free.into()));
}

#[test]
fn an_answer_never_counts_for_another_range() {
    let mut known = known(|_| {});
    let one = |app: &str| {
        let consumer = Consumer {
            app: app.into(),
            cpu_avg: 2.0,
            memory_avg: 0,
        };
        Answer::History(Box::new(history(|h| h.top_consumers = vec![consumer])))
    };
    known.came(Topic::History, HistoryRange::Week, Ok(one("week")));
    assert!(stands(DashboardKind::Consumers, Metric::CpuTotal, &known).is_none());
    known.came(Topic::History, HistoryRange::Day, Ok(one("day")));
    known.chosen.range = HistoryRange::Week;
    let Shown::Consumers { apps, now: false, .. } = shown(DashboardKind::Consumers, &known) else {
        panic!("of the range")
    };
    assert_eq!(apps[0].name, "week");
    known.chosen.busiest_now = true;
    let now = shown(DashboardKind::Consumers, &known);
    assert!(matches!(now, Shown::Consumers { now: true, .. }));
}

#[test]
fn what_is_unusual_stands_with_the_strong_ones_first() {
    let item = |label: &str, subject: &str, state| BaselineItem {
        id: label.into(),
        subject: subject.into(),
        metric: BaselineMetric::Cpu,
        label: label.into(),
        current: "78 %".into(),
        judgement: Judgement {
            state,
            confidence: Confidence::High,
            phrase: "Higher than usual".into(),
            explanation: "Because.".into(),
            usual: "12 %".into(),
        },
    };
    let of = |learning, items| {
        let overview = BaselineOverview {
            at: Timestamp(NOW),
            learning,
            items,
        };
        usual(&overview, &TimeZone::UTC, &region())
    };
    let ready = || Learning::Ready { days: 14 };
    assert_eq!(of(Learning::Off, Vec::new()), None);
    let line = "Everything looks usual for this time of the week";
    let calm = of(ready(), vec![item("CPU", "System", State::Usual)]);
    assert_eq!(calm, Some(Usual::Line(line.into())));
    let items = vec![
        item("CPU", "System", State::Higher(Strength::Notable)),
        item("CPU", "Mail", State::Higher(Strength::Strong)),
    ];
    let Some(Usual::Unusual(found)) = of(ready(), items) else {
        panic!("two")
    };
    let titles: Vec<_> = found.iter().map(|u| u.title.as_str()).collect();
    assert_eq!(titles, ["Mail CPU: Higher than usual", "CPU: Higher than usual"]);
    assert_eq!(found[0].more, "78 % now, usually 12 %");
    let learning = |day| {
        let learning = Learning::Learning {
            day,
            days_needed: 14,
            since: None,
            ready_at: Some(Timestamp(NOW)),
        };
        match of(learning, Vec::new()) {
            Some(Usual::Line(line)) => line,
            _ => panic!("a line"),
        }
    };
    let begin = "Learning what is normal for this computer: ";
    assert_eq!(learning(3), format!("{begin}day 3 of 14"));
    assert!(learning(14).starts_with(&format!("{begin}day 14 of 14, ready ")));
    assert!(learning(15).starts_with(&format!("{begin}almost done, ready ")));
}
