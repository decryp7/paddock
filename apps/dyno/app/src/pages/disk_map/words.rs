//! The words of the disk map.

use super::model::{Main, Stale};
use super::rings::Part;
use crate::pages::words;
use dyno_core::disk::index::{DiskNode, NodeKind};
use dyno_core::disk::reason::UnreadableReason;
use dyno_core::disk::scan::{DiskScanStatus, NotSaved, ScanFailure, ScanOrigin, ScanPhase, ScanProgress, ScanState};
use dyno_core::disk::volume::{Freshness, NetworkProtocol, Volume, VolumeLocation};
use dyno_core::time::{Timestamp, DAY};
use gpui::number::{Region, Thousand};
use jiff::tz::TimeZone;

/// What is too small to draw.
pub(super) const SMALLER: &str = "Smaller things";
/// The small files that lie directly in the folder that is shown.
pub(super) const LOOSE: &str = "Files directly in this folder";
/// Used space that the folders don't account for.
pub(super) const HIDDEN: &str = "Hidden space";
/// Used space that a scan has not reached.
pub(super) const PENDING: &str = "Not counted yet";
/// What a server has beside the share that was scanned.
const OTHER: &str = "Other data on the server";
const PENDING_OR_OTHER: &str = "Not counted yet or other data on the server";
/// How a person goes up a folder with the keyboard.
pub(super) const UP: &str = if cfg!(target_os = "macos") {
    "Option+Up goes up a folder. Right-click a row for more."
} else {
    "Alt+Up goes up a folder. Right-click a row for more."
};

pub(super) fn size(bytes: u64, region: &Region) -> String {
    region.size(bytes, Thousand::Storage)
}

/// "1 item", "1,204 items".
pub(super) fn count(n: u64, one: &str, region: &Region) -> String {
    words::count(n, one, &format!("{one}s"), region)
}

/// The share of a whole.
pub(super) fn share(part: u64, whole: u64, region: &Region) -> String {
    let percent = if whole == 0 {
        0.0
    } else {
        (part as f64 / whole as f64 * 100.0).min(100.0)
    };
    if part > 0 && percent < 1.0 {
        "<\u{a0}1\u{a0}%".into()
    } else {
        format!("{}\u{a0}%", region.number(percent, 0))
    }
}

/// How long ago: "just now", "5 minutes ago", or the day.
pub(super) fn ago(at: Timestamp, now: Timestamp, zone: &TimeZone, region: &Region) -> String {
    if now.since(at) < 7 * DAY {
        words::ago(at, now)
    } else {
        format!("on {}", day(at, zone, region))
    }
}

pub(super) fn day(at: Timestamp, zone: &TimeZone, region: &Region) -> String {
    let moment = jiff::Timestamp::from_millisecond(at.millis());
    moment.map_or_else(|_| words::NOTHING.into(), |m| region.date(m.to_zoned(zone.clone()).date()))
}

/// "40 seconds", "3 minutes", "1 hour 5 minutes".
fn lasts(seconds: u64) -> String {
    let some = |n: u64, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    match (seconds / 3600, seconds.div_ceil(60)) {
        (0, _) if seconds < 60 => some(seconds, "second"),
        (_, minutes) if minutes < 60 => some(minutes, "minute"),
        (_, minutes) if minutes % 60 == 0 => some(minutes / 60, "hour"),
        (_, minutes) => format!("{} {}", some(minutes / 60, "hour"), some(minutes % 60, "minute")),
    }
}

/// "APFS, internal", "SMB, on nas.local".
pub(super) fn about(volume: &Volume) -> String {
    let fs = volume.fs.to_uppercase();
    match &volume.location {
        VolumeLocation::Internal => format!("{fs}, internal"),
        VolumeLocation::External { bus: Some(bus) } => format!("{fs}, {bus}"),
        VolumeLocation::External { bus: None } => format!("{fs}, external"),
        VolumeLocation::Network { protocol, host } => {
            let protocol = match protocol {
                NetworkProtocol::Smb => "SMB",
                NetworkProtocol::Nfs => "NFS",
                NetworkProtocol::Afp => "AFP",
                NetworkProtocol::WebDav => "WebDAV",
                NetworkProtocol::Sshfs => "sshfs",
                NetworkProtocol::Other => "Network",
            };
            if host.is_empty() {
                format!("{protocol} network volume")
            } else {
                format!("{protocol}, on {host}")
            }
        }
    }
}

