//! A made-up disk, and what the page decides over it.

use super::model::*;
use super::rings::{Beside, Rings, What, MIN_SHARE, MOST, RINGS};
use crate::data::made::{answer, away as gone, outcome, standing};
use crate::data::{Answer, Live, Of, Outcome, Standing};
use crate::dto::{CommandError, ErrorCode};
use dyno_core::disk::index::*;
use dyno_core::disk::scan::*;
use dyno_core::disk::settings::RefreshOnOpen;
use dyno_core::disk::volume::{Volume, VolumeLocation};
use dyno_core::time::{Timestamp, DAY};
use gpui::number::Region;
use std::collections::HashSet;

pub(super) fn british() -> Region {
    Region::new("en-GB").unwrap()
}

pub(super) fn node(id: u32, name: &str, kind: NodeKind, bytes: u64) -> DiskNode {
    DiskNode {
        id,
        name: name.into(),
        kind,
        bytes,
        logical_bytes: bytes,
        items: 1,
        newest_change: Timestamp(1),
        complete: true,
        has_children: false,
        unreadable_reason: None,
    }
}

pub(super) fn file(id: u32, name: &str, bytes: u64) -> RingNode {
    RingNode {
        node: node(id, name, NodeKind::File, bytes),
        children: Vec::new(),
        other: Folded::default(),
        loose: Folded::default(),
    }
}

pub(super) fn folder(id: u32, name: &str, children: Vec<RingNode>) -> RingNode {
    let bytes = children.iter().fold(0, |sum: u64, c| sum.saturating_add(c.node.bytes));
    let mut node = node(id, name, NodeKind::Folder, bytes);
    node.has_children = !children.is_empty();
    RingNode {
        node,
        children,
        other: Folded::default(),
        loose: Folded::default(),
    }
}

/// Folders and files of a disk that isn't there. Files below 10 bytes have no node of their own.
pub(super) fn index() -> DiskIndex {
    let limits = ScanLimits {
        notable_bytes: 10,
        ..ScanLimits::default()
    };
    let mut disk = DiskIndex::new("Studio", limits);
    let root = disk.root();
    let mut folder = |at, name: &str, files: &[(&str, u64)]| {
        let id = disk.add_folder(at, name).unwrap();
        for (name, bytes) in files {
            disk.add_file(id, name, Sizes::same(*bytes), Timestamp(1));
        }
        id
    };
    let work = folder(root, "Work", &[("notes.txt", 9)]);
    let films = folder(work, "films", &[("raw.mov", 3000), ("cut.mov", 900)]);
    let drafts = folder(work, "drafts", &[("one.doc", 400)]);
    let music = folder(root, "Music", &[("live.flac", 1500), ("demo.flac", 700)]);
    let photos = folder(root, "Photos", &[("sea.raw", 800)]);
    let tiny = folder(root, "tiny", &[("a", 3)]);
    for id in [films, drafts, work, music, photos, tiny, root] {
        disk.finish_listing(id);
    }
    disk
}

pub(super) fn volume(id: &str, location: VolumeLocation) -> Volume {
    Volume {
        id: id.into(),
        name: id.into(),
        mount: format!("/{id}"),
        fs: "apfs".into(),
        location,
        capacity: Some(20_000),
        free: Some(12_000),
        rotational: Some(false),
        identity: Some(format!("made up {id}")),
        read_only: false,
        reachable: true,
        whole_volume: true,
        measured_at: None,
        freshness: Default::default(),
    }
}

pub(super) fn inside() -> Volume {
    volume("Studio", VolumeLocation::Internal)
}

pub(super) fn outside() -> Volume {
    volume("Archive", VolumeLocation::External { bus: Some("USB".into()) })
}

fn away(why: &str) -> CommandError {
    CommandError::new(ErrorCode::AgentUnavailable, why)
}

/// What the agent says, or why it says nothing.
pub(super) fn says<T>(said: Result<T, &str>) -> Answer<T> {
    answer(1, said.map_err(away))
}

pub(super) fn does<T>(done: Result<T, &str>) -> Outcome<T> {
    outcome(1, done.map_err(away))
}

/// A map of the agent with this number.
pub(super) fn of(agent: u32, scan: u64) -> Of<u64> {
    let mut live = Live::told();
    live.came(answer(agent, Ok(scan)));
    live.of(|scan| Some(*scan)).unwrap()
}

