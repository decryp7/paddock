//! The agent's look at new and unusual programs (WP-07): every half minute it compares the process table with the
//! baseline kept in the store, checks the signature of programs it has never seen (a few at a time, off the sampler),
//! and writes one activity line for a program that just became unusual. Observe-only: it explains and never acts.

use crate::agent::{lock, now, Shared};
use crate::store::StoreError;
use dyno_core::activity::ActivityKind;
use dyno_core::names;
use dyno_core::os::Os;
use dyno_core::ports::{Missing, Unread};
use dyno_core::process::ProcessSample;
use dyno_core::protocol::{AgentError, ErrorCode};
use dyno_core::startup::StartupState;
use dyno_core::unusual::baseline::{Baseline, Observed, StartupList, StartupObs, UnusualOverview};
use dyno_core::unusual::{program_key, Signing};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How often the process table is compared with the baseline.
pub const LOOK_EVERY: Duration = Duration::from_secs(30);
/// How long the startup list is reused (reading it parses launch agents or the registry).
const STARTUP_TTL: Duration = Duration::from_secs(5 * 60);
/// Signatures checked per look (each can take a second or two).
const MAX_SIGNATURE_CHECKS: usize = 3;
/// Activity lines written per look (a burst of new programs must not flood the log).
const MAX_LINES_PER_LOOK: usize = 3;

/// The OS this build runs on, for the pure rules that depend on path conventions.
pub fn current_os() -> Os {
    if cfg!(windows) {
        Os::Windows
    } else if cfg!(target_os = "macos") {
        Os::Macos
    } else {
        Os::Linux
    }
}

struct State {
    baseline: Baseline,
    /// Why the store's baseline could not be read. The one here is empty then and not compared with.
    unread: Option<String>,
    /// The list as it was read last. `None` in it: it could not be read.
    startup: Option<(Instant, Option<StartupList>)>,
}

impl State {
    fn reads(&mut self, store: &crate::store::Store) {
        match store.load_baseline() {
            Ok((since, entries, startup)) => (self.baseline, self.unread) = (Baseline::restore(since, entries, startup), None),
            Err(e @ StoreError::Damaged(_)) => {
                log::error!("dyno-agent: {e}; Dyno learns again which programs are usual");
                (self.baseline, self.unread) = (Baseline::default(), None);
            }
            Err(e) => {
                log::error!("dyno-agent: could not read the known programs: {e}; nothing is compared until they can be read");
                self.unread = Some(e.to_string());
            }
        }
    }
}

/// The baseline and its schedule.
pub struct UnusualCentre {
    state: Mutex<State>,
}

impl UnusualCentre {
    /// Restores the baseline from the store. A store that can't be read is asked again at each look: a new baseline in its place would
    /// be written over the one that Dyno learned.
    pub fn load(store: &crate::store::Store) -> UnusualCentre {
        let mut state = State {
            baseline: Baseline::default(),
            unread: None,
            startup: None,
        };
        state.reads(store);
        UnusualCentre { state: Mutex::new(state) }
    }

    /// One look at the process table.
    pub fn look(&self, shared: &Shared) {
        self.look_with(shared, &|| {});
    }

