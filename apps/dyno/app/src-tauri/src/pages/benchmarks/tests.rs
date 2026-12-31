use super::choice::{about, drive_facts, drive_named, has_before, LongWrite, Name, Picked, Preset, Start};
use super::results::*;
use super::view::now;
use crate::app::tests::Stage;
use crate::link::ports::Launcher;
use crate::pages::parts::Tone;
use crate::testrig::Measures;
use dyno_agent::agent::lock;
use dyno_core::bench::cpu::TracePoint;
use dyno_core::bench::estimate::standard;
use dyno_core::bench::gpu::{AdapterKind, GpuAdapter};
use dyno_core::bench::wire::{Liveness, PhaseProgress};
use dyno_core::bench::{
    BenchKind, BenchMetric, BenchPhase, BenchProgress, BenchRun, BenchStatus, KindResult, LoadAtRun, MetricDelta, Verdict,
};
use dyno_core::disk::volume::{NetworkProtocol, Volume, VolumeLocation};
use dyno_core::metrics::{BatterySample, PowerSource, Reading};
use dyno_core::protocol::{Reply, Request};
use dyno_core::time::Timestamp;
use dyno_platform::fake::quiet_sample;
use gpui::number::Region;
use gpui::test_support::Page;
use gpui::TestAppContext;
use std::sync::Arc;
use std::time::Duration;
use BenchKind::{Cpu, Disk, Gpu, Memory};

fn british() -> Region {
    Region::new("en-GB").unwrap()
}

/// With ordinary spaces, so that a test can be read.
fn plain(words: impl Into<String>) -> String {
    words.into().replace('\u{a0}', " ")
}

fn volume(mount: &str, name: &str, location: VolumeLocation) -> Volume {
    Volume {
        id: mount.into(),
        name: name.into(),
        mount: mount.into(),
        fs: "apfs".into(),
        location,
        capacity: Some(1_000_000_000_000),
        free: Some(412_000_000_000),
        rotational: None,
        read_only: false,
        reachable: true,
        whole_volume: true,
        measured_at: None,
        freshness: Default::default(),
    }
}

fn share(name: &str) -> Volume {
    let location = VolumeLocation::Network {
        protocol: NetworkProtocol::Smb,
        host: "nas.example".into(),
    };
    volume(&format!("/Volumes/{name}"), name, location)
}

fn volumes() -> Vec<Volume> {
    let system = volume("/", "Macintosh HD", VolumeLocation::Internal);
    let work = volume("/Volumes/Work", "Work", VolumeLocation::Internal);
    vec![work, system, share("Backup")]
}

fn adapter(index: u32, name: &str) -> GpuAdapter {
    GpuAdapter {
        index,
        name: name.into(),
        kind: AdapterKind::Discrete,
        backend: "Metal".into(),
        driver: String::new(),
    }
}

fn metric(id: &str, label: &str, samples: &[f64]) -> BenchMetric {
    let mut m = BenchMetric::higher(id, label, samples[samples.len() / 2], "MB/s");
    m.samples = samples.to_vec();
    m.min = samples.iter().copied().fold(f64::MAX, f64::min);
    m.max = samples.iter().copied().fold(0.0, f64::max);
    m
}

fn result(kind: BenchKind, status: BenchStatus) -> KindResult {
    KindResult {
        kind,
        status,
        millis: 247_400,
        method: 2,
        trace: Vec::new(),
        details: Vec::new(),
        needs_folder: false,
        device: None,
    }
}

fn run(id: &str, results: Vec<KindResult>) -> BenchRun {
    BenchRun {
        id: id.into(),
        started_at: Timestamp(0),
        label: format!("Run {id}"),
        group: None,
        phase: None,
        load: LoadAtRun::default(),
        machine: "Made-up".into(),
        results,
        old_way: false,
        limited: None,
    }
}

fn done(kind: BenchKind, metrics: Vec<BenchMetric>) -> KindResult {
    result(kind, BenchStatus::Done { metrics })
}

