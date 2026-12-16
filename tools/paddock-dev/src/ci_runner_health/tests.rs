use super::*;
use serde_json::json;

const SERVER: &str = "https://gitea.invalid";
const TOKEN: &str = "secret-token-value";
const LIMIT: u64 = 600;

/// A fake Gitea: the pages it answers in order (or an error), and every URL asked.
struct FakeApi {
    pages: Vec<Result<Value, String>>,
    asked: Vec<String>,
    tokens: Vec<String>,
}

impl FakeApi {
    fn one(runners: Value) -> FakeApi {
        let n = runners.as_array().map_or(0, Vec::len);
        FakeApi {
            pages: vec![Ok(json!({ "runners": runners, "total_count": n }))],
            asked: vec![],
            tokens: vec![],
        }
    }
    fn down() -> FakeApi {
        FakeApi {
            pages: vec![Err("curl: connection refused".into())],
            asked: vec![],
            tokens: vec![],
        }
    }
}

impl Http for FakeApi {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        self.asked.push(url.to_string());
        self.tokens.push(token.to_string());
        if self.pages.is_empty() {
            Err("no more pages".into())
        } else {
            self.pages.remove(0)
        }
    }
}

#[derive(Default)]
struct FakeNotifier {
    sent: Vec<(String, String)>,
    broken: bool,
}

impl Notifier for FakeNotifier {
    fn notify(&mut self, title: &str, text: &str) -> Result<(), String> {
        if self.broken {
            return Err("no notification centre".into());
        }
        self.sent.push((title.into(), text.into()));
        Ok(())
    }
}

fn runner(name: &str, status: &str) -> Value {
    json!({ "id": 1, "name": name, "status": status, "busy": false })
}

/// One probe at `now` against `api`, with the state file in `dir`.
fn probe(dir: &Path, api: &mut FakeApi, n: &mut FakeNotifier, now: u64) -> (Result<Outcome, String>, PathBuf) {
    let path = dir.join("state.json");
    let out = Probe {
        http: api,
        notifier: n,
        server: SERVER,
        token: TOKEN,
        state_path: &path,
        now,
        threshold_secs: LIMIT,
        disk: None,
        storage: None,
    }
    .run();
    (out, path)
}

fn seen(name: &str, offline: bool) -> Seen {
    Seen {
        name: name.into(),
        offline,
    }
}

#[test]
fn a_runner_offline_for_more_than_the_limit_is_announced_once_and_not_before() {
    let s0 = State::default();
    let (s1, n1) = step(&s0, &[seen("mac", true)], 1000, LIMIT);
    assert!(n1.is_empty(), "first seen: nothing yet");
    let (s2, n2) = step(&s1, &[seen("mac", true)], 1000 + LIMIT, LIMIT);
    assert!(n2.is_empty(), "exactly the limit is not more than the limit");
    let (s3, n3) = step(&s2, &[seen("mac", true)], 1000 + LIMIT + 300, LIMIT);
    assert_eq!(
        n3,
        [Notice::Offline {
            name: "mac".into(),
            minutes: 15
        }]
    );
    let (_, n4) = step(&s3, &[seen("mac", true)], 1000 + LIMIT + 600, LIMIT);
    assert!(n4.is_empty(), "one notice per episode");
}

#[test]
fn a_runner_that_comes_back_is_announced_only_when_it_had_been_and_starts_a_new_episode_when_it_drops_again() {
    let (s1, _) = step(&State::default(), &[seen("mac", true), seen("win", true)], 0, LIMIT);
    let (s2, n) = step(&s1, &[seen("mac", true), seen("win", true)], 2 * LIMIT, LIMIT);
    assert_eq!(n.len(), 2);
    // win comes back, mac stays down; a runner offline for a short while that returns is silent.
    let (s3, n) = step(
        &s2,
        &[seen("mac", true), seen("win", false), seen("lin", true)],
        2 * LIMIT + 60,
        LIMIT,
    );
    assert_eq!(n, [Notice::Back { name: "win".into() }]);
    let (s4, n) = step(
        &s3,
        &[seen("mac", true), seen("win", false), seen("lin", false)],
        2 * LIMIT + 120,
        LIMIT,
    );
    assert!(n.is_empty(), "lin was never announced, so it is not announced back");
    assert!(!s4.offline.contains_key("lin"));
    let (_, n) = step(&s4, &[seen("mac", true), seen("win", true)], 5 * LIMIT, LIMIT);
    assert!(n.is_empty(), "win is a new episode: it needs the limit again");
}

