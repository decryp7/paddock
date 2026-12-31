//! The tray's Keep awake entries (ADR 0032 section 13), as pure functions: what the submenu offers for the agent's power view,
//! and what a chosen entry asks the agent to do. The tray draws the entries ([`crate::tray_edge`]); the shell sends the request.

use dyno_core::grouping::AppGroup;
use dyno_core::power::awake::{AwakeScope, AwakeSpec, AwakeUntil, AwakeView, BusyCond};
use dyno_core::power::idle::IdleView;
use dyno_core::power::settings::KeepAwakeSettings;
use dyno_core::power::{Capability, PowerView};
use dyno_core::process::ProcessRef;
use dyno_core::time::Timestamp;
use jiff::tz::TimeZone;

/// Entry ids; the shell's tray hands a chosen id back to [`action_of`].
pub const PREFIX: &str = "dy.awake.";
pub(crate) const STOP: &str = "dy.awake.stop";

/// The durations the submenu offers, in order: id, text, minutes (`None` = until stopped).
const CHOICES: [(&str, &str, Option<u32>); 5] = [
    ("dy.awake.30", "30 minutes", Some(30)),
    ("dy.awake.60", "1 hour", Some(60)),
    ("dy.awake.120", "2 hours", Some(120)),
    ("dy.awake.240", "4 hours", Some(240)),
    ("dy.awake.indefinite", "Until I stop it", None),
];

/// One entry of the submenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The id handed back when chosen.
    pub id: String,
    /// The words.
    pub text: String,
    /// Whether it can be chosen.
    pub enabled: bool,
    /// Whether it shows a tick (the hold that is active).
    pub checked: bool,
}

/// The submenu and its header line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    /// A line above the submenu while a hold is active or has ended (always words).
    pub header: Option<String>,
    /// The durations and "Turn off".
    pub entries: Vec<Entry>,
    /// "Keep the display on" (ticked when the next hold keeps it on).
    pub display: Entry,
    /// "While busy" conditions.
    pub busy: Vec<Entry>,
    /// "Until a program quits": the busiest programs now.
    pub programs: Vec<Entry>,
    /// While a sleep or shut down countdown runs: "Cancel sleep" and "Snooze 30 minutes". While one is snoozed: only the first.
    pub countdown: Vec<Entry>,
    /// The countdown's line ("Will sleep at 14:05:30"), when one runs; the other header lines are about keeping awake.
    pub countdown_header: Option<String>,
}

/// A chosen entry's request.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Hold as asked.
    Start(AwakeSpec),
    /// Release.
    Stop,
    /// Flip "Keep the display on" for the next hold.
    ToggleDisplay,
    /// Cancel the countdown to sleep, hibernate or shut down.
    CancelIdle,
    /// Snooze the countdown for half an hour.
    SnoozeIdle,
}

pub(crate) const CANCEL_IDLE: &str = "dy.awake.cancel-idle";
pub(crate) const SNOOZE_IDLE: &str = "dy.awake.snooze-idle";

pub(crate) const DISPLAY: &str = "dy.awake.display";
const BUSY: [(&str, &str); 4] = [
    ("dy.awake.busy.cpu", "CPU is busy"),
    ("dy.awake.busy.network", "Network is busy"),
    ("dy.awake.busy.disk", "Disk is busy"),
    ("dy.awake.busy.any", "CPU, network or disk is busy"),
];
const PROGRAM_PREFIX: &str = "dy.awake.prog.";
/// How many programs the submenu lists.
pub const MAX_PROGRAMS: usize = 8;

/// How often the list of programs may change, in milliseconds. A new menu closes the one that is open.
pub const PROGRAMS_EVERY: i64 = 60_000;

/// A program that the menu offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Its number and its start: the system gives the number again.
    pub process: ProcessRef,
    /// Its name.
    pub name: String,
}

/// The programs that the menu offers.
#[derive(Debug, Default)]
pub struct Programs {
    shown: Vec<Program>,
    /// When it was looked last, in milliseconds since the Unix epoch.
    looked: Option<i64>,
}

