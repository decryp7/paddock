use super::*;
use crate::ci_runner_health::{Notifier, Outcome, Probe, State, load_state};
use crate::test_cache::s3::Probe as S3Steps;
use crate::test_cache::store::StoreError;
use serde_json::json;
use std::path::Path;

const SERVER: &str = "https://gitea.invalid";
const TOKEN: &str = "secret-token-value";
const LIMIT: Duration = Duration::from_secs(20);

fn ms(n: u64) -> Reading {
    Reading::Took(Duration::from_millis(n))
}

fn both(a: Reading, s: Reading) -> Vec<(Part, Reading)> {
    vec![(Part::ArtifactRead, a), (Part::S3RoundTrip, s)]
}

// ---- the pure decision ----

#[test]
fn a_reading_over_the_limit_or_a_failure_is_bad_and_one_at_the_limit_is_not() {
    let v = judge(&both(Reading::Took(LIMIT), ms(300)), LIMIT);
    assert!(v.bad.is_empty(), "exactly the limit is not over it: {v:?}");
    let v = judge(&both(Reading::Took(LIMIT + Duration::from_secs(1)), ms(300)), LIMIT);
    assert_eq!(v.bad.len(), 1);
    assert!(
        v.bad[0].contains("artifact read") && v.bad[0].contains("21 s") && v.bad[0].contains("20 s"),
        "{:?}",
        v.bad
    );
    let v = judge(&both(ms(200), Reading::Failed("curl failed: timed out".into())), LIMIT);
    assert!(v.bad[0].contains("S3 round trip") && v.bad[0].contains("timed out"), "{:?}", v.bad);
}

#[test]
fn one_notice_when_the_storage_turns_bad_none_while_it_stays_so_and_one_when_it_is_well_again() {
    let bad = judge(&both(ms(200), Reading::Failed("no answer".into())), LIMIT);
    let good = judge(&both(ms(200), ms(900)), LIMIT);
    let (s1, n1) = storage_step(false, &bad);
    assert!(s1 && matches!(n1, Some(Notice::StorageBad { .. })), "{n1:?}");
    let (s2, n2) = storage_step(s1, &bad);
    assert!(s2 && n2.is_none(), "still bad: silent");
    let (s3, n3) = storage_step(s2, &good);
    assert!(!s3 && n3 == Some(Notice::StorageBack));
    let (s4, n4) = storage_step(s3, &good);
    assert!(!s4 && n4.is_none(), "well and silent");
}

/// ER-33: a probe that could not look is never a pass and never ends an episode.
#[test]
fn a_part_that_could_not_be_measured_changes_nothing_and_says_so() {
    let unsure = judge(&both(ms(200), Reading::NotMeasured("no key".into())), LIMIT);
    assert_eq!(unsure.not_measured, 1);
    assert!(
        unsure.lines.iter().any(|l| l.contains("NOT MEASURED") && l.contains("no key")),
        "{:?}",
        unsure.lines
    );
    assert_eq!(storage_step(true, &unsure), (true, None), "a bad spell is not ended by a half look");
    assert_eq!(storage_step(false, &unsure), (false, None), "and a good state is not announced");
    // A part that is bad still counts when the other could not be measured.
    let mixed = judge(&both(Reading::Failed("lost".into()), Reading::NotMeasured("no key".into())), LIMIT);
    assert!(matches!(storage_step(false, &mixed).1, Some(Notice::StorageBad { .. })));
}

#[test]
fn the_history_keeps_the_newest_rows_and_names_each_outcome() {
    let mut text = String::new();
    for i in 0..5 {
        text = append_history(&text, &format!("row{i}"), 3);
    }
    assert_eq!(text, "row2\nrow3\nrow4\n");
    let ok = both(ms(210), ms(950));
    assert_eq!(history_row(10, &ok, &judge(&ok, LIMIT)), "10\t210\t950\tok");
    let slow = both(ms(210), Reading::Took(Duration::from_secs(40)));
    assert_eq!(history_row(11, &slow, &judge(&slow, LIMIT)), "11\t210\t40000\tslow");
    let failed = both(Reading::Failed("x".into()), ms(5));
    assert_eq!(history_row(12, &failed, &judge(&failed, LIMIT)), "12\tfailed\t5\tfailed");
    let half = both(ms(1), Reading::NotMeasured("x".into()));
    assert_eq!(history_row(13, &half, &judge(&half, LIMIT)), "13\t1\t-\tnot measured");
}

