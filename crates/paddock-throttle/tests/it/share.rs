//! Slots by the 5-minute load, and each step's share of the cores (ER-20, ER-24, ER-48): how many steps run together follows the
//! 5-minute load (several only when the machine is idle enough, one otherwise), and every step admitted while `n` may run gets
//! `1/n` of the test threads through its environment, so steps times threads stay within the cores. Fake loads only (ER-14).
use crate::helpers::*;
use paddock_throttle::gate::{
    LOAD5_BRAKE_SHARE, MAX_AUTO_SLOTS, MEMORY_PER_SLOT_MB, MEMORY_RESERVE_MB, Pressure,
    StepThreads, allowed_slots, step_env, step_threads,
};
use paddock_throttle::lock::{Acquirer, Poll};
use std::time::Duration;

fn at(load5: f64) -> Pressure {
    Pressure {
        load1: Some(load5),
        load5: Some(load5),
        load15: Some(load5),
        idle: Some(100.0),
        memory_mb: Some(64 * 1024),
        idle_prev: Some(100.0),
        recent_steps: 0,
    }
}

/// A rig of `cpus` cores with up to `max` slots at a 5-minute load of `load5`.
fn rig_at(cpus: u32, max: u32, load5: f64) -> (Rig, paddock_throttle::config::Config) {
    let rig = Rig::new();
    rig.load.set(load5);
    let mut cfg = rig.cfg();
    cfg.cpus = cpus;
    cfg.slots = max;
    (rig, cfg)
}

/// A load of the fake machine (its idle share follows it, `FakeLoad::set`) under which the rule allows exactly `n` steps: an idle
/// machine for two, a busy one under the brake for one.
fn load_for(_cpus: u32, n: u32) -> f64 {
    if n >= 2 { 1.0 } else { 20.0 }
}

#[test]
fn the_slot_count_follows_the_free_cores_now_and_the_5_minute_load_only_brakes() {
    let cpus = 14;
    let p = |idle: f64| Pressure {
        idle: Some(idle),
        idle_prev: Some(idle),
        ..at(1.0)
    };
    // One running: the second opens when half the machine (7 of 14 cores) is free, not before.
    assert_eq!(allowed_slots(MAX_AUTO_SLOTS, cpus, &p(100.0), 1, false), 2);
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &p(50.0), 1, false),
        2,
        "7 cores free is one step more"
    );
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &p(49.0), 1, false),
        1,
        "under 7 cores free"
    );
    assert_eq!(allowed_slots(MAX_AUTO_SLOTS, cpus, &p(0.0), 1, false), 1);
    // Nothing running and an idle machine: still at most the auto maximum, whatever the setting.
    assert_eq!(allowed_slots(5, cpus, &p(100.0), 0, false), MAX_AUTO_SLOTS);
    // The steps running keep their slots when the idle share falls: the count never drops below what runs.
    assert_eq!(allowed_slots(MAX_AUTO_SLOTS, cpus, &p(0.0), 2, false), 2);
    assert_eq!(
        allowed_slots(1, cpus, &p(100.0), 0, false),
        1,
        "a maximum of one is one, always"
    );
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &p(100.0), 1, true),
        1,
        "a container run is alone"
    );
}

/// The brake (user decision 420): a 5-minute load of twice the cores or more opens nothing, however idle one reading says the machine is;
/// just under it the free cores decide. The control: the same readings with the load under the brake open the slot.
#[test]
fn the_5_minute_load_brake_closes_the_second_slot_whatever_the_idle_share() {
    let cpus = 14;
    let brake = LOAD5_BRAKE_SHARE * f64::from(cpus);
    let idle = |load5: f64| Pressure {
        load5: Some(load5),
        idle: Some(95.0),
        idle_prev: Some(95.0),
        ..at(1.0)
    };
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &idle(brake - 0.1), 1, false),
        2,
        "control: under the brake"
    );
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &idle(brake), 1, false),
        1,
        "at the brake"
    );
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &idle(200.0), 1, false),
        1
    );
    // The 1-minute load, the 15-minute load and a burst do not decide.
    let p = Pressure {
        load1: Some(80.0),
        load15: Some(80.0),
        ..idle(1.0)
    };
    assert_eq!(allowed_slots(MAX_AUTO_SLOTS, cpus, &p, 1, false), 2);
}

