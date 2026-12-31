//! Sleep, hibernate or shut down at a time of day: the entries, when each of them comes, and how it went.
//!
//! An entry is armed for one moment ([`TimedAction::next_at`]) when it is saved or switched on, so "06:00" added at 14:00 is tomorrow. The
//! machine that warns and acts is [`super::idle::IdleMachine`]; it gets an [`Order`], which knows the entry it is from.

use super::idle::IdleAction;
use super::planned::{due, next_time, Days, Due};
use crate::time::{LocalZone, Timestamp};
use serde::{Deserialize, Serialize};

/// At most this many timed actions.
pub const MAX_TIMED: usize = 16;

/// How often a timed action repeats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Repeat {
    /// The next time the clock shows its time, then it is done.
    Once,
    /// Every day.
    Daily,
    /// On these days: bit 0 Monday to bit 6 Sunday.
    Weekdays(u8),
}

/// How it went the last time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimedRun {
    /// When this was noted.
    pub at: Timestamp,
    /// What it came to.
    pub end: TimedEnd,
    /// The same in a sentence.
    pub words: String,
}

/// What a planned time came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimedEnd {
    /// The warning began. How it ended is not known when this stays: the agent ended meanwhile.
    Began,
    /// The system was asked.
    Asked,
    /// The system was asked and it did not happen.
    Failed,
    /// The person cancelled it.
    Cancelled,
    /// It was not carried out.
    Missed,
    /// It was not carried out, because the warning stood in no window.
    NotShown,
}

/// An action at a time of day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimedAction {
    /// Its number.
    pub id: u32,
    /// What to do.
    pub action: IdleAction,
    /// When, as the minute of the local day (0 to 1439).
    pub at_minute: u16,
    /// How often.
    pub repeat: Repeat,
    /// Its one time is over. The agent's own, like the two below.
    #[serde(default)]
    pub done: bool,
    /// The moment it comes next. `None`: it waits for none.
    #[serde(default)]
    pub next_at: Option<Timestamp>,
    /// How it went the last time.
    #[serde(default)]
    pub last_run: Option<TimedRun>,
}

impl TimedAction {
    /// An entry as a person makes it. The agent arms it when it is saved.
    pub fn new(id: u32, action: IdleAction, at_minute: u16, repeat: Repeat) -> TimedAction {
        TimedAction {
            id,
            action,
            at_minute,
            repeat,
            done: false,
            next_at: None,
            last_run: None,
        }
    }

    /// "Shut down at 23:30".
    pub fn title(&self) -> String {
        let what = match self.action {
            IdleAction::Sleep => "Sleep",
            IdleAction::Hibernate => "Hibernate",
            IdleAction::ShutDown => "Shut down",
        };
        format!("{what} at {:02}:{:02}", self.at_minute / 60, self.at_minute % 60)
    }

    /// Whether both are the same wish. The number alone may stand for another one that was added meanwhile.
    pub fn is_same(&self, other: &TimedAction) -> bool {
        (self.id, self.action) == (other.id, other.action) && self.comes_when(other)
    }

    fn comes_when(&self, other: &TimedAction) -> bool {
        (self.at_minute, self.repeat) == (other.at_minute, other.repeat)
    }

    fn after(&self, at: Timestamp, zone: &dyn LocalZone) -> Option<Timestamp> {
        let days = match self.repeat {
            Repeat::Once | Repeat::Daily => Days::Every,
            Repeat::Weekdays(mask) => Days::Of(mask),
        };
        next_time(self.at_minute, days, at, zone)
    }

    /// Whether the clock of this zone still shows the planned time then, and it is no further away than the time after the next. Otherwise
    /// the zone was changed, or the clock was set back by days.
    fn is_armed_well(&self, now: Timestamp, zone: &dyn LocalZone) -> bool {
        let Some(at) = self.next_at else { return false };
        let next = self.after(now, zone);
        let far = next.and_then(|next| self.after(next, zone)).is_some_and(|second| at > second);
        !far && self.after(at.minus(1), zone) == Some(at)
    }
}

