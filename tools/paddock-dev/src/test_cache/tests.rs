//! Controls of ADR 0116 §8 for the cache core: the key changes with each part it names, a flake is never a pass, a failing or unreachable
//! store makes everything run, trust and the never-read list hold. Scratch folders only (ER-14).

use super::config::{Config, Mode};
use super::key::{KeyParts, RunnerClass, Target, key};
use super::result::{Judged, TestOutcome, judge};
use super::store::{FsStore, Lookup, Record, Store, StoreError};
use super::*;
use crate::job_outcome::JobOutcome;
use std::collections::HashMap;

/// The settings these tests run on: a copy of the shape `docs/test-cache.toml` has, owned by the tests. The shipped file is a register
/// the tools write (`shadow-run --write` adds to `[switch] green_runs`), so no test asserts its content; the one test that reads it
/// checks only its shape, through [`Config::read`] ([`the_shipped_file_parses_and_holds_its_invariants`]).
const CFG: &str = "# The test-result cache (ADR 0116), a copy for the tests.
epoch = 1
nightly_paused = true
max_age_hours = 48
profile = \"ci\"
no_test_cache = []

# The switch (ER-41): reuse is report-only (shadow) until two green counting landing runs are recorded here by run id.
[switch]
green_runs = []
";

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/ci-runs/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn cfg_text() -> String {
    CFG.to_string()
}

/// The shipped file, through its accessor and by shape only: it parses, the cache epoch and profile exist, the age rule is usable and
/// the switch lists run ids. Whatever a tool has written into it (`green_runs`) or the user listed in `no_test_cache` is not asserted.
#[test]
fn the_shipped_file_parses_and_holds_its_invariants() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let c = Config::read(&root).unwrap();
    assert!(c.epoch >= 1, "the epoch starts at 1");
    assert!(!c.profile.is_empty());
    assert!(
        !c.nightly_paused || c.max_age_hours > 0,
        "a paused nightly needs a usable age limit"
    );
    assert!(c.switch.green_runs.iter().all(|r| *r > 0), "a run id is positive");
    // a never-cached crate entry names a crate of the tree (a typo would silently cache it); which entries there are is not asserted
    for n in &c.no_test_cache {
        if let Some(dir) = n.strip_prefix("crate:") {
            assert!(
                root.join(dir).join("Cargo.toml").is_file(),
                "no_test_cache entry {n} names no crate"
            );
        }
    }
    // the text a tool edits stays editable: the line `with_green_run` rewrites is there
    let text = std::fs::read_to_string(root.join(crate::registers::TEST_CACHE)).unwrap();
    assert!(
        with_green_run(&text, 1).is_ok(),
        "shadow-run --write can still add a run to the shipped file"
    );
}

fn cfg() -> Config {
    Config::parse(&cfg_text()).unwrap()
}

fn cand(dir: &str, hash: &str) -> Candidate {
    Candidate {
        target: Target::rust(dir, dir, "crates"),
        node_hash: hash.into(),
        dirty: false,
        blind: Vec::new(),
        settings: String::new(),
    }
}

fn rec(c: &Candidate, class: &RunnerClass, at: u64) -> Record {
    Record {
        key: key_of(c, &cfg(), class, ""),
        target: c.target.id.clone(),
        class: class.clone(),
        filter: String::new(),
        run: "8635".into(),
        job: "crate (linux)".into(),
        attempt: 1,
        git_ref: "refs/heads/main".into(),
        commit: "0ae8b4794abc".into(),
        tests: 12,
        secs: 1.5,
        at,
        os_build: String::new(),
        launch_env: String::new(),
    }
}

fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let m: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    move |k| m.get(k).cloned()
}

#[test]
fn the_key_changes_with_each_part_and_only_with_them() {
    let t = Target::rust("crates/a", "a", "crates");
    let linux = RunnerClass::of("linux", "x86_64");
    let p = |epoch, class: &RunnerClass, profile| {
        key(
            &t,
            "sha256:1",
            &KeyParts {
                epoch,
                class,
                profile,
                filter: "",
                settings: "",
            },
        )
    };
    let base = p(1, &linux, "ci");
    assert_eq!(base, p(1, &linux, "ci"));
    assert_ne!(base, p(2, &linux, "ci"), "the epoch");
    assert_ne!(base, p(1, &RunnerClass::of("windows", "x86_64"), "ci"), "the runner class");
    assert_ne!(base, p(1, &linux, "default"), "the profile");
    assert_ne!(
        base,
        key(
            &t,
            "sha256:2",
            &KeyParts {
                epoch: 1,
                class: &linux,
                profile: "ci",
                filter: "",
                settings: "",
            }
        ),
        "the node hash"
    );
    let other = Target::rust("crates/b", "b", "crates");
    assert_ne!(
        base,
        key(
            &other,
            "sha256:1",
            &KeyParts {
                epoch: 1,
                class: &linux,
                profile: "ci",
                filter: "",
                settings: "",
            }
        ),
        "the target"
    );
    let f = |filter: &str| {
        key(
            &t,
            "sha256:1",
            &KeyParts {
                epoch: 1,
                class: &linux,
                profile: "ci",
                filter,
                settings: "",
            },
        )
    };
    assert_ne!(base, f("test(/^ci_host::/)"), "the filter");
    assert_ne!(f("test(/^a::/)"), f("test(/^b::/)"), "a different filter");
    assert_eq!(
        f("test(/^a::/) &  not  package(=b)"),
        f(" test(/^a::/) & not package(=b)\n"),
        "whitespace is not a filter"
    );
    assert_eq!(base, f("  "), "a blank filter is the whole package");
    assert_eq!(RunnerClass::of("macos", "aarch64").0, "macOS-ARM64");
}

#[test]
fn a_config_with_no_green_run_is_in_shadow_and_two_distinct_green_runs_switch_it_on() {
    let c = cfg();
    assert_eq!(c.mode(), Mode::Shadow);
    let mut on = c.clone();
    on.switch.green_runs = vec![9001, 9001];
    assert_eq!(on.mode(), Mode::Shadow, "one run twice is one run");
    on.switch.green_runs = vec![9001, 9002];
    assert_eq!(on.mode(), Mode::On);
    assert!(Config::parse("epoch = 1\nbogus = 2\n").is_err(), "an unknown key is an error");
    assert!(Config::parse(&CFG.replace("max_age_hours = 48", "max_age_hours = 0")).is_err());
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// A whole run of one passing test, in the status lines nextest 0.9.149 prints (as the captured fixtures show them).
fn clean_log() -> String {
    [
        "    Starting 1 test across 1 binary",
        "        PASS [   0.061s] (1/1) nxflaky t::passes",
        "     Summary [   0.061s] 1 test run: 1 passed, 0 skipped",
    ]
    .join("\n")
}

#[test]
fn a_whole_clean_run_passes_its_package() {
    let j = judge(&clean_log(), &names(&["nxflaky"]));
    assert!(matches!(j.outcome("nxflaky"), TestOutcome::Passed { tests } if tests >= 1), "{j:?}");
}

#[test]
fn a_failed_or_retried_or_flaky_test_never_makes_a_pass() {
    // TRY 1 FAIL ... FLKY-FL (flaky-result = "fail"), and an always-failing test.
    for f in ["nextest-r1-fail.log", "nextest-r0-fail.log"] {
        let j = judge(&fixture(f), &names(&["nxflaky"]));
        assert!(matches!(j.outcome("nxflaky"), TestOutcome::Failed { .. }), "{f}: {j:?}");
    }
    // A flaky test of a big run (run 8610): its package is not a pass, the others are.
    let log = fixture("nextest-run8610-crate-flaky-only.log");
    let f = crate::nextest_log::read(&log).unwrap();
    let flaky_pkg = super::result::package_of(&f.flaky.iter().next().expect("a flaky test in the fixture").0).to_string();
    let j = judge(&log, &names(&[&flaky_pkg, "paddock-diag"]));
    assert!(matches!(j.outcome(&flaky_pkg), TestOutcome::Failed { .. }), "{flaky_pkg} was flaky");
}

#[test]
fn a_run_cut_short_or_without_the_package_is_not_a_pass() {
    let log = clean_log();
    let cut: String = log.lines().filter(|l| !l.contains("Summary")).collect::<Vec<_>>().join("\n");
    let not_seen = |j: Judged, p: &str| matches!(j.outcome(p), TestOutcome::NotSeen { .. });
    assert!(
        not_seen(judge(&cut, &names(&["nxflaky"])), "nxflaky"),
        "no summary: crashed or stopped"
    );
    assert!(not_seen(judge(&log, &names(&["other"])), "other"), "a package the log never ran");
    assert!(not_seen(judge("nothing here", &names(&["nxflaky"])), "nxflaky"));
}

/// `put_many` answers per record; a test that expects every record stored says `.unwrap()`.
trait AllStored {
    fn unwrap(self);
}
impl AllStored for Vec<Result<(), StoreError>> {
    fn unwrap(self) {
        for r in self {
            r.expect("a record was not stored");
        }
    }
}

struct Down;
impl Store for Down {
    fn get_many(&self, l: &[Lookup]) -> Vec<Result<Option<Record>, StoreError>> {
        l.iter().map(|_| Err(StoreError("connection refused".into()))).collect()
    }
    fn put_many(&self, r: &[Record]) -> Vec<Result<(), StoreError>> {
        r.iter().map(|_| Err(StoreError("connection refused".into()))).collect()
    }
    fn delete_many(&self, l: &[Lookup]) -> Vec<Result<Option<Record>, StoreError>> {
        l.iter().map(|_| Err(StoreError("connection refused".into()))).collect()
    }
}

/// Run 9265, the Windows crate leg: the lookup failed, so all 50 records were "held back" and the step printed no cause. The cause is a
/// line of its own (ER-27), and nothing is written on an answer that is not definite.
#[test]
fn a_failed_lookup_in_the_record_step_is_named_and_writes_nothing() {
    let class = RunnerClass::here();
    let meta = RunMeta {
        run: "9265".into(),
        job: "crate (windows-latest)".into(),
        attempt: 1,
        git_ref: "refs/heads/train/z".into(),
        commit: "c0ffee".into(),
        at: NOW,
        os_build: String::new(),
        launch_env: String::new(),
    };
    let log = [
        "    Starting 1 test across 1 binaries",
        "        PASS [   0.010s] ( 1/1) a t::ok",
        "     Summary [   0.050s] 1 test run: 1 passed, 0 failed, 0 skipped",
    ]
    .join("\n");
    let (lines, stored) = super::cmd::record_with(&log, &[cand("crates/a", "h")], &cfg(), &class, "", &meta, &Down, OK);
    assert_eq!(stored, 0);
    let all = lines.join("\n");
    assert!(
        all.contains("::notice::test-cache: the store lookup failed for 1 of 1 keys: connection refused"),
        "{all}"
    );
}

fn scratch() -> (tempfile::TempDir, FsStore) {
    let d = tempfile::tempdir().unwrap();
    let s = FsStore::new(&d.path().join("tc"));
    (d, s)
}

const NOW: u64 = 1_800_000_000;
const OK: &dyn Fn(&Record) -> Result<(), super::trust::Distrust> = &|_| Ok(());

#[test]
fn an_unchanged_target_reuses_and_a_changed_one_runs() {
    let (_d, s) = scratch();
    let class = RunnerClass::here();
    let (a, b) = (cand("crates/a", "h1"), cand("crates/b", "h2"));
    s.put_many(&[rec(&a, &class, NOW - 60), rec(&b, &class, NOW - 60)]).unwrap();
    let b2 = cand("crates/b", "h2-changed");
    let (d, notice) = decide(&[a.clone(), b2], &cfg(), &class, "", &s, NOW, OK);
    assert!(notice.is_none());
    assert!(matches!(d[0], Decision::Reuse(_)));
    assert_eq!(d[1], Decision::Run(Why::Miss));
    // The same record is not read on another runner class: one that is not this host's (on the Windows runner, Windows-X64 is
    // `here()`, so a fixed Windows class read its own record back; run 9146).
    let other = [RunnerClass::of("windows", "x86_64"), RunnerClass::of("linux", "x86_64")]
        .into_iter()
        .find(|c| *c != class)
        .expect("two different classes");
    let (d, _) = decide(&[a], &cfg(), &other, "", &s, NOW, OK);
    assert_eq!(d[0], Decision::Run(Why::Miss));
}

#[test]
fn the_record_step_never_replaces_a_trusted_or_undecided_record_and_names_the_untrusted() {
    // Run 9209 (red) re-stored the records run 9180 (green) had written under the same keys; every later lookup then refused them.
    let (_d, s) = scratch();
    let class = RunnerClass::here();
    let (a, b, c, n, o) = (cand("a", "h1"), cand("b", "h2"), cand("c", "h3"), cand("n", "h4"), cand("o", "h5"));
    s.put_many(&[
        rec(&a, &class, NOW - 60),
        rec(&b, &class, NOW - 60),
        rec(&c, &class, NOW - 60),
        rec(&o, &class, NOW - 49 * 3600),
    ])
    .unwrap();
    // a's record is trusted, b's refused (its job failed), c's undecided (the API did not answer), o's too old (48 hours while the
    // nightly is paused); n has none.
    let trust = |r: &Record| -> Result<(), super::trust::Distrust> {
        match r.target.as_str() {
            "rust:b" => Err("job `crate (linux)` of run 8635 attempt 1 did not end success".into()),
            "rust:c" => Err(super::trust::Distrust::Unknown("run 8635 could not be read: 502".into())),
            _ => Ok(()),
        }
    };
    let meta = RunMeta {
        run: "9209".into(),
        job: "crate (ubuntu-latest, 2/3)".into(),
        attempt: 1,
        git_ref: "refs/heads/main".into(),
        commit: "c0ffee".into(),
        at: NOW,
        os_build: String::new(),
        launch_env: String::new(),
    };
    let log = [
        "    Starting 5 tests across 5 binaries",
        "        PASS [   0.010s] ( 1/5) a t::ok",
        "        PASS [   0.010s] ( 2/5) b t::ok",
        "        PASS [   0.010s] ( 3/5) c t::ok",
        "        PASS [   0.010s] ( 4/5) n t::ok",
        "        PASS [   0.010s] ( 5/5) o t::ok",
        "     Summary [   0.050s] 5 tests run: 5 passed, 0 failed, 0 skipped",
    ]
    .join("\n");
    let cands = [a.clone(), b.clone(), c.clone(), n.clone(), o.clone()];
    let (lines, stored) = super::cmd::record_with(&log, &cands, &cfg(), &class, "", &meta, &s, &trust);
    assert_eq!(
        stored, 3,
        "b (refused), n (missing) and o (too old) are replaced or written: {lines:?}"
    );
    let key = |c: &Candidate| Lookup {
        target: c.target.id.clone(),
        class: class.clone(),
        key: key_of(c, &cfg(), &class, ""),
    };
    let back: Vec<String> = s
        .get_many(&[key(&a), key(&b), key(&c), key(&n), key(&o)])
        .into_iter()
        .map(|r| r.unwrap().unwrap().run)
        .collect();
    assert_eq!(
        back,
        ["8635", "9209", "8635", "9209", "9209"],
        "a trusted and c undecided stay; b, n and o are this run's"
    );
    let shadow = lines.iter().find(|l| l.starts_with("test-cache shadow:")).expect("a shadow line");
    assert_eq!(
        shadow,
        "test-cache shadow: matched 1, passed 1, findings 0, untrusted 1 (1: job `crate (linux)` of run 8635 attempt 1 did not end \
         success), undecided 1 (1: run 8635 could not be read: 502)"
    );
    // The reader of the shadow lines reads the counts of the longer line.
    let (k, sum) = read_shadow(std::slice::from_ref(shadow)).unwrap().unwrap();
    assert_eq!((k, sum.matched, sum.passed, sum.findings.len()), (1, 1, 1, 0));
    // ER-27: the record line says why each pass was held back and what the lookup found, never a bare count.
    assert!(
        lines.iter().any(|l| l.ends_with(
            "recorded 3 packages of 5 candidates (5 passed here; not in this leg's partition or without a test in the log: 0; failed or not clean: 0); \
             held back 2: 1 already trusted, 1 undecided (no definite answer)"
        )),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l
            == "test-cache lookup: reused 1 of 5; ran because: no record 1, record too old 1, record untrusted 1, record trust undecided 1"),
        "{lines:?}"
    );
    // A store whose lookup fails but whose writes work (an S3 GET times out, the PUT goes through): nothing is replaced, because nothing
    // is known.
    let blind = BlindStore::default();
    let (lines, stored) = super::cmd::record_with(&log, &cands, &cfg(), &class, "", &meta, &blind, &trust);
    assert_eq!((stored, blind.put.get()), (0, 0), "{lines:?}");
}

