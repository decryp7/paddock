//! Which map the page shows and which answers still count. The agent owns every size; nothing here knows a window, a clock or the agent.
//! What happens is told to the [`Model`], and it gives back what is to be asked of the agent.

use crate::data::{all, Answer, Live, Of, Outcome, Shows, Standing};
use crate::pages::trouble::said;
use dyno_core::disk::index::{DiskChildren, DiskNode, DiskRings, NodeKind, RingNode};
use dyno_core::disk::scan::{DiskScanStatus, DiskTarget, ScanOrigin, ScanState};
use dyno_core::disk::settings::RefreshOnOpen;
use dyno_core::disk::volume::{Volume, VolumeLocation};
use dyno_core::time::{Timestamp, DAY};
use gpui::number::Region;
use jiff::tz::TimeZone;
use paddock_desktop::state::Trouble;
use std::collections::HashSet;

/// Rows of one answer; the most that the agent gives.
pub(super) const PAGE: u32 = 256;
/// Beside the rings, what is smaller than this share of the folder is one row.
pub(super) const SMALL: f64 = 0.005;

/// Something to ask of the agent, or of the person.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Ask {
    Volumes,
    Scans,
    /// When a saved map is scanned again by itself.
    RefreshOnOpen,
    /// The person chooses a folder.
    Folder,
    Start {
        target: DiskTarget,
        /// The map that stays until the new one is done.
        replaces: Option<u64>,
    },
    /// Only the folders that could not be read.
    Retry(Of<u64>),
    Cancel(Of<u64>),
    Forget(u64, Of<u64>),
    Level {
        read: Read,
        offset: u32,
    },
    Rings(Read),
}

/// Which folder is read, and for which picture of the page: an answer for an earlier one is too late.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Read {
    turn: u64,
    pub scan: Of<u64>,
    /// `None`: the top of the map.
    pub node: Option<u32>,
    /// Every row, or the small ones as one.
    pub all: bool,
}

/// Why what is seen may not be what the agent knows now.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Stale {
    pub why: String,
    /// From when the last word is, when there is one.
    pub at: Option<jiff::Timestamp>,
}

/// A folder on the way from the top of the map to the one that is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Crumb {
    /// `None`: the top.
    pub node: Option<u32>,
    pub name: String,
}

/// What was read of one folder.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Seen {
    /// The way to it. The person may have gone on since.
    pub trail: Vec<Crumb>,
    pub level: DiskChildren,
    /// `None` in the table, or when they could not be read.
    pub rings: Option<DiskRings>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum View {
    #[default]
    Rings,
    Table,
}

/// What stands in the main part of the page.
#[derive(Debug, PartialEq)]
pub(super) enum Main<'a> {
    /// That it is being read.
    Waiting,
    /// Why nothing is known.
    Unknown(String),
    /// There is no map yet.
    NotScanned,
    /// The system lets Dyno read nothing of it.
    NoAccess(&'a DiskScanStatus),
    /// The folder has nothing in it.
    Empty,
    Folder(&'a Seen),
}

/// The answers of a read that are still out.
struct Out {
    turn: u64,
    trail: Vec<Crumb>,
    level: Live<DiskChildren>,
    rings: Live<DiskRings>,
    /// The rings are there, or why not, or nobody asked for them.
    rings_ended: bool,
}

/// The disk map without its window.
pub(super) struct Model {
    volumes: Live<Vec<Volume>>,
    /// They came since the page began.
    volumes_known: bool,
    /// The volume that the page is about; `None` for a folder, or while there is no volume.
    pub chosen: Option<String>,
    /// The newest word on each map that the agent has, the oldest map first.
    scans: Live<Vec<DiskScanStatus>>,
    scans_known: bool,
    /// The agent told of a scan before it said which it has, so the list may lack that.
    missed: bool,
    /// The maps that it told of since the last list was asked for. That list may be from before them.
    heard: HashSet<u64>,
    /// The number of the map that is seen.
    shown: Option<u64>,
    /// What it is of. Another agent gives its maps other numbers.
    about: Option<DiskTarget>,
    pub trail: Vec<Crumb>,
    pub seen: Option<Seen>,
    /// Why the folder could not be read.
    pub no_level: Option<String>,
    /// Why the rings could not be read, while the list could.
    pub no_rings: Option<String>,
    /// Why the last thing that the person asked for didn't happen.
    pub trouble: Option<String>,
    pub view: View,
    /// What the table leaves out because the rings drew it, when the person asked for the small things of a folder.
    pub leaves_out: HashSet<u32>,
    /// A scan was asked for and hasn't begun.
    pub starting: bool,
    turn: u64,
    out: Option<Out>,
    /// The map grew while it was read.
    again: bool,
    /// How many rows the person has asked for.
    wants: u32,
    /// Whether it was asked already if a saved map is to be scanned again by itself.
    asked_to_refresh: bool,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            volumes: Live::told(),
            volumes_known: Default::default(),
            chosen: Default::default(),
            scans: Live::told(),
            scans_known: Default::default(),
            missed: Default::default(),
            heard: Default::default(),
            shown: Default::default(),
            about: Default::default(),
            trail: Default::default(),
            seen: Default::default(),
            no_level: Default::default(),
            no_rings: Default::default(),
            trouble: Default::default(),
            view: Default::default(),
            leaves_out: Default::default(),
            starting: Default::default(),
            turn: Default::default(),
            out: Default::default(),
            again: Default::default(),
            wants: Default::default(),
            asked_to_refresh: Default::default(),
        }
    }
}