/// The scan of a volume, or of a folder.
pub(super) fn scan(scan: u64, seq: u64, volume: Option<Volume>, state: ScanState) -> DiskScanStatus {
    let target = match &volume {
        Some(v) => DiskTarget::Volume { id: v.id.clone() },
        None => DiskTarget::Folder { path: "/made/up".into() },
    };
    DiskScanStatus {
        scan,
        seq,
        name: volume.as_ref().map_or("up", |v| &v.name).into(),
        target,
        volume,
        scanned_at: (state == ScanState::Done).then_some(Timestamp(5 * DAY)),
        state,
        phase: ScanPhase::ReadingFolders,
        progress: ScanProgress {
            bytes: 7312,
            items: 14,
            folders: 6,
            total_bytes: Some(8000),
            unreadable: 0,
        },
        truncated: false,
        unreadable_first: Vec::new(),
        needs_full_disk_access: false,
        items_per_second: None,
        eta_seconds: None,
        hidden_bytes: None,
        origin: ScanOrigin::Live,
        changed_bytes: None,
        replaces: None,
        not_saved: None,
    }
}

pub(super) fn failed() -> ScanState {
    ScanState::Failed {
        failure: ScanFailure::Internal { detail: "x".into() },
    }
}

/// Answers what is asked about folders, over and over, and gives back the other questions.
pub(super) fn read(model: &mut Model, asks: Vec<Ask>) -> Vec<Ask> {
    let (disk, mut left, mut others) = (index(), asks, Vec::new());
    while let Some(ask) = left.pop() {
        match ask {
            Ask::Level { read, offset } => {
                let small = if read.all { 0.0 } else { SMALL };
                let page = disk.children(NodeId(read.node.unwrap_or(0)), offset, PAGE, small);
                left.extend(model.level_came(read.clone(), says(Ok(page.unwrap()))));
            }
            Ask::Rings(read) => {
                let rings = disk.rings(NodeId(read.node.unwrap_or(0)), RINGS, MIN_SHARE, MOST);
                left.extend(model.rings_came(read.clone(), says(Ok(rings.unwrap()))));
            }
            other => others.push(other),
        }
    }
    others
}

/// A page about these scans.
pub(super) fn page(scans: Vec<DiskScanStatus>) -> Model {
    let mut model = Model::default();
    assert_eq!(model.begins(), [Ask::Volumes, Ask::Scans]);
    model.volumes_came(says(Ok(vec![outside(), inside()])));
    let asks = model.scans_came(says(Ok(scans)));
    read(&mut model, asks);
    model
}

pub(super) fn done(id: u64) -> DiskScanStatus {
    scan(id, id * 100, Some(inside()), ScanState::Done)
}

fn shown(model: &Model) -> Option<u64> {
    model.shown().map(|s| s.scan)
}

fn names(model: &Model) -> Vec<&str> {
    model.trail.iter().map(|c| c.name.as_str()).collect()
}

fn rows(model: &Model) -> Vec<&str> {
    let seen = model.seen.as_ref().expect("a folder is seen");
    seen.level.children.iter().map(|c| c.name.as_str()).collect()
}

pub(super) fn id(name: &str) -> u32 {
    let disk = index();
    let mut ids = 0..u32::try_from(disk.len()).unwrap();
    ids.find(|i| disk.node(NodeId(*i)).unwrap().name == name).unwrap()
}

#[test]
fn the_page_begins_with_the_disk_inside_the_computer() {
    let scans = || {
        vec![
            scan(1, 1, Some(outside()), ScanState::Done),
            done(2),
            scan(3, 9, None, ScanState::Done),
        ]
    };
    let model = page(scans());
    assert_eq!((model.chosen.as_deref(), shown(&model)), (Some("Studio"), Some(2)));
    assert_eq!(rows(&model), ["Work", "Music", "Photos"]);
    // The answers may come in the other order.
    let mut model = Model::default();
    model.begins();
    assert_eq!(model.scans_came(says(Ok(scans()))), []);
    assert_eq!(model.main(&standing(1)), Main::Waiting);
    let asks = model.volumes_came(says(Ok(vec![outside(), inside()])));
    assert_eq!((shown(&model), asks.len()), (Some(2), 2));
    // Without a volume the newest map of a folder is there.
    let mut model = Model::default();
    model.volumes_came(says(Ok(Vec::new())));
    model.scans_came(says(Ok(scans())));
    assert_eq!(shown(&model), Some(3));
}

