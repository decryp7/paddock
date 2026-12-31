//! How much the drives of this computer read and write, from what each one has counted since the system knows it.

use dyno_core::metrics::{DiskRates, Reading};
use dyno_core::per_second::{per_second, Look};
use std::time::Duration;

/// What a system tells of one physical drive.
#[cfg_attr(windows, allow(dead_code))] // Windows makes the rates itself: `drive_rates`.
pub(crate) trait Drive {
    /// What only this drive has. Another drive can have its name a moment later.
    type Identity: PartialEq;
    /// Which drive it is.
    fn identity(&self) -> &Self::Identity;
    /// The bytes read and written since the system knows the drive.
    fn moved(&self) -> (u64, u64);
}

/// What the drives read and wrote between two looks. One that can't be compared, because it is new for example, counts from the next look on.
/// `None`: that is so for all of them.
#[cfg_attr(windows, allow(dead_code))] // Windows makes the rates itself: `drive_rates`.
pub(crate) fn rates_between<D: Drive>(before: &[D], now: &[D], passed: Duration) -> Option<DiskRates> {
    let look = |drive: &D| [drive.moved().0 as f64, drive.moved().1 as f64];
    let rates = now.iter().filter_map(|drive| {
        let old = before.iter().find(|old| old.identity() == drive.identity());
        let old = old.map(|old| Look {
            of: old.identity(),
            counts: look(old),
        });
        // conformance: dropped-error — the next look has its rate
        per_second(
            old,
            Look {
                of: drive.identity(),
                counts: look(drive),
            },
            passed,
        )
        .ok()
    });
    let [read_bps, write_bps] = rates.reduce(|a, b| [a[0] + b[0], a[1] + b[1]])?;
    Some(DiskRates { read_bps, write_bps })
}

/// Windows: the rates of all drives, from the counter of each one (`0 C:`, `1 D: E:`). `None` in: the counter can't be read.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn drive_rates(read: Option<Vec<(String, f64)>>, written: Option<Vec<(String, f64)>>) -> Reading<DiskRates> {
    let (Some(read), Some(written)) = (read, written) else {
        return Reading::unavailable("Windows does not tell what the disks read and write");
    };
    let sum = |drives: Vec<(String, f64)>| {
        let own = drives
            .into_iter()
            .filter(|(name, _)| name != "_Total")
            .map(|(_, rate)| rate.max(0.0));
        own.reduce(|a, b| a + b)
    };
    match (sum(read), sum(written)) {
        (Some(read_bps), Some(write_bps)) => Reading::Available(DiskRates { read_bps, write_bps }),
        _ => Reading::unavailable("Measuring (needs two readings)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Its identity; read and written.
    struct Made(u64, (u64, u64));

    impl Drive for Made {
        type Identity = u64;
        fn identity(&self) -> &u64 {
            &self.0
        }
        fn moved(&self) -> (u64, u64) {
            self.1
        }
    }

    #[test]
    fn a_drive_counts_once_and_only_what_it_did_since_the_last_look() {
        const SINCE_THE_START: u64 = 6_000_000_000;
        let at_first = || vec![Made(1, (1_000, 500))];
        let goes_on = || Made(1, (1_200, 540));
        let table = [
            (
                "one drive, whatever volumes it has",
                at_first(),
                vec![goes_on()],
                Some((100.0, 20.0)),
            ),
            (
                "a drive that came is not told with all it did before",
                at_first(),
                vec![goes_on(), Made(2, (SINCE_THE_START, 0))],
                Some((100.0, 20.0)),
            ),
            (
                "it counts from the next look on",
                vec![Made(2, (SINCE_THE_START, 0))],
                vec![Made(2, (SINCE_THE_START + 50, 0))],
                Some((25.0, 0.0)),
            ),
            (
                "a drive that went",
                vec![Made(1, (1_000, 500)), Made(2, (9, 9))],
                vec![goes_on()],
                Some((100.0, 20.0)),
            ),
            ("it came back and counts from nothing", at_first(), vec![Made(1, (3, 3))], None),
            ("another drive in its place", at_first(), vec![Made(3, (SINCE_THE_START, 0))], None),
            ("the first look", vec![], at_first(), None),
        ];
        for (name, before, now, want) in table {
            let rates = rates_between(&before, &now, Duration::from_secs(2));
            assert_eq!(rates.map(|r| (r.read_bps, r.write_bps)), want, "{name}");
        }
    }

    #[test]
    fn windows_drives_are_added_without_their_total() {
        let of = |rates: &[(&str, f64)]| Some(rates.iter().map(|(name, rate)| ((*name).to_string(), *rate)).collect::<Vec<_>>());
        let read = of(&[("0 C:", 10.0), ("1 D: E:", 5.0), ("_Total", 6e9)]);
        let written = of(&[("0 C:", 1.0), ("1 D: E:", 2.0), ("_Total", 6e9)]);
        let both = DiskRates {
            read_bps: 15.0,
            write_bps: 3.0,
        };
        assert_eq!(drive_rates(read.clone(), written), Reading::Available(both));
        assert!(matches!(drive_rates(None, read), Reading::Unavailable(why) if why.contains("does not tell")));
        assert!(matches!(drive_rates(of(&[("_Total", 1.0)]), of(&[])), Reading::Unavailable(why) if why.contains("Measuring")));
    }
}