/// Run 9335: a lookup that timed out left every Linux and Windows record step with `held back 14` and no cause. The cause is said once as a
/// notice, no shadow line is printed (nothing was measured, ER-33), and every held record is counted under the failed lookup.
#[test]
fn a_record_step_whose_lookup_failed_says_so_and_counts_its_held_records_under_it() {
    let class = RunnerClass::here();
    let (a, b) = (cand("a", "h1"), cand("b", "h2"));
    let meta = RunMeta {
        run: "9335".into(),
        job: "crate (ubuntu-latest, 1/3)".into(),
        attempt: 1,
        git_ref: "refs/heads/train/x".into(),
        commit: "c0ffee".into(),
        at: NOW,
        os_build: String::new(),
        launch_env: String::new(),
    };
    let log = [
        "    Starting 2 tests across 2 binaries",
        "        PASS [   0.010s] ( 1/2) a t::ok",
        "        PASS [   0.010s] ( 2/2) b t::ok",
        "     Summary [   0.050s] 2 tests run: 2 passed, 0 failed, 0 skipped",
    ]
    .join("\n");
    let blind = BlindStore::default();
    let (lines, stored) = super::cmd::record_with(&log, &[a, b], &cfg(), &class, "", &meta, &blind, OK);
    assert_eq!((stored, blind.put.get()), (0, 0), "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("::notice::test-cache: the store lookup failed for 2 of 2 keys: read timed out.")),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.starts_with("test-cache shadow:")),
        "nothing was measured: {lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l == "test-cache lookup: reused 0 of 2; ran because: reuse off 2 (read timed out)"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.ends_with("held back 2: 2 store lookup failed (read timed out)")),
        "{lines:?}"
    );
}

/// A leg runs a third of the packages: the others are "not in this leg's partition", a number the line states (run 9329 read "61 in the
/// log" for a log that held 14 of them). Never-cached, blind and dirty targets are held back by name too.
#[test]
fn the_record_line_counts_what_the_leg_did_not_run_and_names_blind_never_and_dirty_holds() {
    let (_d, s) = scratch();
    let class = RunnerClass::here();
    let (ran, outside) = (cand("ran", "h1"), cand("outside", "h2"));
    let mut blind = cand("blind", "h3");
    blind.blind = vec!["crates/blind/src/x.rs: `.ancestors()`".into()];
    let never = cand("never", "h4");
    let mut dirty = cand("dirty", "h5");
    dirty.dirty = true;
    let mut c = cfg();
    c.no_test_cache = vec!["crate:never".into()];
    let meta = RunMeta {
        run: "1".into(),
        job: "j".into(),
        attempt: 1,
        git_ref: "refs/heads/train/x".into(),
        commit: "c0ffee".into(),
        at: NOW,
        os_build: String::new(),
        launch_env: String::new(),
    };
    let log = [
        "    Starting 3 tests across 3 binaries",
        "        PASS [   0.010s] ( 1/3) ran t::ok",
        "        PASS [   0.010s] ( 2/3) blind t::ok",
        "        PASS [   0.010s] ( 3/3) never t::ok",
        "     Summary [   0.050s] 3 tests run: 3 passed, 0 failed, 0 skipped",
    ]
    .join("\n");
    let cands = [ran, outside, blind, never, dirty];
    let (lines, stored) = super::cmd::record_with(&log, &cands, &c, &class, "", &meta, &s, OK);
    assert_eq!(stored, 1, "only the target with no record is written: {lines:?}");
    assert!(
        lines.iter().any(|l| l.ends_with(
            "recorded 1 packages of 5 candidates (3 passed here; not in this leg's partition or without a test in the log: 2; failed or not clean: 0); \
             held back 2: 2 blind or never cached"
        )),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l == "test-cache lookup: reused 0 of 5; ran because: no record 2, blind 1, never cached 1, dirty 1"),
        "{lines:?}"
    );
}

/// The reasons are counted from the decisions alone: the lookup line of a local run, a plan and a record step is one function.
#[test]
fn the_reasons_of_a_lookup_are_counted_per_reason_and_a_full_reuse_says_no_reason() {
    use super::reasons::Tally;
    let (_d, s) = scratch();
    let class = RunnerClass::here();
    let a = cand("crates/a", "h");
    s.put_many(&[rec(&a, &class, NOW - 60)]).unwrap();
    let all = decide(std::slice::from_ref(&a), &cfg(), &class, "", &s, NOW, OK).0;
    assert_eq!(Tally::of(&all).lookup_line(), "reused 1 of 1");
    let off = decide(&[a.clone(), a], &cfg(), &class, "", &Down, NOW, OK).0;
    assert_eq!(
        Tally::of(&off).lookup_line(),
        "reused 0 of 2; ran because: reuse off 2 (connection refused)"
    );
}

/// A plan line starts with its counts, so a long host-leg filterset (run 9341: over 2000 characters) never pushes them out of sight.
#[test]
fn the_plan_line_puts_the_counts_before_a_long_filter_and_cuts_the_filter() {
    use super::reasons::{Tally, plan_line};
    let t = Tally {
        reused: 50,
        no_record: 11,
        ..Tally::default()
    };
    assert_eq!(
        plan_line("Linux-X64", "crates", "", &t),
        "test-cache plan: Linux-X64 crates: reused 50 of 61; ran because: no record 11 (whole package)"
    );
    assert!(plan_line("Linux-X64", "crates", "package(=a)", &t).ends_with("(filter `package(=a)`)"));
    let long = format!("test(/^(?:{}/)", "audit::|".repeat(300));
    let line = plan_line("macOS-ARM64", "tools/paddock-dev", &long, &t);
    assert!(line.len() < 200, "{line}");
    assert!(
        line.starts_with(
            "test-cache plan: macOS-ARM64 tools/paddock-dev: reused 50 of 61; ran because: no record 11 (filter `test(/^(?:audit::|"
        ),
        "{line}"
    );
    assert!(line.ends_with(&format!("...` ({} characters))", long.chars().count())), "{line}");
}

/// A store that answers every key but one: a timeout on that one request (RustFS on a slow disk, user decision 136).
struct OneKeyTimesOut {
    inner: FsStore,
    bad: String,
}
impl Store for OneKeyTimesOut {
    fn get_many(&self, l: &[Lookup]) -> Vec<Result<Option<Record>, StoreError>> {
        let mut out = self.inner.get_many(l);
        for (i, k) in l.iter().enumerate() {
            if k.target == self.bad {
                out[i] = Err(StoreError(
                    "curl failed: curl: (28) Operation timed out after 5002 milliseconds".into(),
                ));
            }
        }
        out
    }
    fn put_many(&self, r: &[Record]) -> Vec<Result<(), StoreError>> {
        self.inner.put_many(r)
    }
    fn delete_many(&self, l: &[Lookup]) -> Vec<Result<Option<Record>, StoreError>> {
        self.inner.delete_many(l)
    }
}

/// ADR 0116 §5 as amended 2026-11-28 (PRINCIPLES, bulk APIs: errors are per item): one key that times out runs that target only, and the
/// other N-1 keep their answers. Run 9335 turned 56 reusable Linux packages into 0 because one request of 61 timed out.
#[test]
fn a_key_whose_lookup_failed_runs_that_target_only_and_the_others_keep_their_answers() {
    let (_d, s) = scratch();
    let class = RunnerClass::here();
    let cands: Vec<Candidate> = ["a", "b", "c"].iter().map(|n| cand(n, "h")).collect();
    let recs: Vec<Record> = cands.iter().map(|c| rec(c, &class, NOW - 60)).collect();
    s.put_many(&recs).unwrap();
    let store = OneKeyTimesOut {
        inner: s,
        bad: "rust:b".into(),
    };
    let (d, notice) = decide(&cands, &cfg(), &class, "", &store, NOW, OK);
    assert!(matches!(d[0], Decision::Reuse(_)) && matches!(d[2], Decision::Reuse(_)), "{d:?}");
    assert!(matches!(&d[1], Decision::Run(Why::Off(w)) if w.contains("(28)")), "{d:?}");
    let n = notice.unwrap();
    assert!(n.contains("failed for 1 of 3 keys") && n.contains("(28)"), "{n}");
    // The record step keeps its shadow line (two answers were read), says the cause, and holds only the failed target's record back.
    let meta = RunMeta {
        run: "1".into(),
        job: "j".into(),
        attempt: 1,
        git_ref: "refs/heads/train/x".into(),
        commit: "c".into(),
        at: NOW,
        os_build: String::new(),
        launch_env: String::new(),
    };
    let log = [
        "    Starting 3 tests across 3 binaries",
        "        PASS [   0.010s] ( 1/3) a t::ok",
        "        PASS [   0.010s] ( 2/3) b t::ok",
        "        PASS [   0.010s] ( 3/3) c t::ok",
        "     Summary [   0.050s] 3 tests run: 3 passed, 0 failed, 0 skipped",
    ]
    .join("\n");
    let (lines, _) = super::cmd::record_with(&log, &cands, &cfg(), &class, "", &meta, &store, OK);
    assert!(
        lines.iter().any(|l| l == "test-cache shadow: matched 2, passed 2, findings 0"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("::notice::test-cache: the store lookup failed for 1 of 3 keys")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.ends_with(
            "held back 3: 2 already trusted, 1 store lookup failed (curl failed: curl: (28) Operation timed out after 5002 milliseconds)"
        )),
        "{lines:?}"
    );
}

/// The S3 store's per-item answers: a block with no answer (status 0) or a 5xx gets one more try, alone; an item that still fails is an
/// error for that item; a call that fails whole is not tried again.
#[test]
fn the_s3_lookup_retries_a_failed_request_once_and_never_fails_the_others() {
    use super::s3::{Block, fetch_each};
    let block = |i: usize| -> Block { (format!("http://x/{i}"), std::path::PathBuf::from(format!("/o/{i}")), None, "GET") };
    let blocks: Vec<Block> = (0..5).map(block).collect();
    let name = |b: &Block| b.1.display().to_string();
    // Block 2 times out on the first try and answers on the second.
    let mut calls: Vec<usize> = Vec::new();
    let mut try_ = |bs: &[Block]| {
        calls.push(bs.len());
        let done = bs
            .iter()
            .map(|b| (if name(b) == "/o/2" && calls.len() == 1 { 0 } else { 404 }, name(b)))
            .collect();
        Ok((done, Some("curl failed: (28)".to_string())))
    };
    let got = fetch_each(&blocks, &mut try_);
    assert_eq!(calls, [5, 1], "one try for all, one more for the failed one alone");
    assert!(got.iter().all(|r| matches!(r, Ok(404))), "{got:?}");
    // Block 3 never answers: that item is an error with curl's words, the other four keep their statuses, and there is one retry only.
    let mut calls = 0;
    let mut try_ = |bs: &[Block]| {
        calls += 1;
        let done = bs.iter().map(|b| (if name(b) == "/o/3" { 0 } else { 200 }, name(b))).collect();
        Ok((done, Some("curl failed: (28)".to_string())))
    };
    let got = fetch_each(&blocks, &mut try_);
    assert_eq!(calls, 2);
    assert!(matches!(&got[3], Err(e) if e.0.contains("(28)")), "{got:?}");
    assert_eq!(got.iter().filter(|r| matches!(r, Ok(200))).count(), 4, "{got:?}");
    // A call that failed whole is every item's error and is not tried again.
    let mut calls = 0;
    let mut try_ = |_: &[Block]| {
        calls += 1;
        Err(StoreError("the store did not answer: timed out".into()))
    };
    let got = fetch_each(&blocks, &mut try_);
    assert_eq!(calls, 1);
    assert!(got.iter().all(|r| r.is_err()), "{got:?}");
}

/// A store whose lookups fail and whose writes succeed, counting the records it was given.
#[derive(Default)]
struct BlindStore {
    put: std::cell::Cell<usize>,
}
impl Store for BlindStore {
    fn get_many(&self, l: &[Lookup]) -> Vec<Result<Option<Record>, StoreError>> {
        l.iter().map(|_| Err(StoreError("read timed out".into()))).collect()
    }
    fn put_many(&self, r: &[Record]) -> Vec<Result<(), StoreError>> {
        self.put.set(self.put.get() + r.len());
        r.iter().map(|_| Ok(())).collect()
    }
    fn delete_many(&self, l: &[Lookup]) -> Vec<Result<Option<Record>, StoreError>> {
        l.iter().map(|_| Ok(None)).collect()
    }
}

#[test]
fn an_unreachable_store_makes_everything_run() {
    let class = RunnerClass::here();
    let (d, notice) = decide(&[cand("crates/a", "h"), cand("crates/b", "h")], &cfg(), &class, "", &Down, NOW, OK);
    assert!(d.iter().all(|x| matches!(x, Decision::Run(Why::Off(_)))));
    assert!(notice.unwrap().contains("refused"));
}

/// Decision 113 (user, 2026-11-27): paddock-dev's whole-repository tests (tree_*, graph_*, live_*) read the whole tree, which its node
/// key does not cover, so `docs/test-cache.toml` lists it in `no_test_cache` and it is never offered for reuse even when a record of
/// the same key exists. The settings are the tests' copy with that entry: the shipped file's list is not asserted (see [`CFG`]), only
/// that each of its crate entries names a real crate ([`the_shipped_file_parses_and_holds_its_invariants`]). No check compares the
/// list with the merge base (the removal guard ADR 0116 §3 names was never called and was deleted); a removal is the user's approval.
#[test]
fn a_never_cached_paddock_dev_is_not_offered_for_reuse_but_other_targets_still_are() {
    let (_d, s) = scratch();
    let class = RunnerClass::here();
    let dev = Candidate {
        target: Target::rust("tools/paddock-dev", "paddock-dev", "tools/paddock-dev"),
        node_hash: "h".into(),
        dirty: false,
        blind: Vec::new(),
        settings: String::new(),
    };
    let other = cand("crates/a", "h");
    s.put_many(&[rec(&dev, &class, NOW - 3600), rec(&other, &class, NOW - 3600)])
        .unwrap();
    let never_dev = Config::parse(&CFG.replace("no_test_cache = []", "no_test_cache = [\"crate:tools/paddock-dev\"]")).unwrap();
    let (d, _) = decide(&[dev.clone(), other], &never_dev, &class, "", &s, NOW, OK);
    assert_eq!(
        d[0],
        Decision::Run(Why::Never),
        "paddock-dev runs although a record of its key exists"
    );
    assert!(
        matches!(d[1], Decision::Reuse(_)),
        "the control: another target with a record is still reused"
    );
}

