#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Keep awake end to end over the fake platform (ER-14): a real IPC connection and the agent's power thread, with
//! `FakePower` standing in for the OS, so no test holds a real machine awake and nothing can put it to sleep.

use dyno_agent::cli::{ask, connect};
use dyno_agent::paths::Dirs;
use dyno_agent::Running;
use dyno_core::power::awake::{AwakeScope, AwakeSpec, AwakeUntil, AwakeView};
use dyno_core::power::{Capability, PowerView};
use dyno_core::protocol::{LiveDetail, Message, Reply, Request};
use dyno_core::time::Timestamp;
use dyno_platform::fake::Fake;
use dyno_platform::PowerPorts;
use paddock_ipc::{BodyOptions, BodyPeer};
use paddock_power::{FakeEvents, FakePower, PowerError, PowerEvent};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

/// How long a test waits for the agent's power thread before it calls the run hung (a guard, never the expected wait).
const HANG_GUARD: Duration = Duration::from_secs(30);

struct Harness {
    running: Option<Running>,
    os: Arc<FakePower>,
    events: Arc<FakeEvents>,
    actions: Arc<dyno_platform::fake::FakePowerActions>,
    signals: Arc<dyno_platform::fake::FakeIdleSignals>,
    fake: Fake,
    dirs: Dirs,
    _tmp: paddock_testkit::PrivateTemp,
}

impl Harness {
    fn start() -> Harness {
        Harness::start_with(|_| {})
    }