#[test]
fn a_runner_no_longer_listed_leaves_the_state() {
    let (s1, _) = step(&State::default(), &[seen("old", true)], 0, LIMIT);
    let (s2, n) = step(&s1, &[], 10 * LIMIT, LIMIT);
    assert!(s2.offline.is_empty());
    assert!(n.is_empty(), "never announced, so nothing to announce back");
}

#[test]
fn the_probe_reads_the_runner_list_and_notifies_after_the_limit_across_runs_through_the_state_file() {
    let dir = tempfile::tempdir().expect("dir");
    let mut n = FakeNotifier::default();
    let list = || json!([runner("mac-1", "idle"), runner("win-1", "offline")]);
    let (out, path) = probe(dir.path(), &mut FakeApi::one(list()), &mut n, 1_000);
    let out = out.expect("first probe");
    assert!(out.down.is_empty(), "offline for 0 s");
    assert!(n.sent.is_empty());
    assert!(out.lines.contains(&"runner win-1: offline".to_string()), "{:?}", out.lines);
    assert!(out.lines.contains(&"runner mac-1: online".to_string()));
    let mut api = FakeApi::one(list());
    let (out, _) = probe(dir.path(), &mut api, &mut n, 1_000 + LIMIT + 1);
    let out = out.expect("second probe");
    assert_eq!(out.down, ["win-1"]);
    assert_eq!(n.sent.len(), 1, "{:?}", n.sent);
    assert_eq!(n.sent[0].0, "Paddock: runner offline");
    assert!(n.sent[0].1.contains("win-1") && n.sent[0].1.contains("10 min"), "{:?}", n.sent[0]);
    assert_eq!(api.asked, [format!("{SERVER}/api/v1/admin/actions/runners?limit=50&page=1")]);
    // The same state, a third run: still down, no second notice.
    let (out, _) = probe(dir.path(), &mut FakeApi::one(list()), &mut n, 1_000 + 2 * LIMIT);
    assert_eq!(out.expect("third").down, ["win-1"]);
    assert_eq!(n.sent.len(), 1, "one notice per episode");
    assert!(path.exists());
}

#[test]
fn the_token_goes_to_the_api_only_and_is_in_no_line_notice_or_state_file() {
    let dir = tempfile::tempdir().expect("dir");
    let mut n = FakeNotifier::default();
    let mut api = FakeApi::one(json!([runner("win-1", "offline")]));
    let (out, path) = probe(dir.path(), &mut api, &mut n, 0);
    let mut api2 = FakeApi::one(json!([runner("win-1", "offline")]));
    let (out2, _) = probe(dir.path(), &mut api2, &mut n, LIMIT + 1);
    assert_eq!(api.tokens, [TOKEN]);
    let all = format!("{:?}{:?}{:?}{}", out, out2, n.sent, std::fs::read_to_string(path).expect("state"));
    assert!(!all.contains(TOKEN), "the token leaked: {all}");
}

#[test]
fn an_unreadable_api_is_not_all_well_it_is_reported_after_the_limit_and_the_runners_keep_their_episodes() {
    let dir = tempfile::tempdir().expect("dir");
    let mut n = FakeNotifier::default();
    probe(dir.path(), &mut FakeApi::one(json!([runner("win-1", "offline")])), &mut n, 0)
        .0
        .expect("first");
    let (out, _) = probe(dir.path(), &mut FakeApi::down(), &mut n, 60);
    let out = out.expect("down probe");
    assert!(
        out.lines
            .iter()
            .any(|l| l.starts_with("::warning::") && l.contains("cannot be read")),
        "{:?}",
        out.lines
    );
    assert!(n.sent.is_empty(), "not for a minute");
    let (out, _) = probe(dir.path(), &mut FakeApi::down(), &mut n, LIMIT + 120);
    let out = out.expect("still down");
    assert!(out.down.contains(&API.to_string()), "{:?}", out.down);
    let titles: Vec<_> = n.sent.iter().map(|(t, _)| t.as_str()).collect();
    assert!(titles.contains(&"Paddock: Gitea not readable"), "{titles:?}");
    assert!(titles.contains(&"Paddock: runner offline"), "win-1 was offline since 0: {titles:?}");
    // Readable again: the API is back, and so is nobody else.
    let (out, _) = probe(dir.path(), &mut FakeApi::one(json!([runner("win-1", "idle")])), &mut n, LIMIT + 180);
    assert!(out.expect("back").down.is_empty());
    let titles: Vec<_> = n.sent.iter().map(|(t, _)| t.as_str()).collect();
    assert!(
        titles.contains(&"Paddock: Gitea readable again") && titles.contains(&"Paddock: runner back"),
        "{titles:?}"
    );
}

