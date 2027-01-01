//! What the tab "Energy" says about the time this computer was on, and about the energy from the person's own numbers.

use crate::pages::lines::{number, number_or, words, Line};
use crate::pages::words::{duration, NOTHING};
use dyno_core::power::energy::{EnergyDay, EnergyReport, EnergySettings, EnergySource};
use gpui::chart::{Line as Drawn, Reading, Style};
use gpui::number::Region;
use jiff::tz::TimeZone;

/// The ranges that can be chosen, in days.
pub(super) const RANGES: [(u32, &str); 3] = [(7, "7 days"), (30, "30 days"), (90, "90 days")];

const HOUR: f64 = 3600.0;
const DAY_MS: i64 = 86_400_000;

/// Whether Dyno saw the computer at all in this range.
pub(super) fn has_some(report: &EnergyReport) -> bool {
    report.tracking_since.is_some() && report.totals.on_secs + report.totals.sleep_secs > 0
}

fn time(seconds: u64) -> String {
    match seconds {
        0 => "None".into(),
        seconds => duration(seconds),
    }
}

/// Time that was seen, on a day or in the whole range. `None`: nobody saw any of it, so nobody knows.
fn seen(seconds: u64, of: &EnergyDay) -> Option<String> {
    match (seconds, of.unknown_secs) {
        _ if saw_nothing(of) => None,
        (0, 1..) => Some("None seen".into()),
        (seconds, _) => Some(least(time(seconds), of)),
    }
}

fn saw_nothing(of: &EnergyDay) -> bool {
    of.on_secs + of.sleep_secs == 0 && of.unknown_secs > 0
}

/// A sum says "at least" when Dyno didn't see all of the time.
fn least(words: String, of: &EnergyDay) -> String {
    match of.unknown_secs {
        0 => words,
        _ => format!("At least {words}"),
    }
}

fn energy(kwh: f64, region: &Region) -> String {
    format!("{}\u{a0}kWh", region.number(kwh, if kwh < 10.0 { 2 } else { 1 }))
}

fn cost(cost: f64, currency: Option<&str>, region: &Region) -> String {
    let cost = region.number(cost, 2);
    currency.map_or_else(|| cost.clone(), |currency| format!("{currency}\u{a0}{cost}"))
}

fn co2(kg: f64, region: &Region) -> String {
    format!("{}\u{a0}kg", region.number(kg, 2))
}

/// What stands for an amount when the person never gave the number for it.
const NOT_SET: &str = "Not set";

/// The whole range.
pub(super) fn totals(report: &EnergyReport, region: &Region) -> Vec<(&'static str, String)> {
    let all = &report.totals;
    let seen = |seconds| seen(seconds, all).unwrap_or_else(|| "Not known".into());
    let estimated = |words: Option<String>| match words {
        None => NOT_SET.into(),
        Some(_) if saw_nothing(all) => "Not known".into(),
        Some(words) => format!("{} (estimated)", least(words, all)),
    };
    vec![
        ("On", seen(all.on_secs)),
        ("Asleep", seen(all.sleep_secs)),
        ("Not seen", not_seen(all, region)),
        ("Energy", estimated(all.kwh.map(|v| energy(v, region)))),
        ("Cost", estimated(all.cost.map(|v| cost(v, report.currency.as_deref(), region)))),
        ("CO₂", estimated(all.co2_kg.map(|v| co2(v, region)))),
    ]
}

fn not_seen(all: &EnergyDay, region: &Region) -> String {
    let whole = all.on_secs + all.sleep_secs + all.unknown_secs;
    if all.unknown_secs == 0 {
        return time(0);
    }
    let share = match all.unknown_secs as f64 * 100.0 / whole as f64 {
        share if share < 1.0 => "less than 1".into(),
        share => region.number(share.min(if whole > all.unknown_secs { 99.0 } else { 100.0 }), 0),
    };
    format!("{}, {share}\u{a0}% of the range", time(all.unknown_secs))
}

/// Where the figures come from.
pub(super) fn from(report: &EnergyReport) -> &'static str {
    match (report.source, report.sleep_energy_counted) {
        (EnergySource::NotSet, _) => "There are no energy figures yet. Write in the settings how many watts this computer uses.",
        (EnergySource::Estimated, true) => "Estimated from your numbers, the watts when on and asleep.",
        (EnergySource::Estimated, false) => {
            "Estimated from your numbers. Time asleep counts as 0 W until you write its watts in the settings."
        }
    }
}

