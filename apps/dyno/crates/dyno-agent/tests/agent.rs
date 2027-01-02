#![allow(clippy::unwrap_used, clippy::expect_used)]

//! The agent end to end over the fake platform: a real IPC connection, a real SQLite file in a temp folder.

use dyno_agent::cli::{ask, ask_within, connect};
use dyno_agent::paths::Dirs;
use dyno_agent::Running;
use dyno_core::history::HistoryRange;
use dyno_core::protocol::{ErrorCode, LiveDetail, LiveUpdate, Message, Reply, Request};
use dyno_core::time::Timestamp;
use dyno_platform::fake::{process, Fake};
use dyno_platform::Platform;
use paddock_ipc::{BodyOptions, BodyPeer};
use paddock_testkit::HANG_GUARD;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

mod common;
use common::{full_disk_sample, wait_for_alarm};

/// Every `log` record of this test binary (its tests run in one process), with its key-values, for the lines that say what the agent
/// did. The agent installs its file log only in `dyno-agent run`; here the facade is captured instead.
fn captured() -> Vec<String> {
    use std::sync::{Mutex, OnceLock};
    struct Capture(Mutex<Vec<String>>);
    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, r: &log::Record) {
            struct V(String);
            impl<'kvs> log::kv::VisitSource<'kvs> for V {
                fn visit_pair(&mut self, k: log::kv::Key<'kvs>, v: log::kv::Value<'kvs>) -> Result<(), log::kv::Error> {
                    self.0.push_str(&format!(" {k}={v}"));
                    Ok(())
                }
            }
            let mut kv = V(String::new());
            let _ = r.key_values().visit(&mut kv);
            self.0.lock().unwrap().push(format!("{}{kv}", r.args(), kv = kv.0));
        }
        fn flush(&self) {}
    }
    static C: OnceLock<&'static Capture> = OnceLock::new();
    let c = C.get_or_init(|| {
        let c: &'static Capture = Box::leak(Box::new(Capture(Mutex::new(Vec::new()))));
        let _ = log::set_logger(c);
        log::set_max_level(log::LevelFilter::Trace);
        c
    });
    c.0.lock().unwrap().clone()
}

/// Prints the agent's log when a test using the [`Harness`] fails (ER-27): an in-process agent installs no file log, so a
/// failure showed only the client's side (CI run 7763).
struct LogOnFailure;

impl Drop for LogOnFailure {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("---- the agent's log ----");
            for line in captured() {
                eprintln!("{line}");
            }
            eprintln!("---- end of the agent's log ----");
        }
    }
}

struct Harness {
    _log: LogOnFailure,
    running: Option<Running>,
    fake: Fake,
    dirs: Dirs,
    _tmp: paddock_testkit::PrivateTemp,
}

impl Harness {
    fn start() -> Harness {
        Harness::start_with(|platform| platform)
    }

    /// Starts the agent over the fake, with `adapt` free to replace ports of the platform first.
    fn start_with(adapt: impl FnOnce(Platform) -> Platform) -> Harness {
        Harness::start_seeded(|_| {}, adapt)
    }

    /// Like [`Harness::start_with`], with `seed` free to set the fake machine up before the agent first looks at it.
    fn start_seeded(seed: impl FnOnce(&Fake), adapt: impl FnOnce(Platform) -> Platform) -> Harness {
        // Install the capture before the agent starts, so its first lines are kept.
        let _ = captured();
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let dirs = Dirs::at(tmp.path().join("data"));
        let fake = Fake::new();
        for (pid, name, cpu) in [(100, "busy", 60.0), (101, "calm", 1.0), (102, "launchd", 0.1)] {
            fake.add_process(process(pid, name, cpu));
        }
        seed(&fake);
        let running = Running::start(dirs.clone(), adapt(fake.platform()), Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
        Harness {
            _log: LogOnFailure,
            running: Some(running),
            fake,
            dirs,
            _tmp: tmp,
        }
    }

    fn client(&self) -> BodyPeer<Message> {
        connect(&self.dirs).unwrap().0
    }

    fn subscriber(&self, detail: LiveDetail) -> (BodyPeer<Message>, Receiver<LiveUpdate>) {
        let d = dyno_agent::discovery::Discovery::read(&self.dirs.discovery()).unwrap();
        let conn = dyno_agent::wire::connect(&d.endpoint, &d.token().unwrap()).unwrap();
        let (tx, rx) = channel();
        let peer = BodyPeer::start(
            conn,
            BodyOptions::new("the agent").on_push(move |m| {
                if let Message::Live(l) = m {
                    let _ = tx.send(*l);
                }
            }),
        )
        .unwrap();
        ask(&peer, Request::Subscribe { detail }).unwrap();
        (peer, rx)
    }

    /// A connection that keeps every alarm, alert and activity push it receives.
    fn event_pushes(&self) -> (BodyPeer<Message>, Receiver<Message>) {
        let d = dyno_agent::discovery::Discovery::read(&self.dirs.discovery()).unwrap();
        let conn = dyno_agent::wire::connect(&d.endpoint, &d.token().unwrap()).unwrap();
        let (tx, rx) = channel();
        let peer = BodyPeer::start(
            conn,
            BodyOptions::new("the agent").on_push(move |m| {
                if matches!(m, Message::Alarm(_) | Message::Alert(_) | Message::Activity(_)) {
                    let _ = tx.send(m);
                }
            }),
        )
        .unwrap();
        ask(
            &peer,
            Request::Subscribe {
                detail: LiveDetail::Summary,
            },
        )
        .unwrap();
        (peer, rx)
    }
}

/// Waits for the data folder's lock to be free again. A test that forks (the child that has not exec'd yet) holds a copy of
/// every open lock file until it execs, so a lock can outlive its agent for a moment; the wait is on that condition, with a
/// hang guard only a lost lock reaches.
fn wait_until_free(dirs: &Dirs) {
    paddock_testkit::wait_until("the lock of the data folder to be free", || !dyno_agent::instance::is_held(dirs));
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(r) = self.running.take() {
            r.stop();
        }
    }
}

#[test]
fn a_subscriber_gets_live_updates_with_processes_only_when_it_asks() {
    let h = Harness::start();
    let (_p, rx) = h.subscriber(LiveDetail::Processes);
    let live = rx.recv_timeout(HANG_GUARD).expect("a live update");
    assert!(live.processes.as_ref().is_some_and(|p| p.len() == 3));
    assert!(live.groups.is_some());
    assert!(live.overhead.sampling_interval_ms >= 500);
    let (_q, summary) = h.subscriber(LiveDetail::Summary);
    let s = summary.recv_timeout(HANG_GUARD).expect("a summary update");
    assert!(s.processes.is_none() && s.groups.is_none());
    assert!(!s.top_cpu.is_empty());
}

// The menu bar icons alone (no window open) used to subscribe at the summary level, so the process table was read every
// 2 s for nobody (docs/benchmarks.md 2026-11-03). A tray subscriber gets the system numbers at the user's pace and the
// process table at the unwatched pace, and a window's summary still wins over it.
#[test]
fn a_tray_subscriber_keeps_the_system_pace_and_the_process_table_slows_down() {
    let h = Harness::start();
    let (_t, tray) = h.subscriber(LiveDetail::Tray);
    let wanted = dyno_core::settings::Settings::default().sampling;
    let slow = loop {
        let l = tray.recv_timeout(HANG_GUARD).expect("a tray update");
        assert!(l.processes.is_none() && l.groups.is_none(), "the tray gets no process list");
        if l.overhead.process_interval_ms == dyno_core::sampling::UNWATCHED_PROCESS_MS {
            break l;
        }
    };
    assert_eq!(slow.overhead.sampling_interval_ms, wanted.interval_ms);
    let (_s, summary) = h.subscriber(LiveDetail::Summary);
    loop {
        let l = summary.recv_timeout(HANG_GUARD).expect("a summary update");
        if l.overhead.process_interval_ms == wanted.process_interval_ms {
            break;
        }
    }
}

#[test]
fn other_users_processes_are_folded_into_one_row_in_the_live_update() {
    // Both are on the fake machine before the agent first looks at it: adding them one by one to a running agent let a sample land
    // between the two adds (a count of 1 on the first update that had other users at all).
    let h = Harness::start_seeded(
        |fake| {
            for pid in [200, 201] {
                let mut p = process(pid, "theirs", 3.0);
                p.owner = dyno_core::process::Owner::Other;
                fake.add_process(p);
            }
        },
        |platform| platform,
    );
    let (_p, rx) = h.subscriber(LiveDetail::Processes);
    let live = loop {
        let l = rx.recv_timeout(HANG_GUARD).expect("a live update");
        if l.other_users.is_some() {
            break l;
        }
    };
    let other = live.other_users.unwrap();
    assert_eq!(other.count, 2);
    let listed = live.processes.unwrap();
    assert!(
        listed.iter().all(|p| p.owner != dyno_core::process::Owner::Other),
        "folded ones are not listed"
    );
    assert_eq!(listed.len(), 3);
}

#[test]
fn settings_round_trip_and_survive_a_restart() {
    let h = Harness::start();
    let peer = h.client();
    let Reply::Settings(mut s) = ask(&peer, Request::Settings).unwrap() else {
        panic!("settings")
    };
    s.launch_at_login = true;
    s.sampling.interval_ms = 700;
    ask(
        &peer,
        Request::SaveSettings {
            settings: s,
            base_revision: None,
        },
    )
    .unwrap();
    let Reply::Settings(back) = ask(&peer, Request::Settings).unwrap() else {
        panic!("settings")
    };
    assert!(back.launch_at_login && back.sampling.interval_ms == 700);
    let saved = std::fs::read_to_string(h.dirs.settings()).unwrap();
    assert!(saved.contains("\"launchAtLogin\": true"));
}

