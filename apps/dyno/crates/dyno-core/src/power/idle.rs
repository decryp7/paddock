//! Idle and timed actions (ADR 0032 section 4, 8 and 10), pure. A sleep, hibernate or shut down that the person asked for in
//! advance: after the computer has been truly idle for a while, or at a time of day. Off by default, never forced (the OS's
//! normal path; an app with unsaved work may stop a shutdown), and every decision is a typed value the agent logs.
//!
//! The rules that make a wrong action unlikely: **unknown is busy** (an input the OS cannot give blocks the action, and the
//! page says which); a **countdown** with Cancel before anything happens; at zero **every input is read once more** and the
//! action runs only if all still pass; **one attempt per idle period** (after a cancel, an action or a failure the rule
//! re-arms only after new activity); `ac_only` is re-checked at zero.
//!
//! A countdown never catches up. At each look it asks whether what it is from is still wanted, whether time went by as it should since the
//! last look, whether it is in time, and, when open work can be lost, whether the warning stood in a window. One "no" ends it.

use super::planned::GRACE_MS;
use super::timed::{Order, TimedEnd, TimedRun, TimedSettings, TimedSnooze, TimedView, TimedWait};
use crate::metrics::Reading;
use crate::time::{Timestamp, MINUTE, SECOND};
use serde::{Deserialize, Serialize};

/// The shortest countdown, in seconds.
pub const MIN_COUNTDOWN_SECS: u32 = 30;
/// The longest countdown, in seconds.
pub const MAX_COUNTDOWN_SECS: u32 = 600;
/// The shortest and longest time without anybody at the computer, in seconds.
pub const AFTER_SECS: (u32, u32) = (60, 24 * 3600);
/// The smallest and largest rate of a disk or the network that can be a limit, in bytes per second.
pub const LIMIT_BYTES: (u64, u64) = (1024, 10 << 30);
/// At most this many programs keep the computer from acting.
pub const MAX_PROGRAMS: usize = 16;
/// How long after asking the agent waits before it says "it did not happen".
pub const ACT_WAIT_SECS: i64 = 120;
/// When the clock and the steady time between two looks differ by more than this, the computer slept or its clock was set.
pub const MAX_JUMP_MS: i64 = 5 * SECOND;
/// The longest time between two looks at a countdown. After a longer one nobody knows what happened meanwhile.
pub const MAX_PAUSE_MS: i64 = 60 * SECOND;
/// A countdown that is looked at later than this after its end is missed.
pub const MAX_LATE_MS: i64 = 10 * SECOND;
/// A warning counts as shown when the person has at least this long to answer it.
pub const MIN_SHOWN_MS: i64 = 15 * SECOND;

/// What to do to the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IdleAction {
    /// Sleep.
    Sleep,
    /// Hibernate.
    Hibernate,
    /// Shut down, the normal way (apps may object).
    ShutDown,
}

impl IdleAction {
    /// The verb for messages ("sleep", "hibernate", "shut down").
    pub fn verb(self) -> &'static str {
        match self {
            IdleAction::Sleep => "sleep",
            IdleAction::Hibernate => "hibernate",
            IdleAction::ShutDown => "shut down",
        }
    }
}

/// What keeps the computer from acting. Each is a switch; the ones with a limit are off when the limit is `None`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Exceptions {
    /// Audio is playing.
    pub audio: bool,
    /// A full-screen app or a presentation is showing.
    pub full_screen: bool,
    /// Another program asked the computer to stay awake (power assertions, power requests, inhibitors).
    pub other_stay_awake: bool,
    /// CPU above this percentage.
    pub cpu_pct: Option<f32>,
    /// Disk above this many bytes per second.
    pub disk_bytes_per_s: Option<u64>,
    /// Network above this many bytes per second.
    pub net_bytes_per_s: Option<u64>,
    /// A program with one of these names is running (empty: off).
    pub programs: Vec<String>,
}

impl Default for Exceptions {
    fn default() -> Self {
        Self {
            audio: true,
            full_screen: true,
            other_stay_awake: true,
            cpu_pct: Some(50.0),
            disk_bytes_per_s: Some(5 * 1024 * 1024),
            net_bytes_per_s: Some(500 * 1024),
            programs: Vec::new(),
        }
    }
}

/// The idle rule (ADR 0032 section 9, `power.idle.*`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IdleSettings {
    /// On: acts on the machine, so off by default.
    pub enabled: bool,
    /// What to do.
    pub action: IdleAction,
    /// How long the computer must be idle first, in seconds.
    pub after_secs: u32,
    /// The warning before acting, in seconds.
    pub countdown_secs: u32,
    /// Only while plugged in (re-checked at zero).
    pub ac_only: bool,
    /// What blocks it.
    pub exceptions: Exceptions,
}

impl Default for IdleSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            action: IdleAction::Sleep,
            after_secs: 30 * 60,
            countdown_secs: 60,
            ac_only: true,
            exceptions: Exceptions::default(),
        }
    }
}

impl IdleSettings {
    /// Every value in range.
    pub fn normalised(mut self) -> Self {
        self.after_secs = self.after_secs.clamp(AFTER_SECS.0, AFTER_SECS.1);
        self.countdown_secs = self.countdown_secs.clamp(MIN_COUNTDOWN_SECS, MAX_COUNTDOWN_SECS);
        let e = &mut self.exceptions;
        e.cpu_pct = e.cpu_pct.filter(|v| v.is_finite()).map(|v| v.clamp(1.0, 100.0));
        e.disk_bytes_per_s = e.disk_bytes_per_s.map(|v| v.clamp(LIMIT_BYTES.0, LIMIT_BYTES.1));
        e.net_bytes_per_s = e.net_bytes_per_s.map(|v| v.clamp(LIMIT_BYTES.0, LIMIT_BYTES.1));
        e.programs = e
            .programs
            .iter()
            .map(|p| p.trim().chars().take(256).collect::<String>())
            .filter(|p| !p.is_empty())
            .take(MAX_PROGRAMS)
            .collect();
        self
    }
}

/// What blocks, in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BlockerKind {
    /// Audio is playing.
    Audio,
    /// A full-screen app or presentation.
    FullScreen,
    /// Another program asked the computer to stay awake.
    StayAwake,
    /// CPU busy.
    Cpu,
    /// Disk busy.
    Disk,
    /// Network busy.
    Network,
    /// A program the person named is running.
    Program,
    /// On battery while the rule says plugged in only.
    Battery,
}

/// One reason the action waits: either it holds, or Dyno cannot tell (which blocks too, and says why).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Blocker {
    /// What.
    pub kind: BlockerKind,
    /// The words for the page and the log (no user content beyond a program or app name the person chose or the OS reports).
    pub reason: String,
    /// True when this is "Dyno cannot tell", false when it is a reading.
    pub cant_tell: bool,
}

/// What the machine reads at each tick. `Unavailable` is "Dyno cannot tell" with the OS's reason.
#[derive(Debug, Clone, PartialEq)]
pub struct IdleInputs {
    /// Seconds since the last keyboard or mouse input.
    pub idle_secs: Reading<u64>,
    /// Whether the computer runs on battery (no battery reads as plugged in).
    pub on_battery: Reading<bool>,
    /// Whether audio is playing.
    pub audio: Reading<bool>,
    /// Whether a full-screen app or presentation shows.
    pub full_screen: Reading<bool>,
    /// The names of the other programs that asked the computer to stay awake.
    pub stay_awake: Reading<Vec<String>>,
    /// CPU load, 0 to 100.
    pub cpu_pct: Reading<f32>,
    /// Disk bytes per second.
    pub disk_bps: Reading<f64>,
    /// Network bytes per second.
    pub net_bps: Reading<f64>,
    /// The running programs' file names.
    pub programs: Reading<Vec<String>>,
}

fn cant(kind: BlockerKind, what: &str, reason: &str) -> Blocker {
    Blocker {
        kind,
        reason: format!("Dyno cannot tell whether {what}: {reason}"),
        cant_tell: true,
    }
}

fn holds(kind: BlockerKind, reason: String) -> Blocker {
    Blocker {
        kind,
        reason,
        cant_tell: false,
    }
}

/// Everything that keeps the idle action from running now, for the rule `s`. Empty means every input passes and is known.
pub fn blockers(s: &IdleSettings, i: &IdleInputs) -> Vec<Blocker> {
    let e = &s.exceptions;
    let mut out = Vec::new();
    if s.ac_only {
        match &i.on_battery {
            Reading::Available(true) => out.push(holds(BlockerKind::Battery, "the computer is on battery".into())),
            Reading::Available(false) => {}
            Reading::Unavailable(r) => out.push(cant(BlockerKind::Battery, "it is on battery", r)),
        }
    }
    let flag = |on: bool, kind: BlockerKind, r: &Reading<bool>, yes: &str, what: &str, out: &mut Vec<Blocker>| {
        if on {
            match r {
                Reading::Available(true) => out.push(holds(kind, yes.into())),
                Reading::Available(false) => {}
                Reading::Unavailable(why) => out.push(cant(kind, what, why)),
            }
        }
    };
    flag(
        e.audio,
        BlockerKind::Audio,
        &i.audio,
        "audio is playing",
        "audio is playing",
        &mut out,
    );
    flag(
        e.full_screen,
        BlockerKind::FullScreen,
        &i.full_screen,
        "a full-screen app or presentation is showing",
        "a full-screen app is showing",
        &mut out,
    );
    if e.other_stay_awake {
        match &i.stay_awake {
            Reading::Available(names) if !names.is_empty() => {
                out.push(holds(
                    BlockerKind::StayAwake,
                    format!("{} asked the computer to stay awake", names.join(", ")),
                ));
            }
            Reading::Available(_) => {}
            Reading::Unavailable(why) => out.push(cant(BlockerKind::StayAwake, "another program asked it to stay awake", why)),
        }
    }
    if let Some(limit) = e.cpu_pct {
        match &i.cpu_pct {
            Reading::Available(v) if *v > limit => {
                out.push(holds(BlockerKind::Cpu, format!("the CPU is busy ({v:.0}%, limit {limit:.0}%)")))
            }
            Reading::Available(_) => {}
            Reading::Unavailable(why) => out.push(cant(BlockerKind::Cpu, "the CPU is busy", why)),
        }
    }
    if let Some(limit) = e.disk_bytes_per_s {
        match &i.disk_bps {
            Reading::Available(v) if *v > limit as f64 => out.push(holds(BlockerKind::Disk, "the disk is busy".into())),
            Reading::Available(_) => {}
            Reading::Unavailable(why) => out.push(cant(BlockerKind::Disk, "the disk is busy", why)),
        }
    }
    if let Some(limit) = e.net_bytes_per_s {
        match &i.net_bps {
            Reading::Available(v) if *v > limit as f64 => out.push(holds(BlockerKind::Network, "the network is busy".into())),
            Reading::Available(_) => {}
            Reading::Unavailable(why) => out.push(cant(BlockerKind::Network, "the network is busy", why)),
        }
    }
    if !e.programs.is_empty() {
        match &i.programs {
            Reading::Available(running) => {
                if let Some(p) = e.programs.iter().find(|p| running.iter().any(|r| r.eq_ignore_ascii_case(p))) {
                    out.push(holds(BlockerKind::Program, format!("{p} is running")));
                }
            }
            Reading::Unavailable(why) => out.push(cant(BlockerKind::Program, "a program you named is running", why)),
        }
    }
    out
}

