//! Pictures of Dyno's pages for people to look at, light and dark: the real window, drawn in memory, and the real agent in this process.
//! The agent measures a computer that is made up here, and its history has thirty days.
//!
//! `cargo run -p dyno-app --example pictures -- <out folder> [--laptop|--full] [<id of a page>[:[<width>x]<height>][@<x>,<y>]...]...`, by default the dashboard.
//! `settings/<id>` is a section of the settings. The points are clicked first, one after the other, such as a tab. With `--laptop` the
//! computer is another one: its memory is soldered, its benchmarks went wrong, its history is short and nobody can say how busy its
//! disk is. With `--full` one program keeps the processor full. A page that needs more of the computer gets it in [`computer`], [`TOOLS`],
//! [`past`], [`hardware`] or [`issues`].

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

extern crate paddock_kit as gpui;

// What the tests' stand-ins look for in the crate that they are in.
use dyno_app_lib::{dto, link, login, service_ops};

#[allow(dead_code, reason = "the tests use the rest")]
#[path = "../src/testrig.rs"]
mod testrig;

use dyno_agent::bench::BenchLauncher;
use dyno_agent::bench_child::{ChildEvents, ChildRequest};
use dyno_agent::paths::Dirs;
use dyno_agent::store::Store;
use dyno_app_lib::agent_start::{Paces, Parts};
use dyno_app_lib::{app, pages, VERSION};
use dyno_core::alarms::custom::{CustomAlertRule, CustomMetric, CustomOp};
use dyno_core::alarms::{AlarmConfig, AlarmEngine, AlarmEvent, ShelveFor};
use dyno_core::alerts::{Alert, AlertKind};
use dyno_core::bench::cpu::TracePoint;
use dyno_core::bench::gpu::{AdapterKind, GpuAdapter};
use dyno_core::bench::wire::PhaseProgress;
use dyno_core::bench::{BenchHistory, BenchKind, BenchMetric, BenchPhase, BenchRun, BenchStatus, KindResult, LoadAtRun, HISTORY_VERSION};
use dyno_core::counters::{CounterKind, CounterUnit};
use dyno_core::disk::volume::{Freshness, NetworkProtocol, Volume, VolumeLocation};
use dyno_core::extras::changes::{Change, ChangeKind};
use dyno_core::facts::SystemFacts;
use dyno_core::hardware::{BatteryCapacity, DiskWear};
use dyno_core::health::Severity;
use dyno_core::history::{point_from, AppMinute, CoreBucket, CoreStat, HistoryPoint, Tier};
use dyno_core::intel_lists::{IntelEdit, NewSource};
use dyno_core::inventory::{CpuInfo, FormFactor, MemoryArray, MemoryKind, MemoryLayout, MemoryModule};
use dyno_core::issues::{Begins, Issue, IssueKind, IssueSource, IssueSourceId, LogRead};
use dyno_core::metrics::{CoreKind, DiskRates, DiskSample, GpuSample, NetworkSample, Reading, SystemSample, Temperature};
use dyno_core::network::{Proto, SocketRow, SocketState};
use dyno_core::network_traffic::TrafficCounter;
use dyno_core::ports::PlatformError;
use dyno_core::process::Measured;
use dyno_core::protocol::Request;
use dyno_core::protocol::{BootRecord, TimelineEvent, TimelineEventKind};
use dyno_core::read_via::ReadVia;
use dyno_core::settings::Settings;
use dyno_core::startup::{StartupEntry, StartupLocation, StartupState};
use dyno_core::throttle::{ThrottleCause, ThrottleEpisode};
use dyno_core::time::{Timestamp, DAY, HOUR, MINUTE};
use dyno_core::widgets::Metric;
use dyno_core::widgets::{PopoverWidget, SurfaceEdit};
use dyno_platform::counters::Entry;
use dyno_platform::fake::{process, quiet_sample, Fake};
use gpui::test_support::pictures::Studio;
use gpui::theme::{Accent, Look, Scheme};
use gpui::{px, size};
use paddock_desktop::notices::{self, FakeToaster};
use paddock_desktop::tray::{self, Event, Memory, Place, Rect};
use paddock_desktop::{settings, windows};
use paddock_proc::Leftover;
use paddock_widgets::Edit;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// The computers that are made up here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Machine {
    Tower,
    Laptop,
    /// The tower, while one program keeps its processor full.
    Full,
}

const GB: u64 = 1_000_000_000;
const GIB: u64 = 1 << 30;
const APPS: [(&str, f32, u64); 7] = [
    ("Studio", 14.0, 5_200),
    ("Browser", 9.0, 3_900),
    ("Builder", 6.5, 2_100),
    ("Music", 2.2, 640),
    ("Mail", 1.4, 820),
    ("Terminal", 0.8, 210),
    ("Notes", 0.3, 180),
];

/// What the system's own programs say. Without this the agent would ask those of the computer that this runs on.
const TOOLS: [(&str, &str); 4] = [
    (
        "systemd-inhibit",
        "WHO UID USER PID COMM WHAT WHY MODE\nMusic 1000 sam 2210 music sleep Playing audio block\nBuilder 1000 sam 2315 builder idle Building block\n",
    ),
    (
        "systemd-analyze",
        "Startup finished in 3.2s (firmware) + 2.1s (loader) + 1.5s (kernel) + 9.7s (userspace) = 16.5s\n5.1s network.service\n2.3s disks.service\n0.8s sound.service\n",
    ),
    (
        "nvidia-smi",
        "# gpu pid type sm mem enc dec fb command\n0 400 C+G 42 18 - - 2150 Studio\n0 401 G 11 6 - 3 640 Browser\n0 403 G 1 0 - - 96 Music\n",
    ),
    (
        "dpkg-query",
        "browser\t128.0.1\nbuilder\t4.7.2\nmail\t9.1\nmusic\t2.14.0\nnotes\t1.3.8\nstudio\t26.1\nterminal\t3.0.5\n",
    ),
];

