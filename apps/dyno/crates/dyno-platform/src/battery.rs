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

/// Maps a battery's facts to a sample. Charging, full and paused (charge limit) mean the charger is plugged in. An unknown state says
/// nothing about it.
pub fn to_sample(f: &BatteryFacts) -> BatterySample {
    let source = match f.state {
        State::Discharging | State::Empty => PowerSource::Battery,
        State::Charging | State::Full | State::Paused => PowerSource::Ac,
        State::Unknown => PowerSource::NotKnown,
    };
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
    first_of(batteries)
}

/// The first battery that can be read, each with its full charge. `None`: the computer has none.
fn first_of<I>(batteries: Result<I, starship_battery::Error>) -> Reading<Option<BatterySample>>
where
    I: Iterator<Item = Result<(f32, BatteryFacts), starship_battery::Error>>,
{
    let not_known = |why: &starship_battery::Error| {
        log::warn!("dyno: the battery could not be read: {why:?}");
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
    failed.map_or(Reading::Available(None), |why| not_known(&why))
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
        let odd = to_sample(&facts(State::Unknown));
        assert_eq!((odd.source, odd.seconds_to_empty), (PowerSource::NotKnown, None));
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
        let had = |all: Vec<Result<(f32, BatteryFacts), starship_battery::Error>>| match first_of(Ok(all.into_iter())) {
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
        let whole = |kind: ErrorKind| first_of::<None>(Err(Error::from(kind).into()));
        assert_eq!(whole(ErrorKind::NotFound), Reading::Available(None), "a Linux without the folder");
        assert!(matches!(whole(ErrorKind::PermissionDenied), Reading::Unavailable(_)));
    }
}
