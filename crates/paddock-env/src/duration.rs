//! A length of time as a person writes it on a command line or in a variable: the one reader of the command-line tools.

use std::time::Duration;

/// The longest time that is read: more is a slip, and an instant plus much more would not fit a clock.
const LONGEST: Duration = Duration::from_secs(365 * 24 * 3600);

/// A length of time such as `500ms`, `90s`, `5m`, `2h` or `1h30m`; a plain number is seconds, and only that may have a fraction.
///
/// # Errors
///
/// What `text` is not, and what to write.
pub fn parse_duration(text: &str) -> Result<Duration, String> {
    const WRITE: &str = "write 90s, 5m, 2h or 1h30m, or a plain number of seconds";
    let bad = || format!("\"{text}\" is not a duration: {WRITE}");
    let long = || format!("\"{text}\" is longer than a year: {WRITE}");
    let t = text.trim();
    let total = if let Ok(secs) = t.parse::<f64>() {
        if !secs.is_finite() || secs < 0.0 {
            return Err(bad());
        }
        Duration::try_from_secs_f64(secs).map_err(|_| long())?
    } else {
        let (mut total, mut rest) = (Duration::ZERO, t);
        while !rest.is_empty() {
            let digits = rest.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?;
            let n: u64 = rest[..digits].parse().map_err(|_| bad())?;
            rest = &rest[digits..];
            let units = [("ms", 1), ("s", 1000), ("m", 60_000), ("h", 3_600_000)];
            let of = |(unit, ms): (&str, u64)| Some((rest.strip_prefix(unit)?, ms));
            let (left, ms) = units.into_iter().find_map(of).ok_or_else(bad)?;
            total = total.saturating_add(Duration::from_millis(n.saturating_mul(ms)));
            rest = left;
        }
        total
    };
    match total {
        _ if t.is_empty() => Err(bad()),
        total if total > LONGEST => Err(long()),
        total => Ok(total),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duration_has_units_or_is_a_plain_number_of_seconds() {
        for (text, ms) in [
            ("250ms", 250),
            ("90s", 90_000),
            ("5m", 300_000),
            ("2h", 7_200_000),
            ("1h30m", 5_400_000),
            ("1m500ms", 60_500),
            ("45", 45_000),
            ("0.5", 500),
            (" 7s ", 7_000),
            ("0", 0),
            ("0m", 0),
            ("8760h", 365 * 24 * 3_600_000),
        ] {
            assert_eq!(
                parse_duration(text),
                Ok(Duration::from_millis(ms)),
                "{text}"
            );
        }
        for bad in [
            "",
            " ",
            "m",
            "5x",
            "1h-",
            "s5",
            "1h30",
            "1.5h",
            "5 m",
            "-1",
            "-5m",
            "+5m",
            "nan",
            "inf",
            "5µs",
            "99999999999999999999h",
        ] {
            let e = parse_duration(bad).unwrap_err();
            assert!(e.contains("is not a duration: write 90s"), "{bad}: {e}");
        }
        for long in ["8761h", "31536001", "1e30", "9999999999999999h"] {
            let e = parse_duration(long).unwrap_err();
            assert!(e.contains("longer than a year: write 90s"), "{long}: {e}");
        }
    }
}