    /// [`look`](Self::look) with `during` run after the baseline observed and before its changes are stored: the moment a "forget"
    /// can come in (tests start one there). The core lock and the baseline lock are held from the observation through the store and
    /// the overview, in the order `forget` takes them (core, then baseline): a forget comes before the look or after it, never
    /// between, so the store never keeps rows of a baseline that was forgotten (Dyno ADR 0034).
    #[doc(hidden)]
    pub fn look_with(&self, shared: &Shared, during: &dyn Fn()) {
        let settings = lock(&shared.core).settings.unusual;
        if !settings.enabled {
            return;
        }
        {
            let core = lock(&shared.core);
            let mut st = lock(&self.state);
            if st.unread.is_some() {
                st.reads(&core.store);
            }
            if st.unread.is_some() {
                return;
            }
        }
        let t = now();
        let processes = lock(&shared.core).latest.processes.clone();
        if processes.is_empty() {
            return;
        }
        let seen = observed(&processes, &shared.network.connection_counts());
        let startup = self.startup_entries(shared);
        // Signatures of new programs that nobody checked yet, a few per look, outside the baseline's lock (a check can take seconds), in one call
        // of the shared signature port: never through the details port, whose lock a person's process details wait on (rule 85;
        // ADR 0108 DY-5).
        let learning = lock(&self.state).baseline.learning(t, &settings).active;
        let mut signatures: HashMap<String, Signing> = HashMap::new();
        if !learning {
            let fresh: Vec<(String, &ProcessSample)> = {
                let st = lock(&self.state);
                let mut keys = std::collections::HashSet::new();
                processes
                    .iter()
                    .map(|p| (program_key(&p.name, p.exe.as_deref()), p))
                    .filter(|(k, _)| st.baseline.needs_signature(k) && keys.insert(k.clone()))
                    .take(MAX_SIGNATURE_CHECKS)
                    .collect()
            };
            signatures = signatures_of(shared.ports.signatures.as_ref(), &fresh);
        }
        let mut core = lock(&shared.core);
        let (outcome, overview) = {
            let mut st = lock(&self.state);
            let baseline_before = st.baseline.clone();
            let outcome = st
                .baseline
                .observe(t, &settings, current_os(), &seen, startup.as_ref(), &signatures);
            during();
            if let Err(e) = core.store.apply_baseline(&outcome.changes) {
                // Not stored, so not kept or announced (Dyno ADR 0008, "Store writers"): the next look sees the same programs again.
                log::error!("dyno-agent: could not store the program baseline: {e}; this look is dropped");
                st.baseline = baseline_before;
                return;
            }
            let overview = st.baseline.overview(t, &settings);
            (outcome, overview)
        };
        for key in outcome.newly_unusual.iter().take(MAX_LINES_PER_LOOK) {
            let Some(item) = overview.items.iter().find(|i| &i.key == key) else {
                continue;
            };
            let entry = core.log(
                t,
                ActivityKind::System,
                format!("Unusual program: {}", item.name),
                format!(
                    "{} is new on this computer. Unusual because it {}.",
                    item.name,
                    item.reasons.join(", ")
                ),
            );
            shared.broadcast_activity(&entry);
        }
    }

    /// What starts at login. Nothing: the list could not be read, or not which items are on, and one that is off would look new.
    fn startup_entries(&self, shared: &Shared) -> Option<StartupList> {
        if let Some((at, list)) = &lock(&self.state).startup {
            if at.elapsed() < STARTUP_TTL {
                return list.clone();
            }
        }
        let read = {
            let mut items = lock(&shared.ports.startup);
            items.list().map(|list| (list, items.unavailable()))
        };
        let list = match read {
            Ok((_, unread)) if unread.iter().any(|u| u.missing == Missing::OnOff) => {
                log::warn!("dyno-agent: which items that start at login are on is not known: they are not compared until the next read");
                None
            }
            Ok((list, unread)) => Some(StartupList {
                entries: list
                    .into_iter()
                    .filter(|e| e.state != StartupState::Disabled)
                    .map(|e| StartupObs {
                        id: e.id,
                        name: e.name,
                        exe: e.exe,
                    })
                    .collect(),
                unread: Unread::parts(&unread),
            }),
            Err(e) => {
                log::warn!("dyno-agent: what starts at login could not be read ({e}): it is not compared until the next read");
                None
            }
        };
        lock(&self.state).startup = Some((Instant::now(), list.clone()));
        list
    }

    /// The page's data.
    ///
    /// # Errors
    /// The known programs can't be read, so nobody can say which ones are new.
    pub fn overview(&self, shared: &Shared) -> Result<UnusualOverview, AgentError> {
        let settings = lock(&shared.core).settings.unusual;
        let state = lock(&self.state);
        match &state.unread {
            Some(why) => Err(AgentError::new(
                ErrorCode::Internal,
                format!("Dyno could not read the programs it knows, so it can't say which ones are new ({why}). It tries again every half minute."),
            )),
            None => Ok(state.baseline.overview(now(), &settings)),
        }
    }

    /// Forgets the baseline (learning starts again at the next look).
    pub fn forget(&self, shared: &Shared) -> Result<UnusualOverview, AgentError> {
        let core = lock(&shared.core);
        core.store
            .clear_baseline()
            .map_err(|e| AgentError::new(ErrorCode::Internal, e.to_string()))?;
        let mut st = lock(&self.state);
        st.baseline.forget();
        st.unread = None;
        Ok(st.baseline.overview(now(), &core.settings.unusual))
    }
}