#[test]
fn an_alert_rule_is_added_changed_and_deleted_without_touching_the_other_settings() {
    use dyno_core::alarms::custom::{CustomAlertRule, CustomMetric, CustomOp};
    use dyno_core::health::Severity;
    let h = Harness::start();
    let peer = h.client();
    let rule = |limit: f64| CustomAlertRule {
        id: "busy".into(),
        name: "Busy".into(),
        metric: CustomMetric::CpuTotal,
        op: CustomOp::Above,
        limit,
        for_secs: 30,
        severity: Severity::Warning,
        enabled: true,
    };
    let Reply::Settings(before) = ask(&peer, Request::Settings).unwrap() else {
        panic!("settings")
    };
    let Reply::Settings(added) = ask(&peer, Request::UpsertAlertRule { rule: rule(90.0) }).unwrap() else {
        panic!("settings")
    };
    assert_eq!(added.custom_alerts.len(), 1);
    let Reply::Settings(changed) = ask(&peer, Request::UpsertAlertRule { rule: rule(80.0) }).unwrap() else {
        panic!("settings")
    };
    assert_eq!((changed.custom_alerts.len(), changed.custom_alerts[0].limit), (1, 80.0));
    assert_eq!(changed.sampling, before.sampling);
    let saved = std::fs::read_to_string(h.dirs.settings()).unwrap();
    assert!(saved.contains("\"busy\""));
    // Advice about a rule calls it as the person does.
    let named = CustomAlertRule {
        name: "Übertemperatur".into(),
        ..rule(80.0)
    };
    ask(&peer, Request::UpsertAlertRule { rule: named }).unwrap();
    {
        let shared = h.running.as_ref().unwrap().shared.clone();
        let mut core = dyno_agent::agent::lock(&shared.core);
        let core = &mut *core;
        for n in 0..dyno_core::alarms::stats::MIN_OCCURRENCES {
            let raised = dyno_core::alarms::AlarmEvent::Raise {
                rule: "threshold:busy".into(),
                key: format!("threshold:busy:{n}"),
                severity: Severity::Warning,
                title: "t".into(),
                detail: String::new(),
                value: None,
                metric: None,
                ttl_ms: None,
                at: dyno_agent::agent::now(),
            };
            core.alarms.try_apply(&core.store, raised).unwrap();
        }
    }
    let Reply::AlarmStats(stats) = ask(&peer, Request::AlarmStats).unwrap() else {
        panic!("stats")
    };
    let advice = &stats.suggestions[0].message;
    assert!(advice.starts_with("“Übertemperatur” went off 10 times"), "the advice: {advice}");
    // Its mute goes with it, and one that is left over from somewhere never silences a new rule.
    let mute = || {
        let rule = "threshold:busy".to_owned();
        ask(&peer, Request::MuteRule { rule, muted: true }).unwrap();
    };
    let muted = || match ask(&peer, Request::AlarmStats).unwrap() {
        Reply::AlarmStats(stats) => stats.muted,
        other => panic!("{other:?}"),
    };
    mute();
    ask(&peer, Request::UpsertAlertRule { rule: rule(70.0) }).unwrap();
    assert_eq!(muted(), ["threshold:busy"], "a changed rule stays muted");
    ask(&peer, Request::DeleteAlertRule { id: "busy".into() }).unwrap();
    assert!(muted().is_empty());
    mute();
    ask(&peer, Request::UpsertAlertRule { rule: rule(80.0) }).unwrap();
    assert!(muted().is_empty());
    let mut bad = rule(1.0);
    bad.id = "not valid".into();
    assert!(ask(&peer, Request::UpsertAlertRule { rule: bad }).is_err());
    assert!(ask(&peer, Request::DeleteAlertRule { id: "nope".into() }).is_err());
    let Reply::Settings(gone) = ask(&peer, Request::DeleteAlertRule { id: "busy".into() }).unwrap() else {
        panic!("settings")
    };
    assert!(gone.custom_alerts.is_empty());
}

/// The disk refuses the write. Whoever changed something hears that and why, and nothing works by a setting that is gone after a restart.
#[test]
fn a_change_that_cannot_be_written_to_disk_is_refused_and_changes_nothing() {
    use dyno_core::alarms::custom::{CustomAlertRule, CustomMetric, CustomOp};
    use dyno_core::widgets::SurfaceEdit;
    use paddock_widgets::Edit;
    let h = Harness::start();
    let peer = h.client();
    let settings = || match ask(&peer, Request::Settings).unwrap() {
        Reply::Settings(s) => *s,
        other => panic!("{other:?}"),
    };
    let rule = |id: &str| CustomAlertRule {
        id: id.into(),
        name: "Busy".into(),
        metric: CustomMetric::CpuTotal,
        op: CustomOp::Above,
        limit: 90.0,
        for_secs: 30,
        severity: dyno_core::health::Severity::Warning,
        enabled: true,
    };
    ask(&peer, Request::UpsertAlertRule { rule: rule("kept") }).unwrap();
    let before = settings();
    // A folder with something in it stands where the file belongs. No system writes a file over that.
    let file = h.dirs.settings();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("in the way"), "").unwrap();
    let mut other = before.clone();
    other.sampling.interval_ms = 700;
    let id = paddock_widgets::PlacementId::new("cpu-memory").unwrap();
    let changes = [
        Request::SaveSettings {
            settings: Box::new(other),
            base_revision: None,
        },
        Request::UpsertAlertRule { rule: rule("new") },
        Request::DeleteAlertRule { id: "kept".into() },
        Request::EditWidgetLayout {
            edit: SurfaceEdit::Popover(Edit::Remove { id }),
            base_revision: None,
        },
    ];
    for change in &changes {
        let why = ask(&peer, change.clone()).unwrap_err();
        assert!(why.starts_with("Dyno could not save the change, so nothing was changed: "), "{why}");
        assert_eq!(settings(), before, "{change:?}");
    }
    std::fs::remove_dir_all(&file).unwrap();
    for change in changes {
        ask(&peer, change).unwrap();
    }
    assert!(std::fs::read_to_string(&file).unwrap().contains("\"intervalMs\": 700"));
}

/// Dyno ADR 0034: a window's copy of the settings, taken before an alert rule was added, is refused when it is saved with the revision it
/// was taken at, and the rule stays. Saving at the current revision works and moves the revision on.
#[test]
fn a_settings_save_taken_before_another_change_is_refused_as_stale_and_loses_nothing() {
    let h = Harness::start();
    let peer = h.client();
    let Reply::Settings(s0) = ask(&peer, Request::Settings).unwrap() else {
        panic!("settings")
    };
    let rule = dyno_core::alarms::custom::CustomAlertRule {
        id: "r1".into(),
        name: "R1".into(),
        metric: dyno_core::alarms::custom::CustomMetric::CpuTotal,
        op: dyno_core::alarms::custom::CustomOp::Above,
        limit: 90.0,
        for_secs: 0,
        severity: dyno_core::health::Severity::Warning,
        enabled: true,
    };
    ask(&peer, Request::UpsertAlertRule { rule }).unwrap();
    let mut changed = (*s0).clone();
    changed.launch_at_login = !changed.launch_at_login;
    let code = ask_code(
        &peer,
        Request::SaveSettings {
            settings: Box::new(changed.clone()),
            base_revision: Some(s0.revision),
        },
    );
    assert_eq!(code, ErrorCode::Stale);
    let Reply::Settings(now) = ask(&peer, Request::Settings).unwrap() else {
        panic!("settings")
    };
    assert_eq!(now.custom_alerts.len(), 1, "the rule is kept");
    assert_eq!(now.launch_at_login, s0.launch_at_login, "the refused save changed nothing");
    // The window reloads and saves again at the new revision.
    let Reply::Settings(saved) = ask(
        &peer,
        Request::SaveSettings {
            settings: Box::new(changed),
            base_revision: Some(now.revision),
        },
    )
    .unwrap() else {
        panic!("settings")
    };
    assert_eq!(
        saved.custom_alerts.len(),
        1,
        "alert rules are the agent's, whatever the window's copy holds"
    );
    assert_eq!(saved.revision, now.revision + 1);
}

#[test]
fn history_comes_back_in_the_shape_the_app_expects() {
    let h = Harness::start();
    let (peer, rx) = h.subscriber(LiveDetail::Summary);
    rx.recv_timeout(HANG_GUARD).unwrap();
    for range in [HistoryRange::Hour, HistoryRange::Day, HistoryRange::Week, HistoryRange::Month] {
        let Reply::History(hist) = ask(&peer, Request::History { range, end: None }).unwrap() else {
            panic!("history")
        };
        assert_eq!(hist.range, range);
        assert!(hist.to.since(hist.from) > 0);
    }
    let Reply::History(hour) = ask(
        &peer,
        Request::History {
            range: HistoryRange::Hour,
            end: None,
        },
    )
    .unwrap() else {
        panic!("history")
    };
    assert!(!hour.points.is_empty(), "the first tick wrote a raw point");
    let _ = Timestamp(0);
}

/// The place is that of the very process that was meant. A number that another process has by now leads nowhere.
#[test]
fn a_program_is_shown_in_its_folder_only_while_it_is_known() {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    let fake = Fake::new();
    let (busy, calm) = (process(100, "busy", 60.0), process(101, "calm", 1.0));
    let mut without = process(102, "launchd", 0.1);
    without.exe = None;
    let mut before = process(100, "older", 60.0);
    before.started = dyno_core::process::Measured::Value(Timestamp(7));
    let gone = process(103, "gone", 1.0);
    let [calm_is, none_is, before_is, gone_is] = [&calm, &without, &before, &gone].map(|p| p.reference());
    let place = PathBuf::from(calm.exe.clone().unwrap());
    for one in [busy, calm, without] {
        fake.add_process(one);
    }
    let shown = Arc::new(Mutex::new(Vec::new()));
    let keeps = shown.clone();
    let reveal = move |path: &std::path::Path| {
        keeps.lock().unwrap().push(path.to_path_buf());
        Ok(())
    };
    let running = Running::start(dirs.clone(), fake.platform(), Box::new(fake.clone()), Box::new(reveal)).unwrap();
    let mut h = Harness {
        _log: LogOnFailure,
        running: Some(running),
        fake,
        dirs,
        _tmp: tmp,
    };
    let (peer, rx) = h.subscriber(LiveDetail::Processes);
    let live = rx.recv_timeout(HANG_GUARD).expect("a live update");
    assert_eq!(live.processes.map(|p| p.len()), Some(3));
    for target in [none_is, before_is, gone_is] {
        assert_eq!(ask_code(&peer, Request::OpenLocation { target }), ErrorCode::NotFound, "{target:?}");
    }
    assert!(shown.lock().unwrap().is_empty());
    ask(&peer, Request::OpenLocation { target: calm_is }).unwrap();
    assert_eq!(*shown.lock().unwrap(), [place]);
    drop((peer, rx));
    h.running.take().unwrap().stop();
}

#[test]
fn unknown_things_are_not_found() {
    let h = Harness::start();
    let peer = h.client();
    let e = ask(&peer, Request::WeeklyReport { weeks_ago: 500 }).unwrap_err();
    assert!(e.contains("at most"), "{e}");
    assert!(matches!(ask(&peer, Request::Lockers { path: "relative/path".into() }), Err(m) if m.contains("full path")));
    assert!(ask(
        &peer,
        Request::DiffSnapshots {
            before: "a".into(),
            after: "b".into()
        }
    )
    .is_err());
    let Reply::Snapshot(info) = ask(&peer, Request::TakeSnapshot { label: "before".into() }).unwrap() else {
        panic!("snap")
    };
    assert_eq!(info.label, "before");
    let Reply::Plugins(p) = ask(&peer, Request::Plugins).unwrap() else {
        panic!("plugins")
    };
    assert!(p.is_empty());
    let _ = ErrorCode::NotFound;
}

#[test]
fn shutdown_removes_the_discovery_file_and_a_second_agent_is_not_needed() {
    let mut h = Harness::start();
    let peer = h.client();
    assert!(h.dirs.discovery().exists());
    // The agent may close the connection as it stops, before or after the reply arrives: both are a clean shutdown.
    let _ = ask(&peer, Request::Shutdown);
    let running = h.running.take().unwrap();
    paddock_testkit::wait_until("the agent to stop", || running.stopped());
    running.stop();
    assert!(!h.dirs.discovery().exists(), "the file goes away with the agent");
    assert!(connect(&h.dirs).is_err());
}