pub(super) fn opens(node: &DiskNode) -> bool {
    node.kind == NodeKind::Folder && node.has_children
}

fn first_choice(volumes: &[Volume]) -> Option<String> {
    let inside = volumes.iter().find(|v| v.location == VolumeLocation::Internal);
    inside.or(volumes.first()).map(|v| v.id.clone())
}

fn runs(status: &DiskScanStatus) -> bool {
    status.state == ScanState::Running
}

fn why<T>(shows: &Shows<T>) -> Option<Stale> {
    let (why, at) = match shows {
        Shows::Unknown(why) => (why, None),
        Shows::Old(_, at, why) => (why, Some(*at)),
        _ => return None,
    };
    let (Trouble::Failed(why) | Trouble::Away(why) | Trouble::Never(why)) = why;
    Some(Stale { why: why.to_string(), at })
}

/// Keeps the newest word on a map. False: a newer one is known. Once a new map is done the agent has the earlier one no more.
fn keep(scans: &mut Vec<DiskScanStatus>, status: DiskScanStatus) -> bool {
    let done = status.replaces.filter(|_| status.state == ScanState::Done);
    match scans.iter_mut().find(|k| k.scan == status.scan) {
        Some(known) if known.seq >= status.seq => return false,
        Some(known) => *known = status,
        None => {
            let at = scans.partition_point(|k| k.scan < status.scan);
            scans.insert(at, status);
        }
    }
    scans.retain(|k| Some(k.scan) != done);
    true
}

/// The folders to open, in order, from inside `from` down to `to`. No deeper than the rings that were asked for.
fn way_to(from: &RingNode, to: u32) -> Option<Vec<Crumb>> {
    from.children.iter().find_map(|c| {
        let crumb = Crumb {
            node: Some(c.node.id),
            name: c.node.name.clone(),
        };
        if c.node.id == to {
            return opens(&c.node).then(|| vec![crumb]);
        }
        way_to(c, to).map(|mut rest| {
            rest.insert(0, crumb);
            rest
        })
    })
}

impl Model {
    /// The page opens, or everything is to be asked again.
    pub fn begins(&mut self) -> Vec<Ask> {
        (self.volumes_known, self.scans_known) = (false, false);
        self.heard.clear();
        self.volumes.asks();
        self.scans.asks();
        vec![Ask::Volumes, Ask::Scans]
    }

    /// The person leaves the page. What was read can be read again; where they were stays.
    pub fn leaves(&mut self) {
        (self.out, self.again, self.seen, self.starting) = (None, false, None, false);
        (self.trouble, self.no_level, self.no_rings) = (None, None, None);
    }

    /// The volumes that were known last.
    pub fn volumes(&self) -> &[Volume] {
        self.volumes.last_known().map_or(&[], Vec::as_slice)
    }

    /// The newest word on each map that the agent has, the oldest map first.
    pub fn scans(&self) -> &[DiskScanStatus] {
        self.scans.last_known().map_or(&[], Vec::as_slice)
    }

    /// The map that is seen. Its last word stays when the agent is away.
    pub fn shown(&self) -> Option<&DiskScanStatus> {
        self.known(self.shown?)
    }

