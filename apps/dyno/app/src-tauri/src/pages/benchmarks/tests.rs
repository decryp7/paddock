use super::asks::Adapters;
use super::choice::{about, drive_facts, drive_of, has_before, Drive, LongWrite, Name, No, On, Picked, Preset, Start};
use super::results::*;
use crate::app::tests::Stage;
use crate::data::asked::Heard;
use crate::data::{self, Answer};
use crate::link::ports::Launcher;
use crate::pages::parts::Tone;
use crate::testrig::Measures;
use dyno_agent::agent::lock;
use dyno_core::bench::cpu::TracePoint;
use dyno_core::bench::estimate::standard;
use dyno_core::bench::gpu::{AdapterKind, GpuAdapter};
use dyno_core::bench::wire::{Liveness, PhaseProgress};
use dyno_core::bench::{
    BenchHistory, BenchKind, BenchMetric, BenchPhase, BenchProgress, BenchRun, BenchStatus, ChosenDrive, KindResult, LoadAtRun,
    MetricDelta, Verdict, HISTORY_VERSION,
};
use dyno_core::disk::volume::{NetworkProtocol, Volume, VolumeLocation};
use dyno_core::metrics::{BatterySample, PowerSource, Reading};
use dyno_core::process::ListOrReason;
use dyno_core::protocol::{Reply, Request};
use dyno_core::time::Timestamp;
use dyno_platform::fake::quiet_sample;
use gpui::number::Region;
use gpui::test_support::Page;
use gpui::{AppContext, Subscription, TestAppContext};
use std::path::Path;
use std::sync::atomic::Ordering;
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
        identity: Some(format!("made-up {mount} {name}")),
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

fn work() -> Drive {
    (&volumes()[0]).into()
}

/// What this choice asks the agent for, or why it can't.
fn asks(picked: &Picked, volumes: Option<&[Volume]>) -> Result<Request, String> {
    picked
        .start(Name::default(), &standard(), volumes)
        .request(volumes, Ok(&[adapter(1, "Made-up X")]))
        .map_err(No::with_a_button)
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
        drive: None,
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
        let start = picked.start(Name::of(" "), &standard(), Some(&volumes()));
        assert_eq!(start.name.label, "Benchmark");
        (start.kinds, start.mib, start.on, start.adapter.map(|a| a.index), start.minutes)
    };
    let system = || On::Drives(vec![(&volumes()[1]).into()]);
    for (preset, is) in [
        (Preset::Quick, (vec![Cpu, Memory, Disk], Some(256), On::System, None, None)),
        (Preset::Full, (vec![Cpu, Memory, Disk, Gpu], Some(1024), system(), Some(1), None)),
        (Preset::Sustained, (vec![Cpu], None, On::System, None, Some(5))),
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
    let there = volumes();
    let there = Some(there.as_slice());
    let why = |picked: &Picked| asks(picked, there).unwrap_err();
    let drives = |picked: &Picked, volumes| match asks(picked, volumes) {
        Ok(Request::StartBenchmark {
            disk_volumes,
            sustained_write_gib,
            ..
        }) => (disk_volumes, sustained_write_gib),
        other => panic!("it starts a run: {other:?}"),
    };
    assert_eq!(why(&custom(&[])), "Choose what to measure.");
    let mut disk = custom(&[Disk]);
    assert_eq!(why(&disk), "Choose at least one drive to test.");
    assert_eq!(
        asks(&disk, None).unwrap_err(),
        "Which drives are there is not known. Press Try again above."
    );
    assert_eq!(
        drives(&disk, Some(&[])),
        (vec![], None),
        "the system names no drive, and the page says so"
    );
    disk.turn_drive(&volumes()[0]);
    let chosen = ChosenDrive {
        volume: "/Volumes/Work".into(),
        identity: work().identity,
    };
    assert_eq!(drives(&disk, there).0, std::slice::from_ref(&chosen));
    assert_eq!(
        asks(&disk, None).unwrap_err(),
        "Which drives are there is not known. Press Try again above."
    );
    disk.long_write = Some(LongWrite::new(16));
    assert_eq!(why(&disk), "Tick Yes to confirm the 16 GB write.");
    disk.turn_yes();
    assert_eq!(drives(&disk, there), (vec![chosen], Some(16)));
    // Where no drive is chosen by hand, nothing writes that much.
    disk.preset = Preset::Quick;
    assert_eq!(drives(&disk, there), (vec![], None));
}

