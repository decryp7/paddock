#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Local days end to end: the agent runs in a zone eight hours from UTC (the fake platform's zone port), and today's
//! issue score, the history's crash days, quiet hours, "until tomorrow", maintenance windows, learned baselines and a
//! the local time all follow that zone, never the UTC date. Each test fails when the agent reads UTC.

use dyno_agent::cli::{ask, connect};
use dyno_agent::paths::Dirs;
use dyno_agent::Running;
use dyno_core::alarms::{ChangeKind, Shelf, ShelveFor};
use dyno_core::extras::maintenance::{Weekday, Window};
use dyno_core::history::{HistoryPoint, HistoryRange, Tier};
use dyno_core::issues::IssuesQuery;
use dyno_core::protocol::{LiveDetail, Message, Reply, Request};
use dyno_core::time::{day_start, local_minute, next_day_start, to_local, FixedZone, Timestamp, DAY, HOUR, MINUTE};
use dyno_platform::fake::{process, quiet_sample, Fake};
use paddock_ipc::BodyPeer;
use std::sync::Arc;
use std::time::Duration;

mod common;
use common::{full_disk_sample, wait_for_alarm};

/// UTC+8 (Singapore, no daylight saving): every local midnight is 16:00 UTC, never a UTC midnight.
const ZONE: FixedZone = FixedZone(480);

struct Harness {
    running: Option<Running>,
    fake: Fake,
    dirs: Dirs,
    _tmp: paddock_testkit::PrivateTemp,
}

impl Harness {
    /// The agent over the fake in [`ZONE`], with `first` as the sample it reads from the start.
    fn start(first: Option<dyno_core::metrics::SystemSample>) -> Harness {
        Self::start_in(ZONE, first)
    }

