//! Numbers, sizes and dates as the system's setting for formats asks.

use gpui::{App, Global};
use icu_datetime::fieldsets::{T, YMD, YMDT};
use icu_datetime::input::{Date, DateTime, Time};
use icu_datetime::{DateTimeFormatter, NoCalendarFormatter};
use icu_decimal::DecimalFormatter;
use icu_decimal::input::Decimal;
use icu_locale_core::Locale;
use jiff::civil;
use system::Formats;

mod system;

/// Which thousand a size counts in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Thousand {
    /// 1000, as file managers count disks and files.
    Storage,
    /// 1024, as systems count memory.
    Memory,
}

/// How the user's region writes numbers, sizes and dates.
pub struct Region {
    /// The region of the dates.
    name: String,
    number: DecimalFormatter,
    date: DateTimeFormatter<YMD>,
    time: NoCalendarFormatter<T>,
    seconds: NoCalendarFormatter<T>,
    date_time: DateTimeFormatter<YMDT>,
}

impl Global for Region {}

/// Why a region can't be used.
#[derive(Debug)]
pub struct UnknownRegion(String);

impl std::fmt::Display for UnknownRegion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the region {:?} can't be used; write it like en-GB", self.0)
    }
}

impl std::error::Error for UnknownRegion {}

impl Region {
    /// The region with this name, such as `en-GB`.
    pub fn new(name: &str) -> Result<Self, UnknownRegion> {
        Self::of(name, name)
    }

    /// Numbers of one region and dates of another: Linux has a setting for each.
    fn of(numbers: &str, dates: &str) -> Result<Self, UnknownRegion> {
        let read = |name: &str| name.parse::<Locale>().map_err(|_| UnknownRegion(name.to_owned()));
        let (number, locale) = (read(numbers)?, read(dates)?);
        let unknown = |_| UnknownRegion(dates.to_owned());
        Ok(Self {
            name: locale.to_string(),
            number: DecimalFormatter::try_new((&number).into(), Default::default()).map_err(|_| UnknownRegion(numbers.to_owned()))?,
            date: DateTimeFormatter::try_new((&locale).into(), YMD::medium()).map_err(unknown)?,
            time: NoCalendarFormatter::try_new((&locale).into(), T::hm()).map_err(unknown)?,
            seconds: NoCalendarFormatter::try_new((&locale).into(), T::hms()).map_err(unknown)?,
            date_time: DateTimeFormatter::try_new((&locale).into(), YMD::medium().with_time_hm()).map_err(unknown)?,
        })
    }

    /// The region in use. [`crate::init`] takes the system's.
    pub fn get(cx: &App) -> &Region {
        cx.global()
    }

    /// The region of the system's setting for formats, which is not its language. A line in the log says when that isn't known.
    pub(crate) fn of_system() -> Self {
        let (region, unknown) = Self::choose(&system::formats(), sys_locale::get_locale());
        if let Some(why) = unknown {
            log::warn!("{why}");
        }
        region
    }

    /// The region for what the system answers. When a format isn't known, the language stands in, and then British English; the second value
    /// says so.
    fn choose(formats: &Formats, language: Option<String>) -> (Self, Option<String>) {
        let usable = |answer: &Option<String>| answer.as_deref().and_then(system::name).filter(|n| Self::new(n).is_ok());
        let [numbers, dates] = [&formats.numbers, &formats.dates].map(usable);
        let known = numbers.is_some() && dates.is_some();
        let instead = usable(&language).unwrap_or_else(|| "en-GB".into());
        let why = (!known).then(|| format!("the system's formats are not known ({formats:?}); {instead} is used"));
        let [numbers, dates] = [numbers, dates].map(|n| n.unwrap_or_else(|| instead.clone()));
        // Each name was tried above.
        (Self::of(&numbers, &dates).unwrap_or_else(|_| Self::british()), why)
    }