/// What stands in the page while a map is scanned again, and after. `watches`: the person looks at the new one as it grows.
#[test]
fn cancel_keeps_the_earlier_map() {
    let rescan = |seq, state| DiskScanStatus {
        replaces: Some(1),
        ..scan(2, seq, Some(inside()), state)
    };
    for (state, watches, ends_at) in [
        (ScanState::Done, false, 2),
        (ScanState::Done, true, 2),
        (ScanState::Cancelled, false, 1),
        (ScanState::Cancelled, true, 1),
        (failed(), false, 1),
        (failed(), true, 1),
    ] {
        let mut model = page(vec![done(1)]);
        let target = DiskTarget::Volume { id: "Studio".into() };
        assert_eq!(model.scan_again(), [Ask::Start { target, replaces: Some(1) }]);
        assert_eq!(model.scan_again(), [], "one is asked for already");
        assert_eq!(model.started(does(Ok(rescan(200, ScanState::Running)))), []);
        assert_eq!((shown(&model), model.rescan().map(|s| s.scan)), (Some(1), Some(2)));
        assert_eq!(model.cancel(), [Ask::Cancel(of(1, 2))]);
        if watches {
            let asks = model.watch_rescan();
            read(&mut model, asks);
            assert_eq!(shown(&model), Some(2));
        }
        let asks = model.hears(says(Ok(rescan(201, state.clone()))));
        read(&mut model, asks);
        assert_eq!((shown(&model), model.rescan()), (Some(ends_at), None), "{state:?} {watches}");
        assert_eq!(model.failed_rescan().is_some(), state == failed(), "{state:?}");
        assert_eq!(rows(&model), ["Work", "Music", "Photos"]);
        assert_eq!(model.scans().len(), if state == ScanState::Done { 1 } else { 2 });
        // Who comes back to the volume later finds the same.
        model.choose_volume("Archive");
        assert_eq!(shown(&model), None);
        model.choose_volume("Studio");
        assert_eq!(shown(&model), Some(ends_at));
    }
}

/// A scan that ends for another volume than the one on screen takes nothing away from it.
#[test]
fn a_scan_that_ends_elsewhere_changes_nothing_here() {
    let mut model = page(vec![scan(1, 1, Some(outside()), ScanState::Done), done(2)]);
    let asks = model.open(id("Work"));
    read(&mut model, asks);
    let new = DiskScanStatus {
        replaces: Some(1),
        ..scan(3, 300, Some(outside()), ScanState::Done)
    };
    assert_eq!(model.hears(says(Ok(new))), []);
    assert_eq!((shown(&model), names(&model)), (Some(2), vec!["Studio", "Work"]));
    model.choose_volume("Archive");
    assert_eq!(shown(&model), Some(3));
}

/// Answers and news travel apart: whichever is newer counts.
#[test]
fn a_scan_that_is_over_before_the_answer_comes_is_shown_as_over() {
    let mut model = page(Vec::new());
    assert_eq!(model.main(&standing(1)), Main::NotScanned);
    assert_eq!(model.scan_volume().len(), 1);
    assert_eq!(model.hears(says(Ok(scan(7, 12, Some(inside()), ScanState::Done)))), []);
    let asks = model.started(does(Ok(scan(7, 10, Some(inside()), ScanState::Running))));
    read(&mut model, asks);
    assert_eq!(model.shown().map(|s| &s.state), Some(&ScanState::Done));
    // The same for one that takes the place of another.
    model.scan_again();
    let new = |seq, state| DiskScanStatus {
        replaces: Some(7),
        ..scan(8, seq, Some(inside()), state)
    };
    let asks = model.hears(says(Ok(new(22, ScanState::Done))));
    read(&mut model, asks);
    model.started(does(Ok(new(20, ScanState::Running))));
    assert_eq!((shown(&model), model.scans().len(), model.rescan()), (Some(8), 1, None));
    // An older word on it changes nothing.
    assert_eq!(model.hears(says(Ok(new(21, ScanState::Running)))), []);
    assert_eq!(model.shown().map(|s| s.seq), Some(22));
}

/// How full the volume is now comes from the volumes, not from the map.
#[test]
fn the_volume_of_now_is_not_that_of_the_scan() {
    let mut model = page(vec![done(1)]);
    let mut fuller = inside();
    fuller.free = Some(5);
    model.volumes_came(says(Ok(vec![fuller])));
    assert_eq!(model.volume_now().unwrap().free, Some(5));
    assert_eq!(model.volume().unwrap().free, Some(12_000));
    model.volumes_came(says(Ok(vec![outside()])));
    assert_eq!((model.volume_now(), model.volume().is_some()), (None, true));
}