/// The hysteresis: a second slot opens only when this reading and the one a poll earlier both say so; a quiet sample after a busy one, and
/// a first poll with no earlier reading, open nothing. The control: two quiet samples open it.
#[test]
fn two_idle_samples_a_poll_apart_open_the_second_slot_and_one_does_not() {
    let cpus = 14;
    let p = |now: f64, prev: Option<f64>| Pressure {
        idle: Some(now),
        idle_prev: prev,
        ..at(1.0)
    };
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &p(90.0, Some(90.0)), 1, false),
        2,
        "control: two quiet samples"
    );
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &p(90.0, Some(10.0)), 1, false),
        1,
        "quiet after busy"
    );
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &p(10.0, Some(90.0)), 1, false),
        1,
        "busy after quiet"
    );
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &p(90.0, None), 1, false),
        1,
        "no earlier reading"
    );
}

/// The reservation: a step admitted less than `RAMP_SECS` ago has not loaded the CPU yet, so its cores stay reserved and two big starts
/// one poll apart do not both see an idle machine. The control: with no recent step the same idle share opens the slot.
#[test]
fn a_step_just_started_reserves_its_cores_so_two_big_starts_do_not_both_see_an_idle_machine() {
    let cpus = 14;
    let p = |idle: f64, recent: u32| Pressure {
        idle: Some(idle),
        idle_prev: Some(idle),
        recent_steps: recent,
        ..at(1.0)
    };
    // 60 % idle is 8.4 free cores. One step that started a moment ago will take 7 of them.
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &p(60.0, 0), 1, false),
        2,
        "control: the running step already shows in the idle share"
    );
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &p(60.0, 1), 1, false),
        1,
        "its cores are reserved"
    );
    // An idle machine is still idle enough for a step beside a fresh one.
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &p(100.0, 1), 1, false),
        2
    );
    // The reservation never takes a running step's slot.
    assert_eq!(allowed_slots(MAX_AUTO_SLOTS, cpus, &p(0.0, 2), 2, false), 2);
}

/// Memory as before: the steps that fit after the reserve, whatever the cores say; unknown readings open nothing and take nothing away.
#[test]
fn memory_still_limits_and_an_unknown_reading_opens_nothing_and_evicts_nothing() {
    let cpus = 14;
    let open = |memory_mb: Option<u64>| Pressure {
        memory_mb,
        idle: Some(100.0),
        idle_prev: Some(100.0),
        ..at(1.0)
    };
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &open(Some(64 * 1024)), 1, false),
        2,
        "control"
    );
    assert_eq!(
        allowed_slots(
            MAX_AUTO_SLOTS,
            cpus,
            &open(Some(MEMORY_RESERVE_MB + MEMORY_PER_SLOT_MB - 1)),
            1,
            false
        ),
        1,
        "a step more does not fit"
    );
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &open(None), 1, false),
        1,
        "unknown memory"
    );
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &open(None), 2, false),
        2,
        "and the running steps keep theirs"
    );
    let no_idle = Pressure {
        idle: None,
        ..open(Some(64 * 1024))
    };
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &no_idle, 1, false),
        1,
        "unknown idle share"
    );
    assert_eq!(
        allowed_slots(MAX_AUTO_SLOTS, cpus, &at(f64::NAN), 1, false),
        1,
        "a load that is not a number"
    );
}

#[test]
fn each_step_gets_its_share_of_the_cores() {
    assert_eq!(
        step_threads(14, 1),
        StepThreads {
            build_jobs: 2,
            test_threads: 14
        }
    );
    assert_eq!(
        step_threads(14, 2),
        StepThreads {
            build_jobs: 2,
            test_threads: 7
        }
    );
    assert_eq!(
        step_threads(14, 3),
        StepThreads {
            build_jobs: 2,
            test_threads: 4
        }
    );
    for cpus in [1u32, 2, 4, 8, 14, 16, 64] {
        for share in 1..=8u32 {
            let t = step_threads(cpus, share);
            assert!(
                t.build_jobs >= 1 && t.test_threads >= 1,
                "{cpus}/{share}: {t:?}"
            );
            assert!(
                share * t.test_threads <= cpus.max(share),
                "{share} steps x {t:?} on {cpus} cores"
            );
            assert!(
                share * t.build_jobs <= cpus.max(share),
                "{share} steps x {t:?} on {cpus} cores"
            );
        }
    }
}

