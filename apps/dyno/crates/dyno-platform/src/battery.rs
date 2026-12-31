//! The battery through `starship-battery`: charge, power source, wear, cycles and time to empty.

use dyno_core::metrics::{BatterySample, PowerSource, Reading};
use starship_battery::units::ratio::percent;
use starship_battery::units::time::second;
use starship_battery::{Battery, Manager, State};

/// What one battery reports, in plain numbers (so the mapping is testable without hardware).
#[derive(Debug, Clone, PartialEq)]
pub struct BatteryFacts {
    /// Charge, 0–100.
    pub charge: f32,
    /// The battery's state.
    pub state: State,
    /// Full-charge energy / design energy, in percent.
    pub health: f32,
    /// Charge cycles.
    pub cycles: Option<u32>,
    /// Seconds to empty.
    pub seconds_to_empty: Option<f32>,
}

/// Where the power comes from. Charging, full and paused (charge limit) mean the charger is plugged in.
///
/// On a Mac the library says "discharging" for everything without a charger, so its "unknown" is a battery with the charger connected
/// that neither charges nor is full (starship-battery 0.12.0, platform/darwin/device.rs, `state`). Elsewhere it says nothing about it.
fn source_of(state: State, mac: bool) -> PowerSource {
    match state {
        State::Discharging | State::Empty => PowerSource::Battery,
        State::Charging | State::Full | State::Paused => PowerSource::Ac,
        State::Unknown if mac => PowerSource::Ac,
        State::Unknown => PowerSource::NotKnown,
    }
}

/// Maps a battery's facts to a sample.
pub fn to_sample(f: &BatteryFacts) -> BatterySample {
    let source = source_of(f.state, cfg!(target_os = "macos"));
    let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
    BatterySample {
        charge: finite(f.charge).clamp(0.0, 100.0),
        source,
        health: finite(f.health).max(0.0),
        cycles: f.cycles,
        seconds_to_empty: match source {
            PowerSource::Battery => f.seconds_to_empty.filter(|s| s.is_finite() && *s > 0.0).map(|s| s as u64),
            PowerSource::Ac | PowerSource::NotKnown => None,
        },
    }
}

fn facts_of(b: &Battery) -> BatteryFacts {
    BatteryFacts {
        charge: b.state_of_charge().get::<percent>(),
        state: b.state(),
        health: b.state_of_health().get::<percent>(),
        cycles: b.cycle_count(),
        seconds_to_empty: b.time_to_empty().map(|t| t.get::<second>()),
    }
}

/// Reads the first battery; refreshes at most every `every` calls (batteries change slowly). The OS handles
/// (`starship-battery` is not `Send` on macOS) live only inside one read, so the reader can move between threads.
pub struct BatteryReader {
    calls: u64,
    every: u64,
    last: Reading<Option<BatterySample>>,
}

impl BatteryReader {
    /// A reader that refreshes on every `every`-th call (at least 1).
    pub fn new(every: u64) -> Self {
        BatteryReader {
            calls: 0,
            every: every.max(1),
            last: Reading::unavailable("The battery was not read yet."),
        }
    }

    /// The battery reading.
    pub fn read(&mut self) -> Reading<Option<BatterySample>> {
        let due = self.calls.is_multiple_of(self.every);
        self.calls = self.calls.wrapping_add(1);
        if due {
            self.last = read_first();
        }
        self.last.clone()
    }
}

fn read_first() -> Reading<Option<BatterySample>> {
    let batteries = Manager::new().and_then(|manager| manager.batteries());
    let batteries = batteries.map(|all| all.map(|one| one.map(|b| (b.energy_full().value, facts_of(&b)))));
    first_of(batteries, none_here)
}

/// Whether a computer without a battery in the library's list really has none, or why that isn't known.
#[cfg(not(windows))]
fn none_here() -> Result<(), String> {
    Ok(())
}

/// The library leaves out a battery that Windows doesn't open for it, and doesn't say so. So Windows itself is asked.
#[cfg(windows)]
fn none_here() -> Result<(), String> {
    none_by_flag(crate::windows::power::battery_flag()?)
}

/// What `SYSTEM_POWER_STATUS.BatteryFlag` says: 128 is "no system battery", 255 "unknown status", the others describe a battery.
/// <https://learn.microsoft.com/windows/win32/api/winbase/ns-winbase-system_power_status>
#[cfg(any(windows, test))]
fn none_by_flag(flag: u8) -> Result<(), String> {
    match flag {
        128 => Ok(()),
        255 => Err("Windows does not know if there is one".into()),
        _ => Err("Windows has one but does not say more".into()),
    }
}