/// How busy the computer is at a time, from 0 to 1: calm waves, more by day, and a peak now and then.
fn load(at: i64) -> f32 {
    let t = at as f64 / HOUR as f64;
    let by_day = ((t * std::f64::consts::TAU / 24.0 - 2.0).sin() * 0.5 + 0.5) * 0.22;
    let waves = (t * 5.3).sin() * 0.05 + (t * 61.0).sin() * 0.04 + (t * 977.0).sin() * 0.025;
    let peak = if (t * 0.71).fract() < 0.05 { 0.42 } else { 0.0 };
    (0.16 + by_day + waves + peak).clamp(0.02, 0.98) as f32
}

fn sample(at: Timestamp) -> SystemSample {
    let busy = load(at.millis());
    let mut s = quiet_sample(at);
    s.cpu.total = busy * 100.0;
    s.cpu.per_core = (0..12_i64)
        .map(|n| load(at.millis() + n * 977_123) * if n < 8 { 90.0 } else { 160.0 })
        .collect();
    s.cpu.core_kinds = (0..12)
        .map(|n| if n < 8 { CoreKind::Performance } else { CoreKind::Efficiency })
        .collect();
    (s.cpu.frequency_mhz, s.cpu.base_frequency_mhz) = (3_640, 3_200);
    s.memory.total = 32 << 30;
    s.memory.used = ((0.44 + busy * 0.3) * (32_u64 << 30) as f32) as u64;
    s.memory.available = s.memory.total - s.memory.used;
    let disk = |name: &str, mount: &str, total, free, removable| DiskSample {
        id: mount.into(),
        name: name.into(),
        mount: mount.into(),
        total: total * GB,
        free: free * GB,
        removable,
        read_at: Timestamp(0),
    };
    s.disks = vec![
        disk("System", "/", 1_000, 312, false),
        disk("Archive", "/Volumes/Archive", 4_000, 640, true),
    ];
    s.disk_io.rates = Reading::Available(DiskRates {
        read_bps: f64::from(busy * busy) * 180e6,
        write_bps: f64::from(busy) * 42e6,
    });
    s.disk_io.busy = Reading::Available(busy * 60.0);
    s.network = Reading::Available(vec![NetworkSample {
        name: "Wi-Fi".into(),
        rx_bps: f64::from(load(at.millis() * 3)) * 9e6,
        tx_bps: f64::from(load(at.millis() * 5)) * 1.1e6,
    }]);
    s.gpu = Reading::Available(GpuSample {
        name: "Graphics".into(),
        utilization: load(at.millis() * 2) * 80.0,
        memory_used: 3 << 30,
        memory_total: 16 << 30,
    });
    s.temperatures = Reading::Available(vec![Temperature {
        label: "Processor".into(),
        celsius: 41.0 + busy * 40.0,
        critical: Some(100.0),
    }]);
    s.uptime_secs = Reading::Available(3 * 86_400 + 5 * 3_600);
    s
}

/// Who is connected to what: the number of the program in [`APPS`], the other computer and its port.
const CONNECTIONS: [(Option<u32>, &str, u16, SocketState); 8] = [
    (Some(1), "9.9.9.9", 443, SocketState::Established),
    (Some(1), "9.9.9.10", 443, SocketState::Established),
    (Some(1), "149.112.112.112", 443, SocketState::Established),
    (Some(1), "192.168.1.9", 8080, SocketState::CloseWait),
    (Some(3), "149.112.112.10", 443, SocketState::Established),
    (Some(4), "9.9.9.11", 993, SocketState::Established),
    (Some(4), "9.9.9.12", 587, SocketState::Established),
    (None, "9.9.9.13", 443, SocketState::Established),
];

fn connection((app, remote, port, state): (Option<u32>, &str, u16, SocketState)) -> SocketRow {
    SocketRow {
        proto: Proto::Tcp,
        local: "192.168.1.5".parse().unwrap(),
        local_port: 50_000,
        remote: Some((remote.parse().unwrap(), port)),
        state,
        pid: app.map(|n| 400 + n),
        inode: None,
    }
}

/// The lists of addresses that the person doesn't trust, and the one of those that are never marked.
fn lists(agent: &testrig::InProcess) {
    let shared = agent.shared();
    let add = |name: &str, source| IntelEdit::AddList { name: name.into(), source };
    let typed = "198.51.100.7\n198.51.100.8\n203.0.113.0/24\nnot an address!\n".into();
    let file = "198.51.100.40\n198.51.100.41\n".into();
    for edit in [
        add("Typed at work", NewSource::Manual { text: typed }),
        add(
            "From a file",
            NewSource::File {
                file_name: "bad.txt".into(),
                text: file,
            },
        ),
        add(
            "From an address",
            NewSource::Url {
                url: "https://lists.example/bad.txt".into(),
                every_hours: Some(24),
            },
        ),
        IntelEdit::SetEnabled {
            id: "list-2".into(),
            enabled: false,
        },
        IntelEdit::SetAllow {
            text: "192.0.2.10 # the printer\n2001:db8::/32\n".into(),
        },
    ] {
        shared.intel.edit(edit).unwrap();
    }
}

/// What the agent measures from now on.
fn computer(fake: &Fake, machine: Machine, now: Timestamp) {
    fake.with(|f| f.processes.clear());
    let full = machine == Machine::Full;
    for (n, (name, cpu, mib)) in APPS.into_iter().enumerate() {
        let cpu = if full && n == 0 { 81.0 } else { cpu };
        let mut p = process(400 + n as u32, name, cpu);
        p.memory = Measured::Value(mib << 20);
        p.disk_read_bps = Measured::Value(f64::from(cpu) * 1e5);
        p.started = Measured::Value(Timestamp(now.millis() - 5 * HOUR));
        fake.add_process(p);
    }
    let traffic = APPS.into_iter().enumerate().map(|(n, (name, _, mib))| TrafficCounter {
        pid: 400 + n as u32,
        name: name.into(),
        bytes_in: mib * mib * 90,
        bytes_out: mib * 21_000,
    });
    let mut facts = SystemFacts::unknown("Picture OS");
    facts.restart_pending = Reading::Available(true);
    facts.pending_updates = Reading::Available(3);
    facts.disks = Reading::unavailable("Only an administrator may read it.");
    fake.with(|f| {
        f.traffic = Some(traffic.collect());
        f.facts = Some(facts);
        f.sockets = CONNECTIONS.map(connection).into();
        f.startup = STARTS.map(starts).into();
    });
    for n in 0..600 {
        let mut s = sample(Timestamp(now.millis() + n * 7_000));
        if full {
            s.cpu.total = 97.0;
        }
        if machine == Machine::Laptop {
            s.disk_io.busy = Reading::unavailable("The system doesn't say how busy this disk is.");
        }
        fake.push_sample(s);
    }
}

