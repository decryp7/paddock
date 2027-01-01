//! What the tab "Sleep and shut down" says, and how the idle rule is read from its fields.

use super::awake_model::{capital, length, minutes_seconds};
use crate::pages::clock::{days, of_mask};
use crate::pages::parts::Tone;
use crate::pages::words::{moment, NOTHING};
use dyno_core::power::idle::{
    loses_open_work, Cause, IdleAction, IdleSettings, IdleView, AFTER_SECS, LIMIT_BYTES, MAX_COUNTDOWN_SECS, MAX_PROGRAMS,
    MIN_COUNTDOWN_SECS,
};
use dyno_core::power::timed::{Repeat, TimedAction, TimedEnd, TimedSettings, TimedView, MAX_TIMED};
use dyno_core::power::{Capability, PowerCaps, PowerView};
use dyno_core::refused::Refused;
use dyno_core::time::Timestamp;
use gpui::number::Region;
use jiff::tz::TimeZone;

/// The actions with their names.
pub(super) const ACTIONS: [(IdleAction, &str); 3] = [
    (IdleAction::Sleep, "Sleep"),
    (IdleAction::Hibernate, "Hibernate"),
    (IdleAction::ShutDown, "Shut down"),
];

/// How often a timed action can be asked for. Bit 0 is Monday.
pub(super) const REPEATS: [(&str, &str, Repeat); 4] = [
    ("once", "Once", Repeat::Once),
    ("daily", "Every day", Repeat::Daily),
    ("weekdays", "Monday to Friday", Repeat::Weekdays(0b001_1111)),
    ("weekend", "Saturday and Sunday", Repeat::Weekdays(0b110_0000)),
];

pub(super) fn name(action: IdleAction) -> &'static str {
    ACTIONS.iter().find(|(a, _)| *a == action).map_or(NOTHING, |(_, name)| name)
}

/// What an action does, and what Dyno can't do.
pub(super) fn warning(action: IdleAction) -> &'static str {
    match action {
        IdleAction::ShutDown => {
            "Dyno asks your computer to shut down the normal way, also when the screen is off or locked. Apps with unsaved work may stop it \
             and ask you, but not every app does: what isn't saved can be lost."
        }
        IdleAction::Hibernate => "Dyno asks your computer to hibernate the normal way. Nothing is closed, and apps go on when it wakes.",
        IdleAction::Sleep => "Dyno asks your computer to sleep the normal way. Nothing is closed, and it wakes when you use it.",
    }
}

/// What has to run for it. An action that can cost open work needs Dyno's window. `goes_on`: the agent runs on after Quit. When that isn't
/// known, nothing is promised.
pub(super) fn needs_dyno(action: IdleAction, goes_on: Option<bool>) -> &'static str {
    match (loses_open_work(action, std::env::consts::OS), goes_on) {
        (true, _) => {
            "Dyno has to be running then, because it opens a window with a warning first. After you quit it, nothing happens. \
             \"Start at login\" in the settings opens it when you log in."
        }
        (false, Some(true)) => "This happens also after you quit Dyno, because \"Start at login\" is on. Quitting calls off only a warning that has already begun.",
        (false, Some(false) | None) => {
            "Dyno has to be running then. After you quit it, nothing happens. \"Start at login\" in the settings opens it when you log in."
        }
    }
}

/// Why this computer can't do an action. `None`: it can.
pub(super) fn cannot(caps: &PowerCaps, action: IdleAction) -> Option<&str> {
    let can = match action {
        IdleAction::Sleep => &caps.sleep,
        IdleAction::Hibernate => &caps.hibernate,
        IdleAction::ShutDown => &caps.shut_down,
    };
    match can {
        Capability::Known => None,
        Capability::CantTell { reason } => Some(reason),
    }
}

/// What the rules do now.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct State {
    pub tone: Tone,
    pub headline: String,
    pub about: &'static str,
    /// What is in the way.
    pub blockers: Vec<String>,
    /// What the person can do about it.
    pub can: Can,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Can {
    Nothing,
    /// "Cancel sleep" and "Snooze 30 minutes".
    CancelOrSnooze(IdleAction),
    /// Not this time.
    Skip,
    StopWaiting,
    /// A timed action that is snoozed.
    CancelSnoozed(IdleAction),
}