/// "378 GB free", and from when that is when it isn't new.
pub(super) fn free(volume: &Volume, zone: &TimeZone, region: &Region) -> String {
    let at = volume.measured_at.and_then(|at| jiff::Timestamp::from_millisecond(at).ok());
    let at = at.map(|at| region.time(at.to_zoned(zone.clone()).time()));
    if !volume.reachable {
        return at.map_or_else(|| "Not answering".into(), |at| format!("Not answering since {at}"));
    }
    let Some(free) = volume.free else {
        return "Free space not reported".into();
    };
    // Of a share only the server's space is known.
    let place = if volume.whole_volume { "" } else { " on the server" };
    let free = format!("{} free{place}", size(free, region));
    match at.filter(|_| volume.freshness != Freshness::Fresh) {
        Some(at) => format!("{free}, as of {at}"),
        None => free,
    }
}

/// The line under the title: what the page is about and from when it is.
pub(super) fn subtitle(
    shown: Option<&DiskScanStatus>,
    volume: Option<&Volume>,
    stale: bool,
    now: Timestamp,
    zone: &TimeZone,
    region: &Region,
) -> String {
    let what = match (shown, volume) {
        (_, Some(volume)) => format!("{} ({})", volume.name, about(volume)),
        (Some(status), None) => format!("{} (folder)", status.name),
        (None, None) => return "What takes the space on a volume or in a folder".into(),
    };
    let Some(status) = shown else { return what };
    let when = match (&status.state, status.scanned_at) {
        (ScanState::Running, _) if stale => "scan not finished".into(),
        (ScanState::Running, _) => "being scanned".into(),
        (ScanState::Done, Some(at)) => format!("scanned {}", ago(at, now, zone, region)),
        (ScanState::Done, None) => "scanned".into(),
        (ScanState::Cancelled, _) => "partial scan, stopped by you".into(),
        (ScanState::Failed { .. }, _) => "scan stopped".into(),
    };
    format!("{what}, {when}")
}

pub(super) fn phase(status: &DiskScanStatus) -> &'static str {
    match status.phase {
        ScanPhase::ReadingVolumeFacts => "Reading the volume's size",
        ScanPhase::ReadingFolders => "Reading folders",
    }
}

/// How far a scan is, from 0 to 1. `None`: nobody knows how much there is.
pub(super) fn part(progress: &ScanProgress) -> Option<f32> {
    let total = progress.total_bytes.filter(|t| *t > 0)?;
    Some((progress.bytes as f64 / total as f64).min(1.0) as f32)
}

/// "1,116,387 items, 326 GB of 569 GB counted, 1,850 items per second, about 40 seconds left"
pub(super) fn counted(status: &DiskScanStatus, region: &Region) -> String {
    let p = &status.progress;
    let mut text = format!("{}, {}", count(p.items, "item", region), size(p.bytes, region));
    if let Some(total) = p.total_bytes {
        text += &format!(" of {}", size(total, region));
    }
    text += " counted";
    if status.state == ScanState::Running {
        if let Some(n) = status.items_per_second {
            text += &format!(", {} per second", count(n, "item", region));
        }
        if let Some(seconds) = status.eta_seconds {
            text += &format!(", about {} left", lasts(seconds));
        }
    }
    text
}

/// A title and what more there is to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Said {
    pub title: String,
    pub more: String,
}

fn said(title: impl Into<String>, more: impl Into<String>) -> Said {
    Said {
        title: title.into(),
        more: more.into(),
    }
}