    #[expect(
        clippy::expect_used,
        reason = "the name is written here and the data is part of the program; a test makes it"
    )]
    pub(crate) fn british() -> Self {
        Self::new("en-GB").expect("en-GB is a region")
    }

    /// Its name, such as `en-GB`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// A number with this many digits behind the decimal sign; `–` when it is no number.
    pub fn number(&self, value: f64, digits: usize) -> String {
        // The text of a finite number is always read.
        let read = |v: f64| {
            let text = format!("{v:.digits$}");
            // -0.004 with two digits is 0.00, without a sign.
            let zero = !text.contains(|c: char| ('1'..='9').contains(&c));
            text.trim_start_matches(if zero { "-" } else { "" }).parse::<Decimal>().ok()
        };
        let Some(value) = value.is_finite().then_some(value).and_then(read) else {
            return "–".into();
        };
        self.number.format(&value).to_string()
    }

    /// A size in the unit that leaves one to three digits in front: `17.1 GB`.
    pub fn size(&self, bytes: u64, thousand: Thousand) -> String {
        const UNITS: [&str; 7] = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
        let step = match thousand {
            Thousand::Storage => 1000.0,
            Thousand::Memory => 1024.0,
        };
        let (mut value, mut unit) = (bytes as f64, 0);
        // 999.5 would read 1000.
        while value >= 999.5 && unit + 1 < UNITS.len() {
            value /= step;
            unit += 1;
        }
        format!("{}\u{a0}{}", self.number(value, digits(value, unit)), UNITS[unit])
    }

    /// A day: `30 Dec 2026`. `–` for a day that no calendar here holds.
    pub fn date(&self, day: civil::Date) -> String {
        iso(day).map_or_else(|| "–".into(), |d| self.date.format(&d).to_string())
    }

    /// A time of day, without seconds.
    pub fn time(&self, time: civil::Time) -> String {
        self.time.format(&clock(time)).to_string()
    }

    /// A time of day with its seconds.
    pub fn time_with_seconds(&self, time: civil::Time) -> String {
        self.seconds.format(&clock(time)).to_string()
    }

    /// A day and a time, in the time zone of the value given.
    pub fn date_time(&self, at: civil::DateTime) -> String {
        let format = |date| {
            let at = DateTime {
                date,
                time: clock(at.time()),
            };
            self.date_time.format(&at).to_string()
        };
        iso(at.date()).map_or_else(|| "–".into(), format)
    }
}

/// Three digits that say something: 1.25, 17.1, 640. Zeros at the end go.
fn digits(value: f64, unit: usize) -> usize {
    let most: usize = match value {
        _ if unit == 0 => 0,
        v if v >= 99.95 => 0,
        v if v >= 9.995 => 1,
        _ => 2,
    };
    let hundredths = (value * 10f64.powi(most as i32)).round() as u64;
    match hundredths {
        n if most == 2 && n % 100 == 0 => 0,
        n if n % 10 == 0 => most.saturating_sub(1),
        _ => most,
    }
}

fn iso(day: civil::Date) -> Option<Date<icu_calendar::Iso>> {
    let part = |v: i8| u8::try_from(v).ok();
    // conformance: dropped-error — a day that this calendar cannot hold is the answer None
    Date::try_new_iso(day.year().into(), part(day.month())?, part(day.day())?).ok()
}

