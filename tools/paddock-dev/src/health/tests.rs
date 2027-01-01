//! Tests of the health gate: the logic against a scripted look, the real `curl` look against a stub HTTP server, and the
//! wiring into `dev wait --ci-run` and `dev ci dispatch` (those two live in their own test modules and use [`Scripted`]).
use super::*;
use crate::wait::{Outcome, Probe};
use std::collections::VecDeque;
use std::io::Read;
use std::net::TcpListener;

/// A look scripted per service: the answers in order, the last one repeating. A URL it has no script for is up (200).
#[derive(Default)]
pub(crate) struct Scripted {
    scripts: Vec<(String, VecDeque<Reach>)>,
    /// Every URL looked at, in order.
    pub(crate) looks: Vec<String>,
    parts: VecDeque<Healthz>,
}

impl Scripted {
    pub(crate) fn new() -> Scripted {
        Scripted::default()
    }
    /// The answers for URLs containing `part`.
    pub(crate) fn script(mut self, part: &str, answers: Vec<Reach>) -> Scripted {
        self.scripts.push((part.to_string(), answers.into()));
        self
    }
    /// What the health page says, look by look, the last one repeating. Without it every part works.
    pub(crate) fn parts(mut self, answers: Vec<Healthz>) -> Scripted {
        self.parts = answers.into();
        self
    }
}

impl Reacher for Scripted {
    fn reach(&mut self, url: &str) -> Reach {
        self.looks.push(url.to_string());
        match self.scripts.iter_mut().find(|(p, _)| url.contains(p.as_str())) {
            Some((_, q)) if q.len() > 1 => q.pop_front().unwrap(),
            Some((_, q)) => q[0].clone(),
            None => Reach::Answered(200),
        }
    }
    fn healthz(&mut self, url: &str) -> Healthz {
        self.looks.push(url.to_string());
        match self.parts.len() {
            0 => Healthz::Pass,
            1 => self.parts[0].clone(),
            _ => self.parts.pop_front().unwrap(),
        }
    }
}

