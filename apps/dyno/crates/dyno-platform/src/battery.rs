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

/// Where the power comes from, as the batteries tell it. Charging, full and paused (charge limit) mean the charger is plugged in.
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

/// What the system itself tells of its power, beside its batteries.
#[derive(Debug, Clone, Default, PartialEq)]
struct Told {
    /// Whether the charger is connected.
    plugged: Option<bool>,
    /// The charge of all batteries together, 0-100.
    charge: Option<f32>,
    /// Seconds until all of them are empty.
    seconds_to_empty: Option<f32>,
    /// How many batteries there are. An empty bay is none, and neither is the battery of a mouse or a headset.
    batteries: Option<usize>,
}

/// One battery with what it holds, in joules and watts.
#[derive(Debug, Clone, PartialEq)]
struct One {
    facts: BatteryFacts,
    energy: f32,
    full: f32,
    design: f32,
    power: f32,
}

/// The batteries of a computer as one, as the total of UPower does it: what they hold together of what they can hold together.
/// (<https://upower.freedesktop.org/docs/UPower.html>, `GetDisplayDevice`; that it adds the energies:
/// <https://bugs.launchpad.net/ubuntu/+source/upower/+bug/2117707>; both read 31 December 2026.)
fn together(all: &[One], told: &Told) -> Option<BatteryFacts> {
    let sum = |of: fn(&One) -> f32| all.iter().map(of).sum::<f32>();
    let has = |states: &[State]| all.iter().map(|b| b.facts.state).find(|s| states.contains(s));
    let mut facts = match all {
        [] => return None,
        [one] => one.facts.clone(),
        _ => BatteryFacts {
            charge: 100.0 * sum(|b| b.energy) / sum(|b| b.full),
            // One charges only with a charger. One can be emptied while the other rests.
            state: has(&[State::Charging])
                .or_else(|| has(&[State::Discharging]))
                .or_else(|| has(&[State::Full, State::Paused]))
                .or_else(|| has(&[State::Empty]))
                .unwrap_or(State::Unknown),
            // One that doesn't tell what it held when it was new counts as new, as the library does it.
            health: 100.0 * sum(|b| b.full) / sum(|b| if b.design > 0.0 { b.design } else { b.full }),
            // Neither a sum nor an average of the cycles means anything.
            cycles: None,
            seconds_to_empty: Some(sum(|b| b.energy) / sum(|b| if b.facts.state == State::Discharging { b.power } else { 0.0 })),
        },
    };
    facts.charge = told.charge.unwrap_or(facts.charge);
    facts.seconds_to_empty = told.seconds_to_empty.or(facts.seconds_to_empty);
    Some(facts)
}

/// Maps a battery's facts to a sample. The charger decides where the power comes from, when the system tells of it.
fn to_sample(f: &BatteryFacts, plugged: Option<bool>) -> BatterySample {
    let source = match (plugged, source_of(f.state, cfg!(target_os = "macos"))) {
        // Nothing charges without a charger, whichever plug it has.
        (Some(false), _) if f.state != State::Charging => PowerSource::Battery,
        (Some(true), _) => PowerSource::Ac,
        (_, source) => source,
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
        missing: None,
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

/// Reads the batteries as one; refreshes at most every `every` calls (batteries change slowly). The OS handles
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
            self.last = read_all();
        }
        self.last.clone()
    }
}

fn read_all() -> Reading<Option<BatterySample>> {
    let batteries = Manager::new().and_then(|manager| manager.batteries());
    let batteries = batteries.map(|all| {
        all.map(|one| {
            one.map(|b| One {
                facts: facts_of(&b),
                energy: b.energy().value,
                full: b.energy_full().value,
                design: b.energy_full_design().value,
                power: b.energy_rate().value,
            })
        })
    });
    all_of(batteries, &told(), none_here)
}

/// Windows has a total of its own, also of a battery that the library can't open.
/// <https://learn.microsoft.com/windows/win32/api/winbase/ns-winbase-system_power_status>, read 31 December 2026.
#[cfg(windows)]
fn told() -> Told {
    crate::windows::power::power_status().map_or_else(
        |why| {
            log::debug!("dyno: {why}; the batteries are asked themselves");
            Told::default()
        },
        |s| told_by_windows(s.ACLineStatus, s.BatteryLifePercent, s.BatteryLifeTime),
    )
}

