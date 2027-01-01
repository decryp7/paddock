//! What the popup's widgets say. Pure: the time and the region are arguments.

use crate::pages::parts::Tone;
use crate::pages::words;
use dyno_core::disk::volume::Freshness;
use dyno_core::time::Timestamp;
use dyno_core::widgets::dashboard::ValueTone;
use dyno_core::widgets::popover_values::{CounterRow, Level, PopoverValue, VolumeRow};
use dyno_core::widgets::{PopoverCatalogue, PopoverWidget};
use gpui::number::{Region, Thousand};
use jiff::tz::TimeZone;
use paddock_widgets::{Catalogue, Progress, Widget};

/// What stands where a value could not be read.
pub(super) const UNAVAILABLE: &str = "Unavailable";

/// The name of a widget.
pub(super) fn title(widget: &PopoverWidget) -> String {
    let kind = widget.kind();
    let info = PopoverCatalogue::kinds().iter().find(|k| k.kind == kind);
    info.map(|k| k.title.to_owned()).unwrap_or_default()
}

/// How many there are, or how far back it looks: "2 active", "3 volumes", "last 7 days".
pub(super) fn beside(value: &PopoverValue, region: &Region) -> Option<String> {
    let all = |rows: usize, more: u32| rows as u64 + u64::from(more);
    let n = |n: u64| region.number(n as f64, 0);
    match value {
        PopoverValue::ActiveAlarms { rows, more, not_read } => {
            let at_least = if not_read.is_empty() { "" } else { "at least " };
            Some(format!("{at_least}{} active", n(all(rows.len(), *more))))
        }
        PopoverValue::DiskSpace { rows, more } => Some(words::count(all(rows.len(), *more), "volume", "volumes", region)),
        PopoverValue::PinnedCounters { rows, more } => Some(format!("{} pinned", n(all(rows.len(), *more)))),
        PopoverValue::LastIssue(issue) => Some(format!("last {} days", issue.days)),
        PopoverValue::CpuMemory { .. } | PopoverValue::Network { .. } | PopoverValue::TopApps { .. } => None,
    }
}

/// From when an old value is.
pub(super) fn updated(at: i64, now: Timestamp) -> String {
    format!("Updated {}", words::ago(Timestamp(at), now))
}

pub(super) fn level(level: Level) -> (Tone, &'static str) {
    match level {
        Level::Info => (Tone::Info, "Info"),
        Level::Warning => (Tone::Warning, "Warning"),
        Level::Critical => (Tone::Danger, "Critical"),
    }
}

/// The words below a list that was cut.
pub(super) fn cut(value: &PopoverValue, region: &Region) -> Option<String> {
    let n = |n: u64| region.number(n as f64, 0);
    match value {
        PopoverValue::ActiveAlarms {
            rows, more: more @ 1.., ..
        } => {
            let shown = rows.len() as u64;
            Some(format!("Showing the {} most severe of {}.", n(shown), n(shown + u64::from(*more))))
        }
        PopoverValue::DiskSpace { rows, more: more @ 1.. } => {
            let shown = rows.len() as u64;
            Some(format!(
                "Showing the first {} of {} volumes.",
                n(shown),
                n(shown + u64::from(*more))
            ))
        }
        _ => None,
    }
}

/// Whether the figures of a volume are too old to stand beside those of now.
pub(super) fn is_grey(volume: &VolumeRow) -> bool {
    !volume.reachable || volume.freshness == Freshness::Stale
}

/// "416 GB free of 995 GB", and from when that is when it isn't new.
pub(super) fn space(volume: &VolumeRow, now: Timestamp, zone: &TimeZone, region: &Region) -> String {
    let at = volume.measured_at.map(|at| words::moment(Timestamp(at), now, zone, region));
    if !volume.reachable {
        return at.map_or_else(|| "Not answering".into(), |at| format!("Not answering since {at}"));
    }
    let size = |bytes| region.size(bytes, Thousand::Storage);
    let free = match (volume.free_bytes, volume.total_bytes) {
        (Some(free), Some(total)) => format!("{} free of {}", size(free), size(total)),
        (Some(free), None) => format!("{} free", size(free)),
        (None, _) => UNAVAILABLE.into(),
    };
    match at.filter(|_| volume.freshness != Freshness::Fresh) {
        Some(at) => format!("{free}, as of {at}"),
        None => free,
    }
}

/// A volume that has little space left, in a word. Of old figures nothing is said about now.
pub(super) fn short_of_space(volume: &VolumeRow) -> Option<(Tone, &'static str)> {
    match volume.tone {
        _ if is_grey(volume) => None,
        ValueTone::Ok => None,
        ValueTone::Warn => Some((Tone::Warning, "Low")),
        ValueTone::Bad => Some((Tone::Danger, "Full")),
    }
}

/// How high a load is, in a word: the colour never says it alone.
pub(super) fn load(tone: ValueTone) -> Option<(Tone, &'static str)> {
    match tone {
        ValueTone::Ok => None,
        ValueTone::Warn => Some((Tone::Warning, "High")),
        ValueTone::Bad => Some((Tone::Danger, "Very high")),
    }
}

/// "16.3 of 32 GB": the unit once when both have the same.
pub(super) fn in_use(used: u64, total: u64, region: &Region) -> String {
    let (used, total) = (words::memory(used, region), words::memory(total, region));
    let unit = |said: &str| said.rsplit_once('\u{a0}').map(|(_, unit)| unit.to_owned());
    match (unit(&used), unit(&total)) {
        (Some(one), Some(other)) if one == other => {
            let used = used.strip_suffix(one.as_str()).unwrap_or(&used).trim_end();
            format!("{used} of {total}")
        }
        _ => format!("{used} of {total}"),
    }
}