fn clock(time: civil::Time) -> Time {
    let part = |v: i8| u8::try_from(v).unwrap_or_default();
    // conformance: dropped-error — a time of jiff is always a time of day, so the start of the day is never taken
    Time::try_new(part(time.hour()), part(time.minute()), part(time.second()), 0).unwrap_or(Time::start_of_day())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_dates_follow_the_formats_and_not_the_language() {
        let at = date(2026, 12, 30).at(15, 4, 0, 0);
        let of = |numbers: &str, dates: &str, language: &str| {
            let some = |s: &str| (!s.is_empty()).then(|| s.to_owned());
            let formats = Formats {
                numbers: some(numbers),
                dates: some(dates),
            };
            let (r, why) = Region::choose(&formats, some(language));
            (r.number(1234.5, 1), r.date(at.date()), why.is_none())
        };
        let (german, british) = (("1.234,5", "30.12.2026"), ("1,234.5", "30 Dec 2026"));
        let table = [
            // Windows, macOS and Linux; the last with one setting for each.
            (("de-DE", "de-DE", "en-US"), german, true),
            (("de_DE", "de_DE", "en-US"), german, true),
            (("de_DE.UTF-8", "en_GB.UTF-8", "en-US"), ("1.234,5", "30 Dec 2026"), true),
            // English as the language and Germany as the region, as macOS writes it in two ways.
            (("en_DE", "en_DE", "en-US"), ("1.234,5", "30 Dec 2026"), true),
            (("en_US@rg=dezzzz", "en_US@rg=dezzzz", "en-US"), ("1.234,5", "30 Dec 2026"), true),
            (("en_GB@calendar=gregorian", "en_GB@calendar=gregorian", "de"), british, true),
            // Not known: the language, then British English.
            (("", "", "de-DE"), german, false),
            (("C", "C.UTF-8", "de-DE"), german, false),
            (("de_DE", "POSIX", "en-GB"), ("1.234,5", "30 Dec 2026"), false),
            (("not a region", "", ""), british, false),
        ];
        for ((numbers, dates, language), (number, day), known) in table {
            let want = (number.to_owned(), day.to_owned(), known);
            assert_eq!(of(numbers, dates, language), want, "{numbers:?}, {dates:?}, {language:?}");
        }
    }

    #[test]
    fn zero_has_no_sign() {
        let r = Region::british();
        let of = [(-0.004, 2), (-0.0, 0), (-0.4, 0), (-0.006, 2)].map(|(v, digits)| r.number(v, digits));
        assert_eq!(of, ["0.00", "0", "0", "-0.01"]);
    }
    use jiff::civil::date;

    #[test]
    fn a_region_writes_numbers_its_own_way() {
        let of = |name: &str| {
            let r = Region::new(name).unwrap();
            [
                r.number(1_234_567.891, 2),
                r.number(-0.5, 1),
                r.size(17_100_000_000, Thousand::Storage),
            ]
        };
        assert_eq!(of("en-GB"), ["1,234,567.89", "-0.5", "17.1\u{a0}GB"]);
        assert_eq!(of("de-DE"), ["1.234.567,89", "-0,5", "17,1\u{a0}GB"]);
        assert_eq!(Region::british().number(f64::NAN, 0), "–");
    }

    #[test]
    fn a_region_writes_days_and_times_its_own_way() {
        let at = date(2026, 12, 30).at(15, 4, 5, 0);
        let of = |name: &str| {
            let r = Region::new(name).unwrap();
            [r.date(at.date()), r.time(at.time()), r.date_time(at)]
        };
        let seconds = |name: &str| Region::new(name).unwrap().time_with_seconds(at.time());
        assert_eq!(["de-DE", "en-US"].map(seconds), ["15:04:05", "3:04:05\u{202f}PM"]);
        assert_eq!(of("en-GB"), ["30 Dec 2026", "15:04", "30 Dec 2026, 15:04"]);
        assert_eq!(of("de-DE"), ["30.12.2026", "15:04", "30.12.2026, 15:04"]);
        assert_eq!(of("en-US"), ["Dec 30, 2026", "3:04\u{202f}PM", "Dec 30, 2026, 3:04\u{202f}PM"]);
    }

    #[test]
    fn a_size_has_at_most_three_digits() {
        let r = Region::british();
        let of = |bytes, thousand| r.size(bytes, thousand).replace('\u{a0}', " ");
        let storage = [0, 999, 1000, 1250, 1_200_000, 99_950_000, 999_499_999, 999_500_000, u64::MAX].map(|b| of(b, Thousand::Storage));
        assert_eq!(
            storage,
            ["0 B", "999 B", "1 KB", "1.25 KB", "1.2 MB", "100 MB", "999 MB", "1 GB", "18.4 EB"]
        );
        let memory = [1023, 1024, 1536, 16 << 30].map(|b| of(b, Thousand::Memory));
        assert_eq!(memory, ["1 KB", "1 KB", "1.5 KB", "16 GB"]);
    }

    #[test]
    fn a_name_that_is_no_region_is_refused() {
        for wrong in ["", "C", "en GB", "not a region"] {
            assert!(Region::new(wrong).is_err(), "{wrong:?}");
        }
    }
}
