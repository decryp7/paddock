//! What the tab "Schedule" says about the scheduled wakes, and how its form is read.

use super::awake_model::{capital, length};
use crate::pages::clock::{days, minute, of_mask};
use crate::pages::parts::Tone;
use crate::pages::words::{list, moment};
use dyno_core::power::schedule::{DynoJob, Repeat, RowState, WakeInput, WakeRouteState, WakeRow, WakeSchedule};
use dyno_core::time::Timestamp;
use dyno_core::wol::WolDevice;
use gpui::number::Region;
use jiff::tz::TimeZone;

/// The job that a schedule can run.
pub(super) const JOB: &str = "List the installed software";

/// Monday to Friday. Bit 0 is Monday.
pub(super) const WORKDAYS: u8 = 0b001_1111;

/// How often a wake can repeat. For `DAYS` the person chooses the days.
pub(super) const REPEATS: [(&str, &str); 3] = [("once", "Once"), ("daily", "Every day"), (DAYS, "On chosen days")];
pub(super) const DAYS: &str = "days";

pub(super) fn repeats(repeat: Repeat) -> String {
    match repeat {
        Repeat::Once => "Once".into(),
        Repeat::Daily => "Every day".into(),
        Repeat::Days { mask } => days(&of_mask(mask)),
    }
}

/// The choice and the days of a repeat.
pub(super) fn chosen(repeat: Repeat) -> (&'static str, u8) {
    match repeat {
        Repeat::Once => ("once", 0),
        Repeat::Daily => ("daily", 0),
        Repeat::Days { mask } => (DAYS, mask),
    }
}

pub(super) fn repeat(chosen: Option<&str>, mask: u8) -> Repeat {
    match chosen {
        Some("once") => Repeat::Once,
        Some(DAYS) => Repeat::Days { mask },
        _ => Repeat::Daily,
    }
}

/// What happens after the wake: "Stay awake for 30 minutes, wake Attic and Cellar".
/// `saved`: the saved computers, or `None` while nobody knows them.
pub(super) fn then(entry: &WakeSchedule, saved: Option<&[WolDevice]>) -> String {
    let stays = entry.stay_awake_minutes.map(|m| format!("stay awake for {}", length(m.into())));
    let names = match saved {
        Some(saved) => entry.wake_devices.iter().map(|id| device(*id, saved)).collect(),
        None => match entry.wake_devices.len() {
            0 => Vec::new(),
            1 => vec!["one computer".to_owned()],
            n => vec![format!("{n} computers")],
        },
    };
    let wakes = (!names.is_empty()).then(|| format!("wake {}", list(&names)));
    let runs = entry.job.map(|DynoJob::SoftwareInventory| "list the installed software".to_owned());
    capital(&stays.into_iter().chain(wakes).chain(runs).collect::<Vec<_>>().join(", "))
}

/// The name of a computer that a schedule wakes.
pub(super) fn device(id: u64, saved: &[WolDevice]) -> String {
    let known = saved.iter().find(|device| device.id == id);
    known.map_or_else(|| "a computer that is no longer saved".into(), |device| device.name.clone())
}

/// How a schedule is doing, in words.
pub(super) fn status(row: &WakeRow, now: Timestamp, zone: &TimeZone, region: &Region) -> (Tone, String) {
    match &row.state {
        RowState::Armed { .. } => match row.entry.next_at {
            Some(next) => (Tone::Good, format!("Next wake {}", moment(next, now, zone, region))),
            None => (Tone::Info, "No wake to come".into()),
        },
        RowState::Off => (Tone::Info, "Off".into()),
        RowState::Paused => (Tone::Info, "Paused".into()),
        RowState::NeedsHelper => (Tone::Warning, "Needs the helper".into()),
        RowState::Failed { .. } => (Tone::Danger, "Not set".into()),
    }
}

pub(super) fn last_run(entry: &WakeSchedule, now: Timestamp, zone: &TimeZone, region: &Region) -> String {
    match &entry.last_run {
        None => "Has not run yet".into(),
        Some(last) => format!(
            "Last run {}: {}",
            moment(last.at, now, zone, region),
            last.summary.trim_end_matches('.')
        ),
    }
}

/// Who sets the wake here, and what Dyno can't tell about that.
pub(super) fn route(route: &WakeRouteState) -> (Tone, &str, &[String]) {
    match route {
        WakeRouteState::Agent { note, cant_tell } => (Tone::Info, note, cant_tell),
        WakeRouteState::HelperReady => (
            Tone::Info,
            "The administrator helper sets the wake. A computer that is shut down is not woken.",
            &[],
        ),
        WakeRouteState::NeedsHelper { reason } | WakeRouteState::Unavailable { reason } => (Tone::Warning, reason, &[]),
    }
}

/// A new schedule: every day at 07:00, and half an hour awake.
pub(super) fn new() -> WakeInput {
    WakeInput {
        id: None,
        name: String::new(),
        minute_of_day: 7 * 60,
        repeat: Repeat::Daily,
        stay_awake_minutes: Some(30),
        wake_devices: Vec::new(),
        job: None,
        enabled: true,
    }
}

pub(super) fn of(entry: &WakeSchedule) -> WakeInput {
    WakeInput {
        id: Some(entry.id),
        name: entry.name.clone(),
        minute_of_day: entry.minute_of_day,
        repeat: entry.repeat,
        stay_awake_minutes: entry.stay_awake_minutes,
        wake_devices: entry.wake_devices.clone(),
        job: entry.job,
        enabled: entry.enabled,
    }
}

/// The typed time. No time of day is one that the rule for schedules refuses, with its words.
pub(super) fn at(text: &str) -> u16 {
    minute(text).unwrap_or(24 * 60)
}

