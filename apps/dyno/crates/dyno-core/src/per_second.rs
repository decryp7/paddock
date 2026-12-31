//! Two looks at a counter become a rate. Whatever counts since a start (a drive, a network interface, a process, the graphics chip, a counter
//! of the system) goes through [`per_second`].

use std::fmt;
use std::time::Duration;

/// Counters of one thing as one look found them.
#[derive(Debug, Clone, Copy)]
pub struct Look<'a, K: ?Sized, const N: usize> {
    /// What they were counted of, by an identity that the next thing in its place doesn't have: a process with its start, not its number.
    pub of: &'a K,
    /// The counts. Bytes and nanoseconds stay exact up to 2^53.
    pub counts: [f64; N],
}

/// Why two looks give no rate. Never a zero in its place: that would say that nothing happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoRate {
    /// There was no look before. What was counted by then took an unknown time.
    First,
    /// The look before was at something else.
    Another,
    /// A counter began again.
    WentBack,
    /// No time passed.
    NoTime,
}

impl fmt::Display for NoRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            NoRate::First => "A rate needs two readings; the next one will show it.",
            NoRate::Another => "This was not here at the last reading; the next reading will show the rate.",
            NoRate::WentBack => "The counter restarted; the next reading will show the rate.",
            NoRate::NoTime => "Two readings arrived at the same moment.",
        })
    }
}

/// How much was counted each second between two looks that are `passed` apart.
///
/// # Errors
/// The two looks can't be compared.
pub fn per_second<K: PartialEq + ?Sized, const N: usize>(
    before: Option<Look<'_, K, N>>,
    now: Look<'_, K, N>,
    passed: Duration,
) -> Result<[f64; N], NoRate> {
    let before = before.ok_or(NoRate::First)?;
    if before.of != now.of {
        return Err(NoRate::Another);
    }
    if passed.is_zero() {
        return Err(NoRate::NoTime);
    }
    let mut rates = [0.0; N];
    for (rate, (old, new)) in rates.iter_mut().zip(before.counts.into_iter().zip(now.counts)) {
        let grew = new - old;
        if grew.is_nan() || grew < 0.0 {
            return Err(NoRate::WentBack);
        }
        *rate = grew / passed.as_secs_f64();
    }
    Ok(rates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_looks_that_can_be_compared_are_a_rate_and_no_others() {
        const SINCE_THE_START: f64 = 6e9;
        let look = |of, a, b| Look { of, counts: [a, b] };
        let table = [
            (
                "both grew",
                Some(look("a", 1_000.0, 10.0)),
                look("a", 1_400.0, 30.0),
                2,
                Ok([200.0, 10.0]),
            ),
            (
                "nothing happened",
                Some(look("a", 5.0, 5.0)),
                look("a", 5.0, 5.0),
                2,
                Ok([0.0, 0.0]),
            ),
            ("the first look", None, look("a", SINCE_THE_START, 0.0), 2, Err(NoRate::First)),
            (
                "another in its place",
                Some(look("a", 1.0, 1.0)),
                look("b", SINCE_THE_START, 1.0),
                2,
                Err(NoRate::Another),
            ),
            (
                "one began again",
                Some(look("a", 9.0, 9.0)),
                look("a", 10.0, 3.0),
                2,
                Err(NoRate::WentBack),
            ),
            (
                "no number",
                Some(look("a", 9.0, 9.0)),
                look("a", f64::NAN, 9.0),
                2,
                Err(NoRate::WentBack),
            ),
            (
                "no time passed",
                Some(look("a", 1.0, 1.0)),
                look("a", 2.0, 2.0),
                0,
                Err(NoRate::NoTime),
            ),
        ];
        for (name, before, now, secs, want) in table {
            assert_eq!(per_second(before, now, Duration::from_secs(secs)), want, "{name}");
        }
    }
}
