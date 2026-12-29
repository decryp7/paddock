//! The hours in which nobody is woken.

/// From when to when nobody is woken, in the local time of the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quiet {
    /// Minutes since midnight.
    from: u16,
    to: u16,
}

impl Quiet {
    /// Reads the setting, such as `23:00-07:00`.
    ///
    /// # Errors
    /// What is allowed.
    pub fn parse(text: &str) -> Result<Quiet, &'static str> {
        let read = || {
            let (from, to) = text.trim().split_once('-')?;
            let (from, to) = (minute(from)?, minute(to)?);
            (from != to).then_some(Quiet { from, to })
        };
        read().ok_or("it can be two different times of the day, such as 23:00-07:00")
    }

    /// Whether the time of day `minute`, in minutes since midnight, lies in them. The first minute does, the last one doesn't.
    pub fn holds(self, minute: u16) -> bool {
        if self.from < self.to {
            (self.from..self.to).contains(&minute)
        } else {
            minute >= self.from || minute < self.to
        }
    }
}

fn minute(text: &str) -> Option<u16> {
    let (hour, minute) = text.trim().split_once(':')?;
    let number = |text: &str, below: u16| {
        let plain = text.len() == 2 && text.bytes().all(|b| b.is_ascii_digit());
        // conformance: dropped-error — two digits are always a number; the caller says what is allowed
        let value: u16 = plain.then(|| text.parse().ok())??;
        (value < below).then_some(value)
    };
    Some(number(hour, 24)? * 60 + number(minute, 60)?)
}