#[test]
fn never_cached_dirty_old_and_untrusted_records_run() {
    let (_d, s) = scratch();
    let class = RunnerClass::here();
    let a = cand("crates/a", "h");
    s.put_many(&[rec(&a, &class, NOW - 3600)]).unwrap();
    let mut c = cfg();
    c.no_test_cache = vec!["crate:crates/a".into()];
    assert_eq!(
        decide(std::slice::from_ref(&a), &c, &class, "", &s, NOW, OK).0[0],
        Decision::Run(Why::Never)
    );
    let mut dirty = a.clone();
    dirty.dirty = true;
    assert_eq!(decide(&[dirty], &cfg(), &class, "", &s, NOW, OK).0[0], Decision::Run(Why::Dirty));
    // 48 hours while the nightly is paused, no limit once it runs.
    let old = NOW + 49 * 3600;
    assert_eq!(
        decide(std::slice::from_ref(&a), &cfg(), &class, "", &s, old, OK).0[0],
        Decision::Run(Why::TooOld)
    );
    let mut running = cfg();
    running.nightly_paused = false;
    assert!(matches!(
        decide(std::slice::from_ref(&a), &running, &class, "", &s, old, OK).0[0],
        Decision::Reuse(_)
    ));
    let deny: &dyn Fn(&Record) -> Result<(), super::trust::Distrust> = &|_| Err("run 8635 is on a branch".into());
    assert!(matches!(
        decide(&[a], &cfg(), &class, "", &s, NOW, deny).0[0],
        Decision::Run(Why::Untrusted(_))
    ));
}

#[test]
fn a_corrupt_or_foreign_record_is_a_miss() {
    let (d, s) = scratch();
    let class = RunnerClass::here();
    let a = cand("crates/a", "h");
    let r = rec(&a, &class, NOW);
    s.put_many(std::slice::from_ref(&r)).unwrap();
    let file = std::fs::read_dir(d.path().join("tc")).unwrap().next().unwrap().unwrap().path();
    let mut f = vec![file];
    let mut json = None;
    while let Some(p) = f.pop() {
        if p.is_dir() {
            f.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
        } else {
            json = Some(p);
        }
    }
    let json = json.unwrap();
    std::fs::write(&json, "{not json").unwrap();
    assert_eq!(
        decide(std::slice::from_ref(&a), &cfg(), &class, "", &s, NOW, OK).0[0],
        Decision::Run(Why::Miss)
    );
    // A record of another key sitting under this key's name is refused by its own fields.
    let mut other = r.clone();
    other.key = "deadbeef".into();
    std::fs::write(&json, serde_json::to_string(&other.json()).unwrap()).unwrap();
    assert_eq!(decide(&[a], &cfg(), &class, "", &s, NOW, OK).0[0], Decision::Run(Why::Miss));
}

#[test]
fn eviction_removes_old_records_only() {
    let (_d, s) = scratch();
    let class = RunnerClass::here();
    let a = cand("crates/a", "h");
    s.put_many(&[rec(&a, &class, NOW)]).unwrap();
    let real_now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert_eq!(s.evict(real_now, super::store::EVICT_AFTER), 0);
    assert_eq!(s.evict(real_now + 31 * 24 * 3600, super::store::EVICT_AFTER), 1);
    assert_eq!(s.usage().1, 0);
}

#[test]
fn the_reused_line_names_target_key_and_run() {
    let l = rec(&cand("crates/a", "h"), &RunnerClass::of("windows", "x86_64"), NOW).line();
    assert!(l.starts_with("test-cache: reused target=rust:crates/a@Windows-X64 key="), "{l}");
    assert!(
        l.contains("from run 8635 job `crate (linux)` attempt 1 (commit 0ae8b4794, 12 tests, 2027-"),
        "{l}"
    );
}

#[test]
fn tags_releases_the_nightly_and_an_off_dispatch_read_nothing() {
    assert!(read_allowed(&env(&[("GITHUB_REF", "refs/heads/train/x")])).is_ok());
    for e in [
        vec![("GITHUB_REF", "refs/tags/v1.0.0")],
        vec![(
            "GITHUB_WORKFLOW_REF",
            "decryp7/paddock/.gitea/workflows/dyno-release.yml@refs/heads/main",
        )],
        vec![("GITHUB_WORKFLOW_REF", "decryp7/paddock/.gitea/workflows/tag.yml@refs/heads/main")],
        vec![(
            "GITHUB_WORKFLOW_REF",
            "decryp7/paddock/.gitea/workflows/nightly.yml@refs/heads/main",
        )],
        vec![("GITHUB_EVENT_NAME", "schedule")],
        vec![("PLAN_TEST_CACHE", "off")],
    ] {
        assert!(read_allowed(&env(&e)).is_err(), "{e:?}");
    }
}

#[test]
fn trust_follows_the_role_a_landing_run_is_trusted_like_main_and_a_trial_is_not() {
    use super::trust::Provenance;
    use crate::ci_runs::role::Role;
    let facts = |role| super::trust::RunFacts {
        git_ref: "refs/heads/ci/x".into(),
        role,
        jobs: vec![("crate (linux)".into(), JobOutcome::Passed)],
    };
    for (role, trusted) in [
        (Role::Landing, true),
        (Role::Main, true),
        (Role::Trial, false),
        (Role::Other, false),
        (Role::Scheduled, false),
    ] {
        let p = Provenance::new(move |_, _| Ok(Some(facts(role))));
        assert_eq!(p.check(&ci_rec("9001", "crate (linux)", 1)).is_ok(), trusted, "{role:?}");
    }
}

#[test]
fn only_main_and_landing_runs_write_in_ci_and_never_a_rerun() {
    let ci = |r: &'static str| vec![("GITHUB_ACTIONS", "true"), ("GITHUB_REF", r)];
    // A dispatch of a branch that declared a landing (`./dev land`) writes; the same branch without the declaration, and a trial, do not.
    let landing = |id: &'static str, r: &'static str| {
        let mut v = ci(r);
        v.extend([("GITHUB_EVENT_NAME", "workflow_dispatch"), ("PADDOCK_DISPATCH_ID", id)]);
        v
    };
    assert!(write_allowed(&env(&landing("0123456789abcdef.full.landing", "refs/heads/ci/x"))).is_ok());
    assert!(write_allowed(&env(&landing("0123456789abcdef.full", "refs/heads/ci/x"))).is_err());
    assert!(write_allowed(&env(&landing("0123456789abcdef.full.landing", "refs/heads/trial/ci/x"))).is_err());
    assert!(write_allowed(&env(&ci("refs/heads/main"))).is_ok());
    assert!(write_allowed(&env(&ci("refs/heads/train/2026-11-26-m"))).is_ok());
    assert!(
        write_allowed(&env(&ci("refs/heads/feat/x"))).is_err(),
        "a branch run reads, never writes"
    );
    let mut rerun = ci("refs/heads/main");
    rerun.push(("PLAN_SINCE_RUN", "8635"));
    assert!(write_allowed(&env(&rerun)).is_err());
    assert!(write_allowed(&env(&[])).is_ok(), "a local run writes its own store");
}

#[test]
fn the_s3_store_reads_its_keys_from_the_standard_sources_and_never_prints_them() {
    use super::s3::{BUCKET, S3Store};
    assert_eq!(BUCKET, "test-results-paddock");
    let d = tempfile::tempdir().unwrap();
    let env: HashMap<String, String> = [
        ("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE"),
        ("AWS_SECRET_ACCESS_KEY", "s3cr3t-value"),
        ("PADDOCK_SCCACHE_ENV_FILE", d.path().join("absent.env").to_str().unwrap()),
        ("PADDOCK_SCCACHE_S3_ENDPOINT", "10.0.0.9:15000"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let s = S3Store::from_env(&env, d.path().join("scratch")).unwrap();
    let shown = format!("{s:?}");
    assert_eq!(shown, "S3Store(http://10.0.0.9:15000/test-results-paddock)");
    assert!(!shown.contains("s3cr3t"));
    let mut none = env.clone();
    none.remove("AWS_SECRET_ACCESS_KEY");
    let e = S3Store::from_env(&none, d.path().join("x")).unwrap_err();
    assert!(e.contains("no S3 credentials") && !e.contains("AKIDEXAMPLE"), "{e}");
}

#[test]
fn an_s3_store_that_cannot_be_reached_fails_the_call_so_everything_runs() {
    use super::s3::S3Store;
    let d = tempfile::tempdir().unwrap();
    let env: HashMap<String, String> = [
        ("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE"),
        ("AWS_SECRET_ACCESS_KEY", "s3cr3t-value"),
        ("PADDOCK_SCCACHE_ENV_FILE", d.path().join("absent.env").to_str().unwrap()),
        // A black-hole port on the loopback: nothing listens (ER-33 fail-open control; no real service is touched, ER-14).
        ("PADDOCK_SCCACHE_S3_ENDPOINT", "127.0.0.1:9"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let s = S3Store::from_env(&env, d.path().join("scratch")).unwrap();
    let class = RunnerClass::here();
    let c = cand("crates/a", "h");
    let (dec, notice) = decide(&[c], &cfg(), &class, "", &s, NOW, OK);
    assert!(matches!(dec[0], Decision::Run(Why::Off(_))));
    let n = notice.expect("a notice names the cause");
    assert!(!n.contains("s3cr3t"), "{n}");
}

#[test]
fn the_exclusion_filter_names_the_reused_packages_only() {
    let (a, b) = (Target::rust("crates/a", "a", "crates"), Target::rust("crates/b", "b", "crates"));
    assert_eq!(exclude_filter(&[]), "");
    assert_eq!(exclude_filter(&[&a, &b]), "not (package(=a) | package(=b))");
}

/// One package, two binaries: the lib's test passes and an integration binary's test fails. The lib's binary is clean on its own, so
/// only the package-level check (`bad` in `judge`) keeps the package from being a pass.
#[test]
fn one_failing_binary_makes_its_whole_package_not_a_pass() {
    let log = [
        "    Starting 2 tests across 2 binaries",
        "        PASS [   0.010s] (1/2) pk t::ok",
        "        FAIL [   0.010s] (2/2) pk::it t::broken",
        "     Summary [   0.020s] 2 tests run: 1 passed, 1 failed, 0 skipped",
        "        FAIL [   0.010s] (2/2) pk::it t::broken",
    ]
    .join("\n");
    let j = judge(&log, &names(&["pk"]));
    assert!(
        matches!(j.outcome("pk"), TestOutcome::Failed { why } if why.contains("failed")),
        "{j:?}"
    );
}

/// A test that failed once and passed on its retry (`TRY 1 FAIL` then `PASS`) is a flake, which `ran_binaries` alone catches: the
/// binary is not clean, so the package is not a pass even where the package-level check is not reached.
#[test]
fn a_pass_on_retry_leaves_its_binary_unclean() {
    let log = [
        "    Starting 1 test across 1 binary",
        "  TRY 1 FAIL [   0.010s] (1/1) pk t::flaky",
        "  TRY 2 PASS [   0.010s] (1/1) pk t::flaky",
    ]
    .join("\n");
    let ran = crate::nextest_log::ran_binaries(&log);
    assert!(ran.clean.is_empty() && ran.not_clean.contains("pk"), "{ran:?}");
}

#[test]
fn the_nightly_deletes_the_cached_pass_of_a_target_that_fails_and_names_its_run() {
    let (_d, s) = scratch();
    let class = RunnerClass::here();
    let (a, b) = (cand("crates/a", "h1"), cand("crates/b", "h2"));
    s.put_many(&[rec(&a, &class, NOW), rec(&b, &class, NOW)]).unwrap();
    let ask = |c: &Candidate| Lookup {
        target: c.target.id.clone(),
        class: class.clone(),
        key: key_of(c, &cfg(), &class, ""),
    };
    let gone = invalidate(&s, &[ask(&a)]).unwrap();
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0].run, "8635");
    // Only `a` went; a second delete finds nothing, and `b` still reuses.
    assert!(invalidate(&s, &[ask(&a)]).unwrap().is_empty());
    let (d, _) = decide(&[a, b], &cfg(), &class, "", &s, NOW, OK);
    assert_eq!(d[0], Decision::Run(Why::Miss));
    assert!(matches!(d[1], Decision::Reuse(_)));
}

#[test]
fn the_nightly_is_recognised_by_its_event_or_its_workflow() {
    assert!(is_nightly(&env(&[("GITHUB_EVENT_NAME", "schedule")])));
    assert!(is_nightly(&env(&[(
        "GITHUB_WORKFLOW_REF",
        "decryp7/paddock/.gitea/workflows/nightly.yml@refs/heads/main"
    )])));
    assert!(!is_nightly(&env(&[("GITHUB_EVENT_NAME", "push")])));
}

/// A run's facts for the trust tests: its ref and its jobs (display name, ended success).
fn run_facts(git_ref: &str, jobs: &[(&str, bool)]) -> super::trust::RunFacts {
    super::trust::RunFacts {
        git_ref: git_ref.into(),
        role: crate::ci_runs::role::of_facts(git_ref, "workflow_dispatch", None),
        jobs: jobs
            .iter()
            .map(|(n, ok)| (n.to_string(), if *ok { JobOutcome::Passed } else { JobOutcome::Failed }))
            .collect(),
    }
}

/// A CI record of `job` in attempt `attempt` of `run`.
fn ci_rec(run: &str, job: &str, attempt: u64) -> Record {
    Record {
        run: run.into(),
        job: job.into(),
        attempt,
        ..rec(&cand("crates/a", "h"), &RunnerClass::here(), NOW)
    }
}

#[test]
fn a_record_counts_only_when_its_run_is_a_main_or_train_run_and_its_own_job_succeeded() {
    use super::trust::Provenance;
    let world = |id: u64, attempt: u64| match (id, attempt) {
        (8635, 1) => Ok(Some(run_facts("refs/heads/main", &[("crate (linux)", true)]))),
        (8636, 1) => Ok(Some(run_facts("refs/heads/train/x", &[("crate (linux)", true)]))),
        (8637, 1) => Ok(Some(run_facts("refs/heads/feat/branch", &[("crate (linux)", true)]))),
        (8638, 1) => Ok(Some(run_facts("refs/heads/main", &[("crate (linux)", false)]))),
        (8639, 1) => Err("503".to_string()),
        (8641, 1) => Ok(Some(super::trust::RunFacts {
            git_ref: "refs/heads/main".into(),
            role: crate::ci_runs::role::Role::Main,
            jobs: vec![("crate (linux)".into(), JobOutcome::Unfinished)],
        })),
        (8640, 1) => Ok(Some(run_facts(
            "refs/heads/main",
            &[("crate (linux)", true), ("crate (linux)", true)],
        ))),
        _ => Ok(None),
    };
    let calls = std::cell::Cell::new(0);
    let p = Provenance::new(|id, attempt| {
        calls.set(calls.get() + 1);
        world(id, attempt)
    });
    assert!(p.check(&ci_rec("8635", "crate (linux)", 1)).is_ok());
    assert!(p.check(&ci_rec("8635", "crate (linux)", 1)).is_ok());
    assert_eq!(calls.get(), 1, "one call per distinct run attempt");
    assert!(p.check(&ci_rec("8636", "crate (linux)", 1)).is_ok());
    assert!(
        p.check(&ci_rec("8637", "crate (linux)", 1))
            .unwrap_err()
            .reason()
            .contains("not main or a landing"),
        "a branch run"
    );
    assert!(
        p.check(&ci_rec("8638", "crate (linux)", 1))
            .unwrap_err()
            .reason()
            .contains("did not end success"),
        "a failed job"
    );
    // No answer is not a no: an unreadable run and a job still running are undecided, so their records are never replaced.
    let unread = p.check(&ci_rec("8639", "crate (linux)", 1)).unwrap_err();
    assert!(
        matches!(&unread, super::trust::Distrust::Unknown(w) if w.contains("could not be read")),
        "an unreadable run is undecided: {unread:?}"
    );
    let running = p.check(&ci_rec("8641", "crate (linux)", 1)).unwrap_err();
    assert!(
        matches!(&running, super::trust::Distrust::Unknown(w) if w.contains("has not finished")),
        "a job still running is undecided: {running:?}"
    );
    assert!(
        matches!(
            p.check(&ci_rec("8638", "crate (linux)", 1)),
            Err(super::trust::Distrust::Refused(_))
        ),
        "a failed job is a definite no"
    );
    let no_token = Provenance::new(|_, _| Err("no API token (PLAN_TOKEN or GITEA_TOKEN)".to_string()));
    assert!(matches!(
        no_token.check(&ci_rec("8635", "crate (linux)", 1)),
        Err(super::trust::Distrust::Unknown(_))
    ));
    assert!(
        p.check(&ci_rec("9999", "crate (linux)", 1))
            .unwrap_err()
            .reason()
            .contains("does not exist")
    );
    assert!(
        p.check(&ci_rec("8635", "crate (macos-latest)", 1))
            .unwrap_err()
            .reason()
            .contains("has no job"),
        "a job the run lacks"
    );
    assert!(
        p.check(&ci_rec("8635", "crate (linux)", 2))
            .unwrap_err()
            .reason()
            .contains("does not exist"),
        "an attempt the server does not have"
    );
    assert!(
        p.check(&ci_rec("8640", "crate (linux)", 1))
            .unwrap_err()
            .reason()
            .contains("several jobs"),
        "two jobs of one name are ambiguous, so untrusted"
    );
    assert!(
        p.check(&ci_rec("local-12", "", 0))
            .unwrap_err()
            .reason()
            .contains("not a CI run id"),
        "a local record in CI"
    );
}

#[test]
fn a_passing_jobs_records_are_trusted_in_a_run_where_another_job_is_red_and_a_failed_jobs_are_not() {
    use super::trust::Provenance;
    // Run 8800 ended red (the macOS leg failed), but the Linux leg of the same run passed.
    let p = Provenance::new(|_, _| {
        Ok(Some(run_facts(
            "refs/heads/train/x",
            &[
                ("crate (ubuntu-latest)", true),
                ("crate (macos-latest)", false),
                ("paddock-dev (windows-latest)", true),
            ],
        )))
    });
    assert!(
        p.check(&ci_rec("8800", "crate (ubuntu-latest)", 1)).is_ok(),
        "the passing job of a red run"
    );
    assert!(p.check(&ci_rec("8800", "paddock-dev (windows-latest)", 1)).is_ok());
    assert!(
        p.check(&ci_rec("8800", "crate (macos-latest)", 1))
            .unwrap_err()
            .reason()
            .contains("did not end success"),
        "the failed job's own records"
    );
}

#[test]
fn a_record_that_names_no_job_or_no_attempt_is_untrusted() {
    use super::trust::Provenance;
    let p = Provenance::new(|_, _| Ok(Some(run_facts("refs/heads/main", &[("crate (linux)", true)]))));
    assert!(
        p.check(&ci_rec("8635", "", 1)).unwrap_err().reason().contains("names no job"),
        "an unknown job counts as untrusted"
    );
    assert!(
        p.check(&ci_rec("8635", "crate (linux)", 0))
            .unwrap_err()
            .reason()
            .contains("names no job")
    );
}

#[test]
fn ci_uses_its_own_test_cache_key_before_the_machines_usual_source() {
    use super::s3::S3Store;
    let d = tempfile::tempdir().unwrap();
    let env: HashMap<String, String> = [
        ("PADDOCK_TEST_CACHE_KEY_ID", "CIKEY"),
        ("PADDOCK_TEST_CACHE_SECRET", "ci-secret"),
        ("PADDOCK_SCCACHE_S3_ENDPOINT", "192.0.2.10:15000"),
        ("PADDOCK_SCCACHE_ENV_FILE", d.path().join("absent.env").to_str().unwrap()),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    assert!(
        S3Store::from_env(&env, d.path().join("s")).is_ok(),
        "no AWS_* needed when CI's key is there"
    );
    let mut half = env.clone();
    half.remove("PADDOCK_TEST_CACHE_SECRET");
    let e = S3Store::from_env(&half, d.path().join("s")).unwrap_err();
    assert!(
        e.contains("PADDOCK_TEST_CACHE_KEY_ID") && !e.contains("CIKEY"),
        "half a key falls back, then says what is missing: {e}"
    );
}

#[test]
fn record_stores_a_package_only_when_all_its_tests_passed_first_time_in_a_whole_log() {
    let class = RunnerClass::here();
    let meta = RunMeta {
        run: "8700".into(),
        job: String::new(),
        attempt: 0,
        git_ref: "refs/heads/main".into(),
        commit: "c0ffee".into(),
        at: NOW,
        os_build: String::new(),
        launch_env: String::new(),
    };
    let mut dirty = cand("dirty", "h");
    dirty.dirty = true;
    let cands = [
        cand("good", "h"),
        cand("bad", "h"),
        cand("retried", "h"),
        cand("absent", "h"),
        dirty,
    ];
    let log = |extra: &[&str]| {
        let mut l = vec![
            "    Starting 6 tests across 5 binaries".to_string(),
            "        PASS [   0.010s] ( 1/6) good t::a".to_string(),
            "        PASS [   0.010s] ( 2/6) dirty t::a".to_string(),
            "  TRY 1 FAIL [   0.010s] ( 3/6) retried t::flaky".to_string(),
            "  TRY 2 PASS [   0.010s] ( 3/6) retried t::flaky".to_string(),
            "        PASS [   0.010s] ( 4/6) bad t::ok".to_string(),
            "        FAIL [   0.010s] ( 5/6) bad::it t::broken".to_string(),
            "     Summary [   0.050s] 6 tests run: 5 passed, 1 failed, 0 skipped".to_string(),
            "        FAIL [   0.010s] ( 5/6) bad::it t::broken".to_string(),
        ];
        l.extend(extra.iter().map(|s| s.to_string()));
        l.join("\n")
    };
    let got: Vec<String> = records_from_log(&log(&[]), &cands, &cfg(), &class, "", &meta)
        .into_iter()
        .map(|r| r.target)
        .collect();
    assert_eq!(
        got,
        vec!["rust:good"],
        "only the package whose tests all passed the first time: {got:?}"
    );
    // A log with no summary (the run was cut short) stores nothing at all, even for the package that passed.
    let cut: String = log(&[]).lines().filter(|l| !l.contains("Summary")).collect::<Vec<_>>().join("\n");
    assert!(records_from_log(&cut, &cands, &cfg(), &class, "", &meta).is_empty());
}

fn leg(os: &str, packages: &str, filter: &str) -> serde_json::Value {
    serde_json::json!({"os": os, "test_packages": packages, "test_filter": filter, "test_skip": ""})
}

fn reuse_plan() -> super::plan::ReusePlan {
    super::plan::ReusePlan::parse(
        r#"{"Linux-X64": {"": {"a": {"note": "rust:crates/a@Linux-X64 from run 8635", "env": "ea"},
                              "b": {"note": "rust:crates/b@Linux-X64 from run 8635", "env": "eb"}},
                          "test(/^ci_host::/)": {"c": {"note": "rust:crates/c@Linux-X64 from run 8635", "env": "ec"}}},
            "macOS-ARM64": {"": {"a": {"note": "rust:crates/a@macOS-ARM64 from run 8635", "env": "ea"}}}}"#,
    )
    .unwrap()
}

