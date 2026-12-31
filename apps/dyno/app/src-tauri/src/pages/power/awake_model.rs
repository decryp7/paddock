//! What the tab "Keep awake" says, and what it asks the agent for.

use crate::pages::clock::clock;
use crate::pages::parts::Tone;
use crate::pages::words::{moment, rate};
use dyno_core::power::awake::{AwakeScope, AwakeSpec, AwakeUntil, AwakeView, BusyCond, BusyNow};
use dyno_core::power::settings::KeepAwakeSettings;
use dyno_core::process::{Measured, ProcessRef, ProcessSample};
use dyno_core::time::Timestamp;
use gpui::field::Entry;
use gpui::number::Region;
use jiff::tz::TimeZone;

/// The lengths that are offered, in the order of the menu in the tray.
pub(super) const LENGTHS: [(&str, &str, AwakeUntil); 5] = [
    ("for-30", "30 minutes", AwakeUntil::For { minutes: 30 }),
    ("for-60", "1 hour", AwakeUntil::For { minutes: 60 }),
    ("for-120", "2 hours", AwakeUntil::For { minutes: 120 }),
    ("for-240", "4 hours", AwakeUntil::For { minutes: 240 }),
    ("until-stopped", "Until I stop it", AwakeUntil::Indefinite),
];
/// The one that is chosen until the person chooses: an hour.
pub(super) const USUAL: usize = 1;

/// "1 hour 30 minutes", "2 days".
pub(super) fn length(minutes: i64) -> String {
    let part = |n: i64, one: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {one}s")),
    };
    let parts = [
        part(minutes / 1440, "day"),
        part(minutes % 1440 / 60, "hour"),
        part(minutes % 60, "minute"),
    ];
    let said: Vec<_> = parts.into_iter().flatten().collect();
    if said.is_empty() {
        "less than a minute".into()
    } else {
        said.join(" ")
    }
}

/// How long until `end`.
pub(super) fn left(end: Timestamp, now: Timestamp) -> String {
    length(end.since(now).max(0) / 60_000)
}