impl Programs {
    /// Takes these apps, the busiest first, and says whether the menu changes. It doesn't for another order, before [`PROGRAMS_EVERY`] is over
    /// and while a countdown runs, whose Cancel the person may be about to choose.
    pub fn renew(&mut self, busiest: &[AppGroup], now_ms: i64, counting: bool) -> bool {
        if counting || self.looked.is_some_and(|at| (0..PROGRAMS_EVERY).contains(&(now_ms - at))) {
            return false;
        }
        self.looked = Some(now_ms);
        let program = |app: &AppGroup| {
            let process = app.first()?;
            Some(Program {
                process,
                name: app.name.clone(),
            })
        };
        let mut now: Vec<_> = busiest.iter().filter_map(program).take(MAX_PROGRAMS).collect();
        now.sort_by_cached_key(|p| (p.name.to_lowercase(), p.process));
        let changed = now != self.shown;
        self.shown = now;
        changed
    }

    /// What the menu offers.
    pub fn shown(&self) -> &[Program] {
        &self.shown
    }
}

/// "14:05:30": when a countdown ends.
pub(crate) fn clock_time(at: Timestamp, zone: &TimeZone) -> Option<String> {
    // conformance: dropped-error — whoever shows it says that the time is not known
    let at = jiff::Timestamp::from_millisecond(at.millis()).ok()?;
    Some(at.to_zoned(zone.clone()).strftime("%H:%M:%S").to_string())
}

/// "14:05", and on another day than `from` "Fri 14:05".
fn until(ends: Timestamp, from: Timestamp, zone: &TimeZone) -> Option<String> {
    let local = |at: Timestamp| {
        // conformance: dropped-error — a time that no calendar has is left out
        let at = jiff::Timestamp::from_millisecond(at.millis()).ok()?;
        Some(at.to_zoned(zone.clone()))
    };
    let (ends, from) = (local(ends)?, local(from)?);
    let form = if ends.date() == from.date() { "%H:%M" } else { "%a %H:%M" };
    Some(ends.strftime(form).to_string())
}