#[test]
fn a_wrong_token_is_refused_and_the_agent_keeps_serving() {
    let h = Harness::start();
    let d = dyno_agent::discovery::Discovery::read(&h.dirs.discovery()).unwrap();
    let bad = paddock_ipc::Token::from_bytes([1; 32]);
    assert!(dyno_agent::wire::connect(&d.endpoint, &bad).is_err());
    let peer = h.client();
    ask(&peer, Request::Settings).unwrap();
}

/// ER-14: the agent reads the sockets, names and traffic through the platform's ports, so a test agent over the fake sees
/// exactly the fake's sockets and never the machine's (a real socket lister inspects every process's descriptors).
#[test]
fn the_network_page_shows_the_platforms_sockets_and_nothing_of_the_machine() {
    use dyno_core::network::{NetworkQuery, Proto, SocketRow, SocketState};
    let h = Harness::start_seeded(
        |fake| {
            fake.with(|s| {
                s.sockets.push(SocketRow {
                    proto: Proto::Tcp,
                    local: std::net::IpAddr::from([10, 1, 2, 3]),
                    local_port: 4_242,
                    remote: None,
                    state: SocketState::Listen,
                    pid: Some(100),
                    inode: None,
                });
            });
        },
        |platform| platform,
    );
    let peer = h.client();
    let Reply::Network(n) = ask(
        &peer,
        Request::Network {
            query: NetworkQuery {
                show_loopback: true,
                ..NetworkQuery::default()
            },
        },
    )
    .unwrap() else {
        panic!("network")
    };
    assert_eq!(n.listeners.len(), 1, "{:?}", n.listeners);
    assert_eq!(n.listeners[0].port, 4_242);
    assert!(n.connections.is_empty());
}

#[test]
fn the_inventory_is_read_once_and_cached() {
    let h = Harness::start();
    let peer = h.client();
    let Reply::Inventory(a) = ask_within(&peer, Request::Inventory, HANG_GUARD).unwrap() else {
        panic!("inventory")
    };
    assert!(!a.os.is_empty());
    assert!(a.memory.value().unwrap().total() > 0);
    let Reply::Inventory(b) = ask_within(&peer, Request::Inventory, HANG_GUARD).unwrap() else {
        panic!("inventory")
    };
    assert_eq!(*a, *b);
}

#[test]
fn a_low_disk_alert_raises_one_alarm_that_can_be_acknowledged_noted_shelved_and_muted() {
    use dyno_core::alarms::{AlarmFilter, AlarmState, ShelveFor};
    let h = Harness::start();
    let (_watching, pushes) = h.event_pushes();
    h.fake.push_sample(full_disk_sample());
    let peer = h.client();
    ask(
        &peer,
        Request::Subscribe {
            detail: LiveDetail::Summary,
        },
    )
    .unwrap();
    let alarm = wait_for_alarm(&peer);
    assert_eq!(alarm.rule, "alert:lowDisk");
    // Every connected window is told: the alert, and the alarm's raise with its notification.
    let (mut alert, mut raised) = (false, false);
    while !(alert && raised) {
        match pushes.recv_timeout(HANG_GUARD).expect("the alert and the alarm are pushed") {
            Message::Alert(a) => alert |= a.kind == dyno_core::alerts::AlertKind::LowDisk,
            Message::Alarm(c) => raised |= c.alarm.id == alarm.id && c.notify && c.kind == dyno_core::alarms::ChangeKind::Raised,
            _ => {}
        }
    }
    assert_eq!(alarm.state, AlarmState::Active);
    assert_eq!(alarm.severity, dyno_core::health::Severity::Critical);

    // Ack + note.
    let Reply::Alarms(changed) = ask(&peer, Request::AcknowledgeAlarms { ids: vec![alarm.id] }).unwrap() else {
        panic!("alarms")
    };
    assert_eq!(changed[0].state, AlarmState::Acknowledged);
    ask(
        &peer,
        Request::NoteAlarm {
            id: alarm.id,
            text: "freed space on Monday".into(),
        },
    )
    .unwrap();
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
    assert!(log.len() >= 3, "raised, acknowledged and noted are logged: {log:?}");

    // Shelve hides it from the default list; unshelve brings it back.
    ask(
        &peer,
        Request::ShelveAlarm {
            id: alarm.id,
            until: ShelveFor::OneHour,
        },
    )
    .unwrap();
    let Reply::AlarmList(dyno_core::alarms::AlarmList { alarms: visible, .. }) = ask(
        &peer,
        Request::Alarms {
            filter: AlarmFilter::default(),
        },
    )
    .unwrap() else {
        panic!("alarms")
    };
    assert!(visible.is_empty());
    ask(&peer, Request::UnshelveAlarm { id: alarm.id }).unwrap();
    let Reply::AlarmList(dyno_core::alarms::AlarmList { alarms: visible, .. }) = ask(
        &peer,
        Request::Alarms {
            filter: AlarmFilter::default(),
        },
    )
    .unwrap() else {
        panic!("alarms")
    };
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].notes[0].text, "freed space on Monday");

    ask(
        &peer,
        Request::MuteRule {
            rule: "alert:lowDisk".into(),
            muted: true,
        },
    )
    .unwrap();
    let Reply::AlarmStats(stats) = ask(&peer, Request::AlarmStats).unwrap() else {
        panic!("stats")
    };
    assert_eq!(stats.open, 1);

    // Bad input is refused with a message.
    for bad in [
        Request::AcknowledgeAlarms { ids: vec![] },
        Request::ShelveAlarm {
            id: alarm.id,
            until: ShelveFor::Custom(Timestamp(1)),
        },
        Request::NoteAlarm {
            id: alarm.id,
            text: "  ".into(),
        },
        Request::MuteRule {
            rule: String::new(),
            muted: true,
        },
    ] {
        assert!(ask(&peer, bad).is_err());
    }
    for missing in [
        Request::UnshelveAlarm { id: 9_999 },
        Request::NoteAlarm {
            id: 9_999,
            text: "x".into(),
        },
        Request::ShelveAlarm {
            id: 9_999,
            until: ShelveFor::OneHour,
        },
    ] {
        assert!(ask(&peer, missing).is_err());
    }
}