#[test]
fn a_preset_says_what_is_measured_where() {
    let started = |preset| {
        let mut picked = Picked {
            preset,
            own: vec![Gpu, Disk],
            adapter: Some((&adapter(1, "Made-up X")).into()),
            mib: 4096,
            ..Picked::default()
        };
        picked.volumes_came(&volumes());
        let start = picked.start(Name::of(" "), &standard());
        assert_eq!(start.name.label, "Benchmark");
        (start.kinds, start.mib, start.drives, start.adapter, start.minutes)
    };
    let system = || vec!["/".to_string()];
    for (preset, is) in [
        (Preset::Quick, (vec![Cpu, Memory, Disk], Some(256), vec![], None, None)),
        (Preset::Full, (vec![Cpu, Memory, Disk, Gpu], Some(1024), system(), Some(1), None)),
        (Preset::Sustained, (vec![Cpu], None, vec![], None, Some(5))),
        (Preset::Custom, (vec![Disk, Gpu], Some(4096), system(), Some(1), None)),
    ] {
        assert_eq!(started(preset), is, "{preset:?}");
    }
}

#[test]
fn nothing_starts_before_all_is_chosen() {
    let custom = |own: &[BenchKind]| Picked {
        preset: Preset::Custom,
        own: own.to_vec(),
        ..Picked::default()
    };
    assert_eq!(custom(&[]).blocked(true).unwrap(), "Choose what to measure.");
    let mut disk = custom(&[Disk]);
    assert_eq!(disk.blocked(true).unwrap(), "Choose at least one drive to test.");
    assert_eq!(disk.blocked(false), None, "the agent takes the system's drive");
    disk.turn_drive("/");
    assert_eq!(disk.blocked(true), None);
    let write = |sure| Some(LongWrite { gib: 16, sure });
    disk.long_write = write(false);
    assert_eq!(disk.blocked(true).unwrap(), "Tick Yes to confirm the 16 GB write.");
    disk.long_write = write(true);
    assert_eq!(disk.blocked(true), None);
    assert_eq!(disk.start(Name::default(), &standard()).long_write, Some(16));
    // Where no drive is chosen by hand, nothing writes that much.
    disk.preset = Preset::Quick;
    assert_eq!(disk.start(Name::default(), &standard()).long_write, None);
}

#[test]
fn the_drive_of_a_result_is_one_drive_that_is_known() {
    let twins = [volumes(), vec![volume("/Volumes/Work 1", "Work", VolumeLocation::Internal)]].concat();
    assert_eq!(drive_named(Some(&volumes()), "Work").map(|v| v.id.as_str()), Ok("/Volumes/Work"));
    for (there, name, says) in [
        (None, "Work", "is not known"),
        (Some(&twins), "Work", "More than one drive"),
        (Some(&twins), "Gone", "is not there any more"),
    ] {
        let why = drive_named(there.map(Vec::as_slice), name).unwrap_err();
        assert!(why.contains(says), "{why}");
    }
}

/// Another list of the agent may give the same number to another adapter.
#[test]
fn what_is_gone_is_not_chosen_any_more() {
    let mut picked = Picked {
        adapter: Some((&adapter(1, "Made-up X")).into()),
        drives: vec!["/Volumes/Work".into(), "/Volumes/Gone".into()],
        ..Picked::default()
    };
    picked.volumes_came(&volumes());
    assert_eq!(picked.drives, ["/Volumes/Work"]);
    picked.adapters_came(&[adapter(0, "Made-up Y"), adapter(1, "Made-up X")]);
    assert_eq!(picked.adapter.as_ref().map(|a| a.index), Some(1));
    picked.adapters_came(&[adapter(1, "Made-up Y")]);
    assert_eq!(picked.adapter, None);
}

/// A drive that can't be tested any more is not chosen in secret.
#[test]
fn network_drives_go_with_their_switch() {
    let mut picked = Picked {
        preset: Preset::Full,
        ..Picked::default()
    };
    let all = volumes();
    picked.turn_network(&all);
    picked.turn_drive("/");
    picked.turn_drive("/Volumes/Backup");
    picked.turn_network(&all);
    assert_eq!((picked.network, picked.drives), (false, vec!["/".to_string()]));
}