/// The menu for `view`. It says when something ends and not how long that takes, so it stays the same while only time goes by.
pub fn menu(view: &PowerView, programs: &[Program], display: bool, zone: &TimeZone) -> Menu {
    let usable = matches!(view.caps.keep_awake, Capability::Known);
    let active_minutes = match &view.awake {
        AwakeView::Holding { spec, .. } | AwakeView::Waiting { spec, .. } => match spec.until {
            AwakeUntil::For { minutes } => Some(Some(minutes)),
            AwakeUntil::Indefinite => Some(None),
            _ => None,
        },
        _ => None,
    };
    let header = match &view.awake {
        AwakeView::Off => None,
        AwakeView::Holding { ends, since, .. } => {
            let until = ends.and_then(|ends| until(ends, *since, zone));
            Some(until.map_or_else(|| "Keeping awake".into(), |until| format!("Keeping awake until {until}")))
        }
        AwakeView::Waiting { .. } => Some("Keep awake paused while asleep".into()),
        AwakeView::Ended { why, .. } => Some(format!("Keep awake ended: {why}")),
    };
    let mut entries: Vec<Entry> = CHOICES
        .iter()
        .map(|(id, text, minutes)| Entry {
            id: (*id).into(),
            text: (*text).into(),
            enabled: usable,
            checked: active_minutes == Some(*minutes),
        })
        .collect();
    let active = !matches!(view.awake, AwakeView::Off | AwakeView::Ended { .. });
    entries.push(Entry {
        id: STOP.into(),
        text: "Turn off".into(),
        enabled: active,
        checked: false,
    });
    let busy = BUSY
        .iter()
        .map(|(id, text)| Entry {
            id: (*id).into(),
            text: (*text).into(),
            enabled: usable,
            checked: false,
        })
        .collect();
    let programs = programs
        .iter()
        .take(MAX_PROGRAMS)
        .filter_map(|p| {
            let started = p.process.started?;
            Some(Entry {
                id: format!("{PROGRAM_PREFIX}{}.{}", p.process.pid, started.millis()),
                text: p.name.clone(),
                enabled: usable,
                checked: false,
            })
        })
        .collect();
    let display = Entry {
        id: DISPLAY.into(),
        text: "Keep the display on".into(),
        enabled: usable,
        checked: display,
    };
    let cancel = |verb: &str| Entry {
        id: CANCEL_IDLE.into(),
        text: format!("Cancel {verb}"),
        enabled: true,
        checked: false,
    };
    let (countdown_header, countdown) = match &view.idle {
        IdleView::Countdown { action, deadline, .. } => {
            let verb = action.verb();
            let text = match clock_time(*deadline, zone) {
                Some(at) => format!("Will {verb} at {at}"),
                None => format!("Will {verb}, the time is not known"),
            };
            (
                Some(text),
                vec![
                    cancel(verb),
                    Entry {
                        id: SNOOZE_IDLE.into(),
                        text: "Snooze 30 minutes".into(),
                        enabled: true,
                        checked: false,
                    },
                ],
            )
        }
        IdleView::Acting { action, .. } => (Some(format!("Waiting for the system to {}", action.verb())), Vec::new()),
        _ => match &view.timed.snoozed {
            Some(snoozed) => {
                let verb = snoozed.action.verb();
                let until = clock_time(snoozed.until, zone).unwrap_or_else(|| "a time that is not known".into());
                (Some(format!("Will {verb}, snoozed until {until}")), vec![cancel(verb)])
            }
            None => (None, Vec::new()),
        },
    };
    Menu {
        header,
        entries,
        display,
        busy,
        programs,
        countdown,
        countdown_header,
    }
}