#[test]
fn the_step_environment_sets_the_share_and_keeps_the_callers_values() {
    let none = |_: &str| None::<String>;
    assert_eq!(
        step_env(14, 2, &none),
        vec![
            ("CARGO_BUILD_JOBS".to_string(), "2".to_string()),
            ("NEXTEST_TEST_THREADS".to_string(), "7".to_string()),
            ("RUST_TEST_THREADS".to_string(), "7".to_string()),
        ]
    );
    // The caller's own value wins (ER-47): it is not set again.
    let caller = |k: &str| (k == "NEXTEST_TEST_THREADS").then(|| "3".to_string());
    let env = step_env(14, 2, &caller);
    assert!(
        env.iter().all(|(k, _)| k != "NEXTEST_TEST_THREADS"),
        "{env:?}"
    );
    assert!(
        env.iter()
            .any(|(k, v)| k == "RUST_TEST_THREADS" && v == "7"),
        "{env:?}"
    );
}

#[test]
fn a_low_load_admits_two_with_half_the_threads_and_a_high_load_one_with_all() {
    let cpus = 14;
    // Idle enough for two: both steps run, each with half the test threads.
    let (rig, cfg) = rig_at(cpus, MAX_AUTO_SLOTS, load_for(cpus, 2));
    let (a, b, c) = (
        rig.agent_with(11, cfg.clone()),
        rig.agent_with(12, cfg.clone()),
        rig.agent_with(13, cfg),
    );
    let mut ha = Acquirer::new(&a.h, req("A")).unwrap();
    let mut hb = Acquirer::new(&b.h, req("B")).unwrap();
    let mut hc = Acquirer::new(&c.h, req("C")).unwrap();
    assert_eq!(ha.poll(), Poll::Held);
    assert_eq!(hb.poll(), Poll::Held, "two together when idle enough");
    assert_eq!(hc.poll(), Poll::Waiting, "not three at this load");
    assert_eq!((ha.share(), hb.share()), (2, 2));
    assert_eq!(step_threads(cpus, hb.share()).test_threads, 7);
    // Busy: one at a time, and the one gets all the threads.
    let (rig, cfg) = rig_at(cpus, MAX_AUTO_SLOTS, load_for(cpus, 1));
    let (a, b) = (rig.agent_with(21, cfg.clone()), rig.agent_with(22, cfg));
    let mut ha = Acquirer::new(&a.h, req("A")).unwrap();
    let mut hb = Acquirer::new(&b.h, req("B")).unwrap();
    assert_eq!(ha.poll(), Poll::Held, "the first always runs");
    assert_eq!(hb.poll(), Poll::Waiting, "one at a time when busy");
    assert_eq!(ha.share(), 1);
    assert_eq!(step_threads(cpus, ha.share()).test_threads, cpus);
}

#[test]
fn a_very_low_load_admits_the_auto_maximum() {
    let cpus = 14;
    let (rig, cfg) = rig_at(cpus, MAX_AUTO_SLOTS, 0.0);
    let ags: Vec<_> = (31..31 + MAX_AUTO_SLOTS + 1)
        .map(|p| rig.agent_with(p, cfg.clone()))
        .collect();
    let mut hs: Vec<_> = ags
        .iter()
        .map(|a| Acquirer::new(&a.h, req("X")).unwrap())
        .collect();
    for h in hs.iter_mut().take(MAX_AUTO_SLOTS as usize) {
        assert_eq!(h.poll(), Poll::Held);
        assert_eq!(h.share(), MAX_AUTO_SLOTS);
    }
    assert_eq!(
        hs[MAX_AUTO_SLOTS as usize].poll(),
        Poll::Waiting,
        "never above the auto maximum"
    );
}