/// What is to be said of the timed actions beside their list: one is snoozed, or can't begin.
pub(super) fn timed_state(view: &TimedView, now: Timestamp, zone: &TimeZone, region: &Region) -> Option<State> {
    let state = |tone, headline, about, can| State {
        tone,
        headline,
        about,
        blockers: Vec::new(),
        can,
    };
    if let Some(snoozed) = &view.snoozed {
        let headline = format!(
            "{} is snoozed until {}",
            name(snoozed.action),
            moment(snoozed.until, now, zone, region)
        );
        let about = "The warning comes back then.";
        return Some(state(Tone::Info, headline, about, Can::CancelSnoozed(snoozed.action)));
    }
    view.waiting.as_ref().map(|waiting| {
        let headline = format!(
            "{} has not begun. {} Dyno tries again until {}.",
            name(waiting.action),
            waiting.why,
            moment(waiting.until, now, zone, region)
        );
        let about = "Nothing happens to your computer before Dyno has noted that it runs. Otherwise it would come again after a restart.";
        state(Tone::Warning, headline, about, Can::Nothing)
    })
}

/// "today at 23:30", "tomorrow at 06:00".
fn on_day(at: Timestamp, now: Timestamp, zone: &TimeZone, region: &Region) -> String {
    // conformance: dropped-error — a time beyond all calendars has no day, and `moment` says so
    let civil = |t: Timestamp| {
        jiff::Timestamp::from_millisecond(t.millis())
            .ok()
            .map(|t| t.to_zoned(zone.clone()).datetime())
    };
    match (civil(at), civil(now)) {
        (Some(at), Some(now)) if at.date() == now.date() => format!("today at {}", region.time(at.time())),
        // conformance: dropped-error — the last day of all calendars has no tomorrow
        (Some(at), Some(now)) if Some(at.date()) == now.date().tomorrow().ok() => format!("tomorrow at {}", region.time(at.time())),
        _ => moment(at, now, zone, region),
    }
}

/// When it comes next. `None`: it waits for no time.
pub(super) fn comes(entry: &TimedAction, now: Timestamp, zone: &TimeZone, region: &Region) -> Option<String> {
    entry.next_at.map(|at| format!("Next: {}", on_day(at, now, zone, region)))
}

/// The timed action whose warning runs or was put off.
pub(super) fn under_way(view: &PowerView) -> Option<IdleAction> {
    match (&view.timed.snoozed, &view.idle) {
        (Some(snoozed), _) => Some(snoozed.action),
        (_, IdleView::Countdown { action, cause, .. }) if *cause == Cause::Timed => Some(*action),
        _ => None,
    }
}

/// How it went the last time. What stands at an entry that is under way is for a Dyno that stops meanwhile; the state above says how that goes.
pub(super) fn went(
    entry: &TimedAction,
    under_way: Option<IdleAction>,
    now: Timestamp,
    zone: &TimeZone,
    region: &Region,
) -> Option<(Tone, String)> {
    let run = entry.last_run.as_ref()?;
    if run.end == TimedEnd::Began && under_way == Some(entry.action) {
        return None;
    }
    let tone = if run.end.is_news() { Tone::Warning } else { Tone::Info };
    let what = match run.end {
        TimedEnd::Began => "the warning began",
        TimedEnd::Asked => "the system was asked",
        TimedEnd::Failed => "it did not happen",
        TimedEnd::Cancelled => "cancelled",
        TimedEnd::Missed | TimedEnd::NotShown => "not carried out",
    };
    let words = format!("Last time: {}, {what}. {}", moment(run.at, now, zone, region), run.words);
    Some((tone, words.trim_end().to_owned()))
}