/// The launch environments of a leg's `test_cache_env` (a JSON object written as a string).
fn env_of(leg: &serde_json::Value) -> std::collections::BTreeMap<String, String> {
    serde_json::from_str(leg["test_cache_env"].as_str().unwrap()).unwrap()
}

#[test]
fn a_whole_workspace_leg_gets_the_launch_environments_of_its_records_and_keeps_its_filter_empty() {
    let applied = super::plan::apply(
        vec![leg("ubuntu-latest", "", ""), leg("windows-latest", "", "")],
        "paddock-dev",
        &reuse_plan(),
        true,
    );
    assert_eq!(
        env_of(&applied.legs[0]),
        std::collections::BTreeMap::from([("a".to_string(), "ea".to_string()), ("b".to_string(), "eb".to_string())])
    );
    assert_eq!(
        applied.legs[0]["test_filter"], "",
        "the declared filter is untouched: `whole` stays true"
    );
    assert!(
        applied.legs[1].get("test_cache_env").is_none(),
        "no record for Windows: nothing planned"
    );
    assert_eq!(applied.reused["paddock-dev@ubuntu-latest"].len(), 2);
    assert!(!applied.reused.contains_key("paddock-dev@windows-latest"));
}

#[test]
fn a_host_class_is_never_planned_even_when_the_plan_file_names_it() {
    // review P1-2: the macOS entry of the file is not read; only the classes whose tools the image pins are.
    let applied = super::plan::apply(vec![leg("macos-latest", "", "")], "paddock-dev", &reuse_plan(), true);
    assert_eq!(applied.legs[0], leg("macos-latest", "", ""));
    assert!(applied.reused.is_empty());
}

#[test]
fn a_package_list_leg_is_left_alone_because_it_cannot_add_a_package_back() {
    let list = super::plan::apply(vec![leg("ubuntu-latest", "a c", "")], "paddock-dev", &reuse_plan(), true);
    assert_eq!(list.legs[0], leg("ubuntu-latest", "a c", ""));
    assert!(list.reused.is_empty());
}

#[test]
fn a_filtered_leg_reuses_only_a_pass_of_its_own_filter() {
    let same = super::plan::apply(
        vec![leg("ubuntu-latest", "", "test(/^ci_host::/)")],
        "paddock-dev",
        &reuse_plan(),
        true,
    );
    assert_eq!(env_of(&same.legs[0]).keys().collect::<Vec<_>>(), ["c"]);
    assert_eq!(same.legs[0]["test_filter"], "test(/^ci_host::/)");
    // The spelling of the filter is not part of it.
    let spaced = super::plan::apply(
        vec![leg("ubuntu-latest", "", "  test(/^ci_host::/) ")],
        "paddock-dev",
        &reuse_plan(),
        true,
    );
    assert_eq!(env_of(&spaced.legs[0]).keys().collect::<Vec<_>>(), ["c"]);
    // Another filter finds no pass: the unfiltered pass of `a` does not stand in for a filtered run, nor the other way round.
    let other = super::plan::apply(
        vec![leg("ubuntu-latest", "", "test(/^other::/)")],
        "paddock-dev",
        &reuse_plan(),
        true,
    );
    assert_eq!(other.legs[0], leg("ubuntu-latest", "", "test(/^other::/)"));
    assert!(other.reused.is_empty());
    let whole = super::plan::apply(vec![leg("ubuntu-latest", "", "")], "paddock-dev", &reuse_plan(), true);
    assert!(
        !env_of(&whole.legs[0]).contains_key("c"),
        "the filtered pass of `c` is not a pass of the whole package"
    );
}

#[test]
fn the_coverage_run_and_a_leg_with_nothing_to_test_are_left_alone() {
    // The crate job's Linux leg runs no tests (the coverage job does, uncached, D4).
    let linux_crate = super::plan::apply(vec![leg("ubuntu-latest", "", "")], "crate", &reuse_plan(), false);
    assert!(linux_crate.reused.is_empty());
    let mut skip = leg("ubuntu-latest", "", "");
    skip["test_skip"] = serde_json::json!("true");
    assert!(super::plan::apply(vec![skip], "paddock-dev", &reuse_plan(), true).reused.is_empty());
}

#[test]
fn a_plan_file_that_is_not_a_class_package_note_map_is_refused() {
    for bad in [
        "[]",
        "{\"Linux-X64\": []}",
        "{\"Linux-X64\": {\"\": []}}",
        "{\"Linux-X64\": {\"\": {\"a\": \"a note, no environment\"}}}",
        "{\"Linux-X64\": {\"\": {\"a\": {\"note\": \"n\", \"env\": \"\"}}}}",
        "{\"Linux-X64\": {\"\": {\"a\": {\"note\": \"\", \"env\": \"e\"}}}}",
        "{\"Linux-X64\": {\"a\": \"note\"}}",
        "not json",
    ] {
        assert!(super::plan::ReusePlan::parse(bad).is_err(), "{bad}");
    }
    let p = reuse_plan();
    assert_eq!(super::plan::ReusePlan::parse(&p.json().to_string()).unwrap(), p);
}

/// Review P1-1, the leg side: a package is left out only when its record's tests were launched with the environment this launch has.
#[test]
fn a_leg_leaves_out_only_the_packages_recorded_under_its_own_launch_environment() {
    let reuse = std::collections::BTreeMap::from([("a".to_string(), "e1".to_string()), ("b".to_string(), "e2".to_string())]);
    assert_eq!(super::plan::kept(&reuse, "e1"), (vec!["a".to_string()], vec!["b".to_string()]));
    assert_eq!(
        super::plan::kept(&reuse, "e3").0,
        Vec::<String>::new(),
        "another environment keeps nothing"
    );
    assert_eq!(
        super::plan::kept(&reuse, "").0,
        Vec::<String>::new(),
        "no launch environment keeps nothing (ER-33)"
    );
    let none = std::collections::BTreeMap::new();
    assert_eq!(super::plan::kept(&none, "e1"), (vec![], vec![]));
}

mod launch_env {
    use super::super::launch_env::{digest_of, is_per_run};

    fn vars(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter().map(|(k, x)| (k.to_string(), x.to_string())).collect()
    }

    #[test]
    fn a_header_env_a_job_env_and_an_exported_variable_each_move_the_digest() {
        let base = vars(&[("CARGO_TERM_COLOR", "always"), ("PADDOCK_CI_KIT", "")]);
        let d = digest_of(&base);
        assert_eq!(d, digest_of(&base), "stable");
        // The header's `env:` (PADDOCK_CI_KIT), a job's `env:` (CARGO_TERM_COLOR) and a GITHUB_ENV export (RUSTUP_TOOLCHAIN) all arrive as
        // variables of the launching process: a changed or added one is another digest.
        for (what, v) in [
            ("a job env changed", vars(&[("CARGO_TERM_COLOR", "never"), ("PADDOCK_CI_KIT", "")])),
            (
                "a variable exported to GITHUB_ENV",
                vars(&[("CARGO_TERM_COLOR", "always"), ("RUSTUP_TOOLCHAIN", "1.100.0")]),
            ),
            (
                "a variable of the image",
                vars(&[("CARGO_TERM_COLOR", "always"), ("RUST_BACKTRACE", "1")]),
            ),
        ] {
            assert_ne!(digest_of(&v), d, "{what}");
        }
        // Order is not a difference.
        assert_eq!(
            digest_of(&vars(&[("B", "2"), ("A", "1")])),
            digest_of(&vars(&[("A", "1"), ("B", "2")]))
        );
    }

    #[test]
    fn the_process_digest_is_the_digest_of_the_process_variables() {
        let vars: Vec<(String, String)> = crate::process_env::vars().collect();
        assert_eq!(super::super::launch_env::of_process(), digest_of(&vars));
        assert_ne!(
            super::super::launch_env::of_process(),
            digest_of(&[]),
            "a process has an environment"
        );
    }