/// Why a countdown started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cause {
    /// The computer was idle long enough.
    Idle,
    /// A timed action's time came.
    Timed,
}

/// What the page shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum IdleView {
    /// Neither rule is on.
    #[default]
    Disabled,
    /// The OS gives no idle time here, so the idle rule cannot work; the reason is the OS's.
    Unavailable {
        /// Why.
        reason: String,
    },
    /// Watching: how long it has been idle and what blocks now.
    Watching {
        /// Seconds idle now (0 when unknown).
        idle_secs: u64,
        /// What keeps it from acting.
        blockers: Vec<Blocker>,
        /// Snoozed until, when it is.
        snoozed_until: Option<Timestamp>,
    },
    /// The warning before acting.
    Countdown {
        /// What it will do.
        action: IdleAction,
        /// When.
        deadline: Timestamp,
        /// Why.
        cause: Cause,
    },
    /// Asked the system; waiting for it (no timeout, rule 12).
    Acting {
        /// What was asked.
        action: IdleAction,
        /// Since when.
        since: Timestamp,
    },
    /// It ended without a retry; the rule re-arms after new activity.
    Stopped {
        /// Why, in plain words.
        why: String,
    },
}

/// Something that happened.
#[derive(Debug, Clone, PartialEq)]
pub enum IdleEvent {
    /// A reading round.
    Tick(Box<IdleInputs>),
    /// The settings as they are now. The agent says it before each look too.
    Configure {
        /// The idle rule.
        idle: Box<IdleSettings>,
        /// The timed actions.
        timed: Box<TimedSettings>,
    },
    /// The person cancelled (tray, dialog, page, CLI).
    Cancel,
    /// The person snoozed the countdown.
    Snooze {
        /// Minutes.
        minutes: u32,
    },
    /// A timed action's time came.
    TimedDue {
        /// Which one.
        order: Box<Order>,
        /// The countdown, in seconds.
        countdown_secs: u32,
    },
    /// A timed action's time came, and that it runs could not be noted. It doesn't start: after a restart it would run once more.
    TimedNotKept {
        /// Which one.
        order: Box<Order>,
        /// Why it could not be noted.
        why: String,
    },
    /// The countdown that ends then stands in an open window of Dyno.
    Shown {
        /// The countdown's end.
        deadline: Timestamp,
    },
    /// What had to be noted before the system is asked is noted. Everything is looked at once more.
    Ask,
    /// The computer goes to sleep, or it woke.
    Slept,
    /// The agent stops: the person quits Dyno, or another version takes its place. The next agent goes on with no warning of this one.
    Stops,
    /// The system did not take the request.
    ActFailed {
        /// Why.
        why: String,
    },
}

/// What the agent must do.
#[derive(Debug, Clone, PartialEq)]
pub enum IdleEffect {
    /// Show the countdown (notification, dialog, tray header) until `deadline`.
    ShowCountdown {
        /// What will happen.
        action: IdleAction,
        /// When.
        deadline: Timestamp,
    },
    /// Remove the countdown.
    HideCountdown,
    /// The countdown is over. Note that the system is asked for this timed action (afterwards there may be no time for it), then come back
    /// with [`IdleEvent::Ask`].
    Ready {
        /// `None`: the idle rule.
        order: Option<Box<Order>>,
    },
    /// Ask the OS, the normal way, now. Nothing may stand between this and the request: a "Cancel" that comes before it has stopped it.
    Act {
        /// What.
        action: IdleAction,
    },
    /// Note how the turn of a timed action goes, and tell the person when it was not carried out.
    Note {
        /// Which one.
        order: Box<Order>,
        /// How it goes.
        run: TimedRun,
    },
    /// Tell the person that the idle rule did not carry something out.
    Tell {
        /// In a few words.
        title: String,
        /// Why.
        words: String,
    },
    /// Write one decision to the log.
    Log(String),
}

/// Whether the person's open work can be lost when this is done to the computer. Then nothing happens without a warning in a window of
/// Dyno. Sleep keeps the work. So does hibernating on Windows; on Linux `systemctl hibernate` can turn the computer off without a place to
/// resume from (systemd 249, the one of Ubuntu 22.04, only logs it when no `resume=` is set).
pub fn loses_open_work(action: IdleAction, os: &str) -> bool {
    match action {
        IdleAction::Sleep => false,
        IdleAction::Hibernate => os != "windows",
        IdleAction::ShutDown => true,
    }
}

/// Where time stands: on the computer's clock, and on one that nobody can set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    /// The computer's clock.
    pub at: Timestamp,
    /// Milliseconds since some moment. It never goes back.
    pub steady_ms: i64,
}

#[cfg(test)]
impl From<Timestamp> for Moment {
    fn from(at: Timestamp) -> Moment {
        Moment {
            at,
            steady_ms: at.millis(),
        }
    }
}

/// Whether the computer slept or its clock was changed. (Windows counts a sleep on both clocks; there only the system's news tells.)
fn jumped(last: Moment, now: Moment) -> bool {
    let (by_clock, steady) = (now.at.since(last.at), now.steady_ms - last.steady_ms);
    (by_clock - steady).abs() > MAX_JUMP_MS
}

/// Why nothing may go on from the last look to this one. `None`: time went by as it should.
fn broken(last: Moment, now: Moment) -> Option<&'static str> {
    if jumped(last, now) {
        Some("The computer slept meanwhile, or its clock was changed.")
    } else if now.steady_ms - last.steady_ms > MAX_PAUSE_MS {
        Some("Dyno could not look for a while: the computer slept or was very busy.")
    } else {
        None
    }
}

/// Where a countdown comes from.
#[derive(Debug, Clone, PartialEq)]
enum Source {
    Idle,
    Timed(Box<Order>),
}

/// A warning that runs. It knows what it is from, when it ends and when it was last looked at.
#[derive(Debug, Clone, PartialEq)]
struct Countdown {
    source: Source,
    action: IdleAction,
    ends: Timestamp,
    shown: bool,
    last: Moment,
}

/// A timed action whose warning comes back.
#[derive(Debug, Clone, PartialEq)]
struct Snoozed {
    order: Box<Order>,
    until: Timestamp,
    last: Moment,
}

impl Countdown {
    /// Whether its time is up. Whether it may still act then, [`Self::is_over`] has said before.
    fn is_at_zero(&self, now: Moment) -> bool {
        now.at >= self.ends
    }

    /// The one place that stops an action: why it ends and nothing is carried out. Each answer that isn't a clear yes ends the countdown;
    /// nothing is made up for later. Every step asks this first ([`IdleMachine::end_what_is_over`]).
    fn is_over(&self, rules: &Rules, now: Moment) -> Option<(TimedEnd, &'static str)> {
        if let Some(why) = broken(self.last, now) {
            return Some((TimedEnd::Missed, why));
        }
        if !rules.want(&self.source, self.action) {
            return Some((TimedEnd::Missed, CHANGED));
        }
        if !self.is_at_zero(now) {
            return None;
        }
        if now.at.since(self.ends) > MAX_LATE_MS {
            return Some((TimedEnd::Missed, "Dyno looked too late: the computer slept or was very busy."));
        }
        if !self.shown && loses_open_work(self.action, rules.os) {
            return Some((TimedEnd::NotShown, NOT_SHOWN));
        }
        None
    }
}

/// What stands at an entry from the warning on, until it ends.
pub const BEGAN: &str = "The warning began. How it ended is not known: Dyno stopped meanwhile.";
const CHANGED: &str = "It was changed, removed or switched off meanwhile.";
const NOT_SHOWN: &str = "The warning was not shown: Dyno was not running, or it could not open a window.";

/// What the person set, and the system it is for.
#[derive(Debug, Clone, PartialEq)]
struct Rules {
    idle: IdleSettings,
    timed: TimedSettings,
    os: &'static str,
}

impl Rules {
    fn want(&self, source: &Source, action: IdleAction) -> bool {
        match source {
            Source::Idle => self.idle.enabled && self.idle.action == action,
            Source::Timed(order) => self.timed.has(order),
        }
    }

    fn on(&self) -> bool {
        self.idle.enabled || self.timed.enabled
    }
}

#[derive(Debug, Clone, PartialEq)]
enum State {
    Off,
    Watching {
        armed: bool,
        last_idle: u64,
        snooze_until: Option<Timestamp>,
        last_blockers: Vec<Blocker>,
        unavailable: Option<String>,
    },
    Counting {
        countdown: Countdown,
        last_idle: u64,
    },
    Acting {
        source: Source,
        action: IdleAction,
        since: Timestamp,
        last_idle: u64,
    },
    Stopped {
        why: String,
        last_idle: u64,
    },
}

