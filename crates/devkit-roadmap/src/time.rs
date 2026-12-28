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