/// The typed minutes to stay awake; empty is none. What is no number is refused by the rule, too.
pub(super) fn stays(text: &str) -> Option<u32> {
    let text = text.trim();
    // conformance: dropped-error — the rule for schedules says what the field takes
    (!text.is_empty()).then(|| text.parse().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, plain};
    use super::*;
    use dyno_core::power::schedule::{validate, LastRun, WakeField, WakeRoute};
    use dyno_core::time::{DAY, HOUR};

    fn entry() -> WakeSchedule {
        WakeSchedule {
            id: 4,
            name: "Morning".into(),
            stay_awake_minutes: Some(30),
            ..WakeSchedule::default()
        }
    }

    fn attic() -> WolDevice {
        WolDevice {
            id: 1,
            name: "Attic".into(),
            ..WolDevice::default()
        }
    }

    #[test]
    fn a_repeat_has_its_words_and_comes_back_from_its_choice() {
        let days = |mask| Repeat::Days { mask };
        for (is, words) in [
            (Repeat::Once, "Once"),
            (Repeat::Daily, "Every day"),
            (days(WORKDAYS), "Mon to Fri"),
            (days(0b110_0000), "Sat, Sun"),
            (days(0b000_0101), "Mon, Wed"),
        ] {
            assert_eq!(repeats(is), words);
            let (choice, mask) = chosen(is);
            assert!(REPEATS.iter().any(|(id, _)| *id == choice));
            assert_eq!(repeat(Some(choice), mask), is);
        }
    }

    #[test]
    fn what_follows_a_wake_is_one_sentence() {
        assert_eq!(then(&entry(), Some(&[])), "Stay awake for 30 minutes");
        let all = WakeSchedule {
            wake_devices: vec![1, 9],
            job: Some(DynoJob::SoftwareInventory),
            ..entry()
        };
        assert_eq!(
            then(&all, Some(&[attic()])),
            "Stay awake for 30 minutes, wake Attic and a computer that is no longer saved, list the installed software"
        );
        let wakes = WakeSchedule {
            stay_awake_minutes: None,
            wake_devices: vec![1],
            ..entry()
        };
        assert_eq!(then(&wakes, Some(&[attic()])), "Wake Attic");
        // A list that nobody knows takes no computer out of it.
        assert_eq!(then(&wakes, None), "Wake one computer");
    }

    #[test]
    fn every_state_of_a_schedule_has_its_words() {
        let says = |state, next_at| {
            let row = WakeRow {
                entry: WakeSchedule { next_at, ..entry() },
                state,
            };
            let (tone, words) = status(&row, Timestamp(0), &TimeZone::UTC, &british());
            (tone, plain(&words))
        };
        let armed = || RowState::Armed { route: WakeRoute::Helper };
        assert_eq!(says(armed(), Some(Timestamp(7 * HOUR))), (Tone::Good, "Next wake 07:00".into()));
        assert_eq!(says(armed(), None), (Tone::Info, "No wake to come".into()));
        assert_eq!(says(RowState::Off, None), (Tone::Info, "Off".into()));
        assert_eq!(says(RowState::Paused, None), (Tone::Info, "Paused".into()));
        assert_eq!(says(RowState::NeedsHelper, None), (Tone::Warning, "Needs the helper".into()));
        let failed = RowState::Failed { why: "Refused.".into() };
        assert_eq!(says(failed, Some(Timestamp(DAY))), (Tone::Danger, "Not set".into()));
    }

    #[test]
    fn the_last_run_says_when_and_what() {
        let says = |entry: &WakeSchedule| plain(&last_run(entry, Timestamp(8 * HOUR), &TimeZone::UTC, &british()));
        assert_eq!(says(&entry()), "Has not run yet");
        let ran = WakeSchedule {
            last_run: Some(LastRun {
                at: Timestamp(7 * HOUR),
                summary: "Kept awake for 30 minutes.".into(),
            }),
            ..entry()
        };
        assert_eq!(says(&ran), "Last run 07:00: Kept awake for 30 minutes");
    }

    #[test]
    fn who_sets_the_wake_is_said_with_what_nobody_can_tell() {
        let agent = WakeRouteState::Agent {
            note: "Windows wakes it.".into(),
            cant_tell: vec!["Allow wake timers.".into()],
        };
        assert_eq!(
            route(&agent),
            (Tone::Info, "Windows wakes it.", &["Allow wake timers.".to_owned()][..])
        );
        assert_eq!(route(&WakeRouteState::HelperReady).0, Tone::Info);
        let reason = || "No helper.".to_owned();
        for state in [
            WakeRouteState::NeedsHelper { reason: reason() },
            WakeRouteState::Unavailable { reason: reason() },
        ] {
            assert_eq!(route(&state), (Tone::Warning, "No helper.", &[][..]));
        }
    }

    /// The form begins with what is saved, and what can't be read in it is refused at its field.
    #[test]
    fn a_form_is_read_by_the_rule_of_the_agent() {
        assert_eq!(
            of(&entry()),
            WakeInput {
                id: Some(4),
                name: "Morning".into(),
                ..new()
            }
        );
        let field = |time: &str, minutes: &str| {
            let input = WakeInput {
                name: "Morning".into(),
                minute_of_day: at(time),
                stay_awake_minutes: stays(minutes),
                ..new()
            };
            validate(&input, &[], &[]).err().map(|wrong| wrong.field)
        };
        assert_eq!(field("06:30", "45"), None);
        assert_eq!(field("6.75", "45"), Some(Some(WakeField::Time)));
        for minutes in ["", "0", "721", "half an hour"] {
            assert_eq!(field("06:30", minutes), Some(Some(WakeField::Then)), "{minutes:?}");
        }
    }
}