/// How a scan ended that is not whole; `None` for the others.
pub(super) fn ended(status: &DiskScanStatus, region: &Region) -> Option<Said> {
    let name = &status.name;
    match &status.state {
        ScanState::Running | ScanState::Done => None,
        ScanState::Cancelled => {
            let far = match part(&status.progress) {
                Some(part) => format!("at {}\u{a0}%", region.number((part * 100.0).into(), 0)),
                None => format!("after {}", size(status.progress.bytes, region)),
            };
            let more = format!("You stopped the scan {far}. Folders that it didn't finish are marked as incomplete.");
            Some(said("This is only a part.", more))
        }
        ScanState::Failed { failure } => Some(match failure {
            ScanFailure::VolumeUnreachable { detail } => said(
                format!("The scan stopped: {detail}"),
                format!("{name} no longer answers. What was counted is kept, and folders that weren't finished are marked as incomplete."),
            ),
            ScanFailure::CannotStart { reason } => said(format!("Dyno can't scan {name}."), reason),
            ScanFailure::Internal { detail } => said("The scan stopped because of a fault in Dyno.", detail),
        }),
    }
}

/// What a map from another day says; `None` for one of today's run.
pub(super) fn saved(status: &DiskScanStatus, region: &Region) -> Option<String> {
    if status.origin == ScanOrigin::Live {
        return None;
    }
    let change = match status.changed_bytes {
        None => String::new(),
        Some(0) => " As much space was used when Dyno opened it as at the scan.".into(),
        Some(n) => {
            let more = if n > 0 { "more" } else { "less" };
            format!(
                " {} {more} was used when Dyno opened it than at the scan, all in all.",
                size(n.unsigned_abs(), region)
            )
        }
    };
    Some(format!("This map was saved.{change} Scan again to see what changed."))
}

/// Why a map isn't there the next time.
pub(super) fn not_saved(status: &DiskScanStatus) -> Option<&'static str> {
    status.not_saved.map(|why| match why {
        NotSaved::TooBig => "This map is too big to keep for the next time. You can raise the limit in Settings.",
        NotSaved::NoSpace => "This map isn't kept for the next time: too little space would be left on the disk.",
        NotSaved::Failed => "This map isn't kept for the next time: it could not be written. An earlier saved map is unchanged.",
    })
}

/// Why nothing was read of a folder, short for a line of a list and long for its tip.
pub(super) fn unreadable(why: Option<UnreadableReason>) -> (&'static str, &'static str) {
    match why {
        Some(UnreadableReason::NeedsFullDiskAccess) => (
            "Needs Full Disk Access",
            "macOS keeps this folder private. Allow Dyno in Full Disk Access to count it.",
        ),
        Some(UnreadableReason::NeedsAdmin) => ("No permission", "Your account may not read this folder."),
        Some(UnreadableReason::Protected) => (
            "Protected by macOS",
            "macOS lets no program read this folder, not even with Full Disk Access.",
        ),
        Some(UnreadableReason::NotAnswering) => ("Not answering", "The folder didn't answer in time. Read it again later."),
        Some(UnreadableReason::Other) | None => ("Could not be read", "The system could not read this folder."),
    }
}

/// A word beside a name that is not what it seems; `None` for the others.
pub(super) fn tag(node: &DiskNode) -> Option<&'static str> {
    match node.kind {
        NodeKind::Unreadable => Some(unreadable(node.unreadable_reason).0),
        NodeKind::MountPoint => Some("Another volume"),
        NodeKind::Folder | NodeKind::File => (!node.complete).then_some("Incomplete"),
    }
}

/// The line for a part of the rings: "films: 3.9 GB, 90 % of Work, 2 items, incomplete".
pub(super) fn part_line(part: &Part, inside: &str, region: &Region) -> String {
    let mut text = format!(
        "{}: {}, {} of {inside}",
        part.name,
        size(part.bytes, region),
        share(part.bytes, part.of, region)
    );
    if let Some(items) = part.items {
        text += &format!(", {}", count(items, "item", region));
    }
    if !part.complete {
        text += ", incomplete";
    }
    text
}