pub(super) fn counter(row: &CounterRow, region: &Region) -> Option<String> {
    row.value.map(|value| crate::pages::counters::value(value, row.unit, region))
}

/// How far a job behind a widget is.
pub(super) fn progress(progress: &Progress, region: &Region) -> String {
    match progress {
        Progress::Count { done, unit } => format!("{} {unit}", region.number(*done as f64, 0)),
        Progress::Fraction { done, total, unit } => {
            format!("{} of {} {unit}", region.number(*done as f64, 0), region.number(*total as f64, 0))
        }
        Progress::Unknown => "not known how far".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::time::HOUR;
    use dyno_core::widgets::popover_values::AlarmRow;

    const GB: u64 = 1_000_000_000;
    const NOW: Timestamp = Timestamp(15 * HOUR);

    fn british() -> Region {
        Region::new("en-GB").unwrap()
    }

    fn plain(text: &str) -> String {
        text.replace('\u{a0}', " ")
    }

    fn volume() -> VolumeRow {
        VolumeRow {
            id: "/".into(),
            name: "System".into(),
            used_percent: Some(58.0),
            free_bytes: Some(416 * GB),
            total_bytes: Some(995 * GB),
            tone: ValueTone::Bad,
            reachable: true,
            measured_at: Some(14 * HOUR),
            freshness: Freshness::Fresh,
        }
    }

    fn alarm() -> AlarmRow {
        AlarmRow {
            id: 1,
            title: "Hot".into(),
            level: Level::Info,
            since: 0,
            not_known_since: None,
            acknowledged: false,
        }
    }

    #[test]
    fn a_volume_says_what_is_known_of_it_and_from_when() {
        let says = |change: fn(&mut VolumeRow)| {
            let mut row = volume();
            change(&mut row);
            let word = short_of_space(&row).map_or("", |(_, word)| word);
            (plain(&space(&row, NOW, &TimeZone::UTC, &british())), word, is_grey(&row))
        };
        let is = |text: &str, word, grey| (text.to_string(), word, grey);
        assert_eq!(says(|_| {}), is("416 GB free of 995 GB", "Full", false));
        assert_eq!(
            says(|v| v.freshness = Freshness::Late),
            is("416 GB free of 995 GB, as of 14:00", "Full", false)
        );
        assert_eq!(
            says(|v| v.freshness = Freshness::Stale),
            is("416 GB free of 995 GB, as of 14:00", "", true)
        );
        assert_eq!(says(|v| v.reachable = false), is("Not answering since 14:00", "", true));
        assert_eq!(
            says(|v| (v.free_bytes, v.tone) = (None, ValueTone::Ok)),
            is("Unavailable", "", false)
        );
    }

    #[test]
    fn the_unit_stands_once_when_both_have_the_same() {
        const GIB: u64 = 1 << 30;
        let says = |used, total| plain(&in_use(used, total, &british()));
        assert_eq!(says(GIB * 163 / 10, 32 * GIB), "16.3 of 32 GB");
        assert_eq!(says(GIB / 2, 32 * GIB), "512 MB of 32 GB");
    }

    #[test]
    fn a_list_that_was_cut_says_so() {
        let of = |more| PopoverValue::DiskSpace {
            rows: vec![volume()],
            more,
        };
        assert_eq!(cut(&of(0), &british()), None);
        assert_eq!(cut(&of(4), &british()).unwrap(), "Showing the first 1 of 5 volumes.");
        assert_eq!(plain(&beside(&of(4), &british()).unwrap()), "5 volumes");
        assert_eq!(plain(&beside(&of(0), &british()).unwrap()), "1 volume");
        let alarms = PopoverValue::ActiveAlarms {
            rows: vec![alarm(); 200],
            more: 5,
            not_read: vec![],
        };
        assert_eq!(cut(&alarms, &british()).unwrap(), "Showing the 200 most severe of 205.");
    }

    #[test]
    fn beside_the_title_stands_how_many_there_are() {
        use dyno_core::widgets::popover_values::IssueValue;
        let says = |value: PopoverValue| beside(&value, &british()).map(|words| plain(&words));
        let alarms = |count: usize, more, not_read| {
            says(PopoverValue::ActiveAlarms {
                rows: vec![alarm(); count],
                more,
                not_read,
            })
        };
        assert_eq!(alarms(1, 2, vec![]).as_deref(), Some("3 active"));
        assert_eq!(alarms(1, 2, vec!["Damaged.".into()]).as_deref(), Some("at least 3 active"));
        let counters = PopoverValue::PinnedCounters { rows: vec![], more: 3 };
        assert_eq!(says(counters).as_deref(), Some("3 pinned"));
        let issue = IssueValue {
            title: "It hangs".into(),
            app: String::new(),
            kind: String::new(),
            level: Level::Info,
            at: 0,
            days: 14,
        };
        assert_eq!(says(PopoverValue::LastIssue(issue)).as_deref(), Some("last 14 days"));
        assert_eq!(says(PopoverValue::TopApps { rows: vec![] }), None);
    }

    #[test]
    fn an_old_value_carries_its_time() {
        assert_eq!(updated(14 * HOUR, NOW), "Updated 1 hour ago");
    }
}