/// The person's own numbers in one line. `None`: there are none.
pub(super) fn own_numbers(settings: &EnergySettings, region: &Region) -> Option<String> {
    let plain = |value: f32| short(f64::from(value), region);
    let currency = settings.currency.as_deref().map(|c| format!("{c}\u{a0}")).unwrap_or_default();
    let all: Vec<String> = [
        settings.watts_on.map(|w| format!("{}\u{a0}W on", plain(w))),
        settings.watts_sleep.map(|w| format!("{}\u{a0}W asleep", plain(w))),
        settings.tariff_per_kwh.map(|t| format!("{currency}{} per kWh", plain(t))),
        settings.co2_g_per_kwh.map(|g| format!("{}\u{a0}g CO₂ per kWh", plain(g))),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!all.is_empty()).then(|| format!("Your numbers: {}", all.join(", ")))
}

/// As the person wrote it: four places behind the point at most, and no zeros at the end.
fn short(value: f64, region: &Region) -> String {
    let whole = |digits: &usize| {
        let ten = 10_f64.powi(i32::try_from(*digits).unwrap_or(0)) * value;
        (ten - ten.round()).abs() < 0.005
    };
    region.number(value, (0..4).find(whole).unwrap_or(4))
}

/// What the processor used by its own counters. `None`: nobody measured it.
pub(super) fn processor(report: &EnergyReport, region: &Region) -> Option<String> {
    let kwh = energy(report.totals.cpu_kwh?, region);
    Some(format!(
        "Processor energy measured by the helper: {kwh}. It is the processor alone and not the whole computer, so it stands beside the \
         estimate."
    ))
}

/// The columns of the chart, in hours: the time asleep stands on the time on. A day that Dyno didn't see has none.
pub(super) fn columns(days: &[EnergyDay]) -> [Drawn; 2] {
    let stands = |of: fn(&EnergyDay) -> u64| {
        let one = move |day: &EnergyDay| {
            let hours = (day.on_secs + day.sleep_secs > 0).then(|| of(day) as f64 / HOUR);
            Reading::new(day.day_start.millis(), hours)
        };
        days.iter().map(one).collect::<Vec<_>>()
    };
    let says = |of: fn(&EnergyDay) -> u64| {
        let days = days.to_vec();
        move |reading: &Reading, _: &Region| {
            let day = days.iter().find(|day| day.day_start.millis() == reading.at);
            day.and_then(|day| seen(of(day), day)).unwrap_or_else(|| "Not known".into()).into()
        }
    };
    let draws = |name: &'static str, high, of| {
        Drawn::new(name, stands(high))
            .style(Style::Columns)
            .gap_after(2 * DAY_MS)
            .says(says(of))
    };
    [
        draws("Asleep", |d| d.on_secs + d.sleep_secs, |d| d.sleep_secs),
        draws("On", |d| d.on_secs, |d| d.on_secs),
    ]
}

/// Why nobody knows a day's times and amounts.
const NOT_SEEN: &str = "Dyno did not see this computer on that day.";