/// What the word beside the name means.
pub(super) fn tag_tip(node: &DiskNode) -> Option<&'static str> {
    match node.kind {
        NodeKind::Unreadable => Some(unreadable(node.unreadable_reason).1),
        NodeKind::MountPoint => Some("Another volume begins here. It isn't counted in this one."),
        NodeKind::Folder | NodeKind::File => (!node.complete).then_some("A part of it was not read, so it can be larger."),
    }
}

/// "1,204 items, newest change 12 June 2026"
pub(super) fn folder_line(folder: &DiskNode, zone: &TimeZone, region: &Region) -> String {
    let mut text = count(folder.items, "item", region);
    if folder.newest_change.0 > 0 {
        text += &format!(", newest change {}", day(folder.newest_change, zone, region));
    }
    if !folder.complete {
        text += ". A part of this folder was not read.";
    }
    text
}

/// How many folders could not be read, and the first of them.
pub(super) fn could_not_read(status: &DiskScanStatus, region: &Region) -> Said {
    let more = "Their sizes are missing here.";
    said(
        format!("{} could not be read.", count(status.progress.unreadable, "folder", region)),
        match status.unreadable_first.as_slice() {
            [] => more.into(),
            first => format!("{more} {}", first.join(", ")),
        },
    )
}

/// What a volume is full of. All numbers are the volume's and the scan's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Space {
    pub capacity: u64,
    pub used: Option<u64>,
    pub free: Option<u64>,
    pub counted: u64,
    pub pending: u64,
    /// What `pending` is called: nobody can count what a server has beside the share.
    pub rest: &'static str,
    pub hidden: u64,
    /// More was counted than is used: files that share their space are counted each.
    pub over: bool,
}

pub(super) fn space(volume: Option<&Volume>, status: Option<&DiskScanStatus>) -> Option<Space> {
    let volume = volume?;
    let capacity = volume.capacity.filter(|c| *c > 0)?;
    let used = volume.used();
    let counted = status.map_or(0, |s| s.progress.bytes);
    let done = status.is_some_and(|s| s.state == ScanState::Done);
    let left = used.map_or(0, |u| u.saturating_sub(counted));
    Some(Space {
        capacity,
        used,
        free: volume.free,
        counted,
        pending: if done && volume.whole_volume { 0 } else { left },
        rest: match (volume.whole_volume, done) {
            (true, _) => PENDING,
            (false, true) => OTHER,
            (false, false) => PENDING_OR_OTHER,
        },
        hidden: status.and_then(|s| s.hidden_bytes).unwrap_or(0),
        over: used.is_some_and(|u| counted > u),
    })
}

/// How full a volume is. `when` says from when that is: "Now", "Last known at 09:21". `None`: it isn't among the volumes that the agent sees.
pub(super) fn full(volume: Option<&Volume>, when: &str, zone: &TimeZone, region: &Region) -> String {
    let Some(volume) = volume else {
        return "It is not known how full this volume is: it isn't connected, or Dyno could not read the volumes.".into();
    };
    if !volume.reachable {
        return free(volume, zone, region);
    }
    if volume.capacity.is_none() && volume.free.is_none() {
        return free(volume, zone, region);
    }
    let server = if volume.whole_volume { "" } else { " on the server's volume" };
    let used = match (volume.used(), volume.capacity) {
        (Some(used), Some(capacity)) => format!("{} used of {}, ", size(used, region), size(capacity, region)),
        (None, Some(capacity)) => format!("{} in total, ", size(capacity, region)),
        (_, None) => String::new(),
    };
    // The agent has not read it for a while, and says since when.
    let when = if volume.freshness == Freshness::Fresh { when } else { "Last known" };
    format!("{when}{server}: {used}{}", free(volume, zone, region))
}

/// From when the numbers of the map are. They are not those of now.
pub(super) fn from_when(status: &DiskScanStatus, now: Timestamp, zone: &TimeZone, region: &Region) -> String {
    match (&status.state, status.scanned_at) {
        (ScanState::Running, _) => "The scan so far:".into(),
        (_, Some(at)) => format!("At the time of the scan, {}:", ago(at, now, zone, region)),
        (_, None) => "At the time of the scan:".into(),
    }
}