/// Another agent counts from the beginning, so its map with the same number may be of something else.
#[test]
fn an_agent_that_began_anew_is_not_taken_for_the_old_one() {
    let mut model = page(vec![done(5)]);
    let before = model.map();
    model.begins();
    assert_eq!(rows(&model), ["Work", "Music", "Photos"], "the map stays in sight");
    assert_eq!(model.hears(answer(2, Ok(scan(5, 501, Some(outside()), ScanState::Running)))), []);
    assert_eq!(model.shown().map(|s| s.seq), Some(500));
    // Until the list is there nothing can be done with the map: the new agent has something else under its number.
    assert!(!model.is_current(&standing(2)));
    // The list that comes may be from before that scan, so it is asked for once more.
    let volumes = || answer(2, Ok(vec![inside()]));
    let maps = || {
        answer(
            2,
            Ok(vec![
                DiskScanStatus { seq: 2, ..done(1) },
                scan(5, 1, Some(outside()), ScanState::Running),
            ]),
        )
    };
    model.volumes_came(volumes());
    assert_eq!(model.scans_came(maps()), [Ask::Scans]);
    model.scans_came(maps());
    assert_eq!(model.shown().map(|s| (s.scan, s.seq)), Some((1, 2)), "the map of the same volume");
    assert!(model.map() != before && model.map() == Some(of(2, 1)));
    assert!(model.is_current(&standing(2)));
}

fn numbers(model: &Model) -> Vec<u64> {
    model.scans().iter().map(|s| s.scan).collect()
}

/// What nobody confirms any more says so, and is no ground for doing something.
#[test]
fn a_map_of_an_agent_that_went_is_old() {
    let model = page(vec![scan(1, 1, Some(inside()), ScanState::Running)]);
    let says = |standing: &Standing| (model.stale(standing).map(|s| s.why), model.is_current(standing));
    assert_eq!(says(&standing(1)), (None, true));
    assert_eq!(says(&gone(1, "The agent is away.")), (Some("The agent is away.".into()), false));
    let (why, current) = says(&standing(2));
    assert!(why.is_some() && !current);
    // One that came back and cannot give its list of maps.
    let mut model = page(vec![done(1)]);
    // The space of the volume is of now only when the newest question has its answer (366).
    let is_now = |model: &Model| model.volumes_when(&standing(1), &jiff::tz::TimeZone::UTC, &british()) == "Now";
    assert!(is_now(&model));
    model.begins();
    assert!(!is_now(&model), "a newer one is on its way");
    model.volumes_came(super::tests::says(Ok(vec![inside()])));
    assert!(is_now(&model));
    model.begins();
    model.volumes_came(super::tests::says(Err("No volumes.")));
    assert!(!is_now(&model));
    model.volumes_came(super::tests::says(Ok(vec![inside()])));
    model.begins();
    assert_eq!(model.stale(&standing(1)), None, "it is asked");
    model.volumes_came(super::tests::says(Ok(vec![inside()])));
    model.scans_came(super::tests::says(Err("No list.")));
    let stale = model.stale(&standing(1)).unwrap();
    assert!(stale.why == "No list." && stale.at.is_some() && !model.is_current(&standing(1)));
    assert!(matches!(model.main(&standing(1)), Main::Folder(_)), "the last map stays in sight");
}

/// Maps that the agent dropped while the page was away are gone; one that began since the question stays.
#[test]
fn a_new_list_takes_the_place_of_the_old_one() {
    let mut model = page(vec![done(1), done(2)]);
    model.hears(says(Ok(scan(4, 1, None, ScanState::Running))));
    model.begins();
    model.volumes_came(says(Ok(vec![inside()])));
    model.scans_came(says(Ok(vec![done(1), done(3)])));
    // The scan is older than the question, so it isn't known whether it was heard before the answer was made.
    assert_eq!(numbers(&model), [1, 3]);

    // The newest one is gone, and one that began after the question stays.
    model.begins();
    model.hears(says(Ok(scan(5, 1, None, ScanState::Running))));
    model.volumes_came(says(Ok(vec![inside()])));
    model.scans_came(says(Ok(vec![done(1)])));
    assert_eq!(numbers(&model), [1, 5]);
    assert_eq!(model.shown().map(|s| s.scan), Some(1));

    // The only one was damaged, and the agent dropped it.
    let mut model = page(vec![done(1)]);
    model.begins();
    model.volumes_came(says(Ok(vec![inside()])));
    model.scans_came(says(Ok(Vec::new())));
    assert!(model.scans().is_empty() && matches!(model.main(&standing(1)), Main::NotScanned));
}