    /// The map that is seen, with the agent that has it.
    pub fn map(&self) -> Option<Of<u64>> {
        self.of(self.shown?)
    }

    fn of(&self, scan: u64) -> Option<Of<u64>> {
        self.scans.of(|all| all.iter().any(|k| k.scan == scan).then_some(scan))
    }

    /// Why the page may show what isn't so any more. `None`: it shows what the agent says, or that is on its way.
    pub fn stale(&self, now: &Standing) -> Option<Stale> {
        why(&all(&self.scans).shows(now)).or_else(|| why(&all(&self.volumes).shows(now)))
    }

    /// From when the volumes are: "Now", or "Last known at 09:21".
    pub fn volumes_when(&self, now: &Standing, zone: &TimeZone, region: &Region) -> String {
        all(&self.volumes).shows(now).when(now, zone, region)
    }

    /// Whether the agent that answers now has these maps, so that it can do something with them.
    pub fn is_current(&self, now: &Standing) -> bool {
        self.scans.current(now).is_ok()
    }

    /// The agent says which volumes there are now, asked or not.
    pub fn volumes_came(&mut self, answer: Answer<Vec<Volume>>) -> Vec<Ask> {
        let failed = answer.problem().is_some();
        self.volumes.came(answer);
        if failed {
            return Vec::new();
        }
        let first = !std::mem::replace(&mut self.volumes_known, true);
        let volumes = self.volumes();
        let gone = |id: &String| !volumes.iter().any(|v| v.id == *id);
        let about_folder = self.chosen.is_none() && self.shown.is_some();
        if !about_folder && self.chosen.as_ref().is_none_or(gone) {
            self.chosen = first_choice(volumes);
        }
        // The map of a volume that is gone stays in sight.
        if first || self.shown.is_none() {
            self.begins_with_what_is_there()
        } else {
            Vec::new()
        }
    }

    pub fn scans_came(&mut self, answer: Answer<Vec<DiskScanStatus>>) -> Vec<Ask> {
        let failed = answer.problem().is_some();
        let agent = |model: &Self| model.scans.of(|_| Some(()));
        let before = agent(self);
        let heard = &self.heard;
        self.scans.merges(answer, |known, all| {
            known.retain(|k| heard.contains(&k.scan) || all.iter().any(|new| new.scan == k.scan));
            for status in all {
                keep(known, status);
            }
            // The list may be from before a new map was done, and hold the earlier one.
            let done = known.iter().filter(|k| k.state == ScanState::Done);
            let replaced: HashSet<u64> = done.filter_map(|k| k.replaces).collect();
            known.retain(|k| !replaced.contains(&k.scan));
        });
        if failed {
            return Vec::new();
        }
        self.heard.clear();
        if agent(self) != before {
            // Its numbers stand for other maps, and what is on its way is of the old ones.
            (self.shown, self.seen, self.out) = (None, None, None);
        }
        if std::mem::take(&mut self.missed) {
            return vec![Ask::Scans];
        }
        self.scans_known = true;
        self.begins_with_what_is_there()
    }

    /// Once the volumes and the maps are known: the map that was seen last, or that of the chosen volume.
    fn begins_with_what_is_there(&mut self) -> Vec<Ask> {
        if !self.volumes_known || !self.scans_known {
            return Vec::new();
        }
        let mut asks = if self.shown().is_some() {
            // The person stays where they were.
            self.read()
        } else {
            let same = |k: &&DiskScanStatus| Some(&k.target) == self.about.as_ref();
            let again = self.scans().iter().rev().find(same).map(|k| k.scan);
            let map = again.or_else(|| self.map_of_choice());
            self.show(map)
        };
        let saved = self.shown().is_some_and(|s| s.origin != ScanOrigin::Live && s.scanned_at.is_some());
        if !std::mem::replace(&mut self.asked_to_refresh, true) && saved && self.rescan().is_none() {
            asks.push(Ask::RefreshOnOpen);
        }
        asks
    }