/// What starts when the person signs in: its name and where that is set.
const STARTS: [(&str, StartupLocation); 5] = [
    ("Cloud drive", StartupLocation::LoginItem),
    ("Music helper", StartupLocation::UserLaunchAgent),
    ("Updater", StartupLocation::SystemLaunchAgent),
    ("Printer watcher", StartupLocation::SystemLaunchAgent),
    ("Notes", StartupLocation::LoginItem),
];

fn starts((name, location): (&str, StartupLocation)) -> StartupEntry {
    StartupEntry {
        id: name.into(),
        name: name.into(),
        command: name.into(),
        exe: None,
        location,
        state: StartupState::Enabled,
    }
}

/// A point over a while: the highest and the lowest are beside the average.
fn point(at: i64) -> HistoryPoint {
    let mut p = point_from(&sample(Timestamp(at)));
    (p.cpu_min, p.cpu_max) = (p.cpu * 0.6, (p.cpu * 1.5).min(100.0));
    (p.memory_min, p.memory_max) = (p.memory * 0.97, p.memory * 1.03);
    p
}

/// Each core over the same while.
fn cores(at: i64) -> CoreBucket {
    let at = Timestamp(at);
    let of = |load: f32| CoreStat {
        min: load * 0.6,
        avg: load,
        max: (load * 1.5).min(100.0),
    };
    CoreBucket {
        at,
        cores: sample(at).cpu.per_core.into_iter().map(of).collect(),
    }
}

/// The rules of the person who has this computer.
fn own_rules() -> Vec<CustomAlertRule> {
    let rule = |id: &str, name: &str, metric, op, limit, severity, enabled| CustomAlertRule {
        id: id.into(),
        name: name.into(),
        metric,
        op,
        limit,
        for_secs: 60,
        severity,
        enabled,
    };
    vec![
        // It holds for this computer all the time, so its alarm stays open.
        rule(
            "memory",
            "Memory of the evenings",
            CustomMetric::MemoryUsed,
            CustomOp::Above,
            40.0,
            Severity::Warning,
            true,
        ),
        rule(
            "graphics",
            "Graphics at work",
            CustomMetric::GpuLoad,
            CustomOp::Above,
            90.0,
            Severity::Info,
            false,
        ),
    ]
}

/// Alarms of the last days: open, waiting, put off, with a note, and over.
fn alarms(store: &Store, end: i64) {
    let ago = |back| Timestamp(end - back);
    let raise = |rule: &str, severity, title: &str, detail: &str, back| AlarmEvent::Raise {
        rule: rule.into(),
        key: rule.into(),
        severity,
        title: title.into(),
        detail: detail.into(),
        value: None,
        metric: None,
        ttl_ms: None,
        at: ago(back),
    };
    let memory = |back| {
        raise(
            "threshold:memory",
            Severity::Warning,
            "Memory of the evenings is over its limit",
            "The value is 51.4; the limit is 40.0.",
            back,
        )
    };
    let returned = |key: &str, back| AlarmEvent::Return {
        key: key.into(),
        at: ago(back),
    };
    let (hot, full) = ("alert:highTemperature", "alert:lowDisk");
    let mut events = Vec::new();
    for day in 1..7 {
        events.extend([memory(day * DAY + HOUR), returned("threshold:memory", day * DAY)]);
    }
    events.extend([
        raise(hot, Severity::Warning, "The processor is hot", "It has 96 °C.", 7 * HOUR),
        returned(hot, 6 * HOUR),
        raise(
            full,
            Severity::Critical,
            "System is nearly full",
            "11 GB of 1000 GB are free.",
            5 * HOUR,
        ),
        memory(3 * HOUR),
        raise(
            "baseline:network",
            Severity::Info,
            "Network traffic is far above its usual",
            "82 MiB/s, usually below 4 MiB/s at this hour.",
            2 * HOUR,
        ),
    ]);
    events.sort_by_key(|e| match e {
        AlarmEvent::Raise { at, .. } | AlarmEvent::Return { at, .. } => *at,
        _ => Timestamp(0),
    });
    let zone = dyno_core::time::FixedZone::shared(0);
    let mut engine = AlarmEngine::new(AlarmConfig::default(), zone);
    let mut say = |event| {
        let changes = engine.apply(event);
        for c in &changes {
            store.put_alarm(&c.alarm).unwrap();
            store.put_alarm_event(c).unwrap();
        }
        changes.last().map(|c| c.alarm.id)
    };
    let ids: Vec<_> = events.into_iter().map(|e| say(e).unwrap()).collect();
    let [.., full, memory, network] = ids[..] else { unreachable!() };
    say(AlarmEvent::Note {
        id: full,
        text: "Moved the old videos to the archive.".into(),
        at: ago(4 * HOUR),
    });
    say(AlarmEvent::Acknowledge {
        ids: vec![memory],
        at: ago(2 * HOUR),
    });
    say(AlarmEvent::Shelve {
        id: network,
        how: ShelveFor::Custom(Timestamp(end + 20 * HOUR)),
        at: ago(HOUR),
    });
}