/// The yes is for these drives and this amount.
#[test]
fn a_yes_to_a_long_write_is_for_nothing_else() {
    let mut picked = Picked {
        preset: Preset::Full,
        drives: Some(vec![work()]),
        long_write: Some(LongWrite::new(16)),
        ..Picked::default()
    };
    picked.turn_yes();
    assert!(picked.is_sure());
    let is_sure_with = |change: fn(&mut Picked)| {
        let mut other = picked.clone();
        change(&mut other);
        assert_eq!(other.is_sure(), asks(&other, Some(&volumes())).is_ok());
        other.is_sure()
    };
    assert!(is_sure_with(|_| ()));
    assert!(!is_sure_with(|p| p.turn_drive(&volumes()[1])), "one more");
    assert!(!is_sure_with(|p| p.volumes_came(&volumes()[1..])), "it is gone");
    assert!(!is_sure_with(|p| p.drives = Some(vec![(&volumes()[1]).into()])), "another");
    assert!(!is_sure_with(|p| p.long_write = Some(LongWrite::new(32))));
    assert!(!is_sure_with(Picked::turn_yes));
}

/// Its place alone doesn't make a drive the one that was chosen.
#[test]
fn a_run_starts_only_on_the_drives_that_were_chosen() {
    let start = Start {
        kinds: vec![Disk],
        on: On::Drives(vec![work()]),
        ..Start::default()
    };
    let ask = |volumes: &[Volume]| start.request(Some(volumes), Ok(&[])).map_err(No::with_a_button);
    assert!(ask(&volumes()).is_ok());
    let other = volume("/Volumes/Work", "Holiday", VolumeLocation::Internal);
    let like_it = Volume {
        identity: Some("another".into()),
        ..volumes().remove(0)
    };
    let untold = Volume {
        identity: None,
        ..volumes().remove(0)
    };
    let locked = Volume {
        read_only: true,
        ..volumes().remove(0)
    };
    let silent = Volume {
        reachable: false,
        ..volumes().remove(0)
    };
    for (there, says) in [
        (vec![other], "Where Work was, there is another drive now: Holiday."),
        (vec![like_it], "Where Work was, there is another drive now: Work."),
        (vec![untold], "Where Work was, there is another drive now: Work."),
        (volumes().split_off(1), "Work is not there any more."),
        (vec![], "Work is not there any more."),
        (vec![locked], "Work is read-only"),
        (vec![silent], "Work did not answer."),
    ] {
        let why = ask(&there).unwrap_err();
        assert!(why.starts_with(says), "{why}");
    }
    let on_a_share = Start {
        on: On::Drives(vec![(&share("Backup")).into()]),
        ..start.clone()
    };
    let why = on_a_share.request(Some(&volumes()), Ok(&[])).unwrap_err().with_a_button();
    assert!(why.contains("is a network drive"), "{why}");
}

/// The number of an adapter may be another one's by now.
#[test]
fn a_run_starts_only_on_the_adapter_that_was_chosen() {
    let start = Start {
        kinds: vec![Gpu],
        adapter: Some((&adapter(1, "Made-up X")).into()),
        ..Start::default()
    };
    assert!(start.request(None, Ok(&[adapter(1, "Made-up X")])).is_ok());
    let why = start.request(None, Ok(&[adapter(1, "Made-up Y")])).unwrap_err().with_a_button();
    assert!(why.starts_with("The graphics adapter Made-up X is not in the list."), "{why}");
    assert_eq!(start.request(None, Err("Not known.".into())), Err("Not known.".into()));
}

/// "Work" can be the name of two sticks, and one of them can stand where the other one was.
#[test]
fn the_drive_of_a_result_is_the_one_with_its_identity() {
    let mut twin = volume("/Volumes/Work", "Work", VolumeLocation::Internal);
    twin.identity = Some("another".into());
    let mut moved = volumes().remove(0);
    moved.id = "/Volumes/Work 1".into();
    let of = |drive: Option<&str>| KindResult {
        device: Some("Work".into()),
        drive: drive.map(String::from),
        ..result(Disk, BenchStatus::Failed { reason: "No.".into() })
    };
    let (there, work) = ([twin, moved], work().identity.unwrap());
    let found = drive_of(Some(&there), &of(Some(&work))).map(|v| v.id.as_str());
    assert_eq!(found, Ok("/Volumes/Work 1"));
    for (there, drive, says) in [
        (None, Some(work.as_str()), "is not known"),
        (Some(&there[..1]), Some(work.as_str()), "is not there any more"),
        (Some(&there[..]), None, "doesn't say for sure which drive"),
    ] {
        let why = drive_of(there, &of(drive)).unwrap_err().asked_again();
        assert!(why.contains(says), "{why}");
    }
}

/// Two drives can be folders of one share, and the test file goes into the one that was tested.
#[test]
fn of_two_folders_of_one_share_the_one_with_the_name_is_meant() {
    let of_the_share = |name| Volume {
        identity: Some("nas/media".into()),
        ..share(name)
    };
    let there = ["Films", "Music"].map(of_the_share);
    let music = KindResult {
        device: Some("Music".into()),
        drive: Some("nas/media".into()),
        ..result(Disk, BenchStatus::Failed { reason: "No.".into() })
    };
    let found = |there| drive_of(Some(there), &music).map(|v| v.name.as_str());
    assert_eq!(found(&there), Ok("Music"));
    // Only the other folder is there: nothing is written into it.
    let why = found(&there[..1]).unwrap_err().asked_again();
    assert!(why.contains("Music is not there any more"), "{why}");
}