/// "1:05".
pub(super) fn minutes_seconds(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// What a hold waits for, behind "Keep awake" or "You, ".
fn until(until: &AwakeUntil) -> String {
    match until {
        AwakeUntil::Indefinite => "until you stop it".into(),
        AwakeUntil::For { minutes } => format!("for {}", length((*minutes).into())),
        AwakeUntil::At { minute_of_day } => format!("until {}", clock(*minute_of_day)),
        AwakeUntil::WhileProcess { .. } => "while the program you chose runs".into(),
        AwakeUntil::WhileBusy { .. } => "while the computer is busy".into(),
    }
}

/// The state in one line.
pub(super) fn headline(view: &AwakeView, now: Timestamp) -> (Tone, String) {
    match view {
        AwakeView::Off => (Tone::Info, "Not keeping your computer awake".into()),
        AwakeView::Holding { busy: Some(busy), .. } if busy.active => (Tone::Good, format!("Keeping awake: {}", busy.detail)),
        AwakeView::Holding { busy: Some(_), .. } => (Tone::Info, "Waiting for the computer to get busy".into()),
        AwakeView::Holding { ends: Some(ends), .. } => (Tone::Good, format!("Keeping awake, {} left", left(*ends, now))),
        AwakeView::Holding { spec, .. } => (Tone::Good, format!("Keeping awake {}", until(&spec.until))),
        AwakeView::Waiting { .. } => (Tone::Info, "Paused".into()),
        AwakeView::Ended { why, .. } => (Tone::Warning, format!("Keep awake ended: {why}")),
    }
}

/// The sentence below it. `goes_on`: the agent runs on after Quit.
pub(super) fn about(view: &AwakeView, goes_on: Option<bool>) -> String {
    match view {
        AwakeView::Off => "While this is off, your computer sleeps by its own settings.".into(),
        AwakeView::Holding { busy, .. } => {
            let line = busy.as_ref().map(busy_line).unwrap_or_default();
            let ends = match goes_on {
                Some(true) => {
                    "Closing the window or quitting Dyno does not end it. \"Quit and stop measuring\" or restarting the computer does."
                }
                Some(false) | None => "Closing the window does not end it. Quitting Dyno or restarting the computer does.",
            };
            format!("{line}{}{ends}", if line.is_empty() { "" } else { " " })
        }
        AwakeView::Waiting { why, .. } => format!(
            "{}. Dyno goes on with it when the computer wakes, if the time has not run out.",
            capital(why)
        ),
        AwakeView::Ended { .. } => {
            "Dyno is not keeping the computer awake any more. This does not turn itself on again after a restart.".into()
        }
    }
}

fn busy_line(busy: &BusyNow) -> String {
    match busy.release_in_secs {
        _ if busy.active => "It holds while any of the conditions below holds.".into(),
        Some(rest) => format!(
            "Quiet for {}. It lets go in {} unless the computer gets busy again.",
            minutes_seconds(busy.quiet_secs),
            minutes_seconds(rest)
        ),
        None => format!("Quiet for {}.", minutes_seconds(busy.quiet_secs)),
    }
}

/// With a capital at its beginning.
pub(super) fn capital(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    first + chars.as_str()
}

/// What is known of the hold.
pub(super) fn facts(view: &AwakeView, now: Timestamp, zone: &TimeZone, region: &Region) -> Vec<(&'static str, String)> {
    let (AwakeView::Holding { spec, since, ends, .. } | AwakeView::Waiting { spec, since, ends, .. }) = view else {
        return Vec::new();
    };
    let at = |at| moment(at, now, zone, region);
    let keeps = match spec.scope {
        AwakeScope::SystemAndDisplay => "Computer and display",
        AwakeScope::System => "Computer (the display may turn off)",
    };
    let mut facts = vec![
        ("Keeps awake", keeps.to_owned()),
        ("Started by", format!("You, {}", until(&spec.until))),
    ];
    if let AwakeUntil::WhileBusy { conds, .. } = &spec.until {
        let conds: Vec<_> = conds.iter().map(|c| condition(c, region)).collect();
        facts.push(("Conditions", capital(&conds.join(" or "))));
    }
    facts.push(("Since", at(*since)));
    facts.extend(ends.map(|ends| ("Ends", at(ends))));
    facts
}

fn condition(condition: &BusyCond, region: &Region) -> String {
    match condition {
        BusyCond::Cpu { above_pct } => format!("processor above {above_pct}\u{a0}%"),
        BusyCond::Network { above_bytes_per_s } => format!("network above {}", rate(*above_bytes_per_s as f64, region)),
        BusyCond::Disk { above_bytes_per_s } => format!("disk above {}", rate(*above_bytes_per_s as f64, region)),
        BusyCond::Process { program } => format!("{program} runs"),
    }
}

/// The words of the button that begins this.
pub(super) fn begin(what: &AwakeUntil) -> String {
    match what {
        AwakeUntil::Indefinite => "Keep awake until I stop it".into(),
        what => format!("Keep awake {}", until(what)),
    }
}

/// What the button after a hold that ended begins, with its words: the same again. A program that was followed may be gone, so that isn't
/// begun again.
pub(super) fn again(last: Option<&AwakeSpec>, display: bool) -> (AwakeSpec, String) {
    match last {
        Some(last) if !matches!(last.until, AwakeUntil::WhileProcess { .. }) => (last.clone(), format!("{} again", begin(&last.until))),
        _ => {
            let (_, _, until) = LENGTHS[USUAL].clone();
            let words = begin(&until);
            (spec(until, display), words)
        }
    }
}

/// The request.
pub(super) fn spec(until: AwakeUntil, display: bool) -> AwakeSpec {
    let scope = if display {
        AwakeScope::SystemAndDisplay
    } else {
        AwakeScope::System
    };
    AwakeSpec { scope, until }
}

/// Which conditions of "while the computer is busy" are turned on.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Busy {
    pub processor: bool,
    pub network: bool,
    pub disk: bool,
}

