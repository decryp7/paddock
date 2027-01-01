//! A field for a day and a time. On every system and in every region it is typed and shown as `2027-01-01 15:04`, and the field names its time
//! zone. [`Clock`] writes and reads without a window; [`When`] is the field's state; [`Field::when`] shows it.

use super::Field;
use crate::press;
use crate::text::t;
use crate::theme::Theme;
use gpui::{App, AppContext, Context, Entity, EventEmitter, ParentElement, SharedString, Styled, Subscription, Window, div};
use gpui_kit::component::input::{InputEvent, InputState};
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::{AmbiguousOffset, Offset, TimeZone};

/// How a moment is written and read: in which time zone, and whether with its seconds.
#[derive(Debug, Clone)]
pub struct Clock {
    zone: TimeZone,
    seconds: bool,
}

/// Why a text is no moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrong {
    /// It is not written like `2027-01-01 15:04`.
    Form,
    /// No calendar has this day, no clock this time, or it is too far away to count with.
    Never,
    /// The clock goes forward then and leaves this time out.
    LeftOut,
    /// The clock goes back then, so the time comes twice, at these moments. It needs its offset behind it.
    Twice([Timestamp; 2]),
    /// The offset behind it isn't the one that the zone has then.
    Offset(Offset),
}

impl Clock {
    /// In the computer's time zone, without seconds.
    pub fn here() -> Self {
        Self::of(TimeZone::system())
    }

    /// In this time zone, without seconds.
    pub fn of(zone: TimeZone) -> Self {
        Self { zone, seconds: false }
    }

    /// The same with seconds: `2027-01-01 15:04:05`.
    pub fn with_seconds(mut self) -> Self {
        self.seconds = true;
        self
    }

    /// The name of its time zone, such as `Europe/Berlin`.
    pub fn zone(&self) -> SharedString {
        if let Some(name) = self.zone.iana_name() {
            return name.to_owned().into();
        }
        if self.zone.is_unknown() {
            // Jiff counts in UTC then.
            return t("when-zone-unknown");
        }
        // conformance: dropped-error — a zone with more than one offset has no name here
        self.zone
            .to_fixed_offset()
            .map_or_else(|_| t("when-zone-unnamed"), |offset| format!("UTC{offset}").into())
    }

    /// The moment as text. In the one hour a year that comes twice its offset stands behind it: `2026-10-25 02:30 +01`.
    pub fn write(&self, at: Timestamp) -> String {
        let local = self.zone.to_datetime(at);
        let form = if self.seconds { "%Y-%m-%d %H:%M:%S" } else { "%Y-%m-%d %H:%M" };
        let text = local.strftime(form).to_string();
        match self.zone.to_ambiguous_timestamp(local).offset() {
            AmbiguousOffset::Fold { .. } => format!("{text} {}", self.zone.to_offset(at)),
            AmbiguousOffset::Unambiguous { .. } | AmbiguousOffset::Gap { .. } => text,
        }
    }

    /// The moment that the text names: exactly the form of [`Clock::write`], with spaces around it or without.
    pub fn read(&self, text: &str) -> Result<Timestamp, Wrong> {
        let text = text.trim();
        let (local, offset) = match text.match_indices(' ').nth(1) {
            Some((at, _)) => (&text[..at], Some(&text[at + 1..])),
            None => (text, None),
        };
        let parts = self.parts(local).ok_or(Wrong::Form)?;
        let [year, month, day, hour, minute, second] = parts;
        // At most two digits each, and four for the year.
        let small = |n: i16| i8::try_from(n).map_err(|_| Wrong::Form);
        let local = DateTime::new(year, small(month)?, small(day)?, small(hour)?, small(minute)?, small(second)?, 0);
        let local = local.map_err(|_| Wrong::Never)?;
        let moment = |offset: Offset| offset.to_timestamp(local).map_err(|_| Wrong::Never);
        let is_typed = |known: &Offset| offset == Some(known.to_string().as_str());
        let offset = match self.zone.to_ambiguous_timestamp(local).offset() {
            AmbiguousOffset::Unambiguous { offset: known } if offset.is_none() || is_typed(&known) => known,
            AmbiguousOffset::Unambiguous { offset: known } => return Err(Wrong::Offset(known)),
            AmbiguousOffset::Gap { .. } => return Err(Wrong::LeftOut),
            AmbiguousOffset::Fold { before, .. } if is_typed(&before) => before,
            AmbiguousOffset::Fold { after, .. } if is_typed(&after) => after,
            AmbiguousOffset::Fold { before, .. } if crate::red(46) => before,
            AmbiguousOffset::Fold { before, after } => return Err(Wrong::Twice([moment(before)?, moment(after)?])),
        };
        moment(offset)
    }

