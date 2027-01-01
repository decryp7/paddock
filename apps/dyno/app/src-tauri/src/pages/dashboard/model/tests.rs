use super::super::facts::Found;
use super::*;
use crate::data::{made, Answer, Live};
use crate::dto::CommandError;
use crate::testrig::{alert, live};
use dyno_core::activity::ActivityEntry;
use dyno_core::anomaly::Evidence;
use dyno_core::baseline::{BaselineMetric, Judgement};
use dyno_core::diagnosis::{CauseKind, Diagnosis};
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
    known.now.came(made::answer(1, Ok(update)));
    known.heard(&made::standing(1));
    known
}

fn region() -> Region {
    Region::new("en-GB").unwrap()
}

fn at(widget: &DashboardWidget, known: &Known, standing: &Standing) -> Stands {
    state(widget, known, standing, &TimeZone::UTC, &region())
}

fn stands(kind: DashboardKind, metric: Metric, known: &Known) -> Stands {
    at(&DashboardWidget::new(kind, metric), known, &made::standing(1))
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

fn came(known: &mut Known, topic: Topic, answer: Found) {
    known.came(topic, HistoryRange::Day, made::answer(1, Ok(answer)));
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
    let refused = || made::answer(1, Err(CommandError::internal("No answer.")));
    known.came(Topic::Anomalies, HistoryRange::Day, refused());
    let state = stands(DashboardKind::Issues, Metric::CpuTotal, &known);
    let Some(WidgetState::Error {
        title, next: Some(next), ..
    }) = state
    else {
        panic!("it says what is wrong")
    };
    assert_eq!((title, next.action), ("No answer.".into(), Act::Ask(&[Topic::Anomalies])));
    // An answer from before stays, and is said to be old.
    came(&mut known, Topic::Alerts, Found::Alerts(vec![alert("a")]));
    came(&mut known, Topic::Activities, Found::Activities(Vec::new()));
    known.came(Topic::Alerts, HistoryRange::Day, refused());
    let state = stands(DashboardKind::Events, Metric::CpuTotal, &known);
    assert!(matches!(
        state,
        Some(WidgetState::Ready {
            value: Shown::Old(..),
            stale_since: Some(_),
            ..
        })
    ));
}

/// Health and a check have an answer of their own, so each says itself why there is none.
#[test]
fn a_health_or_a_check_without_an_answer_says_why() {
    for (kind, topic) in [(DashboardKind::Health, Topic::Health), (DashboardKind::Diagnosis, Topic::Diagnosis)] {
        let mut known = known(|_| {});
        known.came(topic, HistoryRange::Day, made::answer(1, Err(CommandError::internal("No answer."))));
        let state = stands(kind, Metric::CpuTotal, &known);
        let Some(WidgetState::Error {
            title, next: Some(next), ..
        }) = state
        else {
            panic!("{topic:?} says what is wrong")
        };
        assert_eq!(title, "No answer.");
        assert!(matches!(next.action, Act::Ask(topics) if topics.contains(&topic)), "{topic:?}");
    }
}

/// The traffic of a network can be any number, so its line has no fixed top.
#[test]
fn only_a_percentage_is_held_to_a_hundred() {
    let held = |metric| matches!(scale(&metric, None), Scale::Zero(Some(top)) if top == 100.0);
    assert_eq!(
        [Metric::CpuTotal, Metric::CpuPerCore, Metric::NetworkDown, Metric::NetworkBoth].map(held),
        [true, true, false, false]
    );
    let counter = |unit| scale(&Metric::PerfCounter("x".into()), Some(unit));
    assert!(matches!(counter(CounterUnit::Percent), Scale::Zero(Some(_))));
    assert!(matches!(counter(CounterUnit::Count), Scale::Zero(None)));
}

#[test]
fn a_value_stands_with_its_unit_its_part_and_its_warning() {
    let known = known(|u| u.system.cpu.total = 91.4);
    let mut widget = DashboardWidget::new(DashboardKind::BigNumber, Metric::CpuTotal);
    let number = |widget: &DashboardWidget| match state(widget, &known, &made::standing(1), &TimeZone::UTC, &Region::new("de-DE").unwrap())
    {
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
    let full = CounterReading {
        percent: Some(92.0),
        tone: ValueTone::Bad,
        ..counter(CounterUnit::Percent, Reading::Available(92.0))
    };
    let number = counted(&full, "x".into(), &region()).unwrap();
    assert!((number.part.unwrap() - 0.92).abs() < 0.001);
    assert_eq!(number.tone, Some((Tone::Danger, "Critical")));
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
        started: None,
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
        facts_at: Timestamp(NOW),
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

fn week(score_change: Reading<i32>) -> WeeklyReport {
    WeeklyReport {
        from: Timestamp(0),
        to: Timestamp(NOW),
        score: Reading::Available(70),
        score_change,
        load: Reading::unavailable("Nothing was measured."),
        top_apps: Vec::new(),
        apps_left_out: None,
        crashes: Reading::Available(dyno_core::issues::Counted::all(0)),
        alarms: Reading::Available(dyno_core::issues::Counted::all(0)),
        highlights: Vec::new(),
        score_trend: Vec::new(),
        disks: Vec::new(),
        newest_alarms: Vec::new(),
        hardware: Vec::new(),
        nothing_to_report: true,
    }
}

#[test]
fn the_health_says_what_holds_it_back_and_what_was_not_looked_at() {
    let of = |report: &HealthReport, week: Option<&WeeklyReport>| {
        let week = week.map_or(Shows::Unasked, Shows::Now);
        score(report, week, Timestamp(NOW), &region(), 3)
    };
    // The week was read when the number was 70, which was 6 more than the week before. Since then an alarm took it to 60.
    let score = of(&report(), Some(&week(Reading::Available(6))));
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
    // Without a score of last week nobody knows the change. 1.1.0 wrote ±0.
    let mut good = report();
    good.capped_by = None;
    good.reasons.clear();
    let score = of(&good, Some(&week(Reading::unavailable("No score."))));
    let calm = (Tone::Info, "Nothing found in what Dyno could check.");
    let trend = "The change since last week is not known: No score";
    assert_eq!((score.trend.as_deref(), score.calm), (Some(trend), Some(calm)));
    // What Dyno never checks here takes nothing from the good words, and is said below them.
    good.not_checked.retain(|n| n.kind == NotCheckedKind::NotReadHere);
    let score = of(&good, None);
    assert_eq!(score.calm, Some((Tone::Good, "Nothing needs your attention.")));
    assert_eq!(score.cover.as_deref(), Some("Dyno does not check fans on this system."));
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
    came(&mut known, Topic::Diagnosis, Found::Diagnosis(answer));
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
    came(&mut known, Topic::Activities, Found::Activities(Vec::new()));
    known.sees([DashboardWidget::new(DashboardKind::Events, Metric::CpuTotal)].iter());
    known.due(std::time::Instant::now());
    let half = stands(DashboardKind::Events, Metric::CpuTotal, &known);
    assert!(half.is_none(), "the alerts are not known yet");
    came(&mut known, Topic::Alerts, Found::Alerts(Vec::new()));
    assert!(
        stands(DashboardKind::Events, Metric::CpuTotal, &known).is_none(),
        "the events are asked for again"
    );
    came(&mut known, Topic::Activities, Found::Activities(Vec::new()));
    let none = words_of(stands(DashboardKind::Events, Metric::CpuTotal, &known));
    assert_eq!(none.0, "Nothing has happened yet");
    came(
        &mut known,
        Topic::Activities,
        Found::Activities(vec![note(5, "old"), note(9, "new")]),
    );
    let mut full = alert("full");
    (full.at, full.title) = (Timestamp(7), "full".into());
    came(&mut known, Topic::Alerts, Found::Alerts(vec![full]));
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
        crashes: Reading::Available(dyno_core::issues::Counted::all(Vec::new())),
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
    // The list of the starts goes back further than the range.
    let start = |at| dyno_core::protocol::BootRecord {
        at: Timestamp(at),
        boot_secs: None,
        ready_secs: None,
    };
    let busy = history(|h| {
        h.from = Timestamp(100);
        h.events = [K::Alert, K::Alert].map(event).into();
        h.boots = [500, 50].map(start).into();
    });
    assert_eq!(plain(happened(&busy, &region())), "2 alerts and 1 restart in this range.");
    let one = |disk: &str, forecast| DiskTrend {
        disk: disk.into(),
        total: 2_000_000_000,
        points: vec![DiskTrendPoint {
            at: Timestamp(1),
            free: 500_000_000,
        }],
        forecast,
    };
    let drives = history(|h| {
        h.disk_trends = vec![one("A", Forecast::NotFilling), one("B", Forecast::FullInDays(11.6))];
    });
    let shown = |chosen| {
        let drive = drive(chosen_drive(&drives, chosen).unwrap(), &region());
        (plain(drive.forecast), drive.tone, plain(drive.free))
    };
    let free = "500 MB free of 2 GB";
    assert_eq!(shown(Some("B")), ("Full in about 12 days".into(), Tone::Warning, free.into()));
    // The chosen drive was taken away.
    assert_eq!(shown(Some("C")), ("Not filling up".into(), Tone::Good, free.into()));
    assert_eq!(shown(None).1, Tone::Good);
    for (forecast, words, tone) in [
        (Forecast::NotEnoughData, "Not enough history yet", Tone::Quiet),
        (Forecast::FullInDays(0.4), "Full within a day", Tone::Warning),
    ] {
        let drive = drive(&one("A", forecast), &region());
        assert_eq!((drive.forecast.as_str(), drive.tone), (words, tone));
    }
    let mut nothing = one("A", Forecast::NotEnoughData);
    nothing.points.clear();
    assert_eq!(plain(drive(&nothing, &region()).free), "Free space not known, of 2 GB");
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
        Found::History(Box::new(history(|h| h.top_consumers = vec![consumer])))
    };
    let now = made::standing(1);
    let first = |known: &Known| match all(known.history()).shows(&now) {
        Shows::Now(history) => Some(consumers(history, &region())[0].name.clone()),
        _ => None,
    };
    known.came(Topic::History, HistoryRange::Week, made::answer(1, Ok(one("week"))));
    assert_eq!(first(&known), None);
    known.came(Topic::History, HistoryRange::Day, made::answer(1, Ok(one("day"))));
    known.chosen.range = HistoryRange::Week;
    assert_eq!(first(&known).as_deref(), Some("week"));
    assert!(matches!(shown(DashboardKind::Consumers, &known), Shown::Consumers(None, "7 d")));
    known.chosen.busiest_now = true;
    assert!(matches!(shown(DashboardKind::Consumers, &known), Shown::Consumers(Some(_), _)));
}

/// Reviews 311, 316: what is old says so, and "nothing" of an old answer is not said at all.
#[test]
fn an_old_answer_never_stands_for_what_is_so_now() {
    let mut known = known(|_| {});
    came(&mut known, Topic::Anomalies, Found::Anomalies(Vec::new()));
    came(&mut known, Topic::Activities, Found::Activities(Vec::new()));
    came(&mut known, Topic::Alerts, Found::Alerts(Vec::new()));
    let kinds = [DashboardKind::Issues, DashboardKind::Events];
    let is_empty = |state: &Stands| matches!(state, Some(WidgetState::Empty { .. }));
    for kind in kinds {
        assert!(is_empty(&stands(kind, Metric::CpuTotal, &known)), "{kind:?}");
        let widget = DashboardWidget::new(kind, Metric::CpuTotal);
        for standing in [made::away(1, "It is away."), made::standing(2)] {
            let state = at(&widget, &known, &standing);
            assert!(matches!(state, Some(WidgetState::Error { .. })), "{kind:?}");
        }
    }
    known.sees([DashboardWidget::new(DashboardKind::Events, Metric::CpuTotal)].iter());
    known.due(std::time::Instant::now());
    let asked = stands(DashboardKind::Events, Metric::CpuTotal, &known);
    assert!(asked.is_none(), "the newer answer says whether there is still nothing");
    let refused = || made::answer(1, Err(CommandError::internal("No answer.")));
    known.came(Topic::Anomalies, HistoryRange::Day, refused());
    known.came(Topic::Alerts, HistoryRange::Day, refused());
    for kind in kinds {
        assert_eq!(words_of(stands(kind, Metric::CpuTotal, &known)).0, "No answer.");
    }
}

/// The value stays, with the time it is from and why there is no newer one.
#[test]
fn an_old_answer_stays_in_sight_with_its_time_and_its_reason() {
    let mut known = known(|_| {});
    let alert = crate::testrig::alert("full");
    came(&mut known, Topic::Activities, Found::Activities(Vec::new()));
    came(&mut known, Topic::Alerts, Found::Alerts(vec![alert]));
    let why = |known: &Known, standing: &Standing| {
        let widget = DashboardWidget::new(DashboardKind::Events, Metric::CpuTotal);
        let Some(WidgetState::Ready { value, stale_since, .. }) = at(&widget, known, standing) else {
            panic!("the event stays")
        };
        let why = match value {
            Shown::Old(_, why, _) => Some(why.to_string()),
            _ => None,
        };
        (stale_since.is_some(), why)
    };
    assert_eq!(why(&known, &made::standing(1)), (false, None));
    // Above the page stands that the agent is away.
    assert_eq!(why(&known, &made::away(1, "It is away.")), (true, None));
    let refused = made::answer(1, Err(CommandError::internal("No answer.")));
    known.came(Topic::Alerts, HistoryRange::Day, refused);
    assert_eq!(why(&known, &made::standing(1)), (true, Some("No answer.".into())));
}

/// A value of the readings is an old one while the agent is away, and the page above says why.
#[test]
fn every_value_of_the_readings_is_old_while_the_agent_is_away() {
    let known = known(|_| {});
    for kind in [DashboardKind::BigNumber, DashboardKind::TopProcesses, DashboardKind::Diagnosis] {
        let widget = DashboardWidget::new(kind, Metric::CpuTotal);
        let old = |standing| match at(&widget, &known, &standing) {
            Some(WidgetState::Ready { stale_since, .. }) => stale_since.is_some(),
            _ => panic!("{kind:?} has a value"),
        };
        assert_eq!(
            [old(made::standing(1)), old(made::away(1, "It is away."))],
            [false, true],
            "{kind:?}"
        );
    }
}

#[test]
fn what_is_usual_is_not_said_from_an_old_answer() {
    let overview = Box::new(BaselineOverview {
        at: Timestamp(NOW),
        learning: Learning::Ready { days: 14 },
        items: Vec::new(),
    });
    // clock: data — when an answer counts as old; the moments are made
    let mut live = Live::counting(crate::data::Counts::each(std::time::Duration::from_secs(60)));
    live.came(made::answer(1, Ok(overview)));
    let said = |live: &Live<Box<BaselineOverview>>, standing| is_usual(all(live).shows(&standing).map(|v| &**v), &TimeZone::UTC, &region());
    let Some(Usual::Line(line)) = said(&live, made::standing(1)) else {
        panic!("a line")
    };
    assert!(line.starts_with("Everything looks usual"));
    assert_eq!(said(&live, made::away(1, "It is away.")), None);
    // clock: data — when an answer counts as old; the moments are made
    let hour = std::time::Duration::from_secs(3600);
    assert_eq!(said(&live, made::later(1, hour)), None, "it was asked an hour ago");
    let refused: Answer<Box<BaselineOverview>> = made::answer(1, Err(CommandError::internal("No answer.")));
    live.came(refused);
    let Some(Usual::Line(line)) = said(&live, made::standing(1)) else {
        panic!("a line")
    };
    assert!(
        line.starts_with("Whether this is usual is not known since ") && line.contains("No answer."),
        "{line}"
    );
}

/// The helper is what is missing, not the sensor.
#[test]
fn a_temperature_that_only_the_helper_reads_says_so() {
    let state = |via: ReadVia| {
        let known = known(|u| u.via.temperatures = via);
        stands(DashboardKind::BigNumber, Metric::Temperature, &known)
    };
    assert_eq!(words_of(state(ReadVia::Local)).0, "Not available on this computer");
    let helper = state(ReadVia::needs_admin("The sensors"));
    assert!(matches!(
        helper,
        Some(WidgetState::Ready {
            value: Shown::Via(None, ReadVia::NeedsHelper { .. }),
            ..
        })
    ));
}

#[test]
fn a_battery_says_how_it_is_used() {
    use dyno_core::metrics::BatterySample;
    let word = |source, charge, missing: Option<&str>| {
        let battery = BatterySample {
            charge,
            source,
            health: 90.0,
            cycles: None,
            seconds_to_empty: None,
            missing: missing.map(str::to_owned),
        };
        let known = known(|u| u.system.battery = Reading::Available(Some(battery)));
        let widget = DashboardWidget::new(DashboardKind::BigNumber, Metric::Battery);
        match at(&widget, &known, &made::standing(1)) {
            Some(WidgetState::Ready {
                value: Shown::Number(number),
                ..
            }) => number.more,
            _ => panic!("a number"),
        }
    };
    let words = [
        (PowerSource::Battery, 80.0),
        (PowerSource::Ac, 80.0),
        (PowerSource::Ac, 100.0),
        (PowerSource::NotKnown, 100.0),
    ]
    .map(|(s, c)| word(s, c, None));
    assert_eq!(words, ["On battery", "Plugged in", "Full", "Not known if plugged in"].map(Some));
    let half = word(PowerSource::Battery, 80.0, Some("1 of 2 could not be read"));
    assert_eq!(half, Some("Not all batteries could be read"));
}

/// A computer that doesn't tell the load of each core.
#[test]
fn a_processor_without_cores_says_nothing_of_them() {
    let known = known(|u| {
        u.system.cpu.per_core.clear();
        u.system.cpu.frequency_mhz = 0;
        u.system.cpu.base_frequency_mhz = 0;
    });
    let Shown::Cpu(cpu) = shown(DashboardKind::Cpu, &known) else {
        panic!("the processor")
    };
    assert_eq!(cpu.heat, None);
    assert_eq!(cpu.speed, Short::NotKnown("The system did not give it.".into()));
    let heat = words_of(stands(DashboardKind::Heatmap, Metric::CpuPerCore, &known));
    assert_eq!(heat.0, "Not available on this computer");
}

#[test]
fn the_title_says_what_dyno_itself_needs() {
    let mut update = live(0.44);
    update.system.uptime_secs = Reading::Available(7_200);
    let said = about(Shows::Now(&update), &region()).unwrap();
    let words = [
        said.on.text().to_string(),
        said.cpu.text().to_string(),
        said.memory.text().to_string(),
    ];
    assert_eq!(words.iter().map(plain).collect::<Vec<_>>(), ["2 h", "0.4 %", "45 MB"]);
    // Not measured is not nothing.
    update.system.uptime_secs = Reading::unavailable("no answer");
    let own = update.overhead.agent.as_mut().unwrap();
    own.memory = Measured::unavailable(UnavailableReason::NotPermitted);
    let said = about(Shows::Now(&update), &region()).unwrap();
    assert!(matches!((&said.cpu, &said.memory), (Short::Says(_), Short::NotKnown(_))));
    assert_eq!(said.on, Short::NotKnown("no answer".into()));
    update.overhead.agent = None;
    let said = about(Shows::Now(&update), &region()).unwrap();
    assert!(matches!((&said.cpu, &said.memory), (Short::NotKnown(_), Short::NotKnown(_))));
    assert!(about(Shows::Old(&update, jiff::Timestamp::now(), Trouble::Away("".into())), &region()).is_none());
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
    // Four at the most. What nobody judged isn't one of them.
    let mut many: Vec<_> = (0..6).map(|_| item("CPU", "Mail", State::Lower(Strength::Notable))).collect();
    many.push(item("CPU", "Late", State::Higher(Strength::Strong)));
    many.extend([State::NotJudged, State::NoBaseline].map(|state| item("CPU", "Nobody", state)));
    let Some(Usual::Unusual(found)) = of(ready(), many) else {
        panic!("four")
    };
    assert_eq!((found.len(), found[0].title.as_str()), (4, "Late CPU: Higher than usual"));
    let learns = |day, since: Option<i64>, ready_at: Option<i64>| {
        let learning = Learning::Learning {
            day,
            days_needed: 14,
            since: since.map(Timestamp),
            ready_at: ready_at.map(Timestamp),
        };
        match of(learning, Vec::new()) {
            Some(Usual::Line(line)) => line,
            _ => panic!("a line"),
        }
    };
    let learning = |day| learns(day, None, Some(NOW));
    let begin = "Learning what is normal for this computer: ";
    let hour = words::moment(Timestamp(NOW - 3_600_000), Timestamp(NOW), &TimeZone::UTC, &region());
    let with_both = learns(3, Some(NOW - 3_600_000), Some(NOW));
    assert_eq!(with_both, format!("{begin}day 3 of 14, since {hour}"));
    assert_eq!(learns(15, None, None), format!("{begin}day 15 of 14"));
    assert_eq!(learning(3), format!("{begin}day 3 of 14"));
    assert!(learning(14).starts_with(&format!("{begin}day 14 of 14, ready ")));
    assert!(learning(15).starts_with(&format!("{begin}almost done, ready ")));
}

#[test]
fn an_event_looks_like_its_kind_and_the_oldest_ones_are_said_to_be_missing() {
    let update = live(1.0);
    let entry = |kind| ActivityEntry {
        id: String::new(),
        at: Timestamp(1),
        kind,
        title: String::new(),
        detail: String::new(),
    };
    let looks = |activities: &[ActivityEntry], alerts: &[Alert]| match happens(activities, alerts, &update) {
        Ok(Shown::Events(all, full)) => (all.iter().map(|e| e.tone).collect::<Vec<_>>(), full),
        _ => panic!("events"),
    };
    use ActivityKind as K;
    assert_eq!(looks(&[entry(K::Alert), entry(K::System)], &[]).0, [Tone::Warning, Tone::Quiet]);
    let of = |severity| Alert { severity, ..alert("a") };
    let alerts = [Severity::Critical, Severity::Warning, Severity::Info].map(of);
    assert_eq!(looks(&[], &alerts).0, [Tone::Danger, Tone::Warning, Tone::Info]);
    // As many as were asked for: there may be older ones.
    let many = |n: u32| vec![entry(K::System); n as usize];
    assert_eq!([EVENTS - 1, EVENTS].map(|n| looks(&many(n), &[]).1), [false, true]);
}

#[test]
fn every_finding_is_listed() {
    use dyno_core::anomaly::Anomaly;
    let mut known = known(|_| {});
    let one = |n: i64| Anomaly {
        id: n.to_string(),
        kind: AnomalyKind::RestartLoop,
        app: String::new(),
        since: Timestamp(n),
        title: n.to_string(),
        explanation: String::new(),
        evidence: Vec::new(),
    };
    came(&mut known, Topic::Anomalies, Found::Anomalies((0..60).map(one).collect()));
    let Shown::Anomalies(all) = shown(DashboardKind::Issues, &known) else {
        panic!("findings")
    };
    assert_eq!((all.len(), all[59].title.as_str()), (60, "59"));
}

/// What is not read on this system yet is a gap, and no reason for "Nothing needs your attention".
#[test]
fn a_fact_that_is_not_read_yet_is_a_gap() {
    let mut known = report();
    (known.capped_by, known.reasons) = (None, Vec::new());
    known.not_checked = vec![NotChecked {
        what: ["Disk health", "Restart needed", "Pending updates"].map(String::from).into(),
        why: "Not on Windows yet.".into(),
        kind: NotCheckedKind::NotReadYet,
    }];
    let score = score(&known, Shows::Unasked, Timestamp(NOW), &region(), usize::MAX);
    let gap = "Disk health, restart needed and pending updates";
    assert_eq!(score.gaps, [(gap.into(), "Not on Windows yet.".into())]);
    assert_eq!(score.calm, Some((Tone::Info, "Nothing found in what Dyno could check.")));
    assert_eq!(score.cover, None);
    assert!(plain(&score.said).ends_with("3 facts not checked"));
}

#[test]
fn the_six_that_needed_the_most_stand_in_their_order() {
    let one = |n: u8| Consumer {
        app: n.to_string(),
        cpu_avg: f32::from(n),
        memory_avg: u64::from(n) << 30,
    };
    let past = history(|h| h.top_consumers = (1..=8).rev().map(one).collect());
    let shown: Vec<_> = consumers(&past, &region())
        .iter()
        .map(|a| (a.name.clone(), plain(&a.says)))
        .collect();
    let want = [8, 7, 6, 5, 4, 3].map(|n| (n.to_string(), format!("{n} %")));
    assert_eq!(shown, want);
    let more = consumers(&past, &region()).remove(0).more.unwrap();
    assert_eq!(plain(&more), "8 GB of memory");
    assert!(consumers(&history(|_| {}), &region()).is_empty());
}