/// The idle and timed state machine. Owns no clock and calls nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct IdleMachine {
    rules: Rules,
    state: State,
    snoozed: Option<Snoozed>,
    /// The idle rule's countdown that stood in no window.
    idle_missed: Option<TimedRun>,
    /// Why a timed action that is due has not started.
    waiting: Option<(Box<Order>, String)>,
    awake: Option<Awake>,
}

/// Since when the computer is awake with Dyno running, on the computer's clock of today.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Awake {
    since: Timestamp,
    last: Moment,
}

fn watching(armed: bool, last_idle: u64) -> State {
    State::Watching {
        armed,
        last_idle,
        snooze_until: None,
        last_blockers: Vec::new(),
        unavailable: None,
    }
}

fn note(order: Box<Order>, end: TimedEnd, words: impl Into<String>, now: Moment) -> IdleEffect {
    IdleEffect::Note {
        order,
        run: TimedRun {
            at: now.at,
            end,
            words: words.into(),
        },
    }
}

/// Why nothing that began before this event goes on after it.
fn cut_off(event: &IdleEvent) -> Option<&'static str> {
    match event {
        IdleEvent::Slept => Some("The computer went to sleep meanwhile."),
        IdleEvent::Stops => Some("Dyno was closed or updated meanwhile."),
        _ => None,
    }
}

/// The system was asked and nothing came of it. The entry of a timed action says so; the idle rule stops until the computer is used.
fn did_not_happen(source: Source, why: String, last_idle: u64, log: IdleEffect, now: Moment) -> (State, Vec<IdleEffect>) {
    match source {
        Source::Timed(order) => (watching(false, last_idle), vec![log, note(order, TimedEnd::Failed, why, now)]),
        Source::Idle => (State::Stopped { why, last_idle }, vec![log]),
    }
}

impl IdleMachine {
    /// A machine with both rules off, for the system `os` (as [`std::env::consts::OS`] names it).
    pub fn new(os: &'static str) -> Self {
        Self {
            rules: Rules {
                idle: IdleSettings::default(),
                timed: TimedSettings::default(),
                os,
            },
            state: State::Off,
            snoozed: None,
            idle_missed: None,
            waiting: None,
            awake: None,
        }
    }

    /// Since when the computer is awake with Dyno running. What was planned before is over: nobody makes up for it. A clock that was changed
    /// counts as a sleep, because nobody can tell them apart. A Dyno that was only busy goes on.
    pub fn awake_since(&self) -> Option<Timestamp> {
        self.awake.map(|a| a.since)
    }

    fn look_at_the_clock(&mut self, slept: bool, now: Moment) {
        let since = match self.awake {
            Some(awake) if !slept && !jumped(awake.last, now) => awake.since,
            _ => now.at,
        };
        self.awake = Some(Awake { since, last: now });
    }

    /// Whether the agent should keep reading inputs.
    pub fn is_on(&self) -> bool {
        !matches!(self.state, State::Off)
    }

    /// What the page shows of the idle rule, and of the warning that runs.
    pub fn view(&self) -> IdleView {
        match &self.state {
            State::Off => IdleView::Disabled,
            // Only timed actions are on: nothing is said about a rule that is off.
            State::Watching { .. } if !self.rules.idle.enabled => IdleView::Disabled,
            State::Watching {
                unavailable: Some(reason), ..
            } => IdleView::Unavailable { reason: reason.clone() },
            State::Watching {
                last_idle,
                snooze_until,
                last_blockers,
                ..
            } => IdleView::Watching {
                idle_secs: *last_idle,
                blockers: last_blockers.clone(),
                snoozed_until: *snooze_until,
            },
            State::Counting { countdown, .. } => IdleView::Countdown {
                action: countdown.action,
                deadline: countdown.ends,
                cause: match countdown.source {
                    Source::Idle => Cause::Idle,
                    Source::Timed(_) => Cause::Timed,
                },
            },
            State::Acting { action, since, .. } => IdleView::Acting {
                action: *action,
                since: *since,
            },
            State::Stopped { why, .. } => IdleView::Stopped { why: why.clone() },
        }
    }

    /// What the page shows of the timed actions.
    pub fn timed_view(&self) -> TimedView {
        TimedView {
            entries: self.rules.timed.entries.clone(),
            snoozed: self.snoozed.as_ref().map(|s| TimedSnooze {
                action: s.order.entry.action,
                until: s.until,
            }),
            waiting: self.waiting.as_ref().map(|(order, why)| TimedWait {
                action: order.entry.action,
                why: why.clone(),
                until: order.planned.plus(GRACE_MS),
            }),
            idle_missed: self.idle_missed.clone(),
        }
    }

    /// When the machine next needs a tick on its own (the countdown's end).
    pub fn next_deadline(&self) -> Option<Timestamp> {
        match &self.state {
            State::Counting { countdown, .. } => Some(countdown.ends),
            _ => None,
        }
    }

    /// Whether the countdown that runs stands in a window.
    pub fn is_shown(&self) -> bool {
        matches!(&self.state, State::Counting { countdown, .. } if countdown.shown)
    }

    /// Whether a timed action that is due can start now. Until then it stays due.
    pub fn takes_timed(&self) -> bool {
        self.snoozed.is_none() && matches!(self.state, State::Watching { .. } | State::Stopped { .. })
    }

    /// The idle rule as configured.
    pub fn settings(&self) -> &IdleSettings {
        &self.rules.idle
    }

    /// Applies one event at `now`.
    pub fn step(&mut self, event: IdleEvent, now: impl Into<Moment>) -> Vec<IdleEffect> {
        let now = now.into();
        self.look_at_the_clock(event == IdleEvent::Slept, now);
        if let IdleEvent::Configure { idle, timed } = event {
            return self.configure(idle.normalised(), *timed, now);
        }
        // Before the event: what the person says to a warning that is no longer valid must not bring it back. A cancel ends it anyway, and
        // is noted as what it is.
        let mut fx = Vec::new();
        if event != IdleEvent::Cancel {
            self.end_what_is_over(cut_off(&event), now, &mut fx);
        }
        let state = std::mem::replace(&mut self.state, State::Off);
        let (next, more) = self.transition(state, event, now);
        self.state = next;
        fx.extend(more);
        fx
    }

    fn configure(&mut self, idle: IdleSettings, timed: TimedSettings, now: Moment) -> Vec<IdleEffect> {
        let was_on = self.is_on();
        self.rules.idle = idle;
        self.rules.timed = timed;
        let mut fx = Vec::new();
        if self.waiting.as_ref().is_some_and(|(order, _)| !self.rules.timed.has(order)) {
            self.waiting = None;
        }
        self.end_what_is_over(None, now, &mut fx);
        match (self.rules.on(), was_on) {
            (false, true) => {
                self.state = State::Off;
                fx.push(IdleEffect::Log("idle and timed actions turned off".into()));
            }
            (true, false) => {
                self.state = watching(true, 0);
                fx.push(IdleEffect::Log("idle and timed actions turned on".into()));
            }
            _ => {}
        }
        fx
    }

    /// Ends the countdown and the snooze that are no longer valid: all of them when something cut them off, for this reason.
    fn end_what_is_over(&mut self, cut_off: Option<&'static str>, now: Moment, fx: &mut Vec<IdleEffect>) {
        if let State::Counting { countdown, last_idle } = &mut self.state {
            let over = match cut_off {
                Some(why) => Some((TimedEnd::Missed, why)),
                None => countdown.is_over(&self.rules, now),
            };
            countdown.last = now;
            if let Some((end, why)) = over {
                fx.push(IdleEffect::HideCountdown);
                fx.push(IdleEffect::Log(format!(
                    "countdown to {} ended without it: {why}",
                    countdown.action.verb()
                )));
                let (last_idle, action) = (*last_idle, countdown.action);
                let source = countdown.source.clone();
                self.state = watching(true, last_idle);
                match source {
                    Source::Timed(order) => {
                        // The idle rule doesn't step in at once.
                        self.state = watching(false, last_idle);
                        fx.push(note(order, end, why, now));
                    }
                    Source::Idle if end == TimedEnd::NotShown => {
                        self.idle_missed = Some(TimedRun {
                            at: now.at,
                            end,
                            words: NOT_SHOWN.into(),
                        });
                        fx.push(IdleEffect::Tell {
                            title: format!("The idle rule did not {}", action.verb()),
                            words: NOT_SHOWN.into(),
                        });
                        self.state = State::Stopped {
                            why: format!("Dyno did not {}. {NOT_SHOWN}", action.verb()),
                            last_idle,
                        };
                    }
                    Source::Idle => {}
                }
            }
        }
        if let Some(snoozed) = &mut self.snoozed {
            let why = match cut_off {
                Some(why) => Some(why),
                None if !self.rules.timed.has(&snoozed.order) => Some(CHANGED),
                None => broken(snoozed.last, now),
            };
            snoozed.last = now;
            if let Some(why) = why {
                fx.push(IdleEffect::Log(format!("the snoozed timed action ended without it: {why}")));
                fx.push(note(snoozed.order.clone(), TimedEnd::Missed, why, now));
                self.snoozed = None;
            }
        }
    }

    /// A new warning for a timed action.
    fn warn(&self, order: Box<Order>, secs: u32, last_idle: u64, now: Moment) -> (State, Vec<IdleEffect>) {
        let action = order.entry.action;
        self.count(Source::Timed(order), action, secs, last_idle, now)
    }

    fn count(&self, source: Source, action: IdleAction, secs: u32, last_idle: u64, now: Moment) -> (State, Vec<IdleEffect>) {
        let ends = now.at.plus(i64::from(secs.clamp(MIN_COUNTDOWN_SECS, MAX_COUNTDOWN_SECS)) * SECOND);
        let countdown = Countdown {
            source,
            action,
            ends,
            shown: false,
            last: now,
        };
        (
            State::Counting { countdown, last_idle },
            vec![IdleEffect::ShowCountdown { action, deadline: ends }],
        )
    }