/// What a chosen id asks for; `display` and the busy limits are the Settings. `None` for an id that is not ours.
pub fn action_of(id: &str, display: bool, keep: &KeepAwakeSettings) -> Option<Action> {
    let scope = if display {
        AwakeScope::SystemAndDisplay
    } else {
        AwakeScope::System
    };
    let start = |until| Some(Action::Start(AwakeSpec { scope, until }));
    if id == STOP {
        return Some(Action::Stop);
    }
    if id == CANCEL_IDLE {
        return Some(Action::CancelIdle);
    }
    if id == SNOOZE_IDLE {
        return Some(Action::SnoozeIdle);
    }
    if id == DISPLAY {
        return Some(Action::ToggleDisplay);
    }
    if let Some(kind) = id.strip_prefix("dy.awake.busy.") {
        let cpu = BusyCond::Cpu { above_pct: keep.cpu_pct };
        let net = BusyCond::Network {
            above_bytes_per_s: keep.net_bytes_per_s,
        };
        let disk = BusyCond::Disk {
            above_bytes_per_s: keep.disk_bytes_per_s,
        };
        let conds = match kind {
            "cpu" => vec![cpu],
            "network" => vec![net],
            "disk" => vec![disk],
            "any" => vec![cpu, net, disk],
            _ => return None,
        };
        return start(AwakeUntil::WhileBusy {
            conds,
            grace_secs: keep.grace_secs,
        });
    }
    if let Some(process) = id.strip_prefix(PROGRAM_PREFIX) {
        let (pid, started) = process.split_once('.')?;
        // conformance: dropped-error — an id that isn't one of ours asks for nothing
        let (pid, started) = (pid.parse().ok()?, started.parse().ok()?);
        return start(AwakeUntil::WhileProcess {
            process: ProcessRef {
                pid,
                started: Some(Timestamp(started)),
            },
        });
    }
    let (_, _, minutes) = CHOICES.iter().find(|(c, _, _)| *c == id)?;
    start(minutes.map_or(AwakeUntil::Indefinite, |minutes| AwakeUntil::For { minutes }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::power::PowerCaps;
    use dyno_core::time::Timestamp;

    fn view(awake: AwakeView, caps: Capability) -> PowerView {
        PowerView {
            awake,
            caps: PowerCaps {
                keep_awake: caps,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn holding(until: AwakeUntil, ends: Option<Timestamp>) -> AwakeView {
        AwakeView::Holding {
            spec: AwakeSpec {
                scope: AwakeScope::System,
                until,
            },
            since: Timestamp(0),
            ends,
            os_ref: "r".into(),
            busy: None,
        }
    }

    fn program(pid: u32, name: &str) -> Program {
        let started = Some(Timestamp(7_000));
        Program {
            process: ProcessRef { pid, started },
            name: name.into(),
        }
    }

    #[test]
    fn off_offers_the_durations_and_a_disabled_turn_off() {
        let m = menu(&view(AwakeView::Off, Capability::Known), &[], false, &TimeZone::UTC);
        assert_eq!(m.header, None);
        let texts: Vec<&str> = m.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["30 minutes", "1 hour", "2 hours", "4 hours", "Until I stop it", "Turn off"]);
        assert!(m.entries[..5].iter().all(|e| e.enabled && !e.checked));
        assert!(!m.entries[5].enabled);
    }

    #[test]
    fn a_hold_says_until_when_ticks_its_entry_and_can_be_turned_off() {
        let v = view(
            holding(AwakeUntil::For { minutes: 60 }, Some(Timestamp(42 * 60_000 + 5_000))),
            Capability::Known,
        );
        let m = menu(&v, &[], false, &TimeZone::UTC);
        assert_eq!(m.header.as_deref(), Some("Keeping awake until 00:42"));
        assert_eq!(
            m.entries.iter().filter(|e| e.checked).map(|e| e.text.as_str()).collect::<Vec<_>>(),
            ["1 hour"]
        );
        assert!(m.entries.last().unwrap().enabled);
        let forever = menu(
            &view(holding(AwakeUntil::Indefinite, None), Capability::Known),
            &[],
            false,
            &TimeZone::UTC,
        );
        assert_eq!(forever.header.as_deref(), Some("Keeping awake"));
        assert!(forever.entries.iter().any(|e| e.checked && e.text == "Until I stop it"));
        let days = view(
            holding(AwakeUntil::For { minutes: 1500 }, Some(Timestamp(1500 * 60_000))),
            Capability::Known,
        );
        let m = menu(&days, &[], false, &TimeZone::UTC);
        assert_eq!(m.header.as_deref(), Some("Keeping awake until Fri 01:00"));
        // A hold the tray does not offer (a time, a program) ticks nothing.
        let at = menu(
            &view(
                holding(AwakeUntil::At { minute_of_day: 600 }, Some(Timestamp(1))),
                Capability::Known,
            ),
            &[program(1, "a")],
            false,
            &TimeZone::UTC,
        );
        assert!(at.entries.iter().all(|e| !e.checked));
    }

    #[test]
    fn waiting_and_ended_say_so_in_words() {
        let spec = AwakeSpec {
            scope: AwakeScope::System,
            until: AwakeUntil::Indefinite,
        };
        let w = menu(
            &view(
                AwakeView::Waiting {
                    spec,
                    why: "asleep".into(),
                    since: Timestamp(0),
                    ends: None,
                },
                Capability::Known,
            ),
            &[program(1, "a")],
            false,
            &TimeZone::UTC,
        );
        assert_eq!(w.header.as_deref(), Some("Keep awake paused while asleep"));
        assert!(w.entries.last().unwrap().enabled);
        let e = menu(
            &view(
                AwakeView::Ended {
                    why: "Dyno restarted".into(),
                    at: Timestamp(0),
                },
                Capability::Known,
            ),
            &[program(1, "a")],
            false,
            &TimeZone::UTC,
        );
        assert_eq!(e.header.as_deref(), Some("Keep awake ended: Dyno restarted"));
        assert!(!e.entries.last().unwrap().enabled, "nothing to turn off");
    }

    #[test]
    fn when_the_system_cannot_the_durations_are_disabled() {
        let m = menu(
            &view(
                AwakeView::Off,
                Capability::CantTell {
                    reason: "no logind".into(),
                },
            ),
            &[program(1, "a")],
            false,
            &TimeZone::UTC,
        );
        assert!(m
            .entries
            .iter()
            .chain(&m.busy)
            .chain(&m.programs)
            .chain([&m.display])
            .all(|e| !e.enabled));
    }

    #[test]
    fn a_chosen_entry_becomes_the_request() {
        let keep = KeepAwakeSettings::default();
        let start = |minutes| {
            Some(Action::Start(AwakeSpec {
                scope: AwakeScope::System,
                until: AwakeUntil::For { minutes },
            }))
        };
        assert_eq!(action_of("dy.awake.30", false, &keep), start(30));
        assert_eq!(action_of("dy.awake.240", false, &keep), start(240));
        assert_eq!(
            action_of("dy.awake.indefinite", true, &keep),
            Some(Action::Start(AwakeSpec {
                scope: AwakeScope::SystemAndDisplay,
                until: AwakeUntil::Indefinite
            }))
        );
        assert_eq!(action_of("dy.awake.stop", false, &keep), Some(Action::Stop));
        assert_eq!(action_of("dy.awake.display", false, &keep), Some(Action::ToggleDisplay));
        assert_eq!(action_of("dy.awake.999", false, &keep), None);
        assert_eq!(action_of("other", false, &keep), None);
        assert!(CHOICES.iter().all(|(id, _, _)| id.starts_with(PREFIX)));
    }

    #[test]
    fn busy_entries_use_the_settings() {
        let keep = KeepAwakeSettings {
            cpu_pct: 70.0,
            grace_secs: 90,
            ..Default::default()
        };
        let busy = |id: &str| match action_of(id, false, &keep) {
            Some(Action::Start(AwakeSpec {
                until: AwakeUntil::WhileBusy { conds, grace_secs },
                ..
            })) => Some((conds, grace_secs)),
            _ => None,
        };
        assert_eq!(busy("dy.awake.busy.cpu"), Some((vec![BusyCond::Cpu { above_pct: 70.0 }], 90)));
        assert_eq!(
            busy("dy.awake.busy.network").unwrap().0,
            [BusyCond::Network {
                above_bytes_per_s: keep.net_bytes_per_s
            }]
        );
        assert_eq!(
            busy("dy.awake.busy.disk").unwrap().0,
            [BusyCond::Disk {
                above_bytes_per_s: keep.disk_bytes_per_s
            }]
        );
        assert_eq!(busy("dy.awake.busy.any").unwrap().0.len(), 3);
        assert_eq!(busy("dy.awake.busy.gpu"), None);
    }

    /// The number alone would keep the computer awake for a stranger that got it later.
    #[test]
    fn a_program_in_the_menu_is_known_by_its_start_time() {
        let no_start = Program {
            process: ProcessRef { pid: 8, started: None },
            name: "b".into(),
        };
        let m = menu(
            &view(AwakeView::Off, Capability::Known),
            &[program(4242, "a"), no_start],
            false,
            &TimeZone::UTC,
        );
        assert_eq!(m.programs.len(), 1, "one whose start is not known is not offered");
        let keep = KeepAwakeSettings::default();
        let Some(Action::Start(asked)) = action_of(&m.programs[0].id, false, &keep) else {
            panic!("the entry asks for nothing");
        };
        let process = program(4242, "a").process;
        assert_eq!(asked.until, AwakeUntil::WhileProcess { process });
        for id in ["dy.awake.prog.x", "dy.awake.prog.4242", "dy.awake.prog.4242.x"] {
            assert_eq!(action_of(id, false, &keep), None);
        }
    }

    #[test]
    fn the_programs_change_at_most_once_a_minute_and_never_during_a_countdown() {
        let app = |pid, started| AppGroup {
            id: format!("app {pid}"),
            name: format!("App {pid}"),
            exe: None,
            pids: vec![pid],
            started: Some(Timestamp(started)),
            cpu: dyno_core::process::Measured::Value(1.0),
            memory: dyno_core::process::Measured::Value(1),
            disk_bps: dyno_core::process::Measured::Value(0.0),
            partial: false,
        };
        let mut all = Programs::default();
        assert!(all.renew(&[app(2, 1), app(1, 1)], 0, false));
        assert_eq!(all.shown().iter().map(|p| p.process.pid).collect::<Vec<_>>(), [1, 2]);
        assert!(!all.renew(&[app(3, 1)], PROGRAMS_EVERY - 1, false), "too early");
        assert!(!all.renew(&[app(3, 1)], PROGRAMS_EVERY, true), "a countdown runs");
        assert!(!all.renew(&[app(1, 1), app(2, 1)], PROGRAMS_EVERY, false), "only another order");
        assert!(
            all.renew(&[app(1, 9), app(2, 1)], 2 * PROGRAMS_EVERY, false),
            "another process with the same number"
        );
        assert!(all.renew(&[], PROGRAMS_EVERY, false), "the clock was set back");
        assert!(all.shown().is_empty());
    }

    #[test]
    fn the_submenu_lists_the_busiest_programs_up_to_the_cap_and_ticks_the_display_choice() {
        let programs: Vec<_> = (0..12).map(|i| program(i, &format!("p{i}"))).collect();
        let m = menu(&view(AwakeView::Off, Capability::Known), &programs, true, &TimeZone::UTC);
        assert_eq!(m.programs.len(), MAX_PROGRAMS);
        assert_eq!(m.programs[1].id, "dy.awake.prog.1.7000");
        assert!(m.display.checked && m.display.enabled);
        assert_eq!(m.busy.len(), 4);
    }

    #[test]
    fn a_countdown_says_when_with_cancel_and_snooze_and_a_request_in_flight_says_so() {
        use dyno_core::power::idle::{Cause, IdleAction};
        let mut v = view(AwakeView::Off, Capability::Known);
        v.idle = IdleView::Countdown {
            action: IdleAction::ShutDown,
            deadline: Timestamp(48_500),
            cause: Cause::Idle,
        };
        let m = menu(&v, &[], false, &TimeZone::UTC);
        assert_eq!(m.countdown_header.as_deref(), Some("Will shut down at 00:00:48"));
        assert_eq!(
            m.countdown.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
            ["Cancel shut down", "Snooze 30 minutes"]
        );
        v.idle = IdleView::Acting {
            action: IdleAction::Sleep,
            since: Timestamp(0),
        };
        let m = menu(&v, &[], false, &TimeZone::UTC);
        assert_eq!(m.countdown_header.as_deref(), Some("Waiting for the system to sleep"));
        assert!(m.countdown.is_empty());
        v = view(AwakeView::Off, Capability::Known);
        v.timed.snoozed = Some(dyno_core::power::timed::TimedSnooze {
            action: IdleAction::ShutDown,
            until: Timestamp(1_800_000),
        });
        let m = menu(&v, &[], false, &TimeZone::UTC);
        assert_eq!(m.countdown_header.as_deref(), Some("Will shut down, snoozed until 00:30:00"));
        assert_eq!(
            m.countdown.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
            ["Cancel shut down"]
        );
        let quiet = menu(&view(AwakeView::Off, Capability::Known), &[], false, &TimeZone::UTC);
        assert!(quiet.countdown_header.is_none() && quiet.countdown.is_empty());
        let keep = KeepAwakeSettings::default();
        assert_eq!(action_of("dy.awake.cancel-idle", false, &keep), Some(Action::CancelIdle));
        assert_eq!(action_of("dy.awake.snooze-idle", false, &keep), Some(Action::SnoozeIdle));
    }
}