/// Why a volume can't be scanned now, and what to do.
pub(super) fn no_answer(volume: &Volume) -> Option<String> {
    let when = match volume.location {
        VolumeLocation::Network { .. } => "the server is back",
        VolumeLocation::Internal | VolumeLocation::External { .. } => "it is connected again",
    };
    (!volume.reachable).then(|| format!("{} is not answering. Try again when {when}.", volume.name))
}

/// "3 of 1,204 rows": how many the table shows of those in the folder.
pub(super) fn rows(shown: u64, all: u64, region: &Region) -> String {
    let all_of_them = count(all, "row", region);
    if shown == all {
        all_of_them
    } else {
        format!("{} of {all_of_them}", region.number(shown as f64, 0))
    }
}

/// A search found nothing. `read` of `all` rows were looked at.
pub(super) fn not_found(read: u64, all: u64, region: &Region) -> Said {
    if read < all {
        let looked = format!(
            "Dyno looked at the {} largest of {}.",
            region.number(read as f64, 0),
            count(all, "row", region)
        );
        said("Not found so far", format!("{looked} Show more to look further."))
    } else {
        said("Nothing here has that name", "The search looks in this folder only.")
    }
}

/// How the button is called that shows a file in the system's own window.
pub(super) const REVEAL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else if cfg!(windows) {
    "Show in Explorer"
} else {
    "Show in folder"
};

/// Above a map that may not be what the agent knows now.
pub(super) fn stale(stale: &Stale, zone: &TimeZone, region: &Region) -> Said {
    let when = stale
        .at
        .map(|at| format!(" This is from {}.", region.date_time(zone.to_datetime(at))));
    said("Not up to date.", format!("{}{}", stale.why, when.unwrap_or_default()))
}

