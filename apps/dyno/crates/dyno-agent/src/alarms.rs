//! The agent's alarm centre: the pure [`AlarmEngine`] plus persistence (`alarms`, `alarm_events`) and the push of
//! every change to connected apps. Raised from the sampler's alert evaluation and changed by
//! the app's acknowledge / shelve / mute / note requests.

use crate::store::{Store, StoreError};
use dyno_core::alarms::custom::{raised, CustomAlertRule};
use dyno_core::alarms::feed::{from_alert, Observation, Source};
use dyno_core::alarms::{
    Alarm, AlarmChange, AlarmConfig, AlarmEngine, AlarmEvent, AlarmFilter, AlarmList, AlarmStats, ChangeKind, ShelveFor,
};
use dyno_core::alerts::Alert;
use dyno_core::time::{Timestamp, Zone};
use std::collections::HashSet;

/// How often [`AlarmCentre::tick`] does any work.
const TICK_EVERY_MS: i64 = 30_000;
/// Most alarms loaded at start.
const LOAD_LIMIT: u32 = 5_000;

/// Most one-time events that wait for a store that takes them.
const MOST_OWED: usize = 100;

/// The entry of the store that says of how many damaged alarms the person was told.
const DAMAGED_KEY: &str = "alarm.damagedTold";

/// Rules of checks that no longer exist (Backup health, removed in 1.1.0): their saved alarms and mutes are dropped on load.
fn is_removed(rule: &str) -> bool {
    rule == "alert:backup"
}

/// The alarm engine with its store. Every change is stored before it is kept and pushed (Dyno ADR 0008, "Store writers"): a
/// change whose write or commit fails is undone by reading the alarms back from the store, and not returned to push.
#[derive(Clone)]
pub struct AlarmCentre {
    engine: AlarmEngine,
    last_tick: Timestamp,
    /// Tickets of the changes (Dyno ADR 0034). Shared by a clone, so a rollback of the engine does not give a ticket twice.
    tickets: std::sync::Arc<dyno_core::newer::Generation>,
    /// Why the store could not be read, as a sentence. What is in memory may be older then, so nothing is changed until it was read.
    unread: Option<String>,
    /// How many of the saved alarms are damaged, as a sentence. Only in the run that found them.
    damaged: Option<String>,
    /// Which rules are muted can't be read, because what is saved is damaged.
    mutes_damaged: Option<String>,
    owed: Owing,
}

/// A one-time event, such as a full disk or a crash, and when it was.
pub type Owed = (Observation, Timestamp);

/// What nobody says again, so the centre does until the store takes it.
#[derive(Clone, Default)]
pub struct Owing {
    /// One-time events, oldest first.
    pub events: Vec<Owed>,
    /// The computer was started then.
    pub restart: Option<Timestamp>,
}

impl AlarmCentre {
    /// Restores the open alarms and muted rules from `store`.
    pub fn load(store: &Store, config: AlarmConfig, zone: Zone) -> AlarmCentre {
        let mut centre = AlarmCentre {
            engine: AlarmEngine::new(config, zone),
            last_tick: Timestamp(0),
            tickets: Default::default(),
            unread: None,
            damaged: None,
            mutes_damaged: None,
            owed: Owing::default(),
        };
        centre.reload(store);
        centre
    }