impl Default for Busy {
    fn default() -> Self {
        Self {
            processor: true,
            network: false,
            disk: false,
        }
    }
}

impl Busy {
    /// Those of a hold.
    pub fn of(spec: &AwakeSpec) -> Option<Self> {
        let AwakeUntil::WhileBusy { conds, .. } = &spec.until else {
            return None;
        };
        let has = |f: fn(&BusyCond) -> bool| conds.iter().any(f);
        Some(Self {
            processor: has(|c| matches!(c, BusyCond::Cpu { .. })),
            network: has(|c| matches!(c, BusyCond::Network { .. })),
            disk: has(|c| matches!(c, BusyCond::Disk { .. })),
        })
    }

    /// What is asked for with these limits. `None`: no condition is turned on.
    pub fn until(&self, limits: &KeepAwakeSettings) -> Option<AwakeUntil> {
        let conds: Vec<_> = [
            self.processor.then_some(BusyCond::Cpu { above_pct: limits.cpu_pct }),
            self.network.then_some(BusyCond::Network {
                above_bytes_per_s: limits.net_bytes_per_s,
            }),
            self.disk.then_some(BusyCond::Disk {
                above_bytes_per_s: limits.disk_bytes_per_s,
            }),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!conds.is_empty()).then_some(AwakeUntil::WhileBusy {
            conds,
            grace_secs: limits.grace_secs,
        })
    }
}

/// The limits that count now: those of the hold that runs, and what it has no limit for, from the settings.
pub(super) fn limits(settings: &KeepAwakeSettings, view: &AwakeView) -> KeepAwakeSettings {
    let mut limits = settings.clone();
    if let AwakeView::Holding { spec, .. } | AwakeView::Waiting { spec, .. } = view {
        if let AwakeUntil::WhileBusy { conds, grace_secs } = &spec.until {
            limits.grace_secs = *grace_secs;
            for cond in conds {
                match cond {
                    BusyCond::Cpu { above_pct } => limits.cpu_pct = *above_pct,
                    BusyCond::Network { above_bytes_per_s } => limits.net_bytes_per_s = *above_bytes_per_s,
                    BusyCond::Disk { above_bytes_per_s } => limits.disk_bytes_per_s = *above_bytes_per_s,
                    BusyCond::Process { .. } => {}
                }
            }
        }
    }
    limits
}

