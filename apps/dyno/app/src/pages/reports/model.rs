//! What the page says about a week.

use crate::pages::lines::{file, marked, number, words, Line};
use crate::pages::parts::Tone;
use crate::pages::words::{count, day, forecast, memory, moment, percent, severity, signed};
use dyno_core::health::Severity;
use dyno_core::history::Consumer;
use dyno_core::issues::Counted;
use dyno_core::metrics::Reading;
use dyno_core::report::{ReportAlarm, ReportDisk, ScorePoint, WeekLoad, WeeklyReport};
use dyno_core::time::{Timestamp, DAY};
use gpui::chart::{Line as Drawn, Reading as Point, Style};
use gpui::field::Entry;
use gpui::number::{Region, Thousand};
use jiff::tz::TimeZone;

/// So many weeks can be chosen. The agent keeps 52, and older ones are rarely worth a click.
const WEEKS: u32 = 12;
/// The line of the scores has a gap where nobody asked for one for so long.
const GAP: i64 = 2 * DAY;

/// The weeks that can be chosen. Each one but the newest is named by the day on which it ends.
pub(super) fn weeks(now: Timestamp, zone: &TimeZone, region: &Region) -> Vec<Entry> {
    let label = |ago: u32| match ago {
        0 => "Last 7 days".to_owned(),
        ago => format!("Week ending {}", day(now.minus(i64::from(ago) * 7 * DAY), zone, region)),
    };
    (0..WEEKS)
        .map(|ago| Entry {
            value: ago.to_string(),
            label: label(ago).into(),
        })
        .collect()
}

/// "17 Dec 2026 to 24 Dec 2026".
pub(super) fn range(report: &WeeklyReport, zone: &TimeZone, region: &Region) -> String {
    format!("{} to {}", day(report.from, zone, region), day(report.to, zone, region))
}

/// A number with its name, and what else there is to say about it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Tile {
    pub name: &'static str,
    /// `None`: it isn't known, and the reason stands below.
    pub value: Option<String>,
    pub more: Option<String>,
}

pub(super) fn tiles(report: &WeeklyReport, region: &Region) -> [Tile; 5] {
    let whole = |n: u32| region.number(n.into(), 0);
    let of = |name, value: &Reading<String>, more: Option<String>| Tile {
        name,
        value: value.value().cloned(),
        more: value.unavailable_reason().map(str::to_owned).or(more),
    };
    let load = |says: fn(&WeekLoad) -> f32| report.load.clone().map(|l| percent(says(&l).into(), region));
    let peak = report.load.value().map(|l| format!("Peak {}", percent(l.peak_cpu.into(), region)));
    let seen = |name, seen: &Reading<Counted<u32>>| {
        let at_least = |c: Counted<u32>| format!("{}{}", if c.left_out.is_some() { "At least " } else { "" }, whole(c.seen));
        of(name, &seen.clone().map(at_least), seen.value().and_then(|c| c.left_out.clone()))
    };
    [
        of("Health score", &report.score.clone().map(whole), Some(change(&report.score_change))),
        of("Processor", &load(|l| l.avg_cpu), peak),
        of("Memory in use", &load(|l| l.avg_memory), Some("On average".into())),
        seen("App crashes", &report.crashes),
        seen("Alarms", &report.alarms),
    ]
}

fn change(change: &Reading<i32>) -> String {
    match change {
        Reading::Available(0) => "No change against the week before".into(),
        Reading::Available(change) => format!("{} against the week before", signed((*change).into())),
        Reading::Unavailable(why) => format!("The change is not known: {why}"),
    }
}

/// The score over the week. `None`: there are not two of them, and a line needs two.
pub(super) fn trend(scores: &[ScorePoint]) -> Option<Drawn> {
    let readings = scores.iter().map(|p| Point::new(p.at.millis(), f64::from(p.score)));
    (scores.len() > 1).then(|| Drawn::new("Health score", readings.collect()).gap_after(GAP).style(Style::Area))
}

pub(super) fn app(app: &Consumer, region: &Region) -> Line {
    vec![
        words(app.app.clone()),
        number(app.cpu_avg.into(), |cpu| percent(cpu, region)),
        number(app.memory_avg as f64, |_| memory(app.memory_avg, region)),
    ]
}

pub(super) fn disk(disk: &ReportDisk, region: &Region) -> Line {
    let size = |bytes| region.size(bytes, Thousand::Storage);
    vec![
        file(&disk.disk),
        number(disk.free as f64, |_| format!("{} of {}", size(disk.free), size(disk.total))),
        words(forecast(disk.forecast, region)),
    ]
}

pub(super) fn alarm(alarm: &ReportAlarm, now: Timestamp, zone: &TimeZone, region: &Region) -> Line {
    let tone = match alarm.severity {
        Severity::Info => Tone::Info,
        Severity::Warning => Tone::Warning,
        Severity::Critical => Tone::Danger,
    };
    let at = moment(alarm.at, now, zone, region);
    vec![
        number(alarm.at.millis() as f64, |_| at),
        marked(severity(alarm.severity), tone),
        words(alarm.title.clone()),
        words(alarm.detail.clone()),
    ]
}

/// Said in place of the alarms when nobody knows whether there were any.
pub(super) fn alarms_not_known(report: &WeeklyReport) -> Option<String> {
    let why = report.alarms.unavailable_reason()?;
    Some(format!("Whether there were alarms is not known. {why}"))
}