/// A new map was done after the list was made, which still holds the earlier one.
#[test]
fn a_list_from_before_a_new_map_was_done_brings_no_earlier_one_back() {
    let mut model = page(vec![done(1)]);
    model.begins();
    let new = |seq, state| DiskScanStatus {
        replaces: Some(1),
        ..scan(2, seq, Some(inside()), state)
    };
    model.hears(says(Ok(new(1, ScanState::Running))));
    model.hears(says(Ok(new(2, ScanState::Done))));
    model.volumes_came(says(Ok(vec![inside()])));
    model.scans_came(says(Ok(vec![done(1)])));
    assert_eq!((numbers(&model), model.shown().map(|s| s.scan)), (vec![2], Some(2)));
}

/// The new agent gives its maps and can't say which volumes there are, in both orders. The rings of the old one are no answer.
#[test]
fn an_agent_that_gives_only_its_maps_says_why() {
    for maps_first in [true, false] {
        let mut model = page(vec![done(1)]);
        model.begins();
        let volumes = || answer(2, Err(away("No volumes.")));
        if !maps_first {
            model.volumes_came(volumes());
        }
        model.scans_came(answer(2, Ok(vec![done(7)])));
        if maps_first {
            model.volumes_came(volumes());
        }
        let main = model.main(&standing(2));
        assert!(matches!(&main, Main::Unknown(why) if why == "No volumes."), "{main:?}");
    }
    // The first list was too early, and the second one doesn't come.
    let mut model = page(vec![done(1)]);
    model.begins();
    model.hears(answer(2, Ok(scan(7, 1, None, ScanState::Running))));
    model.volumes_came(answer(2, Ok(vec![inside()])));
    assert_eq!(model.scans_came(answer(2, Ok(Vec::new()))), [Ask::Scans]);
    model.scans_came(answer(2, Err(away("No list."))));
    let main = model.main(&standing(2));
    assert!(matches!(&main, Main::Unknown(why) if why == "No list."), "{main:?}");
}

#[test]
fn an_answer_for_a_folder_that_was_left_is_too_late() {
    let mut model = page(vec![done(1)]);
    let late = model.open(id("Work"));
    assert!(model.is_going());
    let asks = model.up();
    assert_eq!(read(&mut model, late), []);
    assert_eq!(rows(&model), ["Work", "Music", "Photos"]);
    read(&mut model, asks);
    assert_eq!((names(&model), rows(&model).len(), model.is_going()), (vec!["Studio"], 3, false));
    // A click on what is still seen goes from there, not from where the person is going.
    let asks = model.open(id("Work"));
    let next = model.open(id("Music"));
    assert_eq!(names(&model), ["Studio", "Music"]);
    read(&mut model, asks);
    read(&mut model, next);
    assert_eq!(rows(&model), ["live.flac", "demo.flac"]);
}

#[test]
fn a_map_that_grows_is_read_once_at_a_time() {
    let mut model = page(Vec::new());
    model.scan_volume();
    let asks = model.started(does(Ok(scan(1, 1, Some(inside()), ScanState::Running))));
    for seq in 2..50 {
        assert_eq!(model.hears(says(Ok(scan(1, seq, Some(inside()), ScanState::Running)))), []);
    }
    let [Ask::Level { read: first, .. }, Ask::Rings(_)] = &asks[..] else {
        panic!("{asks:?}")
    };
    let disk = index();
    assert_eq!(
        model.level_came(first.clone(), says(Ok(disk.children(disk.root(), 0, PAGE, SMALL).unwrap()))),
        []
    );
    let next = model.rings_came(first.clone(), says(Ok(disk.rings(disk.root(), RINGS, MIN_SHARE, MOST).unwrap())));
    assert_eq!(next.len(), 2, "one more, not forty-eight");
    assert_eq!(read(&mut model, next), []);
    assert_eq!(model.hears(says(Ok(scan(1, 50, Some(inside()), ScanState::Running)))).len(), 2);
}

#[test]
fn a_folder_is_opened_from_the_list_and_from_far_out_in_the_rings() {
    let mut model = page(vec![done(1)]);
    // A file can't be gone into.
    for open in ["films", "raw.mov"] {
        let asks = model.open(id(open));
        read(&mut model, asks);
        assert_eq!(names(&model), ["Studio", "Work", "films"], "{open}");
    }
    assert_eq!(rows(&model), ["raw.mov", "cut.mov"]);
    let asks = model.up();
    read(&mut model, asks);
    assert_eq!(rows(&model), ["films", "drafts"]);
    assert_eq!(model.go_to(1), [], "it is there already");
    let asks = model.go_to(0);
    read(&mut model, asks);
    assert_eq!((names(&model), model.can_go_up()), (vec!["Studio"], false));
    assert_eq!((model.up(), model.open(99)), (vec![], vec![]));
}

