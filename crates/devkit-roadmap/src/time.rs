//! Times: written with the local offset, compared in seconds.

use paddock_env::clock::Clock;
use toml::value::Datetime;

/// The moment of one command.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Now {
    /// Seconds since the Unix epoch.
    pub secs: i64,
    /// Seconds the local time is ahead of UTC.
    pub offset: i64,
    /// The moment as it is written in the files.
    pub at: Datetime,
    /// The local day as it is written in the files.
    pub today: Datetime,
}

impl Now {
    /// The moment `clock` shows, in the machine's time zone.
    ///
    /// # Errors
    ///
    /// When the clock is outside the range of a calendar date.
    pub fn read(clock: &dyn Clock) -> Result<Now, String> {
        Now::in_zone(clock, jiff::tz::TimeZone::system())
    }

    /// [`Now::read`] in the zone `zone` (a test names one).
    ///
    /// # Errors
    ///
    /// When the clock is outside the range of a calendar date.
    pub fn in_zone(clock: &dyn Clock, zone: jiff::tz::TimeZone) -> Result<Now, String> {
        let secs = i64::try_from(clock.unix_secs()).map_err(|e| e.to_string())?;
        let local = jiff::Timestamp::from_second(secs)
            .map_err(|e| e.to_string())?
            .to_zoned(zone);
        let read = |form: &str| {
            local
                .strftime(form)
                .to_string()
                .parse::<Datetime>()
                .map_err(|e| format!("the time of this machine cannot be written: {e}"))
        };
        Ok(Now {
            secs,
            offset: i64::from(local.offset().seconds()),
            at: read("%Y-%m-%dT%H:%M:%S%:z")?,
            today: read("%Y-%m-%d")?,
        })
    }

    /// `at` for a person: a moment to the minute by the clock of this `now`, a day as it is.
    pub(crate) fn shown(&self, at: &Datetime) -> String {
        match moment(at) {
            Some(secs) => self.minute(secs),
            None => at.to_string(),
        }
    }

    /// The moment `secs` to the minute, by the clock of this `now`.
    pub(crate) fn minute(&self, secs: i64) -> String {
        match jiff::Timestamp::from_second(secs.saturating_add(self.offset)) {
            Ok(local) => local.strftime("%Y-%m-%d %H:%M").to_string(),
            // conformance: dropped-error — a number that is no moment is shown as the number it is
            Err(_) => format!("{secs} s since 1970"),
        }
    }

    /// The zone of this `now`: `UTC`, `UTC+8`, `UTC-3:30`.
    pub(crate) fn zone(&self) -> String {
        let (hours, minutes) = (self.offset.abs() / 3_600, self.offset.abs() % 3_600 / 60);
        let sign = if self.offset < 0 { '-' } else { '+' };
        match (hours, minutes) {
            (0, 0) => "UTC".into(),
            (h, 0) => format!("UTC{sign}{h}"),
            (h, m) => format!("UTC{sign}{h}:{m:02}"),
        }
    }

    /// The local day `secs` falls on, as a count of days.
    pub(crate) fn day_of(&self, secs: i64) -> i64 {
        (secs + self.offset).div_euclid(DAY)
    }

    /// How long ago `at` was; `None` when it is no moment.
    pub(crate) fn since(&self, at: &Datetime) -> Option<i64> {
        Some((self.secs - seconds(at, self.offset)?).max(0))
    }
}

pub(crate) const DAY: i64 = 86_400;

/// The moment `at` names in seconds: a full time with its offset, or the start of a plain date in the zone `offset` ahead of UTC.
/// `None` for a time without a date or without an offset.
pub(crate) fn seconds(at: &Datetime, offset: i64) -> Option<i64> {
    if at.date.is_some() && at.time.is_none() && at.offset.is_none() {
        let midnight: jiff::Timestamp = format!("{at}T00:00:00Z").parse().ok()?;
        return Some(midnight.as_second() - offset);
    }
    let moment: jiff::Timestamp = at.to_string().parse().ok()?;
    Some(moment.as_second())
}

/// The moment `at` names, in seconds since the Unix epoch; `None` for a day alone, which is no moment.
pub fn moment(at: &Datetime) -> Option<i64> {
    at.time.and_then(|_| seconds(at, 0))
}

/// A length of time as a person says it: `5 min`, `3 h`, `2 d`.
pub fn length(secs: i64) -> String {
    match secs {
        ..3_600 => format!("{} min", secs.max(0) / 60),
        3_600..DAY => format!("{} h", secs / 3_600),
        _ => format!("{} d", secs / DAY),
    }
}

/// A length of time with its smaller part too: `45 min`, `3 h 20 min`, `2 d 4 h`. Nothing at all can also be two commands at one moment.
pub(crate) fn spent(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        let none = if secs == 0 { ", or none" } else { "" };
        return format!("under a minute{none}");
    }
    let (days, hours, minutes) = (secs / DAY, secs % DAY / 3_600, secs % 3_600 / 60);
    match (days, hours, minutes) {
        (0, 0, m) => format!("{m} min"),
        (0, h, 0) => format!("{h} h"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, 0, _) => format!("{d} d"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}