#[test]
fn alarms_survive_an_agent_restart() {
    let mut h = Harness::start();
    h.fake.push_sample(full_disk_sample());
    let peer = h.client();
    ask(
        &peer,
        Request::Subscribe {
            detail: LiveDetail::Summary,
        },
    )
    .unwrap();
    let before = wait_for_alarm(&peer);
    ask(
        &peer,
        Request::MuteRule {
            rule: "alert:lowDisk".into(),
            muted: true,
        },
    )
    .unwrap();
    drop(peer);
    h.running.take().unwrap().stop();
    wait_until_free(&h.dirs);
    let fake = Fake::new();
    let running = Running::start(h.dirs.clone(), fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
    h.running = Some(running);
    let peer = h.client();
    let after = wait_for_alarm(&peer);
    assert_eq!(after.id, before.id);
    assert_eq!(after.key, before.key);
    // The mute survived too: a new raise of the same rule would be muted (checked via a fresh engine in dyno-core).
    let Reply::AlarmChanges(log) = ask(&peer, Request::AlarmHistory { alarm_id: None, limit: 50 }).unwrap() else {
        panic!("changes")
    };
    assert!(!log.is_empty());
}

/// An own rule whose value is normal again after a restart, and an alarm that was shelved until the computer restarts.
#[test]
fn an_agent_goes_on_with_the_alarms_of_its_last_run() {
    use dyno_core::alarms::custom::{CustomAlertRule, CustomMetric, CustomOp};
    use dyno_core::alarms::{Alarm, AlarmState, Shelf, ShelveFor};
    let mut h = Harness::start();
    let mut busy = dyno_platform::fake::quiet_sample(Timestamp(0));
    busy.cpu.total = 95.0;
    h.fake.push_sample(busy);
    let peer = h.client();
    let rule = CustomAlertRule {
        id: "busy".into(),
        name: "Busy".into(),
        metric: CustomMetric::CpuTotal,
        op: CustomOp::Above,
        limit: 90.0,
        for_secs: 0,
        severity: dyno_core::health::Severity::Warning,
        enabled: true,
    };
    ask(&peer, Request::UpsertAlertRule { rule }).unwrap();
    let before = wait_for_alarm(&peer);
    assert_eq!(before.rule, "threshold:busy");
    let until = ShelveFor::UntilReboot;
    ask(&peer, Request::ShelveAlarm { id: before.id, until }).unwrap();
    drop(peer);

    // The next run finds the processor quiet. The computer was not started anew, so the alarm stays shelved.
    let next = |h: &mut Harness| {
        h.running.take().unwrap().stop();
        wait_until_free(&h.dirs);
    };
    let begins = |h: &mut Harness, ends: &dyn Fn(&Alarm) -> bool| {
        let fake = Fake::new();
        fake.push_sample(dyno_platform::fake::quiet_sample(Timestamp(0)));
        let running = Running::start(h.dirs.clone(), fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
        let shared = running.shared.clone();
        h.running = Some(running);
        paddock_testkit::wait_for_seen("the alarm to change", || {
            let alarm = dyno_agent::agent::lock(&shared.core).alarms.all().remove(0);
            if ends(&alarm) {
                Ok(alarm)
            } else {
                Err((alarm.state, alarm.shelved))
            }
        })
    };
    next(&mut h);
    let after = begins(&mut h, &|a| !a.state.holds());
    assert_eq!((after.id, after.state), (before.id, AlarmState::ClearedUnacknowledged));
    assert_eq!(after.shelved, Some(Shelf::UntilReboot));

    // Shelved before this computer was started: it is back.
    next(&mut h);
    let (store, note) = dyno_agent::store::Store::open(&h.dirs.database(), dyno_agent::agent::now()).unwrap();
    assert!(note.is_none(), "{note:?}");
    let long_ago = Alarm {
        shelved_at: Some(Timestamp(1)),
        ..after
    };
    store.put_alarm(&long_ago).unwrap();
    drop(store);
    // And one more that is damaged: Dyno says so once, where it says what it did.
    let raw = rusqlite::Connection::open(h.dirs.database()).unwrap();
    let junk = "INSERT INTO alarms (id, rule, key, state, last_seen, data) VALUES (99, 'r', 'k', 'active', 9, 'junk')";
    raw.execute(junk, []).unwrap();
    drop(raw);
    begins(&mut h, &|a| a.shelved.is_none());
    let shared = h.running.as_ref().unwrap().shared.clone();
    let said = dyno_agent::agent::lock(&shared.core).store.activity(50).unwrap();
    let damaged = said.iter().filter(|a| a.title == "Some saved alarms are damaged").count();
    assert_eq!(damaged, 1, "what Dyno did: {said:?}");
}

/// What Dyno did says why no saved map is offered, and what helps.
#[test]
fn without_the_file_note() {
    says_why();
}

#[test]
fn without_the_list_note() {
    says_why();
}

#[test]
fn a_start_without_the_saved_maps_says_why() {
    says_why();
}

fn says_why() {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    let starts = || {
        let fake = Fake::new();
        Running::start(dirs.clone(), fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap()
    };
    // What one start says; the entries of the starts before stay.
    let mut before = 0;
    let mut said = |title: &str| {
        let running = starts();
        let all = dyno_agent::agent::lock(&running.shared.core).store.activity(50).unwrap();
        running.stop();
        let new = all.len() - std::mem::replace(&mut before, all.len());
        // The newest come first.
        all.into_iter()
            .take(new)
            .filter(|a| a.title == title)
            .map(|a| a.detail)
            .collect::<Vec<_>>()
    };
    let (file, list) = ("Saved disk maps", "Saved disk maps could not be read");
    assert!(said(file).is_empty() && said(list).is_empty(), "all is well");

    let raw = rusqlite::Connection::open(dirs.cache_db()).unwrap();
    raw.execute_batch("ALTER TABLE disk_saved RENAME COLUMN nodes TO away").unwrap();
    let why = said(list);
    assert!(
        why.len() == 1 && why[0].contains("no such column") && why[0].contains("Start Dyno again"),
        "{why:?}"
    );
    raw.execute_batch("ALTER TABLE disk_saved RENAME COLUMN away TO nodes").unwrap();

    raw.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let why = said(file);
    assert!(why.len() == 1 && why[0].contains("another program has their file open"), "{why:?}");
    raw.execute_batch("ROLLBACK").unwrap();

    let junk = "INSERT INTO disk_saved (target_key, target, status, limits, scanned_at, saved_at, record_format, nodes, stored_bytes, \
                packed_bytes, last_shown_at) VALUES ('k', 't', 's', 'l', 1, 1, 1, 'junk', 1, 1, 1)";
    raw.execute(junk, []).unwrap();
    let why = said(list);
    assert!(
        why.len() == 1 && why[0].contains("is damaged") && why[0].contains("Forget saved maps"),
        "{why:?}"
    );
}

/// 889: Windows' log is read after the start, so a window that is open by then hears that the alarm is back.
#[test]
fn an_alarm_put_aside_until_a_restart_is_back_after_one_or_when_nobody_knows() {
    use dyno_agent::agent::lock;
    use dyno_core::alarms::{ChangeKind, Shelf, ShelveFor};
    use dyno_core::ports::PlatformError;
    use dyno_platform::runner::{Tool, ToolOutput, ToolRunner};
    struct Log(Result<String, PlatformError>);
    impl ToolRunner for Log {
        fn run_tool(&self, _: &Tool, _: Duration) -> Result<ToolOutput, PlatformError> {
            let stdout = self.0.clone()?;
            Ok(ToolOutput {
                ok: true,
                stdout,
                error: String::new(),
            })
        }
    }
    let start = |at: &str| {
        Ok(format!(
            "<Event xmlns='x'><System><EventID>27</EventID><TimeCreated SystemTime='{at}'/></System><EventData>\
             <Data Name='BootType'>1</Data></EventData></Event>"
        ))
    };
    let h = Harness::start();
    let (_window, pushes) = h.event_pushes();
    let shared = h.running.as_ref().unwrap().shared.clone();
    let alert = dyno_core::alerts::Alert {
        id: "full".into(),
        kind: dyno_core::alerts::AlertKind::LowDisk,
        severity: dyno_core::health::Severity::Critical,
        title: "A disk is full".into(),
        detail: String::new(),
        at: dyno_agent::agent::now(),
    };
    let id = {
        let core = &mut *lock(&shared.core);
        core.alarms.alert(&core.store, &alert)[0].alarm.id
    };
    let looks = |log: Result<String, PlatformError>| {
        {
            let core = &mut *lock(&shared.core);
            let before = alert.at.minus(1);
            assert_eq!(core.alarms.shelve(&core.store, id, ShelveFor::UntilReboot, before).len(), 1);
        }
        dyno_agent::extras::look_at_start(&shared, &Log(log), "windows");
        let core = lock(&shared.core);
        core.alarms.all().iter().find(|a| a.id == id).unwrap().shelved
    };
    let hears = || loop {
        let pushed = pushes.recv_timeout(HANG_GUARD).expect("the window hears of it");
        if let Message::Alarm(c) = pushed {
            break (c.alarm.id, c.kind);
        }
    };
    assert_eq!(looks(start("2020-01-01T00:00:00Z")), Some(Shelf::UntilReboot), "no start since");
    assert_eq!(looks(start("2999-01-01T00:00:00Z")), None, "started anew");
    assert_eq!(hears(), (id, ChangeKind::Unshelved), "and nothing of the first look");
    assert_eq!(looks(Err(PlatformError::Failed("denied".into()))), None, "not known");
    assert_eq!(hears(), (id, ChangeKind::Unshelved));
}

#[test]
fn the_flight_recorder_captures_on_request_and_when_an_alarm_fires() {
    let h = Harness::start();
    h.fake.push_sample(full_disk_sample());
    let peer = h.client();
    let alarm = {
        ask(
            &peer,
            Request::Subscribe {
                detail: LiveDetail::Summary,
            },
        )
        .unwrap();
        wait_for_alarm(&peer)
    };
    // The alarm captured the ring automatically.
    let auto = paddock_testkit::wait_for("the capture of the alarm", || {
        let Reply::RecorderSnapshots(list) = ask(&peer, Request::RecorderSnapshots).unwrap() else {
            panic!("snapshots")
        };
        (!list.is_empty()).then_some(list)
    });
    assert_eq!(auto.len(), 1, "one automatic capture");
    assert!(matches!(auto[0].reason, dyno_core::recorder::CaptureReason::Alarm { alarm_id, .. } if alarm_id == alarm.id));
    // A manual one on request, then read it back.
    let Reply::Captured(info) = ask(&peer, Request::Capture).unwrap() else {
        panic!("captured")
    };
    assert!(info.samples >= 1);
    let Reply::RecorderSnapshot(snap) = ask(&peer, Request::RecorderSnapshot { id: info.id }).unwrap() else {
        panic!("snapshot")
    };
    assert_eq!(snap.samples.len() as u32, info.samples);
    assert!(snap.samples.iter().all(|s| s.memory_total > 0 && !s.cpu_cores.is_empty()));
    assert!(ask(&peer, Request::RecorderSnapshot { id: 9_999 }).is_err());
}

#[test]
fn the_agent_hands_over_its_data_files_for_the_report() {
    let h = Harness::start();
    let peer = h.client();
    let Reply::DiagnosticsFiles(f) = ask_within(&peer, Request::DiagnosticsFiles, HANG_GUARD).unwrap() else {
        panic!("files")
    };
    let names: Vec<&str> = f.files.iter().map(|f| f.name.as_str()).collect();
    assert!(
        names.contains(&"system/inventory.json") && names.contains(&"alarms/open.json"),
        "{names:?}"
    );
    assert!(names.iter().all(|n| !n.starts_with("logs/") && *n != "manifest.json"), "{names:?}");
    assert!(f
        .files
        .iter()
        .all(|f| !f.text.is_empty() && dyno_core::diagnostics::MAX_PATH_CHARS >= f.name.len()));
}

// ------------------------------------------------------------------------------------------------------- disk map

#[test]
fn the_weekly_report_is_built_from_stored_data_and_exported_as_markdown_and_html() {
    let h = Harness::start();
    let peer = h.client();
    // A just-started agent has little history; that is a valid report, and a past week is empty and says so.
    let Reply::Report(now) = ask(&peer, Request::WeeklyReport { weeks_ago: 0 }).unwrap() else {
        panic!("report")
    };
    assert_eq!(now.to.since(now.from), 7 * 24 * 3_600_000);
    let Reply::Report(old) = ask(&peer, Request::WeeklyReport { weeks_ago: 5 }).unwrap() else {
        panic!("report")
    };
    assert!(old.nothing_to_report && old.score.value().is_none() && old.load.value().is_none() && old.newest_alarms.is_empty());
    let not_kept = |why: Option<&str>| why.is_some_and(|w| w.contains("for at most 30 days"));
    assert!(
        not_kept(old.alarms.unavailable_reason()),
        "nobody knows, which is not 0: {:?}",
        old.alarms
    );
    assert_eq!(now.alarms.value().and_then(|a| a.left_out.clone()), None);
    assert!(old.to < now.from);
    assert!(old.apps_left_out.is_some() && now.apps_left_out.is_none());
    // What is from long before or after the week is not said of it, and a cut list says how much there was.
    {
        use dyno_core::time::DAY;
        let shared = shared(&h);
        let core = dyno_agent::agent::lock(&shared.core);
        let before = |days: i64| now.to.minus(days * DAY);
        core.store.put_score(before(60), 40).unwrap();
        for days in [60, 38] {
            let disk = if days == 60 { "/gone" } else { "/there" };
            core.store.put_disk_free(disk, before(days), 1 << 40, 1 << 39).unwrap();
        }
        for n in 0..25 {
            let alert = dyno_core::alerts::Alert {
                id: format!("old-{n}"),
                at: before(38).plus(n),
                kind: dyno_core::alerts::AlertKind::LongHighCpu,
                severity: dyno_core::health::Severity::Warning,
                title: "Busy".into(),
                detail: String::new(),
            };
            core.store.put_alert(&alert).unwrap();
        }
        // The store deletes the use per app only now and then, so a few minutes of the week can still be there.
        let left = dyno_core::history::AppMinute {
            at: before(38),
            app: "Leftover".into(),
            cpu: 90.0,
            memory: 1,
        };
        core.store.put_app_minutes(&[left]).unwrap();
    }
    let Reply::Report(old) = ask(&peer, Request::WeeklyReport { weeks_ago: 5 }).unwrap() else {
        panic!("report")
    };
    assert_eq!(old.score, dyno_core::metrics::Reading::unavailable(dyno_core::report::NO_SCORE));
    let alarms = old.alarms.value().unwrap();
    assert_eq!((alarms.seen, old.newest_alarms.len()), (25, 20));
    assert!(not_kept(alarms.left_out.as_deref()), "{alarms:?}");
    assert!(old.top_apps.is_empty(), "{:?}", old.top_apps);
    let disks: Vec<_> = old.disks.iter().map(|d| d.disk.as_str()).collect();
    assert_eq!(disks, ["/there"]);
    assert!(ask(&peer, Request::WeeklyReport { weeks_ago: 53 })
        .unwrap_err()
        .contains("at most 52"));
    let md = h._tmp.path().join("week.md");
    let Reply::ReportSaved(saved) = ask(
        &peer,
        Request::SaveReport {
            path: md.to_string_lossy().into_owned(),
            format: dyno_core::report::ReportFormat::Markdown,
            weeks_ago: 0,
        },
    )
    .unwrap() else {
        panic!("saved")
    };
    let text = std::fs::read_to_string(&md).unwrap();
    assert_eq!(saved.bytes, text.len() as u64);
    assert!(text.starts_with("# Dyno weekly report"));
    let html = h._tmp.path().join("week.html");
    ask(
        &peer,
        Request::SaveReport {
            path: html.to_string_lossy().into_owned(),
            format: dyno_core::report::ReportFormat::Html,
            weeks_ago: 20,
        },
    )
    .unwrap();
    assert!(std::fs::read_to_string(&html).unwrap().contains("Nothing to report"));
    // Refused: relative path, the wrong extension for the format, a missing folder.
    for bad in [
        "week.md".to_string(),
        html.to_string_lossy().into_owned(),
        h._tmp.path().join("nope").join("w.md").to_string_lossy().into_owned(),
    ] {
        let request = Request::SaveReport {
            path: bad,
            format: dyno_core::report::ReportFormat::Markdown,
            weeks_ago: 0,
        };
        assert!(ask(&peer, request).is_err());
    }
}

/// The counters browser against the fake machine's counters: browse, search, read twice, chart.
#[test]
fn the_counters_browser_lists_searches_reads_and_charts_the_platforms_counters() {
    let h = Harness::start();
    let peer = h.client();
    let ask_slow = |r| ask_within(&peer, r, HANG_GUARD);
    // Listing every counter can take longer than the agent waits on a busy machine (Windows CI run 7166); it then says to
    // try again, and the retry joins the listing still running. Asked again as the message says (a bounded hang guard).
    let objects = (0..5)
        .find_map(|_| match ask_slow(Request::CounterObjects) {
            Ok(Reply::CounterObjects(o)) => Some(o),
            Err(e) if e.contains("took too long") => None,
            other => panic!("objects: {other:?}"),
        })
        .expect("the counters were listed");
    assert!(objects.value().objects.iter().any(|o| o.name == "Memory" && o.counters > 0));
    let Reply::CounterObject(memory) = ask_slow(Request::CounterObject { name: "Memory".into() }).unwrap() else {
        panic!("object")
    };
    let memory = memory.into_value();
    let path = format!("\\Memory\\{}", memory.counters[0].name);
    let Reply::CounterHits(hits) = ask_slow(Request::CounterSearch {
        query: memory.counters[0].name.clone(),
        limit: 5,
    })
    .unwrap() else {
        panic!("hits")
    };
    assert!(hits.value().iter().any(|x| x.path == path));
    for _ in 0..2 {
        let Reply::CounterValues(values) = ask_slow(Request::CounterValues { paths: vec![path.clone()] }).unwrap() else {
            panic!("values")
        };
        assert_eq!(values[0].path, path);
        // The counter history keeps only readings that are strictly later than the last one (and a running total needs a
        // later reading to become a rate): wait until the agent's clock has moved on, not for a fixed time.
        let read_at = dyno_agent::agent::now();
        while dyno_agent::agent::now() <= read_at {
            std::thread::yield_now();
        }
    }
    let Reply::CounterHistory(history) = ask_slow(Request::CounterHistory {
        paths: vec![path.clone()],
        minutes: 5,
    })
    .unwrap() else {
        panic!("history")
    };
    assert_eq!(history.series.len(), 1);
    assert!(!history.series[0].points.is_empty());
    // Bad input is refused by the engine, not trusted.
    let bad = ask_slow(Request::CounterValues {
        paths: vec!["junk".into()],
    });
    assert!(bad.is_err());
    let missing = ask_slow(Request::CounterObject {
        name: "No Such Object".into(),
    });
    assert!(missing.unwrap_err().contains("no counter object"));
}

#[test]
fn pinned_counters_and_saved_sets_are_validated_and_survive_a_restart() {
    let h = Harness::start();
    let peer = h.client();
    let Reply::Settings(mut s) = ask(&peer, Request::Settings).unwrap() else {
        panic!("settings")
    };
    s.counters.pinned = vec!["\\Memory\\Free".into(), "junk".into(), "\\Memory\\Free".into()];
    s.counters.sets = vec![dyno_core::counters::CounterSet {
        name: "Memory".into(),
        paths: vec!["\\Memory\\Free".into(), "bad".into()],
    }];
    let Reply::Settings(saved) = ask(
        &peer,
        Request::SaveSettings {
            settings: s,
            base_revision: None,
        },
    )
    .unwrap() else {
        panic!("settings")
    };
    assert_eq!(saved.counters.pinned, ["\\Memory\\Free"]);
    assert_eq!(saved.counters.sets[0].paths, ["\\Memory\\Free"]);
    let text = std::fs::read_to_string(h.dirs.settings()).unwrap();
    let (reloaded, warning) = dyno_core::settings::parse(&text);
    assert!(warning.is_none());
    assert_eq!(reloaded.counters, saved.counters);
}

// ---- throttling, lifespan and baselines (WP-23, WP-24, WP-25) ----

fn shared(h: &Harness) -> std::sync::Arc<dyno_agent::agent::Shared> {
    h.running.as_ref().unwrap().shared.clone()
}

/// The code the agent refused a request with.
fn ask_code(peer: &BodyPeer<Message>, request: Request) -> dyno_core::protocol::ErrorCode {
    match peer.call(Message::request(request), HANG_GUARD) {
        Ok(Message::Reply(r)) => (*r).expect_err("the request is refused").code,
        other => panic!("not a reply: {other:?}"),
    }
}

fn alarms(peer: &BodyPeer<Message>) -> Vec<dyno_core::alarms::Alarm> {
    let Reply::AlarmList(dyno_core::alarms::AlarmList { alarms: list, .. }) = ask(
        peer,
        Request::Alarms {
            filter: Default::default(),
        },
    )
    .unwrap() else {
        panic!("alarms")
    };
    list
}

/// Of every alarm that is kept, those that have ended too.
fn alarm_rules(peer: &BodyPeer<Message>) -> Vec<String> {
    alarms(peer).into_iter().map(|a| a.rule).collect()
}

fn episode(start_ms: i64) -> dyno_core::throttle::ThrottleEpisode {
    dyno_core::throttle::ThrottleEpisode {
        id: dyno_core::throttle::ThrottleEpisode::id_for(Timestamp(start_ms)),
        start: Timestamp(start_ms),
        end: Some(Timestamp(start_ms + 120_000)),
        cause: dyno_core::throttle::ThrottleCause::Thermal,
        avg_lost_percent: 35.0,
        peak_lost_percent: 48.0,
        peak_temperature_c: Some(99.0),
    }
}

#[test]
fn a_throttling_episode_with_evidence_raises_an_alarm_and_is_remembered() {
    use dyno_core::hardware::Confidence;
    use dyno_core::throttle::TrackerEvent;
    let h = Harness::start();
    let peer = h.client();
    let s = shared(&h);
    let t = dyno_agent::agent::now();
    // A hint (low confidence) never alarms.
    dyno_agent::hardware::handle_events(&s, vec![TrackerEvent::Started(episode(t.millis()))], Some(Confidence::Low), t);
    assert!(alarm_rules(&peer).is_empty());
    // With evidence it does; the finished episode is stored and the alarm returns.
    dyno_agent::hardware::handle_events(&s, vec![TrackerEvent::Started(episode(t.millis()))], Some(Confidence::High), t);
    assert_eq!(alarm_rules(&peer), vec!["throttling:cpu"]);
    dyno_agent::hardware::handle_events(&s, vec![TrackerEvent::Ended(episode(t.millis()))], Some(Confidence::High), t);
    let Reply::Throttling(o) = ask(&peer, Request::Throttling).unwrap() else {
        panic!("throttling")
    };
    let past = o.past.value().unwrap();
    assert_eq!((past.newest.len(), past.count, past.total_ms), (1, 1, 120_000));
    assert_eq!(o.inputs.len(), 4);
}

#[test]
fn throttling_alarms_can_be_switched_off_but_the_episode_is_still_recorded() {
    use dyno_core::hardware::Confidence;
    use dyno_core::throttle::TrackerEvent;
    let h = Harness::start();
    let peer = h.client();
    let mut settings = match ask(&peer, Request::Settings).unwrap() {
        Reply::Settings(x) => *x,
        _ => panic!("settings"),
    };
    settings.hardware_alarms.throttling = false;
    ask(
        &peer,
        Request::SaveSettings {
            settings: Box::new(settings),
            base_revision: None,
        },
    )
    .unwrap();
    let s = shared(&h);
    let t = dyno_agent::agent::now();
    dyno_agent::hardware::handle_events(&s, vec![TrackerEvent::Started(episode(t.millis()))], Some(Confidence::High), t);
    dyno_agent::hardware::handle_events(&s, vec![TrackerEvent::Ended(episode(t.millis()))], Some(Confidence::High), t);
    assert!(alarm_rules(&peer).is_empty(), "switched off means no alarm");
    let Reply::Throttling(o) = ask(&peer, Request::Throttling).unwrap() else {
        panic!("throttling")
    };
    assert_eq!(o.past.value().map(|p| p.count), Some(1));
}

#[test]
fn lifespan_forecasts_come_from_stored_readings_and_a_worn_battery_raises_an_alarm() {
    use dyno_core::hardware::{BatteryCapacity, DiskWear};
    use dyno_core::metrics::Reading;
    use dyno_core::time::{DAY, HOUR};
    use dyno_platform::hardware::{FakeBattery, FakeThrottle, FakeWear};
    let h = Harness::start();
    let peer = h.client();
    let s = shared(&h);
    let battery = BatteryCapacity {
        id: "b1".into(),
        design: 5_500,
        full: 4_300,
        cycles: Some(640),
        rated_cycles: Some(1_000),
        place: dyno_core::hardware::BatteryPlace::among(1, 2),
    };
    let disk = DiskWear {
        id: "Test SSD SN1".into(),
        name: "Test SSD".into(),
        capacity: Some(500_000_000_000),
        percent_used: Some(20.0),
        bytes_written: None,
        rated_bytes: None,
        power_on_hours: None,
    };
    s.hardware.replace_sources(
        Box::new(FakeThrottle(vec![Err(dyno_core::hardware::NoLimit::NotReported("none".into()))])),
        Box::new(FakeWear(Reading::Available(vec![disk.clone()].into()))),
        Box::new(FakeBattery(Reading::Available(battery.clone()))),
    );
    // An earlier history: the SSD wore 0.05 points a day for 200 days.
    let now = dyno_agent::agent::now();
    {
        let core = dyno_agent::agent::lock(&s.core);
        for i in 0..400 {
            let at = now.minus(200 * DAY).plus(i * 12 * HOUR);
            let pct = 10.0 + 0.05 * (i as f32 / 2.0);
            let d = DiskWear {
                percent_used: Some(pct.round()),
                ..disk.clone()
            };
            core.store
                .put_hardware_reading(dyno_agent::store::hardware_kind::SSD, &disk.id, at, &d)
                .unwrap();
        }
    }
    dyno_agent::hardware::slow_cycle(&s);
    let Reply::Lifespan(o) = ask(&peer, Request::Lifespan).unwrap() else {
        panic!("lifespan")
    };
    let ssd = o
        .forecasts
        .iter()
        .find(|f| f.subject == dyno_core::lifespan::LifeSubject::Ssd)
        .unwrap();
    assert!(ssd.mid_days().is_some(), "{ssd:?}");
    let bat = o
        .forecasts
        .iter()
        .find(|f| f.subject == dyno_core::lifespan::LifeSubject::Battery)
        .unwrap();
    // 78 % of the original charge is past the replacement line, which needs no history to say.
    assert_eq!(bat.outcome, dyno_core::lifespan::LifeOutcome::AlreadyPastLimit, "{bat:?}");
    assert!(bat.explanation.contains("battery 1 of 2"), "{bat:?}");
    assert!(alarm_rules(&peer).contains(&"lifespan:battery".to_string()));
}

/// A wear reader that waits for the test to let it answer, so the test controls when the slow read ends.
struct GatedWear(std::sync::mpsc::Receiver<()>);

impl dyno_core::ports::DiskWearSource for GatedWear {
    fn read(&mut self) -> dyno_core::metrics::Reading<dyno_core::hardware::DrivesRead> {
        let _ = self.0.recv();
        dyno_core::metrics::Reading::unavailable("the tool is gone; wear is not read")
    }
}

#[test]
fn the_agent_records_and_logs_the_first_sighting_at_start_without_a_baselines_request() {
    let _ = captured();
    let h = Harness::start();
    let s = shared(&h);
    let first = dyno_agent::agent::lock(&s.core).store.meta("firstSeen").unwrap();
    assert!(first.is_some_and(|v| v.parse::<i64>().is_ok()), "the start records firstSeen");
    let records = captured();
    assert!(
        records.iter().any(|r| r.contains("Baselines learning at start")
            && r.contains("DataFolder=named folder")
            && r.contains("Store=file")
            && r.contains("FirstSeenMs=")
            && r.contains("ReadyAtMs=")
            && r.contains("Rule=")),
        "{records:?}"
    );
}

#[test]
fn removing_the_own_tool_answers_at_once_and_reads_the_ssd_wear_again_in_the_background() {
    use dyno_core::metrics::Reading;
    use dyno_platform::hardware::{FakeBattery, FakeThrottle};
    let h = Harness::start();
    let peer = h.client();
    let s = shared(&h);
    let (release, gate) = std::sync::mpsc::channel();
    s.hardware.replace_sources(
        Box::new(FakeThrottle(vec![Err(dyno_core::hardware::NoLimit::NotReported("none".into()))])),
        Box::new(GatedWear(gate)),
        Box::new(FakeBattery(Reading::unavailable("none"))),
    );
    let reason = |peer: &_| {
        let Reply::Lifespan(o) = ask(peer, Request::Lifespan).unwrap() else {
            panic!("lifespan")
        };
        o.forecasts
            .iter()
            .find(|f| f.subject == dyno_core::lifespan::LifeSubject::Ssd)
            .unwrap()
            .explanation
            .clone()
    };
    assert!(reason(&peer).contains("Not read yet"), "nothing has read the wear yet");
    // The read is blocked, yet Remove answers: the request does not wait for it.
    assert_eq!(ask(&peer, Request::RemoveTool).unwrap(), Reply::Ok);
    // Remove has begun that read, so another one is refused. Judged before it may end: the agent also reads by itself, 20 s after its
    // start, and that read would be taken for this one.
    assert!(
        // clock: data — the shortest time between two reads, longer than any test may run
        !dyno_agent::hardware::request_reread(&s, std::time::Duration::from_secs(3600)),
        "Remove began no read"
    );
    assert!(reason(&peer).contains("Not read yet"), "the slow read has not ended");
    release.send(()).unwrap();
    paddock_testkit::wait_until("the background read to update the reading", || {
        reason(&peer).contains("the tool is gone")
    });
}

#[test]
fn baselines_learn_silently_then_judge_and_alarm_only_when_asked() {
    use dyno_core::baseline::{Learning, State};
    use dyno_core::history::{HistoryPoint, Tier};
    use dyno_core::time::{DAY, MINUTE};
    let h = Harness::start();
    let peer = h.client();
    let s = shared(&h);
    // A new install learns silently: no items, and it says how far along it is.
    let Reply::Baselines(o) = ask(&peer, Request::Baselines).unwrap() else {
        panic!("baselines")
    };
    assert!(matches!(o.learning, Learning::Learning { days_needed: 7, .. }), "{:?}", o.learning);
    assert!(o.items.is_empty());
    // Four weeks of quiet history, first seen long ago.
    let now = dyno_agent::agent::now();
    let held = h.fake.hold_samples();
    assert!(held.wait_parked(HANG_GUARD), "the sampler reached the hold");
    {
        let mut core = dyno_agent::agent::lock(&s.core);
        core.store.set_meta("firstSeen", &now.minus(30 * DAY).millis().to_string()).unwrap();
        for q in 0..(28 * 96) {
            let p = HistoryPoint {
                at: now.minus(28 * DAY).plus(q * 15 * MINUTE),
                cpu: 5.0,
                memory: 50.0,
                ..Default::default()
            };
            core.store.put_point(Tier::QuarterHour, &p).unwrap();
        }
        // The judged values are the agent's recent samples, and whether its sampler has run yet depends on the machine (on
        // the busy Windows runner it had not, CI runs 7166 and 7168): start from none, so the test never depends on it.
        core.recent.clear();
    }
    h.fake.push_sample(dyno_platform::fake::quiet_sample(Timestamp(0)));
    let Reply::Baselines(o) = ask(&peer, Request::Baselines).unwrap() else {
        panic!("baselines")
    };
    assert!(matches!(o.learning, Learning::Ready { .. }), "{:?}", o.learning);
    assert!(o.items.is_empty(), "nothing is judged before a sample: {:?}", o.items);
    // Sampling goes on: the CPU is judged once the agent has sampled it (waited for, whenever its sampler runs).
    drop(held);
    s.wake_sampler();
    let cpu = paddock_testkit::wait_for("a judged CPU", || {
        let Reply::Baselines(o) = ask(&peer, Request::Baselines).unwrap() else {
            panic!("baselines")
        };
        o.items.into_iter().find(|i| i.subject == "System" && i.label == "CPU")
    });
    assert_eq!(cpu.judgement.state, State::Usual, "{cpu:?}");
    assert!(cpu.judgement.phrase.starts_with("Usual for"), "{}", cpu.judgement.phrase);

    // The machine goes far above its usual: judged Higher, and with baseline alarms on, an alarm after a lasting streak.
    let mut busy = dyno_platform::fake::quiet_sample(Timestamp(0));
    busy.cpu.total = 95.0;
    h.fake.push_sample(busy);
    let mut settings = match ask(&peer, Request::Settings).unwrap() {
        Reply::Settings(x) => *x,
        _ => panic!("settings"),
    };
    settings.baselines.alarms = true;
    settings.sampling.interval_ms = 500;
    ask(
        &peer,
        Request::SaveSettings {
            settings: Box::new(settings),
            base_revision: None,
        },
    )
    .unwrap();
    paddock_testkit::wait_until("a busy CPU to be far higher than usual", || {
        let Reply::Baselines(o) = ask(&peer, Request::Baselines).unwrap() else {
            panic!("baselines")
        };
        o.items
            .iter()
            .any(|i| i.label == "CPU" && matches!(i.judgement.state, State::Higher(dyno_core::baseline::Strength::Strong)))
    });
    assert!(alarm_rules(&peer).is_empty(), "one evaluation is not a lasting streak");
    for _ in 0..dyno_agent::baselines::ALARM_STREAK {
        dyno_agent::baselines::evaluate_alarms(&s);
    }
    assert!(alarm_rules(&peer).contains(&"baseline:cpu".to_string()), "{:?}", alarm_rules(&peer));

    // 1.1.0 took a history that it could not read for one where nothing is unusual, and learned from that for half an hour.
    let db = rusqlite::Connection::open(h.dirs.database()).unwrap();
    db.execute_batch("ALTER TABLE points RENAME TO away").unwrap();
    s.baselines.forget();
    assert!(ask(&peer, Request::Baselines).is_err());
    dyno_agent::baselines::evaluate_alarms(&s);
    let alarms = alarms(&peer);
    assert!(
        alarms.iter().any(|a| a.rule == "baseline:cpu" && a.state.holds()),
        "nobody knows that it is usual again: {alarms:?}"
    );
    db.execute_batch("ALTER TABLE away RENAME TO points").unwrap();
    let Reply::Baselines(o) = ask(&peer, Request::Baselines).unwrap() else {
        panic!("baselines")
    };
    assert!(
        o.items.iter().any(|i| i.label == "CPU"),
        "and nothing of that was kept: {:?}",
        o.items
    );
    // Two alarms of an earlier run: of an app that no longer runs, and of a value that this computer doesn't have.
    use dyno_core::alarms::AlarmState;
    use dyno_core::baseline::{BaselineMetric, Judgement};
    let j = Judgement::not_judged("Higher than usual", "");
    for (subject, metric) in [("Gone", BaselineMetric::AppCpu), ("System", BaselineMetric::Gpu)] {
        let o = dyno_core::alarms::feed::from_baseline(subject, metric, 9.0, &j, true);
        let mut core = dyno_agent::agent::lock(&s.core);
        let core = &mut *core;
        core.recent
            .iter_mut()
            .for_each(|sample| sample.gpu = dyno_core::metrics::Reading::unavailable("not here"));
        core.alarms.observe(&core.store, o, dyno_agent::agent::now());
    }
    let of = |rule: &str| {
        let all = dyno_agent::agent::lock(&s.core).alarms.all();
        let a = all.into_iter().find(|a| a.rule == rule).unwrap();
        (a.state, a.not_known_since.is_some())
    };
    dyno_agent::baselines::evaluate_alarms(&s);
    assert_eq!(of("baseline:appcpu"), (AlarmState::ClearedUnacknowledged, false));
    assert_eq!(of("baseline:gpu"), (AlarmState::Active, true), "nobody could tell that it is over");
    assert_eq!(of("baseline:cpu"), (AlarmState::Active, false));
    // For a while nobody could tell how the CPU stands, and then Dyno starts anew, with no streak yet. The CPU is still far above its usual,
    // so one look settles it: the streak is only for a new alarm.
    let unknown = dyno_core::alarms::feed::Observation {
        condition: dyno_core::alarms::feed::Condition::NotKnown,
        ..dyno_core::alarms::feed::from_baseline("System", BaselineMetric::Cpu, 0.0, &j, false)
    };
    {
        let mut core = dyno_agent::agent::lock(&s.core);
        let core = &mut *core;
        core.alarms.observe(&core.store, unknown, dyno_agent::agent::now());
    }
    assert_eq!(of("baseline:cpu"), (AlarmState::Active, true));
    dyno_agent::baselines::BaselineCentre::default().evaluate_alarms(&s);
    assert_eq!(
        of("baseline:cpu"),
        (AlarmState::Active, false),
        "one look says that the value still stands"
    );
    // An app that runs, is at its usual and isn't among the biggest: its alarm ends too.
    let app = paddock_testkit::wait_for("a running app", || {
        dyno_agent::agent::lock(&s.core).latest.groups.first().map(|g| g.name.clone())
    });
    {
        let mut core = dyno_agent::agent::lock(&s.core);
        let core = &mut *core;
        let now = dyno_agent::agent::now();
        let row = |app: &str, at, memory| dyno_core::history::AppMinute {
            app: app.into(),
            at,
            cpu: 5.0,
            memory,
        };
        let mut rows: Vec<_> = (0..(28 * 96))
            .map(|q| row(&app, now.minus(28 * DAY).plus(q * 15 * MINUTE), 1_000))
            .collect();
        rows.push(row(&app, now.minus(MINUTE), 1_000));
        rows.extend((0..12).map(|n| row(&format!("Bigger {n}"), now.minus(MINUTE), u64::MAX / 1_000)));
        core.store.put_app_minutes(&rows).unwrap();
        let o = dyno_core::alarms::feed::from_baseline(&app, BaselineMetric::AppMemory, 9.0, &j, true);
        core.alarms.observe(&core.store, o, now);
    }
    assert_eq!(of("baseline:appmemory"), (AlarmState::Active, false));
    dyno_agent::baselines::evaluate_alarms(&s);
    assert_eq!(of("baseline:appmemory"), (AlarmState::ClearedUnacknowledged, false));
    // Turned off, none of them stays open.
    dyno_agent::agent::lock(&s.core).settings.baselines.alarms = false;
    dyno_agent::baselines::evaluate_alarms(&s);
    assert_eq!(of("baseline:gpu"), (AlarmState::ClearedUnacknowledged, false));
    assert_eq!(of("baseline:cpu"), (AlarmState::ClearedUnacknowledged, false));
}

/// Rule 52 (coordinator review, 2026-10-30): the sampler fills the live view, so it runs as live work (normal priority on
/// Windows, never stalled behind busy normal threads).
#[test]
fn the_sampler_runs_as_live_work() {
    let h = Harness::start();
    let role = paddock_testkit::wait_for("the sampler's first sample", || h.fake.with(|s| s.sample_role));
    assert_eq!(role, dyno_platform::priority::ThreadRole::Live);
}

// ------------------------------------------------------------------------------------------------- one agent per folder
// A second agent on the same data folder refuses to start, says why, and leaves the first one's discovery file and
// history alone (a Dyno 1.0 test VM ran two agents on one `dyno.db` after a slow first start).

fn start_on(dirs: &Dirs) -> Result<Running, String> {
    let fake = Fake::new();
    fake.add_process(process(100, "busy", 60.0));
    Running::start(dirs.clone(), fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))).map_err(|e| e.to_string())
}

#[test]
fn a_second_agent_on_the_same_data_folder_refuses_to_start_and_says_so() {
    let _ = captured();
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    let first = start_on(&dirs).unwrap();
    let before = dyno_agent::discovery::Discovery::read(&dirs.discovery()).unwrap();

    let second = start_on(&dirs);
    let message = match second {
        Ok(r) => {
            r.stop();
            panic!("a second agent started on the same data folder");
        }
        Err(e) => e,
    };
    assert!(message.contains("already running"), "{message}");
    assert!(
        message.contains("another computer"),
        "a shared network home can hold it from elsewhere: {message}"
    );
    // The agent's log says it too (the app starts the agent with stderr discarded; a service's stderr is elsewhere): the refusal,
    // its exit code and why.
    let records = captured();
    assert!(
        records
            .iter()
            .any(|r| r.contains("Agent refused: another agent holds the data folder") && r.contains("ExitCode=3") && r.contains("Reason=")),
        "{records:?}"
    );
    assert_eq!(
        dyno_agent::discovery::Discovery::read(&dirs.discovery()).unwrap(),
        before,
        "the refused agent left the first one's discovery file alone"
    );

    // Once the first one is gone, the folder is free again (the lock ends with its holder). "Gone" is the moment the OS lets
    // the lock go, not the moment `stop` returns: a program the agent just started (the hardware readers run `pmset` and the like
    // on a background thread) holds a copy of every descriptor open at its fork, the lock's included, until it execs, and on a
    // loaded macOS runner that exec can take a while. So the third start waits on the lock being free, as the lock's own test does.
    first.stop();
    let third = start_on(&dirs).unwrap();
    assert_ne!(
        dyno_agent::discovery::Discovery::read(&dirs.discovery()).unwrap().endpoint,
        before.endpoint
    );
    third.stop();
}

#[test]
fn a_folder_that_cannot_lock_still_runs_the_agent_but_says_so_in_the_log_and_the_activity() {
    let _ = captured();
    use dyno_agent::instance::LockError;
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    let fake = Fake::new();
    fake.add_process(process(100, "busy", 60.0));
    let unsupported = LockError::Io {
        path: dirs.instance_lock(),
        source: std::io::Error::new(std::io::ErrorKind::Unsupported, "file locking is not supported here"),
    };
    let running = Running::start_with_lock(
        dirs.clone(),
        fake.platform(),
        Box::new(fake.clone()),
        Box::new(|_| Ok(())),
        dyno_agent::disk::DiskPorts::none(),
        Err(unsupported),
    )
    .unwrap();
    let records = captured();
    assert!(
        records
            .iter()
            .any(|r| r.contains("not supported") && r.contains("starting without the guard")),
        "{records:?}"
    );
    let (peer, _) = connect(&dirs).unwrap();
    let Reply::Activities(entries) = ask(&peer, Request::Activity { limit: 50 }).unwrap() else {
        panic!("not activities")
    };
    assert!(
        entries
            .iter()
            .any(|e| e.title.contains("second agent") && e.detail.contains("not supported")),
        "{entries:?}"
    );
    running.stop();
}

/// Nobody takes over the files of Dyno 1.1.0. When they lie in the data folder all the same, they are read like its own.
#[test]
fn a_start_on_files_of_dyno_1_1_0_goes_well_and_keeps_them() {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    paddock_env::create_private_dir_all(dirs.root()).unwrap();
    let settings = r#"{"version":1,"launchAtLogin":true,"sampling":{"intervalMs":700},"retention":{"rawHours":48},
        "alarms":{"quiet":{"criticalBypass":false}}}"#;
    std::fs::write(dirs.settings(), settings).unwrap();
    let old = rusqlite::Connection::open(dirs.database()).unwrap();
    old.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO meta VALUES ('schema', '1'), ('firstSeen', '1000');",
    )
    .unwrap();
    drop(old);

    let running = start_on(&dirs).unwrap();
    let (peer, _) = connect(&dirs).unwrap();
    let Reply::Settings(taken) = ask(&peer, Request::Settings).unwrap() else {
        panic!("settings")
    };
    assert_eq!(
        (taken.launch_at_login, taken.sampling.interval_ms, taken.retention.raw_hours),
        (true, 700, 48)
    );
    running.stop();

    assert!(dirs.settings().is_file());
    let first_seen: String = rusqlite::Connection::open(dirs.database())
        .unwrap()
        .query_row("SELECT value FROM meta WHERE key = 'firstSeen'", [], |row| row.get(0))
        .unwrap();
    assert_eq!(first_seen, "1000", "it is the same database");
    let names = std::fs::read_dir(dirs.root()).unwrap().map(|e| e.unwrap().file_name());
    let aside: Vec<_> = names.filter(|name| name.to_string_lossy().contains("damaged")).collect();
    assert!(aside.is_empty(), "{aside:?}");
}