/// The signing verdict of each new program, from one call of `probe` for those with a known file; one without a file is
/// [`Signing::Unknown`].
fn signatures_of(probe: &dyn dyno_core::ports::SignatureProbe, fresh: &[(String, &ProcessSample)]) -> HashMap<String, Signing> {
    let with_file: Vec<(&String, &std::path::Path)> = fresh
        .iter()
        .filter_map(|(k, p)| p.exe.as_deref().map(|e| (k, std::path::Path::new(e))))
        .collect();
    let mut out: HashMap<String, Signing> = fresh.iter().map(|(k, _)| (k.clone(), Signing::Unknown)).collect();
    if !with_file.is_empty() {
        let files: Vec<&std::path::Path> = with_file.iter().map(|(_, f)| *f).collect();
        for ((key, _), info) in with_file.iter().zip(probe.signatures(&files)) {
            out.insert((*key).clone(), Signing::from(&info));
        }
    }
    out
}

/// The programs in a process table: one per program, with the most children one process has and the connections of all
/// its processes.
pub fn observed(processes: &[ProcessSample], connections: &HashMap<u32, u32>) -> Vec<Observed> {
    let mut children: HashMap<u32, u32> = HashMap::new();
    for p in processes {
        if let Some(parent) = p.parent {
            *children.entry(parent).or_default() += 1;
        }
    }
    let mut by_key: HashMap<String, Observed> = HashMap::new();
    for p in processes {
        if names::is_own_program(&p.name) || p.name.is_empty() {
            continue;
        }
        let key = program_key(&p.name, p.exe.as_deref());
        let o = by_key.entry(key).or_insert_with(|| Observed {
            name: p.name.clone(),
            exe: p.exe.clone(),
            children: 0,
            connections: 0,
        });
        o.children = o.children.max(children.get(&p.pid).copied().unwrap_or(0));
        o.connections += connections.get(&p.pid).copied().unwrap_or(0);
    }
    let mut out: Vec<Observed> = by_key.into_values().collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The background look: every [`LOOK_EVERY`] until the agent stops.
pub fn run(shared: &Shared) {
    let wait = |d: Duration| {
        let mut waited = Duration::ZERO;
        while waited < d && !shared.stopped() {
            std::thread::sleep(Duration::from_millis(250));
            waited += Duration::from_millis(250);
        }
    };
    // The sampler needs a moment for its first process table.
    wait(Duration::from_secs(10));
    while !shared.stopped() {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shared.unusual.look(shared)));
        if r.is_err() {
            log::error!("dyno-agent: a look at new programs failed unexpectedly");
        }
        wait(LOOK_EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::process::RunState;
    use dyno_core::process::{Measured, Owner, UnavailableReason};
    use dyno_core::time::Timestamp;

    fn p(pid: u32, parent: Option<u32>, name: &str, exe: &str) -> ProcessSample {
        ProcessSample {
            pid,
            parent,
            name: name.into(),
            exe: Some(exe.into()),
            user: Measured::unavailable(UnavailableReason::NotPermitted),
            cpu: Measured::Value(0.0),
            memory: Measured::Value(0),
            disk_read_bps: Measured::Value(0.0),
            disk_write_bps: Measured::Value(0.0),
            started: Measured::Value(Timestamp(0)),
            owner: Owner::Own,
            state: RunState::Running,
        }
    }

    #[test]
    fn programs_are_grouped_with_children_and_connections() {
        let table = vec![
            p(1, None, "launcher", "/a/launcher"),
            p(2, Some(1), "worker", "/a/worker"),
            p(3, Some(1), "worker", "/a/worker"),
            p(4, Some(2), "leaf", "/a/leaf"),
            p(5, None, "paddock-dyno-agent", "/d/paddock-dyno-agent"),
            p(6, None, "", "/x"),
        ];
        let conns = HashMap::from([(2, 3), (3, 4), (9, 1)]);
        let seen = observed(&table, &conns);
        let names: Vec<&str> = seen.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["launcher", "leaf", "worker"],
            "Dyno's own processes and nameless ones are left out"
        );
        let launcher = seen.iter().find(|o| o.name == "launcher").unwrap();
        assert_eq!(launcher.children, 2);
        let worker = seen.iter().find(|o| o.name == "worker").unwrap();
        assert_eq!((worker.children, worker.connections), (1, 7));
    }

    #[test]
    fn the_os_matches_this_build() {
        let os = current_os();
        assert_eq!(os == Os::Macos, cfg!(target_os = "macos"));
        assert_eq!(os == Os::Windows, cfg!(windows));
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use dyno_core::ports::{PlatformError, ProcessSource};
    use dyno_core::process::{ProcessDetails, ProcessRef};
    use dyno_core::time::Timestamp;
    use dyno_core::unusual::baseline::Baseline;
    use dyno_platform::fake::{process, Fake};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// A details port that counts its calls (each one held the details lock for a whole `details()`).
    struct CountingDetails(Arc<AtomicUsize>);
    impl ProcessSource for CountingDetails {
        fn processes(&mut self) -> Vec<ProcessSample> {
            Vec::new()
        }
        fn details(&mut self, _: ProcessRef) -> Result<ProcessDetails, PlatformError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(PlatformError::Unsupported("counted".into()))
        }
    }

    /// The store-writer contract (Dyno ADR 0008): a look whose baseline changes are refused keeps none of them, so the next look
    /// sees the same programs as new again.
    #[test]
    fn a_look_whose_baseline_is_not_stored_keeps_none_of_it() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, _, _) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let fresh = process(100, "fresh", 1.0);
        let key = program_key(&fresh.name, fresh.exe.as_deref());
        lock(&shared.core).latest.processes = vec![fresh];
        let centre = UnusualCentre {
            state: Mutex::new(State {
                baseline: Baseline::restore(Some(Timestamp(0)), vec![], Some(Default::default())),
                unread: None,
                startup: Some((Instant::now(), Some(Default::default()))),
            }),
        };
        let core_store = |f: &dyn Fn(&crate::store::Store)| f(&lock(&shared.core).store);
        let mut result = Ok(());
        core_store(&|store| store.refuse_writes_for_test(true));
        centre.look(&shared);
        core_store(&|store| store.refuse_writes_for_test(false));
        if !lock(&centre.state).baseline.is_new(&key) {
            result = Err("the look kept a program in its baseline that it did not store");
        }
        assert_eq!(result, Ok(()));
        centre.look(&shared);
        assert!(!lock(&centre.state).baseline.is_new(&key), "a stored look keeps it");
    }

    /// The parts that could not be read go to the baseline, which compares no more than was read (1169). When it is not known which items are
    /// on, one that is off can be in the list as on, so nothing is compared.
    #[test]
    fn a_list_with_a_hole_says_which_part_is_missing() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, _, _) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        let read = |unread: Unread| {
            fake.with(|fake| fake.startup_unread = vec![unread]);
            let centre = UnusualCentre {
                state: Mutex::new(State {
                    baseline: Baseline::default(),
                    unread: None,
                    startup: None,
                }),
            };
            centre.startup_entries(&shared).map(|list| list.unread)
        };
        assert_eq!(
            read(Unread::items("login items", "no helper")),
            Some(["login items".to_string()].into())
        );
        let on_off = Unread {
            missing: Missing::OnOff,
            why: "launchctl failed".into(),
        };
        assert_eq!(read(on_off), None);
    }

    /// 1.1.0 began to learn again when the store could not be read, and wrote that over what it had learned.
    #[test]
    fn known_programs_that_cannot_be_read_are_not_forgotten() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, _, _) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        lock(&shared.core).latest.processes = vec![process(100, "known", 1.0)];
        let sql = |sql: &str| lock(&shared.core).store.exec_for_test(sql);
        let first = UnusualCentre::load(&lock(&shared.core).store);
        first.look(&shared);
        sql("ALTER TABLE baseline RENAME TO away");
        let centre = UnusualCentre::load(&lock(&shared.core).store);
        lock(&shared.core).latest.processes = vec![process(101, "another", 1.0)];
        centre.look(&shared);
        let why = centre.overview(&shared).unwrap_err().message;
        assert!(why.contains("could not read the programs it knows"), "{why}");
        sql("ALTER TABLE away RENAME TO baseline");
        centre.look(&shared);
        let read = centre.overview(&shared).unwrap();
        assert_eq!(read.known, 2, "the one from before too: {read:?}");
        // Rows that nobody understands don't come back: Dyno learns again, and lists nothing until then.
        sql("UPDATE baseline SET data = '?'");
        let again = UnusualCentre::load(&lock(&shared.core).store);
        again.look(&shared);
        let read = again.overview(&shared).unwrap();
        assert!(read.learning.active && read.items.is_empty(), "{read:?}");
    }

    /// DY-5 (ADR 0108, guard D): a look that finds N new programs checks their signatures in one call of the signature port,
    /// and never through the details port (whose lock a person's "process details" waits on).
    #[test]
    fn new_programs_are_checked_in_one_signature_call_without_the_details_port() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let details = Arc::new(AtomicUsize::new(0));
        let (shared, _, _) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(CountingDetails(details.clone())),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        lock(&shared.core).latest.processes = (0..3)
            .map(|i| {
                let mut p = process(100 + i, &format!("new{i}"), 1.0);
                p.exe = Some(format!("/opt/new{i}/new{i}"));
                p
            })
            .collect();
        // A baseline that finished learning long ago, so new programs are checked.
        let centre = UnusualCentre {
            state: Mutex::new(State {
                baseline: Baseline::restore(Some(Timestamp(0)), vec![], Some(Default::default())),
                unread: None,
                startup: Some((Instant::now(), Some(Default::default()))),
            }),
        };
        centre.look(&shared);
        assert_eq!(details.load(Ordering::SeqCst), 0, "the look never takes the details port");
        assert_eq!(fake.signature_counts(), (1, 3), "three new programs, one signature call");
    }

    /// A burst of new programs: each one's turn comes, none is left out for good.
    #[test]
    fn a_signature_that_had_no_turn_is_checked_in_a_later_look() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, _, _) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        lock(&shared.core).latest.processes = (0..MAX_SIGNATURE_CHECKS as u32 + 2)
            .map(|i| {
                let mut p = process(100 + i, &format!("new{i}"), 1.0);
                p.exe = Some(format!("/opt/new{i}/new{i}"));
                p
            })
            .collect();
        let centre = UnusualCentre {
            state: Mutex::new(State {
                baseline: Baseline::restore(Some(Timestamp(0)), vec![], Some(Default::default())),
                unread: None,
                startup: Some((Instant::now(), Some(Default::default()))),
            }),
        };
        for _ in 0..3 {
            centre.look(&shared);
        }
        assert_eq!(fake.signature_counts(), (2, MAX_SIGNATURE_CHECKS + 2), "each program once");
    }

    /// Whether `m` is locked by someone (a `try_lock` that would block).
    fn lock_is_held<T>(m: &Mutex<T>) -> bool {
        matches!(m.try_lock(), Err(std::sync::TryLockError::WouldBlock))
    }

    /// Dyno ADR 0034: between the look's observation and its store, nothing else may change the store or the baseline: the look holds the
    /// core lock and the baseline lock across both, in the order `forget` takes them, so a "forget" comes before the look or after
    /// it. A look that let go of them in between could store rows of a baseline that a forget had just cleared.
    #[test]
    fn a_look_holds_the_core_and_baseline_locks_from_its_observation_to_its_store() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, _, _) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        lock(&shared.core).latest.processes = vec![process(100, "newcomer", 1.0)];
        let centre = UnusualCentre {
            state: Mutex::new(State {
                baseline: Baseline::restore(Some(Timestamp(0)), vec![], Some(Default::default())),
                unread: None,
                startup: Some((Instant::now(), Some(Default::default()))),
            }),
        };
        let held = std::cell::Cell::new(None);
        centre.look_with(&shared, &|| {
            held.set(Some((lock_is_held(&shared.core), lock_is_held(&centre.state))));
        });
        assert_eq!(
            held.get(),
            Some((true, true)),
            "(core, baseline) were held while the observed programs were stored"
        );
        let (_, entries, _) = lock(&shared.core).store.load_baseline().unwrap();
        assert_eq!(entries.len(), 1, "the look stored what it observed");
    }
}
