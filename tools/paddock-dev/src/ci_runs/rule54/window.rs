//! The nightly's quiet window (user, 2026-12-05; review of `ci rule54`, user decision 305): no dispatch of `ci rule54` starts inside it,
//! and none starts that would still be running when it opens. It is kept in UTC, never in the machine's local time (ER-62: a moved
//! or differently configured PC must give the same answer): the nightly (`.gitea/workflows/nightly.yml`) is one cron at `3 21 * * *`
//! UTC, which is 05:03 at the user's UTC+8, and the window is the hour and a half either side of it (a test reads that cron through the
//! job model's YAML reader and keeps it inside the window, so moving the schedule fails there).
//!
//! The check runs right before every POST that starts work: [`crate::ci_runs::dispatch::Request::quiet`] makes the dispatch
//! ask it after its wait for a free runner (a wait of hours must not end in a dispatch inside the window), and a rerun of failed jobs
//! asks it before its POST.

/// The window in UTC, `((hour, minute) from, (hour, minute) to)`, start included and end excluded: 04:30 to 06:30 at UTC+8.
pub const QUIET_WINDOW_UTC: ((u32, u32), (u32, u32)) = ((20, 30), (22, 30));

/// How long a release run is expected to take when its app declares nothing (`releaseProof.expectedMinutes`).
pub const DEFAULT_EXPECTED_MINUTES: u32 = 60;

const DAY: u32 = 24 * 60;

fn minutes((h, m): (u32, u32)) -> u32 {
    h * 60 + m
}

/// Whether UTC minute-of-day `at` is inside [`QUIET_WINDOW_UTC`].
pub fn in_quiet_window(at: u32) -> bool {
    let (from, to) = (minutes(QUIET_WINDOW_UTC.0), minutes(QUIET_WINDOW_UTC.1));
    at >= from && at < to
}

fn clock(at: u32) -> String {
    format!("{:02}:{:02}", at / 60 % 24, at % 60)
}

/// The text that refuses a start at UTC minute-of-day `now` for a run expected to take `expected` minutes, or `None` when it may start:
/// refused inside the window, and refused when the window opens before the run is expected to end.
pub fn refusal(now: u32, expected: u32) -> Option<String> {
    let now = now % DAY;
    let (from, to) = (minutes(QUIET_WINDOW_UTC.0), minutes(QUIET_WINDOW_UTC.1));
    let window = format!("{} to {} UTC", clock(from), clock(to));
    if in_quiet_window(now) {
        return Some(format!(
            "it is {} UTC, inside the nightly's quiet window {window}: nothing starts now; run it again after {} UTC",
            clock(now),
            clock(to)
        ));
    }
    let until_open = (from + DAY - now) % DAY;
    (until_open < expected).then(|| {
        format!(
            "it is {} UTC and the run is expected to take {expected} min, past the opening of the nightly's quiet window ({window}): it would still be running: start it after {} UTC",
            clock(now),
            clock(to)
        )
    })
}

/// When the window ends, `HH:MM` (UTC): the time a start that waits for it goes on.
pub fn ends_at() -> String {
    clock(minutes(QUIET_WINDOW_UTC.1))
}

/// Whether a run expected to take `expected` minutes can start at any time outside the window (it fits between the window's end and
/// its next opening). One that cannot (a whole day) is refused, never waited for: waiting would never end.
pub fn fits_outside(expected: u32) -> bool {
    let (from, to) = (minutes(QUIET_WINDOW_UTC.0), minutes(QUIET_WINDOW_UTC.1));
    expected <= from + DAY - to
}

/// The source of "now" as a UTC minute-of-day: the port the window is asked through, so a test sets the time (ER-12: no test reads the
/// real clock; the nightly's own run of the tests at 21:08 UTC met the window).
pub type NowUtc = fn() -> u32;

/// A request for the window: how long the run is expected to take, and where the time comes from.
#[derive(Clone, Copy)]
pub struct Quiet {
    /// Minutes the run is expected to take.
    pub expected: u32,
    /// The clock, read right before the POST.
    pub now: NowUtc,
}

impl Quiet {
    /// [`refusal`] at the time this request's clock gives.
    pub fn refusal(&self) -> Option<String> {
        refusal((self.now)(), self.expected)
    }
}

impl std::fmt::Debug for Quiet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Quiet({} min)", self.expected)
    }
}

/// UTC minute-of-day now (the real [`NowUtc`]).
pub fn now_utc() -> u32 {
    let t = jiff::Timestamp::now().to_zoned(jiff::tz::TimeZone::UTC);
    u32::try_from(t.hour()).unwrap_or(0) * 60 + u32::try_from(t.minute()).unwrap_or(0)
}

/// [`refusal`] for the real now.
pub fn refusal_now(expected: u32) -> Option<String> {
    Quiet { expected, now: now_utc }.refusal()
}