#[test]
fn the_estimate_names_the_time_and_the_drives() {
    let says = |preset, drives: &[&str]| {
        let picked = Picked {
            preset,
            drives: drives.iter().map(|d| (*d).into()).collect(),
            ..Picked::default()
        };
        picked.estimate(&standard(), &volumes())
    };
    let sustained = Some("Takes about 5 minutes.".to_string());
    assert_eq!(says(Preset::Sustained, &[]), sustained);
    assert_eq!(says(Preset::Full, &[]), None, "a drive has to be chosen first");
    let ends = |preset, drives: &[&str]| says(preset, drives).unwrap().split_once(". ").unwrap().1.to_owned();
    assert_eq!(ends(Preset::Quick, &[]), "This writes up to 4 GB to Macintosh HD.");
    assert_eq!(ends(Preset::Full, &["/Volumes/Work"]), "This writes up to 16 GB to Work.");
    assert_eq!(
        ends(Preset::Full, &["/", "/Volumes/Work"]),
        "This writes up to 16 GB to each of the 2 drives."
    );
}

#[test]
fn a_long_write_says_what_it_costs() {
    let mut picked = Picked {
        preset: Preset::Full,
        drives: vec!["/".into()],
        ..Picked::default()
    };
    assert_eq!(picked.long_write_says(&standard()), None);
    picked.long_write = Some(LongWrite { gib: 32, sure: false });
    let one = picked.long_write_says(&standard()).unwrap();
    assert!(one.starts_with("This writes 32 GB more to the chosen drive to measure"), "{one}");
    assert!(one.contains("adds wear to the drive. At most 64 GB"), "{one}");
    picked.turn_drive("/Volumes/Work");
    let two = picked.long_write_says(&standard()).unwrap();
    assert!(two.contains("to each of the 2 chosen drives (64 GB in all)"), "{two}");
}

#[test]
fn a_time_reads_as_a_person_says_it() {
    for (seconds, says) in [
        (0, "about 10 seconds"),
        (34, "about 30 seconds"),
        (89, "about 90 seconds"),
        (90, "about 2 minutes"),
        (260, "about 4 minutes"),
    ] {
        assert_eq!(about(seconds), says, "{seconds}");
    }
}

#[test]
fn a_drive_says_what_it_is() {
    let mut v = volume("/", "Macintosh HD", VolumeLocation::Internal);
    assert_eq!(plain(drive_facts(&v, &british())), "apfs · internal · 412 GB free");
    v.free = None;
    v.read_only = true;
    assert_eq!(drive_facts(&v, &british()), "apfs · internal · free space not known · read-only");
}

#[test]
fn before_and_after_belong_to_one_change() {
    let name = Name::around(" New cooler ", BenchPhase::After);
    assert_eq!(name.label, "New cooler (after)");
    let start = Picked::default().start(name, &standard());
    let Request::StartBenchmark { group, phase, .. } = start.request() else {
        panic!("it starts a run");
    };
    assert_eq!((group.as_deref(), phase), (Some("New cooler"), Some(BenchPhase::After)));
    let mut before = run("1", Vec::new());
    before.group = Some("New cooler".into());
    before.phase = Some(BenchPhase::Before);
    assert!(has_before(&[before.clone()], " New cooler "));
    assert!(!has_before(&[before.clone()], "Another"));
    before.phase = Some(BenchPhase::After);
    assert!(!has_before(&[before], "New cooler"));
    assert!(!has_before(&[run("2", Vec::new())], " "));
}

#[test]
fn a_run_starts_again_on_the_drive_it_was_on() {
    let mut on_backup = result(Disk, BenchStatus::Failed { reason: "No.".into() });
    on_backup.device = Some("Backup".into());
    let like = Start::like(&run("1", Vec::new()), &on_backup, &volumes());
    assert_eq!((like.drives.clone(), like.network), (vec!["/Volumes/Backup".to_string()], true));
    assert_eq!(like.clone().retry(Disk).name.label, "Run 1 (retry)");
    for (folder, last) in [("/Volumes/Backup/Dyno test/", "Dyno test"), (r"D:\Tests", "Tests"), ("/", "folder")] {
        let there = like.clone().in_folder("/Volumes/Backup", folder.into());
        assert_eq!(there.name.label, format!("Run 1 ({last})"));
        assert_eq!((there.kinds, there.folders[0].folder.as_str()), (vec![Disk], folder));
    }
}