#[test]
fn a_notice_that_was_not_delivered_is_tried_again_next_time() {
    let dir = tempfile::tempdir().expect("dir");
    let mut n = FakeNotifier {
        broken: true,
        ..FakeNotifier::default()
    };
    let list = || FakeApi::one(json!([runner("win-1", "offline")]));
    probe(dir.path(), &mut list(), &mut n, 0).0.expect("first");
    let (out, _) = probe(dir.path(), &mut list(), &mut n, LIMIT + 1);
    assert!(out.expect("second").lines.iter().any(|l| l.contains("was not delivered")));
    n.broken = false;
    probe(dir.path(), &mut list(), &mut n, LIMIT + 60).0.expect("third");
    assert_eq!(n.sent.len(), 1, "sent once it could be");
}

#[test]
fn a_corrupt_state_file_starts_afresh_with_a_warning() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("state.json");
    std::fs::write(&path, "{not json").expect("write");
    let mut n = FakeNotifier::default();
    let (out, _) = probe(dir.path(), &mut FakeApi::one(json!([runner("mac", "idle")])), &mut n, 0);
    let out = out.expect("probe");
    assert!(
        out.lines[0].starts_with("::warning::runner-health: the state file"),
        "{:?}",
        out.lines
    );
    let (state, warn) = load_state(&path);
    assert!(state.offline.is_empty() && warn.is_none(), "rewritten as a good file");
}

#[test]
fn a_runner_without_a_name_or_status_is_an_error_never_a_guess() {
    for bad in [
        json!([{ "status": "offline" }]),
        json!([{ "name": "x" }]),
        json!([{ "name": "x", "status": "" }]),
    ] {
        let mut api = FakeApi::one(bad);
        assert!(read_runners(&mut api, SERVER, TOKEN).is_err());
    }
    let mut api = FakeApi {
        pages: vec![Ok(json!({ "total_count": 0 }))],
        asked: vec![],
        tokens: vec![],
    };
    assert!(read_runners(&mut api, SERVER, TOKEN).is_err(), "no runners list");
}

#[test]
fn a_long_list_is_read_page_by_page_and_a_list_past_the_bound_is_an_error() {
    let page = |from: usize| json!({ "runners": (from..from + 50).map(|i| runner(&format!("r{i}"), "idle")).collect::<Vec<_>>(), "total_count": 120 });
    let last = json!({ "runners": (100..120).map(|i| runner(&format!("r{i}"), "idle")).collect::<Vec<_>>(), "total_count": 120 });
    let mut api = FakeApi {
        pages: vec![Ok(page(0)), Ok(page(50)), Ok(last)],
        asked: vec![],
        tokens: vec![],
    };
    assert_eq!(read_runners(&mut api, SERVER, TOKEN).expect("three pages").len(), 120);
    assert_eq!(api.asked.len(), 3);
    let full_page =
        || json!({ "runners": (0..50).map(|i| runner(&format!("r{i}"), "idle")).collect::<Vec<_>>(), "total_count": 1_000_000 });
    let endless = (0..MAX_PAGES + 1).map(|_| Ok(full_page())).collect();
    let mut api = FakeApi {
        pages: endless,
        asked: vec![],
        tokens: vec![],
    };
    let err = read_runners(&mut api, SERVER, TOKEN).expect_err("bounded");
    assert!(err.contains("more than"), "{err}");
    assert_eq!(api.asked.len(), MAX_PAGES);
}

#[test]
fn an_error_from_the_api_names_the_runner_api_requirement() {
    let mut api = FakeApi::down();
    let err = read_runners(&mut api, SERVER, TOKEN).expect_err("down");
    assert!(err.contains("1.24"), "{err}");
}