/// The timed actions (`power.timed.*`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TimedSettings {
    /// On: acts on the machine, so off by default.
    pub enabled: bool,
    /// The actions.
    pub entries: Vec<TimedAction>,
}

/// One entry whose time came: what is carried out, and which entry it is from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    /// The entry as it was when its time came.
    pub entry: TimedAction,
    /// The planned time.
    pub planned: Timestamp,
}

impl TimedEnd {
    /// Whether the person expected something that did not happen.
    pub fn is_news(self) -> bool {
        matches!(self, TimedEnd::Failed | TimedEnd::Missed | TimedEnd::NotShown)
    }
}

impl TimedSettings {
    /// Validation with a message that says what to fix.
    pub fn validate(&self) -> Result<(), String> {
        if self.entries.len() > MAX_TIMED {
            return Err(format!("At most {MAX_TIMED} timed actions."));
        }
        for e in &self.entries {
            if e.at_minute >= 1440 {
                return Err("Pick a time of day between 00:00 and 23:59.".into());
            }
            if let Repeat::Weekdays(mask) = e.repeat {
                if mask & 0x7f == 0 || mask > 0x7f {
                    return Err("Pick at least one day of the week.".into());
                }
            }
        }
        let mut ids: Vec<u32> = self.entries.iter().map(|e| e.id).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.len() != self.entries.len() {
            return Err("Every timed action needs its own id.".into());
        }
        Ok(())
    }

    /// Takes over from `before` what the agent noted for the same entries. A window's copy never changes that, and an entry with another
    /// time starts afresh.
    pub fn keep_notes(&mut self, before: &TimedSettings) {
        for entry in &mut self.entries {
            let old = before.entries.iter().find(|old| old.id == entry.id && old.comes_when(entry));
            entry.done = old.is_some_and(|old| old.done);
            entry.next_at = old.and_then(|old| old.next_at);
            entry.last_run = old.and_then(|old| old.last_run.clone());
        }
    }

    /// Each entry waits for its next time after `now`; one that waits already stays as it is. Switched off, none waits, so what passes
    /// meanwhile is never made up for. Says whether something changed.
    pub fn arm(&mut self, now: Timestamp, zone: &dyn LocalZone) -> bool {
        let mut changed = false;
        for entry in &mut self.entries {
            let next = if !self.enabled || entry.done {
                None
            } else if entry.is_armed_well(now, zone) {
                entry.next_at
            } else {
                entry.after(now, zone)
            };
            changed |= entry.next_at != next;
            entry.next_at = next;
        }
        changed
    }

    /// The first entry whose time came, with whether it is still in time. A time before `awake_since` is over: the computer was off or asleep
    /// then, or Dyno did not run ([`super::idle::IdleMachine::awake_since`]).
    pub fn look(&self, awake_since: Option<Timestamp>, now: Timestamp) -> Option<(Order, Due)> {
        if !self.enabled {
            return None;
        }
        self.entries.iter().filter(|e| !e.done).find_map(|entry| {
            let planned = entry.next_at?;
            let slept = awake_since.is_none_or(|since| planned < since);
            let due = match due(entry.next_at, now) {
                Due::Now if slept => Due::Missed,
                due => due,
            };
            (due != Due::NotYet).then(|| {
                (
                    Order {
                        entry: entry.clone(),
                        planned,
                    },
                    due,
                )
            })
        })
    }

    /// Whether the entry of this order is still there, as it was, and switched on.
    pub fn has(&self, order: &Order) -> bool {
        self.enabled && self.entries.iter().any(|e| e.is_same(&order.entry))
    }

    /// The entry of this order had its turn: it waits for the next one, or it is done.
    pub fn over(&mut self, order: &Order, run: TimedRun, zone: &dyn LocalZone) {
        let now = run.at;
        if let Some(entry) = self.entries.iter_mut().find(|e| e.is_same(&order.entry)) {
            entry.done = entry.repeat == Repeat::Once;
            entry.next_at = if entry.done { None } else { entry.after(now, zone) };
            entry.last_run = Some(run);
        }
    }