/// What the agent has kept from the days before.
fn past(store: &Store, machine: Machine, now: Timestamp) {
    let end = now.millis() / MINUTE * MINUTE;
    let all = store.batch();
    for (tier, each, back) in [
        (Tier::Raw, 5_000, HOUR),
        (Tier::Minute, MINUTE, DAY),
        (Tier::QuarterHour, 15 * MINUTE, 7 * DAY),
        (Tier::Hour, HOUR, 30 * DAY),
    ] {
        for n in 0..back / each {
            // The newest ones reach up to now, so that no chart has a gap before the first reading.
            let end = if tier == Tier::Raw { now.millis() } else { end };
            let at = end - n * each;
            store.put_point(tier, &point(at)).unwrap();
            store.put_core_point(tier, &cores(at)).unwrap();
        }
    }
    for minute in 0..DAY / MINUTE {
        let at = Timestamp(end - minute * MINUTE);
        let of = |(app, cpu, mib): (&str, f32, u64)| AppMinute {
            at,
            app: app.into(),
            cpu: cpu * (0.6 + load(at.millis())),
            memory: mib << 20,
        };
        store.put_app_minutes(&APPS.map(of)).unwrap();
    }
    for day in 0..30_u64 {
        let at = Timestamp(end - day as i64 * DAY);
        store.put_disk_free("System", at, 1_000 * GB, (312 + day * 4) * GB).unwrap();
        store.put_disk_free("Archive", at, 4_000 * GB, (640 + day / 9) * GB).unwrap();
        store.put_score(at, 78 + (day % 9) as u32).unwrap();
    }
    for (days, seconds) in [16.5, 13.2, 15.1, 13.6, 21.4, 13.9, 14.4].into_iter().enumerate() {
        let boot = BootRecord {
            at: Timestamp(end - 5 * HOUR - days as i64 * 3 * DAY),
            boot_secs: Some(seconds),
            ready_secs: None,
        };
        store.put_boot(&boot).unwrap();
    }
    for (n, days, minutes, cause, lost) in [
        (1, 1, 4, ThrottleCause::Thermal, 35.0),
        (2, 6, 11, ThrottleCause::Power, 22.0),
        (3, 19, 2, ThrottleCause::Thermal, 41.0),
    ] {
        let start = Timestamp(end - days * DAY - 3 * HOUR);
        let slowed = ThrottleEpisode {
            id: format!("slowed-{n}"),
            start,
            end: Some(start.plus(minutes * MINUTE)),
            cause,
            avg_lost_percent: lost * 0.7,
            peak_lost_percent: lost,
            peak_temperature_c: Some(96.0),
        };
        store.put_throttle_episode(&slowed).unwrap();
    }
    store.set_meta("changes.since", &(end - 30 * DAY).to_string()).unwrap();
    let alert = Alert {
        id: "busy".into(),
        at: Timestamp(end - 2 * HOUR),
        kind: AlertKind::LongHighCpu,
        severity: Severity::Warning,
        title: "The processor is busy".into(),
        detail: "Above 90 % for 10 minutes".into(),
    };
    store.put_alert(&alert).unwrap();
    alarms(store, end);
    let event = |back, kind, label: &str| TimelineEvent {
        at: Timestamp(end - back),
        kind,
        label: label.into(),
    };
    for e in [
        event(2 * HOUR, TimelineEventKind::Alert, "The processor is busy"),
        event(9 * HOUR, TimelineEventKind::Network, "Joined another network"),
    ] {
        store.put_event(&e).unwrap();
    }
    let change = |back, kind, title: &str, detail: &str| Change {
        at: Timestamp(end - back),
        kind,
        title: title.into(),
        detail: detail.into(),
    };
    let changes = [
        change(HOUR, ChangeKind::Updated, "Updated Browser", "127.0.4 to 128.0.1"),
        change(3 * HOUR, ChangeKind::Installed, "Installed Notes", "Version 1.3.8"),
        change(26 * HOUR, ChangeKind::StartupAdded, "Music starts with the computer", "Turned on"),
        change(27 * HOUR, ChangeKind::Removed, "Removed Old Player", ""),
    ];
    store.put_changes(&changes, now).unwrap();
    if machine == Machine::Laptop {
        too_little_wear(store, end);
        return all.commit().unwrap();
    }
    for week in 0..60_u64 {
        let at = Timestamp(end - week as i64 * 7 * DAY);
        let wear = DiskWear {
            id: "made-up-1".into(),
            name: "Example Drive 1000".into(),
            capacity: Some(1_000 * GB),
            percent_used: Some((26.0 - week as f32 * 0.3).max(0.0)),
            bytes_written: Some((190_000 - week * 1_400) * GB),
            rated_bytes: Some(600_000 * GB),
            power_on_hours: Some(9_800 - week * 90),
        };
        store.put_hardware_reading("ssd", &wear.id, at, &wear).unwrap();
        let battery = BatteryCapacity {
            id: "made-up-2".into(),
            design: 8_000,
            full: 6_960 + week as u32 * 14,
            cycles: Some(412 - week as u32 * 5),
            rated_cycles: Some(1_000),
            place: None,
        };
        store.put_hardware_reading("battery", &battery.id, at, &battery).unwrap();
    }
    all.commit().unwrap();
}

/// Five days of a drive and a battery, and four weeks of a card that tells nothing of its wear.
fn too_little_wear(store: &Store, end: i64) {
    for day in 0..5_u64 {
        let at = Timestamp(end - day as i64 * DAY);
        let wear = |id: &str, name: &str, used| DiskWear {
            id: id.into(),
            name: name.into(),
            capacity: Some(1_000 * GB),
            percent_used: used,
            bytes_written: used.map(|_| (9_000 - day * 20) * GB),
            rated_bytes: None,
            power_on_hours: Some(310 - day * 9),
        };
        let drive = wear("made-up-3", "Example Laptop Drive", Some(1.0));
        store.put_hardware_reading("ssd", &drive.id, at, &drive).unwrap();
        let card = wear("made-up-4", "Example Card", None);
        let week = Timestamp(end - day as i64 * 7 * DAY);
        store.put_hardware_reading("ssd", &card.id, week, &card).unwrap();
        let battery = BatteryCapacity {
            id: "made-up-5".into(),
            design: 6_000,
            full: 5_950,
            cycles: Some(21 - day as u32),
            rated_cycles: Some(1_000),
            place: None,
        };
        store.put_hardware_reading("battery", &battery.id, at, &battery).unwrap();
    }
}