    fn transition(&mut self, state: State, event: IdleEvent, now: Moment) -> (State, Vec<IdleEffect>) {
        use IdleEffect::{HideCountdown, Log};
        const BY_PERSON: &str = "You cancelled it.";
        match (state, event) {
            // Handled before.
            (s, IdleEvent::Configure { .. }) => (s, vec![]),
            (State::Off, _) => (State::Off, vec![]),
            (s, IdleEvent::TimedNotKept { order, why }) => {
                let waits = Some((order, why));
                let known = self.waiting == waits;
                self.waiting = waits;
                let fx = match &self.waiting {
                    Some((order, why)) if !known => vec![Log(format!(
                        "the timed action to {} is due and can't begin yet: {why}",
                        order.entry.action.verb()
                    ))],
                    _ => vec![],
                };
                (s, fx)
            }
            (State::Counting { mut countdown, last_idle }, IdleEvent::Shown { deadline }) => {
                countdown.shown |= deadline == countdown.ends && countdown.ends.since(now.at) >= MIN_SHOWN_MS;
                let words = format!("the countdown stands in a window: {}", countdown.shown);
                (State::Counting { countdown, last_idle }, vec![Log(words)])
            }
            (s, IdleEvent::Shown { .. }) => (s, vec![]),
            (
                State::Acting {
                    action: IdleAction::Sleep | IdleAction::Hibernate,
                    last_idle,
                    ..
                },
                IdleEvent::Slept,
            ) => (
                watching(false, last_idle),
                vec![Log("the computer sleeps after the request".into())],
            ),
            (s, IdleEvent::Slept | IdleEvent::Stops) => (s, vec![]),
            (State::Counting { countdown, last_idle }, IdleEvent::Cancel) => {
                let mut fx = vec![
                    HideCountdown,
                    Log("countdown cancelled by the person; no new attempt until there is new activity".into()),
                ];
                if let Source::Timed(order) = countdown.source {
                    fx.push(note(order, TimedEnd::Cancelled, BY_PERSON, now));
                }
                (watching(false, last_idle), fx)
            }
            (s, IdleEvent::Cancel) if self.snoozed.is_some() => {
                let ended = self.snoozed.take().map(|s| note(s.order, TimedEnd::Cancelled, BY_PERSON, now));
                let mut fx = vec![Log("the snoozed timed action was cancelled by the person".into())];
                fx.extend(ended);
                (s, fx)
            }
            (State::Watching { last_idle, .. }, IdleEvent::Cancel) => (
                watching(false, last_idle),
                vec![Log(
                    "this idle period skipped by the person; no action until there is new activity".into()
                )],
            ),
            (State::Acting { last_idle, .. }, IdleEvent::Cancel) => (
                watching(false, last_idle),
                vec![Log(
                    "cancel after the request: the system may still go on; waiting for activity".into()
                )],
            ),
            (State::Stopped { last_idle, .. }, IdleEvent::Cancel) => (watching(false, last_idle), vec![]),
            (State::Counting { countdown, last_idle }, IdleEvent::Snooze { minutes }) => {
                let until = now.at.plus(i64::from(minutes.clamp(1, 24 * 60)) * MINUTE);
                let mut next = watching(true, last_idle);
                let mut fx = vec![HideCountdown, Log(format!("countdown snoozed for {minutes} min"))];
                match countdown.source {
                    Source::Timed(order) => {
                        // At its end the note can say already that the system was asked.
                        fx.push(note(order.clone(), TimedEnd::Began, BEGAN, now));
                        self.snoozed = Some(Snoozed { order, until, last: now });
                    }
                    Source::Idle => {
                        if let State::Watching { snooze_until, .. } = &mut next {
                            *snooze_until = Some(until);
                        }
                    }
                }
                (next, fx)
            }
            (s, IdleEvent::Snooze { .. }) => (s, vec![]),
            (State::Counting { countdown, last_idle }, IdleEvent::Ask) => self.ask(countdown, last_idle, now),
            (s, IdleEvent::Ask) => (s, vec![]),
            (State::Watching { last_idle, .. } | State::Stopped { last_idle, .. }, IdleEvent::TimedDue { order, countdown_secs })
                if self.snoozed.is_none() =>
            {
                self.waiting = None;
                let verb = order.entry.action.verb();
                let (state, mut fx) = self.warn(order, countdown_secs, last_idle, now);
                fx.push(Log(format!("timed action due: will {verb} unless cancelled")));
                (state, fx)
            }
            (s, IdleEvent::TimedDue { .. }) => (s, vec![]),
            (
                State::Acting {
                    source, action, last_idle, ..
                },
                IdleEvent::ActFailed { why },
            ) => {
                let log = Log(format!("the system did not take the {} request: {why}", action.verb()));
                did_not_happen(source, why, last_idle, log, now)
            }
            (s, IdleEvent::ActFailed { .. }) => (s, vec![]),
            (
                State::Watching {
                    armed,
                    last_idle,
                    snooze_until,
                    ..
                },
                IdleEvent::Tick(i),
            ) => self.tick_watching(armed, last_idle, snooze_until, &i, now),
            (State::Counting { countdown, last_idle }, IdleEvent::Tick(i)) => self.tick_countdown(countdown, last_idle, &i, now),
            (
                State::Acting {
                    source,
                    action,
                    since,
                    last_idle,
                },
                IdleEvent::Tick(i),
            ) => {
                let idle = i.idle_secs.value().copied().unwrap_or(last_idle);
                if idle < last_idle {
                    (
                        State::Stopped {
                            why: format!("the computer was used again after the {} request", action.verb()),
                            last_idle: idle,
                        },
                        vec![Log("resumed or used again after the request".into())],
                    )
                } else if now.at.since(since) >= ACT_WAIT_SECS * SECOND {
                    let why = match action {
                        IdleAction::ShutDown => "Shutdown did not happen: an app may be asking you to save".to_string(),
                        a => format!("The computer did not {}", a.verb()),
                    };
                    let log = Log(format!("{why}; no retry in this idle period"));
                    did_not_happen(source, why, idle, log, now)
                } else {
                    let state = State::Acting {
                        source,
                        action,
                        since,
                        last_idle: idle,
                    };
                    (state, vec![])
                }
            }
            (State::Stopped { why, last_idle }, IdleEvent::Tick(i)) => {
                let idle = i.idle_secs.value().copied().unwrap_or(last_idle);
                if idle < last_idle {
                    (watching(true, idle), vec![Log("new activity: watching again".into())])
                } else if self.snooze_is_over(now) {
                    self.tick_watching(false, idle, None, &i, now)
                } else {
                    (State::Stopped { why, last_idle: idle }, vec![])
                }
            }
        }
    }

    fn snooze_is_over(&self, now: Moment) -> bool {
        self.snoozed.as_ref().is_some_and(|s| now.at >= s.until)
    }

    fn tick_watching(
        &mut self,
        armed: bool,
        last_idle: u64,
        snooze_until: Option<Timestamp>,
        i: &IdleInputs,
        now: Moment,
    ) -> (State, Vec<IdleEffect>) {
        let (idle, unavailable) = match &i.idle_secs {
            Reading::Available(v) => (*v, None),
            Reading::Unavailable(r) => (last_idle, Some(r.clone())),
        };
        let armed = armed || idle < last_idle;
        let snooze_until = snooze_until.filter(|t| *t > now.at);
        // The snooze of a timed action is over: a whole new warning. The timed rule does not look at idle time or blockers.
        if self.snooze_is_over(now) {
            if let Some(snoozed) = self.snoozed.take() {
                let verb = snoozed.order.entry.action.verb();
                let (state, mut fx) = self.warn(snoozed.order, self.rules.idle.countdown_secs, idle, now);
                fx.push(IdleEffect::Log(format!(
                    "snooze over: the timed action will {verb} unless cancelled"
                )));
                return (state, fx);
            }
        }
        let s = &self.rules.idle;
        let blockers = if s.enabled { blockers(s, i) } else { Vec::new() };
        let ready = s.enabled
            && unavailable.is_none()
            && armed
            && snooze_until.is_none()
            && self.snoozed.is_none()
            && idle >= u64::from(s.after_secs)
            && blockers.is_empty();
        if ready {
            let (state, mut fx) = self.count(Source::Idle, s.action, s.countdown_secs, idle, now);
            fx.push(IdleEffect::Log(format!(
                "idle for {idle} s (rule {} s) and nothing blocks: will {} in {} s unless cancelled",
                s.after_secs,
                s.action.verb(),
                s.countdown_secs
            )));
            return (state, fx);
        }
        let state = State::Watching {
            armed,
            last_idle: idle,
            snooze_until,
            last_blockers: if idle >= u64::from(s.after_secs) { blockers } else { Vec::new() },
            unavailable,
        };
        (state, vec![])
    }

    fn tick_countdown(&self, countdown: Countdown, last_idle: u64, i: &IdleInputs, now: Moment) -> (State, Vec<IdleEffect>) {
        use IdleEffect::{HideCountdown, Log};
        let s = &self.rules.idle;
        let idle = i.idle_secs.value().copied().unwrap_or(last_idle);
        if countdown.source == Source::Idle {
            let blockers = blockers(s, i);
            let active = i.idle_secs.value().is_some_and(|v| *v < u64::from(s.after_secs));
            if active || !blockers.is_empty() {
                let why = if active {
                    "there was new activity".to_string()
                } else {
                    blockers.iter().map(|b| b.reason.clone()).collect::<Vec<_>>().join("; ")
                };
                return (
                    watching(true, idle),
                    vec![HideCountdown, Log(format!("countdown cancelled: {why}"))],
                );
            }
        }
        let ready = countdown.is_at_zero(now).then(|| IdleEffect::Ready {
            order: match &countdown.source {
                Source::Timed(order) => Some(order.clone()),
                Source::Idle => None,
            },
        });
        let state = State::Counting {
            countdown,
            last_idle: idle,
        };
        (state, ready.into_iter().collect())
    }