    /// The setting for saved maps. One that is older than it says is scanned again, once each time that Dyno runs.
    pub fn refresh_came(&mut self, answer: Answer<RefreshOnOpen>, now: Timestamp) -> Vec<Ask> {
        let mut when = Live::told();
        when.came(answer);
        let limit = match when.last_known().copied().unwrap_or(RefreshOnOpen::Off) {
            RefreshOnOpen::Off => return Vec::new(),
            RefreshOnOpen::OlderThanDay => DAY,
            RefreshOnOpen::OlderThanWeek => 7 * DAY,
        };
        let old = |s: &DiskScanStatus| s.origin != ScanOrigin::Live && s.scanned_at.is_some_and(|at| now.since(at) > limit);
        if self.shown().is_some_and(old) {
            self.scan_again()
        } else {
            Vec::new()
        }
    }

    fn known(&self, scan: u64) -> Option<&DiskScanStatus> {
        self.scans().iter().find(|k| k.scan == scan)
    }

    /// The map to show for the chosen volume. One that is scanned again shows its earlier map until the new one is done.
    fn map_of_choice(&self) -> Option<u64> {
        let about = |k: &&DiskScanStatus| k.volume.as_ref().map(|v| &v.id) == self.chosen.as_ref();
        let newest = self.scans().iter().rev().find(about)?;
        let earlier = newest.replaces.filter(|_| newest.state != ScanState::Done);
        Some(earlier.filter(|old| self.known(*old).is_some()).unwrap_or(newest.scan))
    }

    /// Shows this map from its top.
    fn show(&mut self, map: Option<u64>) -> Vec<Ask> {
        let map = map.and_then(|scan| self.known(scan));
        let (shown, about) = (map.map(|k| k.scan), map.map(|k| k.target.clone()));
        self.trail = map
            .map(|k| Crumb {
                node: None,
                name: k.name.clone(),
            })
            .into_iter()
            .collect();
        (self.shown, self.about) = (shown, about);
        (self.seen, self.no_level, self.no_rings) = (None, None, None);
        self.wants = PAGE;
        self.leaves_out.clear();
        self.read()
    }

    /// Reads the folder at the end of the way. What is seen stays until it is there.
    fn read(&mut self) -> Vec<Ask> {
        self.turn += 1;
        (self.out, self.again) = (None, false);
        let (Some(scan), Some(centre)) = (self.map(), self.trail.last()) else {
            return Vec::new();
        };
        let read = Read {
            turn: self.turn,
            scan,
            node: centre.node,
            all: self.view == View::Table,
        };
        self.out = Some(Out {
            turn: self.turn,
            trail: self.trail.clone(),
            level: Live::told(),
            rings: Live::told(),
            rings_ended: read.all,
        });
        let rings = (!read.all).then(|| Ask::Rings(read.clone()));
        let level = Ask::Level { read, offset: 0 };
        [level].into_iter().chain(rings).collect()
    }

    /// Reads it again after it grew: one read at a time and at most one waiting, however fast the scan goes.
    fn read_soon(&mut self) -> Vec<Ask> {
        if self.out.is_some() {
            self.again = true;
            return Vec::new();
        }
        self.read()
    }

    /// "Try again" where the folder could not be read.
    pub fn reads_again(&mut self) -> Vec<Ask> {
        self.read()
    }

    pub fn level_came(&mut self, read: Read, answer: Answer<DiskChildren>) -> Vec<Ask> {
        let Some(out) = self.out.as_mut().filter(|o| o.turn == read.turn) else {
            return Vec::new();
        };
        if let Some(why) = answer.problem() {
            self.no_level = Some(said(why));
            return self.ends_read();
        }
        if out.level.last_known().is_none() {
            out.level.came(answer);
        } else {
            let added = out.level.changes(answer, |level, page| {
                // The map may have grown between two pages, and a row moved from one to the other.
                let there: HashSet<u32> = level.children.iter().map(|c| c.id).collect();
                level.children.extend(page.children.into_iter().filter(|c| !there.contains(&c.id)));
                level.next_offset = page.next_offset;
            });
            if added.is_none() {
                // The first page is of an agent that went. Its map is not that of the new one, so the folder is read from the start.
                return self.read();
            }
        }
        let more = out
            .level
            .last_known()
            .and_then(|l| l.next_offset.filter(|_| (l.children.len() as u64) < u64::from(self.wants)));
        match more {
            Some(offset) => vec![Ask::Level { read, offset }],
            None => self.ends_read_when_all_is_there(),
        }
    }

