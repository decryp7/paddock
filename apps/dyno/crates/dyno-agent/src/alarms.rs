//! The agent's alarm centre: the pure [`AlarmEngine`] plus persistence (`alarms`, `alarm_events`) and the push of
//! every change to connected apps. Raised from the sampler's alert evaluation and changed by
//! the app's acknowledge / shelve / mute / note requests.

use crate::store::Store;
use dyno_core::alarms::feed::{from_alert, Observation};
use dyno_core::alarms::{Alarm, AlarmChange, AlarmConfig, AlarmEngine, AlarmEvent, AlarmFilter, AlarmStats, ChangeKind, ShelveFor};
use dyno_core::alerts::Alert;
use dyno_core::time::{Timestamp, Zone};

/// How often [`AlarmCentre::tick`] does any work.
const TICK_EVERY_MS: i64 = 30_000;
/// Most alarms loaded at start.
const LOAD_LIMIT: u32 = 5_000;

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
    /// What of the store could not be read, one sentence each: the list may miss something.
    not_read: Vec<String>,
}

impl AlarmCentre {
    /// Restores the open alarms and muted rules from `store`.
    pub fn load(store: &Store, config: AlarmConfig, zone: Zone) -> AlarmCentre {
        let mut not_read = Vec::new();
        let (saved, damaged) = store.alarms_and_damaged(LOAD_LIMIT).unwrap_or_else(|e| {
            not_read.push(format!("The saved alarms could not be read: {e}."));
            (Vec::new(), 0)
        });
        if damaged > 0 {
            not_read.push(format!("Damaged, so not in the list: {damaged} of the saved alarms."));
        }
        let (alarms, gone): (Vec<_>, Vec<_>) = saved.into_iter().partition(|a| !is_removed(&a.rule));
        for a in &gone {
            if let Err(e) = store.delete_alarm(a.id) {
                log::error!("dyno-agent: could not drop the alarm of a removed check ({}): {e}", a.rule);
            }
        }
        let mut muted = store.muted_rules().unwrap_or_else(|e| {
            not_read.push(format!("Which rules are muted could not be read: {e}."));
            Vec::new()
        });
        for what in &not_read {
            log::error!("dyno-agent: {what}");
        }
        if muted.iter().any(|r| is_removed(r)) {
            muted.retain(|r| !is_removed(r));
            if let Err(e) = store.set_muted_rules(&muted) {
                log::error!("dyno-agent: could not drop the mutes of a removed check: {e}");
            }
        }
        let mut engine = AlarmEngine::restore(config, zone, alarms, muted);
        // Past every id the history names, also those of pruned alarms whose change log stays (rule 53).
        match store.highest_alarm_id() {
            Ok(Some(id)) => engine.reserve_ids_through(id),
            Ok(None) => {}
            Err(e) => log::error!("dyno-agent: the highest alarm id could not be read ({e}); new ids follow the loaded alarms"),
        }
        AlarmCentre {
            engine,
            last_tick: Timestamp(0),
            tickets: Default::default(),
            not_read,
        }
    }

    /// Applies the user's settings.
    pub fn set_config(&mut self, config: AlarmConfig) {
        self.engine.set_config(config);
    }

    /// Writes a batch of changes (the caller's batch commits them: rule 85; ADR 0108 DY-7).
    /// All or none (a savepoint): a failed write fails the open batch (Dyno ADR 0008, "Store writers").
    fn persist(store: &Store, changes: &[AlarmChange]) -> crate::store::Result<()> {
        store.atomic(|| {
            for c in changes {
                if c.kind == ChangeKind::Pruned {
                    store.delete_alarm(c.alarm.id)?;
                } else {
                    store.put_alarm(&c.alarm)?;
                }
                store.put_alarm_event(c)?;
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
    /// alarms (they are not stored).
    pub fn reload(&mut self, store: &Store) {
        let last_tick = self.last_tick;
        // The tickets go on counting: a ticket given twice would make a slot refuse the later change (Dyno ADR 0034).
        let tickets = self.tickets.clone();
        *self = AlarmCentre::load(store, self.engine.config(), self.engine.zone());
        self.last_tick = last_tick;
        self.tickets = tickets;
    }

    /// Applies an event and stores its changes; the caller pushes them. None when they were not stored: that is in the log, and the
    /// agent's next tick says the same again.
    pub fn apply(&mut self, store: &Store, event: AlarmEvent) -> Vec<AlarmChange> {
        self.try_apply(store, event).unwrap_or_default()
    }

    /// [`AlarmCentre::apply`] for a person's request, who hears why it was not stored.
    pub fn try_apply(&mut self, store: &Store, event: AlarmEvent) -> crate::store::Result<Vec<AlarmChange>> {
        let is_mute = matches!(event, AlarmEvent::Mute { .. });
        self.stored_try(store, |me, store| {
            let changes = me.engine.apply(event);
            Self::persist(store, &changes)?;
            if is_mute {
                store.set_muted_rules(&me.engine.muted_rules())?;
            }
            Ok(changes)
        })
    }

    /// Raises (or returns) what `observation` describes.
    pub fn observe(&mut self, store: &Store, observation: Observation, at: Timestamp) -> Vec<AlarmChange> {
        self.apply(store, observation.into_event(at))
    }

    /// An alert the alert evaluation just produced.
    pub fn alert(&mut self, store: &Store, alert: &Alert) -> Vec<AlarmChange> {
        self.observe(store, from_alert(alert), alert.at)
    }

    /// Whether [`AlarmCentre::tick`] at `now` has work (it does at most every 30 s).
    pub fn tick_due(&self, now: Timestamp) -> bool {
        now.since(self.last_tick) >= TICK_EVERY_MS
    }

    /// Time passing; does work at most every 30 s.
    pub fn tick(&mut self, store: &Store, now: Timestamp) -> Vec<AlarmChange> {
        if now.since(self.last_tick) < TICK_EVERY_MS {
            return Vec::new();
        }
        self.last_tick = now;
        self.stored_try(store, |me, store| {
            let changes = me.engine.tick(now);
            Self::persist(store, &changes)?;
            Ok(changes)
        })
        // It is in the log, and the engine is as before, so a later tick does it again.
        .unwrap_or_default()
    }

    /// Alarms matching `filter`, newest first.
    pub fn list(&self, filter: &AlarmFilter, now: Timestamp) -> Vec<Alarm> {
        filter.apply(self.engine.alarms(), now)
    }

    /// The statistics.
    pub fn stats(&self, now: Timestamp) -> AlarmStats {
        AlarmStats {
            not_read: self.not_read.clone(),
            ..self.engine.stats(now)
        }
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
        let load = || AlarmCentre::load(&s, AlarmConfig::default(), zone()).stats(Timestamp(1)).not_read;
        assert!(load().is_empty(), "a new Dyno has read everything");
        s.exec_for_test("INSERT INTO alarms (id, rule, key, state, last_seen, data) VALUES (9, 'r', 'k', 'active', 9, 'junk')");
        s.set_meta("alarm.mutedRules", "junk").unwrap();
        let said = load();
        assert!(
            said.len() == 2 && said[0].contains("1 of the saved alarms") && said[1].contains("muted"),
            "{said:?}"
        );
        s.exec_for_test("DROP TABLE alarms");
        assert!(load()[0].contains("The saved alarms could not be read"));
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
            AlarmCentre::persist(store, &changes).unwrap();
            changes.clone()
        });
        assert_eq!((commits.take(), kept.len()), (1, 3));
        assert_eq!(s.alarms(10).unwrap().len(), 3);
        assert_eq!(s.alarm_events(None, 10).unwrap().len(), 3);
    }
}