/// A run of all four benchmarks; `n` runs ago, and `faster` than the usual.
fn run(now: Timestamp, n: i64, faster: f64, label: &str, change: Option<(&str, BenchPhase)>) -> BenchRun {
    let measured = |id: &str, name: &str, value: f64, unit, higher| {
        let around = [0.985, 1.0, 1.012, 0.996, 1.004].map(|x| if higher { value * x * faster } else { value * x / faster });
        BenchMetric::measured(id, name, &around, unit, higher)
    };
    let of = |kind: BenchKind, metrics, details: &[&str]| KindResult {
        kind,
        status: BenchStatus::Done { metrics },
        millis: 41_000,
        method: kind.method_version(),
        trace: Vec::new(),
        details: details.iter().map(|d| (*d).to_string()).collect(),
        needs_folder: false,
        device: (kind == BenchKind::Disk).then(|| "System".to_string()),
        drive: (kind == BenchKind::Disk).then(|| "made-up-system".to_string()),
    };
    let mut cpu = Vec::new();
    for (id, name, value, unit) in [
        ("int", "Integer", 612.0, "MB/s"),
        ("sort", "Sorting", 148.0, "M items/s"),
        ("float", "Float (f64)", 7.4, "GFLOPS"),
        ("simd", "Vector (f32, 128-bit)", 58.0, "GFLOPS"),
    ] {
        cpu.push(measured(
            &format!("cpu-{id}-single"),
            &format!("{name} · one core"),
            value,
            unit,
            true,
        ));
        cpu.push(measured(
            &format!("cpu-{id}-multi"),
            &format!("{name} · all 12 cores"),
            value * 8.7,
            unit,
            true,
        ));
    }
    let mut memory = vec![
        measured("mem-stream-copy-single", "Copy · one thread", 41_300.0, "MB/s", true),
        measured("mem-stream-copy-multi", "Copy · 12 threads", 96_800.0, "MB/s", true),
        measured("mem-latency", "Main memory latency", 97.0, "ns", false),
    ];
    for (n, ns) in [1.1, 1.2, 1.3, 4.4, 5.1, 6.0, 9.5, 14.0, 17.5, 41.0, 88.0, 95.0, 97.0]
        .into_iter()
        .enumerate()
    {
        let bytes = 16_384_u64 << n;
        let name = format!("Latency · {} KiB", bytes / 1024);
        memory.push(measured(&dyno_core::bench::memory::sweep_id(bytes), &name, ns, "ns", false));
    }
    let mut disk = Vec::new();
    for (pattern, read, write) in dyno_core::bench::disk::PATTERNS
        .iter()
        .zip([(3_150.0, 2_480.0), (5_900.0, 4_700.0), (58.0, 91.0), (1_420.0, 760.0)])
        .map(|(p, (r, w))| (p, r, w))
    {
        for (write, value, does) in [(false, read, "read"), (true, write, "write")] {
            let id = |suffix| dyno_core::bench::disk::metric_id(pattern, write, suffix);
            if pattern.random {
                disk.push(measured(
                    &id("iops"),
                    &format!("{} · {does}", pattern.label),
                    value * 256.0,
                    "IOPS",
                    true,
                ));
                disk.push(measured(&id("mbps"), &format!("{} · {does}", pattern.label), value, "MB/s", true));
            } else {
                disk.push(measured(&id(""), &format!("{} · {does}", pattern.label), value, "MB/s", true));
            }
        }
    }
    let gpu = vec![
        measured("gpu-compute", "Compute throughput", 4_350.0, "GFLOPS", true),
        measured("gpu-copy", "Memory copy", 188.0, "GB/s", true),
        measured("gpu-fill", "Fill rate", 121.0, "Gpixel/s", true),
        measured("gpu-geometry", "Geometry", 2_900.0, "Mtri/s", true),
    ];
    BenchRun {
        id: format!("made-up-{n}"),
        started_at: Timestamp(now.millis() - n * 3 * DAY - 2 * HOUR),
        label: label.into(),
        group: change.map(|(group, _)| group.into()),
        phase: change.map(|(_, phase)| phase),
        load: LoadAtRun {
            cpu_percent: 6.0,
            memory_percent: 48.0,
            on_battery: Some(false),
        },
        machine: "Example OS 1.0, Example Processor 12".into(),
        results: vec![
            of(BenchKind::Cpu, cpu, &["Vector width 128 bits"]),
            of(BenchKind::Memory, memory, &[]),
            of(BenchKind::Disk, disk, &["File system apfs", "The cache was bypassed"]),
            of(BenchKind::Gpu, gpu, &[]),
        ],
        old_way: false,
        limited: None,
    }
}

/// A run in which only the memory was measured.
fn went_wrong(now: Timestamp) -> BenchRun {
    let mut run = run(now, 0, 1.0, "After the update", None);
    let mut memory = run.results.remove(1);
    memory.details.clear();
    let ended = |kind: BenchKind, status, device: Option<&str>| KindResult {
        kind,
        status,
        device: device.map(String::from),
        drive: device.map(|name| format!("made-up-{}", name.to_lowercase())),
        trace: Vec::new(),
        ..memory.clone()
    };
    let hot = BenchStatus::Stopped {
        reason: "Stopped for safety: the processor was too hot.".into(),
    };
    let failed = BenchStatus::Failed {
        reason: "The program that measures ended early.".into(),
    };
    let locked = BenchStatus::Unavailable {
        reason: "Dyno could not make a folder to test Work (permission denied). Choose a folder on that drive that you can write to."
            .into(),
    };
    let none = BenchStatus::Unavailable {
        reason: "This computer has no graphics adapter that Dyno can measure.".into(),
    };
    run.results = vec![
        KindResult {
            trace: (1..95).map(trace).collect(),
            ..ended(BenchKind::Cpu, hot, None)
        },
        ended(BenchKind::Disk, failed, Some("System")),
        KindResult {
            needs_folder: true,
            ..ended(BenchKind::Disk, locked, Some("Work"))
        },
        ended(BenchKind::Gpu, none, None),
        memory,
    ];
    run
}

/// A second of a processor that gets hot and slow.
fn trace(secs: u32) -> TracePoint {
    let slow = 1.0 - 0.3 * (f64::from(secs) / 60.0).min(1.0);
    TracePoint {
        secs,
        throughput: 380.0 * slow + f64::from(secs % 7) * 2.0,
        freq_mhz: Some((3_600.0 * slow) as u32),
        temp_c: Some((62.0 + f64::from(secs).min(50.0) * 0.7) as f32),
    }
}

/// A benchmark that has come half way and stays there until it is cancelled.
struct HalfWay;

impl BenchLauncher for HalfWay {
    fn gpu_adapters(&self) -> Result<Vec<GpuAdapter>, String> {
        Err("The program that lists them ended.".into())
    }