    /// Year, month, day, hour, minute and second. Every digit and every sign must stand at its place.
    fn parts(&self, text: &str) -> Option<[i16; 6]> {
        let form = if self.seconds { "0000-00-00 00:00:00" } else { "0000-00-00 00:00" };
        let fits = |(c, f): (u8, u8)| if f == b'0' { c.is_ascii_digit() } else { c == f };
        if text.len() != form.len() || !text.bytes().zip(form.bytes()).all(fits) {
            return None;
        }
        let mut numbers = text.split(['-', ' ', ':']).map(|n| n.parse().ok());
        // Without seconds the last one is 0.
        let mut next = || numbers.next().unwrap_or(Some(0));
        Some([next()?, next()?, next()?, next()?, next()?, next()?])
    }

    /// What is wrong, and what to write instead.
    fn says(&self, wrong: Wrong) -> SharedString {
        match wrong {
            Wrong::Form => t("when-form").replace("{example}", self.example()).into(),
            Wrong::Never => t("when-never"),
            Wrong::LeftOut => t("when-left-out").replace("{zone}", &self.zone()).into(),
            // As they are typed, each with its offset.
            Wrong::Twice([first, second]) => t("when-twice")
                .replace("{first}", &self.write(first))
                .replace("{second}", &self.write(second))
                .into(),
            Wrong::Offset(known) => t("when-offset").replace("{offset}", &known.to_string()).into(),
        }
    }

    fn example(&self) -> &'static str {
        if self.seconds { "2027-01-01 15:04:05" } else { "2027-01-01 15:04" }
    }
}

/// The person set another moment, or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Set(pub Option<Timestamp>);

/// The state of [`Field::when`]. It takes what was typed when the person presses Enter or goes on. What is no moment stays in the field with the
/// reason below it, and the moment before it still holds.
pub struct When {
    clock: Clock,
    at: Option<Timestamp>,
    text: Entity<InputState>,
    wrong: Option<SharedString>,
    _heard: Subscription,
}

impl EventEmitter<Set> for When {}

impl When {
    /// A field with this moment in it, or empty.
    pub fn new(at: Option<Timestamp>, clock: Clock, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let now = at.map_or_else(String::new, |at| clock.write(at));
        let text = cx.new(|cx| InputState::new(window, cx).placeholder(clock.example()).default_value(now));
        let heard = cx.subscribe_in(&text, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                // The person repairs it.
                this.wrong = None;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.take(window, cx),
            // The press on something else took the keyboard. A reason that appears must not move that away before the release.
            InputEvent::Blur => press::after(this, window, cx, Self::take),
            InputEvent::Focus => {}
        });
        Self {
            clock,
            at,
            text,
            wrong: None,
            _heard: heard,
        }
    }

    /// The moment that holds. While [`When::is_wrong`], the field shows something else.
    pub fn at(&self) -> Option<Timestamp> {
        self.at
    }

    /// Whether what stands in the field was refused.
    pub fn is_wrong(&self) -> bool {
        self.wrong.is_some()
    }

    /// Shows another moment, or none. Nobody is told: the program knows.
    pub fn set(&mut self, at: Option<Timestamp>, window: &mut Window, cx: &mut Context<Self>) {
        (self.at, self.wrong) = (at, None);
        self.show(window, cx);
        cx.notify();
    }

    fn written(&self) -> String {
        self.at.map_or_else(String::new, |at| self.clock.write(at))
    }

    fn show(&self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.written();
        self.text.update(cx, |text, cx| text.set_value(now, window, cx));
    }

    fn take(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.text.read(cx).value();
        if typed.trim() == self.written() && !crate::red(47) {
            // Nobody changed it: seconds that the field doesn't show are still there.
            return;
        }
        let read = match typed.trim() {
            "" => Ok(None),
            typed => self.clock.read(typed).map(Some),
        };
        match read {
            Ok(at) => {
                self.at = at;
                self.show(window, cx);
                cx.emit(Set(at));
            }
            Err(wrong) => self.wrong = Some(self.clock.says(wrong)),
        }
        cx.notify();
    }
}