pub(super) fn state(view: &IdleView, rule: &IdleSettings, now: Timestamp, zone: &TimeZone, region: &Region) -> State {
    let quiet = |headline: String, about| State {
        tone: Tone::Info,
        headline,
        about,
        blockers: Vec::new(),
        can: Can::Nothing,
    };
    match view {
        IdleView::Disabled => quiet(
            "The idle rule is off".into(),
            "Dyno never sleeps or shuts down your computer unless you turn a rule on here.",
        ),
        IdleView::Unavailable { reason } => State {
            tone: Tone::Warning,
            ..quiet(
                format!("The idle rule cannot work on this computer: {reason}"),
                "The timed actions below still work.",
            )
        },
        IdleView::Watching {
            snoozed_until: Some(until),
            ..
        } => quiet(
            format!("Snoozed until {}", moment(*until, now, zone, region)),
            "Until then nothing happens.",
        ),
        IdleView::Watching { blockers, .. } if !blockers.is_empty() => State {
            blockers: blockers
                .iter()
                .map(|b| format!("{} ({})", capital(&b.reason), if b.cant_tell { "not known" } else { "waiting" }))
                .collect(),
            ..quiet(
                "Waiting: something is in the way".into(),
                "Anything that Dyno cannot read counts as busy. You can turn an exception off below.",
            )
        },
        IdleView::Watching { idle_secs, .. } => {
            let what = format!(
                "{} after {} without anybody at the computer",
                name(rule.action),
                length((rule.after_secs / 60).into())
            );
            let headline = match i64::from(rule.after_secs) - i64::try_from(*idle_secs).unwrap_or(i64::MAX) {
                rest @ 1.. => format!("{what}, {} to go", length(rest / 60)),
                _ => format!("{what}: that is over"),
            };
            State {
                can: Can::Skip,
                ..quiet(headline, "A warning with \"Cancel\" comes first.")
            }
        }
        IdleView::Countdown { action, deadline, .. } => State {
            tone: Tone::Warning,
            can: Can::CancelOrSnooze(*action),
            ..quiet(
                format!("Your computer will {} in {}", action.verb(), minutes_seconds(rest(*deadline, now))),
                "Nothing happens until it reaches zero, and Dyno looks at everything once more first. When it is the idle rule, moving the \
                 mouse stops it as well.",
            )
        },
        IdleView::Acting { action, .. } => State {
            can: Can::StopWaiting,
            ..quiet(
                format!("Waiting for the system to {}", action.verb()),
                "Dyno asked the system the normal way. If an app asks you to save, answer it there. Dyno waits and does not try again.",
            )
        },
        IdleView::Stopped { why } => State {
            tone: Tone::Warning,
            ..quiet(
                capital(why),
                "The idle rule does not try again until the computer is used.",
            )
        },
    }
}

/// Whole seconds until then, so that the last one shown is 0:01.
fn rest(deadline: Timestamp, now: Timestamp) -> u64 {
    // Before now there is nothing left.
    u64::try_from(deadline.since(now)).unwrap_or(0).div_ceil(1000)
}

/// A field of the idle rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RuleField {
    After,
    Warn,
    Processor,
    Disk,
    Network,
    Programs,
}

/// The fields in which something is typed.
pub(super) const TYPED: [RuleField; 6] = [
    RuleField::After,
    RuleField::Warn,
    RuleField::Processor,
    RuleField::Disk,
    RuleField::Network,
    RuleField::Programs,
];

const MIB: f64 = 1_048_576.0;
const KIB: f64 = 1024.0;

/// The words of a field for this rule.
pub(super) fn typed(rule: &IdleSettings, field: RuleField) -> String {
    let e = &rule.exceptions;
    let limit = |value: Option<f64>| value.map(short).unwrap_or_default();
    match field {
        RuleField::After => short(f64::from(rule.after_secs) / 60.0),
        RuleField::Warn => rule.countdown_secs.to_string(),
        RuleField::Processor => limit(e.cpu_pct.map(f64::from)),
        RuleField::Disk => limit(e.disk_bytes_per_s.map(|v| v as f64 / MIB)),
        RuleField::Network => limit(e.net_bytes_per_s.map(|v| v as f64 / KIB)),
        RuleField::Programs => e.programs.join("\n"),
    }
}