    fn run(&self, _: &ChildRequest, events: &dyn ChildEvents) -> (BenchStatus, Leftover) {
        for secs in 1..=75 {
            events.sample(secs, trace(secs).throughput);
        }
        // As the real one: again and again, in seconds.
        while events.stop().is_none() {
            events.progress(&PhaseProgress {
                phase: "cpu-sustained".into(),
                label: "Sustained run, all cores".into(),
                rep: 75,
                of: 300,
                count: 75,
                total: Some(300),
            });
            std::thread::sleep(Duration::from_millis(50));
        }
        let reason = "Cancelled.".into();
        (BenchStatus::Stopped { reason }, Leftover::Nobody)
    }
}

fn benchmarks(machine: Machine, now: Timestamp) -> BenchHistory {
    if machine == Machine::Laptop {
        return BenchHistory {
            version: HISTORY_VERSION,
            runs: vec![went_wrong(now), run(now, 1, 1.0, "Baseline", None)],
        };
    }
    BenchHistory {
        version: HISTORY_VERSION,
        runs: vec![
            run(now, 0, 1.06, "New memory", Some(("New memory", BenchPhase::After))),
            run(now, 1, 1.0, "New memory", Some(("New memory", BenchPhase::Before))),
            run(now, 3, 0.97, "Baseline", None),
        ],
    }
}

/// What the counters say at a time.
fn counters(at: i64) -> Vec<Entry> {
    fn gauge(object: &str, instance: Option<&str>, name: &str, unit: CounterUnit, value: f64) -> Entry {
        Entry::new(object, instance, name, unit, CounterKind::Gauge, value)
    }
    let busy = f64::from(load(at));
    let mut all = vec![
        gauge("Memory", None, "Used", CounterUnit::Bytes, (14.0 + busy * 9.0) * GIB as f64),
        gauge("Memory", None, "Free", CounterUnit::Bytes, (18.0 - busy * 9.0) * GIB as f64),
        gauge("Memory", None, "Compressed", CounterUnit::Bytes, (1.2 + busy * 3.0) * GIB as f64),
        gauge("System", None, "Processes", CounterUnit::Count, 480.0 + (busy * 60.0).round()),
        gauge("System", None, "Threads", CounterUnit::Count, 2_900.0 + (busy * 700.0).round()),
    ];
    for core in 0..12 {
        let of = f64::from(load(at + core * 977_123));
        all.push(gauge("Processor", Some(&core.to_string()), "Busy", CounterUnit::Percent, of * 90.0));
        all.push(gauge(
            "Processor",
            Some(&core.to_string()),
            "Idle",
            CounterUnit::Percent,
            100.0 - of * 90.0,
        ));
    }
    for disk in ["System", "Archive"] {
        all.push(gauge("Disk", Some(disk), "Read", CounterUnit::BytesPerSec, busy * busy * 180e6));
        all.push(gauge("Disk", Some(disk), "Queue", CounterUnit::Number, busy * 3.0));
    }
    all
}

/// What the agent would ask the real computer for; it never does here.
fn hardware(agent: &testrig::InProcess, machine: Machine, now: Timestamp) {
    let volume = |name: &str, mount: &str, capacity, free, location| Volume {
        id: mount.into(),
        name: name.into(),
        identity: Some(format!("made-up-{}", name.to_lowercase())),
        mount: mount.into(),
        fs: "apfs".into(),
        location,
        capacity: Some(capacity * GB),
        free: Some(free * GB),
        rotational: Some(false),
        read_only: false,
        reachable: true,
        whole_volume: true,
        measured_at: None,
        freshness: Freshness::default(),
    };
    let mut drives = vec![
        volume("System", "/", 1_000, 312, VolumeLocation::Internal),
        volume(
            "Archive",
            "/Volumes/Archive",
            4_000,
            640,
            VolumeLocation::External { bus: Some("USB".into()) },
        ),
    ];
    if machine == Machine::Laptop {
        let share = VolumeLocation::Network {
            protocol: NetworkProtocol::Smb,
            host: "nas.example".into(),
        };
        drives.push(volume("Backup", "/Volumes/Backup", 8_000, 2_100, share));
    }
    agent.drives_with(drives);
    let measures = testrig::Measures::until_stopped();
    *measures.adapters.lock().unwrap() = Ok(vec![GpuAdapter {
        index: 0,
        name: "Example Graphics".into(),
        kind: AdapterKind::Discrete,
        backend: "Metal".into(),
        driver: "1.0".into(),
    }]);
    if machine == Machine::Laptop {
        agent.bench_with(Arc::new(HalfWay));
    } else {
        agent.bench_with(measures);
    }

    let shared = agent.shared();
    let module = |slot: &str| MemoryModule {
        slot: slot.into(),
        bank: None,
        capacity_bytes: 16 * GIB,
        speed_mts: Some(6000),
        configured_speed_mts: Some(4800),
        kind: MemoryKind::Ddr5,
        form_factor: FormFactor::Dimm,
        manufacturer: Some("Example".into()),
        part_number: Some("EX5-6000-16".into()),
    };
    let memory = MemoryLayout::Slots(MemoryArray {
        slots: 4,
        max_capacity_bytes: Some(128 * GIB),
        modules: vec![module("DIMM_A2"), module("DIMM_B2")],
    });
    let memory = match machine {
        Machine::Tower | Machine::Full => memory,
        Machine::Laptop => MemoryLayout::unified(32 * GIB, MemoryKind::Lpddr5, None),
    };
    let cpu = CpuInfo {
        name: match machine {
            Machine::Tower | Machine::Full => "Example Processor 12",
            Machine::Laptop => "Apple M4 Pro",
        }
        .into(),
        physical_cores: Some(12),
        logical_cores: if machine == Machine::Laptop { 12 } else { 24 },
        frequency_mhz: Some(3_200),
    };
    dyno_agent::inventory::has(&shared, cpu, memory, ReadVia::Local);

    let paths: Vec<_> = ["\\Memory\\Used", "\\Memory\\Free", "\\Processor(0)\\Busy", "\\Processor(1)\\Busy"]
        .map(String::from)
        .into();
    for back in (0..150).rev() {
        let at = now.millis() - back * 2_000;
        agent.fake.counters.set(counters(at));
        shared.counters.values(&paths, Timestamp(at)).unwrap();
    }
}