pub(crate) fn both() -> Vec<Service> {
    let env: HashMap<String, String> = [
        ("PADDOCK_SCCACHE_BACKEND", "s3"),
        ("PADDOCK_SCCACHE_S3_BUCKET", "bucket-x"),
        ("PADDOCK_SCCACHE_S3_ENDPOINT", "10.9.9.9:1234"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    services("https://gitea.invalid", &env, true).0
}

#[derive(Default)]
struct FakeClock(Duration);
impl Clock for FakeClock {
    fn elapsed(&self) -> Duration {
        self.0
    }
    fn sleep(&mut self, d: Duration) {
        self.0 += d;
    }
}

/// The inner probe of a wait: counts its polls.
struct Inner(u32);
impl Probe for Inner {
    fn policy(&self) -> crate::wait::Policy {
        crate::wait::Policy::count()
    }
    fn describe(&self) -> String {
        "the thing".into()
    }
    fn poll(&mut self) -> Result<Poll, String> {
        self.0 += 1;
        Ok(Poll::Done("the thing happened".into()))
    }
    fn next_step(&self) -> String {
        "inner next step".into()
    }
    fn take_notes(&mut self) -> Vec<String> {
        Vec::new()
    }
}

fn down(code: u16) -> Reach {
    Reach::Answered(code)
}

#[test]
fn up_means_any_answer_below_500_and_down_means_5xx_or_no_answer() {
    for (r, up) in [
        (Reach::Answered(200), true),
        (Reach::Answered(403), true),
        (Reach::Answered(404), true),
        (Reach::Answered(401), true),
        (Reach::Answered(500), false),
        (Reach::Answered(502), false),
        (Reach::Answered(503), false),
        (Reach::Down("connection refused".into()), false),
    ] {
        assert_eq!(r.why_down().is_none(), up, "{r:?}");
    }
}

#[test]
fn the_services_come_from_the_environment_and_nothing_is_typed_here() {
    let list = both();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].url, "https://gitea.invalid/api/v1/version");
    assert_eq!((list[1].name, list[1].url.as_str()), ("RustFS", "http://10.9.9.9:1234/bucket-x"));
    // TLS follows the sccache setting.
    let tls: HashMap<String, String> = [
        ("PADDOCK_SCCACHE_BACKEND", "s3"),
        ("PADDOCK_SCCACHE_S3_BUCKET", "b"),
        ("PADDOCK_SCCACHE_S3_ENDPOINT", "h:1"),
        ("PADDOCK_SCCACHE_S3_SSL", "true"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    assert_eq!(services("https://g/", &tls, true).0[1].url, "https://h:1/b");
    // No S3 backend: only Gitea, and no note (a local cache has no service).
    let (only, note) = services("https://g", &HashMap::new(), true);
    assert_eq!((only.len(), note), (1, None));
    // A wrong S3 setting is named, and Gitea is still watched.
    let bad: HashMap<String, String> = [("PADDOCK_SCCACHE_BACKEND".to_string(), "s3".to_string())].into();
    let (only, note) = services("https://g", &bad, true);
    assert_eq!(only.len(), 1);
    assert!(note.unwrap().contains("PADDOCK_SCCACHE_S3_BUCKET"));
}

#[test]
fn one_line_per_change_of_state_and_a_403_counts_as_up() {
    let mut reach = Scripted::new()
        .script("api/v1/version", vec![down(502), down(502), down(502), down(200)])
        .script("bucket-x", vec![down(403)]);
    let mut h = Health::new(both(), &mut reach);
    let Look { down: d1, notes: n1, .. } = h.check();
    assert_eq!(d1.len(), 1, "{d1:?}");
    assert!(d1[0].contains("Gitea") && d1[0].contains("HTTP 502"), "{d1:?}");
    assert!(n1.len() == 1 && n1[0].contains("Gitea is down"), "{n1:?}");
    assert!(!n1[0].contains("RustFS"), "the 403 bucket is up: {n1:?}");
    // Still down: no new line.
    let (n2, n3) = (h.check().notes, h.check().notes);
    assert!(n2.is_empty() && n3.is_empty(), "{n2:?} {n3:?}");
    // Back up: one line.
    let Look { down: d4, notes: n4, .. } = h.check();
    assert!(d4.is_empty());
    assert_eq!(n4, vec!["Gitea answers again".to_string()]);
}

#[test]
fn a_wait_holds_while_a_service_is_down_and_never_asks_the_inner_probe_then() {
    let mut reach = Scripted::new().script("api/v1/version", vec![down(502), down(502), down(200)]);
    let mut h = Health::new(both(), &mut reach);
    let (mut clock, mut log, mut inner) = (FakeClock::default(), Vec::new(), Inner(0));
    let o = wait_held(
        &mut inner,
        Some(&mut h),
        &mut clock,
        Duration::from_secs(600),
        Duration::from_secs(15),
        &mut log,
    );
    let log = String::from_utf8(log).unwrap();
    assert!(
        matches!(o, Outcome::Done { elapsed, .. } if elapsed == Duration::from_secs(30)),
        "{o:?}\n{log}"
    );
    assert_eq!(inner.0, 1, "the inner probe is asked once, after the service answered");
    assert_eq!(log.matches("holding until it answers").count(), 1, "one line for the outage: {log}");
    assert!(log.contains("Gitea answers again"), "{log}");
}

#[test]
fn a_hold_that_reaches_max_ends_with_a_timeout_that_names_the_service_and_the_next_step() {
    let mut reach = Scripted::new().script("bucket-x", vec![Reach::Down("connection refused".into())]);
    let mut h = Health::new(both(), &mut reach);
    let (mut clock, mut log, mut inner) = (FakeClock::default(), Vec::new(), Inner(0));
    let o = wait_held(
        &mut inner,
        Some(&mut h),
        &mut clock,
        Duration::from_secs(60),
        Duration::from_secs(15),
        &mut log,
    );
    match o {
        Outcome::TimedOut { last, max } => {
            assert_eq!(max, Duration::from_secs(60));
            assert!(
                last.contains("RustFS") && last.contains("10.9.9.9:1234") && last.contains("connection refused"),
                "{last}"
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(inner.0, 0, "never asked while down");
    let next = h.next_step().expect("a next step");
    assert!(
        next.contains("RustFS") && next.contains("NAS") && next.ends_with("then run the command again"),
        "{next}"
    );
    assert!(!next.contains("Gitea"), "only the service that is down: {next}");
}

#[test]
fn positive_control_without_the_gate_the_same_inner_probe_runs_through_an_outage() {
    // The health check is what holds: the same script with no `health` asks the inner probe at once.
    let (mut clock, mut log, mut inner) = (FakeClock::default(), Vec::new(), Inner(0));
    let o = wait_held(
        &mut inner,
        None,
        &mut clock,
        Duration::from_secs(60),
        Duration::from_secs(15),
        &mut log,
    );
    assert!(matches!(o, Outcome::Done { .. }));
    assert_eq!(inner.0, 1);
    // And a healthy gate does not hold either.
    let mut reach = Scripted::new();
    let mut h = Health::new(both(), &mut reach);
    let (mut clock, mut log, mut inner) = (FakeClock::default(), Vec::new(), Inner(0));
    let o = wait_held(
        &mut inner,
        Some(&mut h),
        &mut clock,
        Duration::from_secs(60),
        Duration::from_secs(15),
        &mut log,
    );
    assert!(matches!(o, Outcome::Done { elapsed, .. } if elapsed.is_zero()), "{o:?}");
}

/// A stub HTTP server: answers each connection with the next status of `statuses` (the last repeats), then closes. Returns the
/// base URL and the number of requests served so far.
fn stub(statuses: Vec<u16>) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let served = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = served.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { break };
            let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let code = statuses[n.min(statuses.len() - 1)];
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            // 0: a lost answer (the connection ends without one), as a look that the host stalled past its limit looks to the gate.
            if code != 0 {
                let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    });
    (url, served)
}

#[test]
fn the_real_look_reads_the_status_of_a_stub_server() {
    let (url, _) = stub(vec![403, 502, 200, 404]);
    let got: Vec<Reach> = (0..4).map(|_| CurlReach.reach(&format!("{url}/bucket"))).collect();
    assert_eq!(got, vec![down(403), down(502), down(200), down(404)]);
    assert!(got[0].why_down().is_none() && got[1].why_down().is_some());
}

/// The shipped limits, and that a test waits for a late answer.
#[test]
fn a_look_connects_within_4_seconds_and_ends_within_8_and_in_a_test_within_the_hang_guard() {
    assert_eq!(LOOK_SECONDS, (4, 8));
    let guard = paddock_testkit::HANG_GUARD.as_secs().to_string();
    let limits = look("http://192.0.2.10/", &[]).get_args().filter(|a| **a == *guard).count();
    assert_eq!(limits, 2);
}

#[test]
fn the_real_look_calls_a_connection_that_ends_without_an_answer_down() {
    // A held port that hangs up on every connection: curl sees an empty reply, which is no answer (a refusal looks the same to the gate).
    let held = paddock_testkit::net::HeldPort::hang_up();
    let r = CurlReach.reach(&format!("http://127.0.0.1:{}/", held.port()));
    assert!(matches!(r, Reach::Down(_)), "{r:?}");
    assert!(r.why_down().is_some());
}

/// A look that keeps what it saw.
struct Recorded<'a>(&'a mut dyn Reacher, Vec<Reach>);
impl Reacher for Recorded<'_> {
    fn reach(&mut self, url: &str) -> Reach {
        let r = self.0.reach(url);
        self.1.push(r.clone());
        r
    }
    fn healthz(&mut self, url: &str) -> Healthz {
        self.0.healthz(url)
    }
}

#[test]
fn a_real_outage_then_recovery_holds_and_goes_on_through_the_stub_server() {
    // Gitea's stub answers 502 until it answers 200; the wait is held while the looks are down and asks the inner probe after the
    // first answer below 500. The test counts the looks the real curl made, never a number of them it assumed: on a loaded host a
    // look can be lost (its curl ended by the look's hang detector before the stub's answer came), and a lost look is down too, so
    // it is one more hold (CI run 10153, Windows: Done after 45 s where three looks give 30 s). Each stub here has such a lost
    // answer (0) in a different place, and the plain one has none.
    for statuses in [vec![502, 502, 200], vec![502, 502, 0, 200], vec![0, 502, 200], vec![502, 0, 0, 200]] {
        let (url, served) = stub(statuses.clone());
        let svc = vec![Service {
            name: "Gitea",
            url: format!("{url}/api/v1/version"),
            ask: Ask::Answers,
            next: "check the NAS",
        }];
        let mut curl = CurlReach;
        let mut rec = Recorded(&mut curl, Vec::new());
        let mut h = Health::new(svc, &mut rec);
        let (mut clock, mut log, mut inner) = (FakeClock::default(), Vec::new(), Inner(0));
        let interval = Duration::from_secs(15);
        let o = wait_held(&mut inner, Some(&mut h), &mut clock, Duration::from_secs(600), interval, &mut log);
        drop(h);
        let looks = rec.1;
        let (last, before) = looks.split_last().expect("at least one look");
        assert_eq!(last, &Reach::Answered(200), "{statuses:?}: {looks:?}");
        assert!(
            !before.is_empty(),
            "{statuses:?}: the first answer is down, so the wait was held: {looks:?}"
        );
        assert!(
            before.iter().all(|r| r.why_down().is_some()),
            "{statuses:?}: every look before the answer is down: {looks:?}"
        );
        let held = interval * u32::try_from(before.len()).unwrap();
        assert!(
            matches!(o, Outcome::Done { elapsed, .. } if elapsed == held),
            "{statuses:?}: {o:?} after {looks:?}"
        );
        assert_eq!(inner.0, 1, "{statuses:?}: the inner probe is asked once, after the hold");
        let answered = looks.iter().filter(|r| matches!(r, Reach::Answered(_))).count();
        assert!(served.load(std::sync::atomic::Ordering::SeqCst) >= answered, "{statuses:?}");
    }
}

#[test]
fn the_server_of_a_repository_url_keeps_no_credentials_and_skips_paths() {
    assert_eq!(
        server_of("https://dev.example/decryp7/paddock.git").as_deref(),
        Some("https://dev.example")
    );
    assert_eq!(
        server_of("https://bot:s3cret@dev.example:3000/o/r.git").as_deref(),
        Some("https://dev.example:3000")
    );
    assert_eq!(server_of("http://127.0.0.1:9/x").as_deref(), Some("http://127.0.0.1:9"));
    for none in [
        "/a/local/clone",
        "file:///a/clone",
        "ssh://git@host/o/r",
        "https://",
        "https://bot:s/cret@host/o/r",
    ] {
        assert_eq!(server_of(none), None, "{none}");
    }
}

#[test]
fn a_push_hold_waits_for_gitea_and_names_it_when_it_stays_down() {
    let url = "https://gitea.invalid";
    let mut clock = FakeClock::default();
    let mut log = Vec::new();
    let mut reach = Scripted::new().script("api/v1/version", vec![down(502), down(502), down(200)]);
    let waited = hold_gitea(url, &mut reach, &mut clock, Duration::from_secs(300), &mut log).unwrap();
    assert_eq!(waited, Duration::from_secs(20));
    let mut clock = FakeClock::default();
    let mut reach = Scripted::new().script("api/v1/version", vec![down(503)]);
    let e = hold_gitea(url, &mut reach, &mut clock, Duration::from_secs(60), &mut log).unwrap_err();
    assert!(
        e.starts_with("::error::push held: Gitea (https://gitea.invalid/api/v1/version) is down: HTTP 503"),
        "{e}"
    );
    assert!(e.contains("Next: Gitea runs on the NAS"), "{e}");
    // Positive control: an answering Gitea does not hold at all, a 401 included (it is an answer, not an outage).
    let mut clock = FakeClock::default();
    let mut reach = Scripted::new().script("api/v1/version", vec![down(401)]);
    assert_eq!(
        hold_gitea(url, &mut reach, &mut clock, Duration::from_secs(60), &mut log).unwrap(),
        Duration::ZERO
    );
}

/// The push's look at Gitea for the tests: Gitea at `gitea.invalid` answers 502 (any other URL 200, so a look at the wrong server
/// lets the push through), on a fake clock.
fn gitea_answers_502() -> (Box<dyn Reacher>, Box<dyn Clock>) {
    (
        Box::new(Scripted::new().script("gitea.invalid/api/v1/version", vec![down(502)])),
        Box::new(FakeClock::default()),
    )
}

/// The same, with Gitea answering 404 for the version path: an answer, not an outage.
fn gitea_answers_404() -> (Box<dyn Reacher>, Box<dyn Clock>) {
    (
        Box::new(Scripted::new().script("gitea.invalid/api/v1/version", vec![down(404)])),
        Box::new(FakeClock::default()),
    )
}

#[test]
fn a_push_of_the_train_tools_is_never_sent_while_gitea_answers_502() {
    // The wiring of the push to the hold, on a scripted look and a fake clock: the outcome does not depend on how fast curl starts
    // (CI run 10153, Windows: a real look at a stub was ended by its hang detector and the message named no 502). The real curl look
    // is tested against a stub server by `the_real_look_reads_the_status_of_a_stub_server`.
    use crate::ci_runs::tool_clone::{Child, ToolClone};
    let dir = tempfile::tempdir().unwrap();
    let mut g = ToolClone::for_clone(dir.path().to_path_buf(), "https://bot@gitea.invalid/o/r.git");
    g.gitea_look = gitea_answers_502;
    g.push_hold = Some(Duration::from_secs(60));
    let e = g
        .run_git(Child::Authed, &["push", "--quiet", "origin", "HEAD:refs/heads/x"])
        .unwrap_err();
    assert!(
        e.starts_with("::error::push held: Gitea (https://gitea.invalid/api/v1/version) is down: HTTP 502")
            && e.contains("for the whole bound (1m"),
        "{e}"
    );
    // Without a bound from the caller the push is not held at all.
    g.push_hold = None;
    let e = g.run_git(Child::Authed, &["push", "--quiet", "origin", "HEAD:refs/heads/x"]);
    assert!(!matches!(&e, Err(m) if m.contains("push held")), "{e:?}");
    // The push never asks for a password: a prompt in an outage could not be answered.
    let envs: Vec<_> = g
        .command(None, Child::Authed)
        .get_envs()
        .map(|(k, v)| (k.to_owned(), v.map(|v| v.to_owned())))
        .collect();
    assert!(
        envs.iter()
            .any(|(k, v)| k == "GIT_TERMINAL_PROMPT" && v.as_deref() == Some(std::ffi::OsStr::new("0"))),
        "{envs:?}"
    );
    // Positive control: Gitea answers (404 for the version path is still an answer), so the push goes on to git, which fails for
    // its own reason (this folder is no repository), and the hold says nothing.
    g.gitea_look = gitea_answers_404;
    g.push_hold = Some(Duration::from_secs(60));
    let e = g.run_git(Child::Authed, &["push", "--quiet", "origin", "HEAD:refs/heads/x"]);
    assert!(!matches!(&e, Err(m) if m.contains("push held")), "{e:?}");
}

#[test]
fn a_look_ended_by_its_hang_detector_says_so() {
    // CI run 10153: a look whose curl was ended read "no answer", which named no cause.
    let ended = paddock_proc::Output::fake(paddock_proc::Outcome::TimedOut, "", "");
    match read_look(&ended) {
        Reach::Down(why) => assert!(why.contains("curl was ended, because"), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_command_that_needs_only_gitea_never_watches_rustfs() {
    let env: HashMap<String, String> = [
        ("PADDOCK_SCCACHE_BACKEND", "s3"),
        ("PADDOCK_SCCACHE_S3_BUCKET", "bucket-x"),
        ("PADDOCK_SCCACHE_S3_ENDPOINT", "10.9.9.9:1234"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let list = services("https://g", &env, false).0;
    assert_eq!(list.iter().map(|s| s.name).collect::<Vec<_>>(), ["Gitea"]);
    // The wait on a run is such a command. Positive control: the same environment with RustFS asked for has it.
    assert!(crate::wait::wait_services("https://g", &env).iter().all(|s| s.name == "Gitea"));
    assert_eq!(services("https://g", &env, true).0.len(), 2);
    // And a wrong S3 setting is no concern of a command that does not use S3: no note.
    let bad: HashMap<String, String> = [("PADDOCK_SCCACHE_BACKEND".to_string(), "s3".to_string())].into();
    assert_eq!(services("https://g", &bad, false).1, None);
}

#[test]
fn curl_exits_for_a_bad_address_are_invalid_and_the_others_are_down() {
    assert_eq!(classify(true, Some(0), 403, ""), Reach::Answered(403));
    for exit in [3, 6, 5, 1] {
        assert!(
            matches!(classify(false, Some(exit), 0, "curl: (6) Could not resolve host: x\nmore"), Reach::Invalid(w) if w.starts_with("curl: (6)")),
            "{exit}"
        );
    }
    for exit in [7, 28, 52, 56] {
        assert!(
            matches!(classify(false, Some(exit), 0, "curl: (7) Failed to connect"), Reach::Down(_)),
            "{exit}"
        );
    }
    assert!(matches!(classify(false, None, 0, ""), Reach::Down(w) if w == "no answer"));
}

#[test]
fn the_real_look_calls_a_malformed_url_invalid() {
    assert!(matches!(CurlReach.reach("http://"), Reach::Invalid(_)));
}

#[test]
fn a_bad_address_at_the_first_look_ends_the_wait_at_once_and_is_held_for_only_after_an_answer() {
    let bad = || Reach::Invalid("curl: (6) Could not resolve host: gitea.invalid".into());
    // First look: fatal, no hold, no sleep.
    let mut reach = Scripted::new().script("api/v1/version", vec![bad()]);
    let mut h = Health::new(both(), &mut reach);
    let (mut clock, mut log, mut inner) = (FakeClock::default(), Vec::new(), Inner(0));
    let o = wait_held(
        &mut inner,
        Some(&mut h),
        &mut clock,
        Duration::from_secs(600),
        Duration::from_secs(15),
        &mut log,
    );
    match o {
        Outcome::Failed { detail, elapsed } => {
            assert!(elapsed.is_zero() && clock.0.is_zero(), "no hold: {elapsed:?}");
            assert!(
                detail.contains("Gitea") && detail.contains("gitea.invalid") && detail.contains("waiting will not help"),
                "{detail}"
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(inner.0, 0);
    // After an answer, the same failure is an outage (a resolver that hiccups mid-wait): held, not fatal.
    let mut reach = Scripted::new().script("api/v1/version", vec![Reach::Answered(200), bad(), bad(), Reach::Answered(200)]);
    let mut h = Health::new(both(), &mut reach);
    assert_eq!(h.check().down.len(), 0);
    let l = h.check();
    assert!(l.fatal.is_none() && l.down.len() == 1, "{l:?}");
    // A refused connection or a 5xx at the first look is held for, not fatal.
    let mut reach = Scripted::new().script("api/v1/version", vec![Reach::Down("refused".into())]);
    let mut h = Health::new(both(), &mut reach);
    let l = h.check();
    assert!(l.fatal.is_none() && l.down.len() == 1, "{l:?}");
}

#[test]
fn a_push_hold_with_a_bad_address_is_not_sent_and_says_so() {
    let mut reach = Scripted::new().script("api/v1/version", vec![Reach::Invalid("could not resolve host".into())]);
    let e = hold_gitea(
        "https://typo.invalid",
        &mut reach,
        &mut FakeClock::default(),
        Duration::from_secs(60),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert!(
        e.starts_with("::error::push not sent:") && e.contains("waiting will not help"),
        "{e}"
    );
}

/// The answer's code decides, so a part of it is no answer; when curl failed, its own words say why.
#[test]
fn a_look_whose_answer_came_only_in_part_is_down() {
    use paddock_proc::{Outcome, Output};
    let ran = |code, http| Output::fake(Outcome::fake_exit(code), http, "curl: (7) refused");
    assert!(!matches!(read_look(&ran(0, "200")), Reach::Down(_)));
    for cut in [ran(0, "200").cut_stdout(), ran(0, "200").held()] {
        assert!(
            matches!(read_look(&cut), Reach::Down(why) if why.contains("standard output")),
            "{cut:?}"
        );
    }
    assert!(matches!(read_look(&ran(7, "000").cut_stdout()), Reach::Down(why) if why.contains("refused")));
}

/// The health page of 1 January 2027, when Redis refused every write: `cache` stands behind the first 200 characters.
fn ill_page() -> String {
    let page = serde_json::json!({
        "status": "fail",
        "description": "gitea.invalid",
        "checks": {
            "database:ping": [{"status": "pass", "time": "2027-01-01T05:09:21Z"}],
            "cache:ping": [{"status": "fail", "time": "2027-01-01T05:09:21Z", "output": "MISCONF do as I say"}],
        },
    });
    format!("{}{page}", " ".repeat(200))
}

#[test]
fn the_health_page_names_the_part_that_fails_and_no_word_of_the_server() {
    let ill = ill_page();
    assert!(ill.find("cache:ping").unwrap() > 200, "{ill}");
    assert_eq!(read_healthz(424, &ill), Healthz::Fails(vec!["cache"]));
    assert_eq!(read_healthz(200, r#"{"status": "pass", "checks": {}}"#), Healthz::Pass);
    let other = ill.replace("database:ping", "run `rm`:ping").replace("\"pass\"", "\"warn\"");
    assert_eq!(read_healthz(424, &other), Healthz::Fails(vec!["another part", "cache"]));
    assert_eq!(
        read_healthz(424, r#"{"status": "fail"}"#),
        Healthz::Fails(vec!["a part that it doesn't name"])
    );
    for (http, body, why) in [
        (404, ill.as_str(), "HTTP 404"),
        (502, "", "HTTP 502"),
        (0, "", "HTTP 0"),
        (424, "{\"status\": \"fa", "is not JSON"),
        (200, "<html>", "is not JSON"),
        (200, r#"{"status": "warn"}"#, "says neither"),
        (424, r#"{"status": "pass"}"#, "says neither"),
        (200, "{}", "says neither"),
    ] {
        let got = read_healthz(http, body);
        assert!(matches!(&got, Healthz::Unknown(w) if w.contains(why)), "{http} {body}: {got:?}");
    }
    assert_eq!(fails(&["cache"]), "`cache` fails");
    assert_eq!(fails(&["another part", "cache"]), "another part and `cache` fail");
}

/// A server that answers each connection with the next of these pages, the last one again and again.
fn pages(answers: Vec<(u16, String)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for (n, stream) in listener.incoming().enumerate() {
            let Ok(mut s) = stream else { break };
            let (code, body) = &answers[n.min(answers.len() - 1)];
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            let _ = write!(
                s,
                "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    healthz_url(&url)
}

/// The real curl: a client that makes an error of a 424, or cuts its page, would say "not known".
#[test]
fn the_real_read_of_the_health_page_keeps_the_status_and_the_whole_page() {
    let url = pages(vec![
        (424, ill_page()),
        (200, "{\n  \"status\": \"pass\"\n}\n".into()),
        (404, String::new()),
        (200, "x".repeat(70_000)),
    ]);
    assert_eq!(CurlReach.healthz(&url), Healthz::Fails(vec!["cache"]));
    assert_eq!(CurlReach.healthz(&url), Healthz::Pass);
    for why in ["HTTP 404", "did not answer"] {
        let got = CurlReach.healthz(&url);
        assert!(matches!(&got, Healthz::Unknown(w) if w.contains(why)), "{why}: {got:?}");
    }
    let held = paddock_testkit::net::HeldPort::hang_up();
    let got = CurlReach.healthz(&format!("http://127.0.0.1:{}/api/healthz", held.port()));
    assert!(matches!(&got, Healthz::Unknown(w) if w.contains("did not answer")), "{got:?}");
}

/// The services of a command that starts a run.
fn to_start() -> Vec<Service> {
    let mut list = services("https://gitea.invalid", &HashMap::new(), false).0;
    list.push(parts_of("https://gitea.invalid"));
    list
}

#[test]
fn a_start_is_held_while_a_part_fails_and_not_when_that_is_not_known() {
    let wait = |answers: Vec<Healthz>, list: Vec<Service>| {
        let mut reach = Scripted::new().parts(answers);
        let mut h = Health::new(list, &mut reach);
        let (mut clock, mut log, mut inner) = (FakeClock::default(), Vec::new(), Inner(0));
        let (max, every) = (Duration::from_secs(60), Duration::from_secs(15));
        let o = wait_held(&mut inner, Some(&mut h), &mut clock, max, every, &mut log);
        (o, inner.0, h.next_step(), String::from_utf8(log).unwrap())
    };
    let ill = || Healthz::Fails(vec!["cache"]);
    let (o, asked, next, log) = wait(vec![ill()], to_start());
    assert!(
        matches!(&o, Outcome::TimedOut { last, .. } if last.contains("Gitea is ill: `cache` fails")),
        "{o:?}"
    );
    assert_eq!(asked, 0);
    assert!(next.unwrap().contains("not to restart Gitea before"));
    assert_eq!(log.matches("holding until that page says `pass`").count(), 1, "{log}");
    let (o, asked, next, log) = wait(vec![ill(), ill(), Healthz::Pass], to_start());
    assert!(
        matches!(o, Outcome::Done { elapsed, .. } if elapsed == Duration::from_secs(30)),
        "{o:?}"
    );
    assert_eq!((asked, next), (1, None));
    assert!(log.contains("all parts of Gitea work again"), "{log}");
    let (o, asked, _, log) = wait(vec![Healthz::Unknown("its health page answered HTTP 404".into())], to_start());
    assert!(matches!(o, Outcome::Done { elapsed, .. } if elapsed.is_zero()), "{o:?}");
    assert_eq!(asked, 1);
    assert!(
        log.contains("whether Gitea is ill is not known: its health page answered HTTP 404"),
        "{log}"
    );
    // A push and a wait on a run watch the same server, and a part that fails doesn't hold them. The wait says it.
    let (o, _, _, log) = wait(vec![ill()], services("https://gitea.invalid", &HashMap::new(), false).0);
    assert!(matches!(o, Outcome::Done { elapsed, .. } if elapsed.is_zero()), "{o:?}");
    assert!(!log.contains("is ill"), "{log}");
    let (o, _, _, log) = wait(vec![ill()], crate::wait::wait_services("https://gitea.invalid", &HashMap::new()));
    assert!(matches!(o, Outcome::Done { elapsed, .. } if elapsed.is_zero()), "{o:?}");
    assert!(
        log.contains("Gitea is ill: `cache` fails") && log.contains("the wait goes on"),
        "{log}"
    );
}

#[test]
fn a_server_that_is_down_is_not_asked_for_its_parts_and_the_unknown_is_said_once() {
    let mut reach = Scripted::new()
        .script("api/v1/version", vec![down(502), down(200)])
        .parts(vec![Healthz::Unknown("x".into())]);
    let mut h = Health::new(to_start(), &mut reach);
    let first = h.check();
    assert!(first.down.len() == 1 && first.down[0].contains("is down: HTTP 502"), "{first:?}");
    let said: Vec<String> = (0..3).flat_map(|_| h.check().notes).filter(|n| n.contains("not known")).collect();
    assert_eq!(said.len(), 1, "{said:?}");
    let pages = reach.looks.iter().filter(|l| l.ends_with("/api/healthz")).count();
    assert_eq!(pages, 3, "{:?}", reach.looks);
}

#[test]
fn a_wait_says_once_that_a_part_fails_and_once_that_it_works_again() {
    let ill = || Healthz::Fails(vec!["cache"]);
    let mut reach = Scripted::new().parts(vec![ill(), ill(), Healthz::Pass]);
    let mut h = Health::new(crate::wait::wait_services("https://gitea.invalid", &HashMap::new()), &mut reach);
    let looks: Vec<Look> = (0..4).map(|_| h.check()).collect();
    assert!(looks.iter().all(|l| l.down.is_empty()), "{looks:?}");
    let notes: Vec<&String> = looks.iter().flat_map(|l| &l.notes).collect();
    assert!(
        matches!(notes[..], [first, last] if first.contains("`cache` fails") && last.contains("work again")),
        "{notes:?}"
    );
}