/// Two places behind the point at most.
fn short(value: f64) -> String {
    ((value * 100.0).round() / 100.0).to_string()
}

fn number(text: &str) -> Option<f64> {
    // conformance: dropped-error — it is no number, and the field says so
    text.trim().replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite())
}

/// A limit in the unit of its field, as the agent has it. Empty: it isn't looked at.
fn limit(field: RuleField, text: &str, unit: f64, (least, most): (f64, f64), about: &str) -> Result<Option<f64>, Refused<RuleField>> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let value = number(text).map(|v| v * unit).filter(|v| (least..=most).contains(v));
    value.map(Some).ok_or_else(|| Refused::at(field, about))
}

/// Puts what stands in one field into the rule. What nobody touched stays exactly as it was, also where the field rounds it.
///
/// # Errors
/// What is wrong with it, for its field.
pub(super) fn put(rule: &mut IdleSettings, field: RuleField, text: &str) -> Result<(), Refused<RuleField>> {
    if typed(rule, field) == text {
        return Ok(());
    }
    let between = |(least, most): (u32, u32), unit: &str| {
        let value = number(text).filter(|v| (f64::from(least)..=f64::from(most)).contains(v));
        value.ok_or_else(|| Refused::at(field, format!("{least} to {most} {unit}")))
    };
    let bytes = (LIMIT_BYTES.0 as f64, LIMIT_BYTES.1 as f64);
    let e = &mut rule.exceptions;
    match field {
        RuleField::After => rule.after_secs = (between((AFTER_SECS.0 / 60, AFTER_SECS.1 / 60), "minutes")? * 60.0).round() as u32,
        RuleField::Warn => rule.countdown_secs = between((MIN_COUNTDOWN_SECS, MAX_COUNTDOWN_SECS), "seconds")?.round() as u32,
        RuleField::Processor => e.cpu_pct = limit(field, text, 1.0, (1.0, 100.0), "1 to 100, or empty")?.map(|v| v as f32),
        RuleField::Disk => e.disk_bytes_per_s = limit(field, text, MIB, bytes, "0.001 to 10240, or empty")?.map(|v| v.round() as u64),
        RuleField::Network => e.net_bytes_per_s = limit(field, text, KIB, bytes, "1 or more, or empty")?.map(|v| v.round() as u64),
        RuleField::Programs => {
            let programs: Vec<String> = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(Into::into).collect();
            if programs.len() > MAX_PROGRAMS {
                return Err(Refused::at(field, format!("At most {MAX_PROGRAMS} programs")));
            }
            if programs.iter().any(|p| p.chars().count() > 256) {
                return Err(Refused::at(field, "A file name has at most 256 characters"));
            }
            e.programs = programs;
        }
    }
    Ok(())
}

/// "Every day", "Once (done)", "Mon to Fri".
pub(super) fn repeats(action: &TimedAction) -> String {
    match action.repeat {
        Repeat::Once if action.done => "Once (done)".into(),
        Repeat::Once => "Once".into(),
        Repeat::Daily => "Every day".into(),
        Repeat::Weekdays(mask) => days(&of_mask(mask)),
    }
}

/// One more timed action.
///
/// # Errors
/// There are as many as there can be, or the agent's own rule refuses it.
pub(super) fn add(timed: &mut TimedSettings, action: IdleAction, at_minute: u16, repeat: Repeat) -> Result<(), String> {
    if timed.entries.len() >= MAX_TIMED {
        return Err(format!("There are {MAX_TIMED} timed actions already. Remove one first."));
    }
    let id = timed.entries.iter().map(|e| e.id).max().unwrap_or(0).saturating_add(1);
    timed.entries.push(TimedAction::new(id, action, at_minute, repeat));
    timed.validate()
}

