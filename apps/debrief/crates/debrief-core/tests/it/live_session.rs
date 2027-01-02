//! `LiveSession` (alerts, mutes, the tail status) over the ports, with the in-memory workspace as the store: the
//! same behaviour the DuckDB store's tests check, without a database.

use crate::common;

use common::delegate::Delegating;
use debrief_core::api::Severity;
use debrief_core::live::{LivePorts, LiveSession, Moment};
use debrief_core::model::Level;
use debrief_core::ports::{Ingest, Profiles, Query, Tail, TailAppend, WhoWrote};
use debrief_core::workspace::{AlertTarget, LiveAlert, TailFileState, TailOptions, TailReport, WatchMode, WorkspaceStore};
use debrief_core::{Profile, Workspace};
use std::io::Write;
use std::path::{Path, PathBuf};

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let p = crate::scratch::scratch_dir(&format!("live-session-{tag}"));
        std::fs::create_dir_all(&p).unwrap();
        Dir(std::fs::canonicalize(p).unwrap())
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn line(s: u32, level: &str, machine: &str, msg: &str) -> String {
    format!(
        "2026-10-14 10:{:02}:{:02}.000 +00:00 [{level}] {msg} {{\"MachineName\": \"{machine}\"}}\n",
        s / 60,
        s % 60
    )
}