/// Another list of the agent may give the same number to another adapter.
#[test]
fn what_is_gone_is_not_chosen_any_more() {
    let mut picked = Picked {
        adapter: Some((&adapter(1, "Made-up X")).into()),
        drives: Some(vec![
            work(),
            Drive {
                id: "/Volumes/Gone".into(),
                name: "Gone".into(),
                identity: Some("gone".into()),
            },
        ]),
        ..Picked::default()
    };
    picked.volumes_came(&volumes());
    assert_eq!(picked.chosen(), [work()]);
    picked.volumes_came(&volumes()[1..]);
    assert_eq!(picked.chosen(), [], "the system's drive doesn't take its place");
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
    picked.turn_drive(&all[1]);
    picked.turn_drive(&all[2]);
    picked.turn_network(&all);
    assert_eq!((picked.network, picked.chosen()), (false, &[(&all[1]).into()][..]));
}

#[test]
fn the_estimate_names_the_time_and_the_drives() {
    let says = |preset, drives: &[&str]| {
        let drives = drives.iter().map(|d| volumes().iter().find(|v| v.id == *d).unwrap().into());
        let picked = Picked {
            preset,
            drives: Some(drives.collect()),
            ..Picked::default()
        };
        picked.estimate(&standard(), Some(&volumes()))
    };
    let sustained = Some("Takes about 5 minutes.".to_string());
    assert_eq!(says(Preset::Sustained, &[]), sustained);
    assert_eq!(says(Preset::Full, &[]), None, "a drive has to be chosen first");
    let full = Picked {
        preset: Preset::Full,
        ..Picked::default()
    };
    assert_eq!(full.estimate(&standard(), None), None, "the drives are not known yet");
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
        drives: Some(vec![(&volumes()[1]).into()]),
        ..Picked::default()
    };
    assert_eq!(picked.long_write_says(&standard()), None);
    picked.long_write = Some(LongWrite::new(32));
    let one = picked.long_write_says(&standard()).unwrap();
    assert!(one.starts_with("This writes 32 GB more to the chosen drive to measure"), "{one}");
    assert!(one.contains("adds wear to the drive. At most 64 GB"), "{one}");
    picked.turn_drive(&volumes()[0]);
    let two = picked.long_write_says(&standard()).unwrap();
    assert!(two.contains("to each of the 2 chosen drives (64 GB in all)"), "{two}");
    let takes = |says: &str| says.split_once("takes ").unwrap().1.split(" more").next().unwrap().to_owned();
    assert_eq!(
        (takes(&one).as_str(), takes(&two).as_str()),
        ("about 70 seconds", "about 2 minutes")
    );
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
    let start = Picked::default().start(name, &standard(), None);
    let Request::StartBenchmark { group, phase, .. } = start.request(None, Ok(&[])).unwrap() else {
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

/// Whatever was started last: the disk test writes to the drive of the result, or nowhere, and no yes is taken along.
#[test]
fn a_run_starts_again_on_the_drive_it_was_on() {
    let failed = |device: &str| KindResult {
        device: Some(device.into()),
        drive: Some(format!("made-up /Volumes/{device} {device}")),
        ..result(Disk, BenchStatus::Failed { reason: "No.".into() })
    };
    let one = run("1", Vec::new());
    let there = volumes();
    let again = |last: Option<&Start>, device| Start::again(last, &one, &failed(device), Some(&there)).map_err(No::asked_again);
    let last = Start {
        kinds: vec![Cpu, Disk],
        name: Name::of("Mine"),
        mib: Some(4096),
        on: On::Drives(vec![work(), (&there[1]).into()]),
        long_write: Some(LongWrite::new(32)),
        on_battery: true,
        ..Start::default()
    };
    let mine = again(Some(&last), "Work").unwrap();
    assert_eq!(
        (mine.kinds.clone(), &mine.on, mine.mib),
        (vec![Disk], &On::Drives(vec![work()]), Some(4096))
    );
    assert_eq!((mine.long_write.clone(), mine.on_battery), (None, false));
    assert_eq!(mine.retried().name.label, "Mine (retry)");
    let like = again(None, "Backup").unwrap();
    assert_eq!((&like.on, like.network), (&On::Drives(vec![(&there[2]).into()]), true));
    assert_eq!(like.clone().retried().name.label, "Run 1 (retry)");
    for (folder, last) in [("/Volumes/Backup/Dyno test/", "Dyno test"), (r"D:\Tests", "Tests"), ("/", "folder")] {
        let there = like.clone().in_folder(folder.into());
        assert_eq!(there.name.label, format!("Run 1 ({last})"));
        assert_eq!(
            (there.folders[0].volume.as_str(), there.folders[0].folder.as_str()),
            ("/Volumes/Backup", folder)
        );
    }
    for last in [None, Some(&last)] {
        assert!(again(last, "Gone").unwrap_err().contains("is not there any more"));
        assert!(Start::again(last, &one, &failed("Work"), None)
            .unwrap_err()
            .asked_again()
            .contains("is not known"));
        let nameless = result(Disk, BenchStatus::Failed { reason: "No.".into() });
        let why = Start::again(last, &one, &nameless, Some(&there)).unwrap_err().asked_again();
        assert!(why.contains("doesn't say for sure which drive"), "{why}");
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
    p.liveness = Liveness::StillWorking;
    assert_eq!(steps(&p)[1], "Still working");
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
    let says = |l, tone, words| liveness(l).is_some_and(|(said, has)| has == tone && said.contains(words));
    assert!(says(
        Liveness::StillWorking,
        Tone::Warning,
        "taking longer than planned; Cancel stops it"
    ));
    assert!(says(Liveness::NotResponding, Tone::Danger, "quiet for 30 seconds"));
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
    stage.until_later(Duration::from_secs(1), what, holds);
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

/// The run has begun, and the page doesn't know it yet: a second one would only be refused.
#[gpui::test]
fn no_second_run_can_be_asked_for_before_the_first_one_is_seen(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = page_with(&stage, Measures::until_stopped());
    let held = stage.cx.update(crate::data::asked::hold::<super::asks::Measured>);
    main.click("run-benchmarks");
    stage.until("the run has begun, and the page asks for it", || held.asked() > 0);
    assert!(!main.is_on("run-benchmarks"));
    drop(held);
    stage.until("the page sees it", || main.shows("cancel-benchmark"));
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
    let mut sample = quiet_sample(Timestamp(jiff::Timestamp::now().as_millisecond()));
    sample.battery = Reading::Available(Some(BatterySample {
        charge: 80.0,
        source: PowerSource::Battery,
        health: 100.0,
        cycles: None,
        seconds_to_empty: None,
        missing: None,
    }));
    stage.agent.fake.push_sample(sample);
    let main = page_with(&stage, Measures::until_stopped());
    let shared = stage.agent.shared();
    let on_battery = || {
        lock(&shared.core)
            .recent
            .back()
            .is_some_and(|s| s.battery.value().is_some_and(Option::is_some))
    };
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

/// A failed disk test of "Work", which stands in a folder of its own so that nothing else is written to.
struct OnWork {
    drive: Volume,
    _tmp: paddock_testkit::PrivateTemp,
}

impl OnWork {
    fn new() -> Self {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let mount = tmp.path().to_string_lossy().into_owned();
        let drive = volume(&mount, "Work", VolumeLocation::Internal);
        Self { drive, _tmp: tmp }
    }

    /// The drive with the folder for temporary files, by its place on this system: `/`, or `C:\` on Windows.
    fn system() -> Volume {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let root = tmp.path().ancestors().last().unwrap().to_string_lossy().into_owned();
        volume(&root, "Macintosh HD", VolumeLocation::Internal)
    }

    /// The page of an agent that kept this run. All drives can be chosen there.
    fn page(stage: &Stage, needs_folder: bool, failed: &Volume, drives: Vec<Volume>) -> Page {
        let main = stage.main();
        let failed = KindResult {
            device: Some(failed.name.clone()),
            drive: failed.identity.clone(),
            needs_folder,
            ..result(Disk, BenchStatus::Failed { reason: "No.".into() })
        };
        kept(stage, vec![run("1", vec![failed])]);
        stage.agent.bench_with(Measures::at_once(100.0));
        stage.agent.drives_with(drives);
        main.resize(1280.0, 3000.0);
        main.click("benchmarks");
        stage.until("the result is there", || main.shows("retry 0"));
        main.click("preset Full");
        main
    }
}

/// Another agent comes, and it has these runs.
fn kept(stage: &Stage, runs: Vec<BenchRun>) {
    let kept = BenchHistory {
        version: HISTORY_VERSION,
        runs,
    };
    let file = stage.settings_file().with_file_name("benchmarks.json");
    std::fs::write(file, serde_json::to_string(&kept).unwrap()).unwrap();
    another_agent(stage);
}

fn another_agent(stage: &Stage) {
    let before = stage.link().connection().unwrap().number;
    stage.agent.finish(Duration::ZERO);
    stage.until("another agent answers", || {
        stage.link().connection().is_some_and(|now| now.number > before)
    });
}

fn runs_of(stage: &Stage) -> Vec<BenchRun> {
    let overview = stage.agent.shared().bench.overview();
    assert!(overview.running.is_none(), "nothing began");
    overview.runs
}

/// The drive that failed is not connected, so nothing is written, also not to the system's drive.
#[gpui::test]
fn a_retry_writes_only_to_the_drive_that_failed(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let work = OnWork::new();
    let main = OnWork::page(&stage, false, &work.drive, vec![OnWork::system()]);
    let first = format!("drive {}", OnWork::system().id);
    stage.until("the drives are there", || main.shows(&first));
    main.click("retry 0");
    assert!(main.shows("Work is not there any more. Connect it and try again."));
    assert_eq!(runs_of(&stage).len(), 1);
    // It comes back, the page hears of it, and the way out that it named works.
    stage.agent.drives_with(vec![OnWork::system(), work.drive.clone()]);
    stage.until("the drive is there again", || main.shows(&format!("drive {}", work.drive.id)));
    main.click("retry 0");
    while_it_runs(&stage, "it was tested", || main.shows("Run 1 (retry)"));
    let runs = runs_of(&stage);
    let devices: Vec<_> = runs[0].results.iter().map(|r| r.device.as_deref()).collect();
    assert_eq!((runs.len(), devices), (2, vec![Some("Work")]));
}

/// The person chooses a folder on the drive that Dyno may not write to. Closing the dialog starts nothing.
#[gpui::test]
fn a_folder_is_on_the_drive_that_failed(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let work = OnWork::new();
    let folder = Path::new(&work.drive.mount).join("Tests");
    std::fs::create_dir(&folder).unwrap();
    // Another drive with its name stands where it was.
    let mut twin = work.drive.clone();
    twin.identity = Some("another".into());
    let main = OnWork::page(&stage, true, &work.drive, vec![twin]);
    stage.until("the drives are there", || main.shows(&format!("drive {}", work.drive.id)));
    main.click("folder 0");
    assert!(main.shows("Work is not there any more. Connect it and try again."));
    assert!(
        !stage.cx.did_prompt_for_paths(),
        "nobody is asked for a folder on a drive that isn't there"
    );
    // The agent tells the page of the other list by itself.
    let system = OnWork::system();
    stage.agent.drives_with(vec![work.drive.clone(), system.clone()]);
    stage.until("the page has the other list", || main.shows(&format!("drive {}", system.id)));
    main.click("folder 0");
    stage.until("the dialog is open", || stage.cx.did_prompt_for_paths());
    stage.chooses(|cx| cx.simulate_path_prompt_response(|_| None));
    main.click("folder 0");
    stage.until("another one is open", || stage.cx.did_prompt_for_paths());
    assert_eq!(runs_of(&stage).len(), 1);
    stage.chooses(|cx| cx.simulate_path_prompt_response(|_| Some(vec![folder])));
    while_it_runs(&stage, "it was tested there", || main.shows("Run 1 (Tests)"));
    assert_eq!(runs_of(&stage)[0].results[0].device.as_deref(), Some("Work"));
}

/// A quick run names no drive. The person's folder is on the system's drive all the same.
#[gpui::test]
fn a_folder_can_be_on_the_drive_with_the_system(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let work = OnWork::new();
    let folder = Path::new(&work.drive.mount).join("Tests");
    std::fs::create_dir(&folder).unwrap();
    // The folder for temporary files is there, and so is the folder that the person takes.
    let system = OnWork::system();
    let main = OnWork::page(&stage, true, &system, vec![system.clone()]);
    let measures = Measures::at_once(100.0);
    stage.agent.bench_with(measures.clone());
    // Before the drives are known the button says so.
    stage.until("the drives are there", || main.shows(&format!("drive {}", system.id)));
    main.click("preset Quick").click("folder 0");
    stage.until("the dialog is open", || stage.cx.did_prompt_for_paths());
    stage.chooses(|cx| cx.simulate_path_prompt_response(|_| Some(vec![folder.clone()])));
    while_it_runs(&stage, "it was tested there", || main.shows("Run 1 (Tests)"));
    let result = &runs_of(&stage)[0].results[0];
    assert!(matches!(result.status, BenchStatus::Done { .. }), "{result:?}");
    // Not beside it in the folder for temporary files.
    let written: Vec<_> = measures.asked.lock().unwrap().iter().map(|asked| asked.scratch.clone()).collect();
    let chosen = folder.canonicalize().unwrap();
    assert!(written.len() == 1 && written[0].starts_with(&chosen), "{written:?} in {chosen:?}");
}

/// The agent finds another list, and the page hears of it without a question of its own.
#[gpui::test]
fn a_drive_that_comes_is_seen_by_itself(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = OnWork::page(&stage, false, &OnWork::system(), vec![OnWork::system()]);
    let first = format!("drive {}", OnWork::system().id);
    stage.until("the drives are there", || main.shows(&first));
    stage.agent.drives_with(volumes());
    stage.until("the new drive is there", || main.shows("drive /Volumes/Work"));
}

/// Hears of other drives as the page does, and after it.
struct Hears {
    times: u32,
    _news: Subscription,
}

/// An answer from before the news doesn't stay on the page: it is asked once more.
#[gpui::test]
fn a_drive_that_comes_while_the_page_asks_is_seen_too(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = OnWork::page(&stage, false, &OnWork::system(), vec![OnWork::system()]);
    main.click("lifespan");
    let (asked, goes_on) = stage.agent.drives_held(vec![OnWork::system()]);
    main.click("benchmarks");
    stage.until("the form is there", || main.shows("preset Full"));
    stage.meanwhile(|| main.click("preset Full"));
    stage.until("the page asks", || asked.load(Ordering::SeqCst));
    let mut cx = stage.cx.clone();
    let hears = cx.new(|cx| {
        let news = data::news(cx, |hears: &mut Hears, _: Answer<ListOrReason<Volume>>, _| hears.times += 1);
        Hears { times: 0, _news: news }
    });
    stage.agent.drives_with(vec![OnWork::system()]);
    stage.agent.drives_with(volumes());
    stage.until("the page heard of the new drive", || stage.cx.read(|cx| hears.read(cx).times > 0));
    drop(goes_on);
    stage.until("the new drive is there", || main.shows("drive /Volumes/Work"));
}

/// No list of drives is not a computer without drives: the form says why, and takes them when they are there.
#[gpui::test]
fn drives_that_nobody_could_read_are_not_no_drives(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = OnWork::page(&stage, false, &OnWork::system(), vec![OnWork::system()]);
    main.click("lifespan");
    stage.agent.drives_unread("The system refused it.");
    main.click("benchmarks");
    stage.until("the form is there", || main.shows("preset Full"));
    main.click("preset Full");
    stage.until("the reason is there", || {
        main.shows("The drives are not known. The system refused it.")
    });
    assert!(main.shows("drives-again") && !main.shows("The system names no drive. Dyno tests the system drive."));
    stage.agent.drives_with(volumes());
    stage.until("the drives are there", || main.shows("drive /Volumes/Work"));
}

/// Another window or the command line deletes a run that is compared here.
#[gpui::test]
fn a_comparison_with_a_deleted_run_says_so(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = page_with(&stage, Measures::at_once(100.0));
    main.resize(1280.0, 3000.0);
    let mut ids = Vec::new();
    for n in 0..2 {
        main.click("run-benchmarks");
        while_it_runs(&stage, "a run is there", || {
            main.shows(&format!("row-{n}")) && main.shows("run-benchmarks")
        });
        ids = runs_of(&stage).into_iter().map(|r| r.id).collect();
    }
    main.click(&format!("tick {}", ids[0])).click(&format!("tick {}", ids[1]));
    let gone = stage.link().call(Request::DeleteBenchmark { id: ids[1].clone() });
    assert!(gone.is_ok(), "{gone:?}");
    main.click("compare");
    stage.until("it says why", || main.shows("comparison-reason-text"));
}

/// Every change of the drives takes the yes back, and so does the run that it was for.
#[gpui::test]
fn the_yes_to_a_long_write_is_for_these_drives(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let work = OnWork::new();
    let main = page_with(&stage, Measures::at_once(100.0));
    main.resize(1280.0, 3000.0);
    stage.agent.drives_with(vec![OnWork::system(), work.drive.clone()]);
    main.click("lifespan").click("benchmarks");
    stage.until("the form is there", || main.shows("preset Custom"));
    main.click("preset Custom")
        .click("kind cpu")
        .click("kind memory")
        .click("kind disk");
    let on_work = format!("drive {}", work.drive.id);
    let on_system = format!("drive {}", OnWork::system().id);
    stage.until("the drives are there", || main.shows(&on_work));
    let asks = || main.shows("Tick Yes to confirm the 8 GB write.");
    main.click(&on_system).click(&on_work).click("long-write");
    assert!(asks());
    main.click("write-sure");
    assert!(!asks());
    main.click("write 32");
    assert!(main.shows("Tick Yes to confirm the 32 GB write."), "it was for 8 GB");
    main.click("write 8").click("write-sure");
    assert!(!asks());
    main.click(&on_system);
    assert!(asks(), "it was not for this drive too");
    main.click(&on_system).click("run-benchmarks");
    while_it_runs(&stage, "it was tested", || main.shows("row-0") && main.shows("run-benchmarks"));
    assert!(asks(), "it was for that run");
    main.click("write-sure");
    stage.agent.drives_with(vec![OnWork::system()]);
    stage.link().reconnect();
    stage.until("the drive is gone", || !main.shows(&on_work) && main.shows(&on_system));
    assert!(
        main.shows("Choose at least one drive to test."),
        "the system's drive doesn't take its place"
    );
    main.click_off("run-benchmarks");
    assert_eq!(runs_of(&stage).len(), 1);
}

/// The adapters are another agent's by now, and what was chosen among the old ones is not measured by its number.
#[gpui::test]
fn another_agent_is_asked_for_the_adapters_too(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let launcher = Measures::at_once(100.0);
    let lists = |adapters| *launcher.adapters.lock().unwrap() = adapters;
    lists(Ok(vec![adapter(0, "Made-up X"), adapter(1, "Made-up Y")]));
    let main = page_with(&stage, launcher.clone());
    let unknown = "Which graphics adapters are there is not known. Press Try again above.";
    main.click("kind gpu");
    stage.until("the adapters are there", || main.shows("Made-up Y (discrete)"));
    main.click("adapter 1");
    lists(Err("The made-up program ended.".into()));
    stage.cx.update(|cx| cx.set_global(Heard::default()));
    let asked = || {
        let heard = stage.cx.update(|cx| cx.global::<Heard>().asked.clone());
        heard.iter().filter(|one| **one == std::any::type_name::<Adapters>()).count()
    };
    if std::env::var("NEXTEST_STRESS_CURRENT").as_deref() == Ok("2") {
        // The windows stand still: the new agent is there and they have not heard of it.
        let before = stage.link().connection().unwrap().number;
        stage.agent.finish(Duration::ZERO);
        stage.until_elsewhere("another agent answers", || {
            stage.link().connection().is_some_and(|now| now.number > before)
        });
        stage.cx.update(|cx| cx.refresh_windows());
        stage.cx.run_until_parked();
        assert_eq!(
            (main.shows("adapters-again"), main.shows(unknown), asked()),
            (false, false, 9),
            "PLANT: the offer before the question"
        );
    }
    another_agent(&stage);
    // The page offers it also before it asks: as long as no agent answers, and until it hears of the new one. Only the answer to that one
    // question leaves the button there.
    stage.until("the page asked the other agent", || asked() == 1);
    stage.rests();
    assert!(main.shows("adapters-again"), "the page says why it can't list them");
    assert_eq!(asked(), 1, "it asks a new agent once");
    assert!(main.shows(unknown));
    lists(Ok(vec![adapter(0, "Made-up Y"), adapter(1, "Made-up Z")]));
    main.click("adapters-again");
    stage.until("the new ones are there", || main.shows("Made-up Z (discrete)"));
    assert!(!main.shows(unknown), "the default one is chosen again");
}

#[gpui::test]
fn the_runs_are_saved_where_the_person_says(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = OnWork::page(&stage, false, &OnWork::system(), vec![OnWork::system()]);
    main.click("export-csv");
    stage.until("the dialog is open", || stage.cx.did_prompt_for_new_path());
    stage.chooses(|cx| cx.simulate_new_path_selection(|_| None));
    main.click("export-csv");
    stage.until("another one is open", || stage.cx.did_prompt_for_new_path());
    assert!(!main.shows("benchmarks-say"), "a closed dialog needs no words");
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let file = tmp.path().join("runs.csv");
    let to = file.clone();
    stage.chooses(|cx| cx.simulate_new_path_selection(move |_| Some(to)));
    stage.until("the page says where", || main.shows("benchmarks-say"));
    assert!(std::fs::read_to_string(file).unwrap().contains("Run 1"));
}

#[gpui::test]
fn only_the_runs_that_are_ticked_are_saved(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = page_with(&stage, Measures::at_once(100.0));
    main.resize(1280.0, 3000.0);
    for (name, row) in [("Old cooler", "row-0"), ("New cooler", "row-1")] {
        main.click("run-name").type_text(name).click("run-benchmarks");
        while_it_runs(&stage, "it was measured", || main.shows(row) && main.shows("run-benchmarks"));
    }
    let runs = runs_of(&stage);
    let old = runs.iter().find(|r| r.label == "Old cooler").unwrap();
    main.click(&format!("tick {}", old.id)).click("export-json");
    stage.until("the dialog is open", || stage.cx.did_prompt_for_new_path());
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let file = tmp.path().join("runs.json");
    let to = file.clone();
    stage.chooses(|cx| cx.simulate_new_path_selection(move |_| Some(to)));
    stage.until("the page says where", || main.shows("benchmarks-say"));
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let saved = saved.to_string();
    assert!(saved.contains("Old cooler") && !saved.contains("New cooler"), "{saved}");
}

#[gpui::test]
fn a_run_that_was_measured_the_old_way_is_not_compared(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let of = |value| vec![done(Memory, vec![metric("mem-copy", "Copy", &[value; 3])])];
    let old = BenchRun {
        old_way: true,
        ..run("1", of(100.0))
    };
    let new = BenchRun {
        started_at: Timestamp(1),
        ..run("2", of(200.0))
    };
    kept(&stage, vec![new, old.clone()]);
    let main = stage.main();
    main.resize(1280.0, 3000.0);
    main.click("benchmarks");
    let change = "+100.0\u{a0}% compared with the run before";
    // The agent finds a change between the two. The page knows better, and has to have the answer before it can show that.
    stage.until("the newest run is there", || main.shows("200\u{a0}MB/s"));
    main.click("tick 1").click("tick 2").click("compare");
    stage.until("the agent answered", || main.shows("Better"));
    assert!(!main.shows(change));
    kept(&stage, vec![old]);
    let says = "Measured the old way (Dyno 1.0). It isn't compared with newer runs.";
    stage.until("it says how it was measured", || main.shows(says));
}

#[gpui::test]
fn two_runs_that_share_nothing_say_so(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let of = |kind| vec![done(kind, vec![metric("one", "One", &[1.0; 3])])];
    kept(&stage, vec![run("2", of(Memory)), run("1", of(Cpu))]);
    let main = stage.main();
    main.resize(1280.0, 3000.0);
    main.click("benchmarks");
    stage.until("the runs are there", || main.shows("tick 1"));
    main.click("tick 1").click("tick 2").click("compare");
    stage.until("it says so", || main.shows("The two runs share no finished measurements."));
}

/// Another window deleted it first. What the agent says is shown.
#[gpui::test]
fn a_run_that_is_gone_already_can_not_be_deleted(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    kept(&stage, vec![run("1", vec![])]);
    let main = stage.main();
    main.resize(1280.0, 3000.0);
    main.click("benchmarks");
    stage.until("the run is there", || main.shows("tick 1"));
    main.click_other("row-0").click("Delete…");
    let gone = stage.link().call(Request::DeleteBenchmark { id: "1".into() });
    assert!(gone.is_ok(), "{gone:?}");
    main.click("delete-run");
    stage.until("it says why", || main.shows("That benchmark run no longer exists."));
    assert_eq!(
        crate::pages::words::hint(crate::dto::ErrorCode::NotFound),
        None,
        "nothing about a process stands behind it"
    );
}

/// Each choice of the form reaches the program that measures, and the name stands at the run.
#[gpui::test]
fn what_is_chosen_is_what_is_measured(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let work = OnWork::new();
    let share = Volume {
        location: share("Media").location,
        ..work.drive.clone()
    };
    let measures = Measures::at_once(100.0);
    *measures.adapters.lock().unwrap() = Ok(vec![adapter(0, "Made-up X"), adapter(1, "Made-up Y")]);
    let main = page_with(&stage, measures.clone());
    main.resize(1280.0, 3000.0);
    let runs = |n: usize| {
        main.click("run-benchmarks");
        while_it_runs(&stage, "it was tested", || {
            runs_kept(&stage).len() == n && main.is_on("run-benchmarks")
        });
        std::mem::take(&mut *measures.asked.lock().unwrap())
    };
    main.click("kind cpu").click("kind gpu");
    stage.until("the adapters are there", || main.shows("Made-up Y (discrete)"));
    main.click("run-name").type_text("With the new driver");
    main.click("adapter 1");
    let asked: Vec<_> = runs(1).iter().map(|a| (a.kind, a.gpu_adapter)).collect();
    assert_eq!(asked, [(Gpu, Some(1))]);
    assert_eq!(runs_of(&stage)[0].label, "With the new driver");
    main.click("adapter");
    let asked: Vec<_> = runs(2).iter().map(|a| (a.kind, a.gpu_adapter)).collect();
    assert_eq!(asked, [(Gpu, None)]);

    // A drive of the network is tested only after the person allowed it.
    stage.agent.drives_with(vec![OnWork::system(), share.clone()]);
    main.click("lifespan").click("benchmarks");
    stage.until("the form is there", || main.shows("preset Custom"));
    main.click("preset Custom")
        .click("kind cpu")
        .click("kind memory")
        .click("kind disk");
    let (of_share, of_system) = (format!("drive {}", share.id), format!("drive {}", OnWork::system().id));
    stage.until("the drives are there", || main.shows(&of_share));
    main.click(&of_system).click_off(&of_share);
    assert!(main.shows("Choose at least one drive to test."), "it is off");
    main.click("network-drives").click(&of_share).click("size 256");
    let asked = runs(3);
    let asked: Vec<_> = asked
        .iter()
        .map(|a| (a.kind, a.disk_mib, a.scratch.starts_with(&share.mount)))
        .collect();
    assert_eq!(asked, [(Disk, 256, true)]);
    main.click("size 4096");
    let asked: Vec<_> = runs(4).iter().map(|a| (a.kind, a.disk_mib)).collect();
    assert_eq!(asked, [(Disk, 4096)]);

    // Not the length that is chosen at first, and one that needs no temperature sensor.
    main.click("preset Sustained processor").click("minutes 2");
    let asked: Vec<_> = runs(5).iter().map(|a| (a.kind, a.sustained_secs)).collect();
    assert_eq!(asked, [(Cpu, Some(120))]);
}

fn runs_kept(stage: &Stage) -> Vec<BenchRun> {
    let overview = stage.agent.shared().bench.overview();
    if overview.running.is_none() {
        overview.runs
    } else {
        Vec::new()
    }
}