impl Field {
    /// A day and a time. Its time zone stands at its end.
    pub fn when(id: impl Into<SharedString>, label: impl Into<SharedString>, state: &Entity<When>, cx: &App) -> Self {
        let when = state.read(cx);
        let zone = div()
            .flex_none()
            .text_color(Theme::get(cx).colors.text_muted)
            .child(when.clock.zone());
        Self::text(id, label, &when.text, cx).end(zone).wrong(when.wrong.clone())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    fn clock(zone: &str) -> Clock {
        Clock::of(TimeZone::get(zone).unwrap())
    }

    fn at(utc: &str) -> Timestamp {
        utc.parse().unwrap()
    }

    #[test]
    fn a_moment_is_written_in_its_zone_and_read_back() {
        for (zone, moment, text) in [
            ("UTC", "2027-01-01T15:04:00Z", "2027-01-01 15:04"),
            ("Europe/Berlin", "2027-01-01T14:04:00Z", "2027-01-01 15:04"),
            ("America/New_York", "2027-01-01T04:04:00Z", "2026-12-31 23:04"),
            ("Asia/Kolkata", "2027-01-01T00:00:00Z", "2027-01-01 05:30"),
            // The hour that comes twice, both times, and the minutes around it.
            ("Europe/Berlin", "2026-10-24T23:59:00Z", "2026-10-25 01:59"),
            ("Europe/Berlin", "2026-10-25T00:30:00Z", "2026-10-25 02:30 +02"),
            ("Europe/Berlin", "2026-10-25T01:30:00Z", "2026-10-25 02:30 +01"),
            ("Europe/Berlin", "2026-10-25T02:00:00Z", "2026-10-25 03:00"),
            // And the one that is left out.
            ("Europe/Berlin", "2026-03-29T00:59:00Z", "2026-03-29 01:59"),
            ("Europe/Berlin", "2026-03-29T01:00:00Z", "2026-03-29 03:00"),
        ] {
            let clock = clock(zone);
            assert_eq!(clock.write(at(moment)), text);
            assert_eq!(clock.read(text), Ok(at(moment)), "{text}");
            assert_eq!(clock.read(&format!("  {text} ")), Ok(at(moment)), "{text}");
        }
        // The right offset may always stand there.
        assert_eq!(clock("Europe/Berlin").read("2027-01-01 15:04 +01"), Ok(at("2027-01-01T14:04:00Z")));
    }

    #[test]
    fn seconds_only_for_who_asks() {
        let (short, long) = (clock("UTC"), clock("UTC").with_seconds());
        let moment = at("2027-01-01T15:04:05.6Z");
        assert_eq!(
            [short.write(moment), long.write(moment)],
            ["2027-01-01 15:04", "2027-01-01 15:04:05"]
        );
        assert_eq!(long.read("2027-01-01 15:04:05"), Ok(at("2027-01-01T15:04:05Z")));
        assert_eq!(long.read("2027-01-01 15:04"), Err(Wrong::Form));
        assert_eq!(short.read("2027-01-01 15:04:05"), Err(Wrong::Form));
    }

    #[test]
    fn what_is_no_moment_is_refused_and_never_guessed() {
        let berlin = clock("Europe/Berlin");
        let winter = Offset::constant(1);
        let twice = Wrong::Twice([at("2026-10-25T00:30:00Z"), at("2026-10-25T01:30:00Z")]);
        for (text, wrong) in [
            ("", Wrong::Form),
            ("2027-01-01", Wrong::Form),
            ("2027-1-1 15:04", Wrong::Form),
            ("01/02/2027 15:04", Wrong::Form),
            ("2027-01-01T15:04", Wrong::Form),
            ("2027-01-01  15:04", Wrong::Form),
            ("2027-01-01 3:04 PM", Wrong::Form),
            ("+027-01-01 15:04", Wrong::Form),
            ("2027-01-01 1５:04", Wrong::Form),
            ("2027-02-29 15:04", Wrong::Never),
            ("2027-13-01 15:04", Wrong::Never),
            ("2027-01-01 24:00", Wrong::Never),
            ("2027-01-01 15:60", Wrong::Never),
            ("2026-03-29 02:30", Wrong::LeftOut),
            ("2026-03-29 02:30 +01", Wrong::LeftOut),
            ("2026-10-25 02:30", twice),
            ("2026-10-25 02:30 +03", twice),
            ("2027-01-01 15:04 +02", Wrong::Offset(winter)),
            ("2027-01-01 15:04 PM", Wrong::Offset(winter)),
        ] {
            assert_eq!(berlin.read(text), Err(wrong), "{text:?}");
        }
    }

    /// Every text that is refused says what to write.
    #[test]
    fn a_refusal_names_the_way_out() {
        let berlin = clock("Europe/Berlin");
        let of = |text: &str| berlin.says(berlin.read(text).unwrap_err()).to_string();
        assert_eq!(of("tomorrow"), "Write it like 2027-01-01 15:04.");
        assert_eq!(
            of("2026-10-25 02:30"),
            "This time comes twice, because the clock goes back. Write 2026-10-25 02:30 +02 for the first one, or 2026-10-25 02:30 +01 for the second."
        );
        assert_eq!(
            of("2026-03-29 02:30"),
            "Europe/Berlin has no such time: the clock goes forward then. Write an earlier or a later one."
        );
        assert_eq!(of("2027-01-01 15:04 +02"), "The offset is +01 then. Write that, or leave it out.");
    }

    #[test]
    fn the_zone_has_a_name() {
        assert_eq!(clock("Europe/Berlin").zone(), "Europe/Berlin");
        assert_eq!(Clock::of(TimeZone::UTC).zone(), "UTC");
        assert_eq!(Clock::of(TimeZone::fixed(Offset::constant(-3))).zone(), "UTC-03");
        assert_eq!(Clock::of(TimeZone::unknown()).zone(), "UTC, as the computer's zone is not known");
        let rule = TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        assert_eq!(Clock::of(rule).zone(), "Time zone without a name");
    }
}