    /// Takes the alarms and mutes from the store. When it can't be read, everything stays as it is.
    fn read(&mut self, store: &Store) -> crate::store::Result<()> {
        let (saved, damaged) = store.alarms_and_damaged(LOAD_LIMIT)?;
        // Past every id the history names, also those of pruned alarms whose change log stays (rule 53).
        let highest = store.highest_alarm_id()?;
        let (mut muted, mutes_damaged) = match store.muted_rules() {
            Ok(muted) => (muted, None),
            Err(StoreError::Json(e)) => (
                Vec::new(),
                Some(format!(
                    "Which rules are muted could not be read, because the list is damaged: {e}. Mute them again."
                )),
            ),
            Err(e) => return Err(e),
        };
        if damaged != self.damaged_before(store)? {
            store.set_meta(DAMAGED_KEY, &damaged.to_string())?;
            if damaged > 0 {
                self.damaged = Some(format!("Damaged, so not in the list: {damaged} of the saved alarms."));
            }
        }
        for what in self.damaged.iter().chain(&mutes_damaged) {
            log::error!("dyno-agent: {what}");
        }
        self.mutes_damaged = mutes_damaged;
        let (alarms, gone): (Vec<_>, Vec<_>) = saved.into_iter().partition(|a| !is_removed(&a.rule));
        for a in &gone {
            if let Err(e) = store.delete_alarm(a.id) {
                log::error!("dyno-agent: could not drop the alarm of a removed check ({}): {e}", a.rule);
            }
        }
        if muted.iter().any(|r| is_removed(r)) {
            muted.retain(|r| !is_removed(r));
            if let Err(e) = store.set_muted_rules(&muted) {
                log::error!("dyno-agent: could not drop the mutes of a removed check: {e}");
            }
        }
        self.engine = AlarmEngine::restore(self.engine.config(), self.engine.zone(), alarms, muted);
        if let Some(id) = highest {
            self.engine.reserve_ids_through(id);
        }
        if self.unread.take().is_some() {
            log::info!("dyno-agent: the saved alarms could be read again");
        }
        Ok(())
    }

    /// How many damaged alarms an earlier read has told of.
    fn damaged_before(&self, store: &Store) -> crate::store::Result<usize> {
        let told = store.meta(DAMAGED_KEY)?;
        // Not a number: nobody was told, so it is told again.
        Ok(told.and_then(|n| n.parse().ok()).unwrap_or(0))
    }

    /// The damaged alarms that this run found, as a sentence. It is `None` when an earlier run has told of them.
    pub fn damaged(&self) -> Option<&str> {
        self.damaged.as_deref()
    }

    /// Applies the user's settings.
    pub fn set_config(&mut self, config: AlarmConfig) {
        self.engine.set_config(config);
    }

    /// Writes a batch of changes (the caller's batch commits them: rule 85; ADR 0108 DY-7).
    /// All or none (a savepoint): a failed write fails the open batch (Dyno ADR 0008, "Store writers").
    /// `standing`: the open alarm of a condition that is looked at all the time, before this look. That it still holds is no news for the
    /// history: a row for every second would push out all others.
    fn persist(store: &Store, changes: &[AlarmChange], standing: Option<&Alarm>) -> crate::store::Result<()> {
        store.atomic(|| {
            for c in changes {
                if c.kind == ChangeKind::Pruned {
                    store.delete_alarm(c.alarm.id)?;
                } else {
                    store.put_alarm(&c.alarm)?;
                }
                let as_before = |old: &Alarm| {
                    let of = |a: &Alarm| (a.id, a.state, a.severity, a.chattering, a.not_known_since.is_some());
                    of(old) == of(&c.alarm)
                };
                let holds_on = c.kind == ChangeKind::Repeated && standing.is_some_and(as_before);
                if !holds_on {
                    store.put_alarm_event(c)?;
                }
            }
            Ok(())
        })
    }

    /// Runs `change` on the engine and its writes (rule 85; Dyno ADR 0008, "Store writers"): its writes are one savepoint, so
    /// it is all or none for this call, and a failure stays inside it (inside a sampler tick, the tick's other writers
    /// commit). The changes are returned to push only once stored. When its writes or the commit fail, the centre is read
    /// back from the store ([`AlarmCentre::reload`]): the store is what was stored, so nothing is copied on the way that
    /// succeeds. `change` reports a failed write through its `Result`.
    fn stored_try(
        &mut self,
        store: &Store,
        change: impl FnOnce(&mut Self, &Store) -> crate::store::Result<Vec<AlarmChange>>,
    ) -> crate::store::Result<Vec<AlarmChange>> {
        if self.unread.is_some() {
            // What is in memory may be older than what is saved, and must not go over it.
            self.read(store)?;
        }
        let batch = store.batch();
        let written = store.atomic(|| change(&mut *self, store));
        let stored = match written {
            Ok(changes) => batch.commit().map(|()| changes),
            Err(e) => {
                // The savepoint is already rolled back; the batch holds nothing of this call.
                let _ = batch.commit();
                Err(e)
            }
        };
        match stored {
            Ok(changes) => Ok(changes
                .into_iter()
                .map(|mut c| {
                    // The ticket is taken here, under the caller's hold of the core lock, in the order the changes were made (Dyno ADR 0034).
                    c.ticket = self.tickets.next();
                    c
                })
                .collect()),
            Err(e) => {
                log::error!(
                    "dyno-agent: alarm changes were not stored ({e}); the alarms are read back from the store and nothing is announced"
                );
                self.reload(store);
                Err(e)
            }
        }
    }