#[test]
fn the_notification_text_names_the_runner_and_the_next_step() {
    let (title, text) = Notice::Offline {
        name: "mac-1".into(),
        minutes: 12,
    }
    .text();
    assert_eq!(title, "Paddock: runner offline");
    assert!(text.contains("mac-1") && text.contains("12 min") && text.contains("Check"));
}

#[test]
fn the_launch_agent_template_runs_this_command_every_five_minutes_with_no_machine_path_or_token() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../templates/launchd/net.decryptology.paddock.runner-health.plist.template"
    ))
    .expect("the template");
    assert!(text.contains("ci runner-health --once"));
    assert!(text.contains("<key>StartInterval</key>") && text.contains("<integer>300</integer>"));
    assert!(
        text.contains("__PADDOCK_CHECKOUT__") && text.contains("__LOG_FOLDER__"),
        "paths are placeholders (ER-62)"
    );
    assert!(
        !text.contains("/Users/") && !text.contains("GITEA_TOKEN="),
        "no machine path and no token in the file"
    );
    assert!(!text.contains("ProcessType"), "waited-for work stays at the normal level (rule 52)");
}

/// A fake file system: the probe's answer (an error text or ok), the marker, and the folders it was asked about.
#[derive(Default)]
struct FakeDisk {
    fail: Option<String>,
    marker: bool,
    probed: Vec<PathBuf>,
}

impl DiskPort for FakeDisk {
    fn probe(&mut self, dir: &Path, _body: &str) -> Result<(), String> {
        self.probed.push(dir.to_path_buf());
        self.fail.clone().map_or(Ok(()), Err)
    }
    fn marker_present(&mut self) -> bool {
        self.marker
    }
    fn clear_marker(&mut self) {
        self.marker = false;
    }
}

fn probe_disk(dir: &Path, disk: &mut FakeDisk, n: &mut FakeNotifier, now: u64) -> Outcome {
    let mut api = FakeApi::one(json!([runner("mac", "idle")]));
    let path = dir.join("state.json");
    let root = dir.join("dev-disk-example");
    Probe {
        http: &mut api,
        notifier: n,
        server: SERVER,
        token: TOKEN,
        state_path: &path,
        now,
        threshold_secs: LIMIT,
        disk: Some(DiskWatch { port: disk, dir: &root }),
        storage: None,
    }
    .run()
    .expect("probe")
}

#[test]
fn a_lost_dev_disk_is_announced_once_and_its_return_once() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut n = FakeNotifier::default();
    let mut disk = FakeDisk::default();
    let out = probe_disk(tmp.path(), &mut disk, &mut n, 0);
    assert!(n.sent.is_empty() && out.down.is_empty(), "a healthy disk is silent");
    assert_eq!(disk.probed, [tmp.path().join("dev-disk-example")]);

    disk.fail = Some("Operation not permitted (os error 1)".into());
    let out = probe_disk(tmp.path(), &mut disk, &mut n, 300);
    assert_eq!(n.sent.len(), 1, "{:?}", n.sent);
    assert!(
        n.sent[0].1.starts_with("dev disk access lost: re-grant in Privacy & Security"),
        "{:?}",
        n.sent
    );
    assert_eq!(out.down, [DISK]);
    probe_disk(tmp.path(), &mut disk, &mut n, 600);
    assert_eq!(n.sent.len(), 1, "still lost: no second notice");

    disk.fail = None;
    let out = probe_disk(tmp.path(), &mut disk, &mut n, 900);
    assert_eq!(n.sent.len(), 2);
    assert!(n.sent[1].0.contains("back"), "{:?}", n.sent);
    assert!(out.down.is_empty());
    probe_disk(tmp.path(), &mut disk, &mut n, 1200);
    assert_eq!(n.sent.len(), 2, "back is announced once");
}

#[test]
fn a_loss_whose_notice_was_not_delivered_is_sent_again_next_time() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut n = FakeNotifier {
        broken: true,
        ..FakeNotifier::default()
    };
    let mut disk = FakeDisk {
        fail: Some("denied".into()),
        ..FakeDisk::default()
    };
    probe_disk(tmp.path(), &mut disk, &mut n, 0);
    n.broken = false;
    probe_disk(tmp.path(), &mut disk, &mut n, 300);
    assert_eq!(n.sent.len(), 1, "{:?}", n.sent);
}