#[test]
fn the_rings_and_the_table_show_the_same_bytes() {
    let mut model = page(vec![done(1)]);
    for step in ["", "Work", "films"] {
        if !step.is_empty() {
            let asks = model.open(id(step));
            read(&mut model, asks);
        }
        let seen = model.seen.clone().unwrap();
        let rings = Rings::new(&seen.rings.unwrap().root, Beside::default());
        let drawn: u64 = rings.parts.iter().filter(|p| p.ring == 1).map(|p| p.bytes).sum();
        let asks = model.set_view(View::Table);
        assert_eq!(asks.len(), 1, "the table needs no rings");
        read(&mut model, asks);
        let level = &model.seen.as_ref().unwrap().level;
        let listed = level.children.iter().map(|c| c.bytes).sum::<u64>() + level.loose.bytes + level.other.bytes;
        assert_eq!((drawn, listed), (level.node.bytes, level.node.bytes), "{step}");
        for child in &level.children {
            let part = rings.find(What::Node(child.id)).map(|i| rings.parts[i].bytes);
            assert!(part.is_none_or(|b| b == child.bytes), "{}", child.name);
        }
        let asks = model.set_view(View::Rings);
        read(&mut model, asks);
    }
}

#[test]
fn the_small_things_of_a_folder_are_shown_alone() {
    let mut model = page(vec![done(1)]);
    let root = index().root().0;
    let drawn: HashSet<u32> = ["Work", "Music", "Photos"].map(id).into();
    let asks = model.small_ones(root, drawn.clone());
    read(&mut model, asks);
    assert_eq!((model.view, &model.leaves_out), (View::Table, &drawn));
    assert_eq!(rows(&model), ["Work", "Music", "Photos", "tiny"]);
    model.all_of_them();
    assert!(model.leaves_out.is_empty());
    let asks = model.set_view(View::Rings);
    read(&mut model, asks);
    let asks = model.small_ones(id("films"), HashSet::from([1]));
    read(&mut model, asks);
    assert_eq!((names(&model).len(), model.leaves_out.len()), (3, 1));
    let asks = model.up();
    read(&mut model, asks);
    assert!(model.leaves_out.is_empty(), "it is said of one folder only");
}

pub(super) fn level(names: std::ops::Range<u32>, next: Option<u32>) -> DiskChildren {
    DiskChildren {
        node: node(0, "top", NodeKind::Folder, 1000),
        children: names.map(|i| node(i, "x", NodeKind::File, 1)).collect(),
        other: Folded::default(),
        loose: Folded::default(),
        shown: 600,
        offset: 0,
        next_offset: next,
    }
}

#[test]
fn more_rows_stay_when_the_map_grows() {
    let mut model = page(vec![done(1)]);
    let asks = model.set_view(View::Table);
    let [Ask::Level { read, offset: 0 }] = &asks[..] else {
        panic!("{asks:?}")
    };
    assert_eq!(model.level_came(read.clone(), says(Ok(level(1..257, Some(256))))), []);
    let count = |m: &Model| m.seen.as_ref().unwrap().level.children.len();
    assert_eq!(count(&model), 256);
    // The person asks for more. A row that moved between the two pages is there once.
    let two_pages = |model: &mut Model, asks: Vec<Ask>| {
        let [Ask::Level { read, offset: 0 }] = &asks[..] else {
            panic!("{asks:?}")
        };
        let asks = model.level_came(read.clone(), says(Ok(level(1..257, Some(256)))));
        assert_eq!(
            asks,
            [Ask::Level {
                read: read.clone(),
                offset: 256
            }]
        );
        model.level_came(read.clone(), says(Ok(level(256..513, Some(512)))))
    };
    let asks = model.more();
    assert_eq!(two_pages(&mut model, asks), []);
    assert_eq!(count(&model), 512);
    let grew = DiskScanStatus { seq: 101, ..done(1) };
    let asks = model.hears(says(Ok(grew)));
    assert_eq!(two_pages(&mut model, asks), []);
    assert_eq!(count(&model), 512);
}