#[test]
fn numbers_are_as_exact_as_they_are_read() {
    let r = british();
    for (value, says) in [(1234.6, "1,235"), (56.78, "56.8"), (3.256, "3.26"), (5.0, "5"), (-0.5, "-0.50")] {
        assert_eq!(number(value, &r).replace('−', "-"), says);
    }
    assert_eq!(plain(with_unit(1.0, "episodes", &r)), "1 episode");
    assert_eq!(plain(with_unit(2.0, "episodes", &r)), "2 episodes");
}

#[test]
fn the_newest_run_with_numbers_stands_first() {
    let empty = || {
        run(
            "e",
            vec![result(
                Cpu,
                BenchStatus::Stopped {
                    reason: "Cancelled.".into(),
                },
            )],
        )
    };
    let full = || run("f", vec![done(Cpu, vec![metric("cpu-int-single", "Single", &[1.0])])]);
    assert_eq!(featured(&[]), None);
    assert_eq!(featured(&[empty(), full(), full()]), Some(1));
    assert_eq!(featured(&[empty(), empty()]), Some(0));
}

#[test]
fn a_bar_ends_at_the_best_value() {
    let m = metric("disk-read", "Read", &[80.0, 90.0, 100.0]);
    let whole = spread(&m, None).unwrap();
    assert_eq!((whole.low, whole.middle, whole.high), (0.8, 0.9, 1.0));
    assert_eq!(spread(&m, Some(200.0)).unwrap().high, 0.5);
    assert_eq!(spread(&metric("x", "X", &[80.0]), None), None, "one measurement has no range");
    let older = [
        run("1", vec![done(Disk, vec![metric("disk-read", "Read", &[120.0])])]),
        run("2", vec![done(Disk, vec![metric("disk-read", "Read", &[f64::NAN])])]),
        run("3", vec![done(Memory, vec![metric("disk-read", "Read", &[900.0])])]),
    ];
    assert_eq!(best(&older, Disk, &m), Some(120.0));
    let lower = BenchMetric::lower("mem-latency", "Latency", 90.0, "ns");
    let older = [
        run("1", vec![done(Memory, vec![lower.clone()])]),
        run(
            "2",
            vec![done(
                Memory,
                vec![BenchMetric {
                    value: 80.0,
                    ..lower.clone()
                }],
            )],
        ),
    ];
    assert_eq!(best(&older, Memory, &lower), Some(80.0));
}

#[test]
fn a_range_is_said_only_where_there_is_one() {
    let r = british();
    assert_eq!(range(&metric("disk-read", "Read", &[80.0, 120.0]), &r).unwrap(), "80 to 120");
    assert_eq!(range(&metric("disk-read", "Read", &[80.0]), &r).unwrap(), "one measurement");
    assert_eq!(range(&metric("cpu-sustained-peak", "Peak", &[80.0]), &r), None);
}

#[test]
fn reads_that_came_from_the_memory_are_named() {
    let mut cached = result(Disk, BenchStatus::Done { metrics: vec![] });
    cached.details = vec!["Direct I/O: no (the file system refused it)".into()];
    let direct = result(Disk, BenchStatus::Done { metrics: vec![] });
    let one = |id, label| metric(id, label, &[1.0]);
    for (id, label, is) in [
        ("disk-seq-read", "Sequential", true),
        ("disk-read-q32", "Random", true),
        ("disk-x", "Random read", true),
        ("disk-write", "Write", false),
        ("disk-spread", "Thread count", false),
    ] {
        assert_eq!(may_be_cached(&cached, &one(id, label)), is, "{id}");
        assert!(!may_be_cached(&direct, &one(id, label)), "{id}");
    }
    assert!(may_be_cached(&direct, &one("disk-x", "Read (may be cached)")));
}