#[test]
fn agents_on_different_data_folders_run_side_by_side() {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let a = start_on(&Dirs::at(tmp.path().join("a"))).unwrap();
    let b = start_on(&Dirs::at(tmp.path().join("b"))).unwrap();
    a.stop();
    b.stop();
}

// ---- widget layouts (family ADR 0035) ----

mod widget_layouts {
    use super::*;
    use dyno_core::widgets::popover_values::PopoverState;
    use dyno_core::widgets::{DynoSurface, PopoverWidget, SurfaceEdit, SurfaceView};
    use paddock_widgets::{Edit, PlacementId, WidgetState};

    fn id(s: &str) -> PlacementId {
        PlacementId::new(s).unwrap()
    }

    fn popover_ids(view: &SurfaceView) -> Vec<String> {
        let SurfaceView::Popover(v) = view else { panic!("a popover view") };
        v.layout.placements.iter().map(|p| p.id.to_string()).collect()
    }

    fn view(peer: &BodyPeer<Message>, surface: DynoSurface) -> SurfaceView {
        let Reply::WidgetLayout(v) = ask(peer, Request::WidgetLayout { surface }).unwrap() else {
            panic!("a layout")
        };
        *v
    }

    /// A second app connection that reports the surfaces whose layout changed.
    fn watcher(h: &Harness) -> (BodyPeer<Message>, Receiver<DynoSurface>) {
        let d = dyno_agent::discovery::Discovery::read(&h.dirs.discovery()).unwrap();
        let conn = dyno_agent::wire::connect(&d.endpoint, &d.token().unwrap()).unwrap();
        let (tx, rx) = channel();
        let peer = BodyPeer::start(
            conn,
            BodyOptions::new("the agent").on_push(move |m| {
                if let Message::WidgetLayoutChanged(s) = m {
                    let _ = tx.send(s);
                }
            }),
        )
        .unwrap();
        (peer, rx)
    }