/// Dyno with this history on this computer; then `take` with a program that shows it.
fn with_dyno(machine: Machine, scheme: Scheme, take: impl FnOnce(&mut Studio, &Memory, &testrig::InProcess)) {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    paddock_env::create_private_dir_all(dirs.root()).unwrap();
    let now = Timestamp(jiff::Timestamp::now().as_millisecond());
    let (store, trouble) = Store::open(&dirs.database(), now).unwrap();
    assert_eq!(trouble, None);
    past(&store, machine, now);
    drop(store);
    let settings = Settings {
        custom_alerts: own_rules(),
        ..Settings::default()
    };
    dyno_agent::files::save(&dirs.settings(), &settings).unwrap();
    std::fs::write(dirs.benchmarks(), serde_json::to_string(&benchmarks(machine, now)).unwrap()).unwrap();

    let agent = testrig::InProcess::new(dirs.clone(), testrig::Log::default());
    computer(&agent.fake, machine, now);
    agent.fake.counters.set(counters(now.millis()));
    let login = testrig::FakeLogin::new(tmp.path());
    let look = Look {
        scheme,
        ..Look::new(Accent::MAGENTA)
    };
    let mut studio = Studio::new(look, gpui::assets::Assets);
    let runs = agent.clone();
    let parts = |front, pixels, hub, jobs| Parts {
        dirs,
        launcher: Box::new(runs),
        wanted: Arc::new(|| VERSION.to_string()),
        login: Arc::new(login),
        front,
        pixels,
        hub,
        jobs,
        clock: Arc::new(paddock_jobs::SystemClock),
        paces: Paces::default(),
        report: |_, _| Vec::new(),
        mcp_program: || Ok(dyno_app_lib::ai_access::Program::at("/Applications/Dyno.app/Contents/MacOS/dyno")),
        #[cfg(windows)]
        setup_dir: None,
    };
    let icon = Rc::new(Memory::default());
    studio.update(|cx| {
        app::start(
            app::NewVersions::none().unwrap(),
            parts,
            Arc::new(FakeToaster::default()),
            icon.give(),
            cx,
        )
        .unwrap();
        drop(app::show(cx));
        settings::change_look(look, cx);
        cx.set_reduce_motion(true);
    });
    let answers = |studio: &mut Studio| studio.update(|cx| app::link(cx).connected());
    while !answers(&mut studio) {
        lives(&mut studio, 1);
    }
    hardware(&agent, machine, Timestamp(jiff::Timestamp::now().as_millisecond()));
    issues(&agent, Timestamp(jiff::Timestamp::now().as_millisecond()));
    agent.tools("linux", testrig::Tools::new(TOOLS));
    lists(&agent);
    take(&mut studio, &icon, &agent);
    let link = studio.update(|cx| app::link(cx));
    drop(studio);
    link.quit();
}

/// What Dyno told.
fn messages(studio: &mut Studio) {
    use paddock_health::notify::centre::{NewNotice, NoticeScope, NoticeSeverity};
    let told = [
        (NoticeSeverity::Info, "Saved the report", "report-2026-12.pdf"),
        (
            NoticeSeverity::Warning,
            "The disk \"Data\" is almost full",
            "12 GB of 1 TB are free.",
        ),
        (NoticeSeverity::Error, "The benchmark ended early", "The computer went to sleep."),
    ];
    for (severity, title, body) in told {
        studio.update(|cx| notices::post(NewNotice::new(title, "pictures", severity, title, NoticeScope::App).body(body), cx));
        lives(studio, 1);
    }
}

/// A log of this computer that is made up.
struct Log(IssueSourceId, Vec<Issue>);

impl IssueSource for Log {
    fn id(&self) -> IssueSourceId {
        self.0
    }

    fn read(&self, from: Timestamp, _: Timestamp) -> Result<LogRead, PlatformError> {
        LogRead::of(self.1.clone(), from, Begins::At(Timestamp(from.millis() - DAY)))
    }
}

/// The problems of the last two weeks. The page reads them from the logs of the system.
fn issues(agent: &testrig::InProcess, now: Timestamp) {
    use IssueKind::{AppCrash, AppHang, BadShutdown, DiskError, ServiceFailure, StoppedFromOutside};
    let of = |log, back: i64, kind, app: &str, title: &str, says: &str| {
        Issue::new(log, Timestamp(now.millis() - back), kind, app, title, says, &format!("{back}"))
    };
    let crash = |back, app: &str, says: &str| {
        of(
            IssueSourceId::MacReports,
            back,
            AppCrash,
            app,
            &format!("{app} quit unexpectedly"),
            says,
        )
    };
    let mut reports = vec![
        crash(8 * MINUTE, "Notes", "Version 4.11. Exception EXC_CRASH (SIGABRT)."),
        crash(47 * MINUTE, "Notes", "Version 4.11. Exception EXC_BAD_ACCESS (SIGSEGV)."),
        crash(9 * DAY, "Browser", "Version 128.0.1. Exception EXC_CRASH (SIGABRT)."),
        of(
            IssueSourceId::MacReports,
            DAY,
            AppHang,
            "Browser",
            "Browser stopped responding",
            "The main thread did not answer for 12 seconds.",
        ),
        of(
            IssueSourceId::MacReports,
            5 * DAY,
            StoppedFromOutside,
            "Studio",
            "Studio was stopped from outside",
            "Signal SIGTERM",
        ),
    ];
    reports.extend((0..4).map(|n| crash(4 * DAY + n * 9 * MINUTE, "Music", "Version 2.14.0.")));
    let log = |back, kind, app, title, says| of(IssueSourceId::MacLog, back, kind, app, title, says);
    let system = vec![
        log(
            DAY + HOUR,
            BadShutdown,
            "",
            "The Mac shut down without warning (cause 0)",
            "AppleSMC: Previous shutdown cause: 0",
        ),
        log(
            2 * DAY,
            ServiceFailure,
            "backup",
            "backup failed",
            "Service exited with abnormal code: 78",
        ),
        log(
            3 * DAY,
            DiskError,
            "",
            "A disk reported an input/output error",
            "disk4s1: I/O error.",
        ),
    ];
    let shared = agent.shared();
    let logs: [Box<dyn IssueSource>; 2] = [
        Box::new(Log(IssueSourceId::MacReports, reports)),
        Box::new(Log(IssueSourceId::MacLog, system)),
    ];
    shared.issues.read_with(logs.into());
    shared.issues.scan(&shared, None).unwrap();
}