#[test]
fn the_latency_stands_in_a_chart_and_not_in_the_list() {
    let latency = |id: &str, ns| BenchMetric::lower(id, "Latency", ns, "ns");
    let metrics = [
        latency("mem-latency-512m", 98.0),
        latency("mem-latency-16k", 1.1),
        latency("mem-latency-1m", f64::NAN),
        metric("mem-copy", "Copy", &[1.0]),
    ];
    assert_eq!(listed(&metrics).map(|m| m.id.as_str()).collect::<Vec<_>>(), ["mem-copy"]);
    let points = sweep(&metrics);
    assert_eq!(points, [(16 << 10, 1.1), (512 << 20, 98.0)]);
    assert_eq!(
        plain(sweep_says(&points, &british()).unwrap()),
        "Latency rises from 1.10 ns at 16 KB to 98 ns at 512 MB (log scale)"
    );
    assert_eq!(sweep_says(&points[..1], &british()), None);
}

#[test]
fn a_long_run_says_how_it_goes() {
    let point = |secs, throughput| TracePoint {
        secs,
        throughput,
        freq_mhz: Some(3300),
        temp_c: Some(84.4),
    };
    let trace = [point(1, 1004.0), point(2, 812.0)];
    let says = "2 seconds measured, last 812 GFLOPS, highest 1,004 GFLOPS · 3,300 MHz · 84 °C";
    assert_eq!(plain(trace_says(&trace, &british()).unwrap()), says);
    let bare = [TracePoint {
        freq_mhz: None,
        temp_c: None,
        ..trace[0]
    }];
    let says = "1 second measured, last 1,004 GFLOPS, highest 1,004 GFLOPS";
    assert_eq!(plain(trace_says(&bare, &british()).unwrap()), says);
    assert_eq!(trace_says(&[], &british()), None);
}

#[test]
fn each_end_without_numbers_says_why_and_what_next() {
    let of = |status: BenchStatus| {
        let e = ended(&status, "Monday").unwrap();
        (e.how, e.tone, e.why, e.again)
    };
    let reason = |r: &str| r.to_string();
    assert!(ended(&BenchStatus::Done { metrics: vec![] }, "Monday").is_none());
    for (status, how, tone, why, again) in [
        (
            BenchStatus::Unavailable {
                reason: reason("No adapter."),
            },
            "Not measured",
            Tone::Info,
            "This run of Monday could not measure. No adapter.",
            false,
        ),
        (
            BenchStatus::Stopped {
                reason: reason("Cancelled."),
            },
            "Cancelled",
            Tone::Info,
            "Cancelled.",
            false,
        ),
        (
            BenchStatus::Stopped {
                reason: reason("Stopped for safety: the processor was too hot."),
            },
            "Stopped for safety",
            Tone::Warning,
            "The processor was too hot. Let it cool, then run again.",
            false,
        ),
        (
            BenchStatus::Failed {
                reason: reason("It ended early."),
            },
            "Failed",
            Tone::Danger,
            "It ended early. Run it again. If it fails again, send a problem report from the Help menu.",
            true,
        ),
    ] {
        assert_eq!(of(status), (how, tone, why.to_string(), again));
    }
}

#[test]
fn a_change_has_a_sign_and_a_word() {
    let delta = |change_percent, verdict| MetricDelta {
        kind: Cpu,
        id: "x".into(),
        label: "X".into(),
        unit: "s".into(),
        higher_is_better: true,
        before: 1.0,
        after: 1.0,
        change_percent,
        before_spread: 0.0,
        after_spread: 0.0,
        unsteady: false,
        verdict,
    };
    for (percent, v, says) in [
        (4.21, Verdict::Better, "Better +4.2 %"),
        (-12.0, Verdict::Worse, "Worse −12.0 %"),
        (0.0, Verdict::Same, "No real change 0.0 %"),
    ] {
        let d = delta(percent, v);
        assert_eq!(plain(format!("{} {}", verdict(v).0, change(&d, &british()))), says);
    }
}