    #[test]
    fn the_defaults_come_with_their_catalogue() {
        let h = Harness::start();
        let peer = h.client();
        assert_eq!(
            popover_ids(&view(&peer, DynoSurface::Popover)),
            ["active-alarms", "disk-space", "cpu-memory"]
        );
        let SurfaceView::MenuBar(m) = view(&peer, DynoSurface::MenuBar) else {
            panic!()
        };
        // The menu bar starts as the catalogue's own default set, whatever it is.
        assert_eq!(
            m.layout.placements,
            <dyno_core::widgets::MenuBarCatalogue as paddock_widgets::Catalogue>::defaults()
        );
        assert!(m.editable && !m.can_undo);
        let SurfaceView::Dashboard(d) = view(&peer, DynoSurface::Dashboard) else {
            panic!()
        };
        assert_eq!(d.builtin_presets.len(), 4);
    }

    #[test]
    fn an_edit_is_saved_pushed_to_every_app_and_survives_a_restart() {
        let mut h = Harness::start();
        let (_watching, changed) = watcher(&h);
        let peer = h.client();
        let edit = SurfaceEdit::Popover(Edit::Remove { id: id("cpu-memory") });
        let Reply::WidgetLayout(after) = ask(&peer, Request::EditWidgetLayout { edit, base_revision: None }).unwrap() else {
            panic!("a layout")
        };
        assert_eq!(popover_ids(&after), ["active-alarms", "disk-space"]);
        let SurfaceView::Popover(v) = *after else { panic!() };
        assert!(v.can_undo);
        assert_eq!(changed.recv_timeout(HANG_GUARD).unwrap(), DynoSurface::Popover);
        assert!(std::fs::read_to_string(h.dirs.settings()).unwrap().contains("\"popover\""));
        // The agent starts again over the same folder: the layout is still the edited one.
        h.running.take().unwrap().stop();
        wait_until_free(&h.dirs);
        let again = Running::start(h.dirs.clone(), h.fake.platform(), Box::new(h.fake.clone()), Box::new(|_| Ok(()))).unwrap();
        let peer = connect(&h.dirs).unwrap().0;
        assert_eq!(popover_ids(&view(&peer, DynoSurface::Popover)), ["active-alarms", "disk-space"]);
        again.stop();
    }