    /// Writing the note took time. The person can have cancelled meanwhile, switched it off, or shut the lid: that has ended the countdown
    /// before this. Another one can run by now, and its time isn't up.
    fn ask(&self, countdown: Countdown, last_idle: u64, now: Moment) -> (State, Vec<IdleEffect>) {
        if !countdown.is_at_zero(now) {
            return (State::Counting { countdown, last_idle }, vec![]);
        }
        let (action, source) = (countdown.action, countdown.source);
        let said = IdleEffect::Log(format!(
            "countdown over and nothing is against it: asking the system to {} the normal way",
            action.verb()
        ));
        let state = State::Acting {
            source,
            action,
            since: now.at,
            last_idle,
        };
        (state, vec![said, IdleEffect::Act { action }])
    }

    /// Whether the countdown of this order still runs.
    pub fn counts(&self, order: &Order) -> bool {
        matches!(&self.state, State::Counting { countdown, .. } if matches!(&countdown.source, Source::Timed(o) if **o == *order))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::timed::{Repeat, TimedAction};
    use crate::time::HOUR;
    use Reading::{Available, Unavailable};

    const T0: Timestamp = Timestamp(1_700_000_000_000);

    fn inputs(idle: u64) -> IdleInputs {
        IdleInputs {
            idle_secs: Available(idle),
            on_battery: Available(false),
            audio: Available(false),
            full_screen: Available(false),
            stay_awake: Available(vec![]),
            cpu_pct: Available(1.0),
            disk_bps: Available(0.0),
            net_bps: Available(0.0),
            programs: Available(vec![]),
        }
    }

    fn rule() -> IdleSettings {
        IdleSettings {
            enabled: true,
            after_secs: 600,
            countdown_secs: 60,
            ..Default::default()
        }
    }

    /// The timed actions that the tests use: 1 sleeps, 2 hibernates, 3 shuts down, each at 23:30.
    fn timed(enabled: bool) -> TimedSettings {
        let entry = |id, action| TimedAction::new(id, action, 23 * 60 + 30, Repeat::Daily);
        TimedSettings {
            enabled,
            entries: vec![
                entry(1, IdleAction::Sleep),
                entry(2, IdleAction::Hibernate),
                entry(3, IdleAction::ShutDown),
            ],
        }
    }

    fn configure(idle: IdleSettings, timed: TimedSettings) -> IdleEvent {
        IdleEvent::Configure {
            idle: Box::new(idle),
            timed: Box::new(timed),
        }
    }

    fn order(action: IdleAction) -> Box<Order> {
        let entry = timed(true).entries.into_iter().find(|e| e.action == action).unwrap();
        Box::new(Order { entry, planned: T0 })
    }

    fn due(action: IdleAction) -> IdleEvent {
        IdleEvent::TimedDue {
            order: order(action),
            countdown_secs: 60,
        }
    }

    fn machine(s: IdleSettings, timed_on: bool) -> IdleMachine {
        let mut m = IdleMachine::new("windows");
        m.step(configure(s, timed(timed_on)), T0);
        m
    }

    /// Ticks from second `from` to second `to`, as often as the agent does, and says how often the system was asked.
    fn pass(m: &mut IdleMachine, i: &IdleInputs, from: i64, to: i64) -> usize {
        (from..=to).step_by(5).chain([to]).map(|at| acts(&tick(m, i.clone(), at))).sum()
    }

    /// Somebody sees the warning at once.
    fn shown(m: &mut IdleMachine) {
        let deadline = m.next_deadline().unwrap();
        m.step(IdleEvent::Shown { deadline }, T0);
    }

    /// What was noted of a timed action, in order.
    fn ends(fx: &[IdleEffect]) -> Vec<TimedEnd> {
        let noted = fx.iter().filter_map(|f| match f {
            IdleEffect::Note { run, .. } => Some(run.end),
            // The agent notes it.
            IdleEffect::Ready { order: Some(_) } => Some(TimedEnd::Asked),
            _ => None,
        });
        noted.collect()
    }

    fn tick(m: &mut IdleMachine, i: IdleInputs, at: i64) -> Vec<IdleEffect> {
        go(m, IdleEvent::Tick(Box::new(i)), T0.plus(at * SECOND))
    }

    /// One step as the agent does it: what is ready is noted at once, and then the machine is asked again.
    fn go(m: &mut IdleMachine, event: IdleEvent, now: impl Into<Moment>) -> Vec<IdleEffect> {
        let now = now.into();
        let mut fx = m.step(event, now);
        assert_eq!(acts(&fx), 0, "it is noted before the system is asked");
        if is_ready(&fx) {
            fx.extend(m.step(IdleEvent::Ask, now));
        }
        fx
    }

    fn is_ready(fx: &[IdleEffect]) -> bool {
        fx.iter().any(|f| matches!(f, IdleEffect::Ready { .. }))
    }

    fn acts(fx: &[IdleEffect]) -> usize {
        fx.iter().filter(|f| matches!(f, IdleEffect::Act { .. })).count()
    }

    #[test]
    fn it_is_off_until_configured_and_off_again_removes_the_countdown() {
        let mut m = IdleMachine::new("windows");
        assert_eq!(m.view(), IdleView::Disabled);
        assert!(tick(&mut m, inputs(9999), 0).is_empty());
        let mut m = machine(rule(), false);
        assert!(m.is_on());
        tick(&mut m, inputs(700), 1);
        assert!(matches!(m.view(), IdleView::Countdown { .. }));
        let fx = m.step(configure(IdleSettings::default(), timed(false)), T0.plus(2 * SECOND));
        assert!(fx.contains(&IdleEffect::HideCountdown));
        assert_eq!(m.view(), IdleView::Disabled);
        assert!(!m.is_on());
        let mut off = machine(IdleSettings::default(), false);
        assert!(off.step(configure(IdleSettings::default(), timed(false)), T0).is_empty());
    }

    #[test]
    fn idle_long_enough_with_nothing_blocking_starts_the_countdown_and_acts_only_at_zero_after_a_fresh_read() {
        let mut m = machine(rule(), false);
        assert!(tick(&mut m, inputs(599), 0).is_empty());
        let fx = tick(&mut m, inputs(600), 1);
        assert!(matches!(fx[0], IdleEffect::ShowCountdown { action: IdleAction::Sleep, deadline } if deadline == T0.plus(61 * SECOND)));
        assert_eq!(m.next_deadline(), Some(T0.plus(61 * SECOND)));
        assert_eq!(acts(&tick(&mut m, inputs(630), 31)), 0, "not before zero");
        let fx = tick(&mut m, inputs(660), 61);
        assert_eq!(acts(&fx), 1);
        assert!(matches!(
            m.view(),
            IdleView::Acting {
                action: IdleAction::Sleep,
                ..
            }
        ));
        assert_eq!(acts(&tick(&mut m, inputs(670), 62)), 0, "one attempt");
    }

    #[test]
    fn any_activity_or_blocker_during_the_countdown_cancels_it_and_a_blocker_at_zero_stops_the_action() {
        for change in 0..3 {
            let mut m = machine(rule(), false);
            tick(&mut m, inputs(700), 0);
            let mut i = inputs(710);
            match change {
                0 => i.idle_secs = Available(2),
                1 => i.audio = Available(true),
                _ => i.on_battery = Available(true),
            }
            let fx = tick(&mut m, i, 10);
            assert!(fx.contains(&IdleEffect::HideCountdown), "{change}");
            assert!(matches!(m.view(), IdleView::Watching { .. }));
        }
        // A blocker that appears exactly at zero: the fresh read refuses.
        let mut m = machine(rule(), false);
        tick(&mut m, inputs(700), 0);
        let mut i = inputs(760);
        i.stay_awake = Available(vec!["Zoom".into()]);
        assert_eq!(acts(&tick(&mut m, i, 60)), 0);
    }

    #[test]
    fn unknown_is_busy_and_the_page_says_which() {
        let mut m = machine(rule(), false);
        let mut i = inputs(900);
        i.audio = Unavailable("Windows gives no audio state to Dyno yet".into());
        assert!(tick(&mut m, i.clone(), 0).is_empty());
        let IdleView::Watching { blockers, .. } = m.view() else { panic!() };
        assert_eq!(blockers.len(), 1);
        assert!(
            blockers[0].cant_tell
                && blockers[0].reason.contains("audio is playing")
                && blockers[0].reason.contains("Windows gives no audio")
        );
        // Switching that exception off lets it through.
        let mut s = rule();
        s.exceptions.audio = false;
        let mut m = machine(s, false);
        assert!(!tick(&mut m, i, 0).is_empty());
    }

    #[test]
    fn each_exception_blocks_only_while_it_is_on_and_holds() {
        let mut s = rule();
        s.exceptions.programs = vec!["build.exe".into()];
        let base = |f: &dyn Fn(&mut IdleInputs)| {
            let mut i = inputs(900);
            f(&mut i);
            blockers(&s, &i).into_iter().map(|b| b.kind).collect::<Vec<_>>()
        };
        assert!(base(&|_| {}).is_empty());
        assert_eq!(base(&|i| i.audio = Available(true)), [BlockerKind::Audio]);
        assert_eq!(base(&|i| i.full_screen = Available(true)), [BlockerKind::FullScreen]);
        assert_eq!(
            base(&|i| i.stay_awake = Available(vec!["a".into(), "b".into()])),
            [BlockerKind::StayAwake]
        );
        assert_eq!(base(&|i| i.cpu_pct = Available(90.0)), [BlockerKind::Cpu]);
        assert_eq!(base(&|i| i.disk_bps = Available(1e9)), [BlockerKind::Disk]);
        assert_eq!(base(&|i| i.net_bps = Available(1e9)), [BlockerKind::Network]);
        assert_eq!(base(&|i| i.programs = Available(vec!["Build.EXE".into()])), [BlockerKind::Program]);
        assert_eq!(base(&|i| i.on_battery = Available(true)), [BlockerKind::Battery]);
        let mut off = rule();
        off.ac_only = false;
        off.exceptions = Exceptions {
            audio: false,
            full_screen: false,
            other_stay_awake: false,
            cpu_pct: None,
            disk_bytes_per_s: None,
            net_bytes_per_s: None,
            programs: vec![],
        };
        let mut i = inputs(900);
        i.on_battery = Available(true);
        i.audio = Available(true);
        i.cpu_pct = Unavailable("x".into());
        assert!(blockers(&off, &i).is_empty());
        // Every unreadable input blocks with its reason.
        let mut u = inputs(900);
        u.on_battery = Unavailable("a".into());
        u.full_screen = Unavailable("b".into());
        u.stay_awake = Unavailable("c".into());
        u.cpu_pct = Unavailable("d".into());
        u.disk_bps = Unavailable("e".into());
        u.net_bps = Unavailable("f".into());
        u.programs = Unavailable("g".into());
        assert_eq!(blockers(&s, &u).len(), 7);
    }

    #[test]
    fn cancel_snooze_and_a_failed_request_never_retry_in_the_same_idle_period() {
        let mut m = machine(rule(), false);
        tick(&mut m, inputs(700), 0);
        let fx = m.step(IdleEvent::Cancel, T0.plus(5 * SECOND));
        assert!(fx.contains(&IdleEffect::HideCountdown));
        assert_eq!(acts(&tick(&mut m, inputs(2000), 100)), 0);
        assert!(tick(&mut m, inputs(2100), 200).is_empty(), "still idle: not re-armed");
        tick(&mut m, inputs(1), 300);
        assert!(!tick(&mut m, inputs(700), 400).is_empty(), "new activity re-arms it");

        let mut m = machine(rule(), false);
        tick(&mut m, inputs(700), 0);
        let fx = m.step(IdleEvent::Snooze { minutes: 30 }, T0.plus(5 * SECOND));
        assert!(fx.contains(&IdleEffect::HideCountdown));
        assert!(tick(&mut m, inputs(800), 600).is_empty(), "snoozed");
        assert!(
            !tick(&mut m, inputs(2600), 30 * 60 + 10).is_empty(),
            "after the snooze it asks again"
        );

        let mut m = machine(rule(), false);
        tick(&mut m, inputs(700), 0);
        tick(&mut m, inputs(760), 60);
        m.step(
            IdleEvent::ActFailed {
                why: "polkit refused".into(),
            },
            T0.plus(61 * SECOND),
        );
        assert!(matches!(m.view(), IdleView::Stopped { ref why } if why == "polkit refused"));
        assert!(tick(&mut m, inputs(900), 100).is_empty());
        tick(&mut m, inputs(3), 200);
        assert!(matches!(m.view(), IdleView::Watching { .. }));
    }

    #[test]
    fn after_asking_it_says_what_happened_without_retrying() {
        let mut m = machine(
            IdleSettings {
                action: IdleAction::ShutDown,
                ..rule()
            },
            false,
        );
        tick(&mut m, inputs(700), 0);
        shown(&mut m);
        tick(&mut m, inputs(760), 60);
        assert!(tick(&mut m, inputs(800), 100).is_empty());
        tick(&mut m, inputs(1000), 60 + 121);
        assert!(matches!(m.view(), IdleView::Stopped { ref why } if why.contains("app may be asking you to save")));
        // Used again after the request: resumed.
        let mut m = machine(rule(), false);
        tick(&mut m, inputs(700), 0);
        tick(&mut m, inputs(760), 60);
        tick(&mut m, inputs(2), 90);
        assert!(matches!(m.view(), IdleView::Stopped { ref why } if why.contains("used again")));
        // Cancelling during or after the request never acts.
        let mut m = machine(rule(), false);
        tick(&mut m, inputs(700), 0);
        tick(&mut m, inputs(760), 60);
        assert_eq!(acts(&m.step(IdleEvent::Cancel, T0.plus(62 * SECOND))), 0);
        let mut m = machine(rule(), false);
        assert_eq!(acts(&m.step(IdleEvent::Cancel, T0)), 0);
        let mut m = machine(rule(), false);
        tick(&mut m, inputs(700), 0);
        m.step(IdleEvent::ActFailed { why: "x".into() }, T0);
        assert!(
            matches!(m.view(), IdleView::Countdown { .. }),
            "a failure without a request is ignored"
        );
        let mut m = machine(rule(), false);
        assert!(m.step(IdleEvent::Snooze { minutes: 5 }, T0).is_empty());
    }

    #[test]
    fn the_did_not_happen_headline_names_the_action_that_was_asked() {
        for (action, expect) in [
            (IdleAction::ShutDown, "Shutdown did not happen: an app may be asking you to save"),
            (IdleAction::Sleep, "The computer did not sleep"),
            (IdleAction::Hibernate, "The computer did not hibernate"),
        ] {
            let mut m = machine(IdleSettings { action, ..rule() }, false);
            tick(&mut m, inputs(700), 0);
            shown(&mut m);
            tick(&mut m, inputs(760), 60);
            tick(&mut m, inputs(900), 60 + 121);
            assert!(
                matches!(m.view(), IdleView::Stopped { ref why } if why == expect),
                "{action:?}: {:?}",
                m.view()
            );
        }
    }

    #[test]
    fn the_view_never_reports_a_rule_that_is_off() {
        // Only timed actions are on: whatever the readings, the idle card is Disabled and never lists blockers or a watch.
        let mut m = machine(IdleSettings::default(), true);
        let mut loud = inputs(9000);
        loud.audio = Available(true);
        for t in 0..4 {
            tick(&mut m, if t % 2 == 0 { loud.clone() } else { inputs(5) }, t);
            assert_eq!(m.view(), IdleView::Disabled, "tick {t}");
        }
        let mut no_idle = inputs(0);
        no_idle.idle_secs = Unavailable("no idle source".into());
        tick(&mut m, no_idle, 9);
        assert_eq!(
            m.view(),
            IdleView::Disabled,
            "an unavailable idle source is not news while the rule is off"
        );
        // Turning the rule on shows it; turning it off again hides it at once.
        m.step(configure(rule(), timed(true)), T0.plus(10 * SECOND));
        tick(&mut m, inputs(5), 10);
        assert!(matches!(m.view(), IdleView::Watching { .. }));
        m.step(configure(IdleSettings::default(), timed(true)), T0.plus(11 * SECOND));
        assert_eq!(m.view(), IdleView::Disabled);
        // Cancel while watching skips this idle period; activity re-arms it.
        let mut m = machine(rule(), false);
        tick(&mut m, inputs(100), 0);
        m.step(IdleEvent::Cancel, T0.plus(SECOND));
        assert_eq!(acts(&tick(&mut m, inputs(2000), 5)), 0);
        tick(&mut m, inputs(1), 6);
        assert!(!tick(&mut m, inputs(700), 7).is_empty(), "new activity re-armed it");
    }

    #[test]
    fn without_an_idle_source_the_rule_is_not_available_and_never_acts() {
        let mut m = machine(rule(), false);
        let mut i = inputs(0);
        i.idle_secs = Unavailable("Linux without a desktop idle source".into());
        for t in 0..5 {
            assert_eq!(acts(&tick(&mut m, i.clone(), t * 1000)), 0);
        }
        assert!(matches!(m.view(), IdleView::Unavailable { ref reason } if reason.contains("idle source")));
    }

    #[test]
    fn act_only_follows_a_countdown_that_every_fresh_read_passed_over_all_short_sequences() {
        // Exhaustive over sequences of 6 events: the system is asked at most once per idle period and only from Countdown.
        let n = 7usize;
        for code in 0..n.pow(6) {
            let mut m = machine(rule(), false);
            let (mut c, mut asked, mut prev_countdown) = (code, 0, false);
            for step in 0..6i64 {
                let ev = match c % n {
                    0 => IdleEvent::Tick(Box::new(inputs(700 + step as u64 * 100))),
                    1 => IdleEvent::Tick(Box::new(inputs(3))),
                    2 => IdleEvent::Tick(Box::new({
                        let mut i = inputs(900);
                        i.audio = Available(true);
                        i
                    })),
                    3 => IdleEvent::Cancel,
                    4 => IdleEvent::Snooze { minutes: 1 },
                    5 => IdleEvent::ActFailed { why: "x".into() },
                    _ => IdleEvent::Tick(Box::new(inputs(0))),
                };
                c /= n;
                let was_countdown = matches!(m.view(), IdleView::Countdown { .. });
                let fx = m.step(ev, T0.plus(step * 61 * SECOND));
                if acts(&fx) > 0 {
                    assert!(was_countdown, "Act outside a countdown: sequence {code}");
                    asked += 1;
                }
                prev_countdown = was_countdown;
            }
            let _ = prev_countdown;
            assert!(asked <= 3, "sequence {code}");
        }
    }

    #[test]
    fn settings_are_off_by_default_clamped_and_optional_on_the_wire() {
        let d = IdleSettings::default();
        assert!(!d.enabled && d.ac_only && d.action == IdleAction::Sleep && d.after_secs == 1800 && d.countdown_secs == 60);
        assert!(!TimedSettings::default().enabled);
        let s = IdleSettings {
            after_secs: 1,
            countdown_secs: 5,
            exceptions: Exceptions {
                cpu_pct: Some(f32::NAN),
                disk_bytes_per_s: Some(1),
                net_bytes_per_s: Some(u64::MAX),
                programs: vec!["  a ".into(), "".into(), "x".repeat(300)],
                ..Default::default()
            },
            ..Default::default()
        }
        .normalised();
        assert_eq!((s.after_secs, s.countdown_secs), (60, MIN_COUNTDOWN_SECS));
        assert_eq!(
            (s.exceptions.cpu_pct, s.exceptions.disk_bytes_per_s, s.exceptions.net_bytes_per_s),
            (None, Some(1024), Some(10 << 30))
        );
        assert_eq!(s.exceptions.programs.len(), 2);
        assert_eq!(s.exceptions.programs[0], "a");
        assert_eq!(s.exceptions.programs[1].len(), 256);
        let j: IdleSettings = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert!(j.enabled && j.exceptions.audio);
        assert_eq!(IdleAction::ShutDown.verb(), "shut down");
        assert_eq!(IdleAction::Hibernate.verb(), "hibernate");
        let big = IdleSettings {
            countdown_secs: 99999,
            ..Default::default()
        }
        .normalised();
        assert_eq!(big.countdown_secs, MAX_COUNTDOWN_SECS);
    }

    #[test]
    fn a_warning_that_was_snoozed_comes_back_whole_and_cancel_ends_it() {
        let mut m = machine(rule(), true);
        m.step(due(IdleAction::Hibernate), T0);
        let fx = m.step(IdleEvent::Snooze { minutes: 10 }, T0.plus(5 * SECOND));
        assert!(fx.contains(&IdleEffect::HideCountdown));
        let until = T0.plus((10 * 60 + 5) * SECOND);
        let action = IdleAction::Hibernate;
        assert_eq!(m.timed_view().snoozed, Some(TimedSnooze { action, until }));
        assert!(!m.takes_timed(), "another one that is due waits");
        assert!(m.step(due(IdleAction::Sleep), T0.plus(6 * SECOND)).is_empty());
        // Nobody is at the computer and others are due, and yet all of them wait for it: at most one is there for a "Cancel".
        for at in (10..=600).step_by(5) {
            assert!(m.step(due(IdleAction::Sleep), T0.plus(at * SECOND)).is_empty(), "{at} s");
            assert!(tick(&mut m, inputs(5000), at).is_empty(), "{at} s");
            assert!(!matches!(m.view(), IdleView::Countdown { .. }), "{at} s");
        }
        let fx = tick(&mut m, inputs(5000), 605);
        let deadline = until.plus(60 * SECOND);
        assert_eq!(fx[0], IdleEffect::ShowCountdown { action, deadline });
        assert_eq!(m.timed_view().snoozed, None);
        assert_eq!(pass(&mut m, &inputs(1), 610, 660), 0);
        assert_eq!(acts(&tick(&mut m, inputs(1), 665)), 1);
        // A longer request than a day is a day.
        let mut m = machine(IdleSettings::default(), true);
        m.step(due(action), T0);
        m.step(IdleEvent::Snooze { minutes: 5000 }, T0);
        assert_eq!(m.timed_view().snoozed.unwrap().until, T0.plus(24 * HOUR));
        // Cancel while it is snoozed: nothing comes back, and the next one is taken.
        let mut m = machine(IdleSettings::default(), true);
        m.step(due(action), T0);
        m.step(IdleEvent::Snooze { minutes: 1 }, T0);
        assert_eq!(ends(&m.step(IdleEvent::Cancel, T0.plus(2 * SECOND))), [TimedEnd::Cancelled]);
        assert_eq!(m.timed_view().snoozed, None);
        assert_eq!(pass(&mut m, &inputs(1), 5, 300), 0);
        assert_eq!(m.view(), IdleView::Disabled);
        assert!(m.takes_timed());
    }

    #[test]
    fn using_the_computer_does_not_stop_a_timed_action_but_cancel_does() {
        let mut m = machine(IdleSettings::default(), true);
        let short = IdleEvent::TimedDue {
            order: order(IdleAction::Hibernate),
            countdown_secs: 5,
        };
        let fx = m.step(short, T0);
        let deadline = T0.plus(30 * SECOND);
        let action = IdleAction::Hibernate;
        assert_eq!(fx[0], IdleEffect::ShowCountdown { action, deadline }, "at least 30 s");
        assert_eq!(pass(&mut m, &inputs(1), 5, 25), 0);
        let fx = tick(&mut m, inputs(1), 30);
        assert_eq!((acts(&fx), ends(&fx)), (1, vec![TimedEnd::Asked]));
        let fx = m.step(IdleEvent::ActFailed { why: "no".into() }, T0.plus(31 * SECOND));
        assert_eq!(ends(&fx), [TimedEnd::Failed]);
        assert_eq!(m.view(), IdleView::Disabled, "the idle rule is off, so nothing is said about it");
        let mut m = machine(IdleSettings::default(), true);
        m.step(due(IdleAction::Sleep), T0);
        assert!(m.step(due(IdleAction::ShutDown), T0).is_empty(), "one at a time");
        assert_eq!(ends(&m.step(IdleEvent::Cancel, T0.plus(SECOND))), [TimedEnd::Cancelled]);
        assert_eq!(pass(&mut m, &inputs(5000), 5, 100), 0);
    }

    #[test]
    fn one_that_cannot_be_noted_waits_and_says_until_when() {
        let mut m = machine(rule(), true);
        let refused = || IdleEvent::TimedNotKept {
            order: order(IdleAction::ShutDown),
            why: "The disk is full.".into(),
        };
        assert_eq!(m.step(refused(), T0).len(), 1);
        assert!(m.step(refused(), T0.plus(5 * SECOND)).is_empty(), "it is logged once");
        let waiting = m.timed_view().waiting.unwrap();
        assert_eq!((waiting.why.as_str(), waiting.until), ("The disk is full.", T0.plus(GRACE_MS)));
        assert!(matches!(m.view(), IdleView::Watching { .. }), "the idle rule goes on by itself");
        m.step(configure(rule(), timed(false)), T0.plus(6 * SECOND));
        assert_eq!(m.timed_view().waiting, None);
        let mut m = machine(rule(), true);
        m.step(refused(), T0);
        m.step(due(IdleAction::ShutDown), T0.plus(5 * SECOND));
        assert_eq!(m.timed_view().waiting, None);
    }

    /// What can happen between the warning and its end.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Meanwhile {
        Nothing,
        ClockSetByASecond,
        SwitchedOff,
        Removed,
        OtherAction,
        OtherTime,
        Sleeps,
        SleptUnnoticed,
        ClockForward,
        ClockBack,
        LookedLate,
        LateAtZero,
        NobodyLooked,
        AgentRestarted,
    }