/// The agent went between two pages of one folder.
#[test]
fn pages_of_two_agents_are_never_joined() {
    let mut model = page(vec![done(1)]);
    let asks = model.set_view(View::Table);
    let [Ask::Level { read, offset: 0 }] = &asks[..] else {
        panic!("{asks:?}")
    };
    model.level_came(read.clone(), says(Ok(level(1..257, Some(256)))));
    let asks = model.more();
    let [Ask::Level { read, offset: 0 }] = &asks[..] else {
        panic!("{asks:?}")
    };
    model.level_came(read.clone(), says(Ok(level(1..257, Some(256)))));
    let asks = model.level_came(read.clone(), answer(2, Ok(level(256..513, None))));
    let [Ask::Level { read: again, offset: 0 }] = &asks[..] else {
        panic!("{asks:?}")
    };
    assert_ne!(again, read);
    assert_eq!(
        model.level_came(read.clone(), says(Ok(level(256..513, None)))),
        [],
        "the earlier reading is over"
    );
    assert_eq!(model.seen.as_ref().unwrap().level.children.len(), 256);
}

#[test]
fn a_folder_that_cannot_be_read_says_why_and_is_read_again() {
    let mut model = page(vec![done(1)]);
    let asks = model.open(id("Work"));
    let [Ask::Level { read: first, .. }, Ask::Rings(_)] = &asks[..] else {
        panic!("{asks:?}")
    };
    assert_eq!(model.level_came(first.clone(), says(Err("The agent is away."))), []);
    assert_eq!(model.main(&standing(1)), Main::Unknown("The agent is away.".into()));
    let asks = model.reads_again();
    read(&mut model, asks);
    assert_eq!(rows(&model), ["films", "drafts"]);
    assert!(matches!(model.main(&standing(1)), Main::Folder(_)));
    // The list is there without the rings.
    let asks = model.up();
    let [Ask::Level { read: first, .. }, Ask::Rings(_)] = &asks[..] else {
        panic!("{asks:?}")
    };
    model.rings_came(first.clone(), says(Err("too much")));
    let disk = index();
    model.level_came(first.clone(), says(Ok(disk.children(disk.root(), 0, PAGE, SMALL).unwrap())));
    assert_eq!((rows(&model).len(), model.no_rings.as_deref()), (3, Some("too much")));
}

#[test]
fn what_nobody_knows_is_not_shown_as_nothing() {
    let refused = |bytes| {
        let mut status = done(1);
        (status.needs_full_disk_access, status.progress.bytes) = (true, bytes);
        status
    };
    let mut model = Model::default();
    assert_eq!(model.main(&standing(1)), Main::Waiting);
    model.volumes_came(says(Ok(vec![inside()])));
    model.scans_came(says(Err("The agent is away.")));
    assert_eq!(model.main(&standing(1)), Main::Unknown("The agent is away.".into()));
    model.begins();
    model.scans_came(says(Ok(Vec::new())));
    model.volumes_came(says(Err("No list.")));
    assert_eq!(model.main(&standing(1)), Main::Unknown("No list.".into()));
    assert!(matches!(page(vec![refused(0)]).main(&standing(1)), Main::NoAccess(_)));
    assert!(matches!(page(vec![refused(5)]).main(&standing(1)), Main::Folder(_)));
    // A folder without anything in it is empty only when it was read to its end.
    for (state, empty) in [(ScanState::Done, true), (ScanState::Running, false)] {
        let mut model = page(vec![scan(1, 1, Some(inside()), state)]);
        model.seen.as_mut().unwrap().level = level(0..0, None);
        assert_eq!(model.main(&standing(1)) == Main::Empty, empty);
    }
}

#[test]
fn a_saved_map_is_scanned_again_by_itself_only_when_the_setting_says_so() {
    let saved = || DiskScanStatus {
        origin: ScanOrigin::Saved { saved_at: Timestamp(0) },
        ..done(1)
    };
    let start = |scan| {
        let mut model = Model::default();
        model.volumes_came(says(Ok(vec![inside()])));
        let asks = model.scans_came(says(Ok(vec![scan])));
        let others = read(&mut model, asks);
        (model, others)
    };
    assert_eq!(start(done(1)).1, [], "one of today's");
    let now = |days: i64| Timestamp((5 + days) * DAY + 1);
    // 605: what the person wants isn't known, so nothing is scanned by itself.
    let mut unread = start(saved()).0;
    assert_eq!(unread.refresh_came(says(Err("No answer.")), now(400)), []);
    for (when, days, again) in [
        (RefreshOnOpen::Off, 400, false),
        (RefreshOnOpen::OlderThanDay, 0, false),
        (RefreshOnOpen::OlderThanDay, 1, true),
        (RefreshOnOpen::OlderThanWeek, 6, false),
        (RefreshOnOpen::OlderThanWeek, 7, true),
    ] {
        let (mut model, others) = start(saved());
        assert_eq!(others, [Ask::RefreshOnOpen]);
        assert_eq!(
            model.refresh_came(says(Ok(when)), now(days)).len(),
            usize::from(again),
            "{when:?} {days}"
        );
        // Who comes back to the page isn't asked for a second time.
        model.leaves();
        model.begins();
        model.volumes_came(says(Ok(vec![inside()])));
        let asks = model.scans_came(says(Ok(vec![saved()])));
        assert_eq!(read(&mut model, asks), []);
    }
}