#[test]
fn a_run_says_what_it_measured_and_how_busy_it_was() {
    let mut r = run(
        "1",
        vec![
            done(Cpu, vec![]),
            KindResult {
                device: Some("Work".into()),
                ..done(Disk, vec![])
            },
            KindResult {
                device: Some("Macintosh HD".into()),
                method: 3,
                ..done(Disk, vec![])
            },
            result(Gpu, BenchStatus::Failed { reason: "No.".into() }),
        ],
    );
    r.load = LoadAtRun {
        cpu_percent: 12.0,
        memory_percent: 48.0,
        on_battery: Some(true),
    };
    assert_eq!(measured(&r), "Processor, Disk");
    assert_eq!(devices(&r), "Work, Macintosh HD");
    assert_eq!(methods(&r), "Methods 2, 3");
    assert_eq!(
        plain(load(&r, &british())),
        "The computer at the start: 12 % CPU, 48 % memory, on battery"
    );
    assert!(!was_busy(&r));
    r.load.cpu_percent = 21.0;
    assert!(was_busy(&r));
    r.old_way = true;
    assert_eq!(methods(&r), "Old (1.0)");
    let none = run("2", vec![]);
    assert_eq!(
        (measured(&none).as_str(), devices(&none).as_str()),
        ("Nothing finished", "This computer")
    );
    assert_eq!(took(&r.results[0]), "4:07");
}

#[test]
fn a_run_in_progress_says_where_it_is() {
    let mut p = BenchProgress {
        kinds: vec![Cpu, Memory, Disk],
        done: vec![Cpu],
        current: Some(Memory),
        run_id: "1".into(),
        started_at: Timestamp(0),
        phase: None,
        liveness: Liveness::Running,
        limited: None,
        trace: Vec::new(),
    };
    let steps = |p: &BenchProgress| p.kinds.iter().map(|k| step(p, *k)).collect::<Vec<_>>();
    assert_eq!(steps(&p), ["Done", "Measuring…", "Waiting"]);
    p.liveness = Liveness::NotResponding;
    assert_eq!(steps(&p)[1], "Not responding");
    let phase = |phase: &str, rep, of, count, total| PhaseProgress {
        phase: phase.into(),
        label: String::new(),
        rep,
        of,
        count,
        total,
    };
    assert_eq!(passes(&phase("cpu", 2, 5, 0, Some(5))), ("2 of 5 passes done".into(), 0.4));
    assert_eq!(passes(&phase("cpu", 0, 1, 0, None)), ("0 of 1 pass done".into(), 0.0));
    assert_eq!(passes(&phase("cpu", 0, 0, 0, None)).1, 0.0, "nothing divides by zero");
    assert_eq!(passes(&phase("cpu-sustained", 1, 1, 75, Some(300))), ("1:15 of 5:00".into(), 0.25));
    assert_eq!(liveness(Liveness::Running), None);
}

/// The page over a stand-in, with only the processor chosen.
fn page_with(stage: &Stage, launcher: Arc<Measures>) -> Page {
    stage.agent.bench_with(launcher);
    stage.agent.drives_with(volumes());
    let main = stage.main();
    main.click("benchmarks");
    stage.until("the form is there", || main.shows("preset Custom"));
    main.click("preset Custom").click("kind memory");
    main
}

/// Time passes until this holds: the page looks at a run once a second.
fn while_it_runs(stage: &Stage, what: &str, holds: impl Fn() -> bool) {
    stage.until(what, || {
        stage.cx.executor().advance_clock(Duration::from_secs(1));
        holds()
    });
}

#[gpui::test]
fn a_benchmark_starts_only_by_a_click_and_ends_with_cancel(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = page_with(&stage, Measures::until_stopped());
    assert!(!main.shows("cancel-benchmark"));
    main.click("run-benchmarks");
    while_it_runs(&stage, "it measures", || main.shows("cancel-benchmark"));
    main.click("cancel-benchmark");
    while_it_runs(&stage, "it was cancelled", || {
        main.shows("Cancelled") && main.shows("run-benchmarks")
    });
}