    #[test]
    fn the_variables_that_differ_in_every_run_are_not_in_the_digest() {
        let d = digest_of(&vars(&[("A", "1")]));
        for name in [
            "GITHUB_RUN_ID",
            "GITHUB_SHA",
            "GITHUB_RUN_ATTEMPT",
            "RUNNER_TEMP",
            "TMPDIR",
            "PADDOCK_DISPATCH_ID",
            "PADDOCK_JOB_ABORTED",
            "PADDOCK_DEV_CI_PACKAGES",
            "PADDOCK_CI_SLOT",
            "BUILD_INPUTS_TOKEN",
            "PADDOCK_TEST_CACHE_SECRET",
            "INPUT_ROOT",
        ] {
            assert!(is_per_run(name), "{name} is declared per run");
            assert_eq!(
                digest_of(&vars(&[("A", "1"), (name, "other")])),
                d,
                "{name} does not move the digest"
            );
        }
        // Positive control: a name that is not declared does move it.
        assert!(!is_per_run("RUSTFLAGS"));
        assert_ne!(digest_of(&vars(&[("A", "1"), ("RUSTFLAGS", "-D warnings")])), d);
    }
}

#[test]
fn a_matched_target_that_ran_and_failed_is_a_soundness_finding_and_a_missing_one_is_not() {
    let (a, b, c) = (cand("a", "h"), cand("b", "h"), cand("c", "h"));
    let log = [
        "    Starting 3 tests across 3 binaries",
        "        PASS [   0.010s] ( 1/3) a t::ok",
        "        FAIL [   0.010s] ( 2/3) b t::broken",
        "        PASS [   0.010s] ( 3/3) other t::ok",
        "     Summary [   0.050s] 3 tests run: 2 passed, 1 failed, 0 skipped",
        "        FAIL [   0.010s] ( 2/3) b t::broken",
    ]
    .join("\n");
    let judged = judge(&log, &names(&["a", "b", "c"]));
    let s = shadow_outcome(&[&a, &b, &c], &judged);
    assert_eq!((s.matched, s.passed, s.findings.clone()), (2, 1, vec!["rust:b".to_string()]));
    assert_eq!(s.line(), "test-cache shadow: matched 2, passed 1, findings 1");
    // A log that is not whole proves nothing: no match counted, no finding.
    let cut = judge("garbage", &names(&["a"]));
    assert_eq!(shadow_outcome(&[&a], &cut), Shadow::default());
}

#[test]
fn a_filtered_local_run_reports_matched_targets_it_never_ran_as_not_seen_never_as_findings() {
    // Train x's member gate: `test-cache run --filter 'package(=a)'` over a workspace whose other targets b and c matched local records.
    // Only a ran; b was outside the filter (not seen) and must not be a finding. d ran and failed without a record: not stored.
    let (a, b, c, d) = (cand("a", "h"), cand("b", "h"), cand("c", "h"), cand("d", "h"));
    let log = [
        "    Starting 2 tests across 2 binaries",
        "        PASS [   0.010s] ( 1/2) a t::ok",
        "        FAIL [   0.010s] ( 2/2) d t::broken",
        "     Summary [   0.050s] 2 tests run: 1 passed, 1 failed, 0 skipped",
        "        FAIL [   0.010s] ( 2/2) d t::broken",
    ]
    .join("\n");
    let judged = judge(&log, &names(&["a", "b", "c", "d"]));
    let out = super::run_outcome(&[&a, &b, &c, &d], &[&a, &b, &c], &judged);
    assert_eq!(
        out.shadow,
        shadow_outcome(&[&a, &b, &c], &judged),
        "one rule for the local run and the CI record step"
    );
    assert!(
        out.shadow.findings.is_empty(),
        "a target outside the filter is not a finding: {:?}",
        out.shadow.findings
    );
    assert_eq!((out.shadow.matched, out.shadow.passed), (1, 1));
    assert_eq!(out.not_seen, 2, "b and c are not seen");
    assert_eq!(out.not_stored.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec!["rust:d"]);
    // A matched target that ran and failed is still the finding.
    let red = super::run_outcome(&[&a, &d], &[&a, &d], &judged);
    assert_eq!(red.shadow.findings, vec!["rust:d".to_string()]);
    assert!(red.not_stored.is_empty() && red.not_seen == 0);
}

/// User decision 106: one outcome type, matched by every reader. A log where `a` passed, `b` failed and `c` is not in it gives each
/// reader each case, and not seen is never read as failed.
#[test]
fn every_reader_of_the_test_outcome_handles_passed_failed_and_not_seen() {
    let (a, b, c) = (cand("a", "h"), cand("b", "h"), cand("c", "h"));
    let log = [
        "    Starting 2 tests across 2 binaries",
        "        PASS [   0.010s] ( 1/2) a t::ok",
        "        FAIL [   0.010s] ( 2/2) b t::broken",
        "     Summary [   0.050s] 2 tests run: 1 passed, 1 failed, 0 skipped",
        "        FAIL [   0.010s] ( 2/2) b t::broken",
    ]
    .join("\n");
    let asked = names(&["a", "b", "c"]);
    let judged = judge(&log, &asked);
    assert!(matches!(judged.outcome("a"), TestOutcome::Passed { tests: 1 }));
    assert!(matches!(judged.outcome("b"), TestOutcome::Failed { .. }));
    assert!(matches!(judged.outcome("c"), TestOutcome::NotSeen { .. }));
    assert!(matches!(judged.outcome("never-asked"), TestOutcome::NotSeen { .. }));
    // The shadow summary: passed counts, failed is a finding, not seen is neither.
    let s = shadow_outcome(&[&a, &b, &c], &judged);
    assert_eq!((s.matched, s.passed, s.findings), (2, 1, vec!["rust:b".to_string()]));
    // The run finding: failed without a record is not stored, not seen is counted apart.
    let out = super::run_outcome(&[&a, &b, &c], &[&a], &judged);
    assert_eq!(out.not_stored.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec!["rust:b"]);
    assert_eq!((out.not_seen, out.shadow.findings.len()), (1, 0));
    // The record: only the pass is stored.
    let meta = RunMeta {
        run: "1".into(),
        job: String::new(),
        attempt: 0,
        git_ref: "refs/heads/main".into(),
        commit: "c0ffee".into(),
        at: NOW,
        os_build: String::new(),
        launch_env: String::new(),
    };
    let recs = records_from_log(&log, &[a, b, c], &cfg(), &RunnerClass::here(), "", &meta);
    assert_eq!(recs.iter().map(|r| r.target.as_str()).collect::<Vec<_>>(), vec!["rust:a"]);
}

#[test]
fn the_shadow_lines_of_several_jobs_sum_and_no_line_is_not_measured() {
    let logs = vec![
        "2026-11-26T00:00:00Z test-cache shadow: matched 3, passed 3, findings 0".to_string(),
        "noise\n2026-11-26T00:00:01Z test-cache shadow: matched 2, passed 1, findings 1\n".to_string(),
        "no such line here".to_string(),
    ];
    let (n, sum) = read_shadow(&logs).unwrap().unwrap();
    assert_eq!((n, sum.matched, sum.passed, sum.findings.len()), (2, 5, 4, 1));
    assert!(read_shadow(&["nothing".to_string()]).unwrap().is_none());
}

/// Decision 268 (ER-33): a shadow line whose counts cannot be read is not measured and names the line; it is never left out of the sums
/// (a left-out line hides its findings, and the switch reads the sums).
#[test]
fn a_shadow_line_with_counts_that_cannot_be_read_is_not_measured_and_named() {
    let logs = vec![
        "test-cache shadow: matched 3, passed 3, findings 0".to_string(),
        "test-cache shadow: matched 2, passed x, findings 1".to_string(),
    ];
    let why = read_shadow(&logs).unwrap_err();
    assert!(why.contains("matched 2, passed x, findings 1"), "{why}");
}

#[test]
fn a_run_is_added_to_the_green_runs_once_and_the_file_still_parses() {
    let one = with_green_run(&cfg_text(), 9001).unwrap();
    assert_eq!(Config::parse(&one).unwrap().switch.green_runs, vec![9001]);
    assert_eq!(Config::parse(&one).unwrap().mode(), Mode::Shadow);
    assert_eq!(with_green_run(&one, 9001).unwrap(), one, "the same run twice changes nothing");
    let two = with_green_run(&one, 9002).unwrap();
    assert_eq!(
        Config::parse(&two).unwrap().mode(),
        Mode::On,
        "two distinct clean runs switch it on"
    );
    assert!(two.contains("# The switch (ER-41)"), "the comments stay");
    assert!(with_green_run("epoch = 1\n", 1).is_err(), "a text that does not parse is an error");
}