/// The days for the table, the newest first.
pub(super) fn lines(report: &EnergyReport, zone: &TimeZone, region: &Region) -> Vec<Line> {
    let date = |day: &EnergyDay| match jiff::Timestamp::from_millisecond(day.day_start.millis()) {
        Ok(at) => region.date(at.to_zoned(zone.clone()).date()),
        // A time beyond all calendars has no date.
        Err(_) => NOTHING.into(),
    };
    let seconds = |seconds: u64| number(seconds as f64, |_| time(seconds));
    let line = |day: &EnergyDay| {
        let when = |secs: u64| {
            number_or((!saw_nothing(day)).then_some(secs as f64), NOT_SEEN, |_| {
                seen(secs, day).unwrap_or_default()
            })
        };
        let amount = |amount: Option<f64>, says: &dyn Fn(f64) -> String| match amount {
            None => words(NOT_SET),
            Some(amount) => number_or((!saw_nothing(day)).then_some(amount), NOT_SEEN, |v| least(says(v), day)),
        };
        vec![
            words(date(day)),
            when(day.on_secs),
            when(day.sleep_secs),
            seconds(day.unknown_secs),
            amount(day.kwh, &|v| energy(v, region)),
            amount(day.cost, &|v| cost(v, report.currency.as_deref(), region)),
            amount(day.co2_kg, &|v| co2(v, region)),
        ]
    };
    report.days.iter().rev().map(line).collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::{british, plain};
    use super::*;
    use dyno_core::power::energy::{report, PowerLogEntry, PowerLogKind};
    use dyno_core::time::{FixedZone, Timestamp, DAY, HOUR as HOUR_MS};

    fn own() -> EnergySettings {
        EnergySettings {
            watts_on: Some(66.0),
            watts_sleep: Some(1.5),
            tariff_per_kwh: Some(0.325),
            currency: Some("S$".into()),
            co2_g_per_kwh: Some(410.0),
            ..EnergySettings::default()
        }
    }

    /// Two days. On the first one Dyno saw ten hours on and four asleep, on the second one hour.
    pub(in super::super) fn two_days(settings: &EnergySettings) -> EnergyReport {
        let at = |hours: i64| Timestamp(20_000 * DAY + hours * HOUR_MS);
        let mut notes = vec![];
        let mut note = |at, kind| notes.push(PowerLogEntry { at, kind });
        note(at(0), PowerLogKind::AgentStarted);
        for ten_minutes in 1..60 {
            note(at(0).plus(ten_minutes * HOUR_MS / 6), PowerLogKind::Alive);
        }
        note(at(10), PowerLogKind::Slept);
        note(at(14), PowerLogKind::Woke);
        note(at(14), PowerLogKind::AgentStopped);
        note(at(24), PowerLogKind::AgentStarted);
        note(at(24).plus(HOUR_MS / 12), PowerLogKind::Slept);
        note(at(25), PowerLogKind::Woke);
        report(&notes, 2, at(25), &FixedZone::UTC, settings)
    }

    fn said(facts: Vec<(&'static str, String)>) -> Vec<String> {
        facts.into_iter().map(|(name, says)| format!("{name}: {}", plain(&says))).collect()
    }

    #[test]
    fn energy_not_set_is_not_zero() {
        let report = two_days(&EnergySettings::default());
        let totals = said(totals(&report, &british()));
        assert_eq!(totals[3..], ["Energy: Not set", "Cost: Not set", "CO₂: Not set"]);
        assert!(from(&report).starts_with("There are no energy figures yet"));
        let lines = lines(&report, &TimeZone::UTC, &british());
        assert!(lines.iter().all(|line| line[4..].iter().all(|cell| cell.says() == "Not set")));
        assert_eq!(own_numbers(&EnergySettings::default(), &british()), None);
    }

    #[test]
    fn a_sum_says_at_least_when_dyno_did_not_see_everything() {
        let mut seen = two_days(&own());
        let words = said(totals(&seen, &british()));
        assert!(seen.totals.unknown_secs > 0);
        assert!(words[0].starts_with("On: At least "), "{words:?}");
        assert!(
            words[2].starts_with("Not seen: ") && words[2].ends_with("% of the range"),
            "{words:?}"
        );
        assert!(
            words[3].starts_with("Energy: At least ") && words[3].ends_with("kWh (estimated)"),
            "{words:?}"
        );
        assert!(words[4].starts_with("Cost: At least S$ "), "{words:?}");

        seen.totals.unknown_secs = 0;
        let words = said(totals(&seen, &british()));
        assert_eq!(words[2], "Not seen: None");
        assert!(words.iter().all(|w| !w.contains("At least")));
        seen.totals.sleep_secs = 0;
        assert_eq!(said(totals(&seen, &british()))[1], "Asleep: None");
        seen.totals.unknown_secs = 1;
        let words = said(totals(&seen, &british()));
        assert_eq!(words[1..3], ["Asleep: None seen", "Not seen: 1 s, less than 1 % of the range"]);
    }

    /// Amounts that were worked out by hand: 10 h at 66 W, 5 h at 1.5 W; a kilowatt-hour costs S$ 0.325 and makes 410 g.
    #[test]
    fn the_amounts_and_their_sums_are_these() {
        let mut report = two_days(&own());
        let one = report.totals.clone();
        let day = |on: u64, asleep: u64, unknown: u64| EnergyDay {
            on_secs: on * 3600,
            sleep_secs: asleep * 3600,
            unknown_secs: unknown * 3600,
            ..one.clone()
        };
        report.totals = EnergyDay {
            kwh: Some(0.6675),
            cost: Some(0.2169),
            co2_kg: Some(0.2737),
            ..day(10, 5, 9)
        };
        let words = [
            "On: At least 10 h",
            "Asleep: At least 5 h",
            "Not seen: 9 h, 38 % of the range",
            "Energy: At least 0.67 kWh (estimated)",
            "Cost: At least S$ 0.22 (estimated)",
            "CO₂: At least 0.27 kg (estimated)",
        ];
        assert_eq!(said(totals(&report, &british())), words);
        // The share of the time that Dyno didn't see is never rounded to all or nothing of it.
        for (on, unknown, share) in [(1, 1, "50"), (1, 999, "99"), (0, 24, "100"), (999, 1, "less than 1"), (3, 1, "25")] {
            let words = not_seen(&day(on, 0, unknown), &british());
            assert!(
                plain(&words).ends_with(&format!(", {share} % of the range")),
                "{on} {unknown}: {words}"
            );
        }
        let amounts = [(0.0, "0.00 kWh"), (9.994, "9.99 kWh"), (10.0, "10.0 kWh"), (1234.56, "1,234.6 kWh")];
        for (kwh, words) in amounts {
            assert_eq!(plain(&energy(kwh, &british())), words);
        }
        assert_eq!(plain(&cost(1234.5, None, &british())), "1,234.50");
    }

    #[test]
    fn the_numbers_stand_there_as_the_person_wrote_them() {
        let words = own_numbers(&own(), &british()).unwrap();
        assert_eq!(
            plain(&words),
            "Your numbers: 66 W on, 1.5 W asleep, S$ 0.325 per kWh, 410 g CO₂ per kWh"
        );
        assert_eq!(
            from(&two_days(&own())),
            "Estimated from your numbers, the watts when on and asleep."
        );
        let no_sleep = EnergySettings {
            watts_sleep: None,
            ..own()
        };
        assert!(from(&two_days(&no_sleep)).contains("counts as 0 W"));
    }

    #[test]
    fn the_processors_own_energy_stands_beside_the_estimate_only_when_it_was_measured() {
        let mut report = two_days(&own());
        assert_eq!(processor(&report, &british()), None);
        report.totals.cpu_kwh = Some(12.34);
        let words = plain(&processor(&report, &british()).unwrap());
        assert!(words.starts_with("Processor energy measured by the helper: 12.3 kWh."), "{words}");
    }

    #[test]
    fn a_day_is_one_column_of_both_times_and_a_day_nobody_saw_has_none() {
        let mut days = two_days(&own()).days;
        let mut gone = days[0].clone();
        gone.day_start = gone.day_start.minus(DAY);
        (gone.on_secs, gone.sleep_secs, gone.unknown_secs) = (0, 0, 86_400);
        days.insert(0, gone);
        let [asleep, on] = columns(&days);
        let highs = |line: &Drawn| {
            let at = |day: &EnergyDay| line.nearest(day.day_start.millis()).unwrap().value;
            days.iter().map(at).collect::<Vec<_>>()
        };
        assert_eq!(highs(&asleep)[..2], [None, Some(14.0)]);
        assert_eq!(highs(&on)[..2], [None, Some(10.0)]);
    }

    /// The table says the same as the sums above it.
    #[test]
    fn a_day_nobody_saw_is_not_known_and_one_seen_in_part_says_at_least() {
        let mut report = two_days(&own());
        let day = |on, asleep, unknown| EnergyDay {
            on_secs: on,
            sleep_secs: asleep,
            unknown_secs: unknown,
            ..report.days[0].clone()
        };
        let gone = EnergyDay {
            kwh: Some(0.0),
            cost: Some(0.0),
            co2_kg: Some(0.0),
            ..day(0, 0, 86_400)
        };
        report.days = vec![day(3600, 0, 0), day(3600, 0, 60), gone.clone()];
        report.totals = gone;
        let says = |line: Line| line[1..].iter().map(|cell| plain(cell.says())).collect::<Vec<_>>();
        let mut table = lines(&report, &TimeZone::UTC, &british()).into_iter().map(says);
        let unknown = "not known";
        assert_eq!(table.next().unwrap(), [unknown, unknown, "1 d", unknown, unknown, unknown]);
        let part = table.next().unwrap();
        assert_eq!(part[..3], ["At least 1 h", "None seen", "1 min"]);
        assert!(part[3..].iter().all(|amount| amount.starts_with("At least ")), "{part:?}");
        let whole = table.next().unwrap();
        assert_eq!(whole[..3], ["1 h", "None", "None"]);
        assert!(whole.iter().all(|says| !says.contains("least")), "{whole:?}");
        let all = said(totals(&report, &british()));
        assert_eq!(all[..2], ["On: Not known", "Asleep: Not known"]);
        assert_eq!(all[3..], ["Energy: Not known", "Cost: Not known", "CO₂: Not known"]);
    }

    #[test]
    fn the_newest_day_is_the_first_line() {
        let report = two_days(&own());
        let lines = lines(&report, &TimeZone::UTC, &british());
        let first: Vec<_> = lines.iter().map(|line| line[0].says().to_owned()).collect();
        let day = |n: i64| {
            british().date(
                jiff::Timestamp::from_millisecond((20_000 + n) * DAY)
                    .unwrap()
                    .to_zoned(TimeZone::UTC)
                    .date(),
            )
        };
        assert_eq!(first, [day(1), day(0)]);
        assert!(has_some(&report));
        let nothing = dyno_core::power::energy::report(&[], 7, Timestamp(20_000 * DAY), &FixedZone::UTC, &own());
        assert!(!has_some(&nothing));
    }
}
