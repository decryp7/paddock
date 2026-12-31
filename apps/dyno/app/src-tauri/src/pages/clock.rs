//! Times of the day and days of the week, as the fields and the tables of the pages write them.

use dyno_core::extras::maintenance::Weekday;

/// The days of the week with their short names.
pub(crate) const DAYS: [(Weekday, &str); 7] = [
    (Weekday::Mon, "Mon"),
    (Weekday::Tue, "Tue"),
    (Weekday::Wed, "Wed"),
    (Weekday::Thu, "Thu"),
    (Weekday::Fri, "Fri"),
    (Weekday::Sat, "Sat"),
    (Weekday::Sun, "Sun"),
];

/// 1320 as "22:00".
pub(crate) fn clock(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// "22:00" as 1320. Also as others write it: "22.00", "10:00 pm", "10:00 p.m.".
pub(crate) fn minute(text: &str) -> Option<u16> {
    let text = text.trim().to_ascii_lowercase();
    let half = |ends: [&str; 2]| ends.iter().find_map(|end| text.strip_suffix(end));
    let (clock, afternoon) = match (half(["am", "a.m."]), half(["pm", "p.m."])) {
        (Some(clock), _) => (clock, Some(false)),
        (_, Some(clock)) => (clock, Some(true)),
        _ => (text.as_str(), None),
    };
    let (hour, minute) = clock.trim_end().split_once([':', '.'])?;
    let number = |text: &str, digits: std::ops::RangeInclusive<usize>| {
        let good = digits.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
        // conformance: dropped-error — it is no time, and the page says so
        good.then(|| text.parse::<u16>().ok()).flatten()
    };
    let (hour, minute) = (number(hour, 1..=2)?, number(minute, 2..=2)?);
    let hour = match afternoon {
        None => (hour < 24).then_some(hour)?,
        // 12 am is midnight, and 12 pm is noon.
        Some(afternoon) => (1..=12).contains(&hour).then_some(hour % 12 + if afternoon { 12 } else { 0 })?,
    };
    (minute < 60).then_some(hour * 60 + minute)
}

/// "Mon to Fri", "Sat, Sun", "Every day".
pub(crate) fn days(days: &[Weekday]) -> String {
    let mut runs: Vec<Vec<&str>> = vec![Vec::new()];
    for (day, name) in DAYS {
        let last = runs.len() - 1;
        if days.contains(&day) {
            runs[last].push(name);
        } else if !runs[last].is_empty() {
            runs.push(Vec::new());
        }
    }
    let words: Vec<String> = runs
        .iter()
        .filter_map(|run| match run.as_slice() {
            [] => None,
            all if all.len() == DAYS.len() => Some("Every day".into()),
            [first, _, .., last] => Some(format!("{first} to {last}")),
            few => Some(few.join(", ")),
        })
        .collect();
    words.join(", ")
}

/// The days of a mask, in which bit 0 is Monday.
pub(crate) fn of_mask(mask: u8) -> Vec<Weekday> {
    let on = DAYS.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0);
    on.map(|(_, (day, _))| *day).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Weekday::*;

    #[test]
    fn times_are_read_and_written_as_a_clock_shows_them() {
        let good = [
            ("22:00", 1320),
            ("2:05", 125),
            (" 00:00 ", 0),
            ("23:59", 1439),
            ("6.30", 390),
            ("6:30 pm", 1110),
            ("6:30PM", 1110),
            ("6:30\u{202f}p.m.", 1110),
            ("6.30 am", 390),
            ("12:00 am", 0),
            ("12:00 pm", 720),
            ("11:59 PM", 1439),
        ];
        for (text, wanted) in good {
            assert_eq!(minute(text), Some(wanted), "{text:?}");
        }
        for text in [
            "",
            "22",
            "24:00",
            "12:60",
            "1:5",
            "+1:00",
            "12:00:00",
            "１２:00",
            "123:00",
            "0:30 am",
            "13:00 pm",
            "18:30 pm",
            "6:30 m",
            "pm",
            "6 pm",
            "6:30 pm am",
        ] {
            assert_eq!(minute(text), None, "{text:?}");
        }
        assert_eq!([0, 125, 1320, 1439].map(clock), ["00:00", "02:05", "22:00", "23:59"]);
    }

    #[test]
    fn days_that_follow_each_other_are_one_word() {
        for (these, wanted) in [
            (&[][..], ""),
            (&[Mon, Tue, Wed, Thu, Fri], "Mon to Fri"),
            (&[Sat, Sun], "Sat, Sun"),
            (&[Mon, Wed, Thu, Fri, Sun], "Mon, Wed to Fri, Sun"),
            (&[Mon, Tue, Wed, Thu, Fri, Sat, Sun], "Every day"),
        ] {
            assert_eq!(days(these), wanted);
        }
    }

    #[test]
    fn a_mask_begins_with_monday() {
        assert_eq!(of_mask(0b001_1111), [Mon, Tue, Wed, Thu, Fri]);
        assert_eq!(of_mask(0b110_0000), [Sat, Sun]);
        assert_eq!(of_mask(0), []);
    }
}