/// Without the one that the person saw. The number alone may stand for another one that was added meanwhile.
///
/// # Errors
/// It isn't there any more.
pub(super) fn remove(timed: &mut TimedSettings, seen: &TimedAction) -> Result<(), String> {
    let many = timed.entries.len();
    timed.entries.retain(|e| !e.is_same(seen));
    if timed.entries.len() == many {
        return Err("That timed action is no longer in the list.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, plain};
    use super::*;
    use dyno_core::power::idle::{Blocker, BlockerKind, Cause};
    use dyno_core::time::{HOUR, MINUTE};

    const NOW: Timestamp = Timestamp(1_000 * HOUR);

    fn says(view: &IdleView) -> State {
        state(view, &IdleSettings::default(), NOW, &TimeZone::UTC, &british())
    }

    fn watching(idle_secs: u64) -> IdleView {
        IdleView::Watching {
            idle_secs,
            blockers: vec![],
            snoozed_until: None,
        }
    }

    #[test]
    fn every_state_of_the_rules_has_its_words_and_what_can_be_done() {
        let blocker = |kind, reason: &str, cant_tell| Blocker {
            kind,
            reason: reason.into(),
            cant_tell,
        };
        let blocked = IdleView::Watching {
            idle_secs: 0,
            blockers: vec![
                blocker(BlockerKind::Audio, "audio is playing", false),
                blocker(BlockerKind::Cpu, "Dyno cannot tell whether the CPU is busy: no reading", true),
            ],
            snoozed_until: None,
        };
        let snoozed = IdleView::Watching {
            idle_secs: 0,
            blockers: vec![],
            snoozed_until: Some(NOW.plus(30 * MINUTE)),
        };
        let counting = |ms| IdleView::Countdown {
            action: IdleAction::ShutDown,
            deadline: NOW.plus(ms),
            cause: Cause::Idle,
        };
        let acting = IdleView::Acting {
            action: IdleAction::Sleep,
            since: NOW,
        };
        let stopped = IdleView::Stopped {
            why: "the computer did not sleep".into(),
        };
        let away = IdleView::Unavailable {
            reason: "no idle time".into(),
        };
        let stop = Can::CancelOrSnooze(IdleAction::ShutDown);
        for (view, words, can) in [
            (IdleView::Disabled, "The idle rule is off", Can::Nothing),
            (away, "The idle rule cannot work on this computer: no idle time", Can::Nothing),
            (
                watching(420),
                "Sleep after 30 minutes without anybody at the computer, 23 minutes to go",
                Can::Skip,
            ),
            (
                watching(1800),
                "Sleep after 30 minutes without anybody at the computer: that is over",
                Can::Skip,
            ),
            (blocked.clone(), "Waiting: something is in the way", Can::Nothing),
            (snoozed, "Snoozed until 16:30", Can::Nothing),
            (counting(80_000), "Your computer will shut down in 1:20", stop),
            (counting(1), "Your computer will shut down in 0:01", stop),
            (counting(-5_000), "Your computer will shut down in 0:00", stop),
            (acting, "Waiting for the system to sleep", Can::StopWaiting),
            (stopped, "The computer did not sleep", Can::Nothing),
        ] {
            let state = says(&view);
            assert_eq!((plain(&state.headline).as_str(), state.can), (words, can));
            assert!(!state.about.is_empty());
        }
        assert_eq!(
            says(&blocked).blockers,
            [
                "Audio is playing (waiting)",
                "Dyno cannot tell whether the CPU is busy: no reading (not known)"
            ]
        );
    }

    #[test]
    fn a_rule_is_read_from_its_fields_and_what_is_wrong_is_said_at_the_field() {
        let mut rule = IdleSettings::default();
        let words = TYPED.map(|f| typed(&rule, f));
        assert_eq!(words, ["30", "60", "50", "5", "500", ""]);
        for (field, text) in TYPED.into_iter().zip(["1,5", "90", "", "0.5", "2048", " player \n\nrender.exe\n"]) {
            put(&mut rule, field, text).unwrap();
        }
        let e = &rule.exceptions;
        assert_eq!((rule.after_secs, rule.countdown_secs, e.cpu_pct), (90, 90, None));
        assert_eq!((e.disk_bytes_per_s, e.net_bytes_per_s), (Some(524_288), Some(2_097_152)));
        assert_eq!(e.programs, ["player", "render.exe"]);
        assert_eq!(rule.clone().normalised(), rule, "the agent changes nothing of it");

        let before = rule.clone();
        for (field, texts) in [
            (RuleField::After, &["", "0", "1441", "soon", "NaN"][..]),
            (RuleField::Warn, &["", "29", "601"]),
            (RuleField::Processor, &["0", "101", "-1", "inf"]),
            (RuleField::Disk, &["0", "10241", "much"]),
            (RuleField::Network, &["0.5", "99999999"]),
            (RuleField::Programs, &["a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\nm\nn\no\np\nq"]),
        ] {
            for text in texts {
                let refused = put(&mut rule, field, text).unwrap_err();
                assert_eq!(refused.field, Some(field), "{text:?}");
                assert!(!refused.why.is_empty());
            }
        }
        assert_eq!(rule, before, "a wrong field changes nothing");
    }

    #[test]
    fn what_a_field_rounds_stays_as_it_was_when_nobody_touches_it() {
        let mut rule = IdleSettings {
            after_secs: 100,
            ..IdleSettings::default()
        };
        rule.exceptions.disk_bytes_per_s = Some(1_500_001);
        let before = rule.clone();
        for field in TYPED {
            let text = typed(&rule, field);
            put(&mut rule, field, &text).unwrap();
        }
        assert_eq!(rule, before);
        assert_eq!([typed(&rule, RuleField::After), typed(&rule, RuleField::Disk)], ["1.67", "1.43"]);
    }

    #[test]
    fn a_timed_action_is_added_and_only_the_seen_one_is_removed() {
        let mut timed = TimedSettings::default();
        for (_, _, repeat) in REPEATS {
            add(&mut timed, IdleAction::Sleep, 23 * 60 + 30, repeat).unwrap();
        }
        let said: Vec<_> = timed.entries.iter().map(repeats).collect();
        assert_eq!(said, ["Once", "Every day", "Mon to Fri", "Sat, Sun"]);
        timed.entries[0].done = true;
        assert_eq!(repeats(&timed.entries[0]), "Once (done)");
        assert_eq!(timed.entries[1].title(), "Sleep at 23:30");

        let seen = timed.entries[1].clone();
        timed.entries[1].at_minute = 5;
        let refused = remove(&mut timed, &seen).unwrap_err();
        assert!(refused.contains("no longer"), "another one has its number");
        let seen = timed.entries[1].clone();
        remove(&mut timed, &seen).unwrap();
        assert_eq!(timed.entries.iter().map(|e| e.id).collect::<Vec<_>>(), [1, 3, 4]);

        while timed.entries.len() < MAX_TIMED {
            add(&mut timed, IdleAction::Sleep, 0, Repeat::Daily).unwrap();
        }
        assert!(add(&mut timed, IdleAction::Sleep, 0, Repeat::Daily).is_err());
        assert_eq!(timed.entries.len(), MAX_TIMED);
    }

    #[test]
    fn what_becomes_of_a_timed_action_is_said_in_words() {
        use dyno_core::power::timed::{TimedRun, TimedSnooze, TimedWait};
        let mut entry = TimedAction::new(1, IdleAction::ShutDown, 360, Repeat::Daily);
        let next = |entry: &TimedAction| comes(entry, NOW, &TimeZone::UTC, &british()).map(|t| plain(&t));
        let last = |entry: &TimedAction| went(entry, None, NOW, &TimeZone::UTC, &british()).map(|(tone, t)| (tone, plain(&t)));
        assert_eq!((next(&entry), last(&entry)), (None, None));
        // It is 16:00.
        for (after, words) in [
            (7 * HOUR, "Next: today at 23:00"),
            (14 * HOUR, "Next: tomorrow at 06:00"),
            (38 * HOUR, "Next: 13 Feb 1970, 06:00"),
        ] {
            entry.next_at = Some(NOW.plus(after));
            assert_eq!(next(&entry).as_deref(), Some(words));
        }
        for (end, tone, words) in [
            (TimedEnd::Began, Tone::Info, "Last time: 15:00, the warning began. Why."),
            (TimedEnd::Asked, Tone::Info, "Last time: 15:00, the system was asked. Why."),
            (TimedEnd::Failed, Tone::Warning, "Last time: 15:00, it did not happen. Why."),
            (TimedEnd::Cancelled, Tone::Info, "Last time: 15:00, cancelled. Why."),
            (TimedEnd::Missed, Tone::Warning, "Last time: 15:00, not carried out. Why."),
            (TimedEnd::NotShown, Tone::Warning, "Last time: 15:00, not carried out. Why."),
        ] {
            entry.last_run = Some(TimedRun {
                at: NOW.minus(HOUR),
                end,
                words: "Why.".into(),
            });
            assert_eq!(last(&entry), Some((tone, words.to_owned())));
            // While its warning runs or was put off, nobody says that Dyno stopped.
            let runs = |action| went(&entry, Some(action), NOW, &TimeZone::UTC, &british()).is_some();
            assert_eq!(runs(IdleAction::ShutDown), end != TimedEnd::Began, "{end:?}");
            assert!(runs(IdleAction::Sleep), "another one runs");
        }
        let count = |cause| PowerView {
            idle: IdleView::Countdown {
                action: IdleAction::ShutDown,
                deadline: NOW,
                cause,
            },
            ..PowerView::default()
        };
        assert_eq!(under_way(&count(Cause::Timed)), Some(IdleAction::ShutDown));
        assert_eq!(under_way(&count(Cause::Idle)), None);
        assert_eq!(under_way(&PowerView::default()), None);

        let state = |view: &TimedView| timed_state(view, NOW, &TimeZone::UTC, &british()).map(|s| (plain(&s.headline), s.can));
        assert_eq!(state(&TimedView::default()), None);
        let is_under_way = |timed: &TimedView| {
            under_way(&PowerView {
                timed: timed.clone(),
                ..PowerView::default()
            })
        };
        let snoozed = TimedView {
            snoozed: Some(TimedSnooze {
                action: IdleAction::ShutDown,
                until: NOW.plus(30 * MINUTE),
            }),
            ..TimedView::default()
        };
        assert_eq!(is_under_way(&snoozed), Some(IdleAction::ShutDown));
        let can = Can::CancelSnoozed(IdleAction::ShutDown);
        assert_eq!(state(&snoozed), Some(("Shut down is snoozed until 16:30".into(), can)));
        let waiting = TimedView {
            waiting: Some(TimedWait {
                action: IdleAction::ShutDown,
                why: "The disk is full.".into(),
                until: NOW.plus(10 * MINUTE),
            }),
            ..TimedView::default()
        };
        let words = "Shut down has not begun. The disk is full. Dyno tries again until 16:10.";
        assert_eq!(state(&waiting), Some((words.into(), Can::Nothing)));
    }

    #[test]
    fn an_action_that_the_system_cannot_do_has_its_reason() {
        let caps = PowerCaps {
            hibernate: Capability::CantTell { reason: "no swap".into() },
            ..PowerCaps::default()
        };
        assert_eq!(ACTIONS.map(|(a, _)| cannot(&caps, a)), [None, Some("no swap"), None]);
        assert_eq!(ACTIONS.map(|(a, _)| name(a)), ["Sleep", "Hibernate", "Shut down"]);
        assert!(warning(IdleAction::ShutDown).contains("unsaved work"));
        for goes_on in [None, Some(false), Some(true)] {
            let [sleep, _, shut_down] = ACTIONS.map(|(a, _)| needs_dyno(a, goes_on));
            assert!(sleep.contains("Start at login") && shut_down.contains("Start at login"));
            assert!(shut_down.contains("window") && !sleep.contains("window"));
            let ends = "After you quit it, nothing happens.";
            assert!(shut_down.contains(ends), "its window is gone then");
            assert_eq!(sleep.contains(ends), goes_on != Some(true), "{goes_on:?}");
        }
    }
}