    pub fn rings_came(&mut self, read: Read, answer: Answer<DiskRings>) -> Vec<Ask> {
        let Some(out) = self.out.as_mut().filter(|o| o.turn == read.turn) else {
            return Vec::new();
        };
        self.no_rings = answer.problem().map(said);
        out.rings.came(answer);
        out.rings_ended = true;
        self.ends_read_when_all_is_there()
    }

    fn ends_read_when_all_is_there(&mut self) -> Vec<Ask> {
        let whole = |o: &mut Out| {
            let more = o
                .level
                .last_known()
                .is_none_or(|l| l.next_offset.is_some() && (l.children.len() as u64) < u64::from(self.wants));
            !more && o.rings_ended
        };
        let Some(out) = self.out.take_if(whole) else {
            return Vec::new();
        };
        if let Some(level) = out.level.last_known().cloned() {
            self.no_level = None;
            self.seen = Some(Seen {
                trail: out.trail,
                level,
                rings: out.rings.last_known().cloned(),
            });
        }
        self.ends_read()
    }

    fn ends_read(&mut self) -> Vec<Ask> {
        self.out = None;
        if self.again {
            self.read()
        } else {
            Vec::new()
        }
    }

    /// The agent tells how a scan goes.
    pub fn hears(&mut self, news: Answer<DiskScanStatus>) -> Vec<Ask> {
        let kept = self.scans.changes(news, |all, new| keep(all, new.clone()).then_some(new));
        let Some(kept) = kept else {
            // The list isn't there yet, or is that of another agent. This may be the last word on the scan.
            self.missed = !self.scans_known;
            return Vec::new();
        };
        let Some(status) = kept else { return Vec::new() };
        self.heard.insert(status.scan);
        if status.state == ScanState::Done && self.shown.is_some() && self.shown == status.replaces {
            return self.show(Some(status.scan));
        }
        if self.shown != Some(status.scan) {
            return Vec::new();
        }
        let stopped = matches!(status.state, ScanState::Cancelled | ScanState::Failed { .. });
        if let Some(earlier) = status.replaces.filter(|old| stopped && self.known(*old).is_some()) {
            // The person watched the new map grow, and it won't be done.
            return self.show(Some(earlier));
        }
        self.read_soon()
    }

    /// The newest try to scan the shown map again.
    fn newest_rescan(&self) -> Option<&DiskScanStatus> {
        let shown = self.shown?;
        self.scans().iter().rev().find(|k| k.replaces == Some(shown))
    }

    /// The scan that runs to replace the shown map.
    pub fn rescan(&self) -> Option<&DiskScanStatus> {
        self.newest_rescan().filter(|s| runs(s))
    }

    /// The last try to replace the shown map failed.
    pub fn failed_rescan(&self) -> Option<&DiskScanStatus> {
        self.newest_rescan().filter(|s| matches!(s.state, ScanState::Failed { .. }))
    }

    /// The volume that the page is about.
    pub fn volume(&self) -> Option<&Volume> {
        let chosen = || self.volumes().iter().find(|v| Some(&v.id) == self.chosen.as_ref());
        match self.shown() {
            Some(status) => status.volume.as_ref(),
            None => chosen(),
        }
    }

    /// The volume of the shown map as it is now; `None` when it isn't connected or the volumes are not known.
    pub fn volume_now(&self) -> Option<&Volume> {
        let id = &self.volume()?.id;
        self.volumes().iter().find(|v| v.id == *id)
    }

    /// The maps of folders that the agent has.
    pub fn folders(&self) -> impl Iterator<Item = &DiskScanStatus> {
        let earlier = |k: &DiskScanStatus| {
            k.replaces
                .is_some_and(|old| k.state != ScanState::Done && self.known(old).is_some())
        };
        self.scans().iter().filter(move |k| k.volume.is_none() && !earlier(k))
    }

    pub fn choose_volume(&mut self, id: &str) -> Vec<Ask> {
        self.chosen = Some(id.to_owned());
        self.trouble = None;
        let map = self.map_of_choice();
        self.show(map)
    }

    /// Shows a map that the agent has, such as that of a folder.
    pub fn choose_map(&mut self, scan: u64) -> Vec<Ask> {
        let Some(map) = self.known(scan) else {
            return Vec::new();
        };
        self.chosen = map.volume.as_ref().map(|v| v.id.clone());
        self.trouble = None;
        self.show(Some(scan))
    }

