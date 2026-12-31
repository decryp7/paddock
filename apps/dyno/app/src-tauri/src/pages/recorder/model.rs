//! What a capture says: its lines, its busiest second and the readings of one moment.

use crate::pages::words::{count, memory, percent, rate, NOTHING};
use dyno_core::recorder::{RecorderSample, RecorderSnapshotInfo, RESOLUTION_MS};
use dyno_core::time::Timestamp;
use gpui::chart::{Line, Reading, Style};
use gpui::number::{Region, Thousand};
use jiff::tz::TimeZone;

/// The charts, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Of {
    Processor,
    Memory,
    Disk,
    Network,
    Cores,
}

pub(super) const CHARTS: [(Of, &str); 5] = [
    (Of::Processor, "Processor"),
    (Of::Memory, "Memory"),
    (Of::Disk, "Disk"),
    (Of::Network, "Network"),
    (Of::Cores, "Each core"),
];

/// So many missing readings are a gap. The recorder slows down on battery and under load, so their usual distance counts.
const MISSING: i64 = 3;

fn usual_distance(samples: &[RecorderSample]) -> i64 {
    let mut apart: Vec<i64> = samples.windows(2).map(|two| two[1].at.since(two[0].at)).collect();
    apart.sort_unstable();
    apart.get(apart.len() / 2).copied().unwrap_or(0).max(RESOLUTION_MS)
}

/// The lines of a chart. Two in one chart are told apart by their dashes, too.
pub(super) fn lines(of: Of, samples: &[RecorderSample]) -> Vec<Line> {
    let gap = usual_distance(samples) * MISSING;
    let line = |name: &str, value: &dyn Fn(&RecorderSample) -> Option<f64>| {
        let readings = samples.iter().map(|s| Reading::new(s.at.millis(), value(s)));
        Line::new(name.to_owned(), readings.collect()).gap_after(gap)
    };
    match of {
        Of::Processor => vec![line("Processor", &|s| Some(s.cpu_total.into())).style(Style::Area)],
        Of::Memory => vec![line("In use", &|s| Some(s.memory_used as f64)).style(Style::Area)],
        Of::Disk => vec![
            line("Read", &|s| Some(s.disk_read_bps)),
            line("Written", &|s| Some(s.disk_write_bps)).style(Style::Dashed),
        ],
        Of::Network => vec![
            line("Received", &|s| Some(s.net_rx_bps)),
            line("Sent", &|s| Some(s.net_tx_bps)).style(Style::Dashed),
        ],
        Of::Cores => {
            let cores = samples.iter().map(|s| s.cpu_cores.len()).max().unwrap_or(0);
            (0..cores)
                .map(|n| line(&format!("Core {}", n + 1), &|s| s.cpu_cores.get(n).map(|v| f64::from(*v))))
                .collect()
        }
    }
}

/// The readings of one moment, for the head of a chart.
pub(super) fn read(of: Of, s: &RecorderSample, region: &Region) -> String {
    match of {
        Of::Processor => percent(s.cpu_total.into(), region),
        Of::Memory => format!("{} of {}", memory(s.memory_used, region), memory(s.memory_total, region)),
        Of::Disk => format!("read {}, written {}", rate(s.disk_read_bps, region), rate(s.disk_write_bps, region)),
        Of::Network => format!("received {}, sent {}", rate(s.net_rx_bps, region), rate(s.net_tx_bps, region)),
        Of::Cores => {
            let busiest = s.cpu_cores.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1));
            busiest.map_or_else(
                || NOTHING.into(),
                |(n, v)| format!("busiest: core {} with {}", n + 1, percent(v.into(), region)),
            )
        }
    }
}

/// The time of the busiest second, the first one when there are several.
pub(super) fn peak(samples: &[RecorderSample]) -> Option<i64> {
    let busier = |a: &'_ RecorderSample, b: &'_ RecorderSample| b.cpu_total > a.cpu_total;
    let first = samples.iter().reduce(|best, s| if busier(best, s) { s } else { best })?;
    Some(first.at.millis())
}

/// The sample of a chosen time.
pub(super) fn sample(samples: &[RecorderSample], at: i64) -> Option<&RecorderSample> {
    samples.iter().min_by_key(|s| s.at.millis().abs_diff(at))
}

/// The chosen time, moved to the nearest sample that is seen when the person shows another part. `None`: it can stay.
pub(super) fn moved(samples: &[RecorderSample], at: i64, seen: (f64, f64)) -> Option<i64> {
    let sees = |at: i64| (seen.0..=seen.1).contains(&(at as f64));
    if sees(at) {
        return None;
    }
    let inside = samples.iter().map(|s| s.at.millis()).filter(|at| sees(*at));
    inside.min_by_key(|other| other.abs_diff(at))
}

