//! Pictures of Dyno's pages for people to look at, light and dark: the real window, drawn in memory, and the real agent in this process.
//! The agent measures a computer that is made up here, and its history has thirty days.
//!
//! `cargo run -p dyno-app --example pictures -- <out folder> [<id of a page>[:<height>][@<x>,<y>]...]...`, by default the dashboard. The points
//! are clicked first, one after the other, such as a tab. A page that needs more of the computer gets it in [`computer`], [`TOOLS`] or [`past`].

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

extern crate paddock_kit as gpui;

// What the tests' stand-ins look for in the crate that they are in.
use dyno_app_lib::{dto, link, login, service_ops};

#[allow(dead_code, reason = "the tests use the rest")]
#[path = "../src/testrig.rs"]
mod testrig;

use dyno_agent::paths::Dirs;
use dyno_agent::store::Store;
use dyno_app_lib::agent_start::{Paces, Parts};
use dyno_app_lib::shell::NoPixels;
use dyno_app_lib::{app, pages, VERSION};
use dyno_core::alerts::{Alert, AlertKind};
use dyno_core::extras::changes::{Change, ChangeKind};
use dyno_core::health::Severity;
use dyno_core::history::{point_from, AppMinute, CoreBucket, CoreStat, HistoryPoint, Tier};
use dyno_core::metrics::{CoreKind, DiskSample, GpuSample, NetworkSample, Reading, SystemSample, Temperature};
use dyno_core::network_traffic::TrafficCounter;
use dyno_core::process::Measured;
use dyno_core::protocol::{BootRecord, TimelineEvent, TimelineEventKind};
use dyno_core::time::{Timestamp, DAY, HOUR, MINUTE};
use dyno_platform::fake::{process, quiet_sample, Fake};
use gpui::test_support::pictures::Studio;
use gpui::theme::{Accent, Look, Scheme};
use gpui::{px, size};
use paddock_desktop::notices::FakeToaster;
use paddock_desktop::settings;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const GB: u64 = 1_000_000_000;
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
    };
    s.disks = vec![
        disk("System", "/", 1_000, 312, false),
        disk("Archive", "/Volumes/Archive", 4_000, 640, true),
    ];
    s.disk_io.read_bps = f64::from(busy * busy) * 180e6;
    s.disk_io.write_bps = f64::from(busy) * 42e6;
    s.disk_io.busy = Reading::Available(busy * 60.0);
    s.network = vec![NetworkSample {
        name: "Wi-Fi".into(),
        rx_bps: f64::from(load(at.millis() * 3)) * 9e6,
        tx_bps: f64::from(load(at.millis() * 5)) * 1.1e6,
    }];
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
    s.uptime_secs = 3 * 86_400 + 5 * 3_600;
    s
}

/// What the agent measures from now on.
fn computer(fake: &Fake, now: Timestamp) {
    fake.with(|f| f.processes.clear());
    for (n, (name, cpu, mib)) in APPS.into_iter().enumerate() {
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
    fake.with(|f| f.traffic = Some(traffic.collect()));
    for n in 0..600 {
        fake.push_sample(sample(Timestamp(now.millis() + n * 7_000)));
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

/// What the agent has kept from the days before.
fn past(store: &Store, now: Timestamp) {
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
    all.commit().unwrap();
}

/// Dyno with this history on this computer; then `take` with a program that shows it.
fn with_dyno(scheme: Scheme, take: impl FnOnce(&mut Studio)) {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    paddock_env::create_private_dir_all(dirs.root()).unwrap();
    let now = Timestamp(jiff::Timestamp::now().as_millisecond());
    let (store, trouble) = Store::open(&dirs.database(), now).unwrap();
    assert_eq!(trouble, None);
    past(&store, now);
    drop(store);

    let agent = testrig::InProcess::new(dirs.clone(), testrig::Log::default());
    computer(&agent.fake, now);
    let login = testrig::FakeLogin::new(tmp.path());
    let look = Look {
        scheme,
        ..Look::new(Accent::MAGENTA)
    };
    let mut studio = Studio::new(look, gpui::assets::Assets);
    let runs = agent.clone();
    let parts = |front, hub, jobs| Parts {
        dirs,
        launcher: Box::new(runs),
        wanted: Arc::new(|| VERSION.to_string()),
        login: Arc::new(login),
        front,
        pixels: Arc::new(NoPixels),
        hub,
        jobs,
        clock: Arc::new(paddock_jobs::SystemClock),
        paces: Paces::default(),
        report: |_, _| Vec::new(),
        #[cfg(windows)]
        setup_dir: None,
    };
    drop(studio.update(|cx| app::start(parts, Arc::new(FakeToaster::default()), cx)).unwrap());
    studio.update(|cx| {
        settings::change_look(look, cx);
        cx.set_reduce_motion(true);
    });
    let answers = |studio: &mut Studio| studio.update(|cx| app::link(cx).connected());
    while !answers(&mut studio) {
        lives(&mut studio, 1);
    }
    agent.tools("linux", testrig::Tools::new(TOOLS));
    take(&mut studio);
    let link = studio.update(|cx| app::link(cx));
    drop(studio);
    link.quit();
}

/// The page asks and the agent measures while the seconds go by.
fn lives(studio: &mut Studio, seconds: u64) {
    for _ in 0..seconds * 20 {
        studio.update(|_| ());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn main() {
    let mut said = std::env::args().skip(1);
    let out = said.next().expect("the folder for the pictures");
    let mut ids: Vec<_> = said.collect();
    if ids.is_empty() {
        ids.push("dashboard".into());
    }
    std::fs::create_dir_all(&out).unwrap();
    for (name, scheme) in [("light", Scheme::Light), ("dark", Scheme::Dark)] {
        with_dyno(scheme, |studio| {
            for id in &ids {
                let mut said = id.split('@');
                let id = said.next().unwrap_or_default();
                let points: Vec<_> = said.map(|at| at.split_once(',').expect("a place as x,y")).collect();
                let (id, height) = id.split_once(':').unwrap_or((id, "1000"));
                let height = height.parse().expect("a height in units of length");
                studio.update(|cx| {
                    let window = cx.windows()[0];
                    let ready = window.update(cx, |_, w, _| {
                        w.resize(size(px(1440.0), px(height)));
                        // A person looks at it, so the end of a job that the page waits for is not told. It is a window in memory.
                        w.activate_window();
                    });
                    ready.unwrap();
                    pages::go(id, cx);
                });
                let window = studio.update(|cx| cx.windows()[0]);
                // What is in view asks for its values, and only a window that was drawn knows what is in view.
                drop(studio.picture(window));
                let mut file = format!("{id}-{name}.png");
                for (x, y) in points {
                    let number = |n: &str| n.parse().expect("a place in the window");
                    studio.click(window, number(x), number(y));
                    lives(studio, 1);
                    // What came by the click is there only once it was drawn.
                    drop(studio.picture(window));
                    file = format!("{id}-{x}-{y}-{name}.png");
                }
                lives(studio, 6);
                let file = Path::new(&out).join(file);
                studio.picture(window).expect("it can be drawn").save(&file).unwrap();
                println!("{}", file.display());
            }
        });
    }
}