/// The programs that can be followed, by name. A program is known by its number and its start time: the system gives the number of one
/// that ended to another. So one without a start time isn't offered; the second value says how many those are.
pub(super) fn programs(all: &[ProcessSample]) -> (Vec<(Entry, ProcessRef)>, usize) {
    let mut sorted: Vec<_> = all.iter().collect();
    sorted.sort_by_cached_key(|p| (p.name.to_lowercase(), p.pid));
    let known: Vec<_> = sorted
        .iter()
        .filter_map(|p| {
            let Measured::Value(started) = p.started else { return None };
            let entry = Entry {
                value: format!("{}-{}", p.pid, started.millis()),
                label: format!("{} (process {})", p.name, p.pid).into(),
            };
            let program = ProcessRef {
                pid: p.pid,
                started: Some(started),
            };
            Some((entry, program))
        })
        .collect();
    let left_out = all.len() - known.len();
    (known, left_out)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, said};
    use super::*;
    use dyno_core::process::UnavailableReason;
    use dyno_core::time::{HOUR, MINUTE};
    use dyno_platform::fake::process;

    const NOW: Timestamp = Timestamp(1_000 * HOUR);

    fn holding(until: AwakeUntil, ends: Option<Timestamp>, busy: Option<BusyNow>) -> AwakeView {
        AwakeView::Holding {
            spec: spec(until, false),
            since: Timestamp(999 * HOUR),
            ends,
            os_ref: "7".into(),
            busy,
        }
    }

    fn while_busy() -> AwakeUntil {
        AwakeUntil::WhileBusy {
            conds: vec![
                BusyCond::Cpu { above_pct: 30.0 },
                BusyCond::Disk {
                    above_bytes_per_s: 2 * 1024 * 1024,
                },
                BusyCond::Process { program: "render".into() },
            ],
            grace_secs: 45,
        }
    }

    fn busy(active: bool) -> BusyNow {
        BusyNow {
            active,
            detail: "CPU at 72%".into(),
            quiet_secs: 65,
            release_in_secs: Some(55),
        }
    }

    #[test]
    fn every_state_of_keep_awake_has_its_headline_and_a_sentence() {
        let until_later = holding(AwakeUntil::For { minutes: 90 }, Some(NOW.plus(61 * MINUTE + 1)), None);
        let paused = AwakeView::Waiting {
            spec: spec(AwakeUntil::Indefinite, true),
            why: "the lid was closed".into(),
            since: NOW,
            ends: None,
        };
        let ended = AwakeView::Ended {
            why: "Dyno restarted".into(),
            at: NOW,
        };
        for (view, tone, line, below) in [
            (
                AwakeView::Off,
                Tone::Info,
                "Not keeping your computer awake",
                "sleeps by its own settings",
            ),
            (until_later, Tone::Good, "Keeping awake, 1 hour 1 minute left", "Closing the window"),
            (
                holding(AwakeUntil::Indefinite, None, None),
                Tone::Good,
                "Keeping awake until you stop it",
                "Closing the window",
            ),
            (
                holding(while_busy(), None, Some(busy(true))),
                Tone::Good,
                "Keeping awake: CPU at 72%",
                "It holds while any of the conditions below holds. Closing",
            ),
            (
                holding(while_busy(), None, Some(busy(false))),
                Tone::Info,
                "Waiting for the computer to get busy",
                "Quiet for 1:05. It lets go in 0:55 unless",
            ),
            (
                paused,
                Tone::Info,
                "Paused",
                "The lid was closed. Dyno goes on with it when the computer wakes",
            ),
            (
                ended,
                Tone::Warning,
                "Keep awake ended: Dyno restarted",
                "does not turn itself on again",
            ),
        ] {
            assert_eq!(headline(&view, NOW), (tone, line.to_owned()));
            assert!(about(&view, None).contains(below), "{line}: {}", about(&view, None));
        }
    }

    #[test]
    fn a_hold_says_what_it_keeps_who_began_it_and_when_it_ends() {
        let facts = |view: &AwakeView| said(&facts(view, NOW, &TimeZone::UTC, &british()));
        assert_eq!(
            facts(&holding(while_busy(), None, None)),
            [
                "Keeps awake: Computer (the display may turn off)",
                "Started by: You, while the computer is busy",
                "Conditions: Processor above 30 % or disk above 2 MB/s or render runs",
                "Since: 15:00",
            ]
        );
        let paused = AwakeView::Waiting {
            spec: spec(AwakeUntil::At { minute_of_day: 1110 }, true),
            why: String::new(),
            since: NOW,
            ends: Some(NOW.plus(HOUR)),
        };
        assert_eq!(
            facts(&paused),
            [
                "Keeps awake: Computer and display",
                "Started by: You, until 18:30",
                "Since: 16:00",
                "Ends: 17:00"
            ]
        );
        assert!(facts(&AwakeView::Off).is_empty());
    }

    #[test]
    fn lengths_are_written_out() {
        let all = [0, 1, 30, 60, 90, 1440, 2 * 1440 + 125].map(length);
        assert_eq!(
            all,
            [
                "less than a minute",
                "1 minute",
                "30 minutes",
                "1 hour",
                "1 hour 30 minutes",
                "1 day",
                "2 days 2 hours 5 minutes"
            ]
        );
        assert_eq!(left(NOW, NOW.plus(HOUR)), "less than a minute", "the time is over");
        let buttons = LENGTHS.map(|(_, _, until)| begin(&until));
        assert_eq!(
            buttons,
            [
                "Keep awake for 30 minutes",
                "Keep awake for 1 hour",
                "Keep awake for 2 hours",
                "Keep awake for 4 hours",
                "Keep awake until I stop it"
            ]
        );
    }

    #[test]
    fn again_begins_what_ended_but_no_program_that_may_be_gone() {
        let last = spec(AwakeUntil::For { minutes: 120 }, true);
        assert_eq!(again(Some(&last), false), (last.clone(), "Keep awake for 2 hours again".into()));
        let hour = (spec(AwakeUntil::For { minutes: 60 }, true), "Keep awake for 1 hour".to_owned());
        assert_eq!(again(None, true), hour);
        let program = AwakeUntil::WhileProcess {
            process: ProcessRef {
                pid: 7,
                started: Some(NOW),
            },
        };
        assert_eq!(again(Some(&spec(program, false)), true), hour);
    }

    /// The request has the limits of the settings. A hold that runs shows its own.
    #[test]
    fn the_conditions_are_those_that_are_on_with_the_limits_that_count() {
        let settings = KeepAwakeSettings::default();
        let all = Busy {
            processor: true,
            network: true,
            disk: true,
        };
        let wanted = vec![
            BusyCond::Cpu { above_pct: 50.0 },
            BusyCond::Network {
                above_bytes_per_s: 512_000,
            },
            BusyCond::Disk {
                above_bytes_per_s: 5_242_880,
            },
        ];
        assert_eq!(
            all.until(&settings),
            Some(AwakeUntil::WhileBusy {
                conds: wanted,
                grace_secs: 120
            })
        );
        let none = Busy {
            processor: false,
            ..Busy::default()
        };
        assert_eq!(none.until(&settings), None);

        let its = Busy::of(&spec(while_busy(), false)).unwrap();
        assert_eq!((its.processor, its.network, its.disk), (true, false, true));
        assert_eq!(Busy::of(&spec(AwakeUntil::Indefinite, false)), None);
        let its = limits(&settings, &holding(while_busy(), None, Some(busy(true))));
        assert_eq!(
            (its.cpu_pct, its.net_bytes_per_s, its.disk_bytes_per_s, its.grace_secs),
            (30.0, 512_000, 2_097_152, 45)
        );
        assert_eq!(limits(&settings, &AwakeView::Off), settings);
    }

    /// The agent refuses one as well, because its number alone may belong to another program by then.
    #[test]
    fn a_program_without_a_start_time_cant_be_followed() {
        let started = |pid, name: &str, at| {
            let mut p = process(pid, name, 0.0);
            p.started = at;
            p
        };
        let hidden = Measured::Unavailable {
            reason: UnavailableReason::NeedsAdmin,
        };
        let all = [
            started(9, "zoo", Measured::Value(Timestamp(5))),
            started(8, "Editor", Measured::Value(Timestamp(3))),
            started(4, "kernel", hidden),
            started(2, "editor", Measured::Value(Timestamp(4))),
        ];
        let (programs, left_out) = programs(&all);
        let said: Vec<_> = programs.iter().map(|(e, _)| (e.value.as_str(), e.label.as_ref())).collect();
        assert_eq!(
            said,
            [
                ("2-4", "editor (process 2)"),
                ("8-3", "Editor (process 8)"),
                ("9-5", "zoo (process 9)")
            ]
        );
        assert_eq!(left_out, 1);
        assert_eq!((programs[0].1.pid, programs[0].1.started), (2, Some(Timestamp(4))));
    }
}