fn append(path: &Path, text: &str) {
    let mut f = std::fs::OpenOptions::new().append(true).create(true).open(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

fn open_store(profile: &str, dir: &Dir, text: &str) -> (WorkspaceStore, PathBuf) {
    let path = dir.0.join("app.log");
    std::fs::write(&path, text).unwrap();
    let mut ws = Workspace::new(Profile::from_toml(profile).unwrap()).unwrap();
    ws.open(std::slice::from_ref(&dir.0)).unwrap();
    (WorkspaceStore::new(ws), path)
}

fn options() -> TailOptions {
    TailOptions {
        detect_every_ms: 0,
        ..TailOptions::default()
    }
}

/// A session, and the moment in which it stands (ms). In these tests a line arrives when it is written, so the moments follow the
/// times of the lines within their hour.
#[derive(Default)]
struct Live {
    session: LiveSession,
    now: i64,
}

impl std::ops::Deref for Live {
    type Target = LiveSession;
    fn deref(&self) -> &LiveSession {
        &self.session
    }
}

impl std::ops::DerefMut for Live {
    fn deref_mut(&mut self) -> &mut LiveSession {
        &mut self.session
    }
}

impl Live {
    fn moment(&self) -> Moment {
        Moment {
            steady: self.now,
            wall: self.now,
        }
    }

    fn start(&mut self, store: &WorkspaceStore) -> debrief_core::ports::StoreResult<()> {
        self.now = store.summary()?.to.map_or(0, |to| to.rem_euclid(3_600_000));
        let now = self.moment();
        self.session.start_at(store, now)
    }

    fn after_refresh(&mut self, store: &impl LivePorts, appended: &TailAppend, options: &TailOptions) -> TailReport {
        let now = self.moment();
        self.session.after_refresh_at(store, appended, options, now)
    }

    /// Looks every five seconds until the newest line of the log is written, and stands at that moment then.
    fn until_written(&mut self, store: &WorkspaceStore, path: &Path) -> Vec<TailReport> {
        let text = std::fs::read_to_string(path).unwrap();
        let last = text.lines().rfind(|l| l.starts_with("2026-")).unwrap();
        let number = |at: std::ops::Range<usize>| last[at].parse::<i64>().unwrap();
        let until = (number(14..16) * 60 + number(17..19)) * 1_000;
        let mut rounds = Vec::new();
        while self.now + 5_000 < until {
            self.now += 5_000;
            rounds.push(self.after_refresh(store, &TailAppend::default(), &options()));
        }
        self.now = until.max(self.now + 1);
        rounds
    }
}

/// The last report, with what the ones before it say too.
fn with_earlier(rounds: Vec<TailReport>, mut last: TailReport) -> TailReport {
    let (alerts, not_judged) = (std::mem::take(&mut last.alerts), std::mem::take(&mut last.not_judged));
    for round in rounds {
        last.alerts.extend(round.alerts);
        last.not_judged.extend(round.not_judged);
    }
    last.alerts.extend(alerts);
    last.not_judged.extend(not_judged);
    last.alerts_raised = last.alerts.len();
    last
}

/// One refresh: the store reads what was appended, the session raises the alerts.
fn refresh(store: &WorkspaceStore, session: &mut Live, path: &Path) -> TailReport {
    let earlier = session.until_written(store, path);
    let appended = store.append_tail(&[path.to_path_buf()]).unwrap();
    with_earlier(earlier, session.after_refresh(store, &appended, &options()))
}

/// One refresh, the first one since the last call, however long that is ago.
fn refresh_after_a_gap(store: &WorkspaceStore, session: &mut Live, path: &Path, now: i64) -> TailReport {
    session.now = now;
    refresh(store, session, path)
}

/// One refresh in which the store answers none of the questions in `failing`.
fn refresh_without_answers(
    store: &WorkspaceStore,
    session: &mut Live,
    path: &Path,
    fail: impl Fn(&mut Delegating<WorkspaceStore>),
) -> TailReport {
    let earlier = session.until_written(store, path);
    let appended = store.append_tail(&[path.to_path_buf()]).unwrap();
    let mut failing = Delegating::new(store);
    fail(&mut failing);
    with_earlier(earlier, session.after_refresh(&failing, &appended, &options()))
}

fn busy() -> Option<debrief_core::ports::StoreError> {
    Some(debrief_core::ports::StoreError::Busy("reading in".into()))
}

/// What a report says about alarms that could not look.
fn told(report: &TailReport) -> Vec<String> {
    report.not_judged.iter().map(ToString::to_string).collect()
}

/// Alerts of this kind, by rule or instance.
fn of_kind(report: &TailReport, kind: &str) -> Vec<String> {
    report
        .alerts
        .iter()
        .filter(|a| a.kind == kind)
        .map(|a| a.rule.clone().or_else(|| a.instance.clone()).unwrap_or_default())
        .collect()
}

#[test]
fn rules_cooldowns_mutes_and_silences() {
    let toml = r#"
[live]
silence_after = "20s"
cooldown = "1h"
[[live.rule]]
name = "payment errors"
when = 'level = "Error" and message contains "Payment"'
threshold = 3
window = "1m"
severity = "critical"
"#;
    let dir = Dir::new("rules");
    let mut base = String::new();
    for i in 0..60 {
        base += &line(i, "INF", "WEB01", "tick");
        if i < 30 {
            base += &line(i, "INF", "WEB02", "tock");
        }
    }
    let (store, path) = open_store(toml, &dir, &base);
    let mut session = Live::default();
    session.start(&store).unwrap();
    append(&path, &line(60, "INF", "WEB01", "tick"));
    let first = refresh(&store, &mut session, &path);
    assert!(first.alerts.iter().all(|a| a.kind != "rule"), "{:?}", first.alerts);
    assert_eq!(first.appended, 1);
    let silent: Vec<_> = first.alerts.iter().filter(|a| a.kind == "silence").collect();
    assert!(silent.is_empty(), "WEB02 wrote nothing since live tail began: {silent:?}");
    append(
        &path,
        &(61..64).map(|i| line(i, "ERR", "WEB01", "Payment failed")).collect::<String>(),
    );
    let r = refresh(&store, &mut session, &path);
    let rule = r.alerts.iter().find(|a| a.kind == "rule").expect("a rule alert");
    assert_eq!((rule.rule.as_deref(), rule.severity), (Some("payment errors"), Severity::Critical));
    assert_eq!(r.alerts_raised, r.alerts.len());
    // The cooldown: the same rule does not fire again.
    append(&path, &line(64, "ERR", "WEB01", "Payment failed"));
    assert!(refresh(&store, &mut session, &path).alerts.iter().all(|a| a.kind != "rule"));

    // Muted alerts are not raised, and a mute does not start the cooldown.
    let mut muted = Live::default();
    muted.start(&store).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    muted.mute(AlertTarget::Rule("payment errors".into()), now + 60_000).unwrap();
    assert!(muted.mute(AlertTarget::Rule("".into()), now + 60_000).is_err());
    assert!(muted.mute(AlertTarget::Rule("x".into()), now - 1).is_err());
    append(
        &path,
        &(65..69).map(|i| line(i, "ERR", "WEB01", "Payment failed")).collect::<String>(),
    );
    assert!(refresh(&store, &mut muted, &path).alerts.iter().all(|a| a.kind != "rule"));
    assert!(muted.unmute(&AlertTarget::Rule("payment errors".into())));
    append(
        &path,
        &(69..73).map(|i| line(i, "ERR", "WEB01", "Payment failed")).collect::<String>(),
    );
    assert!(
        refresh(&store, &mut muted, &path).alerts.iter().any(|a| a.kind == "rule"),
        "unmuted, it fires"
    );
}

#[test]
fn a_burst_of_errors_is_a_spike_and_the_wall_clock_can_be_now() {
    let dir = Dir::new("spike");
    let base: String = (0..600).map(|i| line(i, "INF", "WEB01", "steady")).collect();
    let (store, path) = open_store("", &dir, &base);
    let mut session = Live::default();
    session.start(&store).unwrap();
    append(&path, &line(600, "INF", "WEB01", "steady"));
    refresh(&store, &mut session, &path);
    append(
        &path,
        &(0..40).map(|_| line(601, "ERR", "WEB01", "Database down")).collect::<String>(),
    );
    let r = refresh(&store, &mut session, &path);
    let spike = r.alerts.iter().find(|a| a.kind == "errorSpike").expect("an error spike");
    assert_eq!(
        (spike.severity, spike.evidence_query.levels.clone()),
        (Severity::Critical, vec![Level::Error, Level::Fatal])
    );
    assert_eq!(r.newest_ts, store.read().summary().to);

    // With the wall clock as now, 2026 events are old: nothing in the window.
    let dir2 = Dir::new("wall");
    let (store2, path2) = open_store("[live]\nclock = \"wall\"", &dir2, &line(0, "INF", "WEB01", "a"));
    let mut wall = Live::default();
    wall.start(&store2).unwrap();
    append(&path2, &line(1, "ERR", "WEB01", "b"));
    assert!(refresh(&store2, &mut wall, &path2).alerts.is_empty());
}

#[test]
fn file_changes_become_states_and_the_status_lists_rates() {
    let dir = Dir::new("status");
    let (store, path) = open_store("", &dir, &(0..3).map(|i| line(i, "INF", "A", "x")).collect::<String>());
    let mut session = Live::default();
    session.start(&store).unwrap();
    let report = session.after_refresh(
        &store,
        &TailAppend {
            added: vec![1],
            truncated: vec![2],
            reimported: vec![3],
            deleted: vec![4],
            sources_changed: vec![1],
            appended: 5,
            held: Vec::new(),
            first_new: None,
            wrote: Default::default(),
            notices: Vec::new(),
            order_incomplete: false,
        },
        &TailOptions::default(),
    );
    let states: Vec<_> = report.file_states.iter().map(|c| (c.source_id, c.state.clone())).collect();
    assert_eq!(
        states,
        [
            (1, TailFileState::Tailing),
            (2, TailFileState::Truncated),
            (3, TailFileState::Whole),
            (4, TailFileState::Deleted)
        ]
    );
    append(&path, &(3..6).map(|i| line(i, "INF", "A", "x")).collect::<String>());
    refresh(&store, &mut session, &path);
    let st = session.status(&store, |_| WatchMode::Events).unwrap();
    assert_eq!((st.totals.files, st.totals.tailing, st.totals.records), (1, 1, 6));
    let f = &st.files[0];
    assert_eq!((f.state.clone(), f.mode), (TailFileState::Tailing, WatchMode::Events));
    assert_eq!(store.tail_files().unwrap().parts().0.len(), 1);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        session.status(&store, |_| WatchMode::Off).unwrap().files[0].state,
        TailFileState::Deleted
    );
}

#[test]
fn a_silent_instance_raises_one_silence_alert_while_time_moves_on() {
    let (_dir, store, path, mut session) = one_falls_silent("silence");
    // Time moves on past the limit: WEB02 is reported once, with evidence for its lane.
    append(&path, &line(45, "INF", "WEB01", "tick"));
    let r = refresh(&store, &mut session, &path);
    let silence: Vec<_> = r.alerts.iter().filter(|a| a.kind == "silence").collect();
    assert_eq!(silence.len(), 1, "{:?}", r.alerts);
    let a = silence[0];
    assert_eq!(a.instance.as_deref(), Some("WEB02"));
    assert_eq!(a.severity, Severity::Warning);
    assert!(
        a.message.starts_with("Debrief has received no line from WEB02 for 21"),
        "{}",
        a.message
    );
    assert_eq!(a.evidence_query.groups, ["WEB02"]);
    assert_eq!(fmt(a.span.last()), at(20), "the time of its last line");
    assert!(a.id.starts_with("silence:WEB02:"));
    // It is told once, and nobody else is silent.
    append(&path, &line(50, "INF", "WEB01", "tick"));
    assert!(refresh(&store, &mut session, &path).alerts.iter().all(|a| a.kind != "silence"));
    assert!(session.waits(), "WEB01 is still watched");
    // When WEB01 stops too, no log gets a line any more, and somebody looks until that is told.
    let mut told = Vec::new();
    for _ in 0..5 {
        session.now += 5_000;
        told.extend(of_kind(
            &session.after_refresh(&store, &TailAppend::default(), &options()),
            "silence",
        ));
    }
    assert_eq!(told, ["WEB01"]);
    assert!(!session.waits(), "then nobody looks any more");
}

fn fmt(ts: i64) -> String {
    let second = ts.rem_euclid(3_600_000) / 1_000;
    at(u32::try_from(second).unwrap())
}

/// The silence alerts of each refresh, and the notice that not all are watched. `instances` instances write at second 5 for the last
/// time, `late` being the last of them, while one more goes on logging at the seconds `later`. The first entry holds the first
/// rounds too.
fn silences_of(tag: &str, instances: usize, cooldown: &str, later: &[u32], mute: Option<AlertTarget>) -> Vec<Vec<LiveAlert>> {
    let toml = format!("[instance]\nkey = [\"MachineName\"]\n[live]\nsilence_after = \"20s\"\ncooldown = \"{cooldown}\"\n");
    let dir = Dir::new(tag);
    let (store, path) = open_store(&toml, &dir, &line(0, "INF", "alive", "tick"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    if let Some(target) = mute {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        session.mute(target, now.as_millis() as i64 + 3_600_000).unwrap();
    }
    let mut all = line(1, "INF", "alive", "tick").repeat(2);
    for i in 1..instances {
        all += &line(1, "INF", &format!("M{i:04}"), "tick").repeat(3);
    }
    all += &line(5, "INF", "late", "tick").repeat(3);
    let mut round = |text: &str| {
        append(&path, text);
        let mut alerts = refresh(&store, &mut session, &path).alerts;
        alerts.retain(|a| a.kind == "silence" || a.kind == "unwatched");
        alerts
    };
    let mut first = round(&all);
    first.extend(round(&line(10, "INF", "alive", "tick")));
    assert!(first.iter().all(|a| a.kind != "silence"));
    let mut rounds: Vec<Vec<LiveAlert>> = later.iter().map(|s| round(&line(*s, "INF", "alive", "tick"))).collect();
    rounds[0].splice(0..0, first);
    rounds
}

#[test]
fn the_501st_instance_that_falls_silent_raises_its_alert() {
    // With `alive` that is 501 lanes: the newest one was cut off by the limit of 500, and nobody said so.
    let alerts = silences_of("silence-501", 500, "1h", &[30], None).remove(0);
    assert!(
        alerts.iter().any(|a| a.instance.as_deref() == Some("late")),
        "{} silence alerts, none of `late`",
        alerts.len()
    );
    assert_eq!(alerts.len(), 500);
}

#[test]
fn above_its_limit_the_silence_alarm_says_how_many_instances_it_does_not_watch() {
    // With `alive` that is 2,002 lanes, two more than one answer has; `alive` is among the 2,000.
    let alerts = silences_of("silence-2002", 2_001, "1h", &[30], None).remove(0);
    let (named, unnamed): (Vec<_>, Vec<_>) = alerts.iter().partition(|a| a.kind == "silence");
    assert_eq!(named.len(), 1_999);
    let messages: Vec<&str> = unnamed.iter().map(|a| a.message.as_str()).collect();
    assert_eq!(messages, ["Too many instances to watch for silence: 2000 are watched, 2 are not"]);
}

#[test]
fn that_too_many_instances_are_there_to_watch_is_said_once() {
    let rounds = silences_of("silence-once", 2_001, "10s", &[30, 50, 70], None);
    let said: Vec<usize> = rounds.iter().map(|r| r.iter().filter(|a| a.kind == "unwatched").count()).collect();
    assert_eq!(said, [1, 0, 0]);
}

#[test]
fn the_notice_is_muted_alone_and_the_silence_alerts_go_on() {
    let alerts = silences_of("silence-muted", 2_001, "1h", &[30], Some(AlertTarget::Unwatched)).remove(0);
    assert_eq!(alerts.len(), 1_999);
    assert!(alerts.iter().all(|a| a.kind == "silence"));
}

/// WEB02 logs until the 20th second, WEB01 goes on; silent is who logged nothing for 20 seconds.
fn one_falls_silent(tag: &str) -> (Dir, WorkspaceStore, PathBuf, Live) {
    let dir = Dir::new(tag);
    let both = |i: u32| [line(i, "INF", "WEB01", "tick"), line(i, "INF", "WEB02", "tick")].concat();
    let (store, path) = open_store("[live]\nsilence_after = \"20s\"\ncooldown = \"1h\"\n", &dir, &both(0));
    let mut session = Live::default();
    session.start(&store).unwrap();
    for text in [
        (1..=20).map(both).collect(),
        (21..=31).map(|i| line(i, "INF", "WEB01", "tick")).collect::<String>(),
    ] {
        append(&path, &text);
        assert!(of_kind(&refresh(&store, &mut session, &path), "silence").is_empty());
    }
    (dir, store, path, session)
}

#[test]
fn a_round_that_could_not_look_loses_no_silence() {
    let (_dir, store, path, mut session) = one_falls_silent("no-answer");
    // WEB02 passes its limit in this round, and the store gives no answer.
    append(&path, &line(45, "INF", "WEB01", "tick"));
    let appended = store.append_tail(std::slice::from_ref(&path)).unwrap();
    let mut failing = Delegating::new(&store);
    failing.summary_error = busy();
    session.now = 45_000;
    let round = session.after_refresh(&failing, &appended, &options());
    assert!(round.alerts.is_empty() && !round.is_empty());
    assert_eq!(told(&round), ["live alerts can't look at the events: busy: reading in"]);
    append(&path, &line(60, "INF", "WEB01", "tick"));
    let next = refresh(&store, &mut session, &path);
    assert_eq!(of_kind(&next, "silence"), ["WEB02"]);
}

/// 2392: who switched the alarm for silence off is not told that it can't look.
#[test]
fn an_alarm_that_is_off_says_nothing_when_it_cannot_look() {
    let dir = Dir::new("off");
    let toml = "[live]\nsilence_after = \"20s\"\nalerts = [\"error_spike\"]\n";
    let (store, path) = open_store(toml, &dir, &line(0, "INF", "WEB01", "tick"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    append(&path, &line(1, "INF", "WEB01", "tick"));
    let mut appended = store.append_tail(std::slice::from_ref(&path)).unwrap();
    appended.wrote = WhoWrote::NotKnown {
        why: "the disk is full".into(),
    };
    session.now = 1_000;
    assert_eq!(told(&session.after_refresh(&store, &appended, &options())), [""; 0]);
}

#[test]
fn nobody_is_silent_while_the_store_cannot_say_who_wrote() {
    let (_dir, store, path, mut session) = one_falls_silent("not-known");
    append(&path, &line(45, "INF", "WEB01", "tick"));
    let mut appended = store.append_tail(std::slice::from_ref(&path)).unwrap();
    appended.wrote = WhoWrote::NotKnown {
        why: "the disk is full".into(),
    };
    session.now = 45_000;
    let round = session.after_refresh(&store, &appended, &options());
    assert!(round.alerts.is_empty(), "{:?}", round.alerts);
    assert_eq!(
        told(&round),
        ["instances that fall silent can't look at the events: the disk is full"]
    );
    append(&path, &line(60, "INF", "WEB01", "tick"));
    assert!(of_kind(&refresh(&store, &mut session, &path), "silence").is_empty());
    append(&path, &line(70, "INF", "WEB01", "tick"));
    assert_eq!(of_kind(&refresh(&store, &mut session, &path), "silence"), ["WEB02"]);
}

/// 2380: what is new stands in no time of a log. One program goes on for an hour while the clock of its log is set back, or one of its
/// lines is a day ahead, or its lines stand in two logs.
#[test]
fn no_time_in_a_log_makes_a_program_silent() {
    let day_ahead = |s: u32| tick(s, "WEB01").replacen("2026-10-14", "2026-10-15", 1);
    let hour_back = |s: u32| tick(s, "WEB01").replacen(" 10:", " 09:", 1);
    let usual = |s: u32| tick(s, "WEB01");
    type Of<'a> = &'a dyn Fn(u32) -> String;
    let cases: [(&str, Of, Of, Of); 3] = [
        ("usual", &usual, &usual, &usual),
        ("set-back", &usual, &hour_back, &hour_back),
        ("a-line-ahead", &usual, &day_ahead, &usual),
    ];
    for (name, first, middle, last) in cases {
        let toml = "[instance]\nkey = [\"MachineName\"]\n[live]\nsilence_after = \"20s\"\ncooldown = \"1h\"\n";
        let dir = Dir::new(&format!("clock-{name}"));
        let (store, path) = open_store(toml, &dir, &tick(0, "WEB01"));
        let mut session = Live::default();
        session.start(&store).unwrap();
        let mut told = Vec::new();
        for second in (5..=200).step_by(5) {
            session.now = i64::from(second) * 1_000;
            let of = match second {
                5..=40 => first,
                45 => middle,
                50..=100 => last,
                // Then it stops.
                _ => &|_: u32| String::new(),
            };
            append(&path, &of(second));
            let appended = store.append_tail(std::slice::from_ref(&path)).unwrap();
            let round = session.after_refresh(&store, &appended, &options());
            told.extend(of_kind(&round, "silence").into_iter().map(|who| format!("{second} {who}")));
        }
        assert_eq!(told, ["120 WEB01"], "{name}");
    }
}

/// 2381: the last line of a program stands in another log than the many before it.
#[test]
fn a_single_line_in_another_log_hides_no_silence() {
    let (_dir, store, path, mut session) = one_falls_silent("other-log");
    let other = path.with_file_name("other.log");
    std::fs::write(&other, "").unwrap();
    store.append_tail(std::slice::from_ref(&other)).unwrap();
    append(&other, &line(32, "INF", "WEB02", "one line here"));
    assert!(of_kind(&refresh(&store, &mut session, &other), "silence").is_empty());
    append(&path, &line(40, "INF", "WEB01", "tick"));
    assert!(of_kind(&refresh(&store, &mut session, &path), "silence").is_empty());
    append(&path, &line(58, "INF", "WEB01", "tick"));
    assert_eq!(of_kind(&refresh(&store, &mut session, &path), "silence"), ["WEB02"]);
}

/// 2382: a program falls silent, comes again, and dies within the pause.
#[test]
fn a_second_silence_within_the_pause_counts_without_a_notification() {
    let (_dir, store, path, mut session) = one_falls_silent("second-silence");
    let mut told = Vec::new();
    for (second, who) in [(45, "WEB01"), (50, "WEB02"), (60, "WEB01"), (75, "WEB01")] {
        append(&path, &line(second, "INF", who, "tick"));
        let round = refresh(&store, &mut session, &path);
        told.extend(
            round
                .alerts
                .into_iter()
                .filter(|a| a.kind == "silence")
                .map(|a| (second, a.quiet, a.id)),
        );
    }
    let brief: Vec<(u32, bool)> = told.iter().map(|(second, quiet, _)| (*second, *quiet)).collect();
    assert_eq!(brief, [(45, false), (75, true)], "{told:?}");
    assert_ne!(told[0].2, told[1].2, "a window shows both");
}

#[test]
fn detectors_that_fail_take_no_other_alert_with_them() {
    let (_dir, store, path, mut session) = one_falls_silent("detectors");
    append(&path, &line(45, "INF", "WEB01", "tick"));
    let appended = store.append_tail(std::slice::from_ref(&path)).unwrap();
    let mut failing = Delegating::new(&store);
    failing.anomalies_error = Some(debrief_core::ports::StoreError::Busy("reading in".into()));
    session.now = 45_000;
    let round = session.after_refresh(&failing, &appended, &options());
    assert_eq!(of_kind(&round, "silence"), ["WEB02"]);
    assert_eq!(told(&round), ["the live detectors can't look at the events: busy: reading in"]);
    // They look again though nothing new came.
    let again = session.after_refresh(&store, &TailAppend::default(), &options());
    assert_eq!(
        told(&again),
        ["the live detectors can look at the events again, after 1 refreshes without"]
    );
}

#[test]
fn a_rule_that_fails_takes_no_other_rule_with_it_and_looks_again() {
    let rule = |name: &str| format!("[[live.rule]]\nname = '{name}'\nwhen = 'level = \"Error\"'\nthreshold = 1\nwindow = \"1m\"\n");
    let dir = Dir::new("second-rule");
    let (store, path) = open_store(&format!("{}{}", rule("first"), rule("second")), &dir, &line(0, "INF", "A", "x"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    append(&path, &line(1, "ERR", "A", "boom"));
    let appended = store.append_tail(std::slice::from_ref(&path)).unwrap();
    // The first rule asks three times: how many, the newest and the oldest.
    let round = session.after_refresh(&Delegating::failing_pages_from(&store, 3), &appended, &options());
    assert_eq!(of_kind(&round, "rule"), ["first"]);
    assert_eq!(
        told(&round),
        ["the rule \"second\" can't look at the events: busy: paging is unavailable"]
    );
    let next = session.after_refresh(&store, &TailAppend::default(), &options());
    assert_eq!(of_kind(&next, "rule"), ["second"], "the first one has its pause");
}

#[test]
fn a_rule_makes_up_for_the_time_in_which_it_could_not_look() {
    let rule = "[[live.rule]]\nname = 'errors'\nwhen = 'level = \"Error\"'\nthreshold = 3\nwindow = \"10s\"\n";
    let dir = Dir::new("rule-makes-up");
    let (store, path) = open_store(rule, &dir, &line(0, "INF", "A", "x"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    let errors: String = (20..23).map(|s| line(s, "ERR", "A", "boom")).collect();
    append(&path, &errors);
    let round = refresh_without_answers(&store, &mut session, &path, |s| s.page_fails_from = Some(0));
    assert!(round.alerts.is_empty());
    // The log moves on by more than the window before the store answers again.
    append(&path, &line(120, "INF", "A", "tick"));
    let next = refresh_after_a_gap(&store, &mut session, &path, 120_000);
    assert_eq!(of_kind(&next, "rule"), ["errors"]);
    let alert = &next.alerts[0];
    assert_eq!(alert.span.last() - alert.span.from(), 2_000);
    assert_eq!(alert.message, "errors: 3 matching events within 10 s up to 10:00:22");
    assert_eq!(
        Query::read(&store, &debrief_core::ports::ReadQuery::first(alert.evidence_query.clone(), 10))
            .unwrap()
            .counted(),
        Ok(3)
    );
}

#[test]
fn events_further_apart_than_the_window_are_not_added_up() {
    let rule = "[[live.rule]]\nname = 'errors'\nwhen = 'level = \"Error\"'\nthreshold = 3\nwindow = \"10s\"\n";
    let dir = Dir::new("not-added-up");
    let (store, path) = open_store(rule, &dir, &line(0, "INF", "A", "x"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    let errors: String = [20, 40, 60, 80].iter().map(|s| line(*s, "ERR", "A", "boom")).collect();
    append(&path, &errors);
    refresh_without_answers(&store, &mut session, &path, |s| s.page_fails_from = Some(0));
    append(&path, &line(120, "INF", "A", "tick"));
    assert!(of_kind(&refresh(&store, &mut session, &path), "rule").is_empty());
}

#[test]
fn a_rule_says_which_time_it_could_not_judge_when_too_much_has_passed() {
    let rule = "[[live.rule]]\nname = 'errors'\nwhen = 'level = \"Error\"'\nthreshold = 9000\nwindow = \"1s\"\n";
    let dir = Dir::new("too-much");
    let (store, path) = open_store(rule, &dir, &line(0, "INF", "A", "x"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    // 21 000 events, one second with 3000 each: the threshold is never reached, and not all of them are read.
    let many: String = (10..17).map(|s| line(s * 10, "ERR", "A", "boom").repeat(3_000)).collect();
    append(&path, &many);
    append(&path, &line(300, "INF", "A", "tick"));
    let round = refresh(&store, &mut session, &path);
    assert!(of_kind(&round, "rule").is_empty());
    assert_eq!(told(&round).len(), 1, "{:?}", round.not_judged);
    assert!(
        told(&round)[0].starts_with("the rule \"errors\" couldn't judge the time from "),
        "{:?}",
        told(&round)
    );
    append(&path, &line(301, "INF", "A", "tick"));
    assert!(told(&refresh(&store, &mut session, &path)).is_empty(), "said once");
}

/// A store whose log has a crash that the detectors see only while it is within their window of a minute.
fn a_crash_then(tag: &str, fail: bool, moves_on_to: u32) -> (TailReport, TailReport) {
    let toml = "[instance]\nkey = [\"MachineName\"]\n[live]\nwindow = \"1m\"\ncooldown = \"10s\"\n";
    let dir = Dir::new(tag);
    let (store, path) = open_store(toml, &dir, &line(0, "INF", "WEB01", "x"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    append(
        &path,
        &line(20, "FTL", "WEB01", "Unhandled exception. System.InvalidOperationException: boom"),
    );
    append(&path, &line(45, "INF", "WEB02", "tick"));
    let first = refresh_without_answers(&store, &mut session, &path, |s| {
        if fail {
            s.anomalies_error = busy();
        }
    });
    append(&path, &line(moves_on_to, "INF", "WEB02", "tick"));
    let next = refresh_after_a_gap(&store, &mut session, &path, i64::from(moves_on_to) * 1_000);
    (first, next)
}

const ENDS: [&str; 2] = ["crash", "possibleCrash"];

/// A program writes its last words in two lines; the second one is its last. The alerts of that round, and of the next one.
fn last_words(tag: &str, trigger: &str) -> (Vec<String>, Vec<String>) {
    let toml = "[instance]\nkey = [\"MachineName\"]\n[live]\nwindow = \"5m\"\ncooldown = \"1s\"\n";
    let dir = Dir::new(tag);
    let (store, path) = open_store(toml, &dir, &line(0, "INF", "WEB01", "x"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    append(&path, &format!("{trigger}{}", line(22, "INF", "WEB01", "closing the files")));
    let ends = |report: TailReport| ENDS.iter().flat_map(|k| of_kind(&report, k)).collect::<Vec<_>>();
    let same = ends(refresh(&store, &mut session, &path));
    let mut later = Vec::new();
    for second in [45, 50, 55] {
        append(&path, &line(second, "INF", "WEB02", "tick"));
        later.extend(ends(refresh(&store, &mut session, &path)));
    }
    (same, later)
}

#[test]
fn a_crash_is_told_once_though_the_program_wrote_one_more_line_and_the_log_went_on_later() {
    let error = "2026-10-14 10:00:20.000 +00:00 [ERR] Request failed {\"MachineName\": \"WEB01\"}\nSystem.InvalidOperationException: boom\n   at Shop.Pay()\n";
    assert_eq!(last_words("last-words-error", error), (vec![], vec!["WEB01".to_string()]));
}

#[test]
fn a_fatal_event_that_nothing_follows_is_told_as_a_crash_and_only_once() {
    let fatal = line(20, "FTL", "WEB01", "Host terminated unexpectedly");
    assert_eq!(last_words("last-words-fatal", &fatal), (vec!["WEB01".to_string()], vec![]));
}

#[test]
fn the_detectors_make_up_for_the_time_in_which_they_could_not_look() {
    let (answered, _) = a_crash_then("crash-seen", false, 50);
    assert_eq!(of_kind(&answered, "possibleCrash"), ["WEB01"], "they see this silence");
    let (failed, next) = a_crash_then("crash-made-up", true, 300);
    assert!(failed.alerts.is_empty());
    assert_eq!(of_kind(&next, "possibleCrash"), ["WEB01"]);
}

#[test]
fn the_detectors_say_which_time_they_could_not_judge_when_too_much_has_passed() {
    let (_, next) = a_crash_then("crash-lost", true, 3_000);
    assert_eq!(
        of_kind(&next, "possibleCrash"),
        ["WEB01"],
        "ends of programs are looked for in all of it"
    );
    let said = told(&next);
    assert!(
        said.iter()
            .any(|s| s.starts_with("the live detectors couldn't judge the time from ")),
        "{said:?}"
    );
}

#[test]
fn a_quiet_hour_is_judged_and_nobody_missed_anything_in_it() {
    let toml = "[instance]\nkey = [\"MachineName\"]\n[live]\nwindow = \"1m\"\n";
    let dir = Dir::new("quiet-hour");
    let (store, path) = open_store(toml, &dir, &line(0, "INF", "A", "x"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    for second in [5, 3_500] {
        append(&path, &line(second, "INF", "A", "tick"));
        assert!(told(&refresh(&store, &mut session, &path)).is_empty(), "{second}");
    }
}

#[test]
fn a_rule_that_is_written_while_live_tail_runs_begins_then() {
    let rule = |name: &str, threshold: u32| {
        let toml = format!("[[live.rule]]\nname = '{name}'\nwhen = 'level = \"Error\"'\nthreshold = {threshold}\nwindow = \"10m\"\n");
        Profile::from_toml(&format!("[live]\ncooldown = \"1s\"\n{toml}")).unwrap()
    };
    let dir = Dir::new("new-rule");
    let (store, path) = open_store("", &dir, &line(0, "INF", "A", "x"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    let mut round = |second: u32, level: &str| {
        append(&path, &line(second, level, "A", "event"));
        of_kind(&refresh(&store, &mut session, &path), "rule")
    };
    assert!(round(5, "ERR").is_empty());
    store.set_profile(rule("errors", 1)).unwrap();
    assert!(round(10, "INF").is_empty(), "the error was there before the rule");
    assert_eq!(round(15, "ERR"), ["errors"]);
    // Another name is the same rule; another condition is a new one.
    store.set_profile(rule("all errors", 1)).unwrap();
    assert!(round(20, "INF").is_empty(), "nothing new");
    assert_eq!(round(25, "ERR"), ["all errors"]);
    store.set_profile(rule("all errors", 2)).unwrap();
    assert!(round(30, "ERR").is_empty(), "one error since then, not four");
    assert_eq!(round(35, "ERR"), ["all errors"]);
}

/// What is told of ends of programs, round by round: each round appends one text.
fn crashes_told(tag: &str, rounds: &[String]) -> Vec<Vec<String>> {
    let toml = "[instance]\nkey = [\"MachineName\"]\n[live]\nwindow = \"5m\"\ncooldown = \"1h\"\n";
    let dir = Dir::new(tag);
    let (store, path) = open_store(toml, &dir, &line(0, "INF", "WEB01", "x"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    rounds
        .iter()
        .map(|text| {
            append(&path, text);
            let report = refresh(&store, &mut session, &path);
            let alerts = report.alerts.into_iter().filter(|a| ENDS.contains(&a.kind.as_str()));
            alerts
                .map(|a| match a.count {
                    1 => a.message,
                    n => format!("{n} times, {}", a.message),
                })
                .collect()
        })
        .collect()
}

fn error_of(second: u32, machine: &str) -> String {
    let error = line(second, "ERR", machine, "Request failed");
    format!("{error}System.InvalidOperationException: boom\n   at Shop.Pay()\n")
}

fn tick(second: u32, machine: &str) -> String {
    line(second, "INF", machine, "tick")
}

#[test]
fn a_program_that_goes_on_after_an_exception_did_not_crash() {
    let machines = [(21, "WEB02"), (24, "WEB01"), (26, "WEB01"), (40, "WEB02")];
    let mut rounds = vec![error_of(20, "WEB01")];
    rounds.extend(machines.map(|(second, machine)| tick(second, machine)));
    assert_eq!(crashes_told("goes-on", &rounds), [[""; 0]; 5]);
}

#[test]
fn silence_says_something_only_when_it_is_longer_than_any_before() {
    // WEB01 wrote at 0 and at 20, so 20 seconds without a line are nothing new.
    let rounds = [
        error_of(20, "WEB01"),
        tick(26, "WEB02"),
        tick(40, "WEB02"),
        tick(41, "WEB02"),
        tick(50, "WEB02"),
    ];
    let told = crashes_told("own-gap", &rounds);
    assert_eq!(told.iter().map(Vec::len).collect::<Vec<_>>(), [0, 0, 0, 1, 0]);
    assert!(
        told[3][0].starts_with("WEB01 wrote an exception at 2026-10-14 10:00:20 (Error"),
        "{told:?}"
    );
}

#[test]
fn a_program_that_ticks_is_called_silent_after_five_seconds() {
    let ticks: String = (1..=19).map(|s| tick(s, "WEB01")).collect();
    let mut rounds = vec![[ticks, error_of(20, "WEB01")].concat()];
    rounds.extend([24, 25, 26].map(|s| tick(s, "WEB02")));
    let told: Vec<usize> = crashes_told("five-seconds", &rounds).iter().map(Vec::len).collect();
    assert_eq!(told, [0, 0, 1, 0]);
}

#[test]
fn a_program_that_logs_an_exception_now_and_then_is_not_called_silent_each_time() {
    let mut rounds = Vec::new();
    for second in [20, 50, 80, 110, 140] {
        rounds.push(error_of(second, "WEB01"));
        rounds.extend([10, 20, 25, 29].map(|later| tick(second + later, "WEB02")));
    }
    let told: Vec<String> = crashes_told("now-and-then", &rounds).concat();
    assert_eq!(told, [after_error(20, 20)]);
}

#[test]
fn a_silence_longer_than_the_recent_window_is_told_too() {
    // The longest silence of WEB01 is from 0 to 400 s, and the window holds five minutes.
    let mut rounds = vec![[tick(390, "WEB02"), error_of(400, "WEB01")].concat()];
    rounds.extend([500, 700, 790, 801].map(|s| tick(s, "WEB02")));
    let told: Vec<usize> = crashes_told("beyond-the-window", &rounds).iter().map(Vec::len).collect();
    assert_eq!(told, [0, 0, 0, 0, 1]);
}

#[test]
fn each_named_end_of_a_program_is_told_and_no_pause_holds_it_back() {
    let end = |s: u32| line(s, "FTL", "WEB01", "Host terminated unexpectedly");
    let told = crashes_told("second-crash", &[end(20), tick(23, "WEB01"), end(26), tick(27, "WEB02")]);
    assert_eq!(told.iter().map(Vec::len).collect::<Vec<_>>(), [1, 0, 1, 0], "{told:?}");
    assert!(told[2][0].starts_with("WEB01 crashed at 2026-10-14 10:00:26"), "{told:?}");
}

/// A time of this file's logs as an alert writes it.
fn at(second: u32) -> String {
    format!("2026-10-14 10:{:02}:{:02}", second / 60, second % 60)
}

fn after_error(second: u32, last: u32) -> String {
    ended(
        "an exception",
        "(Error \"Request failed\")",
        second,
        &format!("no line had come after {}", at(last)),
    )
}

/// What is said of a possible crash of WEB01.
fn ended(what: &str, cause: &str, second: u32, then: &str) -> String {
    let when = at(second);
    format!("WEB01 wrote {what} at {when} {cause}; when Debrief looked, {then}. It may have ended.")
}

fn start(second: u32) -> String {
    line(second, "INF", "WEB01", "Application started. Press Ctrl+C to shut down.")
}

fn numbered(text: &str, number: u32) -> String {
    text.replacen('}', &format!(", \"ProcessId\": {number}}}"), 1)
}

/// Every case that somebody asked about, as rounds of a log and all that is told of ends in them.
#[test]
fn what_is_told_of_the_ends_of_programs() {
    const DEAD: &str = "Host terminated unexpectedly";
    let all = |lines: &[String]| vec![lines.concat()];
    let dead = |second: u32| line(second, "FTL", "WEB01", DEAD);
    let crashed = |second: u32| format!("WEB01 crashed at {} (Fatal \"{DEAD}\")", at(second));
    let full = line(20, "FTL", "WEB01", "No space left");
    let after = |last: u32, next: u32| format!("the next line after {} was at {}", at(last), at(next));
    let full_told = |then: &str| ended("a fatal event", "(Fatal \"No space left\")", 20, then);
    let silent = after_error(20, 20);
    let orderly = line(21, "INF", "WEB01", "Application is shutting down...");
    let ahead = (21..=27).map(|s| tick(s, "WEB01"));
    let cases: Vec<(&str, Vec<String>, Vec<String>)> = vec![
        (
            "orderly-end",
            vec![[error_of(20, "WEB01"), orderly].concat(), tick(50, "WEB02")],
            vec![after_error(20, 21)],
        ),
        (
            "end-in-the-middle",
            all(&[dead(20), start(22), tick(26, "WEB01"), tick(40, "WEB01")]),
            vec![crashed(20)],
        ),
        (
            "silence-in-the-middle",
            all(&[error_of(20, "WEB01"), start(60), tick(70, "WEB01")]),
            vec![ended("an exception", "(Error \"Request failed\")", 20, &after(20, 60))],
        ),
        (
            "named-end-then-lines",
            vec![dead(20), start(40), tick(60, "WEB01")],
            vec![crashed(20)],
        ),
        (
            "named-end-then-an-exception",
            vec![[dead(20), error_of(21, "WEB01")].concat(), tick(90, "WEB02")],
            vec![crashed(20)],
        ),
        (
            "restart-loop",
            vec![dead(20), [dead(30), dead(40), dead(50)].concat(), dead(60)],
            vec![crashed(20), format!("3 times, {}", crashed(50)), crashed(60)],
        ),
        // 2346: it worked on, and was restarted much later.
        (
            "worked-on-then-restarted",
            vec![error_of(20, "WEB01"), tick(30, "WEB01"), start(33), tick(90, "WEB01")],
            vec![],
        ),
        // 2348: the line of a monitor about another program.
        (
            "a-monitor",
            vec![
                [error_of(20, "WEB01"), line(21, "WRN", "WEB01", "Application crashed: billing (12)")].concat(),
                tick(23, "WEB01"),
                tick(27, "WEB01"),
            ],
            vec![],
        ),
        (
            "silent-then-lines",
            vec![error_of(20, "WEB01"), tick(41, "WEB02"), tick(50, "WEB01"), tick(90, "WEB01")],
            vec![silent.clone()],
        ),
        // 2355: the clock of WEB02 is ahead, and WEB01 goes on.
        (
            "a-clock-ahead",
            std::iter::once([error_of(20, "WEB01"), tick(41, "WEB02")].concat())
                .chain(ahead)
                .collect(),
            vec![],
        ),
        (
            "fatal-goes-on",
            vec![full.clone(), tick(21, "WEB01"), tick(40, "WEB01"), tick(71, "WEB01")],
            vec![full_told(&format!("no line had come after {}", at(20)))],
        ),
        (
            "fatal-in-the-middle",
            all(&[full.clone(), tick(21, "WEB01"), tick(40, "WEB01")]),
            vec![full_told(&after(21, 40))],
        ),
    ];
    for (name, rounds, expected) in cases {
        assert_eq!(crashes_told(name, &rounds).concat(), expected, "{name}");
    }
}

/// 2365: one log in UTC beside one in local time.
#[test]
fn a_log_hours_ahead_or_behind_hides_no_end_in_another() {
    let toml = "[instance]\nkey = [\"MachineName\"]\n[live]\nwindow = \"5m\"\n";
    for (name, hour) in [("ahead", "15"), ("behind", "05")] {
        let far = |second: u32| tick(second, "WEB02").replacen(" 10:", &format!(" {hour}:"), 1);
        let dir = Dir::new(name);
        let other = dir.0.join("other.log");
        std::fs::write(&other, far(0)).unwrap();
        let (store, path) = open_store(toml, &dir, &tick(0, "WEB01"));
        let mut session = Live::default();
        session.start(&store).unwrap();
        let mut told = Vec::new();
        for (file, text) in [
            (&other, far(10)),
            (&path, line(20, "FTL", "WEB01", "Host terminated unexpectedly")),
            (&path, [tick(30, "WEB01"), error_of(40, "WEB01")].concat()),
            (&other, far(45)),
            (&other, far(100)),
            // What the other one writes is its own, and told once too.
            (
                &other,
                line(110, "FTL", "WEB02", "Host terminated unexpectedly").replacen(" 10:", &format!(" {hour}:"), 1),
            ),
            (&other, far(120)),
        ] {
            append(file, &text);
            let report = refresh(&store, &mut session, file);
            told.push(ENDS.iter().flat_map(|k| of_kind(&report, k)).collect::<Vec<_>>().concat());
        }
        assert_eq!(told, ["", "WEB01", "", "", "WEB01", "WEB02", ""], "{name}");
    }
}

/// 2102: however many logs were written to, the store is asked once; and once more for all programs that fell silent.
#[test]
fn planted_ends_each_asked() {
    the_ends_in_many_logs_are_one_question();
}

#[test]
fn the_ends_in_many_logs_are_one_question() {
    let toml = "[instance]\nkey = [\"MachineName\"]\n[live]\nwindow = \"5m\"\ncooldown = \"1s\"\n";
    let dir = Dir::new("many-logs");
    let paths: Vec<PathBuf> = (0..8).map(|i| dir.0.join(format!("service{i}.log"))).collect();
    let who = |i: usize| format!("WEB{i:02}");
    for (i, path) in paths.iter().enumerate() {
        std::fs::write(path, tick(0, &who(i))).unwrap();
    }
    let mut ws = Workspace::new(Profile::from_toml(toml).unwrap()).unwrap();
    ws.open(std::slice::from_ref(&dir.0)).unwrap();
    let store = WorkspaceStore::new(ws);
    let mut session = Live::default();
    session.start(&store).unwrap();
    let mut round = |second: u32, text: &dyn Fn(usize) -> String| {
        for (i, path) in paths.iter().enumerate() {
            append(path, &text(i));
        }
        session.now = i64::from(second) * 1_000;
        let counted = Delegating::new(&store);
        let appended = store.append_tail(&paths).unwrap();
        let report = session.after_refresh(&counted, &appended, &options());
        let mut ends = ENDS.iter().flat_map(|k| of_kind(&report, k)).collect::<Vec<_>>();
        ends.sort();
        (ends, counted.last_words_asked.into_inner())
    };
    let all: Vec<String> = (0..8).map(who).collect();
    let fatal = |i: usize| line(10, "FTL", &who(i), "Host terminated unexpectedly");
    assert_eq!(round(10, &fatal), (all.clone(), 1));
    assert_eq!(round(20, &|i| error_of(20, &who(i))), (vec![], 1));
    // Another program goes on in each log, so the first ones fall silent there, all in the same round.
    let later = (5..20).map(|i| i * 5);
    let rounds: Vec<_> = later.map(|s| round(s, &|i| tick(s, &format!("DB{i:02}")))).collect();
    let (silent, others): (Vec<_>, Vec<_>) = rounds.into_iter().partition(|(ends, _)| !ends.is_empty());
    assert_eq!(silent, [(all, 2)]);
    assert!(others.iter().all(|(_, asked)| *asked == 1), "{others:?}");
}

/// 2365: the clocks say nothing of a silence. WEB01 falls silent while the other log goes on; WEB03 writes into both
/// logs, and then only into the other one, so it isn't silent.
#[test]
fn a_log_hours_ahead_or_behind_hides_no_silence() {
    let toml = "[instance]\nkey = [\"MachineName\"]\n[live]\nsilence_after = \"20s\"\nwindow = \"5m\"\ncooldown = \"1h\"\n";
    for (name, hour) in [("ahead", "15"), ("behind", "05")] {
        let far = |second: u32, machine: &str| tick(second, machine).replacen(" 10:", &format!(" {hour}:"), 1);
        let dir = Dir::new(&format!("silence-{name}"));
        let other = dir.0.join("other.log");
        std::fs::write(&other, (0..3).map(|s| far(s, "WEB02")).collect::<String>()).unwrap();
        let here = |s: u32| [tick(s, "WEB01"), tick(s, "WEB03")].concat();
        let (store, path) = open_store(toml, &dir, &(0..3).map(here).collect::<String>());
        let mut session = Live::default();
        session.start(&store).unwrap();
        let mut told = Vec::new();
        for (file, text) in [
            (&path, [here(4), here(5)].concat()),
            (&other, far(6, "WEB02")),
            (&path, here(10)),
            (&other, [far(20, "WEB02"), far(20, "WEB03")].concat()),
            (&other, [far(40, "WEB02"), far(40, "WEB03")].concat()),
            (&other, [far(50, "WEB02"), far(50, "WEB03")].concat()),
        ] {
            append(file, &text);
            told.push(of_kind(&refresh(&store, &mut session, file), "silence").concat());
        }
        assert_eq!(told, ["", "", "", "", "WEB01", ""], "{name}");
    }
}

/// 2365: one program writes two logs, one in UTC and one in local time, and its errors into one of them. While it writes the other
/// one it has not ended.
#[test]
fn a_program_that_goes_on_in_a_log_with_another_clock_did_not_end() {
    let toml = "[instance]\nkey = [\"MachineName\"]\n[live]\nwindow = \"5m\"\n";
    for (name, hour) in [("ahead", "15"), ("behind", "05")] {
        let far = |second: u32| tick(second, "WEB01").replacen(" 10:", &format!(" {hour}:"), 1);
        let dir = Dir::new(&format!("two-logs-{name}"));
        let other = dir.0.join("other.log");
        // The log that is ahead also holds lines of the hour in which this one is now.
        let earlier = [tick(30, "WEB01"), tick(50, "WEB01")].concat();
        let earlier = if name == "ahead" { earlier } else { String::new() };
        std::fs::write(&other, [earlier, far(0), far(1)].concat()).unwrap();
        let (store, path) = open_store(toml, &dir, &tick(0, "WEB01"));
        let mut session = Live::default();
        session.start(&store).unwrap();
        let mut told = Vec::new();
        for (file, text) in [
            (&other, far(10)),
            (&path, [tick(10, "WEB01"), error_of(20, "WEB01")].concat()),
            (&other, far(12)),
            (&other, far(31)),
            (&other, far(60)),
        ] {
            append(file, &text);
            let report = refresh(&store, &mut session, file);
            told.push(ENDS.iter().flat_map(|k| of_kind(&report, k)).count());
        }
        assert_eq!(told, [0, 0, 0, 0, 0], "{name}");
    }
}

/// 2347: the default key holds the number of the process, so a new process is another instance.
#[test]
fn an_end_is_told_once_when_the_key_holds_the_number_of_the_process() {
    let dir = Dir::new("default-key");
    let of = |text: String, number: u32| numbered(&text, number);
    let (store, path) = open_store("", &dir, &of(tick(0, "WEB01"), 700));
    let mut session = Live::default();
    session.start(&store).unwrap();
    let rounds = [
        of(line(20, "FTL", "WEB01", "Host terminated unexpectedly"), 700),
        of(start(22), 812),
        of(tick(40, "WEB01"), 812),
    ];
    let told: Vec<usize> = rounds
        .iter()
        .map(|text| {
            append(&path, text);
            let report = refresh(&store, &mut session, &path);
            ENDS.iter().map(|k| of_kind(&report, k).len()).sum::<usize>()
        })
        .collect();
    assert_eq!(told, [1, 0, 0]);
}

#[test]
fn a_program_silent_since_before_a_quiet_time_is_told_when_the_log_goes_on() {
    let told = crashes_told("quiet-time", &[error_of(20, "WEB01"), tick(900, "WEB01-new")]);
    assert_eq!(told.iter().map(Vec::len).collect::<Vec<_>>(), [0, 1]);
}

#[test]
fn what_was_there_before_live_tail_began_is_not_told() {
    let toml = "[instance]\nkey = [\"MachineName\"]\n[live]\nwindow = \"5m\"\n";
    let dir = Dir::new("yesterday");
    let text = [
        tick(0, "WEB02"),
        line(20, "FTL", "WEB01", "Host terminated unexpectedly"),
        tick(21, "WEB02"),
    ]
    .concat();
    let (store, path) = open_store(toml, &dir, &text);
    let mut session = Live::default();
    session.start(&store).unwrap();
    for second in [30, 900] {
        append(&path, &tick(second, "WEB02"));
        let report = refresh(&store, &mut session, &path);
        assert!(ENDS.iter().all(|k| of_kind(&report, k).is_empty()), "{second}");
    }
}

#[test]
fn a_rule_names_the_real_time_of_what_it_counted() {
    let rule = "[[live.rule]]\nname = 'errors'\nwhen = 'level = \"Error\"'\nthreshold = 3\nwindow = \"10s\"\n";
    let dir = Dir::new("real-time");
    let (store, path) = open_store(rule, &dir, &line(0, "INF", "A", "x"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    let errors: String = [20, 24, 29].iter().map(|s| line(*s, "ERR", "A", "boom")).collect();
    append(&path, &[errors, line(32, "INF", "A", "tick")].concat());
    let report = refresh(&store, &mut session, &path);
    assert_eq!(report.alerts[0].message, "errors: 3 matching events within 10 s up to 10:00:29");
}

#[test]
fn crashes_that_one_look_finds_are_one_alert_that_shows_all_of_them() {
    let toml = "[instance]\nkey = [\"MachineName\"]\n[live]\nwindow = \"1m\"\ncooldown = \"1h\"\n";
    let dir = Dir::new("two-crashes");
    let (store, path) = open_store(toml, &dir, &line(0, "INF", "WEB01", "x"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    for second in [20, 80, 140, 200] {
        append(&path, &line(second, "FTL", "WEB01", "Host terminated unexpectedly"));
    }
    append(&path, &line(210, "INF", "WEB02", "tick"));
    refresh_without_answers(&store, &mut session, &path, |s| s.anomalies_error = busy());
    append(&path, &line(215, "INF", "WEB02", "tick"));
    let crashes: Vec<LiveAlert> = refresh(&store, &mut session, &path)
        .alerts
        .into_iter()
        .filter(|a| a.kind == "crash")
        .collect();
    assert_eq!((crashes.len(), crashes[0].count), (1, 4), "{crashes:?}");
    assert!(
        crashes[0].message.starts_with(&format!("WEB01 crashed at {}", at(200))),
        "{crashes:?}"
    );
    let shown = Query::read(
        &store,
        &debrief_core::ports::ReadQuery::first(crashes[0].evidence_query.clone(), 10),
    )
    .unwrap();
    assert_eq!(shown.counted(), Ok(4));
}

#[test]
fn two_rules_with_one_name_are_refused() {
    let rule = "[[live.rule]]\nname = 'errors'\nwhen = 'level = \"Error\"'\n";
    let said = Profile::from_toml(&format!("{rule}{rule}"))
        .unwrap()
        .live
        .compile()
        .unwrap_err()
        .to_string();
    assert_eq!(said, "two live.rule entries are called \"errors\": give one of them another name");
}

#[test]
fn a_fault_that_stays_is_told_when_it_begins_and_when_it_ends() {
    let (_dir, store, _path, mut session) = one_falls_silent("staying-fault");
    let nothing = TailAppend::default();
    let mut failing = Delegating::new(&store);
    failing.summary_error = busy();
    let began = session.after_refresh(&failing, &nothing, &options());
    assert_eq!(told(&began), ["live alerts can't look at the events: busy: reading in"]);
    for _ in 0..3 {
        assert!(
            session.after_refresh(&failing, &nothing, &options()).is_empty(),
            "no event for the window either"
        );
    }
    let ended = session.after_refresh(&store, &nothing, &options());
    assert_eq!(
        told(&ended),
        ["live alerts can look at the events again, after 4 refreshes without"]
    );
    assert!(session.after_refresh(&store, &nothing, &options()).is_empty());
}

#[test]
fn too_many_instances_are_named_again_when_they_had_been_fewer_in_between() {
    let many = |second: u32| -> String { (0..2_001).map(|i| line(second, "INF", &format!("M{i:04}"), "tick")).collect() };
    let toml = "[instance]\nkey = [\"MachineName\"]\n[live]\nsilence_after = \"20s\"\nwindow = \"1m\"\ncooldown = \"10s\"\n";
    let dir = Dir::new("down-and-up");
    let (store, path) = open_store(toml, &dir, &many(0));
    let mut session = Live::default();
    session.start(&store).unwrap();
    let mut told = Vec::new();
    for (second, more) in [
        (1, true),
        (5, false),
        (9, false),
        (300, false),
        (600, false),
        (610, true),
        (640, false),
    ] {
        append(&path, &if more { many(second) } else { line(second, "INF", "alive", "tick") });
        told.push((second, of_kind(&refresh(&store, &mut session, &path), "unwatched").len()));
    }
    assert_eq!(told, [(1, 1), (5, 0), (9, 0), (300, 0), (600, 0), (610, 1), (640, 0)]);
}

#[test]
fn a_rule_does_not_count_what_was_there_before_live_tail_started() {
    let rule = "[[live.rule]]\nname = 'errors'\nwhen = 'level = \"Error\"'\nthreshold = 1\nwindow = \"1m\"\n";
    let dir = Dir::new("old-events");
    let (store, path) = open_store(rule, &dir, &line(5, "ERR", "A", "old"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    // It comes late: the newest time stays what it was.
    append(&path, &line(3, "INF", "A", "late"));
    assert!(of_kind(&refresh(&store, &mut session, &path), "rule").is_empty());
}

#[test]
fn an_empty_store_has_no_newest_time_and_rules_without_a_start_count_the_whole_window() {
    // Nothing loaded: no "now", so no alerts and no newest time.
    let store = WorkspaceStore::new(Workspace::new(Profile::default_profile()).unwrap());
    let mut session = Live::default();
    let r = session.after_refresh(&store, &TailAppend::default(), &TailOptions::default());
    assert!(r.alerts.is_empty() && r.newest_ts.is_none());

    // A session that was never started has no baseline: a rule counts everything in its window.
    let toml = "[[live.rule]]\nname = 'errors'\nwhen = 'level = \"Error\"'\nthreshold = 2\nwindow = \"1m\"\nseverity = \"warning\"\n";
    let dir = Dir::new("nobaseline");
    let history: String = (0..3).map(|i| line(i, "ERR", "WEB01", "boom")).collect();
    let (store, path) = open_store(toml, &dir, &history);
    let mut never_started = Live::default();
    append(&path, &line(5, "INF", "WEB01", "tick"));
    let r = refresh(&store, &mut never_started, &path);
    let alert = r
        .alerts
        .iter()
        .find(|a| a.rule.as_deref() == Some("errors"))
        .expect("history counts without a baseline");
    assert_eq!(alert.severity, Severity::Warning);
    assert!(alert.message.contains("3 matching events"), "{}", alert.message);
}

#[test]
fn many_refreshes_keep_a_bounded_rate_history() {
    let dir = Dir::new("rate");
    let (store, path) = open_store("", &dir, &line(0, "INF", "A", "x"));
    let mut session = Live::default();
    session.start(&store).unwrap();
    for i in 1..=80 {
        append(&path, &line(i, "INF", "A", "x"));
        refresh(&store, &mut session, &path);
        session.status(&store, |_| WatchMode::Events).unwrap();
    }
    let st = session.status(&store, |_| WatchMode::Events).unwrap();
    assert_eq!(st.totals.records, 81);
    // 64 samples of one line each within the window: 6.4 lines per second.
    assert!((st.files[0].lines_per_sec - 6.4).abs() < 0.2, "{}", st.files[0].lines_per_sec);
    assert_eq!(st.files[0].size.max(1), st.files[0].size);
}

#[test]
fn a_source_that_cannot_be_dropped_with_its_deleted_file_is_logged_and_the_refresh_goes_on() {
    let dir = Dir::new("drop-fails");
    let (store, path) = open_store("", &dir, &line(1, "INF", "WEB01", "first"));
    let mut failing = Delegating::new(&store);
    failing.remove_source_error = Some(debrief_core::ports::StoreError::Busy("importing".into()));
    let mut session = Live::default();
    let appended = TailAppend {
        deleted: vec![0],
        ..TailAppend::default()
    };
    let options = TailOptions {
        deleted_files: debrief_core::workspace::DeletedFiles::Drop,
        detect_every_ms: 0,
        ..TailOptions::default()
    };
    let report = session.after_refresh(&failing, &appended, &options);
    // The failure is reported by the log only: the file is still marked deleted and the source is still there.
    assert_eq!(report.deleted, vec![0]);
    assert!(report
        .file_states
        .iter()
        .any(|c| c.source_id == 0 && c.state == TailFileState::Deleted));
    assert!(store.summary().unwrap().sources.iter().any(|s| s.id == 0));
    assert!(path.exists());
}