    pub fn choose_folder(&mut self) -> Vec<Ask> {
        self.trouble = None;
        vec![Ask::Folder]
    }

    /// The person chose a folder, or none.
    pub fn folder_came(&mut self, outcome: Outcome<Option<String>>) -> Vec<Ask> {
        // at once: the folder that the person chose is scanned.
        match outcome.into_result() {
            Ok(Some(path)) => self.start(DiskTarget::Folder { path }, None),
            Ok(None) => Vec::new(),
            Err(why) => {
                self.trouble = Some(said(&why));
                Vec::new()
            }
        }
    }

    pub fn scan_volume(&mut self) -> Vec<Ask> {
        match self.volume().map(|v| v.id.clone()) {
            Some(id) => self.start(DiskTarget::Volume { id }, None),
            None => Vec::new(),
        }
    }

    fn start(&mut self, target: DiskTarget, replaces: Option<u64>) -> Vec<Ask> {
        if self.starting {
            return Vec::new();
        }
        (self.starting, self.trouble) = (true, None);
        vec![Ask::Start { target, replaces }]
    }

    /// Scans the same again. A whole map stays until the new one is done; what is only a part of one goes at once.
    pub fn scan_again(&mut self) -> Vec<Ask> {
        let Some(shown) = self.shown() else {
            return self.scan_volume();
        };
        if self.rescan().is_some() {
            return Vec::new();
        }
        let whole = (shown.state == ScanState::Done).then_some(shown.scan);
        self.start(shown.target.clone(), whole)
    }

    /// Reads only the folders again that could not be read.
    pub fn retry(&mut self) -> Vec<Ask> {
        match self.map() {
            Some(scan) if !self.starting => {
                (self.starting, self.trouble) = (true, None);
                vec![Ask::Retry(scan)]
            }
            _ => Vec::new(),
        }
    }

    /// The agent's answer to a scan that was asked for. What it told meanwhile may be newer.
    pub fn started(&mut self, outcome: Outcome<DiskScanStatus>) -> Vec<Ask> {
        self.starting = false;
        if let Some(why) = outcome.problem() {
            self.trouble = Some(said(why));
            return Vec::new();
        }
        let begun = self.scans.takes(outcome, |all, status| {
            let scan = status.scan;
            keep(all, status);
            scan
        });
        self.heard.extend(begun);
        let Some(newest) = begun.and_then(|scan| self.known(scan)) else {
            // The list isn't there, or is that of another agent.
            return vec![Ask::Scans];
        };
        let scan = newest.scan;
        if newest.replaces.is_some_and(|old| self.known(old).is_some()) {
            // It runs beside the earlier map, which stays.
            return Vec::new();
        }
        if self.shown == Some(scan) {
            return self.read_soon();
        }
        self.chosen = newest.volume.as_ref().map(|v| v.id.clone());
        self.show(Some(scan))
    }

    /// Shows the new map as it grows, instead of the earlier one.
    pub fn watch_rescan(&mut self) -> Vec<Ask> {
        let Some(status) = self.rescan().map(|s| s.scan) else {
            return Vec::new();
        };
        self.show(Some(status))
    }

    /// Stops the scan that is seen: that of the map, or the one that would replace it.
    pub fn cancel(&mut self) -> Vec<Ask> {
        let runs_itself = self.shown().filter(|s| runs(s));
        let scan = runs_itself.or(self.rescan()).map(|s| s.scan);
        scan.and_then(|scan| self.of(scan)).map(Ask::Cancel).into_iter().collect()
    }

    pub fn forget(&mut self) -> Vec<Ask> {
        self.shown
            .zip(self.map())
            .map(|(scan, of)| Ask::Forget(scan, of))
            .into_iter()
            .collect()
    }

    pub fn forgotten(&mut self, scan: u64, outcome: Outcome<()>) -> Vec<Ask> {
        if let Some(why) = outcome.problem() {
            self.trouble = Some(said(why));
            return Vec::new();
        }
        let gone = self.scans.takes(outcome, |all, ()| all.retain(|k| k.scan != scan));
        if gone.is_none() || self.shown != Some(scan) {
            return Vec::new();
        }
        self.chosen = self.chosen.take().or_else(|| first_choice(self.volumes()));
        let map = self.map_of_choice();
        self.show(map)
    }