    const MEANWHILE: [Meanwhile; 14] = [
        Meanwhile::Nothing,
        Meanwhile::ClockSetByASecond,
        Meanwhile::SwitchedOff,
        Meanwhile::Removed,
        Meanwhile::OtherAction,
        Meanwhile::OtherTime,
        Meanwhile::Sleeps,
        Meanwhile::SleptUnnoticed,
        Meanwhile::ClockForward,
        Meanwhile::ClockBack,
        Meanwhile::LookedLate,
        Meanwhile::LateAtZero,
        Meanwhile::NobodyLooked,
        Meanwhile::AgentRestarted,
    ];

    /// One countdown from the warning to well after its end. Says how often the system was asked, and what was noted.
    fn one_countdown(
        m: &mut IdleMachine,
        idle: &IdleSettings,
        timed_now: &TimedSettings,
        shown: bool,
        what: Meanwhile,
        began: i64,
    ) -> (usize, Vec<TimedEnd>) {
        let i = inputs(5000);
        let (mut clock, mut steady) = (began, began);
        let (mut asked, mut noted) = (0, Vec::new());
        let mut look = |m: &mut IdleMachine, event, clock: i64, steady: i64| {
            let now = Moment {
                at: T0.plus(clock * SECOND),
                steady_ms: T0.millis() + steady * SECOND,
            };
            let fx = go(m, event, now);
            asked += acts(&fx);
            noted.extend(ends(&fx));
        };
        let Some(deadline) = m.next_deadline() else { panic!("no warning") };
        if shown {
            look(m, IdleEvent::Shown { deadline }, clock, steady);
        }
        for step in 1..=30 {
            (clock, steady) = (clock + 5, steady + 5);
            if step == 3 {
                let mut timed = timed_now.clone();
                let mut idle = idle.clone();
                match what {
                    // The other one comes at the end.
                    Meanwhile::Nothing | Meanwhile::LateAtZero => {}
                    Meanwhile::ClockSetByASecond => clock += 1,
                    Meanwhile::SwitchedOff => (timed.enabled, idle.enabled) = (false, false),
                    Meanwhile::Removed => {
                        timed.entries.clear();
                        idle.enabled = false;
                    }
                    Meanwhile::OtherAction => {
                        let other = |a| {
                            if a == IdleAction::Sleep {
                                IdleAction::ShutDown
                            } else {
                                IdleAction::Sleep
                            }
                        };
                        timed.entries.iter_mut().for_each(|e| e.action = other(e.action));
                        idle.action = other(idle.action);
                    }
                    Meanwhile::OtherTime => {
                        timed.entries.iter_mut().for_each(|e| e.at_minute = 0);
                        // The idle rule has no time of day.
                        idle.enabled = false;
                    }
                    Meanwhile::Sleeps => look(m, IdleEvent::Slept, clock, steady),
                    Meanwhile::SleptUnnoticed | Meanwhile::ClockForward => clock += 3600,
                    Meanwhile::ClockBack => clock -= 3600,
                    Meanwhile::LookedLate => (clock, steady) = (clock + 58, steady + 58),
                    Meanwhile::NobodyLooked => (clock, steady) = (clock + 3600, steady + 3600),
                    Meanwhile::AgentRestarted => {
                        // The entry has noted that it ran, and nothing else is left of the countdown.
                        *m = IdleMachine::new(m.rules.os);
                        timed.entries.iter_mut().for_each(|e| e.done = true);
                    }
                }
                look(m, configure(idle, timed), clock, steady);
            }
            // Dyno looks 5 seconds before the end and 20 after it: no long pause, and too late all the same.
            if step == 12 && what == Meanwhile::LateAtZero {
                (clock, steady) = (clock + 20, steady + 20);
            }
            // Somebody is at the computer from then on, so that the idle rule doesn't begin a warning of its own.
            let happened = if what == Meanwhile::LateAtZero { 12 } else { 3 };
            let used = step > happened && what != Meanwhile::Nothing && what != Meanwhile::ClockSetByASecond;
            let i = if used { inputs(0) } else { i.clone() };
            look(m, IdleEvent::Tick(Box::new(i)), clock, steady);
        }
        (asked, noted)
    }