    /// [`AlarmCentre::stored_try`] for a change that reports no write errors of its own (its writes still go through the
    /// store, and a failed commit still undoes it).
    #[allow(
        dead_code,
        reason = "the commit-then-return rule's simple form, kept with its signature for the agent's other request paths"
    )]
    fn stored(&mut self, store: &Store, change: impl FnOnce(&mut Self, &Store) -> Vec<AlarmChange>) -> Vec<AlarmChange> {
        self.stored_try(store, |me, store| Ok(change(me, store))).unwrap_or_default()
    }

    /// Reads the alarms back from the store, keeping the settings and the 30 s tick mark: what a change that was not stored is
    /// undone to. The engine's in-memory counts for chattering and acknowledgement statistics start again from the stored
    /// alarms (they are not stored). When the store can't be read, what is in memory stays, and the next change reads again first.
    pub fn reload(&mut self, store: &Store) {
        if let Err(e) = self.read(store) {
            let why = format!("The saved alarms could not be read: {e}. Dyno tries again by itself.");
            log::error!("dyno-agent: {why}");
            self.unread = Some(why);
        }
    }

    /// Applies an event and stores its changes; the caller pushes them. None when they were not stored: that is in the log, and the
    /// alarms are as before. Whoever watches a condition asks them which are open, so its next look says the same again. A one-time event
    /// goes through [`AlarmCentre::observe`], which keeps it for a later try.
    pub fn apply(&mut self, store: &Store, event: AlarmEvent) -> Vec<AlarmChange> {
        self.try_apply(store, event).unwrap_or_default()
    }

    /// [`AlarmCentre::apply`] for a person's request, who hears why it was not stored.
    pub fn try_apply(&mut self, store: &Store, event: AlarmEvent) -> crate::store::Result<Vec<AlarmChange>> {
        let is_mute = matches!(event, AlarmEvent::Mute { .. });
        let changes = self.stored_try(store, |me, store| {
            let standing = match &event {
                AlarmEvent::Raise { key, ttl_ms: None, .. } => me.engine.kept().find(|a| a.key == *key && a.state.is_open()).cloned(),
                _ => None,
            };
            let changes = me.engine.apply(event);
            Self::persist(store, &changes, standing.as_ref())?;
            if is_mute {
                store.set_muted_rules(&me.engine.muted_rules())?;
            }
            Ok(changes)
        })?;
        if is_mute {
            // The saved list is a good one now.
            self.mutes_damaged = None;
        }
        Ok(changes)
    }

    /// Raises (or returns) what `observation` describes.
    pub fn observe(&mut self, store: &Store, observation: Observation, at: Timestamp) -> Vec<AlarmChange> {
        let once = observation.one_off.then(|| observation.clone());
        match self.try_apply(store, observation.into_event(at)) {
            Ok(changes) => changes,
            // The error is in the log.
            Err(_) => {
                if let Some(event) = once {
                    self.owes((event, at));
                }
                Vec::new()
            }
        }
    }

    /// Keeps a one-time event for the next [`AlarmCentre::tick`]: once for each condition, as it was seen last.
    fn owes(&mut self, (event, at): Owed) {
        let owed = &mut self.owed.events;
        owed.retain(|(kept, _)| kept.key() != event.key());
        if owed.len() >= MOST_OWED {
            let (dropped, _) = owed.remove(0);
            log::error!(Rule = dropped.rule(); "dyno-agent: too many alarms wait for the store; the oldest is dropped");
        }
        owed.push((event, at));
    }

    /// The computer was started at this time: what was put aside until then is back. Kept for a later try when it can't be stored.
    pub fn restarted(&mut self, store: &Store, at: Timestamp) -> Vec<AlarmChange> {
        self.owed.restart = Some(at);
        // The error is in the log.
        self.tell_owed(store).unwrap_or_default()
    }

    /// What waits for a store that takes it.
    pub fn owed(&self) -> &Owing {
        &self.owed
    }

    /// What was waiting before a tick whose commit failed: what that tick stored of it is not stored.
    pub fn set_owed(&mut self, owed: Owing) {
        self.owed = owed;
    }

    /// An alert the alert evaluation just produced.
    pub fn alert(&mut self, store: &Store, alert: &Alert) -> Vec<AlarmChange> {
        self.observe(store, from_alert(alert), alert.at)
    }

    /// Whether [`AlarmCentre::tick`] at `now` has work (it does at most every 30 s).
    pub fn tick_due(&self, now: Timestamp) -> bool {
        now.since(self.last_tick) >= TICK_EVERY_MS
    }

    /// Time passing, and another try for the one-time events that could not be stored; does work at most every 30 s.
    pub fn tick(&mut self, store: &Store, now: Timestamp) -> Vec<AlarmChange> {
        if now.since(self.last_tick) < TICK_EVERY_MS {
            return Vec::new();
        }
        self.last_tick = now;
        // An error of either is in the log, and the engine is as before, so a later tick does it again.
        let mut changes = self.tell_owed(store).unwrap_or_default();
        let passed = self.stored_try(store, |me, store| {
            let changes = me.engine.tick(now);
            Self::persist(store, &changes, None)?;
            Ok(changes)
        });
        changes.extend(passed.unwrap_or_default());
        changes
    }

    /// A try for the one-time events that could not be stored, and for a restart.
    fn tell_owed(&mut self, store: &Store) -> crate::store::Result<Vec<AlarmChange>> {
        if self.owed.events.is_empty() && self.owed.restart.is_none() {
            return Ok(Vec::new());
        }
        let owed = self.owed.clone();
        let changes = self.stored_try(store, |me, store| {
            let restart = owed.restart.map(|at| AlarmEvent::Rebooted { at });
            let events = owed.events.into_iter().map(|(event, at)| event.into_event(at));
            let changes: Vec<_> = restart.into_iter().chain(events).flat_map(|event| me.engine.apply(event)).collect();
            Self::persist(store, &changes, None)?;
            Ok(changes)
        })?;
        if !self.owed.events.is_empty() {
            log::info!(Events = self.owed.events.len(); "dyno-agent: alarms that could not be stored before are stored now");
        }
        self.owed = Owing::default();
        Ok(changes)
    }

    /// Alarms matching `filter`, newest first.
    pub fn list(&self, filter: &AlarmFilter, now: Timestamp) -> AlarmList {
        AlarmList {
            alarms: filter.apply(self.engine.alarms(), now),
            not_read: self.unread.iter().chain(&self.damaged).cloned().collect(),
            tries_again: self.unread.is_some(),
        }
    }

    /// The statistics. `own`: the person's rules, for their names.
    pub fn stats(&self, own: &[CustomAlertRule]) -> AlarmStats {
        let not_read = self.unread.iter().chain(&self.damaged).chain(&self.mutes_damaged);
        AlarmStats {
            not_read: not_read.cloned().collect(),
            ..self.engine.stats(own)
        }
    }

    /// The own rules whose alarm holds.
    pub fn raised_rules(&self) -> HashSet<String> {
        raised(self.engine.kept())
    }

    /// The names and the keys of this source's alarms whose condition holds, those of an earlier run too.
    pub fn standing(&self, source: Source) -> Vec<(String, String)> {
        let holds = self.engine.kept().filter(|a| a.state.holds());
        holds
            .filter_map(|a| Some((source.name_in(&a.rule)?.to_owned(), a.key.clone())))
            .collect()
    }

    /// Every alarm that is kept, newest first.
    pub fn all(&self) -> Vec<Alarm> {
        self.engine.alarms()
    }

    /// Shelves an alarm.
    pub fn shelve(&mut self, store: &Store, id: u64, how: ShelveFor, at: Timestamp) -> Vec<AlarmChange> {
        self.apply(store, AlarmEvent::Shelve { id, how, at })
    }

    /// Whether the alarm exists.
    pub fn exists(&self, id: u64) -> bool {
        self.engine.alarm(id).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::alarms::AlarmEvent;
    use dyno_core::health::Severity;

    fn raise(rule: &str) -> AlarmEvent {
        AlarmEvent::Raise {
            rule: rule.into(),
            key: format!("{rule}:x"),
            severity: Severity::Warning,
            title: "t".into(),
            detail: String::new(),
            value: None,
            metric: None,
            ttl_ms: None,
            at: Timestamp(1),
        }
    }

    #[test]
    fn alarms_and_mutes_of_the_removed_backup_check_are_dropped_on_load() {
        let s = Store::memory().unwrap();
        let mut e = AlarmEngine::new(AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        for c in [raise("alert:backup"), raise("alert:lowDisk")]
            .into_iter()
            .flat_map(|ev| e.apply(ev))
        {
            s.put_alarm(&c.alarm).unwrap();
        }
        s.set_muted_rules(&["alert:backup".into(), "alert:lowDisk".into()]).unwrap();
        let c = AlarmCentre::load(&s, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        assert_eq!(
            c.engine.alarms().iter().map(|a| a.rule.as_str()).collect::<Vec<_>>(),
            ["alert:lowDisk"]
        );
        assert_eq!(c.engine.muted_rules(), ["alert:lowDisk"]);
        assert_eq!(s.alarms(10).unwrap().len(), 1);
        assert_eq!(s.muted_rules().unwrap(), ["alert:lowDisk"]);
    }

    /// An empty list and an unread one are two answers.
    #[test]
    fn what_of_an_earlier_run_could_not_be_read_is_said() {
        let zone = || dyno_core::time::FixedZone::shared(0);
        let s = Store::memory().unwrap();
        let load = || AlarmCentre::load(&s, AlarmConfig::default(), zone());
        assert!(load().stats(&[]).not_read.is_empty(), "a new Dyno has read everything");
        s.exec_for_test("INSERT INTO alarms (id, rule, key, state, last_seen, data) VALUES (9, 'r', 'k', 'active', 9, 'junk')");
        s.set_meta("alarm.mutedRules", "junk").unwrap();
        let mut run = load();
        run.reload(&s);
        let said = run.stats(&[]).not_read;
        assert!(
            said.len() == 2 && said[0].contains("1 of the saved alarms") && said[1].contains("muted"),
            "{said:?}"
        );
        let list = run.list(&AlarmFilter::default(), Timestamp(1));
        assert_eq!(
            (list.not_read.as_slice(), list.tries_again),
            (&said[..1], false),
            "damaged stays damaged"
        );
        // A later run doesn't say it again, for a person can do nothing about it. The row stays.
        let mut next = load();
        assert_eq!((next.damaged(), next.stats(&[]).not_read.len()), (None, 1));
        // A new mute writes a good list, so there is nothing left to say.
        assert!(next.stats(&[]).not_read[0].ends_with("Mute them again."));
        let (rule, muted) = ("r".into(), true);
        next.apply(&s, AlarmEvent::Mute { rule, muted });
        assert!(next.stats(&[]).not_read.is_empty());
        assert_eq!(s.alarms_and_damaged(9).unwrap().1, 1);
        // One more is news.
        s.exec_for_test("INSERT INTO alarms (id, rule, key, state, last_seen, data) VALUES (10, 'r', 'l', 'active', 9, 'junk')");
        assert!(load().damaged().unwrap().contains("2 of the saved alarms"));
        s.exec_for_test("DROP TABLE alarms");
        let list = load().list(&AlarmFilter::default(), Timestamp(1));
        assert!(list.alarms.is_empty() && list.not_read[0].contains("The saved alarms could not be read"));
    }

    /// While the store can't be read, nothing goes over what is saved, and what was known stays.
    #[test]
    fn nothing_is_saved_over_alarms_that_could_not_be_read() {
        let s = Store::memory().unwrap();
        let mute = |rule: &str| AlarmEvent::Mute {
            rule: rule.into(),
            muted: true,
        };
        let load = || AlarmCentre::load(&s, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        let mut before = load();
        before.apply(&s, raise("alert:a"));
        before.try_apply(&s, mute("alert:a")).unwrap();
        s.exec_for_test("ALTER TABLE alarms RENAME TO away");
        let mut started = load();
        for (c, known) in [(&mut before, 1), (&mut started, 0)] {
            c.reload(&s);
            assert!(c.try_apply(&s, mute("alert:b")).is_err());
            assert!(c.apply(&s, raise("alert:b")).is_empty());
            let list = c.list(&AlarmFilter::default(), Timestamp(2));
            assert_eq!((list.alarms.len(), list.not_read.len(), list.tries_again), (known, 1, true));
        }
        s.exec_for_test("ALTER TABLE away RENAME TO alarms");
        assert_eq!(s.muted_rules().unwrap(), ["alert:a"]);
        assert_eq!(started.apply(&s, raise("alert:b"))[0].alarm.id, 2, "it read what was saved first");
        started.try_apply(&s, mute("alert:b")).unwrap();
        assert_eq!(s.muted_rules().unwrap(), ["alert:a", "alert:b"]);
        assert!(started.stats(&[]).not_read.is_empty());
    }

    /// Fifth review P2-1 (rule 53): an alarm id is never given again, also after the newest alarm was pruned (its change log
    /// stays) and the alarms were read back, at a restart or after a change that was not stored.
    #[test]
    fn an_alarm_id_is_never_given_again_after_a_prune() {
        let s = Store::memory().unwrap();
        let mut c = AlarmCentre::load(&s, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        assert_eq!(c.apply(&s, raise("alert:a"))[0].alarm.id, 1);
        assert_eq!(c.apply(&s, raise("alert:b"))[0].alarm.id, 2);
        // A prune drops the alarm row and keeps its change log.
        s.delete_alarm(2).unwrap();
        c.reload(&s);
        assert_eq!(c.apply(&s, raise("alert:c"))[0].alarm.id, 3, "reload");
        s.delete_alarm(3).unwrap();
        let mut restarted = AlarmCentre::load(&s, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        assert_eq!(restarted.apply(&s, raise("alert:d"))[0].alarm.id, 4, "restart");
    }

    /// Fourth review: inside a batch, a change whose write fails is undone in the centre too, and the batch's other writes
    /// commit.
    #[test]
    fn inside_a_batch_a_change_whose_write_fails_is_undone_alone() {
        let s = Store::memory().unwrap();
        let mut c = AlarmCentre::load(&s, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        s.exec_for_test("CREATE TRIGGER no_alarm BEFORE INSERT ON alarms BEGIN SELECT RAISE(ABORT, 'refused'); END;");
        let b = s.batch();
        s.set_meta("other", "kept").unwrap();
        assert!(c.apply(&s, raise("alert:a")).is_empty(), "nothing to push");
        assert!(!c.exists(1), "the centre did not keep it");
        b.commit().unwrap();
        assert_eq!(s.meta("other").unwrap().as_deref(), Some("kept"));
        assert!(s.alarms(10).unwrap().is_empty());
    }

    /// Third review D1: a change whose write fails (the alarm row refused, the commit itself fine) is not kept, stored or pushed.
    #[test]
    fn a_change_whose_write_fails_is_not_kept_or_pushed() {
        let s = Store::memory().unwrap();
        let mut c = AlarmCentre::load(&s, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        s.exec_for_test("CREATE TRIGGER no_alarm BEFORE INSERT ON alarms BEGIN SELECT RAISE(ABORT, 'refused'); END;");
        let pushed = c.apply(&s, raise("alert:a")).len();
        assert_eq!((pushed, s.alarms(10).unwrap().len(), c.exists(1)), (0, 0, false));
        s.exec_for_test("DROP TRIGGER no_alarm;");
        assert_eq!(c.apply(&s, raise("alert:a")).len(), 1, "asking again stores it");
    }

    fn event(subject: &str) -> Observation {
        Observation {
            source: dyno_core::alarms::feed::Source::Issue,
            name: "diskerror".into(),
            subject: subject.into(),
            severity: Severity::Critical,
            title: "A disk reported an error".into(),
            detail: String::new(),
            value: None,
            metric: None,
            condition: dyno_core::alarms::feed::Condition::Holds,
            one_off: true,
        }
    }

    /// A rule over its limit is seen every second. The history keeps what changed, else a few hours of it push out all other alarms.
    #[test]
    fn a_condition_that_holds_on_is_one_line_of_the_history() {
        let s = Store::memory().unwrap();
        let mut c = AlarmCentre::load(&s, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        let look = |condition, severity| Observation {
            one_off: false,
            condition,
            severity,
            ..event("a")
        };
        use dyno_core::alarms::feed::Condition::{Holds, NotKnown, Over};
        let says = |s: &Store| -> Vec<_> { s.alarm_events(None, 100).unwrap().iter().rev().map(|c| c.kind).collect() };
        for t in 1..50 {
            assert_eq!(
                c.observe(&s, look(Holds, Severity::Warning), Timestamp(t)).len(),
                1,
                "the list has the new value"
            );
        }
        assert_eq!(says(&s), [ChangeKind::Raised]);
        let kept = &s.alarms(10).unwrap()[0];
        assert_eq!((kept.last_seen, kept.repeat_count), (Timestamp(49), 49));
        // Everything that is news stands there: worse, not known and known again, over and back.
        for (t, condition, severity) in [
            (51, Holds, Severity::Critical),
            (52, Holds, Severity::Critical),
            (53, NotKnown, Severity::Critical),
            (54, Holds, Severity::Critical),
            (55, Over, Severity::Critical),
            (56, Holds, Severity::Critical),
            (57, Holds, Severity::Critical),
        ] {
            c.observe(&s, look(condition, severity), Timestamp(t));
        }
        use ChangeKind::{NotKnown as Unknown, Raised, Repeated, Returned};
        assert_eq!(says(&s), [Raised, Repeated, Unknown, Repeated, Returned, Repeated]);
        // An event that happened again is one more.
        for t in [60, 61] {
            c.observe(&s, event("b"), Timestamp(t));
        }
        assert_eq!(says(&s)[6..], [Raised, Repeated]);
    }

    /// 887: nobody says a one-time event again, so the centre does as soon as the store takes it.
    #[test]
    fn a_one_time_event_that_was_not_stored_is_told_later() {
        let s = Store::memory().unwrap();
        let mut c = AlarmCentre::load(&s, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        s.exec_for_test("CREATE TRIGGER no_alarm BEFORE INSERT ON alarms BEGIN SELECT RAISE(ABORT, 'refused'); END;");
        assert!(c.observe(&s, event("a"), Timestamp(1)).is_empty());
        assert!(c.observe(&s, event("a"), Timestamp(2)).is_empty());
        let watched = Observation {
            one_off: false,
            ..event("b")
        };
        assert!(c.observe(&s, watched, Timestamp(2)).is_empty());
        assert_eq!(
            c.owed().events,
            [(event("a"), Timestamp(2))],
            "what somebody watches is said again by them"
        );
        assert!(c.tick(&s, Timestamp(TICK_EVERY_MS)).is_empty());
        s.exec_for_test("DROP TRIGGER no_alarm;");
        assert!(c.tick(&s, Timestamp(TICK_EVERY_MS + 1)).is_empty(), "at most every 30 s");
        let told = c.tick(&s, Timestamp(2 * TICK_EVERY_MS));
        let told: Vec<_> = told.iter().map(|c| (c.kind, c.alarm.last_seen)).collect();
        assert_eq!(told, [(ChangeKind::Raised, Timestamp(2))], "the newest of what is owed is told");
        assert!(c.tick(&s, Timestamp(3 * TICK_EVERY_MS)).is_empty(), "once");
        for n in 0..=MOST_OWED {
            c.owes((event(&n.to_string()), Timestamp(3)));
        }
        let owed = &c.owed().events;
        assert_eq!((owed.len(), owed[0].0.subject.as_str()), (MOST_OWED, "1"));
    }

    /// 889: the computer starts once, so the centre says it again until the store takes it, after more than one refusal too.
    #[test]
    fn a_restart_that_the_store_refused_is_told_later() {
        let s = Store::memory().unwrap();
        let mut c = AlarmCentre::load(&s, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        c.observe(&s, event("a"), Timestamp(1));
        c.shelve(&s, 1, ShelveFor::UntilReboot, Timestamp(2));
        let shelved = |c: &AlarmCentre| c.all()[0].shelved.is_some();
        s.refuse_writes_for_test(true);
        assert!(c.restarted(&s, Timestamp(3)).is_empty());
        assert!(c.tick(&s, Timestamp(TICK_EVERY_MS)).is_empty());
        assert!(shelved(&c), "as it is stored");
        s.refuse_writes_for_test(false);
        let told = c.tick(&s, Timestamp(2 * TICK_EVERY_MS));
        assert_eq!(told.iter().map(|c| c.kind).collect::<Vec<_>>(), [ChangeKind::Unshelved]);
        assert!(!shelved(&c));
        c.shelve(&s, 1, ShelveFor::UntilReboot, Timestamp(2));
        assert!(c.tick(&s, Timestamp(3 * TICK_EVERY_MS)).is_empty(), "once");
    }

    /// Second review: a request (ack, mute, shelve, raise) whose changes were not stored returns none to push and leaves the
    /// engine as it was, so asking again works.
    #[test]
    fn a_request_whose_changes_are_not_stored_changes_nothing() {
        let mut s = Store::memory().unwrap();
        let mut c = AlarmCentre::load(&s, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        let commits = s.count_commits();
        commits.fail(true);
        assert!(c.try_apply(&s, raise("alert:a")).is_err(), "whoever asked hears of it");
        assert!(!c.exists(1), "the engine did not keep the alarm");
        commits.fail(false);
        assert_eq!(c.apply(&s, raise("alert:a")).len(), 1);
        assert_eq!(s.alarms(10).unwrap().len(), 1);
    }

    /// Dyno ADR 0034: a change that was not stored makes the centre read itself back from the store; the tickets go on counting, so the
    /// next stored change still has a higher ticket than every change announced before.
    #[test]
    fn tickets_keep_growing_across_a_failed_store_and_the_reload_it_causes() {
        let mut s = Store::memory().unwrap();
        let mut c = AlarmCentre::load(&s, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        let first = c.apply(&s, raise("alert:a"));
        let commits = s.count_commits();
        commits.fail(true);
        assert!(c.apply(&s, raise("alert:b")).is_empty());
        commits.fail(false);
        let later = c.apply(&s, raise("alert:c"));
        assert!(later[0].ticket > first[0].ticket, "{} then {}", first[0].ticket, later[0].ticket);
    }

    /// DY-7 (ADR 0108, guard D): a batch of alarm changes (each an alarm row and a change-log row) is one commit.
    #[test]
    fn an_alarm_batch_is_one_commit() {
        let mut s = Store::memory().unwrap();
        let mut e = AlarmEngine::new(AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        let changes: Vec<AlarmChange> = ["alert:a", "alert:b", "alert:c"]
            .into_iter()
            .flat_map(|r| e.apply(raise(r)))
            .collect();
        assert_eq!(changes.len(), 3);
        let mut centre = AlarmCentre::load(&s, AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        let commits = s.count_commits();
        let kept = centre.stored(&s, |_, store| {
            AlarmCentre::persist(store, &changes, None).unwrap();
            changes.clone()
        });
        assert_eq!((commits.take(), kept.len()), (1, 3));
        assert_eq!(s.alarms(10).unwrap().len(), 3);
        assert_eq!(s.alarm_events(None, 10).unwrap().len(), 3);
    }
}