#[test]
fn who_comes_back_to_the_page_is_where_they_were() {
    let mut model = page(vec![done(1)]);
    let asks = model.open(id("films"));
    read(&mut model, asks);
    let late = model.up();
    model.leaves();
    assert_eq!(read(&mut model, late), []);
    assert_eq!(model.seen, None);
    model.begins();
    model.volumes_came(says(Ok(vec![inside()])));
    let asks = model.scans_came(says(Ok(vec![done(1)])));
    read(&mut model, asks);
    assert_eq!((names(&model), rows(&model)), (vec!["Studio", "Work"], vec!["films", "drafts"]));
}

#[test]
fn a_folder_is_chosen_scanned_and_forgotten() {
    let mut model = page(vec![done(1)]);
    assert_eq!(model.choose_folder(), [Ask::Folder]);
    assert_eq!(model.folder_came(does(Ok(None))), [], "the person thought better of it");
    let asks = model.folder_came(does(Ok(Some("/made/up".into()))));
    let target = DiskTarget::Folder { path: "/made/up".into() };
    assert_eq!(asks, [Ask::Start { target, replaces: None }]);
    let asks = model.started(does(Ok(scan(2, 200, None, ScanState::Running))));
    read(&mut model, asks);
    assert_eq!((shown(&model), model.chosen.as_deref(), model.volume()), (Some(2), None, None));
    assert_eq!(model.cancel(), [Ask::Cancel(of(1, 2))]);
    // Volumes that come and go don't take it away.
    model.volumes_came(says(Ok(vec![outside(), inside()])));
    assert_eq!((shown(&model), model.chosen.as_deref()), (Some(2), None));
    model.choose_volume("Studio");
    assert_eq!(model.folders().map(|f| f.scan).collect::<Vec<_>>(), [2]);
    model.choose_map(2);
    assert_eq!(model.forget(), [Ask::Forget(2, of(1, 2))]);
    assert_eq!(model.forgotten(2, does(Err("It could not be deleted."))), []);
    assert_eq!(
        (shown(&model), model.trouble.as_deref()),
        (Some(2), Some("It could not be deleted."))
    );
    let asks = model.forgotten(2, does(Ok(())));
    read(&mut model, asks);
    assert_eq!((shown(&model), model.chosen.as_deref()), (Some(1), Some("Studio")));
    let asks = model.forgotten(1, does(Ok(())));
    assert_eq!((asks, model.main(&standing(1))), (vec![], Main::NotScanned));
}

#[test]
fn a_scan_that_does_not_begin_says_why() {
    let mut model = page(Vec::new());
    model.scan_volume();
    assert!(model.starting);
    assert_eq!(model.started(does(Err("The disk is asleep."))), []);
    assert_eq!((model.starting, model.trouble.as_deref()), (false, Some("The disk is asleep.")));
    assert_eq!(model.scan_again().len(), 1, "it can be tried again");
    assert_eq!(model.trouble, None);
    // What is only a part isn't kept beside the new one.
    let mut model = page(vec![scan(1, 1, Some(inside()), ScanState::Cancelled)]);
    assert!(matches!(model.scan_again()[..], [Ask::Start { replaces: None, .. }]));
    let mut model = page(vec![done(1)]);
    assert_eq!(model.retry(), [Ask::Retry(of(1, 1))]);
    model.open(id("Work"));
    let asks = model.started(does(Ok(scan(1, 101, Some(inside()), ScanState::Running))));
    read(&mut model, asks);
    assert_eq!(names(&model), ["Studio", "Work"], "the same map: the person stays where they are");
}

#[test]
fn a_volume_that_is_gone_is_no_longer_chosen() {
    let mut model = page(Vec::new());
    model.choose_volume("Archive");
    model.volumes_came(says(Ok(vec![inside()])));
    assert_eq!(model.chosen.as_deref(), Some("Studio"));
    let mut model = page(vec![done(1)]);
    model.volumes_came(says(Ok(vec![outside()])));
    assert_eq!((shown(&model), rows(&model).len()), (Some(1), 3), "its map stays in sight");
}
