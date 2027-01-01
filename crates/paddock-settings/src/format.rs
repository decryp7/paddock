//! In which unit a time or a size is typed, and how it is written. [`FieldKind::measure`] is the one place that decides it, for the field in a
//! window and for every message about it.

use crate::schema::FieldKind;

const TIMES: &[(u64, &str)] = &[(3_600_000, "h"), (60_000, "min"), (1000, "s"), (1, "ms")];
const SIZES: &[(u64, &str)] = &[
    (1 << 30, "GB"),
    (1 << 20, "MB"),
    (1 << 10, "KB"),
    (1, "bytes"),
];

/// From nothing up, a unit must leave at least so many whole values: a pause of up to a minute is typed in seconds, not in minutes.
const STEPS: u64 = 10;

/// The unit that a time or a size is typed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measure {
    /// How many of the stored milliseconds or bytes it is.
    pub size: u64,
    /// Its name, such as `min`.
    pub name: &'static str,
    units: &'static [(u64, &'static str)],
}

impl Measure {
    /// For times between these milliseconds.
    pub(crate) fn of_times(least: u64, most: u64) -> Self {
        Self::of(TIMES, least, most)
    }

    /// For sizes between these bytes.
    pub(crate) fn of_sizes(least: u64, most: u64) -> Self {
        Self::of(SIZES, least, most)
    }

    /// The largest unit that both limits are whole in. Nothing is whole in every unit, so the largest value decides then.
    fn of(units: &'static [(u64, &'static str)], least: u64, most: u64) -> Self {
        let fits = |size: u64| {
            let is_big_enough = if least == 0 {
                (most / size >= STEPS || crate::red(1))
            } else {
                least >= size
            };
            is_big_enough && least.is_multiple_of(size) && most.is_multiple_of(size)
        };
        // The last one is 1, and everything is whole in that.
        let found = units.iter().find(|(size, _)| fits(*size)).or(units.last());
        let (size, name) = found.copied().unwrap_or((1, ""));
        Self { size, name, units }
    }

    /// `n` milliseconds or bytes in the largest unit that they are whole in: `90 s`, `1 h`, `10 MB`. Nothing at all has the unit that it is
    /// typed in: `0 s`.
    pub fn amount(&self, n: u64) -> String {
        let whole = self
            .units
            .iter()
            .find(|(size, _)| n >= *size && n.is_multiple_of(*size));
        whole.map_or_else(
            || format!("0 {}", self.name),
            |(size, name)| format!("{} {name}", n / size),
        )
    }
}

impl FieldKind {
    /// The unit of a time or a size. `None` for every other kind.
    pub fn measure(&self) -> Option<Measure> {
        match self {
            Self::Duration { min_ms, max_ms, .. } => Some(Measure::of_times(*min_ms, *max_ms)),
            Self::Size {
                min_bytes,
                max_bytes,
            } => Some(Measure::of_sizes(*min_bytes, *max_bytes)),
            _ => None,
        }
    }

    /// What 0 means, when that has a name of its own, such as "No pause".
    pub fn zero(&self) -> Option<&str> {
        match self {
            Self::Duration { zero, .. } => zero.as_deref(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_amount_has_the_largest_whole_unit() {
        let time = Measure::of_times(0, 30_000);
        let of = [0, 1500, 90_000, 120_000, 7_200_000].map(|ms| time.amount(ms));
        assert_eq!(of, ["0 s", "1500 ms", "90 s", "2 min", "2 h"]);
        let size = Measure::of_sizes(0, 9000);
        let of = [0, 1000, 2048, 10 << 20, 3 << 30].map(|bytes| size.amount(bytes));
        assert_eq!(of, ["0 bytes", "1000 bytes", "2 KB", "10 MB", "3 GB"]);
    }

    /// The two limits, and the unit that the field is typed in.
    #[test]
    fn from_nothing_up_the_largest_value_decides_the_unit() {
        for (least, most, name) in [
            (0, 1000, "ms"),
            (0, 1500, "ms"),
            (0, 30_000, "s"),
            (0, 60_000, "s"),
            (0, 3_600_000, "min"),
            (0, 86_400_000, "h"),
            (0, 0, "ms"),
            (3_600_000, 86_400_000, "h"),
            (60_000, 3_600_000, "min"),
            (5000, 600_000, "s"),
            (100, 10_000, "ms"),
        ] {
            assert_eq!(
                Measure::of_times(least, most).name,
                name,
                "{least} to {most} ms"
            );
        }
        for (least, most, name) in [
            (0, 9000, "bytes"),
            (0, 1 << 30, "MB"),
            (1 << 20, 1 << 30, "MB"),
        ] {
            assert_eq!(
                Measure::of_sizes(least, most).name,
                name,
                "{least} to {most} bytes"
            );
        }
    }
}