/// Another page in between doesn't end the run.
#[gpui::test]
fn a_run_goes_on_while_another_page_is_open(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = page_with(&stage, Measures::until_stopped());
    main.click("run-benchmarks");
    while_it_runs(&stage, "it measures", || main.shows("cancel-benchmark"));
    main.click("lifespan");
    stage.cx.run_until_parked();
    main.click("benchmarks");
    while_it_runs(&stage, "it still measures", || main.shows("cancel-benchmark"));
}

/// Two runs around a change: the second one says what changed, and the table compares the two that are ticked.
#[gpui::test]
fn two_runs_are_compared_and_one_is_deleted(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let stand_in = Measures::at_once(100.0);
    let main = page_with(&stage, stand_in.clone());
    main.resize(1280.0, 3000.0);
    main.click("change-name").type_text("New cooler");
    main.click("measure-before");
    while_it_runs(&stage, "the first run is there", || {
        main.shows("New cooler (before)") && main.shows("row-0")
    });
    stand_in.finds(200.0);
    main.click("measure-after");
    while_it_runs(&stage, "the change is told", || {
        main.shows("+100.0\u{a0}% compared with the run before")
    });
    let ids = {
        let Ok(Reply::Benchmarks(o)) = stage.link().call(Request::Benchmarks) else {
            panic!("the agent names its runs");
        };
        o.runs.iter().map(|r| r.id.clone()).collect::<Vec<_>>()
    };
    main.click(&format!("tick {}", ids[0]))
        .click(&format!("tick {}", ids[1]))
        .click("compare");
    stage.until("they are compared", || main.shows("Better") && main.shows("close-comparison"));
    main.click_other("row-0").click("Delete…");
    assert!(main.shows("Delete the run “New cooler (after)”? It can't be brought back."));
    assert!(main.shows("row-1"), "nothing goes before the person says so");
    main.click("delete-run");
    stage.until("it is gone", || !main.shows("row-1"));
    assert!(!main.shows("close-comparison"), "a comparison with a run that is gone goes with it");
}

/// The agent asks before it measures on battery. No starts nothing, and yes holds for that run.
#[gpui::test]
fn on_battery_the_person_is_asked_first(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let mut sample = quiet_sample(now());
    sample.battery = Reading::Available(BatterySample {
        charge: 80.0,
        source: PowerSource::Battery,
        health: 100.0,
        cycles: None,
        seconds_to_empty: None,
    });
    stage.agent.fake.push_sample(sample);
    let main = page_with(&stage, Measures::until_stopped());
    let shared = stage.agent.shared();
    let on_battery = || lock(&shared.core).recent.back().is_some_and(|s| s.battery.value().is_some());
    stage.until("the agent knows of the battery", on_battery);
    main.click("run-benchmarks");
    stage.until("it asks", || main.shows("battery-question"));
    main.click("not-on-battery");
    assert!(!main.shows("battery-question"));
    assert!(shared.bench.overview().running.is_none(), "nothing began");
    main.click("run-benchmarks");
    stage.until("it asks again", || main.shows("battery-question"));
    main.click("on-battery");
    while_it_runs(&stage, "it measures", || main.shows("cancel-benchmark"));
}

/// A failure leads on: the same can be measured again from its result.
#[gpui::test]
fn what_failed_can_be_measured_again(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let stand_in = Measures::at_once(100.0);
    stand_in.fails();
    let main = page_with(&stage, stand_in.clone());
    main.resize(1280.0, 3000.0);
    main.click("run-benchmarks");
    while_it_runs(&stage, "it failed", || main.shows("retry 0"));
    stand_in.finds(100.0);
    main.click("retry 0");
    while_it_runs(&stage, "it has a number", || main.shows("100\u{a0}MB/s"));
}

/// Another agent has no run in progress, so the page offers to start one.
#[gpui::test]
fn a_run_of_an_agent_that_is_gone_is_over(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = page_with(&stage, Measures::until_stopped());
    main.click("run-benchmarks");
    while_it_runs(&stage, "it measures", || main.shows("cancel-benchmark"));
    stage.agent.finish(Duration::ZERO);
    stage.until("another agent answers", || {
        main.shows("run-benchmarks") && !main.shows("cancel-benchmark")
    });
}