#[test]
fn the_history_file_is_made_cut_and_never_left_half_written() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("nested").join(HISTORY_FILE);
    record(&path, "1\ta\tb\tok").unwrap();
    record(&path, "2\ta\tb\tok").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "1\ta\tb\tok\n2\ta\tb\tok\n");
    let rows = (0..HISTORY_ROWS + 10)
        .map(|i| format!("{i}\t-\t-\tok"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&path, rows).unwrap();
    record(&path, "last\t-\t-\tok").unwrap();
    let kept = std::fs::read_to_string(&path).unwrap();
    assert_eq!(kept.lines().count(), HISTORY_ROWS);
    assert!(kept.ends_with("last\t-\t-\tok\n"));
}

// ---- the artifact read, through a fake Gitea ----

#[derive(Default)]
struct FakeGitea {
    list: Option<Result<Value, String>>,
    download: Option<Result<Vec<u8>, String>>,
    asked: Vec<String>,
    tokens: Vec<String>,
}

impl Http for FakeGitea {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        self.asked.push(url.to_string());
        self.tokens.push(token.to_string());
        self.list.clone().unwrap_or_else(|| Err("no list".into()))
    }
    fn get_bytes(&mut self, url: &str, token: &str, _max: u64) -> Result<Vec<u8>, String> {
        self.asked.push(url.to_string());
        self.tokens.push(token.to_string());
        self.download.clone().unwrap_or_else(|| Err("no download".into()))
    }
}

fn artifact(id: u64, size: u64, expired: bool) -> Value {
    json!({ "id": id, "name": "job-record-example", "size_in_bytes": size, "expired": expired,
            "archive_download_url": "https://elsewhere.invalid/zip" })
}

#[test]
fn the_newest_small_unexpired_artifact_is_the_one_read_and_its_address_is_made_here() {
    let listing = json!({ "total_count": 6, "artifacts": [
        artifact(9, 100, true),               // expired
        artifact(8, MAX_ARTIFACT_BYTES + 1, false), // too big: bandwidth, not the store
        json!({ "name": "no id", "size_in_bytes": 5, "expired": false }),
        artifact(7, 0, false),                // empty
        artifact(6, 258, false),              // the one
        artifact(5, 100, false),
    ]});
    assert_eq!(pick_artifact(&listing), Ok(Some(6)));
    let mut g = FakeGitea {
        list: Some(Ok(listing)),
        download: Some(Ok(vec![1, 2, 3])),
        ..Default::default()
    };
    let r = read_artifact(&mut g, &format!("{SERVER}/"), "owner/repo", TOKEN);
    assert!(matches!(r, Reading::Took(_)), "{r:?}");
    assert_eq!(
        g.asked.last().unwrap(),
        &format!("{SERVER}/api/v1/repos/owner/repo/actions/artifacts/6/zip"),
        "never the address the answer carried"
    );
    assert!(g.asked.iter().all(|u| u.starts_with(SERVER)), "{:?}", g.asked);
    assert!(g.tokens.iter().all(|t| t == TOKEN));
}

/// The listing is oldest first (measured on the real server), so the newest artifacts are on the last page: found from `total_count`.
#[test]
fn the_newest_page_of_an_oldest_first_listing_is_the_one_asked() {
    let mut g = FakeGitea {
        list: Some(Ok(json!({ "total_count": 120, "artifacts": [artifact(120, 300, false)] }))),
        download: Some(Ok(vec![1])),
        ..Default::default()
    };
    assert!(matches!(read_artifact(&mut g, SERVER, "o/r", TOKEN), Reading::Took(_)));
    assert!(g.asked[1].ends_with("?limit=50&page=3"), "{:?}", g.asked);
    // Nothing suitable on the last two pages: not measured, never a pass (two page requests, then no download).
    let mut none = FakeGitea {
        list: Some(Ok(json!({ "total_count": 120, "artifacts": [artifact(1, 10, true)] }))),
        download: Some(Ok(vec![1])),
        ..Default::default()
    };
    assert!(matches!(read_artifact(&mut none, SERVER, "o/r", TOKEN), Reading::NotMeasured(_)));
    assert_eq!(none.asked.len(), 3, "the total and two pages, no download: {:?}", none.asked);
}

/// ER-33 positive controls: each way the signal can be hidden is red or not measured, never a pass.
#[test]
fn a_lost_or_empty_object_a_failed_download_and_a_missing_listing_are_never_a_pass() {
    let one = json!({ "total_count": 1, "artifacts": [artifact(6, 258, false)] });
    let ask = |list: Result<Value, String>, download: Result<Vec<u8>, String>| {
        read_artifact(
            &mut FakeGitea {
                list: Some(list),
                download: Some(download),
                ..Default::default()
            },
            SERVER,
            "o/r",
            TOKEN,
        )
    };
    let empty = ask(Ok(one.clone()), Ok(Vec::new()));
    assert!(matches!(&empty, Reading::Failed(w) if w.contains("no bytes")), "{empty:?}");
    let refused = ask(Ok(one.clone()), Err("returned error: 500".into()));
    assert!(matches!(&refused, Reading::Failed(w) if w.contains("500")), "{refused:?}");
    let down = ask(Err("connection refused".into()), Ok(vec![1]));
    assert!(
        matches!(&down, Reading::NotMeasured(w) if w.contains("connection refused")),
        "{down:?}"
    );
    let none = ask(Ok(json!({ "total_count": 1, "artifacts": [artifact(1, 10, true)] })), Ok(vec![1]));
    assert!(matches!(&none, Reading::NotMeasured(w) if w.contains("unexpired")), "{none:?}");
    let odd = ask(Ok(json!({ "no": "list" })), Ok(vec![1]));
    assert!(matches!(&odd, Reading::NotMeasured(_)), "{odd:?}");
}