    /// Every combination: the system, the action, by the idle rule, at a time or after a snooze, shown or not, and what happens meanwhile.
    #[test]
    fn nothing_is_carried_out_unless_every_answer_is_yes() {
        let mut looked = 0;
        for os in ["macos", "windows", "linux"] {
            for action in [IdleAction::Sleep, IdleAction::Hibernate, IdleAction::ShutDown] {
                // Written down here once more: sleep keeps open work, and hibernating does on Windows.
                let keeps_work = matches!((action, os), (IdleAction::Sleep, _) | (IdleAction::Hibernate, "windows"));
                for from in ["idle", "timed", "snoozed"] {
                    for in_a_window in [true, false] {
                        for what in MEANWHILE {
                            let case = format!("{os} {action:?} {from} in a window: {in_a_window} {what:?}");
                            looked += 1;
                            let idle = IdleSettings {
                                enabled: from == "idle",
                                action,
                                after_secs: 600,
                                countdown_secs: 60,
                                ..Default::default()
                            };
                            let timed_now = timed(from != "idle");
                            let mut m = IdleMachine::new(os);
                            m.step(configure(idle.clone(), timed_now.clone()), T0);
                            let mut began = 0;
                            if from == "idle" {
                                tick(&mut m, inputs(700), 0);
                            } else {
                                m.step(due(action), T0);
                            }
                            if from == "snoozed" {
                                m.step(IdleEvent::Snooze { minutes: 1 }, T0);
                                assert_eq!(pass(&mut m, &inputs(5000), 5, 60), 0, "{case}");
                                began = 60;
                            }
                            let (asked, noted) = one_countdown(&mut m, &idle, &timed_now, in_a_window, what, began);
                            let fine = matches!(what, Meanwhile::Nothing | Meanwhile::ClockSetByASecond);
                            let expected = usize::from(fine && (in_a_window || keeps_work));
                            assert_eq!(asked, expected, "{case}");
                            let first = match () {
                                () if from == "idle" || what == Meanwhile::AgentRestarted => None,
                                () if expected == 1 => Some(TimedEnd::Asked),
                                () if fine => Some(TimedEnd::NotShown),
                                () => Some(TimedEnd::Missed),
                            };
                            assert_eq!(noted.first().copied(), first, "{case}");
                        }
                    }
                }
            }
        }
        assert_eq!(looked, 3 * 3 * 3 * 2 * 14);
    }