/// "20 of 35 alarms are listed, the newest first." `None`: all of them are.
pub(super) fn cut(report: &WeeklyReport, region: &Region) -> Option<String> {
    let (listed, seen) = (report.newest_alarms.len(), report.alarms.value()?.seen);
    let all = || count(seen.into(), "alarm", "alarms", region);
    (seen as usize > listed).then(|| format!("{listed} of {} are listed, the newest first.", all()))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use dyno_core::forecast::Forecast;

    fn british() -> Region {
        Region::new("en-GB").unwrap()
    }

    fn plain(text: &str) -> String {
        text.replace(['\u{a0}', '\u{202f}'], " ")
    }

    pub const NOW: Timestamp = Timestamp(1_700_000_000_000);

    /// A week with something in every part.
    pub fn report() -> WeeklyReport {
        WeeklyReport {
            from: NOW.minus(7 * DAY),
            to: NOW,
            score: Reading::Available(82),
            score_change: Reading::Available(3),
            load: Reading::Available(WeekLoad {
                avg_cpu: 12.4,
                peak_cpu: 96.0,
                avg_memory: 61.0,
            }),
            top_apps: vec![Consumer {
                app: "Studio".into(),
                cpu_avg: 7.5,
                memory_avg: 2 << 30,
            }],
            apps_left_out: Some("Only of the end.".into()),
            crashes: Reading::Available(Counted::all(1)),
            alarms: Reading::Available(Counted::all(25)),
            highlights: vec!["Studio was the busiest app.".into()],
            score_trend: vec![
                ScorePoint {
                    at: NOW.minus(DAY),
                    score: 79,
                },
                ScorePoint { at: NOW, score: 82 },
            ],
            disks: vec![ReportDisk {
                disk: "/Volumes/Archive".into(),
                total: 4_000_000_000_000,
                free: 640_000_000_000,
                forecast: Forecast::FullInDays(11.6),
            }],
            newest_alarms: vec![ReportAlarm {
                at: NOW,
                severity: Severity::Warning,
                title: "The processor is busy".into(),
                detail: "Above 90 % for 10 minutes".into(),
            }],
            hardware: vec!["The processor was slowed down for 4 minutes.".into()],
            nothing_to_report: false,
        }
    }

    #[test]
    fn a_week_is_named_by_the_day_on_which_it_ends() {
        let weeks = weeks(NOW, &TimeZone::UTC, &british());
        let labels: Vec<_> = weeks.iter().map(|w| w.label.to_string()).collect();
        assert_eq!(labels[..3], ["Last 7 days", "Week ending 7 Nov 2023", "Week ending 31 Oct 2023"]);
        assert_eq!((weeks.len(), &*weeks[11].value), (12, "11"));
        assert_eq!(range(&report(), &TimeZone::UTC, &british()), "7 Nov 2023 to 14 Nov 2023");
    }

    #[test]
    fn a_number_that_is_not_known_says_why_and_is_no_zero() {
        let says = |report: &WeeklyReport| {
            tiles(report, &british()).map(|t| {
                let value = t.value.unwrap_or_else(|| "?".into());
                plain(&format!("{}: {value}. {}", t.name, t.more.unwrap_or_default()))
            })
        };
        let mut week = report();
        assert_eq!(
            says(&week),
            [
                "Health score: 82. +3 against the week before",
                "Processor: 12 %. Peak 96 %",
                "Memory in use: 61 %. On average",
                "App crashes: 1. ",
                "Alarms: 25. "
            ]
        );
        week.score_change = Reading::Available(0);
        assert!(says(&week)[0].ends_with("No change against the week before"));
        week.score_change = Reading::unavailable("No score before.");
        assert!(says(&week)[0].ends_with("82. The change is not known: No score before."));
        week.score = Reading::unavailable("No score.");
        week.load = Reading::unavailable("No measurements.");
        week.crashes = Reading::unavailable("No log.");
        week.alarms = Reading::unavailable("Not kept so long.");
        assert_eq!(
            says(&week),
            [
                "Health score: ?. No score.",
                "Processor: ?. No measurements.",
                "Memory in use: ?. No measurements.",
                "App crashes: ?. No log.",
                "Alarms: ?. Not kept so long."
            ]
        );
        week.crashes = Reading::Available(Counted {
            seen: 2,
            left_out: Some("One log was not read.".into()),
        });
        assert_eq!(says(&week)[3], "App crashes: At least 2. One log was not read.");
    }

    #[test]
    fn the_rows_say_what_the_week_had() {
        let says = |line: Line| line.iter().map(|c| plain(c.says())).collect::<Vec<_>>().join(" | ");
        let week = report();
        assert_eq!(says(app(&week.top_apps[0], &british())), "Studio | 7.5 % | 2 GB");
        assert_eq!(
            says(disk(&week.disks[0], &british())),
            "/Volumes/Archive | 640 GB of 4 TB | Full in about 12 days"
        );
        assert_eq!(
            says(alarm(&week.newest_alarms[0], NOW, &TimeZone::UTC, &british())),
            "22:13 | Warning | The processor is busy | Above 90 % for 10 minutes"
        );
        assert_eq!(
            cut(&week, &british()).map(|c| plain(&c)).unwrap(),
            "1 of 25 alarms are listed, the newest first."
        );
        for alarms in [Reading::Available(Counted::all(1)), Reading::unavailable("No.")] {
            let week = WeeklyReport { alarms, ..week.clone() };
            assert_eq!(cut(&week, &british()), None);
        }
    }

    #[test]
    fn one_score_makes_no_line() {
        let scores = report().score_trend;
        assert!(trend(&scores).is_some() && trend(&scores[..1]).is_none() && trend(&[]).is_none());
    }
}