#[test]
fn a_ci_job_on_this_host_makes_normal_runs_yield_even_when_idle() {
    let cpus = 14;
    let (rig, cfg) = rig_at(cpus, MAX_AUTO_SLOTS, 0.0);
    let ci = rig.agent_with(41, cfg.clone());
    let n = rig.agent_with(42, cfg);
    rig.procs.run(41, rig.now() - 50);
    ci.h.mark("ci-s1", 41).unwrap();
    let mut acq = Acquirer::new(&n.h, req("N")).unwrap();
    assert_eq!(
        acq.poll(),
        Poll::Waiting,
        "a CI job's mark holds normal runs whatever the load"
    );
    assert!(ci.h.unmark("ci-s1", 41));
    assert_eq!(acq.poll(), Poll::Held);
}

#[test]
fn when_one_of_two_ends_its_slot_goes_to_the_next_and_the_other_keeps_its_own() {
    let cpus = 14;
    let (rig, cfg) = rig_at(cpus, MAX_AUTO_SLOTS, load_for(cpus, 2));
    let (a, b, c) = (
        rig.agent_with(51, cfg.clone()),
        rig.agent_with(52, cfg.clone()),
        rig.agent_with(53, cfg.clone()),
    );
    let mut ha = Acquirer::new(&a.h, req("A")).unwrap();
    let mut hb = Acquirer::new(&b.h, req("B")).unwrap();
    let mut hc = Acquirer::new(&c.h, req("C")).unwrap();
    assert_eq!(ha.poll(), Poll::Held);
    assert_eq!(hb.poll(), Poll::Held);
    assert_eq!(hc.poll(), Poll::Waiting);
    assert_eq!(rig.held("throttle-"), 2);
    ha.release();
    assert_eq!(rig.held("throttle-"), 1, "only A's slot went");
    assert_eq!(hc.poll(), Poll::Held, "the waiter takes the freed slot");
    assert_eq!(hc.share(), 2);
    assert_eq!(rig.held("throttle-"), 2, "B kept its own slot");
    // The load rises while two run: the next waiter is held to one, and the running two are never stopped.
    rig.load.set(load_for(cpus, 1));
    let d = rig.agent_with(54, cfg);
    let mut hd = Acquirer::new(&d.h, req("D")).unwrap();
    rig.clock.advance(Duration::from_secs(1));
    assert_eq!(hd.poll(), Poll::Waiting);
    hb.release();
    assert_eq!(
        hd.poll(),
        Poll::Waiting,
        "C still runs and the rule allows one"
    );
    hc.release();
    assert_eq!(hd.poll(), Poll::Held);
}

/// Steps that do not queue (user decision 584) get the share of two steps, one function of the cores: no typed number.
#[test]
fn the_fixed_threads_are_the_share_of_two_steps_on_4_14_and_64_cores() {
    use paddock_throttle::gate::fixed_threads;
    let t = |cpus| {
        let f = fixed_threads(cpus);
        (f.build_jobs, f.test_threads)
    };
    assert_eq!((t(4), t(14), t(64)), ((2, 2), (2, 7), (2, 32)));
    assert_eq!(t(1), (1, 1), "one core is one thread");
    assert_eq!(fixed_threads(14), step_threads(14, MAX_AUTO_SLOTS));
}

#[test]
fn the_queue_is_off_by_default_and_the_variable_sets_it_back() {
    use paddock_throttle::config::{Config, QUEUE_DEFAULT};
    use paddock_throttle::places::Host;
    let cfg = |v: Option<&'static str>| {
        Config::from_env(
            &|k| {
                (k == "THROTTLE_QUEUE")
                    .then(|| v.map(String::from))
                    .flatten()
            },
            &Host::none(),
        )
    };
    assert_eq!(cfg(None).0.queue, QUEUE_DEFAULT);
    assert!(cfg(Some("1")).0.queue && !cfg(Some("0")).0.queue);
    let (c, w) = cfg(Some("maybe"));
    assert!(
        c.queue == QUEUE_DEFAULT && w.iter().any(|m| m.contains("THROTTLE_QUEUE")),
        "{w:?}"
    );
}