    #[test]
    fn a_refused_edit_says_why_and_changes_and_pushes_nothing() {
        let h = Harness::start();
        let (_watching, changed) = watcher(&h);
        let peer = h.client();
        let edit = SurfaceEdit::Popover(Edit::Add {
            widget: PopoverWidget::CpuMemory,
            span: None,
            at: None,
        });
        let e = ask(&peer, Request::EditWidgetLayout { edit, base_revision: None }).unwrap_err();
        assert!(!e.is_empty() && !e.contains("internal"), "{e}");
        assert_eq!(popover_ids(&view(&peer, DynoSurface::Popover)).len(), 3);
        // Events arrive in order: the first one after a refused edit and a good one is the good one's.
        ask(
            &peer,
            Request::EditWidgetLayout {
                edit: SurfaceEdit::MenuBar(Edit::ResetToDefaults),
                base_revision: None,
            },
        )
        .unwrap();
        assert_eq!(
            changed.recv_timeout(HANG_GUARD).unwrap(),
            DynoSurface::MenuBar,
            "no change event for the refused edit"
        );
    }

    #[test]
    fn an_edit_on_an_old_revision_is_refused_and_a_dashboard_gesture_saves_a_new_revision() {
        let h = Harness::start();
        let peer = h.client();
        let SurfaceView::Dashboard(before) = view(&peer, DynoSurface::Dashboard) else {
            panic!()
        };
        let first = before.layout.placements[0].id.clone();
        let nudge = |revision| Request::EditWidgetLayout {
            edit: SurfaceEdit::Dashboard(Edit::Arrange {
                gesture: paddock_widgets::GridGesture::Nudge {
                    id: first.clone(),
                    dir: paddock_widgets::Dir::Right,
                },
            }),
            base_revision: Some(revision),
        };
        let Reply::WidgetLayout(after) = ask(&peer, nudge(before.revision)).unwrap() else {
            panic!("a layout")
        };
        let SurfaceView::Dashboard(after) = *after else { panic!() };
        assert_eq!(after.revision, before.revision + 1);
        let e = ask(&peer, nudge(before.revision)).unwrap_err();
        assert!(e.contains("another window"), "{e}");
        assert_eq!(ask_code(&peer, nudge(before.revision)), dyno_core::protocol::ErrorCode::Stale);
    }