    /// Noting that the system is asked takes time, up to seconds on a busy disk. What happens in that time still counts.
    #[test]
    fn what_happens_while_it_is_noted_stops_the_request() {
        type Happens = fn(&mut IdleMachine) -> Vec<IdleEffect>;
        const ZERO: Timestamp = Timestamp(T0.0 + 60 * SECOND);
        fn off() -> IdleEvent {
            configure(IdleSettings::default(), timed(false))
        }
        // What happens, how far each clock goes on meanwhile, how often the system is asked, and what is noted.
        type Case = (&'static str, Happens, i64, i64, usize, &'static [TimedEnd]);
        let table: [Case; 9] = [
            ("nothing", |_| vec![], 0, 0, 1, &[]),
            ("a cancel", |m| m.step(IdleEvent::Cancel, ZERO), 0, 0, 0, &[TimedEnd::Cancelled]),
            ("switched off", |m| m.step(off(), ZERO), 0, 0, 0, &[TimedEnd::Missed]),
            ("sleep", |m| m.step(IdleEvent::Slept, ZERO), 0, 0, 0, &[TimedEnd::Missed]),
            (
                "the end of the agent",
                |m| m.step(IdleEvent::Stops, ZERO),
                0,
                0,
                0,
                &[TimedEnd::Missed],
            ),
            (
                "a snooze",
                |m| m.step(IdleEvent::Snooze { minutes: 5 }, ZERO),
                0,
                0,
                0,
                &[TimedEnd::Began],
            ),
            ("a slow disk", |_| vec![], 11, 11, 0, &[TimedEnd::Missed]),
            ("the clock is set back by a second", |_| vec![], -1, 0, 0, &[]),
            ("another clock", |_| vec![], 9, 0, 0, &[TimedEnd::Missed]),
        ];
        for from_idle in [false, true] {
            for (what, happens, clock, steady, asked, noted) in table {
                let mut idle = rule();
                (idle.enabled, idle.action) = (from_idle, IdleAction::ShutDown);
                let mut m = machine(idle, !from_idle);
                if from_idle {
                    tick(&mut m, inputs(700), 0);
                } else {
                    m.step(due(IdleAction::ShutDown), T0);
                }
                shown(&mut m);
                assert_eq!(pass(&mut m, &inputs(700), 5, 55), 0);
                let fx = m.step(IdleEvent::Tick(Box::new(inputs(700))), ZERO);
                assert!(is_ready(&fx) && acts(&fx) == 0, "{what}");
                let mut fx = happens(&mut m);
                let now = Moment {
                    at: ZERO.plus(clock * SECOND),
                    steady_ms: ZERO.millis() + steady * SECOND,
                };
                fx.extend(m.step(IdleEvent::Ask, now));
                assert_eq!(acts(&fx), asked, "{what}, idle rule {from_idle}");
                assert_eq!(ends(&fx), if from_idle { &[] } else { noted }, "{what}");
                assert_eq!(acts(&m.step(IdleEvent::Ask, now)), 0, "{what}: asked once at most");
            }
        }
    }

    /// A sleep, another clock and a start of Dyno begin it anew. A Dyno that was only busy goes on.
    #[test]
    fn the_machine_knows_since_when_the_computer_is_awake() {
        let mut m = IdleMachine::new("windows");
        assert_eq!(m.awake_since(), None);
        let mut look = |event, clock: i64, steady: i64| {
            let now = Moment {
                at: T0.plus(clock * SECOND),
                steady_ms: T0.millis() + steady * SECOND,
            };
            m.step(event, now);
            m.awake_since().unwrap().since(T0) / SECOND
        };
        let tick = || IdleEvent::Tick(Box::new(inputs(1)));
        assert_eq!(look(tick(), 0, 0), 0, "Dyno starts");
        assert_eq!(look(tick(), 5, 5), 0);
        assert_eq!(look(tick(), 305, 305), 0, "busy for five minutes");
        assert_eq!(look(tick(), 306, 305), 0, "the clock is set right by a second");
        assert_eq!(look(tick(), 900, 310), 900, "asleep, and no news of it");
        assert_eq!(look(IdleEvent::Slept, 1000, 410), 1000, "the system says that it slept");
        assert_eq!(look(tick(), 1005, 415), 1000);
        assert_eq!(look(tick(), 500, 420), 500, "the clock is set back");
    }

    #[test]
    fn a_snooze_ends_with_what_would_end_the_warning() {
        for (what, event, clock) in [
            ("switched off", configure(IdleSettings::default(), timed(false)), 5),
            (
                "removed",
                configure(
                    IdleSettings::default(),
                    TimedSettings {
                        enabled: true,
                        entries: vec![],
                    },
                ),
                5,
            ),
            ("asleep", IdleEvent::Slept, 5),
            ("clock forward", IdleEvent::Tick(Box::new(inputs(1))), 3600),
            ("clock back", IdleEvent::Tick(Box::new(inputs(1))), -3600),
        ] {
            let mut m = machine(IdleSettings::default(), true);
            m.step(due(IdleAction::ShutDown), T0);
            m.step(IdleEvent::Snooze { minutes: 30 }, T0);
            let now = Moment {
                at: T0.plus(clock * SECOND),
                steady_ms: T0.millis() + 5 * SECOND,
            };
            assert_eq!(ends(&m.step(event, now)), [TimedEnd::Missed], "{what}");
            assert_eq!(m.timed_view().snoozed, None, "{what}");
        }
    }

    #[test]
    fn a_warning_shown_in_the_last_seconds_was_not_shown() {
        for (at, asked) in [(45, 1), (46, 0)] {
            let mut m = machine(IdleSettings::default(), true);
            m.step(due(IdleAction::ShutDown), T0);
            assert_eq!(pass(&mut m, &inputs(1), 5, 40), 0);
            let deadline = m.next_deadline().unwrap();
            m.step(IdleEvent::Shown { deadline }, T0.plus(at * SECOND));
            assert_eq!(pass(&mut m, &inputs(1), 50, 60), asked, "shown at {at} s");
        }
        // Another countdown was meant.
        let mut m = machine(IdleSettings::default(), true);
        m.step(due(IdleAction::ShutDown), T0);
        m.step(IdleEvent::Shown { deadline: T0 }, T0);
        assert_eq!(pass(&mut m, &inputs(1), 5, 60), 0);
    }

    #[test]
    fn the_idle_rule_says_that_its_warning_was_not_shown() {
        let mut m = machine(
            IdleSettings {
                action: IdleAction::ShutDown,
                ..rule()
            },
            false,
        );
        tick(&mut m, inputs(700), 0);
        assert_eq!(pass(&mut m, &inputs(800), 5, 55), 0);
        let fx = tick(&mut m, inputs(800), 60);
        assert!(fx
            .iter()
            .any(|f| matches!(f, IdleEffect::Tell { title, .. } if title == "The idle rule did not shut down")));
        assert!(matches!(m.view(), IdleView::Stopped { ref why } if why.starts_with("Dyno did not shut down. The warning was not shown")));
        assert_eq!(
            pass(&mut m, &inputs(900), 65, 300),
            0,
            "it doesn't begin again while nobody is there"
        );
    }
}