/// The text in the place of the map; `None` when a map or its rows stand there.
pub(super) fn instead(main: &Main, name: Option<&str>) -> Option<Said> {
    let name = name.unwrap_or("a volume");
    Some(match main {
        Main::Waiting | Main::Folder(_) => return None,
        Main::Unknown(why) => said("The disk map could not be read", why.clone()),
        Main::NotScanned => said(
            format!("See what fills {name}"),
            "Dyno reads the folders once, in the background, and shows where the space went. It never changes or deletes anything.",
        ),
        Main::NoAccess(status) => said(
            format!("Dyno can't read {}", status.name),
            "macOS keeps most folders private until you allow it. Open System Settings, Privacy & Security, Full Disk Access, \
            turn on Dyno, and come back here to read them again.",
        ),
        Main::Empty => said("This folder is empty", "There is nothing in it that Dyno could count."),
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, failed, inside, node, outside, scan, volume};
    use super::*;
    use dyno_core::time::{HOUR, MINUTE, SECOND};

    /// The region puts a space that doesn't break before a unit.
    fn plain(text: &str) -> String {
        text.replace('\u{a0}', " ")
    }

    #[test]
    fn a_folder_that_was_not_read_says_why_and_what_to_do() {
        use UnreadableReason as R;
        let short = [
            (
                Some(R::NeedsFullDiskAccess),
                "Needs Full Disk Access",
                "Allow Dyno in Full Disk Access",
            ),
            (Some(R::NeedsAdmin), "No permission", "Your account may not read this folder."),
            (Some(R::Protected), "Protected by macOS", "not even with Full Disk Access"),
            (Some(R::NotAnswering), "Not answering", "Read it again later."),
            (Some(R::Other), "Could not be read", "The system could not read this folder."),
            (None, "Could not be read", "The system could not read this folder."),
        ];
        for (why, line, tip) in short {
            let says = unreadable(why);
            assert!(says.0 == line && says.1.contains(tip), "{why:?}: {says:?}");
        }
    }

    #[test]
    fn sizes_counts_and_shares_are_written_for_a_person() {
        let r = &british();
        let all = [size(1_234_000_000, r), count(1, "item", r), count(1204, "item", r)];
        assert_eq!(all.map(|t| plain(&t)), ["1.23 GB", "1 item", "1,204 items"]);
        let shares = [(0, 0), (0, 9), (1, 1000), (1, 3), (9, 9), (12, 9)].map(|(part, whole)| plain(&share(part, whole, r)));
        assert_eq!(shares, ["0 %", "0 %", "< 1 %", "33 %", "100 %", "100 %"]);
        let times = [0, 1, 59, 61, 3540, 3600, 3700, 7260].map(lasts);
        let words = [
            "0 seconds",
            "1 second",
            "59 seconds",
            "2 minutes",
            "59 minutes",
            "1 hour",
            "1 hour 2 minutes",
            "2 hours 1 minute",
        ];
        assert_eq!(times, words);
    }

    #[test]
    fn how_long_ago_is_said_in_words_and_later_as_a_day() {
        let now = Timestamp(100 * DAY);
        let said = [-HOUR, 0, 59 * SECOND, MINUTE, 90 * MINUTE, 47 * HOUR, 6 * DAY, 7 * DAY]
            .map(|past| ago(Timestamp(now.0 - past), now, &TimeZone::UTC, &british()));
        let words = [
            "just now",
            "just now",
            "just now",
            "1 minute ago",
            "1 hour ago",
            "1 day ago",
            "6 days ago",
            "on 4 Apr 1970",
        ];
        assert_eq!(said, words);
    }

    #[test]
    fn a_volume_says_what_it_is_and_from_when_its_space_is() {
        let r = &british();
        let share = || {
            let mut share = volume(
                "Films",
                VolumeLocation::Network {
                    protocol: NetworkProtocol::Smb,
                    host: "nas.example".into(),
                },
            );
            (share.whole_volume, share.free) = (false, Some(5_000_000));
            share
        };
        assert_eq!([about(&inside()), about(&share())], ["APFS, internal", "SMB, on nas.example"]);
        let at = Some(14 * HOUR + 5 * MINUTE);
        let of = |change: fn(&mut Volume)| {
            let mut volume = share();
            change(&mut volume);
            plain(&free(&volume, &TimeZone::UTC, r))
        };
        assert_eq!(of(|_| {}), "5 MB free on the server");
        assert_eq!(of(|v| v.free = None), "Free space not reported");
        assert_eq!(of(|v| v.reachable = false), "Not answering");
        let mut late = share();
        (late.measured_at, late.freshness) = (at, Freshness::Late);
        assert_eq!(plain(&free(&late, &TimeZone::UTC, r)), "5 MB free on the server, as of 14:05");
        late.reachable = false;
        assert_eq!(free(&late, &TimeZone::UTC, r), "Not answering since 14:05");
    }

    #[test]
    fn a_scan_says_how_far_it_is_and_how_it_ended() {
        let r = &british();
        let mut runs = scan(1, 1, Some(inside()), ScanState::Running);
        assert_eq!(plain(&counted(&runs, r)), "14 items, 7.31 KB of 8 KB counted");
        (runs.items_per_second, runs.eta_seconds) = (Some(1850), Some(40));
        let whole = "14 items, 7.31 KB of 8 KB counted, 1,850 items per second, about 40 seconds left";
        assert_eq!(plain(&counted(&runs, r)), whole);
        runs.progress.total_bytes = None;
        assert_eq!((part(&runs.progress), ended(&runs, r)), (None, None));
        for (state, title, more) in [
            (ScanState::Cancelled, "This is only a part.", "You stopped the scan at 91 %."),
            (failed(), "The scan stopped because of a fault in Dyno.", "x"),
            (
                ScanState::Failed {
                    failure: ScanFailure::VolumeUnreachable { detail: "gone".into() },
                },
                "The scan stopped: gone",
                "Studio no longer answers.",
            ),
            (
                ScanState::Failed {
                    failure: ScanFailure::CannotStart {
                        reason: "It is asleep.".into(),
                    },
                },
                "Dyno can't scan Studio.",
                "It is asleep.",
            ),
        ] {
            let said = ended(&scan(1, 1, Some(inside()), state), r).unwrap();
            assert_eq!(said.title, title);
            assert!(plain(&said.more).starts_with(more), "{}", said.more);
        }
    }

    #[test]
    fn a_saved_map_says_what_changed_since() {
        let r = &british();
        let mut map = scan(1, 1, Some(inside()), ScanState::Done);
        assert_eq!((saved(&map, r), not_saved(&map)), (None, None));
        map.origin = ScanOrigin::Saved { saved_at: Timestamp(0) };
        for (changed, says) in [
            (None, "This map was saved. Scan again"),
            (
                Some(0),
                "This map was saved. As much space was used when Dyno opened it as at the scan.",
            ),
            (
                Some(2_000),
                "This map was saved. 2 KB more was used when Dyno opened it than at the scan",
            ),
            (
                Some(-2_000),
                "This map was saved. 2 KB less was used when Dyno opened it than at the scan",
            ),
        ] {
            map.changed_bytes = changed;
            let text = plain(&saved(&map, r).unwrap());
            assert!(text.starts_with(says), "{text}");
        }
        for why in [NotSaved::TooBig, NotSaved::NoSpace, NotSaved::Failed] {
            map.not_saved = Some(why);
            assert!(not_saved(&map).unwrap().contains("next time"));
        }
    }

    #[test]
    fn the_space_of_a_volume_adds_up() {
        let of = |state, change: fn(&mut DiskScanStatus)| {
            let mut status = scan(1, 1, Some(inside()), state);
            change(&mut status);
            space(status.volume.as_ref(), Some(&status)).unwrap()
        };
        let runs = of(ScanState::Running, |_| {});
        assert_eq!((runs.used, runs.counted, runs.pending, runs.hidden), (Some(8000), 7312, 688, 0));
        assert_eq!(runs.rest, "Not counted yet");
        let done = of(ScanState::Done, |s| s.hidden_bytes = Some(688));
        assert_eq!((done.pending, done.hidden, done.over), (0, 688, false));
        assert!(of(ScanState::Done, |s| s.progress.bytes = 8001).over);
        // Of a share the rest is the server's, and never hidden space.
        let mut server = inside();
        server.whole_volume = false;
        for (state, rest) in [
            (ScanState::Done, "Other data on the server"),
            (ScanState::Running, "Not counted yet or other data on the server"),
            (ScanState::Cancelled, "Not counted yet or other data on the server"),
        ] {
            let map = scan(1, 1, Some(server.clone()), state);
            let space = space(Some(&server), Some(&map)).unwrap();
            assert_eq!((space.pending, space.rest), (688, rest));
        }
        assert_eq!(space(Some(&inside()), None).unwrap().pending, 8000);
        server.capacity = None;
        assert_eq!((space(Some(&server), None), space(None, None)), (None, None));
    }

    /// The map is from then, and how full the volume is from now: the two are never mixed without a word.
    #[test]
    fn the_space_of_now_and_that_of_the_scan_are_told_apart() {
        let r = &british();
        let full = |v: Option<&Volume>| super::full(v, "Now", &TimeZone::UTC, r).replace('\u{a0}', " ");
        let mut volume = inside();
        let old = super::full(Some(&volume), "Last known at 09:21", &TimeZone::UTC, r).replace('\u{a0}', " ");
        assert_eq!(old, "Last known at 09:21: 8 KB used of 20 KB, 12 KB free");
        assert_eq!(full(Some(&volume)), "Now: 8 KB used of 20 KB, 12 KB free");
        (volume.whole_volume, volume.reachable, volume.measured_at) = (false, false, Some(14 * HOUR));
        assert_eq!(full(Some(&volume)), "Not answering since 14:00");
        volume.reachable = true;
        assert_eq!(
            full(Some(&volume)),
            "Now on the server's volume: 8 KB used of 20 KB, 12 KB free on the server"
        );
        volume.freshness = Freshness::Late;
        assert_eq!(
            full(Some(&volume)),
            "Last known on the server's volume: 8 KB used of 20 KB, 12 KB free on the server, as of 14:00"
        );
        (volume.capacity, volume.free, volume.freshness) = (None, None, Freshness::Fresh);
        assert_eq!(full(Some(&volume)), "Free space not reported");
        assert!(full(None).starts_with("It is not known"));

        let now = Timestamp(10 * DAY);
        let when = |state| from_when(&scan(1, 1, Some(inside()), state), now, &TimeZone::UTC, r);
        assert_eq!(when(ScanState::Done), "At the time of the scan, 5 days ago:");
        assert_eq!(when(ScanState::Cancelled), "At the time of the scan:");
        assert_eq!(when(ScanState::Running), "The scan so far:");
    }

    #[test]
    fn a_search_says_how_far_it_looked() {
        let r = &british();
        let rows = |shown, all| super::rows(shown, all, r).replace('\u{a0}', " ");
        assert_eq!(rows(3, 3000), "3 of 3,000 rows");
        assert_eq!((rows(1, 1), rows(0, 1)), ("1 row".into(), "0 of 1 row".into()));
        assert_eq!(not_found(9, 9, r).title, "Nothing here has that name");
        let far = not_found(256, 3000, r);
        assert_eq!(far.title, "Not found so far");
        assert_eq!(
            far.more.replace('\u{a0}', " "),
            "Dyno looked at the 256 largest of 3,000 rows. Show more to look further."
        );
    }

    #[test]
    fn a_volume_that_does_not_answer_says_what_to_do() {
        assert_eq!(no_answer(&inside()), None);
        let mut away = outside();
        away.reachable = false;
        assert_eq!(
            no_answer(&away).unwrap(),
            "Archive is not answering. Try again when it is connected again."
        );
        away.location = VolumeLocation::Network {
            protocol: NetworkProtocol::Smb,
            host: "nas.local".into(),
        };
        assert_eq!(
            no_answer(&away).unwrap(),
            "Archive is not answering. Try again when the server is back."
        );
    }

    #[test]
    fn what_could_not_be_read_has_a_word_and_no_size() {
        let r = &british();
        let mut one = node(1, "x", NodeKind::Unreadable, 0);
        one.unreadable_reason = Some(UnreadableReason::NeedsFullDiskAccess);
        assert_eq!(tag(&one), Some("Needs Full Disk Access"));
        assert!(tag_tip(&one).is_some_and(|tip| tip.contains("Allow Dyno")));
        (one.kind, one.unreadable_reason) = (NodeKind::MountPoint, None);
        assert_eq!(tag(&one), Some("Another volume"));
        (one.kind, one.complete, one.bytes) = (NodeKind::Folder, false, 7);
        assert_eq!(tag(&one), Some("Incomplete"));
        assert_eq!(
            folder_line(&one, &TimeZone::UTC, r).replace('\u{a0}', " "),
            "1 item, newest change 1 Jan 1970. A part of this folder was not read."
        );
        one.complete = true;
        assert_eq!((tag(&one), tag_tip(&one)), (None, None));
    }

    #[test]
    fn the_line_under_the_title_says_from_when_the_map_is() {
        let r = &british();
        let now = Timestamp(5 * DAY + 2 * HOUR);
        let line = |status: &DiskScanStatus| subtitle(Some(status), status.volume.as_ref(), false, now, &TimeZone::UTC, r);
        assert_eq!(
            line(&scan(1, 1, Some(inside()), ScanState::Done)),
            "Studio (APFS, internal), scanned 2 hours ago"
        );
        assert_eq!(line(&scan(1, 1, None, ScanState::Running)), "up (folder), being scanned");
        assert_eq!(
            line(&scan(1, 1, None, ScanState::Cancelled)),
            "up (folder), partial scan, stopped by you"
        );
        assert!(subtitle(None, None, false, now, &TimeZone::UTC, r).starts_with("What takes"));
    }
}