/// 255 is "unknown status", and a time of -1 one that isn't known.
#[cfg(any(windows, test))]
fn told_by_windows(line: u8, share: u8, seconds: u32) -> Told {
    Told {
        plugged: match line {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        },
        charge: (share <= 100).then_some(f32::from(share)),
        seconds_to_empty: (seconds != u32::MAX).then_some(seconds as f32),
        batteries: None,
    }
}

#[cfg(target_os = "linux")]
fn told() -> Told {
    told_by_linux(std::path::Path::new("/sys/class/power_supply"))
}

/// A Mac has one battery, which tells all there is.
#[cfg(not(any(windows, target_os = "linux")))]
fn told() -> Told {
    Told::default()
}

/// Linux has no total, but it tells of the charger and which bays are empty (`present` is 0;
/// <https://www.kernel.org/doc/Documentation/ABI/testing/sysfs-class-power>, read 31 December 2026). With something
/// at a "USB" plug, the batteries themselves say whether it charges: such a plug can also give power.
#[cfg(any(target_os = "linux", all(unix, test)))]
fn told_by_linux(supplies: &std::path::Path) -> Told {
    let folders = match std::fs::read_dir(supplies).and_then(Iterator::collect::<Result<Vec<_>, _>>) {
        Ok(folders) => folders,
        Err(why) => {
            log::debug!("dyno: the power supplies are not listed: {why}; the batteries are asked themselves");
            return Told::default();
        }
    };
    // A file that is missing or can't be read says nothing: a charger isn't "off" then, and a bay isn't empty.
    let says = |folder: &std::fs::DirEntry, file: &str| match std::fs::read_to_string(folder.path().join(file)) {
        Ok(text) => text.trim().to_ascii_lowercase(),
        Err(why) => {
            if why.kind() != std::io::ErrorKind::NotFound {
                log::debug!("dyno: {file} of a power supply could not be read: {why}");
            }
            String::new()
        }
    };
    let of_kind = |kind: &str| {
        let of_kind = |folder: &&std::fs::DirEntry| says(folder, "type") == kind && says(folder, "scope") != "device";
        folders.iter().filter(of_kind).collect::<Vec<_>>()
    };
    // Each has a `type`. One that can't be read may be a battery, and also a charger.
    let not_known = of_kind("").len();
    let chargers: Vec<_> = of_kind("mains").into_iter().map(|c| says(c, "online")).collect();
    Told {
        plugged: if chargers.iter().any(|online| online == "1") {
            Some(true)
        } else {
            let usb = of_kind("usb").into_iter().any(|plug| says(plug, "online") != "0");
            (!usb && not_known == 0 && !chargers.is_empty() && chargers.iter().all(|online| online == "0")).then_some(false)
        },
        batteries: Some(not_known + of_kind("battery").into_iter().filter(|b| says(b, "present") != "0").count()),
        ..Told::default()
    }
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

/// All batteries as one. `None`: the computer has none, and `none_here` agrees. One that can't be read beside another is named: the
/// numbers are those of the others then, if the system has no total.
fn all_of<I>(
    batteries: Result<I, starship_battery::Error>,
    told: &Told,
    none_here: impl FnOnce() -> Result<(), String>,
) -> Reading<Option<BatterySample>>
where
    I: Iterator<Item = Result<One, starship_battery::Error>>,
{
    let not_known = |why: &dyn std::fmt::Display| {
        log::warn!("dyno: the battery could not be read: {why}");
        Reading::Unavailable(format!("The battery could not be read: {why}."))
    };
    let (mut read, mut failed) = (Vec::new(), Vec::new());
    match batteries {
        Ok(all) => {
            for one in all {
                match one {
                    // A desktop Mac exposes an `AppleSmartBattery` entry with zero capacity: that is no battery.
                    Ok(one) if one.full <= 0.0 => {}
                    Ok(one) => read.push(one),
                    Err(why) => failed.push(why),
                }
            }
        }
        // A Linux whose kernel knows no batteries has no folder for them.
        Err(why) if is_missing(&why) => {}
        Err(why) => return not_known(&why),
    }
    // An empty bay fails too, and is no battery.
    let unread = told
        .batteries
        .map_or(failed.len(), |all| failed.len().min(all.saturating_sub(read.len())));
    match (together(&read, told), failed.first()) {
        (Some(facts), why) => {
            let mut sample = to_sample(&facts, told.plugged);
            if let (true, None, Some(why)) = (unread > 0, told.charge, why) {
                log::warn!("dyno: {unread} of {} batteries could not be read: {why}", read.len() + unread);
                sample.missing = Some(format!(
                    "{unread} of {} batteries could not be read. The numbers are those of the rest.",
                    read.len() + unread
                ));
            }
            Reading::Available(Some(sample))
        }
        (None, Some(why)) if unread > 0 => not_known(why),
        (None, _) => none_here().map_or_else(|why| not_known(&why), |()| Reading::Available(None)),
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

    /// Holds `energy` of `full`, was made for 100 and gives 10 a second.
    fn one(state: State, energy: f32, full: f32) -> One {
        let mut facts = facts(state);
        facts.charge = 100.0 * energy / full.max(1.0);
        One {
            facts,
            energy,
            full,
            design: 100.0,
            power: 10.0,
        }
    }

    #[test]
    fn two_batteries_are_one_charge() {
        let sample = |all: &[One], told: &Told| to_sample(&together(all, told).unwrap(), told.plugged);
        let (small, large) = (one(State::Full, 20.0, 20.0), one(State::Discharging, 20.0, 60.0));
        let both = sample(&[small.clone(), large.clone()], &Told::default());
        assert_eq!(
            (both.charge, both.health, both.cycles),
            (50.0, 40.0, None),
            "not the middle of 100 and 33"
        );
        assert_eq!(both.seconds_to_empty, Some(4), "only one gives power, and both will");
        assert_eq!(sample(&[small], &Told::default()).cycles, Some(120), "one alone tells its own");
        // One is emptied while the other is filled, and the system may tell of the charger.
        for (states, plugged, want) in [
            ([State::Discharging, State::Charging], None, PowerSource::Ac),
            ([State::Discharging, State::Unknown], None, PowerSource::Battery),
            ([State::Discharging, State::Unknown], Some(true), PowerSource::Ac),
            ([State::Empty, State::Full], None, PowerSource::Ac),
            ([State::Empty, State::Discharging], None, PowerSource::Battery),
            ([State::Full, State::Full], Some(false), PowerSource::Battery),
            ([State::Charging, State::Full], Some(false), PowerSource::Ac),
        ] {
            let got = sample(
                &states.map(|state| one(state, 30.0, 60.0)),
                &Told {
                    plugged,
                    ..Told::default()
                },
            );
            assert_eq!(got.source, want, "{states:?} {plugged:?}");
        }
        // The total of the system goes before our own.
        let told = told_by_windows(0, 71, 900);
        let got = sample(&[large], &told);
        assert_eq!(
            (got.charge, got.seconds_to_empty, got.source),
            (71.0, Some(900), PowerSource::Battery)
        );
        assert_eq!(told_by_windows(255, 255, u32::MAX), Told::default());
    }

    /// A computer that showed a charge keeps it, and says that it isn't all.
    #[test]
    fn a_battery_that_cannot_be_read_beside_another_is_named() {
        let read = |told: &Told| {
            let refused = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
            let all = vec![Err(refused.into()), Ok(one(State::Discharging, 40.0, 50.0))];
            let sample = all_of(Ok(all.into_iter()), told, || Ok(()));
            let sample = sample.value().cloned().flatten().unwrap();
            (sample.charge, sample.missing.is_some())
        };
        let bays = |batteries| Told {
            batteries: Some(batteries),
            ..Told::default()
        };
        assert_eq!(read(&Told::default()), (80.0, true));
        assert_eq!(read(&bays(2)), (80.0, true));
        assert_eq!(read(&bays(1)), (80.0, false), "the other is an empty bay");
        assert_eq!(read(&told_by_windows(0, 71, 900)), (71.0, false), "Windows knows both");
    }

    #[cfg(unix)]
    #[test]
    fn linux_tells_of_its_charger_and_its_batteries() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let put = |supply: &str, files: &[(&str, &str)]| {
            std::fs::create_dir_all(dir.path().join(supply)).unwrap();
            for (file, text) in files {
                std::fs::write(dir.path().join(supply).join(file), format!("{text}\n")).unwrap();
            }
        };
        let told = || {
            let told = told_by_linux(dir.path());
            (told.plugged, told.batteries)
        };
        assert_eq!(told(), (None, Some(0)));
        put("BAT0", &[("type", "Battery"), ("present", "1")]);
        put("BAT1", &[("type", "Battery"), ("present", "0")]);
        put("hidpp_battery_0", &[("type", "Battery"), ("scope", "Device"), ("present", "1")]);
        put("wacom_ac", &[("type", "Mains"), ("scope", "Device"), ("online", "1")]);
        put("ucsi", &[("type", "USB"), ("online", "1")]);
        assert_eq!(told(), (None, Some(1)));
        put("AC", &[("type", "Mains"), ("online", "0")]);
        assert_eq!(told(), (None, Some(1)), "the charger may be at the USB plug");
        put("ucsi", &[("online", "0")]);
        assert_eq!(told(), (Some(false), Some(1)));
        put("AC", &[("online", "1")]);
        put("BAT1", &[("present", "1")]);
        assert_eq!(told(), (Some(true), Some(2)));
        // What can't be read may be a battery, and also the charger.
        std::fs::create_dir_all(dir.path().join("BAT2/type")).unwrap();
        assert_eq!(told(), (Some(true), Some(3)));
        put("AC", &[("online", "0")]);
        assert_eq!(told(), (None, Some(3)));
        assert_eq!(told_by_linux(&dir.path().join("missing")), Told::default());
    }

    #[test]
    fn maps_states_to_power_sources() {
        let s = to_sample(&facts(State::Discharging), None);
        assert_eq!(s.source, PowerSource::Battery);
        assert_eq!(s.seconds_to_empty, Some(3600));
        assert_eq!((s.charge, s.health, s.cycles), (55.5, 91.0, Some(120)));
        for st in [State::Charging, State::Full, State::Paused] {
            let s = to_sample(&facts(st), None);
            assert_eq!(s.source, PowerSource::Ac);
            assert_eq!(s.seconds_to_empty, None);
        }
        assert_eq!(to_sample(&facts(State::Empty), None).source, PowerSource::Battery);
        assert_eq!(to_sample(&facts(State::Unknown), None).seconds_to_empty, None);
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
        let s = to_sample(&f, None);
        assert_eq!((s.charge, s.health, s.seconds_to_empty), (0.0, 0.0, None));
        f.charge = 140.0;
        assert_eq!(to_sample(&f, None).charge, 100.0);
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
        let one = |full| Ok(one(State::Discharging, full, full));
        let refused = || Err(Error::from(ErrorKind::PermissionDenied).into());
        let had = |all: Vec<Result<One, starship_battery::Error>>| match all_of(Ok(all.into_iter()), &Told::default(), || Ok(())) {
            Reading::Available(found) => Ok(found.is_some()),
            Reading::Unavailable(why) => Err(why.contains("could not be read")),
        };
        assert_eq!(had(vec![]), Ok(false));
        assert_eq!(had(vec![one(0.0)]), Ok(false), "a desktop Mac");
        assert_eq!(had(vec![one(50.0)]), Ok(true));
        assert_eq!(had(vec![refused(), one(50.0)]), Ok(true));
        assert_eq!(had(vec![refused()]), Err(true));
        assert_eq!(had(vec![one(0.0), refused()]), Err(true));
        type None = std::vec::IntoIter<Result<One, starship_battery::Error>>;
        let whole = |kind: ErrorKind| all_of::<None>(Err(Error::from(kind).into()), &Told::default(), || Ok(()));
        assert_eq!(whole(ErrorKind::NotFound), Reading::Available(None), "a Linux without the folder");
        assert!(matches!(whole(ErrorKind::PermissionDenied), Reading::Unavailable(_)));
    }

    /// The library's empty list isn't enough on Windows: it leaves out a battery that can't be opened.
    #[test]
    fn an_empty_list_is_no_battery_only_when_the_system_agrees() {
        type None = std::vec::IntoIter<Result<One, starship_battery::Error>>;
        let empty = |flag| all_of::<None>(Ok(vec![].into_iter()), &Told::default(), || none_by_flag(flag));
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