#[test]
fn every_step_of_the_s3_round_trip_must_have_worked() {
    let t = Duration::from_millis(40);
    let all = S3Steps {
        round_trip: true,
        listed: true,
        deleted: true,
    };
    assert_eq!(s3_reading(Ok(all), t), Reading::Took(t));
    // The object put but not read back: the storage lost it.
    let lost = S3Steps {
        round_trip: false,
        listed: true,
        deleted: true,
    };
    assert!(matches!(s3_reading(Ok(lost), t), Reading::Failed(w) if w.contains("read back false")));
    let kept = S3Steps {
        round_trip: true,
        listed: true,
        deleted: false,
    };
    assert!(matches!(s3_reading(Ok(kept), t), Reading::Failed(w) if w.contains("deleted false")));
    assert_eq!(
        s3_reading(Err(StoreError("the store did not answer".into())), t),
        Reading::Failed("the store did not answer".into())
    );
}

// ---- the probe with the storage watch ----

struct FakeStorage {
    artifact: Reading,
    s3: Reading,
    tokens: Vec<String>,
}

impl FakeStorage {
    fn new(artifact: Reading, s3: Reading) -> FakeStorage {
        FakeStorage {
            artifact,
            s3,
            tokens: vec![],
        }
    }
}

impl StoragePort for FakeStorage {
    fn artifact_read(&mut self) -> Reading {
        self.artifact.clone()
    }
    fn s3_round_trip(&mut self, token: &str) -> Reading {
        self.tokens.push(token.to_string());
        self.s3.clone()
    }
}

#[derive(Default)]
struct Bell {
    sent: Vec<(String, String)>,
    broken: bool,
}

impl Notifier for Bell {
    fn notify(&mut self, title: &str, text: &str) -> Result<(), String> {
        if self.broken {
            return Err("no notification centre".into());
        }
        self.sent.push((title.into(), text.into()));
        Ok(())
    }
}

struct Runners;
impl Http for Runners {
    fn get_json(&mut self, _url: &str, _token: &str) -> Result<Value, String> {
        Ok(json!({ "runners": [{ "name": "mac", "status": "idle" }], "total_count": 1 }))
    }
}

fn run_once(dir: &Path, storage: Option<&mut FakeStorage>, bell: &mut Bell, now: u64) -> Outcome {
    let state = dir.join("state.json");
    let history = dir.join(HISTORY_FILE);
    Probe {
        http: &mut Runners,
        notifier: bell,
        server: SERVER,
        token: TOKEN,
        state_path: &state,
        now,
        threshold_secs: 600,
        disk: None,
        storage: storage.map(|port| StorageWatch {
            port,
            limit: LIMIT,
            history: Some(&history),
        }),
    }
    .run()
    .expect("probe")
}

#[test]
fn a_failing_storage_is_announced_once_counts_as_down_and_is_announced_again_when_well() {
    let d = tempfile::tempdir().unwrap();
    let mut bell = Bell::default();
    let mut bad = FakeStorage::new(ms(200), Reading::Failed("the store answered 503 to a put".into()));
    let out = run_once(d.path(), Some(&mut bad), &mut bell, 1000);
    assert_eq!(out.down, [STORAGE.to_string()]);
    assert_eq!(bell.sent.len(), 1);
    assert!(
        bell.sent[0].0.contains("CI storage") && bell.sent[0].1.contains("503"),
        "{:?}",
        bell.sent
    );
    run_once(d.path(), Some(&mut bad), &mut bell, 1300);
    assert_eq!(bell.sent.len(), 1, "one notice per episode");
    let mut good = FakeStorage::new(ms(200), ms(900));
    let out = run_once(d.path(), Some(&mut good), &mut bell, 1600);
    assert!(out.down.is_empty());
    assert_eq!(bell.sent.len(), 2);
    assert!(bell.sent[1].0.contains("well again"), "{:?}", bell.sent);
    assert_eq!(
        good.tokens,
        ["storage-health-1600"],
        "the object's prefix is made from the probe's own time"
    );
}

