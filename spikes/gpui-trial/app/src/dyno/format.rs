//! How Dyno's numbers read: its `shared/format.ts`, rule for rule.

const DAY: i64 = 86_400_000;

fn trim_zero(s: String) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// Three significant digits below 100, none above.
fn compact(v: f64) -> String {
    if v >= 100.0 {
        format!("{v:.0}")
    } else if v >= 10.0 {
        trim_zero(format!("{v:.1}"))
    } else {
        trim_zero(format!("{v:.2}"))
    }
}

/// Memory and transfers, in steps of 1024.
pub fn bytes(bytes: f64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let (mut v, mut unit) = (bytes.max(0.0), 0);
    while v >= 1000.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{v:.0} B")
    } else {
        format!("{} {}", compact(v), UNITS[unit])
    }
}

/// Disks and files, in steps of 1000.
pub fn storage(bytes: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut unit) = (bytes.max(0.0), 0);
    while v >= 1000.0 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{v:.0} B")
    } else {
        format!("{} {}", compact(v), UNITS[unit])
    }
}

pub fn rate(bps: f64) -> String {
    format!("{}/s", bytes(bps))
}

/// `0.4%`, `12%`.
pub fn percent(v: f64) -> String {
    if v > 0.0 && v < 10.0 {
        format!("{}%", trim_zero(format!("{v:.1}")))
    } else {
        format!("{v:.0}%")
    }
}

/// `+3`, `−2`, `±0`.
pub fn signed(v: f64) -> String {
    match v.round() as i64 {
        0 => "±0".into(),
        n if n > 0 => format!("+{n}"),
        n => format!("−{}", -n),
    }
}

/// Two units at most: `3 min 20 s`, `12 d 3 h`.
pub fn duration(secs: u64) -> String {
    let two = |a: u64, ua: &str, b: u64, ub: &str| if b > 0 { format!("{a} {ua} {b} {ub}") } else { format!("{a} {ua}") };
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => two(secs / 60, "min", secs % 60, "s"),
        3600..86_400 => two(secs / 3600, "h", secs / 60 % 60, "min"),
        _ => two(secs / 86_400, "d", secs / 3600 % 24, "h"),
    }
}

pub fn ago(at: i64, now: i64) -> String {
    let secs = (now - at).max(0) as f64 / 1000.0;
    let mins = (secs / 60.0).round();
    let hours = (mins / 60.0).round();
    let days = (hours / 24.0).round();
    if secs < 45.0 {
        "just now".into()
    } else if mins < 60.0 {
        format!("{mins} min ago")
    } else if hours < 24.0 {
        format!("{hours} h ago")
    } else if days < 2.0 {
        "yesterday".into()
    } else if days < 30.0 {
        format!("{days} days ago")
    } else {
        let months = (days / 30.0).round();
        format!("{months} month{} ago", if months == 1.0 { "" } else { "s" })
    }
}

pub fn ghz(mhz: u32) -> String {
    if mhz == 0 {
        "—".into()
    } else {
        format!("{:.2} GHz", f64::from(mhz) / 1000.0)
    }
}

/// `14:05`, in UTC: the sample data's zone.
pub fn clock(at: i64) -> String {
    let m = at.div_euclid(60_000);
    format!("{:02}:{:02}", m.div_euclid(60).rem_euclid(24), m.rem_euclid(60))
}

/// `14:05:07.250`, as short as `step` (ms) allows.
pub fn clock_fine(at: i64, step: i64) -> String {
    let s = at.div_euclid(1000).rem_euclid(60);
    match step {
        60_000.. => clock(at),
        1000.. => format!("{}:{s:02}", clock(at)),
        _ => format!("{}:{s:02}.{:03}", clock(at), at.rem_euclid(1000)),
    }
}

/// `22 Sept`, `6 Oct` (British short months, in UTC).
pub fn date(at: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "June", "July", "Aug", "Sept", "Oct", "Nov", "Dec",
    ];
    // Days to a civil date (Howard Hinnant's algorithm), counted from 1 March 0000.
    let z = at.div_euclid(DAY) + 719_468;
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    format!("{day} {}", MONTHS[((mp + 2) % 12) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_as_in_dynos_screenshots() {
        assert_eq!(bytes(4_617_089_845.0), "4.3 GB");
        assert_eq!(bytes(3_378_931_302.0), "3.15 GB");
        assert_eq!(bytes(1023.0 * 1024.0 * 1024.0), "1 GB");
        assert_eq!(storage(224_998_229_167.0), "225 GB");
        assert_eq!(rate(250_609_662.0), "239 MB/s");
        assert_eq!(
            (percent(40.0), percent(6.47), percent(0.0)),
            ("40%".into(), "6.5%".into(), "0%".into())
        );
        assert_eq!(duration(1_048_470), "12 d 3 h");
        assert_eq!((signed(3.0), signed(-7.6), signed(0.2)), ("+3".into(), "−8".into(), "±0".into()));
        let now = 1_792_679_400_000;
        assert_eq!(ago(now - 52 * 60_000, now), "52 min ago");
        assert_eq!(ago(now - 26 * 3_600_000, now), "yesterday");
        assert_eq!(clock(now), "14:30");
        assert_eq!(
            (date(now), date(1_790_087_400_000), date(0)),
            ("22 Oct".into(), "22 Sept".into(), "1 Jan".into())
        );
        assert_eq!(clock_fine(now + 7250, 1), "14:30:07.250");
    }
}