    #[test]
    fn a_dyno_1_0_dashboard_is_upgraded_at_start_written_at_once_and_logged() {
        let mut h = Harness::start();
        h.running.take().unwrap().stop();
        wait_until_free(&h.dirs);
        let v1 = serde_json::json!({ "version": 1, "placements": [
            { "id": "graph", "span": 6, "widget": { "kind": "graph", "metric": "memory" } },
            { "id": "ring", "span": 6, "widget": { "kind": "ring", "metric": "battery" } },
        ], "presets": [] });
        std::fs::write(h.dirs.settings(), serde_json::json!({ "dashboard": v1 }).to_string()).unwrap();
        let again = Running::start(h.dirs.clone(), h.fake.platform(), Box::new(h.fake.clone()), Box::new(|_| Ok(()))).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(h.dirs.settings()).unwrap()).unwrap();
        assert_eq!(saved["dashboardGrid"]["version"], 2, "written at once, before any edit");
        assert_eq!(saved["dashboard"], v1, "Dyno 1.0 still finds its own layout");
        let peer = connect(&h.dirs).unwrap().0;
        let Reply::Activities(entries) = ask(&peer, Request::Activity { limit: 50 }).unwrap() else {
            panic!("activities")
        };
        assert!(
            entries
                .iter()
                .any(|e| e.title.contains("Dashboard layout upgraded") && e.detail.contains("2 placements, 0 dropped")),
            "{entries:?}"
        );
        // The first dashboard edit drops the old value.
        let SurfaceView::Dashboard(d) = view(&peer, DynoSurface::Dashboard) else {
            panic!()
        };
        let edit = SurfaceEdit::Dashboard(Edit::Remove {
            id: d.layout.placements[0].id.clone(),
        });
        ask(
            &peer,
            Request::EditWidgetLayout {
                edit,
                base_revision: Some(d.revision),
            },
        )
        .unwrap();
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(h.dirs.settings()).unwrap()).unwrap();
        assert!(saved["dashboard"].is_null());
        again.stop();
    }

    #[test]
    fn saving_settings_from_a_window_never_puts_an_old_layout_back() {
        let h = Harness::start();
        let peer = h.client();
        let Reply::Settings(old) = ask(&peer, Request::Settings).unwrap() else {
            panic!("settings")
        };
        ask(
            &peer,
            Request::EditWidgetLayout {
                edit: SurfaceEdit::MenuBar(Edit::ResetToDefaults),
                base_revision: None,
            },
        )
        .unwrap();
        ask(
            &peer,
            Request::EditWidgetLayout {
                edit: SurfaceEdit::Popover(Edit::Remove { id: id("disk-space") }),
                base_revision: None,
            },
        )
        .unwrap();
        // A window that read the settings before the edit saves them with another change.
        let mut stale = old.clone();
        stale.launch_at_login = true;
        ask(
            &peer,
            Request::SaveSettings {
                settings: stale,
                base_revision: None,
            },
        )
        .unwrap();
        let Reply::Settings(now) = ask(&peer, Request::Settings).unwrap() else {
            panic!("settings")
        };
        assert!(now.launch_at_login);
        assert_eq!(now.popover.layout().placements.len(), 2, "the edit of the popup stays");
    }

    #[test]
    fn popover_values_answer_only_the_slow_kinds_the_layout_has() {
        let h = Harness::start();
        let peer = h.client();
        // The disk widget answers from the cached volume list only, filled by the first listing after the start: wait for it, or
        // a fast start asks before it and the widget is left out as still loading.
        let s = super::shared(&h);
        paddock_testkit::wait_until("the first volume listing", || s.disk.cached_volumes().is_some());
        let ask_for = |ids: &[&str]| -> Vec<PopoverState> {
            let placements = ids.iter().map(|s| id(s)).collect();
            let Reply::PopoverValues(v) = ask(&peer, Request::PopoverValues { placements }).unwrap() else {
                panic!("values")
            };
            v.0
        };
        let all = ask_for(&["active-alarms", "disk-space", "cpu-memory", "not-there"]);
        let ids: Vec<String> = all.iter().map(|p| p.id.to_string()).collect();
        assert_eq!(ids, ["active-alarms", "disk-space"], "live and unknown placements are left out");
        // Nothing is wrong and nothing is raised: the calm empty of alarms, and no volume reported by the fake.
        assert!(all.iter().all(|p| matches!(p.state, WidgetState::Empty { .. })), "{all:?}");
        assert!(ask_for(&[]).is_empty());
    }
}

#[test]
fn asking_for_the_tool_offer_reads_the_disks_again_at_once() {
    use dyno_core::hardware::DrivesRead;
    use dyno_core::metrics::Reading;
    use dyno_core::ports::DiskWearSource;
    use dyno_platform::hardware::{FakeBattery, FakeThrottle};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    struct Counting(Arc<AtomicU32>);
    impl DiskWearSource for Counting {
        fn read(&mut self) -> Reading<DrivesRead> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Reading::unavailable("counted")
        }
    }
    let h = Harness::start();
    let peer = h.client();
    let s = shared(&h);
    let reads = Arc::new(AtomicU32::new(0));
    s.hardware.replace_sources(
        Box::new(FakeThrottle(vec![Err(dyno_core::hardware::NoLimit::NotReported("none".into()))])),
        Box::new(Counting(reads.clone())),
        Box::new(FakeBattery(Reading::unavailable("none"))),
    );
    let before = reads.load(Ordering::SeqCst);
    let asks = || assert!(matches!(ask(&peer, Request::ToolOffer).unwrap(), Reply::ToolOffer(_)));
    asks();
    // The answer comes after a read has begun, so another one is refused. Judged before the wait: the agent also reads by itself, 20 s
    // after its start, and that read would be taken for the one that was asked for.
    // clock: data — the shortest time between two reads, longer than any test may run
    assert!(!dyno_agent::hardware::request_reread(&s, std::time::Duration::from_secs(3600)));
    // The read runs on a thread of its own. On a slow machine the agent's own read can have begun with the sources from before, and the
    // request was refused because of it: asked until these sources are read.
    paddock_testkit::wait_until("the disks to be read again", || {
        asks();
        reads.load(Ordering::SeqCst) > before
    });
}

// clock: data — how often the agent looks at its file
const WATCH: Duration = Duration::from_millis(40);

/// Waits (a condition, with the family hang guard) until `agent.json` reads as `want`.
fn wait_for_discovery(dirs: &Dirs, want: &dyno_agent::discovery::Discovery) {
    let held = paddock_testkit::poll_until_within(HANG_GUARD, || {
        dyno_agent::discovery::Discovery::read(&dirs.discovery()).as_ref() == Some(want)
    });
    assert!(
        held,
        "agent.json was never written again: {:?}",
        dyno_agent::discovery::Discovery::read(&dirs.discovery())
    );
}

#[test]
fn a_deleted_discovery_file_is_written_again_by_the_agent_that_holds_the_lock() {
    let _ = captured(); // installs the log capture before the agent starts
    dyno_agent::build_id::set_watch_every_for_tests(WATCH);
    let h = Harness::start();
    let mine = h.running.as_ref().unwrap().discovery.clone();
    assert_eq!(dyno_agent::discovery::Discovery::read(&h.dirs.discovery()).as_ref(), Some(&mine));
    std::fs::remove_file(h.dirs.discovery()).unwrap();
    wait_for_discovery(&h.dirs, &mine);
    // The new file works: a client finds the agent by it.
    let peer = h.client();
    assert!(ask(&peer, Request::Settings).is_ok());
    // The line follows the write: wait for it as a condition.
    paddock_testkit::wait_until("the rewrite to be logged with its reason", || {
        captured()
            .iter()
            .any(|l| l.contains("Discovery file written again") && l.contains("missing"))
    });
}

#[test]
fn a_discovery_file_naming_another_process_is_replaced_while_this_agent_holds_the_lock() {
    dyno_agent::build_id::set_watch_every_for_tests(WATCH);
    let h = Harness::start();
    let mine = h.running.as_ref().unwrap().discovery.clone();
    let other = dyno_agent::discovery::Discovery {
        pid: mine.pid + 1,
        build: "other".into(),
        ..mine.clone()
    };
    other.write(&h.dirs.discovery()).unwrap();
    wait_for_discovery(&h.dirs, &mine);
    let dirs = h.dirs.clone();
    drop(h);
    assert!(
        dyno_agent::discovery::Discovery::read(&dirs.discovery()).is_none(),
        "a stopped agent leaves no file, and the guard does not write one behind it"
    );
}