    /// Something that the person asked for happened, or why not.
    pub fn done(&mut self, trouble: Option<String>) {
        self.trouble = trouble;
    }

    pub fn set_view(&mut self, view: View) -> Vec<Ask> {
        if std::mem::replace(&mut self.view, view) == view {
            return Vec::new();
        }
        self.wants = PAGE;
        self.leaves_out.clear();
        self.read()
    }

    fn go(&mut self, trail: Vec<Crumb>) -> Vec<Ask> {
        self.trail = trail;
        self.leaves_out.clear();
        self.wants = PAGE;
        self.no_level = None;
        self.read()
    }

    /// Goes into a folder that is seen, in the list or further out in the rings.
    pub fn open(&mut self, node: u32) -> Vec<Ask> {
        match self.trail_to(node) {
            Some(trail) => self.go(trail),
            None => Vec::new(),
        }
    }

    fn trail_to(&self, node: u32) -> Option<Vec<Crumb>> {
        let seen = self.seen.as_ref()?;
        let listed = seen.level.children.iter().find(|c| c.id == node && opens(c));
        let near = listed.map(|c| {
            vec![Crumb {
                node: Some(c.id),
                name: c.name.clone(),
            }]
        });
        let way = near.or_else(|| way_to(&seen.rings.as_ref()?.root, node))?;
        Some(seen.trail.iter().cloned().chain(way).collect())
    }

    /// Shows in the table what was too small for the rings in this folder. `drawn` is what they do show of it.
    pub fn small_ones(&mut self, folder: u32, drawn: HashSet<u32>) -> Vec<Ask> {
        let Some(seen) = &self.seen else {
            return Vec::new();
        };
        let trail = if seen.level.node.id == folder {
            Some(seen.trail.clone())
        } else {
            self.trail_to(folder)
        };
        let Some(trail) = trail else {
            return Vec::new();
        };
        self.view = View::Table;
        let asks = self.go(trail);
        self.leaves_out = drawn;
        asks
    }

    /// Shows every row of the table again.
    pub fn all_of_them(&mut self) {
        self.leaves_out.clear();
    }

    /// Whether there is a folder around the one that is shown.
    pub fn can_go_up(&self) -> bool {
        self.trail.len() > 1
    }

    /// Goes to a folder on the way: 0 is the top.
    pub fn go_to(&mut self, step: usize) -> Vec<Ask> {
        if step + 1 >= self.trail.len() {
            return Vec::new();
        }
        let trail = self.trail[..=step].to_vec();
        self.go(trail)
    }

    pub fn up(&mut self) -> Vec<Ask> {
        match self.trail.len().checked_sub(2) {
            Some(step) => self.go_to(step),
            None => Vec::new(),
        }
    }

    /// The next rows of the folder.
    pub fn more(&mut self) -> Vec<Ask> {
        let Some(seen) = self.seen.as_ref().filter(|s| s.level.next_offset.is_some()) else {
            return Vec::new();
        };
        self.wants = u32::try_from(seen.level.children.len()).unwrap_or(u32::MAX).saturating_add(PAGE);
        self.read_soon()
    }

    /// Whether the folder is being read just now. What is seen can then be from before the scan ended.
    pub fn is_reading(&self) -> bool {
        self.out.is_some()
    }

    /// Whether a folder is on its way that isn't the one that is seen.
    pub fn is_going(&self) -> bool {
        self.out.is_some() && self.seen.as_ref().is_none_or(|s| s.trail != self.trail)
    }

    pub fn main(&self, now: &Standing) -> Main<'_> {
        if let Some(stale) = self.stale(now).filter(|_| self.seen.is_none()) {
            return Main::Unknown(stale.why);
        }
        let Some(shown) = self.shown() else {
            let known = self.scans_known && self.volumes_known;
            return if known { Main::NotScanned } else { Main::Waiting };
        };
        if shown.needs_full_disk_access && !runs(shown) && shown.progress.bytes == 0 {
            return Main::NoAccess(shown);
        }
        if let Some(why) = &self.no_level {
            return Main::Unknown(why.clone());
        }
        let Some(seen) = &self.seen else {
            return Main::Waiting;
        };
        let level = &seen.level;
        let empty = level.children.is_empty() && level.other.count == 0 && level.loose.items == 0;
        if empty && !runs(shown) {
            Main::Empty
        } else {
            Main::Folder(seen)
        }
    }
}