/// ER-33 positive control: the same probe with the signal hidden (every reading good) sends nothing, and with the watch absent the
/// probe does not look at all, so deleting the wiring turns the test above red.
#[test]
fn a_good_storage_and_an_absent_watch_say_nothing() {
    let d = tempfile::tempdir().unwrap();
    let mut bell = Bell::default();
    let mut good = FakeStorage::new(ms(200), ms(900));
    let out = run_once(d.path(), Some(&mut good), &mut bell, 1000);
    assert!(out.down.is_empty() && bell.sent.is_empty());
    assert!(
        out.lines.iter().any(|l| l.contains("artifact read through Gitea: 200 ms")),
        "{:?}",
        out.lines
    );
    let rows = std::fs::read_to_string(d.path().join(HISTORY_FILE)).unwrap();
    assert_eq!(rows, "1000\t200\t900\tok\n");
    let d2 = tempfile::tempdir().unwrap();
    let out = run_once(d2.path(), None, &mut bell, 1000);
    assert!(out.lines.iter().all(|l| !l.contains("storage")), "{:?}", out.lines);
    assert!(!d2.path().join(HISTORY_FILE).exists());
}

#[test]
fn a_half_look_keeps_a_bad_spell_open_and_a_lost_notice_is_sent_again() {
    let d = tempfile::tempdir().unwrap();
    let mut bell = Bell {
        broken: true,
        ..Bell::default()
    };
    let mut bad = FakeStorage::new(Reading::Took(Duration::from_secs(60)), ms(900));
    run_once(d.path(), Some(&mut bad), &mut bell, 1000);
    assert!(bell.sent.is_empty());
    bell.broken = false;
    run_once(d.path(), Some(&mut bad), &mut bell, 1300);
    assert_eq!(bell.sent.len(), 1, "the undelivered notice is tried again");
    assert!(bell.sent[0].1.contains("60 s"), "{:?}", bell.sent);
    let mut unsure = FakeStorage::new(ms(200), Reading::NotMeasured("no key".into()));
    let out = run_once(d.path(), Some(&mut unsure), &mut bell, 1600);
    assert_eq!(out.down, [STORAGE.to_string()], "not measured does not end the episode");
    assert_eq!(bell.sent.len(), 1);
    let (state, warn) = load_state(&d.path().join("state.json"));
    assert!(state.storage_bad && warn.is_none());
}

#[test]
fn the_state_file_without_the_storage_flag_reads_as_well_and_no_line_holds_the_token() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("state.json"), r#"{"offline": {}, "disk_lost": false}"#).unwrap();
    assert_eq!(load_state(&d.path().join("state.json")).0, State::default());
    let mut bell = Bell::default();
    let mut bad = FakeStorage::new(Reading::Failed(format!("curl failed with {TOKEN}")), ms(1));
    let out = run_once(d.path(), Some(&mut bad), &mut bell, 5);
    // The failure text is the transport's own and the transports never carry the token; the probe adds none of its own.
    let own: Vec<&String> = out.lines.iter().filter(|l| !l.contains("curl failed with")).collect();
    assert!(own.iter().all(|l| !l.contains(TOKEN)), "{own:?}");
    assert!(!std::fs::read_to_string(d.path().join("state.json")).unwrap().contains(TOKEN));
    assert!(!std::fs::read_to_string(d.path().join(HISTORY_FILE)).unwrap().contains(TOKEN));
}

#[test]
fn the_key_file_names_the_store_when_the_environment_does_not_and_the_environment_wins() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("keys.env");
    std::fs::write(
        &file,
        "AWS_ACCESS_KEY_ID=AKIDEXAMPLE\nAWS_SECRET_ACCESS_KEY=example-secret\nPADDOCK_SCCACHE_S3_ENDPOINT=http://198.51.100.7:9000\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let mut env = std::collections::HashMap::new();
    env.insert("PADDOCK_SCCACHE_ENV_FILE".to_string(), file.display().to_string());
    let merged = store_env(env.clone());
    assert_eq!(merged["PADDOCK_SCCACHE_S3_ENDPOINT"], "http://198.51.100.7:9000");
    assert!(
        !merged.contains_key("AWS_SECRET_ACCESS_KEY"),
        "only the store's own settings are merged, never a key"
    );
    env.insert("PADDOCK_SCCACHE_S3_ENDPOINT".into(), "http://203.0.113.9:1".into());
    assert_eq!(store_env(env)["PADDOCK_SCCACHE_S3_ENDPOINT"], "http://203.0.113.9:1");
    let store = S3Store::from_env(&merged, d.path().join("scratch")).expect("the store from the file's endpoint and keys");
    assert_eq!(format!("{store:?}"), "S3Store(http://198.51.100.7:9000/test-results-paddock)");
}