#[test]
fn the_shells_marker_counts_as_a_loss_and_is_cleared_when_the_disk_is_back() {
    let tmp = tempfile::tempdir().expect("tmp");
    let mut n = FakeNotifier::default();
    let mut disk = FakeDisk {
        marker: true,
        ..FakeDisk::default()
    };
    // The shell could not start ./dev and said so itself; this run (the disk is readable now) says "back" and clears the marker.
    let out = probe_disk(tmp.path(), &mut disk, &mut n, 0);
    assert_eq!(n.sent.len(), 1);
    assert!(n.sent[0].0.contains("back"), "{:?}", n.sent);
    assert!(!disk.marker && out.down.is_empty());
}

#[test]
fn the_disk_step_is_silent_while_nothing_changes() {
    let ok: Result<(), String> = Ok(());
    let bad: Result<(), String> = Err("x".into());
    assert_eq!(disk_step(false, false, &ok, "d"), (false, None));
    assert_eq!(disk_step(true, false, &bad, "d"), (true, None));
    assert!(matches!(disk_step(false, false, &bad, "d"), (true, Some(Notice::DiskLost { .. }))));
    assert!(matches!(disk_step(true, false, &ok, "d"), (false, Some(Notice::DiskBack { .. }))));
}

#[cfg(unix)]
#[test]
fn the_real_disk_probe_reports_an_unwritable_folder_and_leaves_no_file_in_a_good_one() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().expect("tmp");
    let mut disk = RealDisk {
        marker: tmp.path().join("m"),
    };
    disk.probe(tmp.path(), "hello").expect("good folder");
    assert_eq!(std::fs::read_dir(tmp.path()).expect("dir").count(), 0, "the probe file is removed");
    let locked = tmp.path().join("locked");
    std::fs::create_dir(&locked).expect("mk");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).expect("chmod");
    let is_root = std::fs::write(locked.join("x"), "").is_ok();
    if !is_root {
        let e = disk.probe(&locked, "hello").expect_err("unwritable");
        assert!(e.contains("cannot write"), "{e}");
    }
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).expect("chmod back");
}

#[test]
fn the_launch_agent_tells_the_user_itself_when_it_cannot_enter_the_checkout() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../templates/launchd/net.decryptology.paddock.runner-health.plist.template"
    ))
    .expect("the template");
    assert!(
        text.contains("dev disk access lost: re-grant in Privacy &amp; Security"),
        "the shell's own notice"
    );
    assert!(text.contains(DISK_MARKER), "the marker the probe clears");
}

#[test]
fn an_empty_runner_list_is_not_all_well_it_names_the_admin_scope() {
    // Measured read-only on the real server: the repository endpoint answers 200 with `total_count` 0 for runners registered for the
    // instance; only the admin endpoint lists them. A list of nothing must never read as "no runner is offline" (ER-33).
    let mut api = FakeApi::one(json!([]));
    let err = read_runners(&mut api, SERVER, TOKEN).expect_err("empty");
    assert!(err.contains("no runners") && err.contains("admin"), "{err}");
}

/// Review of feat/infra-server-family (P1-6, token least privilege): the probe runs from a LaunchAgent on the developer's Mac and reads
/// its own token, never the agents' `GITEA_TOKEN` (which an integrator may hold with write scope).
#[test]
fn the_probe_reads_a_token_of_its_own_and_never_the_agents_gitea_token() {
    let vars =
        |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| (*v).to_string());
    // Only the agents' token: not measured, and the message names the probe's own variable and no value.
    let e = health_token(&vars(&[("GITEA_TOKEN", "agent-secret")])).unwrap_err();
    assert_eq!(e.exit, Exit::NotMeasured);
    assert!(
        e.message.contains("PADDOCK_RUNNER_HEALTH_TOKEN") && !e.message.contains("agent-secret"),
        "{}",
        e.message
    );
    // Its own token is read.
    assert_eq!(
        health_token(&vars(&[("PADDOCK_RUNNER_HEALTH_TOKEN", "probe-secret")])).unwrap(),
        "probe-secret"
    );
    assert_eq!(
        health_token(&vars(&[
            ("PADDOCK_RUNNER_HEALTH_TOKEN", "probe-secret"),
            ("GITEA_TOKEN", "agent-secret")
        ]))
        .unwrap(),
        "probe-secret"
    );
    // The same value in both: the agents' token was copied over, so it is refused (it may hold write scope).
    let e = health_token(&vars(&[("PADDOCK_RUNNER_HEALTH_TOKEN", "same"), ("GITEA_TOKEN", "same")])).unwrap_err();
    assert_eq!(e.exit, Exit::NotMeasured);
    assert!(e.message.contains("differ") && !e.message.contains("same\""), "{}", e.message);
}