/// The page asks and the agent measures while the seconds go by.
fn lives(studio: &mut Studio, seconds: u64) {
    for _ in 0..seconds * 20 {
        studio.update(|_| ());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The popup of the menu bar with every widget there is, `-default` ones, or with the agent `-away`.
fn popup(studio: &mut Studio, icon: &Memory, agent: &testrig::InProcess, what: &str, file: &Path) {
    let link = studio.update(|cx| app::link(cx));
    if what != "-default" {
        for widget in [
            PopoverWidget::Network,
            PopoverWidget::LastIssue,
            PopoverWidget::PinnedCounters,
            PopoverWidget::TopApps,
        ] {
            let edit = SurfaceEdit::Popover(Edit::Add {
                widget,
                span: None,
                at: None,
            });
            // One that is there already is refused.
            drop(link.call(Request::EditWidgetLayout { edit, base_revision: None }));
        }
    }
    if what != "-default" {
        let shared = agent.shared();
        let at = jiff::Timestamp::now().as_millisecond() - 4 * MINUTE;
        let mut core = dyno_agent::agent::lock(&shared.core);
        let core = &mut *core;
        for (name, side, metric, severity, value, limit) in [
            ("Memory", "over", Metric::Memory, Severity::Critical, 96.0, 90.0),
            (
                "The free space of the archive disk",
                "under",
                Metric::DiskFree,
                Severity::Warning,
                88.0,
                80.0,
            ),
        ] {
            use dyno_core::alarms::feed::{from_threshold, Condition, Observation};
            let crossed = Observation {
                severity,
                title: format!("{name} is {side} its limit"),
                detail: format!("The value is {value:.1}; the limit is {limit:.1}."),
                value: Some(value),
                metric: Some(metric),
                ..from_threshold(name, Condition::Holds)
            };
            drop(core.alarms.observe(&core.store, crossed, Timestamp(at)));
        }
    }
    // The next click would close the one that is open.
    studio.update(tray::close_popover);
    lives(studio, 1);
    let display = studio.update(|cx| cx.displays()[0].id());
    let rect = Rect {
        x: 700.0,
        y: 0.0,
        w: 40.0,
        h: 24.0,
    };
    icon.place.set(Some(Place { rect, display }));
    lives(studio, 2);
    icon.send(Event::Click);
    lives(studio, 3);
    if what == "-away" {
        agent.refuses.store(true, std::sync::atomic::Ordering::SeqCst);
        dyno_app_lib::link::ports::Launcher::finish(agent, Duration::ZERO);
        lives(studio, 3);
    }
    let window = studio.update(|cx| windows::get("tray", cx).expect("the popup is open"));
    drop(studio.picture(window));
    lives(studio, 1);
    studio.picture(window).expect("it can be drawn").save(file).unwrap();
    println!("{}", file.display());
}

fn main() {
    let mut said = std::env::args().skip(1);
    let out = said.next().expect("the folder for the pictures");
    let mut ids: Vec<_> = said.collect();
    let machine = match ids.first().map(String::as_str) {
        Some("--laptop") => Machine::Laptop,
        Some("--full") => Machine::Full,
        _ => Machine::Tower,
    };
    ids.drain(..usize::from(machine != Machine::Tower));
    if ids.is_empty() {
        ids.push("dashboard".into());
    }
    std::fs::create_dir_all(&out).unwrap();
    for (look, scheme) in [("light", Scheme::Light), ("dark", Scheme::Dark)] {
        with_dyno(machine, scheme, |studio, icon, agent| {
            for id in &ids {
                if let Some(what) = id.strip_prefix("popup") {
                    let file = Path::new(&out).join(format!("popup{what}-{look}.png"));
                    popup(studio, icon, agent, what, &file);
                    continue;
                }
                let mut said = id.split('@');
                let id = said.next().unwrap_or_default();
                let points: Vec<_> = said.map(|at| at.split_once(',').expect("a place as x,y")).collect();
                let (id, height) = id.split_once(':').unwrap_or((id, "1000"));
                let (own_width, height) = height
                    .split_once('x')
                    .map_or((None, height), |(width, height)| (Some(width), height));
                let height = height.parse().expect("a height in units of length");
                let section = id.strip_prefix("settings/");
                studio.update(|cx| match section {
                    Some(section) => drop(settings::show_at(section.to_owned().leak(), cx)),
                    None => pages::go(id, cx),
                });
                if id == "messages" {
                    messages(studio);
                }
                lives(studio, 1);
                let (name, width) = section.map_or(("main", 1440.0), |_| ("settings", 900.0));
                let width = own_width.map_or(width, |width| width.parse().expect("a width in units of length"));
                let window = studio.update(|cx| {
                    let window = windows::get(name, cx).expect("the window is open");
                    let ready = window.update(cx, |_, w, _| {
                        w.resize(size(px(width), px(height)));
                        // A person looks at it, so the end of a job that the page waits for is not told. It is a window in memory.
                        w.activate_window();
                    });
                    ready.unwrap();
                    window
                });
                // What is in view asks for its values, and only a window that was drawn knows what is in view.
                drop(studio.picture(window));
                let id = id.replace('/', "-");
                let id = own_width.map_or(id.clone(), |width| format!("{id}-{width}"));
                let mut file = format!("{id}-{look}.png");
                if !points.is_empty() {
                    // What is clicked may first have to come from the agent.
                    lives(studio, 6);
                }
                for (x, y) in points {
                    let number = |n: &str| n.parse().expect("a place in the window");
                    studio.click(window, number(x), number(y));
                    lives(studio, 1);
                    // What came by the click is there only once it was drawn.
                    drop(studio.picture(window));
                    file = format!("{id}-{x}-{y}-{look}.png");
                }
                lives(studio, 6);
                let file = Path::new(&out).join(file);
                studio.picture(window).expect("it can be drawn").save(&file).unwrap();
                println!("{}", file.display());
            }
        });
    }
}