/// The first battery that can be read, each with its full charge. `None`: the computer has none, and `none_here` agrees.
fn first_of<I>(
    batteries: Result<I, starship_battery::Error>,
    none_here: impl FnOnce() -> Result<(), String>,
) -> Reading<Option<BatterySample>>
where
    I: Iterator<Item = Result<(f32, BatteryFacts), starship_battery::Error>>,
{
    let not_known = |why: &dyn std::fmt::Display| {
        log::warn!("dyno: the battery could not be read: {why}");
        Reading::Unavailable(format!("The battery could not be read: {why}."))
    };
    let mut failed = None;
    match batteries {
        Ok(all) => {
            for one in all {
                match one {
                    // A desktop Mac exposes an `AppleSmartBattery` entry with zero capacity: that is no battery.
                    Ok((full, _)) if full <= 0.0 => {}
                    Ok((_, facts)) => return Reading::Available(Some(to_sample(&facts))),
                    Err(why) => failed = failed.or(Some(why)),
                }
            }
        }
        // A Linux whose kernel knows no batteries has no folder for them.
        Err(why) if is_missing(&why) => {}
        Err(why) => return not_known(&why),
    }
    match (failed, none_here) {
        (Some(why), _) => not_known(&why),
        (None, none_here) => none_here().map_or_else(|why| not_known(&why), |()| Reading::Available(None)),
    }
}

fn is_missing(why: &starship_battery::Error) -> bool {
    std::error::Error::source(why)
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(state: State) -> BatteryFacts {
        BatteryFacts {
            charge: 55.5,
            state,
            health: 91.0,
            cycles: Some(120),
            seconds_to_empty: Some(3600.4),
        }
    }

    #[test]
    fn maps_states_to_power_sources() {
        let s = to_sample(&facts(State::Discharging));
        assert_eq!(s.source, PowerSource::Battery);
        assert_eq!(s.seconds_to_empty, Some(3600));
        assert_eq!((s.charge, s.health, s.cycles), (55.5, 91.0, Some(120)));
        for st in [State::Charging, State::Full, State::Paused] {
            let s = to_sample(&facts(st));
            assert_eq!(s.source, PowerSource::Ac);
            assert_eq!(s.seconds_to_empty, None);
        }
        assert_eq!(to_sample(&facts(State::Empty)).source, PowerSource::Battery);
        assert_eq!(to_sample(&facts(State::Unknown)).seconds_to_empty, None);
        assert_eq!(source_of(State::Unknown, false), PowerSource::NotKnown);
        assert_eq!(
            source_of(State::Unknown, true),
            PowerSource::Ac,
            "a Mac says so only with its charger"
        );
        assert_eq!(source_of(State::Discharging, true), PowerSource::Battery);
    }

    #[test]
    fn clamps_odd_values() {
        let mut f = facts(State::Discharging);
        f.charge = f32::NAN;
        f.health = -3.0;
        f.seconds_to_empty = Some(f32::INFINITY);
        let s = to_sample(&f);
        assert_eq!((s.charge, s.health, s.seconds_to_empty), (0.0, 0.0, None));
        f.charge = 140.0;
        assert_eq!(to_sample(&f).charge, 100.0);
    }

    #[test]
    fn reader_never_panics_and_caches() {
        let mut r = BatteryReader::new(0);
        let first = r.read();
        let again = r.read();
        // A desktop has no battery; a laptop has one. Either way the reading is stable between calls.
        assert_eq!(first.value().is_some(), again.value().is_some());
    }

    /// Only a computer that says so has none.
    #[test]
    fn no_battery_and_one_that_cannot_be_read_are_two_answers() {
        use std::io::{Error, ErrorKind};
        let one = |full| Ok((full, facts(State::Discharging)));
        let refused = || Err(Error::from(ErrorKind::PermissionDenied).into());
        let had = |all: Vec<Result<(f32, BatteryFacts), starship_battery::Error>>| match first_of(Ok(all.into_iter()), || Ok(())) {
            Reading::Available(found) => Ok(found.is_some()),
            Reading::Unavailable(why) => Err(why.contains("could not be read")),
        };
        assert_eq!(had(vec![]), Ok(false));
        assert_eq!(had(vec![one(0.0)]), Ok(false), "a desktop Mac");
        assert_eq!(had(vec![one(50.0)]), Ok(true));
        assert_eq!(had(vec![refused(), one(50.0)]), Ok(true));
        assert_eq!(had(vec![refused()]), Err(true));
        assert_eq!(had(vec![one(0.0), refused()]), Err(true));
        type None = std::vec::IntoIter<Result<(f32, BatteryFacts), starship_battery::Error>>;
        let whole = |kind: ErrorKind| first_of::<None>(Err(Error::from(kind).into()), || Ok(()));
        assert_eq!(whole(ErrorKind::NotFound), Reading::Available(None), "a Linux without the folder");
        assert!(matches!(whole(ErrorKind::PermissionDenied), Reading::Unavailable(_)));
    }

    /// The library's empty list isn't enough on Windows: it leaves out a battery that can't be opened.
    #[test]
    fn an_empty_list_is_no_battery_only_when_the_system_agrees() {
        type None = std::vec::IntoIter<Result<(f32, BatteryFacts), starship_battery::Error>>;
        let empty = |flag| first_of::<None>(Ok(vec![].into_iter()), || none_by_flag(flag));
        assert_eq!(empty(128), Reading::Available(None));
        // High, low, critical, charging, high and charging, in between, not known.
        for flag in [1, 2, 4, 8, 9, 0, 255] {
            assert!(
                matches!(empty(flag), Reading::Unavailable(why) if why.contains("could not be read: Windows")),
                "{flag}"
            );
        }
    }

    /// The real call: a Windows computer answers it, with or without a battery.
    #[cfg(windows)]
    #[test]
    fn windows_says_whether_it_has_a_battery() {
        assert!(crate::windows::power::battery_flag().is_ok());
    }
}