/// The LaunchAgent's shell script, read out of the template (XML-unescaped) with the checkout placeholder filled in.
#[cfg(unix)]
fn launch_agent_script(checkout: &Path) -> String {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../templates/launchd/net.decryptology.paddock.runner-health.plist.template"
    ))
    .expect("the template");
    let from = text.find("<string>d=").expect("the script") + "<string>".len();
    let to = from + text[from..].find("</string>").expect("its end");
    text[from..to]
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
        .replace("__PADDOCK_CHECKOUT__", &checkout.to_string_lossy())
}

/// Runs the script in a scratch home with a stand-in `./dev` (`dev_body`), notifier and keychain tool: its exit code and the notices sent.
#[cfg(unix)]
fn run_launch_agent(home: &Path, dev_body: &str) -> (Option<i32>, String, String) {
    use std::os::unix::fs::PermissionsExt;
    let checkout = home.join("checkout");
    std::fs::create_dir_all(&checkout).expect("mk");
    let script = |name: &str, body: &str| {
        let p = home.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).expect("write");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        p
    };
    let dev = script(
        "checkout/dev",
        &format!(
            "echo \"$PADDOCK_RUNNER_HEALTH_TOKEN\" > '{}'\n{dev_body}",
            home.join("token-seen").display()
        ),
    );
    assert!(dev.exists());
    let notify = script("notify", &format!("echo \"$*\" >> '{}'", home.join("notices").display()));
    let security = script("security", "echo keychain-token");
    let mut cmd = paddock_proc::command("/bin/zsh");
    paddock_proc::clean_env(&mut cmd, &[]);
    let out = cmd
        .args(["-c", &launch_agent_script(&checkout)])
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("PADDOCK_NOTIFY", &notify)
        .env("PADDOCK_SECURITY", &security)
        .output()
        .expect("zsh");
    (
        out.status.code(),
        std::fs::read_to_string(home.join("notices")).unwrap_or_default(),
        std::fs::read_to_string(home.join("token-seen")).unwrap_or_default(),
    )
}

/// Review of feat/infra-server-family (P2-7): the shell reported only a failed `cd`; a `./dev` that failed itself (a panic, a missing
/// binary, exit 1) was silence. The probe's own answers (0 well, 5 needs attention: it notifies itself) are not repeated, anything else
/// is told once per streak. The token comes from the keychain tool, not from the environment of the agent.
#[cfg(unix)]
#[test]
fn the_launch_agent_reports_a_dev_that_failed_itself_once_and_hands_the_probe_its_own_token() {
    let tmp = tempfile::tempdir().expect("tmp");
    let marker = tmp.path().join("Library/Application Support/paddock-runner-health/probe-failed");
    let (code, notices, token) = run_launch_agent(tmp.path(), "exit 101");
    assert_eq!(code, Some(101));
    assert!(notices.contains("failed (exit 101)"), "{notices:?}");
    assert_eq!(
        token.trim(),
        "keychain-token",
        "the probe's token is read from the keychain tool in the shell"
    );
    assert!(marker.exists());
    // The same failure again: no second notice.
    let (_, again, _) = run_launch_agent(tmp.path(), "exit 101");
    assert_eq!(again.lines().count(), 1, "{again:?}");
    // The probe's own answers 5 and 0 are not the shell's to report, and clear the streak.
    let (code, after, _) = run_launch_agent(tmp.path(), "exit 5");
    assert_eq!((code, after.lines().count()), (Some(5), 1));
    assert!(!marker.exists());
    // Not measured (6, for example no token) is reported too.
    let (code, notices, _) = run_launch_agent(tmp.path(), "exit 6");
    assert_eq!(code, Some(6));
    assert_eq!(notices.lines().count(), 2, "{notices:?}");
}