    /// How the turn of this order ended.
    pub fn note(&mut self, order: &Order, run: TimedRun) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.is_same(&order.entry)) {
            entry.last_run = Some(run);
        }
    }
}

/// An action whose warning was snoozed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimedSnooze {
    /// What it will do.
    pub action: IdleAction,
    /// When the warning comes back.
    pub until: Timestamp,
}

/// An action whose time came and that Dyno can't begin yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimedWait {
    /// What was planned.
    pub action: IdleAction,
    /// Why it has not begun.
    pub why: String,
    /// Until when Dyno tries.
    pub until: Timestamp,
}

/// What the page shows of the timed actions. A warning that runs is in [`super::idle::IdleView::Countdown`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TimedView {
    /// The entries, with when each comes next and how it went.
    pub entries: Vec<TimedAction>,
    /// The one that is snoozed.
    pub snoozed: Option<TimedSnooze>,
    /// The one that can't begin.
    pub waiting: Option<TimedWait>,
    /// How the idle rule's last countdown ended, when it stood in no window. It is known until the agent stops.
    pub idle_missed: Option<TimedRun>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::planned::GRACE_MS;
    use crate::time::{FixedZone, DAY, HOUR, MINUTE};

    /// 2023-11-15 06:13:20 at +08:00, a Wednesday.
    const NOW: Timestamp = Timestamp(1_700_000_000_000);
    /// The start of that day there.
    const MIDNIGHT: Timestamp = Timestamp(1_699_977_600_000);
    const ZONE: FixedZone = FixedZone(480);
    const SIX: u16 = 6 * 60;
    /// Awake with Dyno running since then.
    const LONG_AGO: Option<Timestamp> = Some(Timestamp(0));

    fn entry(id: u32, at_minute: u16, repeat: Repeat) -> TimedAction {
        TimedAction::new(id, IdleAction::ShutDown, at_minute, repeat)
    }

    fn armed(entries: Vec<TimedAction>, now: Timestamp) -> TimedSettings {
        let mut s = TimedSettings { enabled: true, entries };
        s.arm(now, &ZONE);
        s
    }

    /// Hours and minutes after the start of that Wednesday.
    fn at(days: i64, minute: u16) -> Timestamp {
        MIDNIGHT.plus(days * DAY + i64::from(minute) * MINUTE)
    }

    fn run(at: Timestamp, end: TimedEnd) -> TimedRun {
        TimedRun {
            at,
            end,
            words: String::new(),
        }
    }

    fn due_now(s: &TimedSettings, now: Timestamp) -> Option<(u32, Due)> {
        s.look(LONG_AGO, now).map(|(order, due)| (order.entry.id, due))
    }

    #[test]
    fn a_time_that_is_over_today_is_tomorrow() {
        for repeat in [Repeat::Once, Repeat::Daily] {
            let s = armed(vec![entry(1, SIX, repeat)], NOW);
            assert_eq!(s.entries[0].next_at, Some(at(1, SIX)), "{repeat:?}");
            assert_eq!(due_now(&s, NOW), None);
            assert_eq!(due_now(&s, at(1, SIX)), Some((1, Due::Now)));
        }
        // Thursday is bit 3, and today is Wednesday, bit 2.
        let days = |mask| armed(vec![entry(1, SIX, Repeat::Weekdays(mask))], NOW).entries[0].next_at;
        assert_eq!(days(0b1000), Some(at(1, SIX)));
        assert_eq!(days(0b0100), Some(at(7, SIX)));
        let later = armed(vec![entry(1, SIX + 20, Repeat::Once)], NOW);
        assert_eq!(later.entries[0].next_at, Some(at(0, SIX + 20)));
    }

    #[test]
    fn what_comes_more_than_ten_minutes_late_is_missed_and_not_made_up_for() {
        let s = armed(vec![entry(1, SIX, Repeat::Daily)], NOW);
        let planned = at(1, SIX);
        for (late, expected) in [
            (-1, None),
            (0, Some((1, Due::Now))),
            (GRACE_MS, Some((1, Due::Now))),
            (GRACE_MS + 1, Some((1, Due::Missed))),
            (30 * DAY, Some((1, Due::Missed))),
        ] {
            assert_eq!(due_now(&s, planned.plus(late)), expected, "{late} ms late");
        }
        // The agent starts again from what it wrote down, hours later.
        let mut read: TimedSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        let late = planned.plus(5 * HOUR);
        read.arm(late, &ZONE);
        let (order, due) = read.look(LONG_AGO, late).unwrap();
        assert_eq!((order.planned, due), (planned, Due::Missed));
        read.over(&order, run(late, TimedEnd::Missed), &ZONE);
        assert_eq!(read.entries[0].next_at, Some(at(2, SIX)));
        assert_eq!(due_now(&read, late), None);
    }

    /// The ten minutes are for a Dyno that was busy. A computer that was off, asleep or without Dyno at the time missed it.
    #[test]
    fn a_time_that_nobody_was_awake_for_is_missed() {
        let s = armed(vec![entry(1, SIX, Repeat::Daily)], NOW);
        let planned = at(1, SIX);
        for (what, awake_since, late, expected) in [
            ("awake since the evening", Some(planned.minus(9 * HOUR)), MINUTE, Due::Now),
            ("awake just before", Some(planned.minus(1)), MINUTE, Due::Now),
            ("awake at the moment itself", Some(planned), 0, Due::Now),
            ("awake a moment after", Some(planned.plus(1)), 1, Due::Missed),
            ("awake five minutes after", Some(planned.plus(5 * MINUTE)), 5 * MINUTE, Due::Missed),
            ("not known", None, 0, Due::Missed),
        ] {
            let (_, due) = s.look(awake_since, planned.plus(late)).unwrap();
            assert_eq!(due, expected, "{what}");
        }
        assert!(s.look(None, planned.minus(1)).is_none(), "it still waits");
    }

    #[test]
    fn a_once_entry_is_done_after_its_time_whether_it_ran_or_was_missed() {
        for end in [TimedEnd::Began, TimedEnd::Missed] {
            let mut s = armed(vec![entry(1, SIX, Repeat::Once)], NOW);
            let (order, _) = s.look(LONG_AGO, at(1, SIX)).unwrap();
            s.over(&order, run(at(1, SIX), end), &ZONE);
            s.arm(at(1, SIX), &ZONE);
            assert!(s.entries[0].done);
            assert_eq!((s.entries[0].next_at, due_now(&s, at(2, SIX))), (None, None));
        }
    }

    #[test]
    fn what_passes_while_switched_off_is_not_made_up_for() {
        let mut s = armed(vec![entry(1, SIX, Repeat::Daily)], NOW);
        s.enabled = false;
        assert!(s.arm(NOW, &ZONE));
        assert_eq!((s.entries[0].next_at, due_now(&s, at(1, SIX))), (None, None));
        s.enabled = true;
        // Switched on again two minutes after the time: inside the ten minutes, and yet not today's.
        s.arm(at(1, SIX + 2), &ZONE);
        assert_eq!(s.entries[0].next_at, Some(at(2, SIX)));
        // Switched off with a time that is due: nothing is, before the agent looked at the entries.
        s.enabled = false;
        assert_eq!(due_now(&s, at(2, SIX)), None);
    }

    #[test]
    fn an_entry_that_waits_stays_as_it_is_and_one_with_another_time_starts_afresh() {
        let before = armed(vec![entry(1, SIX, Repeat::Daily), entry(2, SIX, Repeat::Daily)], NOW);
        let mut saved = before.clone();
        saved.entries[0].next_at = Some(NOW);
        saved.entries[0].done = true;
        saved.entries[1].at_minute = SIX + 20;
        saved.keep_notes(&before);
        assert_eq!(
            saved.entries[0], before.entries[0],
            "a window's copy changes nothing that is the agent's"
        );
        assert_eq!(saved.entries[1].next_at, None);
        saved.arm(NOW, &ZONE);
        assert_eq!(saved.entries[1].next_at, Some(at(0, SIX + 20)));
        assert!(!saved.arm(at(0, SIX + 10), &ZONE), "arming again changes nothing");
        // One that a window makes up is not believed.
        let mut new = saved.clone();
        new.entries.push(TimedAction {
            next_at: Some(NOW),
            ..entry(3, SIX, Repeat::Once)
        });
        new.keep_notes(&saved);
        assert_eq!(new.entries[2].next_at, None);
    }

    #[test]
    fn the_time_is_that_of_the_place_and_of_the_clock() {
        // 23:30 at +08:00 is 16:30 at +01:00. There it waits for 23:30 again.
        let mut s = armed(vec![entry(1, 23 * 60 + 30, Repeat::Daily)], NOW);
        let planned = at(0, 23 * 60 + 30);
        assert_eq!(s.entries[0].next_at, Some(planned));
        assert!(s.arm(planned, &FixedZone(60)), "also when it is due by the old place");
        assert_eq!(s.entries[0].next_at, Some(planned.plus(7 * HOUR)));
        // The clock was a year ahead when it was saved.
        let mut s = armed(vec![entry(1, SIX, Repeat::Daily)], NOW.plus(365 * DAY));
        assert!(s.arm(NOW, &ZONE));
        assert_eq!(s.entries[0].next_at, Some(at(1, SIX)));
        // An hour back after it ran: today's is over and does not come again.
        let mut s = armed(vec![entry(1, SIX, Repeat::Daily)], at(0, SIX).plus(1));
        assert!(!s.arm(at(0, SIX).minus(HOUR), &ZONE));
        assert_eq!(s.entries[0].next_at, Some(at(1, SIX)));
    }

    #[test]
    fn an_order_belongs_to_the_entry_as_it_was() {
        let s = armed(vec![entry(1, SIX, Repeat::Daily)], NOW);
        let (order, _) = s.look(LONG_AGO, at(1, SIX)).unwrap();
        let with = |change: &dyn Fn(&mut TimedSettings)| {
            let mut s = s.clone();
            change(&mut s);
            s.has(&order)
        };
        assert!(with(&|_| {}));
        assert!(with(&|s| s.entries[0].done = true), "that it runs is noted in the entry");
        assert!(!with(&|s| s.enabled = false));
        assert!(!with(&|s| s.entries.clear()));
        assert!(!with(&|s| s.entries[0].id = 2));
        assert!(!with(&|s| s.entries[0].action = IdleAction::Sleep));
        assert!(!with(&|s| s.entries[0].at_minute += 1));
        assert!(!with(&|s| s.entries[0].repeat = Repeat::Once));
    }

    #[test]
    fn timed_settings_are_validated_with_what_to_fix() {
        let ok = |v: Vec<TimedAction>| TimedSettings { enabled: true, entries: v }.validate();
        assert!(ok(vec![entry(1, 1439, Repeat::Once)]).is_ok());
        assert!(ok(vec![entry(1, 1440, Repeat::Once)]).unwrap_err().contains("00:00"));
        assert!(ok(vec![entry(1, 5, Repeat::Weekdays(0))]).unwrap_err().contains("day of the week"));
        assert!(ok(vec![entry(1, 5, Repeat::Weekdays(0x80))])
            .unwrap_err()
            .contains("day of the week"));
        assert!(ok(vec![entry(1, 5, Repeat::Daily), entry(1, 6, Repeat::Daily)])
            .unwrap_err()
            .contains("own id"));
        assert!(ok((0..17).map(|i| entry(i, 5, Repeat::Daily)).collect())
            .unwrap_err()
            .contains("At most"));
    }
}