/// "14:05:12", in the zone of this computer.
pub(super) fn clock(at: Timestamp, zone: &TimeZone, region: &Region) -> String {
    // conformance: dropped-error — a time that no calendar holds has no clock
    let when = jiff::Timestamp::from_millisecond(at.millis()).ok();
    when.map_or_else(
        || NOTHING.into(),
        |when| region.time_with_seconds(when.to_zoned(zone.clone()).time()),
    )
}

/// How big a saved capture is.
pub(super) fn size(info: &RecorderSnapshotInfo, region: &Region) -> String {
    let readings = count(info.samples.into(), "reading", "readings", region);
    format!("{readings}, {}", region.size(info.bytes.into(), Thousand::Storage))
}

/// The capture to show: the one that the person chose while it is there, and else the newest.
pub(super) fn shown(list: &[RecorderSnapshotInfo], chosen: Option<u64>) -> Option<u64> {
    let there = chosen.filter(|id| list.iter().any(|info| info.id == *id));
    there.or_else(|| list.iter().max_by_key(|info| (info.at, info.id)).map(|info| info.id))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{sample_at, second};
    use super::*;
    use dyno_core::recorder::CaptureReason;

    fn british() -> Region {
        Region::new("en-GB").unwrap()
    }

    fn plain(text: &str) -> String {
        text.replace(['\u{a0}', '\u{202f}'], " ")
    }

    #[test]
    fn the_moment_begins_at_the_first_peak() {
        let samples = [sample_at(0, 10.0), sample_at(1, 90.0), sample_at(2, 90.0), sample_at(3, 20.0)];
        assert_eq!(peak(&samples), Some(second(1)));
        assert_eq!(peak(&samples[..1]), Some(second(0)));
        assert_eq!(peak(&[]), None);
        assert_eq!(sample(&samples, second(2) + 400).map(|s| s.at.millis()), Some(second(2)));
        assert!(sample(&[], 0).is_none());
    }

    #[test]
    fn the_moment_stays_inside_the_part() {
        let samples: Vec<_> = (0..10).map(|n| sample_at(n, 10.0)).collect();
        let part = |from: i64, to: i64| (second(from) as f64, second(to) as f64);
        assert_eq!(moved(&samples, second(5), part(3, 7)), None);
        assert_eq!(moved(&samples, second(1), part(3, 7)), Some(second(3)));
        assert_eq!(moved(&samples, second(9), part(3, 7)), Some(second(7)));
        // Between two samples nothing is there to move to.
        assert_eq!(moved(&samples, second(1), (second(3) as f64 + 1.0, second(4) as f64 - 1.0)), None);
    }

    #[test]
    fn a_moment_is_read_with_its_units() {
        let mut s = sample_at(0, 42.5);
        s.cpu_cores = vec![10.0, 75.0];
        let says = |of| plain(&read(of, &s, &british()));
        assert_eq!(
            CHARTS.map(|(of, _)| says(of)),
            [
                "42 %",
                "8 GB of 16 GB",
                "read 1 MB/s, written 2 MB/s",
                "received 3 KB/s, sent 4 KB/s",
                "busiest: core 2 with 75 %"
            ]
        );
        s.cpu_cores.clear();
        assert_eq!(read(Of::Cores, &s, &british()), NOTHING);
    }

    /// A core that one reading lacks is a gap there, not a zero, and time in which nothing was recorded has no line through it.
    #[test]
    fn what_was_not_recorded_is_a_gap() {
        let mut samples: Vec<_> = [0, 1, 2, 3, 60].map(|n| sample_at(n, 10.0)).into();
        samples[1].cpu_cores.truncate(1);
        let cores = lines(Of::Cores, &samples);
        assert_eq!(cores.len(), 2);
        assert_eq!(cores[1].nearest(second(1)).unwrap().value, None);
        let axis = gpui::chart::Axis::new(second(0), second(60));
        assert_eq!(lines(Of::Processor, &samples)[0].parts(&axis, 600.0).len(), 2);
        assert_eq!(lines(Of::Disk, &samples).len(), 2);
        assert!(lines(Of::Cores, &[]).is_empty());
    }

    #[test]
    fn the_newest_capture_is_shown_until_another_is_chosen() {
        let info = |id: u64, at: i64| RecorderSnapshotInfo {
            id,
            at: Timestamp(at),
            reason: CaptureReason::Manual,
            bytes: 2_000,
            samples: 600,
        };
        let list = [info(1, 10), info(3, 30), info(2, 20)];
        assert_eq!(shown(&list, None), Some(3));
        assert_eq!(shown(&list, Some(2)), Some(2));
        assert_eq!(shown(&list, Some(9)), Some(3), "it is gone");
        assert_eq!(shown(&[], Some(2)), None);
        assert_eq!(plain(&size(&list[0], &british())), "600 readings, 2 KB");
        assert_eq!(clock(Timestamp(3_723_000), &TimeZone::UTC, &british()), "01:02:03");
    }
}