    fn start_in(zone: FixedZone, first: Option<dyno_core::metrics::SystemSample>) -> Harness {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let dirs = Dirs::at(tmp.path().join("data"));
        let fake = Fake::new();
        fake.add_process(process(100, "calm", 1.0));
        if let Some(s) = first {
            fake.push_sample(s);
        }
        let mut platform = fake.platform();
        platform.zone = Arc::new(zone);
        let running = Running::start(dirs.clone(), platform, Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
        Harness {
            running: Some(running),
            fake,
            dirs,
            _tmp: tmp,
        }
    }

    fn client(&self) -> BodyPeer<Message> {
        connect(&self.dirs).unwrap().0
    }

    fn shared(&self) -> Arc<dyno_agent::agent::Shared> {
        self.running.as_ref().unwrap().shared.clone()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(r) = self.running.take() {
            r.stop();
        }
    }
}

fn now() -> Timestamp {
    dyno_agent::agent::now()
}

/// `f` of the time before and after a request: the request saw one of them, even across a local midnight.
fn either(before: Timestamp, after: Timestamp, f: impl Fn(Timestamp) -> Timestamp) -> [Timestamp; 2] {
    [f(before), f(after)]
}

fn settings(peer: &BodyPeer<Message>) -> dyno_core::settings::Settings {
    let Reply::Settings(s) = ask(peer, Request::Settings).unwrap() else {
        panic!("settings")
    };
    *s
}

fn save(peer: &BodyPeer<Message>, s: dyno_core::settings::Settings) {
    ask(
        peer,
        Request::SaveSettings {
            settings: Box::new(s),
            base_revision: None,
        },
    )
    .unwrap();
}

/// Minutes `m` around the current local minute, wrapping past midnight.
fn around_local_now(m: i32) -> (u16, u16) {
    let at = i32::from(local_minute(now(), &ZONE));
    ((at - m).rem_euclid(1_440) as u16, (at + m).rem_euclid(1_440) as u16)
}

#[test]
fn todays_issue_score_and_the_crash_chart_start_at_local_midnight() {
    let h = Harness::start(None);
    // Without a log of crashes only one that was seen makes a chart.
    let crash = dyno_core::issues::Issue::new(
        dyno_core::issues::IssueSourceId::MacReports,
        now(),
        dyno_core::issues::IssueKind::AppCrash,
        "editor",
        "editor crashed",
        "",
        "1",
    );
    h.shared().core.lock().unwrap().store.put_issues(&[crash]).unwrap();
    let peer = h.client();
    let before = now();
    let Reply::Issues(o) = ask(
        &peer,
        Request::Issues {
            query: IssuesQuery { days: 1 },
        },
    )
    .unwrap() else {
        panic!("issues")
    };
    let after = now();
    assert!(
        either(before, after, |t| day_start(t, &ZONE)).contains(&o.from),
        "today starts at local midnight: {o:?}"
    );
    assert_eq!(o.from.millis().rem_euclid(DAY), 16 * HOUR, "a local midnight in UTC+8 is 16:00 UTC");

    let Reply::History(hist) = ask(
        &peer,
        Request::History {
            range: HistoryRange::Week,
            end: None,
        },
    )
    .unwrap() else {
        panic!("history")
    };
    let days = hist.crashes.value().expect("the crashes were counted");
    let first = days.seen.first().expect("a crash count per day").day;
    assert_eq!(first, day_start(hist.from, &ZONE));
    assert!(
        days.seen.iter().all(|d| d.day.millis().rem_euclid(DAY) == 16 * HOUR),
        "{:?}",
        hist.crashes
    );
}

#[test]
fn quiet_hours_and_until_tomorrow_follow_the_local_clock() {
    let h = Harness::start(None);
    let peer = h.client();
    // Quiet for the hour around the local time now, which is eight hours away from the UTC time.
    let mut s = settings(&peer);
    let (start, end) = around_local_now(60);
    s.alarms.quiet.enabled = true;
    s.alarms.quiet.start_minute = start;
    s.alarms.quiet.end_minute = end;
    save(&peer, s);
    ask(
        &peer,
        Request::Subscribe {
            detail: LiveDetail::Summary,
        },
    )
    .unwrap();
    // Low, but not so low that the alarm is a critical one, which the quiet hours let through.
    let mut low = full_disk_sample();
    low.disks[0].free = 5 << 30;
    h.fake.push_sample(low);
    let alarm = wait_for_alarm(&peer);
    let Reply::AlarmChanges(log) = ask(
        &peer,
        Request::AlarmHistory {
            alarm_id: Some(alarm.id),
            limit: 10,
        },
    )
    .unwrap() else {
        panic!("changes")
    };
    let raised = log.iter().find(|c| c.kind == ChangeKind::Raised).expect("the raise is logged");
    assert!(!raised.notify, "raised inside the local quiet hours: no notification");

    let before = now();
    let Reply::Alarms(changed) = ask(
        &peer,
        Request::ShelveAlarm {
            id: alarm.id,
            until: ShelveFor::UntilTomorrow,
        },
    )
    .unwrap() else {
        panic!("alarms")
    };
    let after = now();
    let Some(Shelf::Until(until)) = changed[0].shelved else {
        panic!("shelved until a time: {:?}", changed[0].shelved)
    };
    assert!(
        either(before, after, |t| next_day_start(t, &ZONE)).contains(&until),
        "until the next local midnight: {until:?}"
    );
}

#[test]
fn maintenance_windows_are_local_times() {
    let h = Harness::start(None);
    let peer = h.client();
    let mut s = settings(&peer);
    let (start, end) = around_local_now(60);
    s.maintenance.enabled = true;
    s.maintenance.windows = vec![Window {
        days: vec![
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
            Weekday::Sat,
            Weekday::Sun,
        ],
        start_minute: start,
        end_minute: end,
    }];
    save(&peer, s);
    let Reply::Maintenance(m) = ask(&peer, Request::Maintenance).unwrap() else {
        panic!("maintenance")
    };
    assert!(m.open_now, "the window around the local time now is open: {m:?}");
}

#[test]
fn baselines_learn_and_judge_by_the_local_hour() {
    use dyno_core::baseline::State;
    let mut busy = quiet_sample(Timestamp(0));
    busy.cpu.total = 95.0;
    let h = Harness::start(Some(busy));
    let s = h.shared();
    // Four weeks where the CPU is busy only in this local hour of each day and the next (the judgement may come after the
    // hour turns), and quiet otherwise.
    let t = now();
    let hour_of = |at: Timestamp| to_local(at, &ZONE).rem_euclid(DAY) / HOUR;
    let busy_hours = [hour_of(t), (hour_of(t) + 1) % 24];
    {
        let core = dyno_agent::agent::lock(&s.core);
        core.store.set_meta("firstSeen", &t.minus(30 * DAY).millis().to_string()).unwrap();
        for q in 0..(28 * 96) {
            let at = t.minus(28 * DAY).plus(q * 15 * MINUTE);
            let cpu = if busy_hours.contains(&hour_of(at)) { 95.0 } else { 5.0 };
            core.store
                .put_point(
                    Tier::QuarterHour,
                    &HistoryPoint {
                        at,
                        cpu,
                        memory: 50.0,
                        ..Default::default()
                    },
                )
                .unwrap();
        }
    }
    let peer = h.client();
    let mut last = None;
    for _ in 0..100 {
        let Reply::Baselines(o) = ask(&peer, Request::Baselines).unwrap() else {
            panic!("baselines")
        };
        last = o.items.into_iter().find(|i| i.subject == "System" && i.label == "CPU");
        if last.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let cpu = last.expect("a CPU item");
    assert_eq!(cpu.judgement.state, State::Usual, "busy is usual at this local hour: {cpu:?}");
    // The words name the local weekday and part of the day. Learning and judging in UTC would cancel out in the
    // numbers, but not in the words: eight hours always change the part of the day (the longest, nights, is seven).
    let after = now();
    let words = |at: Timestamp| {
        let local = to_local(at, &ZONE);
        let weekday = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"]
            [(local.div_euclid(DAY) + 3).rem_euclid(7) as usize];
        let part = match local.rem_euclid(DAY) / HOUR {
            5..=11 => "mornings",
            12..=16 => "afternoons",
            17..=21 => "evenings",
            _ => "nights",
        };
        format!("Usual for {weekday} {part}")
    };
    assert!([words(t), words(after)].contains(&cpu.judgement.phrase), "{cpu:?}");
}

#[test]
fn the_agents_report_files_name_the_zone_in_use() {
    let h = Harness::start(None);
    let bundle = dyno_agent::diagnostics::collect(&h.shared());
    let zone = bundle
        .files
        .iter()
        .find(|f| f.name == "system/time-zone.json")
        .expect("the time zone file");
    assert!(zone.text.contains("UTC+08:00"), "{}", zone.text);
}

/// A part that can't be read is a note, not a file that says there was nothing.
#[test]
fn what_the_report_files_cannot_read_is_said() {
    let h = Harness::start(None);
    let db = rusqlite::Connection::open(h.shared().dirs.database()).unwrap();
    db.execute_batch("ALTER TABLE activity RENAME TO away; ALTER TABLE alerts RENAME TO away2")
        .unwrap();
    let bundle = dyno_agent::diagnostics::collect(&h.shared());
    for (file, note) in [
        ("activity.json", "What Dyno recorded recently could not"),
        ("alerts.json", "The recent alerts could not"),
    ] {
        assert!(bundle.files.iter().all(|f| f.name != file), "{file}");
        assert!(bundle.notes.iter().any(|n| n.contains(note)), "{:?}", bundle.notes);
    }
}

/// The logs of both processes are the report's own `Logs` section (read from the app's log folder, redacted with the rest); the
/// agent's files hold none, so a harness can never copy a machine's real logs into a report (ER-14).
#[test]
fn the_agents_report_files_hold_no_logs() {
    let h = Harness::start(None);
    let own = h.shared().dirs.logs();
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("paddock-dyno-agent.2026-10-31.log"), "harness line\n").unwrap();
    let bundle = dyno_agent::diagnostics::collect(&h.shared());
    assert!(bundle
        .files
        .iter()
        .all(|f| !f.name.starts_with("logs/") && !f.text.contains("harness line")));
}

/// "By day" on the page Power, east and west of UTC.
#[test]
fn the_days_of_the_energy_report_begin_at_local_midnight() {
    for zone in [ZONE, FixedZone(-300)] {
        let h = Harness::start_in(zone, None);
        let before = now();
        let Reply::Energy(report) = ask(&h.client(), Request::EnergyReport { days: 2 }).unwrap() else {
            panic!("the energy report")
        };
        let today = report.days[1].day_start;
        assert!(
            either(before, now(), |t| day_start(t, &zone)).contains(&today),
            "{zone:?}: {today:?}"
        );
        assert_eq!(report.days[0].day_start, today.minus(DAY));
    }
}