    /// Starts the agent; `seed` runs on the data folder first (to leave a marker behind, say).
    fn start_with(seed: impl FnOnce(&Dirs)) -> Harness {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let dirs = Dirs::at(tmp.path().join("data"));
        std::fs::create_dir_all(dirs.root()).unwrap();
        seed(&dirs);
        let (os, events) = (Arc::new(FakePower::new()), Arc::new(FakeEvents::new()));
        let fake = Fake::new();
        fake.add_process(dyno_platform::fake::process(100, "busy", 60.0));
        let mut platform = fake.platform();
        let (actions, signals) = (
            Arc::new(dyno_platform::fake::FakePowerActions::default()),
            Arc::new(dyno_platform::fake::FakeIdleSignals::default()),
        );
        platform.power = PowerPorts {
            os: os.clone(),
            events: events.clone(),
            actions: actions.clone(),
            signals: signals.clone(),
        };
        let running = Running::start(dirs.clone(), platform, Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
        Harness {
            running: Some(running),
            os,
            events,
            actions,
            signals,
            fake,
            dirs,
            _tmp: tmp,
        }
    }

    fn client(&self) -> BodyPeer<Message> {
        connect(&self.dirs).unwrap().0
    }

    /// A connection that receives the pushed power views.
    fn watcher(&self) -> (BodyPeer<Message>, Receiver<PowerView>) {
        let d = dyno_agent::discovery::Discovery::read(&self.dirs.discovery()).unwrap();
        let conn = dyno_agent::wire::connect(&d.endpoint, &d.token().unwrap()).unwrap();
        let (tx, rx) = channel();
        let peer = BodyPeer::start(
            conn,
            BodyOptions::new("the agent").on_push(move |m| {
                if let Message::PowerChanged(v) = m {
                    let _ = tx.send(*v);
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

    fn marker(&self) -> std::path::PathBuf {
        self.dirs.root().join("keep-awake.active")
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(r) = self.running.take() {
            r.stop();
        }
    }
}

fn indefinite() -> AwakeSpec {
    AwakeSpec {
        scope: AwakeScope::System,
        until: AwakeUntil::Indefinite,
    }
}

fn power(r: Reply) -> PowerView {
    match r {
        Reply::Power(v) => *v,
        other => panic!("expected a power view, got {other:?}"),
    }
}

/// The first pushed view that `want` accepts, or a panic naming the views pushed meanwhile. A pushed view is the whole state, and
/// Dyno ADR 0034 refuses only an older view, not another push of the same state (each caller that sees the view differ from its own
/// "before" pushes it). So a test waits for the state it expects, never for "the next push": nightly 9727 (macOS) and 1 of 900 local
/// runs read a push that came before the sleep event's as its answer ("not waiting").
fn view_where(rx: &Receiver<PowerView>, what: &str, want: impl Fn(&PowerView) -> bool) -> PowerView {
    let began = std::time::Instant::now();
    let mut seen = Vec::new();
    loop {
        match rx.recv_timeout(HANG_GUARD.saturating_sub(began.elapsed())) {
            Ok(v) if want(&v) => return v,
            Ok(v) => seen.push(format!("{:?}", v.awake)),
            Err(e) => panic!("{what} was not pushed ({e}); the views pushed meanwhile: {seen:?}"),
        }
    }
}

#[test]
fn a_hold_is_taken_with_the_reason_shown_pushed_and_released_on_stop() {
    let h = Harness::start();
    let (_w, pushed) = h.watcher();
    let c = h.client();
    assert!(matches!(power(ask(&c, Request::PowerState).unwrap()).awake, AwakeView::Off));
    let spec = AwakeSpec {
        scope: AwakeScope::SystemAndDisplay,
        until: AwakeUntil::For { minutes: 60 },
    };
    let v = power(ask(&c, Request::PowerKeepAwake { spec: spec.clone() }).unwrap());
    let AwakeView::Holding {
        spec: held,
        ends: Some(_),
        os_ref,
        ..
    } = v.awake
    else {
        panic!("not holding: {:?}", v.awake)
    };
    assert_eq!((held, os_ref.as_str()), (spec, "fake#1"));
    view_where(&pushed, "the hold, pushed to every app", |v| {
        matches!(v.awake, AwakeView::Holding { .. })
    });
    assert_eq!(h.os.log(), ["acquire#1 SystemAndDisplay keeping awake for 1 h, you asked"]);
    assert!(h.marker().exists(), "a marker says a hold is active");
    assert!(matches!(power(ask(&c, Request::PowerStopKeepAwake).unwrap()).awake, AwakeView::Off));
    view_where(&pushed, "the ended hold", |v| matches!(v.awake, AwakeView::Off));
    assert_eq!(h.os.live(), 0);
    assert!(!h.marker().exists());
}

#[test]
fn a_new_request_replaces_the_hold_without_a_gap() {
    let h = Harness::start();
    let c = h.client();
    ask(&c, Request::PowerKeepAwake { spec: indefinite() }).unwrap();
    ask(
        &c,
        Request::PowerKeepAwake {
            spec: AwakeSpec {
                scope: AwakeScope::System,
                until: AwakeUntil::For { minutes: 5 },
            },
        },
    )
    .unwrap();
    assert_eq!(
        h.os.log(),
        [
            "acquire#1 System keeping awake until you stop it, you asked",
            "acquire#2 System keeping awake for 5 min, you asked",
            "release#1"
        ]
    );
}

#[test]
fn an_invalid_request_is_refused_before_the_os() {
    let h = Harness::start();
    let c = h.client();
    let spec = AwakeSpec {
        scope: AwakeScope::System,
        until: AwakeUntil::For { minutes: 0 },
    };
    let e = ask(&c, Request::PowerKeepAwake { spec }).unwrap_err();
    assert!(e.contains("1 minute"), "{e}");
    assert!(h.os.log().is_empty());
}

#[test]
fn the_os_ending_the_hold_is_shown_and_it_is_taken_again_on_wake() {
    let h = Harness::start();
    let (_w, pushed) = h.watcher();
    let c = h.client();
    ask(&c, Request::PowerKeepAwake { spec: indefinite() }).unwrap();
    view_where(&pushed, "the hold", |v| matches!(v.awake, AwakeView::Holding { .. }));
    // The notification arrives once the power thread subscribed; the fake reports whether anyone listens.
    while !h.events.emit(PowerEvent::Sleeping) {
        std::thread::yield_now();
    }
    let AwakeView::Waiting { why, .. } =
        view_where(&pushed, "the hold the OS ended", |v| !matches!(v.awake, AwakeView::Holding { .. })).awake
    else {
        panic!("not waiting")
    };
    assert_eq!(why, "the computer went to sleep");
    assert_eq!(h.os.live(), 0, "released while asleep");
    assert!(h.events.emit(PowerEvent::Woke));
    view_where(
        &pushed,
        "the hold taken again on wake",
        |v| matches!(&v.awake, AwakeView::Holding { os_ref, .. } if os_ref == "fake#2"),
    );
    assert_eq!(h.os.live(), 1);
}

#[test]
fn a_refusal_ends_it_with_a_reason_and_the_capability_says_why() {
    let h = Harness::start();
    let c = h.client();
    h.os.fail_with(PowerError::Unavailable {
        reason: "this Linux has no logind".into(),
    });
    let v = power(ask(&c, Request::PowerKeepAwake { spec: indefinite() }).unwrap());
    let AwakeView::Ended { why, .. } = v.awake else {
        panic!("not ended")
    };
    assert!(why.contains("this Linux has no logind"), "{why}");
    assert!(matches!(v.caps.keep_awake, Capability::CantTell { reason } if reason.contains("logind")));
    assert!(!h.marker().exists());
    h.os.succeed();
    let v = power(ask(&c, Request::PowerKeepAwake { spec: indefinite() }).unwrap());
    assert!(matches!(v.awake, AwakeView::Holding { .. }));
    assert_eq!(v.caps.keep_awake, Capability::Known);
}

#[test]
fn turning_the_feature_off_refuses_starts_and_ends_a_hold() {
    let h = Harness::start();
    let c = h.client();
    ask(&c, Request::PowerKeepAwake { spec: indefinite() }).unwrap();
    let Reply::Settings(mut s) = ask(&c, Request::Settings).unwrap() else {
        panic!()
    };
    s.power.keep_awake.enabled = false;
    ask(
        &c,
        Request::SaveSettings {
            settings: s,
            base_revision: None,
        },
    )
    .unwrap();
    assert_eq!(h.os.live(), 0);
    assert!(matches!(power(ask(&c, Request::PowerState).unwrap()).awake, AwakeView::Off));
    let e = ask(&c, Request::PowerKeepAwake { spec: indefinite() }).unwrap_err();
    assert!(e.contains("turned off in Settings"), "{e}");
}

#[test]
fn a_marker_from_an_agent_that_did_not_stop_cleanly_is_shown_and_the_hold_is_not_taken_again() {
    let h = Harness::start_with(|dirs| std::fs::write(dirs.root().join("keep-awake.active"), b"1").unwrap());
    let c = h.client();
    let v = power(ask(&c, Request::PowerState).unwrap());
    assert!(matches!(v.awake, AwakeView::Ended { ref why, .. } if why == "Dyno restarted"));
    assert!(h.os.log().is_empty(), "not taken again");
    assert!(!h.marker().exists(), "the marker is consumed");
    // "Turn on again" is a normal start.
    assert!(matches!(
        power(ask(&c, Request::PowerKeepAwake { spec: indefinite() }).unwrap()).awake,
        AwakeView::Holding { .. }
    ));
}

#[test]
fn a_clean_stop_of_the_agent_releases_the_hold_and_removes_the_marker() {
    let mut h = Harness::start();
    let c = h.client();
    ask(&c, Request::PowerKeepAwake { spec: indefinite() }).unwrap();
    let marker = h.marker();
    h.running.take().unwrap().stop();
    assert_eq!(h.os.live(), 0);
    assert!(!marker.exists());
}

/// The number may belong to another program by the time the request arrives.
#[test]
fn a_program_without_its_start_time_is_not_followed() {
    let h = Harness::start();
    let c = h.client();
    let follow = |started| {
        let process = dyno_core::process::ProcessRef { pid: 100, started };
        let spec = AwakeSpec {
            scope: AwakeScope::System,
            until: AwakeUntil::WhileProcess { process },
        };
        ask(&c, Request::PowerKeepAwake { spec })
    };
    let refused = follow(None).unwrap_err();
    assert!(refused.contains("Choose the program again"), "{refused}");
    assert_eq!(h.os.live(), 0);

    // The start time of the very program the fake machine runs. With any other one the next round of the power thread ends the hold, and
    // that round may come before the answer is read.
    let started = dyno_platform::fake::process(100, "busy", 60.0).started.value().copied();
    assert!(started.is_some());
    let AwakeView::Holding { spec, .. } = power(follow(started).unwrap()).awake else {
        panic!("not holding")
    };
    assert!(matches!(spec.until, AwakeUntil::WhileProcess { process } if process.started == started));
}

fn energy(c: &BodyPeer<Message>, days: u32) -> dyno_core::power::energy::EnergyReport {
    match ask(c, Request::EnergyReport { days }).unwrap() {
        Reply::Energy(r) => *r,
        other => panic!("expected an energy report, got {other:?}"),
    }
}

#[test]
fn the_energy_report_starts_with_the_agents_own_start_and_prices_only_the_numbers_given() {
    let h = Harness::start();
    let c = h.client();
    let began = std::time::Instant::now();
    let report = loop {
        let r = energy(&c, 7);
        if r.tracking_since.is_some() {
            break r;
        }
        assert!(began.elapsed() < HANG_GUARD, "the agent never noted its start");
        std::thread::yield_now();
    };
    assert_eq!(report.days.len(), 7);
    assert_eq!(report.source, dyno_core::power::energy::EnergySource::NotSet);
    assert!(report.totals.kwh.is_none());
    let Reply::Settings(mut s) = ask(&c, Request::Settings).unwrap() else {
        panic!()
    };
    s.power.energy.watts_on = Some(60.0);
    s.power.energy.tariff_per_kwh = Some(0.3);
    ask(
        &c,
        Request::SaveSettings {
            settings: s,
            base_revision: None,
        },
    )
    .unwrap();
    let priced = energy(&c, 1);
    assert_eq!(priced.source, dyno_core::power::energy::EnergySource::Estimated);
    assert!(priced.totals.kwh.is_some() && priced.totals.cost.is_some() && priced.totals.co2_kg.is_none());
}

#[test]
fn nothing_is_noted_when_the_energy_log_is_off() {
    let h = Harness::start();
    let c = h.client();
    let Reply::Settings(mut s) = ask(&c, Request::Settings).unwrap() else {
        panic!()
    };
    s.power.energy.enabled = false;
    ask(
        &c,
        Request::SaveSettings {
            settings: s,
            base_revision: None,
        },
    )
    .unwrap();
    let r = energy(&c, 1);
    assert!(!r.enabled);
    // An OS event while it is off adds nothing; the report asks the store, so a note would show as "tracking since".
    h.events.emit(PowerEvent::Sleeping);
    h.events.emit(PowerEvent::Woke);
    let r2 = energy(&c, 1);
    assert_eq!(r.tracking_since, r2.tracking_since);
}

// ---- idle and timed actions (D5): fakes only, the clock is moved by the test, nothing sleeps or shuts down a real machine ----

use dyno_core::power::idle::{BlockerKind, Cause, IdleAction, IdleSettings, IdleView};
use dyno_core::power::timed::{Repeat, TimedAction, TimedEnd, TimedSettings, TimedView};
use dyno_core::settings::Settings;

impl Harness {
    fn shared(&self) -> Arc<dyno_agent::agent::Shared> {
        self.running.as_ref().unwrap().shared.clone()
    }

    /// Waits until the sampler measured the (fake) machine, so an exception that reads it is not "cannot tell".
    fn wait_sampled(&self) {
        let shared = self.shared();
        let began = std::time::Instant::now();
        loop {
            {
                let core = dyno_agent::agent::lock(&shared.core);
                if !core.recent.is_empty() && !core.latest.processes.is_empty() {
                    return;
                }
            }
            assert!(began.elapsed() < HANG_GUARD, "the sampler never measured the fake machine");
            std::thread::yield_now();
        }
    }

    /// One reading round of the idle rule, `skew_ms` after the last one on this service's own clock.
    fn tick(&self, skew_ms: i64) -> IdleView {
        let shared = self.shared();
        shared.power.skew_clock(skew_ms);
        shared.power.idle_tick(&shared);
        shared.power.view().idle
    }

    /// Lets time pass in steps as long as the agent's own, and says how it stands then.
    fn pass(&self, seconds: i64) -> IdleView {
        for _ in 0..seconds / 5 {
            self.tick(5_000);
        }
        self.shared().power.view().idle
    }

    fn settings(&self) -> Settings {
        match ask(&self.client(), Request::Settings).unwrap() {
            Reply::Settings(s) => *s,
            other => panic!("{other:?}"),
        }
    }

    /// Saves the timed actions as a window does.
    fn save(&self, change: impl FnOnce(&mut TimedSettings)) -> Result<(), String> {
        let mut settings = self.settings();
        change(&mut settings.power.timed);
        let request = Request::SaveSettings {
            settings: Box::new(settings),
            base_revision: None,
        };
        ask(&self.client(), request).map(drop)
    }

    fn timed(&self) -> TimedView {
        self.shared().power.view().timed
    }

    fn activity(&self) -> Vec<dyno_core::activity::ActivityEntry> {
        match ask(&self.client(), Request::Activity { limit: 10 }).unwrap() {
            Reply::Activities(rows) => rows,
            other => panic!("{other:?}"),
        }
    }

    /// How the only entry's last turn ended.
    fn ended(&self) -> Option<TimedEnd> {
        self.timed().entries[0].last_run.as_ref().map(|run| run.end)
    }

    /// Plans `action` for a time of day and lets time pass until it is that time. Says what stands there then.
    fn at_its_time(&self, action: IdleAction, repeat: Repeat) -> IdleView {
        self.wait_sampled();
        self.fake.with(|s| s.idle_secs = Some(1));
        self.save(|timed| {
            timed.enabled = true;
            timed.entries = vec![TimedAction::new(7, action, 12 * 60, repeat)];
        })
        .unwrap();
        let next = self.timed().entries[0].next_at.expect("it waits for its time");
        self.tick(next.since(dyno_agent::agent::now()))
    }

    /// The system says it, and the agent has heard it.
    fn system_says(&self, event: PowerEvent) {
        let (_w, pushed) = self.watcher();
        // Nobody hears it before the power thread has subscribed.
        while !self.events.emit(event) {
            std::thread::yield_now();
        }
        view_where(&pushed, "the end of the warning", |v| {
            !matches!(v.idle, IdleView::Countdown { .. }) && v.timed.snoozed.is_none()
        });
    }

    /// The warning stands in a window.
    fn opens_a_window(&self) {
        let IdleView::Countdown { deadline, .. } = self.shared().power.view().idle else {
            panic!("no countdown")
        };
        ask(&self.client(), Request::PowerCountdownShown { deadline }).unwrap();
    }

    fn idle_on(&self, f: impl FnOnce(&mut IdleSettings)) {
        let c = self.client();
        let Reply::Settings(mut s) = ask(&c, Request::Settings).unwrap() else {
            panic!()
        };
        s.power.idle.enabled = true;
        s.power.idle.after_secs = 60;
        s.power.idle.countdown_secs = 30;
        f(&mut s.power.idle);
        ask(
            &c,
            Request::SaveSettings {
                settings: s,
                base_revision: None,
            },
        )
        .unwrap();
        self.wait_sampled();
    }
}

#[test]
fn idle_and_timed_actions_are_off_by_default_and_never_act_on_a_quiet_machine() {
    let h = Harness::start();
    h.wait_sampled();
    h.fake.with(|s| s.idle_secs = Some(100_000));
    assert_eq!(h.tick(60_000), IdleView::Disabled);
    assert!(h.actions.requests().is_empty());
}

#[test]
fn an_idle_computer_gets_a_countdown_and_is_asked_once_at_zero_after_a_fresh_read() {
    let h = Harness::start();
    let (_w, pushed) = h.watcher();
    h.idle_on(|_| {});
    h.fake.with(|s| s.idle_secs = Some(120));
    let IdleView::Countdown { action, cause, .. } = h.tick(1_000) else {
        panic!("no countdown")
    };
    assert_eq!((action, cause), (IdleAction::Sleep, Cause::Idle));
    view_where(&pushed, "the countdown", |v| matches!(v.idle, IdleView::Countdown { .. }));
    assert!(h.actions.requests().is_empty(), "nothing happens before zero");
    assert!(matches!(h.tick(10_000), IdleView::Countdown { .. }));
    assert!(matches!(h.pass(25), IdleView::Acting { .. }), "zero: re-read, all pass, asked");
    assert!(matches!(h.tick(5_000), IdleView::Acting { .. }));
    assert_eq!(h.actions.requests(), [IdleAction::Sleep], "one attempt, the normal way");
}

#[test]
fn activity_during_the_countdown_cancels_it() {
    let h = Harness::start();
    h.idle_on(|_| {});
    h.fake.with(|s| s.idle_secs = Some(120));
    assert!(matches!(h.tick(1_000), IdleView::Countdown { .. }));
    h.fake.with(|s| s.idle_secs = Some(2));
    assert!(matches!(h.tick(40_000), IdleView::Watching { .. }));
    assert!(h.actions.requests().is_empty());
}

/// "Only when plugged in" is a condition of the person: a battery that can't be read doesn't fulfil it, and no battery does.
#[test]
fn a_battery_that_cannot_be_read_is_not_plugged_in() {
    use dyno_core::metrics::{BatterySample, PowerSource, Reading};
    let with = |source| {
        Reading::Available(Some(BatterySample {
            charge: 50.0,
            source,
            health: 100.0,
            cycles: None,
            seconds_to_empty: None,
            missing: None,
        }))
    };
    for (battery, blocks) in [
        (Reading::Available(None), None),
        (with(PowerSource::Ac), None),
        (with(PowerSource::Battery), Some(false)),
        (with(PowerSource::NotKnown), Some(true)),
        (Reading::unavailable("The battery could not be read: refused."), Some(true)),
    ] {
        let h = Harness::start();
        h.idle_on(|i| i.ac_only = true);
        h.fake.with(|s| s.idle_secs = Some(500));
        // The newest measurement is the one that the rule looks at.
        let shared = h.shared();
        let has = |battery: &Reading<Option<BatterySample>>| {
            let core = dyno_agent::agent::lock(&shared.core);
            core.recent.back().is_some_and(|s| s.battery == *battery)
        };
        h.fake.with(|s| {
            let mut sample = s.last_sample.clone().expect("measured before");
            sample.battery = battery.clone();
            s.samples.push_back(sample);
        });
        assert!(paddock_testkit::poll_until_within(HANG_GUARD, || has(&battery)), "it is measured");
        // The agent's own power thread may still be writing down what it saw before the computer was idle: look until the rule has judged.
        let mut view = h.tick(1_000);
        let judged = |view: &IdleView| !matches!(view, IdleView::Watching { blockers, .. } if blockers.is_empty());
        let looked = paddock_testkit::poll_until_within(HANG_GUARD, || {
            view = h.tick(1_000);
            judged(&view)
        });
        assert!(looked, "{battery:?}: {view:?}");
        match (view, blocks) {
            (IdleView::Countdown { .. }, None) => {}
            (IdleView::Watching { blockers, .. }, Some(cant_tell)) => {
                assert_eq!(
                    blockers.iter().map(|b| (b.kind, b.cant_tell)).collect::<Vec<_>>(),
                    [(BlockerKind::Battery, cant_tell)]
                );
            }
            (view, _) => panic!("{battery:?}: {view:?}"),
        }
        assert!(h.actions.requests().is_empty());
    }
}

#[test]
fn an_exception_that_holds_or_cannot_be_read_blocks_and_says_which() {
    let h = Harness::start();
    h.idle_on(|_| {});
    // The sound first: a round of the power thread between the two would find nothing that blocks, and start the countdown.
    h.signals.set(|r| r.audio = dyno_core::metrics::Reading::Available(true));
    h.fake.with(|s| s.idle_secs = Some(500));
    let IdleView::Watching { blockers, .. } = h.tick(1_000) else {
        panic!("not watching")
    };
    assert_eq!(blockers.iter().map(|b| b.kind).collect::<Vec<_>>(), [BlockerKind::Audio]);
    h.signals.set(|r| {
        r.audio = dyno_core::metrics::Reading::Available(false);
        r.stay_awake = dyno_core::metrics::Reading::Unavailable("Windows only lets an administrator list that".into());
    });
    let IdleView::Watching { blockers, .. } = h.tick(1_000) else {
        panic!()
    };
    assert!(
        blockers[0].cant_tell && blockers[0].reason.contains("administrator"),
        "{blockers:?}"
    );
    h.signals
        .set(|r| r.stay_awake = dyno_core::metrics::Reading::Available(vec!["Zoom".into()]));
    let IdleView::Watching { blockers, .. } = h.tick(1_000) else {
        panic!()
    };
    assert!(blockers[0].reason.contains("Zoom"));
    assert!(h.actions.requests().is_empty());
    // The person can switch an exception off; then it no longer blocks.
    h.idle_on(|i| i.exceptions.other_stay_awake = false);
    assert!(matches!(h.tick(1_000), IdleView::Countdown { .. }));
}

#[test]
fn cancel_and_snooze_stop_the_action_and_a_failed_request_is_not_retried() {
    let h = Harness::start();
    let c = h.client();
    h.idle_on(|_| {});
    h.fake.with(|s| s.idle_secs = Some(120));
    h.tick(1_000);
    let v = power(ask(&c, Request::PowerIdleCancel).unwrap());
    assert!(matches!(v.idle, IdleView::Watching { .. }));
    assert!(
        matches!(h.tick(60_000), IdleView::Watching { .. }),
        "still idle, but not re-armed without new activity"
    );
    assert!(h.actions.requests().is_empty());
    h.fake.with(|s| s.idle_secs = Some(1));
    h.tick(1_000);
    h.fake.with(|s| s.idle_secs = Some(200));
    assert!(matches!(h.tick(1_000), IdleView::Countdown { .. }), "new activity re-armed it");
    let v = power(ask(&c, Request::PowerIdleSnooze { minutes: 30 }).unwrap());
    let IdleView::Watching { snoozed_until, .. } = v.idle else {
        panic!()
    };
    assert!(snoozed_until.is_some());
    assert!(matches!(h.tick(60_000), IdleView::Watching { .. }));
    // After the snooze a refusing system is asked once and the rule stops until there is new activity.
    h.actions
        .fail_with(dyno_core::ports::PlatformError::AccessDenied("polkit refused".into()));
    h.tick(31 * 60_000);
    h.pass(40);
    let IdleView::Stopped { why } = h.shared().power.view().idle else {
        panic!("not stopped")
    };
    assert!(why.contains("polkit refused"), "{why}");
    assert_eq!(h.actions.requests().len(), 1);
    h.tick(120_000);
    assert_eq!(h.actions.requests().len(), 1, "no retry in the same idle period");
}

#[test]
fn an_action_the_system_cannot_do_is_shown_in_the_capabilities() {
    let h = Harness::start();
    h.actions
        .make_unavailable(IdleAction::Hibernate, "macOS decides by itself when to hibernate");
    let v = power(ask(&h.client(), Request::PowerState).unwrap());
    assert_eq!(v.caps.sleep, Capability::Known);
    assert!(matches!(v.caps.hibernate, Capability::CantTell { ref reason } if reason.contains("by itself")));
    assert_eq!(v.caps.shut_down, Capability::Known);
}

#[test]
fn a_timed_action_warns_then_asks_once_and_a_once_entry_is_done() {
    let h = Harness::start();
    let IdleView::Countdown { action, cause, .. } = h.at_its_time(IdleAction::Sleep, Repeat::Once) else {
        panic!("no countdown")
    };
    assert_eq!((action, cause), (IdleAction::Sleep, Cause::Timed));
    assert_eq!(h.ended(), Some(TimedEnd::Began));
    assert!(h.actions.requests().is_empty());
    let view = h.pass(10);
    assert!(
        matches!(view, IdleView::Countdown { .. }),
        "using the computer does not cancel a timed action"
    );
    assert!(
        matches!(h.pass(55), IdleView::Acting { .. }),
        "the countdown is the idle rule's 60 s"
    );
    assert_eq!(h.actions.requests(), [IdleAction::Sleep]);
    assert_eq!(h.ended(), Some(TimedEnd::Asked));
    let after = h.settings();
    assert!(after.power.timed.entries[0].done, "a once entry does not run again");
    // A window's older copy of the settings does not bring it back.
    h.save(|timed| {
        timed.entries[0].done = false;
        timed.entries[0].next_at = Some(dyno_agent::agent::now());
    })
    .unwrap();
    assert_eq!(h.settings().power.timed, after.power.timed);
}

#[test]
fn a_time_that_is_over_today_is_not_due() {
    let h = Harness::start();
    let now = dyno_agent::agent::now();
    let zone = dyno_core::time::FixedZone(0);
    let minute = dyno_core::time::local_minute(now, &zone);
    h.save(|timed| {
        timed.enabled = true;
        timed.entries = vec![TimedAction::new(1, IdleAction::ShutDown, minute, Repeat::Once)];
    })
    .unwrap();
    h.tick(1_000);
    let next = h.timed().entries[0].next_at.unwrap();
    assert!(next.since(now) > 23 * dyno_core::time::HOUR, "{next:?}");
    assert_eq!(h.ended(), None);
}

/// Open work can be lost by a shutdown, so it needs a warning in a window. Sleep keeps the work.
#[test]
fn a_shutdown_needs_a_warning_in_a_window() {
    let h = Harness::start();
    assert!(matches!(
        h.at_its_time(IdleAction::ShutDown, Repeat::Daily),
        IdleView::Countdown { .. }
    ));
    h.opens_a_window();
    h.pass(65);
    assert_eq!(h.actions.requests(), [IdleAction::ShutDown]);

    let h = Harness::start();
    h.at_its_time(IdleAction::ShutDown, Repeat::Daily);
    h.pass(65);
    assert!(h.actions.requests().is_empty());
    assert_eq!(h.ended(), Some(TimedEnd::NotShown));
    let entry = &h.timed().entries[0];
    assert!(
        entry.next_at.unwrap() > entry.last_run.as_ref().unwrap().at,
        "it waits for its next time"
    );
    let rows = h.activity();
    assert!(
        rows.iter()
            .any(|r| r.title == "Shut down at 12:00 was not carried out" && r.detail.contains("The warning was not shown")),
        "{rows:?}"
    );

    let h = Harness::start();
    h.idle_on(|rule| rule.action = IdleAction::ShutDown);
    h.fake.with(|s| s.idle_secs = Some(120));
    assert!(matches!(h.tick(1_000), IdleView::Countdown { .. }));
    assert!(matches!(h.pass(40), IdleView::Stopped { ref why } if why.contains("The warning was not shown")));
    assert!(h.actions.requests().is_empty());
    assert!(h.activity().iter().any(|r| r.title == "The idle rule did not shut down"));
}

/// What ends a countdown that somebody sees, before the system is asked.
#[test]
fn a_countdown_ends_with_a_sleep_another_clock_and_a_change_of_its_entry() {
    type Happens = fn(&Harness);
    let ends: [(&str, Happens); 6] = [
        ("the computer goes to sleep", |h| h.system_says(PowerEvent::Sleeping)),
        ("the computer woke", |h| h.system_says(PowerEvent::Woke)),
        ("the clock is ahead", |h| h.shared().power.set_clock(3_600_000)),
        ("the clock is back", |h| h.shared().power.set_clock(-3_600_000)),
        ("switched off", |h| h.save(|timed| timed.enabled = false).unwrap()),
        ("removed", |h| h.save(|timed| timed.entries.clear()).unwrap()),
    ];
    for (what, happens) in ends {
        for snoozed in [false, true] {
            let h = Harness::start();
            h.at_its_time(IdleAction::ShutDown, Repeat::Daily);
            h.opens_a_window();
            if snoozed {
                ask(&h.client(), Request::PowerIdleSnooze { minutes: 5 }).unwrap();
                assert!(h.timed().snoozed.is_some(), "{what}");
            }
            happens(&h);
            let view = h.tick(1_000);
            assert!(!matches!(view, IdleView::Countdown { .. }), "{what}, snoozed {snoozed}: {view:?}");
            assert_eq!(h.timed().snoozed, None, "{what}");
            if what != "removed" {
                assert_eq!(h.ended(), Some(TimedEnd::Missed), "{what}, snoozed {snoozed}");
            }
            h.pass(400);
            assert!(h.actions.requests().is_empty(), "{what}, snoozed {snoozed}");
        }
    }
}

/// What keeps the computer awake is a question of the idle rule. Asking for it takes a program of the system, and a slow one would make a
/// planned action late.
#[test]
fn a_planned_action_does_not_ask_what_keeps_the_computer_awake() {
    for idle_rule in [false, true] {
        let h = Harness::start();
        if idle_rule {
            // Somebody was at the computer until now, so the rule isn't near its time when the countdown begins.
            h.fake.with(|s| s.idle_secs = Some(1));
            h.idle_on(|idle| {
                idle.after_secs = 600;
                idle.countdown_secs = 60;
            });
        }
        h.at_its_time(IdleAction::Sleep, Repeat::Daily);
        h.fake.with(|s| s.idle_secs = Some(5_000));
        let before = h.signals.reads();
        // Up to the last seconds of the warning. Once it is over, the idle rule may ask again.
        assert!(
            matches!(h.pass(55), IdleView::Countdown { cause: Cause::Timed, .. }),
            "idle rule {idle_rule}"
        );
        assert_eq!(h.signals.reads(), before, "idle rule {idle_rule}");
        h.pass(10);
        assert_eq!(h.actions.requests(), [IdleAction::Sleep], "idle rule {idle_rule}");
    }
}

/// Dyno did not run at the planned time, or the computer slept. Two minutes later or two hours, it is not made up for.
#[test]
fn a_planned_time_that_nobody_was_awake_for_is_missed() {
    for late_minutes in [1, 5, 11] {
        let h = Harness::start_with(|dirs| {
            let planned = dyno_agent::agent::now().minus(late_minutes * dyno_core::time::MINUTE);
            let minute = dyno_core::time::local_minute(planned, &dyno_core::time::FixedZone(0));
            let mut settings = Settings::default();
            settings.power.timed.enabled = true;
            settings.power.timed.entries = vec![TimedAction {
                next_at: Some(Timestamp(planned.millis().div_euclid(60_000) * 60_000)),
                ..TimedAction::new(7, IdleAction::Sleep, minute, Repeat::Daily)
            }];
            dyno_agent::files::save(&dirs.settings(), &settings).unwrap();
        });
        let view = h.tick(0);
        assert!(!matches!(view, IdleView::Countdown { .. }), "{late_minutes} minutes: {view:?}");
        assert_eq!(h.ended(), Some(TimedEnd::Missed), "{late_minutes} minutes");
        assert!(h.timed().entries[0].next_at.unwrap() > dyno_agent::agent::now());
        h.pass(100);
        assert!(h.actions.requests().is_empty());
    }

    // The clock goes on by five minutes more than the time that passed, as after a sleep that the system told nobody about.
    let h = Harness::start();
    h.wait_sampled();
    h.fake.with(|s| s.idle_secs = Some(1));
    h.save(|timed| {
        timed.enabled = true;
        timed.entries = vec![TimedAction::new(7, IdleAction::Sleep, 12 * 60, Repeat::Daily)];
    })
    .unwrap();
    let next = h.timed().entries[0].next_at.unwrap();
    h.tick(next.since(dyno_agent::agent::now()) - 60_000);
    assert_eq!(h.ended(), None);
    h.shared().power.set_clock(5 * 60_000);
    let view = h.tick(1_000);
    assert!(!matches!(view, IdleView::Countdown { .. }), "{view:?}");
    assert_eq!(h.ended(), Some(TimedEnd::Missed));
}

/// Dyno was awake at the time and too busy to look: a few minutes later the warning still comes.
#[test]
fn a_busy_dyno_begins_a_few_minutes_late() {
    for (late_minutes, expected) in [(5, TimedEnd::Began), (11, TimedEnd::Missed)] {
        let h = Harness::start();
        h.wait_sampled();
        h.fake.with(|s| s.idle_secs = Some(1));
        h.save(|timed| {
            timed.enabled = true;
            timed.entries = vec![TimedAction::new(7, IdleAction::Sleep, 12 * 60, Repeat::Daily)];
        })
        .unwrap();
        let next = h.timed().entries[0].next_at.unwrap();
        h.tick(next.since(dyno_agent::agent::now()) + late_minutes * dyno_core::time::MINUTE);
        assert_eq!(h.ended(), Some(expected), "{late_minutes} minutes");
    }
}

/// The disk refuses the note that the entry runs. A shutdown that is not noted would come again after every restart.
#[test]
fn a_timed_action_that_cannot_be_noted_does_not_start_and_says_why() {
    let h = Harness::start();
    let file = h.dirs.settings();
    h.save(|timed| timed.entries = vec![TimedAction::new(7, IdleAction::ShutDown, 12 * 60, Repeat::Once)])
        .unwrap();
    // A folder with something in it stands where the file belongs. No system writes a file over that.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("in the way"), "").unwrap();
    let shared = h.shared();
    dyno_agent::agent::lock(&shared.core).settings.power.timed.enabled = true;
    shared.power.configure_idle(&shared);
    h.fake.with(|s| s.idle_secs = Some(1));
    let next = h.timed().entries[0].next_at.unwrap();
    h.tick(next.since(dyno_agent::agent::now()));
    for _ in 0..3 {
        h.tick(100_000);
        let waiting = h.timed().waiting.expect("it says why");
        assert!(waiting.why.starts_with("Dyno could not save the change"), "{waiting:?}");
        assert_eq!(waiting.until, next.plus(dyno_core::power::planned::GRACE_MS));
    }
    assert!(!h.settings().power.timed.entries[0].done, "it is still due");
    // The disk works again: the next look starts the countdown, once.
    std::fs::remove_dir_all(&file).unwrap();
    assert!(matches!(h.tick(1_000), IdleView::Countdown { .. }));
    assert_eq!(h.timed().waiting, None);
    assert!(std::fs::read_to_string(&file).unwrap().contains("\"done\": true"));
    assert!(h.actions.requests().is_empty());
}

#[test]
fn snoozing_a_timed_countdown_delays_the_action_and_a_once_entry_still_runs() {
    let h = Harness::start();
    h.at_its_time(IdleAction::Sleep, Repeat::Once);
    let v = power(ask(&h.client(), Request::PowerIdleSnooze { minutes: 5 }).unwrap());
    assert!(!matches!(v.idle, IdleView::Countdown { .. }), "snooze hides the countdown");
    assert_eq!(v.timed.snoozed.map(|s| s.action), Some(IdleAction::Sleep));
    h.pass(290);
    assert!(h.actions.requests().is_empty(), "snoozed: nothing is asked");
    let back = h.pass(15);
    let again = matches!(back, IdleView::Countdown { cause: Cause::Timed, .. });
    assert!(again, "a snoozed timed action comes back after the snooze, got {back:?}");
    assert!(h.actions.requests().is_empty());
    assert!(matches!(h.pass(65), IdleView::Acting { .. }));
    assert_eq!(h.actions.requests(), [IdleAction::Sleep]);
    assert!(h.settings().power.timed.entries[0].done);
}

#[test]
fn cancelling_a_snoozed_timed_action_ends_it_for_today() {
    let h = Harness::start();
    let c = h.client();
    h.at_its_time(IdleAction::Sleep, Repeat::Daily);
    ask(&c, Request::PowerIdleSnooze { minutes: 5 }).unwrap();
    ask(&c, Request::PowerIdleCancel).unwrap();
    assert_eq!(h.ended(), Some(TimedEnd::Cancelled));
    assert!(!matches!(h.pass(600), IdleView::Countdown { .. }), "cancelled for today");
    assert!(h.actions.requests().is_empty());
}

#[test]
fn invalid_timed_settings_are_refused_with_what_to_fix() {
    let h = Harness::start();
    let e = h
        .save(|timed| timed.entries = vec![TimedAction::new(1, IdleAction::Sleep, 1440, Repeat::Daily)])
        .unwrap_err();
    assert!(e.contains("00:00"), "{e}");
}

#[test]
fn the_idle_view_never_reports_a_rule_that_is_switched_off_even_while_timed_actions_are_on() {
    let h = Harness::start();
    h.wait_sampled();
    h.save(|timed| {
        timed.enabled = true;
        timed.entries = vec![TimedAction::new(1, IdleAction::Sleep, 12 * 60, Repeat::Daily)];
    })
    .unwrap();
    // Half a day before its time, so that it doesn't come during the test.
    let next = h.timed().entries[0].next_at.unwrap();
    h.shared()
        .power
        .skew_clock(next.since(dyno_agent::agent::now()) - 12 * dyno_core::time::HOUR);
    h.fake.with(|s| s.idle_secs = Some(100_000));
    h.signals.set(|r| r.audio = dyno_core::metrics::Reading::Available(true));
    for ms in [1_000, 120_000] {
        assert_eq!(h.tick(ms), IdleView::Disabled, "the idle rule is off, so the card says so");
    }
    assert!(h.actions.requests().is_empty());
    let view = power(ask(&h.client(), Request::PowerState).unwrap());
    assert_eq!(view.idle, IdleView::Disabled);
}