fn s3_with(endpoint: &str, ssl: Option<&str>) -> super::s3::S3Store {
    let d = tempfile::tempdir().unwrap();
    let mut env: HashMap<String, String> = [
        ("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE"),
        ("AWS_SECRET_ACCESS_KEY", "s3cr3t-value"),
        ("PADDOCK_SCCACHE_ENV_FILE", d.path().join("absent.env").to_str().unwrap()),
        ("PADDOCK_SCCACHE_S3_ENDPOINT", endpoint),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    if let Some(v) = ssl {
        env.insert("PADDOCK_SCCACHE_S3_SSL".into(), v.into());
    }
    super::s3::S3Store::from_env(&env, d.path().join("scratch")).unwrap()
}

#[test]
fn the_endpoint_forms_of_the_repository_variable_all_make_one_address() {
    // CI's exact form (run 9135 log: `PADDOCK_SCCACHE_S3_ENDPOINT: http://192.0.2.10:15000`) was turned into `http://http://...`.
    let shown = |e: &str, ssl| format!("{:?}", s3_with(e, ssl));
    assert_eq!(
        shown("http://192.0.2.10:15000", None),
        "S3Store(http://192.0.2.10:15000/test-results-paddock)"
    );
    assert_eq!(
        shown("192.0.2.10:15000", None),
        "S3Store(http://192.0.2.10:15000/test-results-paddock)",
        "the bare host:port of a local setup"
    );
    assert_eq!(
        shown("http://192.0.2.10:15000/", None),
        "S3Store(http://192.0.2.10:15000/test-results-paddock)",
        "a trailing slash"
    );
    assert_eq!(
        shown("https://store.lan:9000", None),
        "S3Store(https://store.lan:9000/test-results-paddock)"
    );
    assert_eq!(
        shown("192.0.2.10:15000", Some("true")),
        "S3Store(https://192.0.2.10:15000/test-results-paddock)",
        "the SSL switch of the compile cache"
    );
    // The same reading as the compile cache's (one definition, ER-22): what it refuses, the store refuses too.
    let d = tempfile::tempdir().unwrap();
    let bad = |e: &str| {
        let env: HashMap<String, String> = [
            ("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE"),
            ("AWS_SECRET_ACCESS_KEY", "s3cr3t-value"),
            ("PADDOCK_SCCACHE_ENV_FILE", d.path().join("absent.env").to_str().unwrap()),
            ("PADDOCK_SCCACHE_S3_ENDPOINT", e),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        super::s3::S3Store::from_env(&env, d.path().join("s")).unwrap_err()
    };
    assert!(bad("http://user:pw@host:1").contains("no user or password") && !bad("http://user:pw@host:1").contains("pw@"));
    assert!(bad("http://host:1/path").contains("no path"));
    assert!(
        bad("http://http://host:1").contains("no path"),
        "a doubled scheme is refused, never sent"
    );
}

#[test]
fn a_redirect_is_never_followed_and_is_named_with_its_target() {
    let e = super::s3::parse_done("308|http://192.0.2.10:15000/test-results-paddock/v1/x|/tmp/body-0\n")
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("308") && e.contains("a redirect to http://192.0.2.10:15000/test-results-paddock/v1/x") && e.contains("not followed"),
        "{e}"
    );
    let none = super::s3::parse_done("301||/tmp/b\n").unwrap_err().to_string();
    assert!(none.contains("an address it did not give"), "{none}");
    // A normal answer and a miss still parse.
    assert_eq!(
        super::s3::parse_done("200||/tmp/a\n404||/tmp/b\n").unwrap(),
        vec![(200, "/tmp/a".to_string()), (404, "/tmp/b".to_string())]
    );
    assert!(super::s3::parse_done("garbage").is_err());
    // The whole call fails on a redirect, so the caller runs everything (fail open), whichever transfer it was.
    assert!(super::s3::parse_done("200||/tmp/a\n308|http://x/|/tmp/b\n").is_err());
}

#[test]
fn a_target_with_a_read_the_graph_cannot_resolve_is_never_reused_and_says_why() {
    let (_d, s) = scratch();
    let class = RunnerClass::here();
    let mut a = cand("crates/a", "h");
    // A valid, trusted record exists under the key: only the blind read stands between it and a reuse (ER-33).
    s.put_many(&[rec(&a, &class, NOW - 3600)]).unwrap();
    assert!(matches!(
        decide(std::slice::from_ref(&a), &cfg(), &class, "", &s, NOW, OK).0[0],
        Decision::Reuse(_)
    ));
    a.blind = vec!["crates/a/tests/it.rs: `.ancestors()` walks up from a path".into()];
    let d = decide(std::slice::from_ref(&a), &cfg(), &class, "", &s, NOW, OK).0.remove(0);
    let Decision::Run(Why::Blind(w)) = &d else { panic!("{d:?}") };
    assert!(
        w.contains("crates/a/tests/it.rs") && w.contains("ancestors"),
        "the reason names the site: {w}"
    );
    assert!(d_text(&d).contains("cannot be resolved"), "{}", d_text(&d));
    // The log still records its pass: recording continues, only reading is refused.
    let meta = RunMeta {
        run: "1".into(),
        job: String::new(),
        attempt: 0,
        git_ref: String::new(),
        commit: String::new(),
        at: NOW,
        os_build: String::new(),
        launch_env: String::new(),
    };
    a.target.package = "nxflaky".into();
    assert_eq!(
        records_from_log(&clean_log(), std::slice::from_ref(&a), &cfg(), &class, "", &meta).len(),
        1
    );
}

fn d_text(d: &Decision) -> String {
    match d {
        Decision::Run(w) => w.text(),
        Decision::Reuse(_) => String::new(),
    }
}

#[test]
fn a_filtered_host_leg_records_under_its_filter_and_an_identical_one_reuses_but_another_filter_does_not() {
    let (_d, s) = scratch();
    let class = RunnerClass::of("macos", "aarch64");
    let a = cand("a", "h");
    let filter = "test(/^ci_host::/)";
    let log = [
        "    Starting 1 test across 1 binary",
        "        PASS [   0.010s] ( 1/1) a ci_host::t",
        "     Summary [   0.010s] 1 test run: 1 passed, 0 skipped",
    ]
    .join("\n");
    let meta = RunMeta {
        run: "8900".into(),
        job: "crate (macos-latest)".into(),
        attempt: 1,
        git_ref: "refs/heads/main".into(),
        commit: "c0ffee".into(),
        at: NOW,
        os_build: String::new(),
        launch_env: String::new(),
    };
    let put = records_from_log(&log, std::slice::from_ref(&a), &cfg(), &class, filter, &meta);
    assert_eq!(put.len(), 1, "a filtered leg records the package it ran");
    assert_eq!(
        (put[0].filter.as_str(), put[0].job.as_str(), put[0].attempt),
        (filter, "crate (macos-latest)", 1)
    );
    s.put_many(&put).unwrap();
    let ask = |f: &str| decide(std::slice::from_ref(&a), &cfg(), &class, f, &s, NOW, OK).0.remove(0);
    assert!(matches!(ask(filter), Decision::Reuse(_)), "a later identical leg reuses");
    assert!(
        matches!(ask("  test(/^ci_host::/)\n"), Decision::Reuse(_)),
        "spelling is not part of the filter"
    );
    assert_eq!(
        ask("test(/^other::/)"),
        Decision::Run(Why::Miss),
        "a different filter does not reuse"
    );
    assert_eq!(
        ask(""),
        Decision::Run(Why::Miss),
        "a filtered pass is not a pass of the whole package"
    );
    // And the other way round: a whole-package record is not read by a filtered leg.
    let whole = records_from_log(&log, std::slice::from_ref(&a), &cfg(), &class, "", &meta);
    let (_d2, s2) = scratch();
    s2.put_many(&whole).unwrap();
    assert_eq!(
        decide(std::slice::from_ref(&a), &cfg(), &class, filter, &s2, NOW, OK).0[0],
        Decision::Run(Why::Miss)
    );
}

#[test]
fn a_record_of_the_schema_before_the_filter_key_is_refused() {
    let class = RunnerClass::here();
    let a = cand("crates/a", "h");
    let mut old = rec(&a, &class, NOW).json();
    old["schema"] = serde_json::json!(1);
    assert!(Record::parse(&old.to_string(), &rec(&a, &class, NOW).key, &a.target.id, &class).is_none());
}

#[test]
fn the_record_steps_carry_their_jobs_name_and_the_leg_filter_as_the_workflow_names_them() {
    // The reader finds a record's job by the display name the writer passes, so the step's copy of the name must be the job's own.
    let text = include_str!("../../../../.gitea/workflows/ci.yml");
    let docs = yaml_rust2::YamlLoader::load_from_str(text).unwrap();
    for job in ["crate", "paddock-dev"] {
        let j = &docs[0]["jobs"][job];
        let name = j["name"].as_str().unwrap_or_else(|| panic!("job {job} has no name"));
        let step = j["steps"]
            .as_vec()
            .unwrap()
            .iter()
            .find(|s| s["name"].as_str() == Some("Record test results (test cache)"))
            .unwrap_or_else(|| panic!("job {job} has no record step"));
        assert_eq!(step["env"]["PADDOCK_JOB_NAME"].as_str(), Some(name), "{job}: the step's job name");
        assert_eq!(
            step["env"]["PADDOCK_RUN_ATTEMPT"].as_str(),
            Some("${{ github.run_attempt }}"),
            "{job}"
        );
        assert_eq!(step["env"]["LEG_FILTER"].as_str(), Some("${{ matrix.test_filter }}"), "{job}");
        assert!(
            !step["if"].as_str().unwrap_or("").contains("test_filter"),
            "{job}: a filtered leg records too (its filter is in the key)"
        );
        assert!(
            step["run"].as_str().unwrap_or("").contains("--filter \"$LEG_FILTER\""),
            "{job}: the record is keyed by the filter"
        );
    }
}

/// ER-33, run 9265: the store check before the record step. Without a store, or with one that does not answer, it ends not measured and
/// says so on an `::error::` line with the cause (never a pass, never silent).
#[test]
fn the_selfcheck_says_not_measured_when_the_store_does_not_answer() {
    use paddock_cli::Exit;
    let none = super::cmd::selfcheck(None).unwrap();
    assert_eq!(none.exit, Exit::NotMeasured);
    assert!(
        none.text.contains("::error::") && none.text.contains("not measured"),
        "{}",
        none.text
    );

    let d = tempfile::tempdir().unwrap();
    let env: HashMap<String, String> = [
        ("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE"),
        ("AWS_SECRET_ACCESS_KEY", "s3cr3t-value"),
        ("PADDOCK_SCCACHE_ENV_FILE", d.path().join("absent.env").to_str().unwrap()),
        // A black-hole port on the loopback: nothing listens (ER-14, no real service is touched).
        ("PADDOCK_SCCACHE_S3_ENDPOINT", "127.0.0.1:9"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let s = super::s3::S3Store::from_env(&env, d.path().join("scratch")).unwrap();
    let down = super::cmd::selfcheck(Some(&s)).unwrap();
    assert_eq!(down.exit, Exit::NotMeasured);
    assert!(down.text.contains("not measured") && !down.text.contains("s3cr3t"), "{}", down.text);
    let typed = super::held::or_not_held("selfcheck", &|_| None, Ok(down)).unwrap();
    assert_eq!(typed.exit, Exit::Ok, "a store that does not answer is `not held`, never a red step");
    assert!(!typed.text.contains("s3cr3t"), "{}", typed.text);
}

/// The workflow carries the store check on every leg of the crate job, right before the record step, with the record step's secrets and no
/// ref or OS condition of its own: the Windows leg's round trip is what run 9265 lacked. The job model (`paddock_ci_config::jobs`) says the
/// crate job's legs are the planner's, so every leg of every OS runs this one list of steps.
#[test]
fn the_crate_job_checks_the_store_on_every_os_before_it_records() {
    let text = include_str!("../../../../.gitea/workflows/ci.yml");
    let docs = yaml_rust2::YamlLoader::load_from_str(text).unwrap();
    let j = &docs[0]["jobs"]["crate"];
    let steps = j["steps"].as_vec().unwrap();
    let at = |name: &str| {
        steps
            .iter()
            .position(|s| s["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("no step {name}"))
    };
    let (check, record) = (at("Test cache store check"), at("Record test results (test cache)"));
    assert_eq!(check + 1, record, "the check is the step right before the record step");
    let c = &steps[check];
    assert!(
        c["continue-on-error"].is_badvalue(),
        "no `continue-on-error` (user decision 287): the tool ends exit 0 with the typed `held=false` outcome"
    );
    assert!(c["run"].as_str().unwrap_or("").contains("ci test-cache selfcheck --shared"));
    let cond = c["if"].as_str().unwrap_or("");
    assert!(
        !cond.contains("github.ref ==") && !cond.contains("refs/heads/train"),
        "every ref: {cond}"
    );
    assert!(
        !cond.contains("== 'Windows'") && !cond.contains("== 'macOS'"),
        "no OS is left out: {cond}"
    );
    for k in [
        "PADDOCK_TEST_CACHE_KEY_ID",
        "PADDOCK_TEST_CACHE_SECRET",
        "PADDOCK_SCCACHE_S3_ENDPOINT",
    ] {
        assert_eq!(
            c["env"][k].as_str(),
            steps[record]["env"][k].as_str(),
            "{k}: the same store as the record step"
        );
    }
    let named = paddock_ci_config::jobs::named_jobs(text).unwrap();
    let crate_job = named.iter().find(|n| n.id == "crate").expect("the job model knows the crate job");
    assert!(
        matches!(crate_job.legs, paddock_ci_config::jobs::Legs::Planned(_)),
        "the crate job's legs come from the planner, one step list for every OS"
    );
}

/// `ci test-cache run` end to end with a stand-in nextest, environment and trust check and a scratch store: the wiring of
/// `cmd::run_with` (the lookup that guards the write rule, the outcome that sorts the targets, the notices), not only the helpers it
/// calls (review of train x: the helpers were tested, `run` was not).
mod run_wiring {
    use super::super::cmd::{TestCacheArgs, Trust, run_with};
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Wrap {
        #[command(flatten)]
        args: TestCacheArgs,
    }

    fn real_now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    /// The text of one `run` over `cands` on `store` under `env` (a stand-in), where nextest printed `log`.
    fn go(cands: &[Candidate], store: &dyn Store, env: &[(&str, &str)], log: &str) -> String {
        let root = tempfile::tempdir().unwrap();
        let args = Wrap::try_parse_from(["x", "run"]).unwrap().args;
        let env = |k: &str| env.iter().find(|(n, _)| *n == k).map(|(_, v)| (*v).to_string());
        let trust: Trust = Box::new(|_| Ok(()));
        let nextest = |_: &[String], _: bool, _: bool| Ok((log.to_string(), true));
        let class = RunnerClass::here();
        run_with(&args, root.path(), &cfg(), cands, store, &class, &env, &trust, &nextest)
            .unwrap()
            .text
    }

    const TAG: &[(&str, &str)] = &[("GITHUB_REF", "refs/tags/v1")];

    /// Reads off (a tag run) must not hide that the store is also down; with reads on, the one notice names the cause once.
    #[test]
    fn a_run_that_may_not_read_still_says_the_store_is_down() {
        let a = cand("nxflaky", "h");
        let off = go(std::slice::from_ref(&a), &Down, TAG, &clean_log());
        assert!(off.contains("reuse is off for this run: a tag run"), "{off}");
        assert!(
            off.contains("could not be read either: the store lookup failed for 1 of 1 keys: connection refused"),
            "{off}"
        );
        let on = go(std::slice::from_ref(&a), &Down, &[], &clean_log());
        assert!(on.contains("the store lookup failed for 1 of 1 keys: connection refused"), "{on}");
        assert!(!on.contains("either"), "one cause, said once: {on}");
    }

    /// A log that cannot be read whole judges nothing: it is "not measured" with the reason, never "outside its filter".
    #[test]
    fn an_unreadable_log_is_not_measured_with_its_reason_not_outside_the_filter() {
        let (_d, s) = scratch();
        let a = cand("nxflaky", "h");
        let text = go(std::slice::from_ref(&a), &s, &[], "garbage");
        assert!(
            text.contains("not measured: the run's output could not be read whole (no nextest run in the output)"),
            "{text}"
        );
        assert!(!text.contains("outside its filter"), "{text}");
        // Control: a whole log with no test of the target keeps the filter wording.
        let b = cand("b", "h");
        let text = go(&[a, b], &s, &[], &clean_log());
        assert!(text.contains("outside its filter"), "{text}");
        assert!(!text.contains("not measured: the run's output"), "{text}");
    }

    /// The outcome sorts the targets: a matched target the output never saw is not a finding, one that ran and failed is.
    #[test]
    fn the_run_sorts_matched_targets_by_the_outcome_not_by_the_lookup_alone() {
        let (_d, s) = scratch();
        let class = RunnerClass::here();
        let (a, b) = (cand("nxflaky", "h"), cand("b", "h"));
        s.put_many(&[rec(&b, &class, real_now())]).unwrap();
        let text = go(&[a.clone(), b.clone()], &s, &[], &clean_log());
        assert!(!text.contains("soundness finding"), "b matched and was never seen: {text}");
        let failed = [
            "        FAIL [   0.010s] ( 1/1) b t::broken",
            "     Summary [   0.050s] 1 tests run: 0 passed, 1 failed, 0 skipped",
        ];
        let log = format!("    Starting 1 tests across 1 binaries\n{}\n{}", failed[0], failed[1]);
        let text = go(&[a, b], &s, &[], &log);
        assert!(text.contains("soundness finding: rust:b"), "{text}");
    }

    /// ER-33, build decision 255: a package with a test that recorded itself not measured (`paddock_testkit::not_measured`) ran, but a
    /// pass is not what it measured: no pass is stored for it, and the run says so. Another package of the same run is stored as before.
    /// Call site (rule 106): `cmd::run_with`, the `unmeasured.holds_back` arm before the `put.push`; a mutant that drops it goes red here.
    #[test]
    fn a_package_with_a_recorded_not_measured_test_gets_no_pass_record() {
        let (_d, s) = scratch();
        let (a, b) = (cand("nxflaky", "h"), cand("b", "h"));
        let both = [
            "    Starting 2 tests across 2 binaries",
            "        PASS [   0.061s] (1/2) nxflaky t::passes",
            "        PASS [   0.061s] (2/2) b t::ok",
            "     Summary [   0.061s] 2 tests run: 2 passed, 0 skipped",
        ]
        .join("\n");
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("nm.jsonl");
        let record = paddock_env::not_measured::Record {
            test: "t::passes".into(),
            package: "nxflaky".into(),
            reason: "no browser".into(),
            next: "install it".into(),
        };
        paddock_env::not_measured::append(&file, &record).unwrap();
        let var = paddock_env::not_measured::VAR;
        let text = go(&[a.clone(), b.clone()], &s, &[(var, file.to_str().unwrap())], &both);
        assert!(text.contains("not measured: 1 tests (nxflaky t::passes)"), "{text}");
        assert!(text.contains("not stored target=rust:nxflaky (not measured"), "{text}");
        assert!(text.contains("stored 1 pass(es)"), "only b is stored: {text}");
        // The control: the same run with no file asked for stores both.
        let (_d2, s2) = scratch();
        let text = go(&[a.clone(), b.clone()], &s2, &[], &both);
        assert!(text.contains("stored 2 pass(es)"), "{text}");
        // A record of no known package, or a file that cannot be read, holds every target back.
        let (_d3, s3) = scratch();
        let unknown = d.path().join("unknown.jsonl");
        paddock_env::not_measured::append(
            &unknown,
            &paddock_env::not_measured::Record {
                package: String::new(),
                ..record
            },
        )
        .unwrap();
        let text = go(&[a.clone(), b.clone()], &s3, &[(var, unknown.to_str().unwrap())], &both);
        assert!(text.contains("stored 0 pass(es)"), "{text}");
        let (_d4, s4) = scratch();
        let text = go(&[a, b], &s4, &[(var, d.path().to_str().unwrap())], &both);
        assert!(text.contains("cannot be read") && text.contains("stored 0 pass(es)"), "{text}");
    }

    /// The write rule reads the lookup, not the reads-off decisions: a run that may not read still replaces a record that was too old,
    /// and never a trusted one.
    #[test]
    fn the_write_rule_follows_the_lookup_even_when_reads_are_off() {
        let (_d, s) = scratch();
        let class = RunnerClass::here();
        let (a, b) = (cand("nxflaky", "h"), cand("b", "h"));
        s.put_many(&[rec(&b, &class, real_now())]).unwrap();
        let both = [
            "    Starting 2 tests across 2 binaries",
            "        PASS [   0.061s] (1/2) nxflaky t::passes",
            "        PASS [   0.061s] (2/2) b t::ok",
            "     Summary [   0.061s] 2 tests run: 2 passed, 0 skipped",
        ]
        .join("\n");
        let text = go(&[a.clone(), b.clone()], &s, TAG, &both);
        // nxflaky had no record (replaceable), b's is trusted (held back): one stored, one held.
        assert!(text.contains("stored 1 pass(es); held back 1: 1 already trusted"), "{text}");
        let _ = a;
    }
}

#[test]
fn a_crate_that_depends_on_a_blind_crate_is_blind_through_it_and_an_independent_one_is_not() {
    use paddock_repo_graph::model::nodes::{Edge, EdgeKind, Model, ModelNode, NodeKind};
    // a -> b -> c, and d alone: only c reads something the graph cannot resolve.
    let mut m = Model::new();
    for d in ["a", "b", "c", "d"] {
        m.add_node(ModelNode::new(
            format!("crate:crates/{d}"),
            NodeKind::Project,
            &[&format!("crates/{d}/")],
        ));
    }
    m.add_edge(Edge::new("crate:crates/a", "crate:crates/b", EdgeKind::Depends));
    m.add_edge(Edge::new("crate:crates/b", "crate:crates/c", EdgeKind::Depends));
    let own = std::collections::BTreeMap::from([("crates/c".to_string(), vec!["crates/c/src/x.rs: `.ancestors()`".to_string()])]);
    let got = super::spread_blind(&m, &own);
    assert_eq!(got["crates/c"], own["crates/c"], "its own reasons stay as they were");
    for dependent in ["crates/a", "crates/b"] {
        assert_eq!(got[dependent], vec!["blind through crates/c".to_string()], "{dependent}");
    }
    assert!(
        !got.contains_key("crates/d"),
        "control: a crate that depends on nothing blind stays cacheable"
    );
    // And the reason a run prints for the dependent names the dependency.
    let (_d, s) = scratch();
    let class = RunnerClass::here();
    let mut a = cand("crates/a", "h");
    s.put_many(&[rec(&a, &class, NOW - 3600)]).unwrap();
    a.blind = got["crates/a"].clone();
    let d = decide(std::slice::from_ref(&a), &cfg(), &class, "", &s, NOW, OK).0.remove(0);
    assert!(d_text(&d).contains("blind through crates/c"), "{}", d_text(&d));
}

/// A write that times out for the record of one target (RustFS on a slow disk, user decision 136; run 9350: one PUT of the leg timed out
/// and the leg stored 0 records). `bad` fails `fail_times` times, then answers.
struct OnePutTimesOut {
    inner: FsStore,
    bad: String,
    fail_times: std::cell::Cell<usize>,
}
impl Store for OnePutTimesOut {
    fn get_many(&self, l: &[Lookup]) -> Vec<Result<Option<Record>, StoreError>> {
        self.inner.get_many(l)
    }
    fn put_many(&self, r: &[Record]) -> Vec<Result<(), StoreError>> {
        let mut out = self
            .inner
            .put_many(&r.iter().filter(|x| x.target != self.bad).cloned().collect::<Vec<_>>())
            .into_iter();
        r.iter()
            .map(|x| {
                if x.target != self.bad {
                    return out.next().unwrap();
                }
                if self.fail_times.get() > 0 {
                    self.fail_times.set(self.fail_times.get() - 1);
                    return Err(StoreError(
                        "curl failed: curl: (28) Operation timed out after 5015 milliseconds".into(),
                    ));
                }
                self.inner.put_many(std::slice::from_ref(x)).remove(0)
            })
            .collect()
    }
    fn delete_many(&self, l: &[Lookup]) -> Vec<Result<Option<Record>, StoreError>> {
        self.inner.delete_many(l)
    }
}

fn pass_log(names: &[&str]) -> String {
    let n = names.len();
    let mut l = vec![format!("    Starting {n} tests across {n} binaries")];
    l.extend(
        names
            .iter()
            .enumerate()
            .map(|(i, p)| format!("        PASS [   0.010s] ({}/{n}) {p} t::ok", i + 1)),
    );
    l.push(format!("     Summary [   0.050s] {n} tests run: {n} passed, 0 failed, 0 skipped"));
    l.join("\n")
}

fn run_meta() -> RunMeta {
    RunMeta {
        run: "1".into(),
        job: "j".into(),
        attempt: 1,
        git_ref: "refs/heads/train/x".into(),
        commit: "c".into(),
        at: NOW,
        os_build: String::new(),
        launch_env: String::new(),
    }
}

/// ADR 0116 §5 as amended 2026-11-28, for writes: one PUT that times out loses that record only; the other N-1 are stored and the
/// warning names the one and its cause (run 9350 stored 0 of the leg's records).
#[test]
fn a_write_that_times_out_for_one_record_loses_that_record_only() {
    let (_d, s) = scratch();
    let class = RunnerClass::here();
    let cands: Vec<Candidate> = ["a", "b", "c", "d"].iter().map(|n| cand(n, "h")).collect();
    let store = OnePutTimesOut {
        inner: s,
        bad: "rust:b".into(),
        fail_times: std::cell::Cell::new(usize::MAX),
    };
    let (lines, stored) = super::cmd::record_with(
        &pass_log(&["a", "b", "c", "d"]),
        &cands,
        &cfg(),
        &class,
        "",
        &run_meta(),
        &store,
        OK,
    );
    assert_eq!(stored, 3, "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("::warning::test-cache: 1 of 4 records not stored: 1 x curl failed: curl: (28)")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("test-cache: recorded 3 packages of 4 candidates")),
        "{lines:?}"
    );
    let look = |c: &Candidate| Lookup {
        target: c.target.id.clone(),
        class: class.clone(),
        key: super::key_of(c, &cfg(), &class, ""),
    };
    let got = store.inner.get_many(&cands.iter().map(look).collect::<Vec<_>>());
    let found: Vec<bool> = got.iter().map(|r| r.as_ref().unwrap().is_some()).collect();
    assert_eq!(found, [true, false, true, true]);
}

/// The S3 store's write: a PUT with no answer gets one more try, alone; if that answers, all N are stored; if it never answers, only that
/// record is lost with curl's words, and a refusal (403) is that record's too.
#[test]
fn the_s3_write_retries_a_timed_out_put_once_and_loses_only_the_record_that_still_fails() {
    use super::s3::{Block, S3Store};
    let d = tempfile::tempdir().unwrap();
    let env: HashMap<String, String> = [
        ("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE"),
        ("AWS_SECRET_ACCESS_KEY", "s3cr3t-value"),
        ("PADDOCK_SCCACHE_ENV_FILE", d.path().join("absent.env").to_str().unwrap()),
        ("PADDOCK_SCCACHE_S3_ENDPOINT", "127.0.0.1:9"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let s3 = S3Store::from_env(&env, d.path().join("scratch")).unwrap();
    let class = RunnerClass::here();
    let recs: Vec<Record> = ["a", "b", "c", "d"].iter().map(|n| rec(&cand(n, "h"), &class, NOW)).collect();
    let bad = recs[1].target.clone();
    let slug = bad.replace(':', "_");
    let is_bad = |b: &Block| b.0.contains(&slug);
    // The retry answers: one try for four, one more for the timed-out one alone, all four stored.
    let mut calls: Vec<usize> = Vec::new();
    let got = s3.put_with(
        &recs,
        &mut |bs: &[Block]| {
            calls.push(bs.len());
            let first = calls.len() == 1;
            Ok((
                bs.iter()
                    .map(|b| (if is_bad(b) && first { 0 } else { 200 }, b.1.display().to_string()))
                    .collect(),
                Some("curl failed: curl: (28) Operation timed out after 5015 milliseconds".to_string()),
            ))
        },
        &[std::time::Duration::ZERO],
        &|_| {},
    );
    assert_eq!(calls, [4, 1]);
    assert!(got.iter().all(|r| r.is_ok()), "{got:?}");
    // It never answers: three are stored, the fourth is lost with its cause, after one retry only.
    let mut calls = 0;
    let got = s3.put_with(
        &recs,
        &mut |bs: &[Block]| {
            calls += 1;
            Ok((
                bs.iter()
                    .map(|b| (if is_bad(b) { 0 } else { 200 }, b.1.display().to_string()))
                    .collect(),
                Some("curl failed: curl: (28) Operation timed out after 5015 milliseconds".to_string()),
            ))
        },
        &[std::time::Duration::ZERO],
        &|_| {},
    );
    assert_eq!(calls, 2);
    assert_eq!(got.iter().filter(|r| r.is_ok()).count(), 3, "{got:?}");
    assert!(matches!(&got[1], Err(e) if e.0.contains("(28)")), "{got:?}");
    // A refusal is that record's error and is not retried.
    let mut calls = 0;
    let got = s3.put_with(
        &recs,
        &mut |bs: &[Block]| {
            calls += 1;
            Ok((
                bs.iter()
                    .map(|b| (if is_bad(b) { 403 } else { 200 }, b.1.display().to_string()))
                    .collect(),
                None,
            ))
        },
        &[std::time::Duration::ZERO],
        &|_| {},
    );
    assert_eq!(calls, 1);
    assert!(matches!(&got[1], Err(e) if e.0.contains("403")), "{got:?}");
    assert_eq!(got.iter().filter(|r| r.is_ok()).count(), 3);
}

/// ER-12: the write limit is raised with its measured cause (run 9350, the constant's doc); reads keep their own. A GET block carries the
/// read limit and a PUT or DELETE block the write limit, so a lookup the run waits on still fails open at once.
#[test]
fn a_write_request_has_the_write_limit_and_a_read_request_keeps_the_read_limit() {
    use super::s3::{REQUEST_SECS, S3Store, WRITE_REQUEST_SECS};
    const { assert!(WRITE_REQUEST_SECS > REQUEST_SECS) };
    let d = tempfile::tempdir().unwrap();
    let env: HashMap<String, String> = [
        ("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE"),
        ("AWS_SECRET_ACCESS_KEY", "s3cr3t-value"),
        ("PADDOCK_SCCACHE_ENV_FILE", d.path().join("absent.env").to_str().unwrap()),
        ("PADDOCK_SCCACHE_S3_ENDPOINT", "127.0.0.1:9"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let s3 = S3Store::from_env(&env, d.path().join("scratch")).unwrap();
    let p = |n: &str| d.path().join(n);
    let cfg_of = |m: &'static str| s3.config(&[("http://x/a".to_string(), p("o"), None, m)]);
    assert!(cfg_of("GET").contains(&format!("max-time = {REQUEST_SECS}\n")));
    for m in ["PUT", "DELETE"] {
        assert!(cfg_of(m).contains(&format!("max-time = {WRITE_REQUEST_SECS}\n")), "{m}");
    }
}

/// The probe's pure parts: curl's per-transfer line, the percentiles, the one line per scenario and the key's percent-encoding.
#[test]
fn the_probe_reads_curls_lines_and_prints_one_line_per_scenario() {
    use super::probe::{Req, encode_key, line, parse_timed, percentiles};
    let got = parse_timed("200||/s/a|0.512|0\n000||/s/b|5.015|28\n503||/s/c|1.2|0\n").unwrap();
    assert_eq!(
        got[1].1,
        Req {
            code: 0,
            ms: 5015,
            exit: 28
        }
    );
    assert!(parse_timed("garbage").is_err());
    assert_eq!(percentiles(&[10, 20, 30, 40, 50, 60, 70, 80, 90, 100]), (50, 90, 100));
    assert_eq!(percentiles(&[]), (0, 0, 0));
    let reqs: Vec<Req> = got.into_iter().map(|(_, r)| r).collect();
    let l = line("4 put x3", &reqs, "; parallel 4");
    assert!(
        l.starts_with("probe 4 put x3: n=3 p50 1200 ms, p90 5015 ms, max 5015 ms; status 0 x1, 200 x1, 503 x1; curl exit 0 x2, 28 x1;"),
        "{l}"
    );
    assert!(l.contains("over 5 s: 1, over 30 s: 0; parallel 4"), "{l}");
    assert_eq!(
        encode_key("v2/selfcheck/t/esc ape\\back.json"),
        "v2/selfcheck/t/esc%20ape%5Cback.json"
    );
}

/// RustFS answers 503 (SlowDown) to PUTs in flight together: a write that got 503 is tried again after a wait, up to the schedule's three
/// retries and only for the requests that still failed; a record that answers on the way is stored and one that never does is lost with the 503.
#[test]
fn the_s3_write_backs_off_and_retries_a_503_and_loses_only_the_record_that_never_answers() {
    use super::s3::{Block, S3Store, WRITE_RETRY_WAITS};
    let d = tempfile::tempdir().unwrap();
    let env: HashMap<String, String> = [
        ("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE"),
        ("AWS_SECRET_ACCESS_KEY", "s3cr3t-value"),
        ("PADDOCK_SCCACHE_ENV_FILE", d.path().join("absent.env").to_str().unwrap()),
        ("PADDOCK_SCCACHE_S3_ENDPOINT", "127.0.0.1:9"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let s3 = S3Store::from_env(&env, d.path().join("scratch")).unwrap();
    let class = RunnerClass::here();
    let recs: Vec<Record> = ["a", "b", "c"].iter().map(|n| rec(&cand(n, "h"), &class, NOW)).collect();
    let slug = |i: usize| recs[i].target.replace(':', "_");
    // b answers 503 on the first two tries, then 200; c never answers anything but 503.
    let (mut round, mut sizes) = (0, Vec::new());
    let waits = std::cell::RefCell::new(Vec::new());
    let got = s3.put_with(
        &recs,
        &mut |bs: &[Block]| {
            round += 1;
            sizes.push(bs.len());
            Ok((
                bs.iter()
                    .map(|b| {
                        let code = if b.0.contains(&slug(2)) || (b.0.contains(&slug(1)) && round <= 2) {
                            503
                        } else {
                            200
                        };
                        (code, b.1.display().to_string())
                    })
                    .collect(),
                None,
            ))
        },
        &WRITE_RETRY_WAITS,
        &|w| waits.borrow_mut().push(w),
    );
    assert_eq!(
        sizes,
        [3, 2, 2, 1],
        "all three, then b and c, then b (answers) and c again, then c alone"
    );
    assert_eq!(*waits.borrow(), WRITE_RETRY_WAITS, "a growing wait before each retry");
    assert!(got[0].is_ok() && got[1].is_ok(), "{got:?}");
    assert!(matches!(&got[2], Err(e) if e.0.contains("503")), "{got:?}");
}

/// User decision 287: none of the five test-cache steps of ci.yml has `continue-on-error`; each has an id, and a step named
/// `Test cache not held (...)` in the same job reads that id's `held` output, so the run shows a cache that was not held.
#[test]
fn the_test_cache_steps_have_no_continue_on_error_and_each_has_its_not_held_step() {
    let text = include_str!("../../../../.gitea/workflows/ci.yml");
    let docs = yaml_rust2::YamlLoader::load_from_str(text).unwrap();
    // (job, step, id)
    let sites = [
        ("plan", "Test cache plan", "cache_plan"),
        ("paddock-dev", "Record test results (test cache)", "cache_record"),
        ("crate", "Test cache store check", "cache_check"),
        ("crate", "Record test results (test cache)", "cache_record"),
    ];
    let lookup_job = docs[0]["jobs"].as_hash().unwrap().iter().find(|(_, j)| {
        j["steps"].as_vec().is_some_and(|s| {
            s.iter()
                .any(|st| st["name"].as_str() == Some("Test cache lookup (the plan job's own)"))
        })
    });
    let lookup_job = lookup_job.expect("the lookup step").0.as_str().unwrap().to_string();
    let mut all: Vec<(String, &str, &str)> = sites.iter().map(|(j, s, i)| (j.to_string(), *s, *i)).collect();
    all.push((lookup_job, "Test cache lookup (the plan job's own)", "cache_lookup"));
    for (job, name, id) in all {
        let steps = docs[0]["jobs"][job.as_str()]["steps"]
            .as_vec()
            .unwrap_or_else(|| panic!("job {job}"));
        let step = steps
            .iter()
            .find(|s| s["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("{job}: no step {name}"));
        assert!(step["continue-on-error"].is_badvalue(), "{job}/{name}: no continue-on-error");
        assert_eq!(step["id"].as_str(), Some(id), "{job}/{name}: its id");
        let held = format!("steps.{id}.outputs.held == 'false'");
        let shown = steps.iter().any(|s| {
            s["name"].as_str().is_some_and(|n| n.starts_with(super::held::SENTINEL_STEP))
                && s["if"].as_str().is_some_and(|c| c.contains(&held) && c.contains("!cancelled()"))
        });
        assert!(shown, "{job}/{name}: a `{}` step reads {held}", super::held::SENTINEL_STEP);
    }
}

/// The switch of the real `docs/test-cache.toml` is the one the recorded runs say (decision 736 B2): two distinct recorded green counting
/// landing runs are on, fewer are shadow, and clearing the list is a rollback this test allows (it asserts the rule, not the state). Trains
/// no longer exist, so a list that only a train run could fill would never switch.
#[test]
fn the_repository_switch_follows_its_recorded_runs_and_can_be_rolled_back() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let real = Config::read(&root).expect("docs/test-cache.toml reads");
    let distinct = real.switch.green_runs.iter().collect::<std::collections::BTreeSet<_>>().len();
    assert_eq!(
        real.mode() == Mode::On,
        distinct >= super::config::GREEN_RUNS_TO_SWITCH,
        "green_runs of docs/test-cache.toml: {:?}",
        real.switch.green_runs
    );
    let text = std::fs::read_to_string(root.join(crate::registers::TEST_CACHE)).unwrap();
    let with = |runs: &str| {
        let list = format!(
            "green_runs = [{}]",
            real.switch.green_runs.iter().map(u64::to_string).collect::<Vec<_>>().join(", ")
        );
        assert!(text.contains(&list), "the file spells its list as `{list}`");
        Config::parse(&text.replace(&list, &format!("green_runs = [{runs}]")))
            .unwrap()
            .mode()
    };
    assert_eq!(with("11340"), Mode::Shadow, "one run is not enough");
    assert_eq!(with(""), Mode::Shadow, "an emptied list is the rollback");
    assert_eq!(with("11340, 11379"), Mode::On, "two runs switch it on");
}

/// ER-41 "no finding in between", one rule (review P2-4 to P3-8): every run of the window is fully read, or the whole window is not measured.
#[test]
fn every_run_of_the_window_is_fully_read_or_the_window_is_not_measured() {
    use super::{RecordJob, WindowRun};
    let shadow = |n: usize| Shadow {
        matched: 3,
        passed: 3 - n,
        findings: (0..n).map(|i| format!("finding {i}")).collect(),
    };
    let job = |name: &str, passed: bool, line: Option<Shadow>| RecordJob {
        name: name.to_string(),
        passed,
        shadow: line,
    };
    let run = |id: u64, finished: bool, attempt: u64| WindowRun { id, finished, attempt };
    // (what, the run, the jobs its record steps gave, the answer)
    type Answer = Result<Vec<u64>, &'static str>;
    let cases: Vec<(&str, WindowRun, Vec<RecordJob>, Answer)> = vec![
        (
            "a clean run",
            run(1, true, 1),
            vec![job("crate", true, Some(shadow(0)))],
            Ok(vec![]),
        ),
        (
            "a red run that shows a finding",
            run(2, true, 1),
            vec![job("crate", false, Some(shadow(1)))],
            Ok(vec![2]),
        ),
        (
            "a red run without a finding",
            run(3, true, 1),
            vec![job("crate", false, Some(shadow(0)))],
            Ok(vec![]),
        ),
        (
            "a passed job the plan left without a line",
            run(4, true, 1),
            vec![job("crate", true, None)],
            Ok(vec![]),
        ),
        (
            "a run with no record step at all (another workflow)",
            run(5, true, 1),
            vec![],
            Ok(vec![]),
        ),
        (
            "an unfinished run",
            run(6, false, 1),
            vec![job("crate", true, Some(shadow(0)))],
            Err("has not finished"),
        ),
        ("a rerun", run(7, true, 2), vec![job("crate", true, Some(shadow(0)))], Err("rerun")),
        (
            "a failed job that printed no line",
            run(8, true, 1),
            vec![job("crate", false, None)],
            Err("printed no"),
        ),
        (
            "a cancelled job that printed no line",
            run(9, true, 1),
            vec![job("crate", false, None)],
            Err("printed no"),
        ),
        (
            "a clean job beside a failed one with no line",
            run(10, true, 1),
            vec![job("a", true, Some(shadow(0))), job("b", false, None)],
            Err("printed no"),
        ),
    ];
    for (what, r, jobs, want) in cases {
        let mut read = |_: u64| -> Result<Vec<RecordJob>, String> { Ok(jobs.clone()) };
        let got = super::findings_between(&[r], &mut read);
        match want {
            Ok(ids) => assert_eq!(got, Ok(ids), "{what}"),
            Err(words) => assert!(got.as_ref().is_err_and(|e| e.contains(words)), "{what}: {got:?}"),
        }
    }
    // One unreadable run makes the whole window not measured, whatever the others say; the unfinished one after a finding is still an error.
    let mut read = |id: u64| -> Result<Vec<RecordJob>, String> {
        if id == 12 {
            Err("no log".into())
        } else {
            Ok(vec![job("crate", true, Some(shadow(1)))])
        }
    };
    assert!(super::findings_between(&[run(11, true, 1), run(12, true, 1)], &mut read).is_err());
    assert_eq!(
        super::findings_between(&[run(11, true, 1), run(13, true, 1)], &mut read),
        Ok(vec![11, 13])
    );
}

/// The CI settings are in the key (ADR 0116 §2, review P1): the same node hash under another job text, another action file, another kit
/// script or another tool pin is another key, so a changed workflow never reuses a pass made under the old one; a job of another project
/// does not move it (no needless misses), and settings that cannot be read are an error the caller turns into a blind target.
mod ci_settings {
    use super::super::settings::digest_of;
    use std::collections::BTreeMap;

    const CI: &str = "name: ci\njobs:\n  plan:\n    steps:\n      - run: plan\n  crate:\n    steps:\n      - uses: ./.gitea/actions/setup-rust\n      - run: cargo nextest run --profile ci\n  ui:\n    steps:\n      - run: npm test\n";

    fn tree(over: &[(&str, &str)]) -> BTreeMap<String, String> {
        let mut m: BTreeMap<String, String> = [
            (".gitea/workflows/ci.yml", CI),
            (
                ".gitea/actions/setup-rust/action.yml",
                "runs:\n  steps:\n    - run: bash ${{ github.action_path }}/../../../conformance/ci/kit.sh\n",
            ),
            ("conformance/ci/kit.sh", "echo kit\n"),
            ("rust-toolchain.toml", "channel = \"1.100.0\"\n"),
            (".nvmrc", "24\n"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        for (k, v) in over {
            m.insert(k.to_string(), v.to_string());
        }
        m
    }

    fn digest(m: &BTreeMap<String, String>, ws: &str) -> Result<String, String> {
        let files: Vec<String> = m.keys().cloned().collect();
        digest_of(ws, &files, &|f| m.get(f).cloned())
    }

    /// Review P1-1: the workflow header's `env:` reaches every job, so a change there is another key.
    #[test]
    fn a_change_of_the_workflow_headers_env_is_another_digest() {
        let with = |v: &str| CI.replace("name: ci\n", &format!("name: ci\nenv:\n  PADDOCK_X: {v}\n"));
        let a = digest(&tree(&[(".gitea/workflows/ci.yml", &with("1"))]), "crates").unwrap();
        let b = digest(&tree(&[(".gitea/workflows/ci.yml", &with("2"))]), "crates").unwrap();
        assert_ne!(a, b, "the header is in the key");
        assert_ne!(
            a,
            digest(&tree(&[]), "crates").unwrap(),
            "a header with an env differs from one without"
        );
    }

    /// Review P3-9: a tracked settings file that cannot be read is an error (the target is blind), never a setting left out of the key.
    #[test]
    fn a_pin_file_or_an_apps_workflow_that_cannot_be_read_is_an_error() {
        for gone in ["rust-toolchain.toml", ".nvmrc"] {
            let mut m = tree(&[]);
            m.remove(gone);
            let files: Vec<String> = m.keys().cloned().chain([gone.to_string()]).collect();
            let got = digest_of("crates", &files, &|f| m.get(f).cloned());
            assert!(got.is_err_and(|e| e.contains(gone)), "{gone}");
        }
        let ci = CI.replace("  ui:", "  app:\n    steps:\n      - run: app\n  ui:");
        let m = tree(&[(".gitea/workflows/ci.yml", &ci)]);
        let files: Vec<String> = m.keys().cloned().collect();
        let got = digest_of("apps/debrief", &files, &|f| m.get(f).cloned());
        assert!(
            got.is_err_and(|e| e.contains("debrief.yml")),
            "an app whose own workflow is missing"
        );
    }

    #[test]
    fn a_change_to_what_a_jobs_tests_run_under_is_another_digest() {
        let base = digest(&tree(&[]), "crates").unwrap();
        assert_eq!(base, digest(&tree(&[]), "crates").unwrap(), "the digest is stable");
        for (what, over) in [
            (
                "the job's own text",
                (
                    ".gitea/workflows/ci.yml",
                    &CI.replace("--profile ci", "--profile ci --retries 3") as &str,
                ),
            ),
            (
                "an action the job runs",
                (".gitea/actions/setup-rust/action.yml", "runs:\n  steps:\n    - run: echo other\n"),
            ),
            ("the CI kit", ("conformance/ci/kit.sh", "echo other kit\n")),
            ("the Rust pin", ("rust-toolchain.toml", "channel = \"1.101.0\"\n")),
            ("the Node pin", (".nvmrc", "26\n")),
        ] {
            assert_ne!(digest(&tree(&[over]), "crates").unwrap(), base, "{what} is in the key");
        }
        // A job of another project (ui) and the plan job do not move the digest of the crates tests.
        let ui = CI.replace("npm test", "npm run other");
        let plan = CI.replace("run: plan", "run: plan again");
        assert_eq!(digest(&tree(&[(".gitea/workflows/ci.yml", &ui)]), "crates").unwrap(), base);
        assert_eq!(digest(&tree(&[(".gitea/workflows/ci.yml", &plan)]), "crates").unwrap(), base);
        // Positive control (the table is read, not ignored): with a `paddock-dev` job in the file, the same edit of the ui job leaves that
        // project's digest alone, and an edit of its own job moves it. Without such a job the project is not keyable at all.
        assert!(
            digest(&tree(&[]), "tools/paddock-dev").is_err(),
            "no paddock-dev job in this ci.yml: not keyable"
        );
        let with_dev = CI.replace("  ui:", "  paddock-dev:\n    steps:\n      - run: cargo nextest run\n  ui:");
        let dev = digest(&tree(&[(".gitea/workflows/ci.yml", &with_dev)]), "tools/paddock-dev").unwrap();
        let ui_edit = with_dev.replace("npm test", "npm run other");
        assert_eq!(
            digest(&tree(&[(".gitea/workflows/ci.yml", &ui_edit)]), "tools/paddock-dev").unwrap(),
            dev
        );
        let own_edit = with_dev.replace("cargo nextest run\n", "cargo nextest run --retries 3\n");
        assert_ne!(
            digest(&tree(&[(".gitea/workflows/ci.yml", &own_edit)]), "tools/paddock-dev").unwrap(),
            dev
        );
    }

    #[test]
    fn settings_that_cannot_be_read_are_an_error_never_an_empty_key_part() {
        let mut m = tree(&[]);
        m.remove(".gitea/workflows/ci.yml");
        assert!(digest(&m, "crates").is_err(), "no ci.yml");
        let anchors = tree(&[(".gitea/workflows/ci.yml", &format!("{CI}\nx: &a 1\ny: *a\n"))]);
        assert!(digest(&anchors, "crates").is_err(), "a workflow that cannot be split into jobs");
        let mut gone = tree(&[]);
        gone.remove(".gitea/actions/setup-rust/action.yml");
        assert!(
            digest(&gone, "crates").unwrap_err().contains("setup-rust"),
            "an action with no files"
        );
        assert!(digest(&tree(&[]), "somewhere/else").is_err(), "an unknown workspace");
    }

    #[test]
    fn the_key_carries_the_settings() {
        use super::*;
        let class = RunnerClass::of("linux", "x86_64");
        let t = Target::rust("crates/a", "a", "crates");
        let k = |settings: &str| {
            key(
                &t,
                "h",
                &KeyParts {
                    epoch: 1,
                    class: &class,
                    profile: "ci",
                    filter: "",
                    settings,
                },
            )
        };
        assert_ne!(k("s1"), k("s2"), "another settings digest is another key");
        assert_eq!(k("s1"), k("s1"));
    }
}

/// Review P1-2: the host classes are never reused, and only the class whose tools the image pins is. No half-check of the OS build.
#[test]
fn a_host_class_is_never_reused() {
    use super::trust::reusable_class_check;
    let linux = RunnerClass::of("linux", "x86_64");
    let (_d, s) = scratch();
    let c = cand("crates/a", "h");
    for (class, reused) in [
        (RunnerClass::of("linux", "x86_64"), true),
        (RunnerClass::of("macos", "aarch64"), false),
        (RunnerClass::of("windows", "x86_64"), false),
    ] {
        let mut stored = rec(&c, &class, NOW - 60);
        stored.launch_env = "e".into();
        s.put_many(&[stored.clone()]).unwrap();
        assert_eq!(reusable_class_check(&stored).is_ok(), reused, "{}", class.0);
        let (d, _) = decide(std::slice::from_ref(&c), &cfg(), &class, "", &s, NOW, &|r: &Record| {
            reusable_class_check(r)
        });
        assert_eq!(matches!(d[0], Decision::Reuse(_)), reused, "{}", class.0);
        if !reused {
            assert!(
                matches!(&d[0], Decision::Run(Why::Untrusted(w)) if w.contains("never reused")),
                "{}",
                class.0
            );
        }
    }
    let _ = linux;
}

/// Review P1-1, the reader side: a record counts only under the environment it was launched with, and a record or a reader with none counts for nothing.
#[test]
fn a_record_launched_under_another_environment_is_not_reused() {
    use super::trust::{Distrust, launch_env_check};
    let class = RunnerClass::of("linux", "x86_64");
    let mut r = rec(&cand("crates/a", "h"), &class, NOW);
    r.launch_env = "e1".into();
    assert_eq!(launch_env_check(&r, "e1"), Ok(()));
    assert!(matches!(launch_env_check(&r, "e2"), Err(Distrust::Refused(_))));
    let says_not_recorded = |got: Result<(), Distrust>| matches!(got, Err(Distrust::Refused(w)) if w.contains("not recorded"));
    assert!(says_not_recorded(launch_env_check(&r, "")), "the reader has none");
    r.launch_env = String::new();
    assert!(says_not_recorded(launch_env_check(&r, "e1")), "the record has none");
    assert!(says_not_recorded(launch_env_check(&r, "")), "neither has one: still not a match");
}

/// The record carries the launch environment the step handed it, through the one place that makes records.
#[test]
fn a_record_carries_the_launch_environment_of_its_run() {
    let class = RunnerClass::of("linux", "x86_64");
    let cands = vec![cand("crates/a", "h")];
    let mut meta = RunMeta {
        run: "9".into(),
        job: "crate".into(),
        attempt: 1,
        git_ref: "refs/heads/main".into(),
        commit: "c".into(),
        at: NOW,
        os_build: String::new(),
        launch_env: "env-digest".into(),
    };
    let log = [
        "    Starting 1 test across 1 binaries",
        "        PASS [   0.010s] ( 1/1) crates/a t::ok",
        "     Summary [   0.050s] 1 test run: 1 passed, 0 failed, 0 skipped",
    ]
    .join("\n");
    let got = records_from_log(&log, &cands, &cfg(), &class, "", &meta);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].launch_env, "env-digest");
    meta.launch_env = String::new();
    assert_eq!(records_from_log(&log, &cands, &cfg(), &class, "", &meta)[0].launch_env, "");
    let parsed = Record::parse(&got[0].json().to_string(), &got[0].key, &got[0].target, &class).unwrap();
    assert_eq!(parsed.launch_env, "env-digest", "it survives the store");
}

/// The `launch` action (review P1-1): it writes the digest the record step reads, and leaves out only what its records' environments allow.
#[test]
fn launch_writes_its_environment_and_leaves_out_only_the_packages_recorded_under_it() {
    use clap::Parser;
    #[derive(clap::Parser)]
    struct W {
        #[command(flatten)]
        a: super::cmd::TestCacheArgs,
    }
    let d = tempfile::tempdir().unwrap();
    let (env_file, out) = (d.path().join("env"), d.path().join("exclude"));
    let mine = super::launch_env::of_process();
    let run = |reuse: &str| {
        let w = W::parse_from([
            "t",
            "launch",
            "--launch-env-file",
            env_file.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--reuse-env",
            reuse,
        ]);
        super::cmd::command(&w.a).unwrap()
    };
    let r = run(&format!("{{\"a\": \"{mine}\", \"b\": \"another\"}}"));
    assert_eq!(
        std::fs::read_to_string(&env_file).unwrap(),
        mine,
        "the record step reads the same digest"
    );
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        "not (package(=a))",
        "b was recorded under another environment"
    );
    assert!(r.text.contains("1 package(s) left out, 1 run"), "{}", r.text);
    // An unreadable plan value leaves nothing out and says so.
    let r = run("{not json");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "");
    assert!(r.text.contains("cannot be read"), "{}", r.text);
}
