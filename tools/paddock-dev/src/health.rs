//! The health gate of the tools that talk to the CI server: hold while Gitea or the shared cache (RustFS) is down.
//!
//! On 2026-11-20 a restart of the NAS took Gitea (HTTP 502) and RustFS down in the middle of a release: a push got a 401 that
//! erased a git login, and a cache trial failed with nothing to say why. A command that was about to dispatch a run or was
//! waiting for one now looks at both services first and **holds** (it does not fail) while either is down, up to the command's
//! own `--max`, and ends with one `::error::` that names the service and the next step.
//!
//! - **Gitea** answers `GET <server>/api/v1/version`.
//! - **RustFS** answers on its S3 endpoint: an unauthenticated GET of the bucket URL. The endpoint, bucket and TLS setting are the
//!   sccache settings (`PADDOCK_SCCACHE_S3_*`, [`crate::local_sccache::backend`]), never typed here. A command holds on a service
//!   only when it needs it: the dispatch, the wait on a run and the pushes read or write Gitea only, so none of them watches
//!   RustFS (a command that compiles through the cache would ask for it with [`services`]'s `rustfs` flag).
//!
//! **An address that can never work** (a malformed URL, a name that does not resolve: a wrong `--server`) is an error at the first
//! look, not a hold; it is held for only after the service has answered once.
//!
//! **Up** means any HTTP answer below 500 (a 403 from the bucket is a live server that wants a key); **down** is a connection
//! error, a timeout or a 5xx. **Ill** is a Gitea that answers while a part of it fails (`GET <server>/api/healthz`, roadmap 2039): on 1 January
//! 2027 its cache refused every write, and no waiting job was released for half an hour. A command that starts a run holds then too, because
//! the run would stand still; a push and a wait go on. Whether the server is ill can be "not known": that holds nothing and is said once. A [`Held`] probe wraps the probe of a wait: while a service is down it does not poll the inner
//! probe at all (a 502 is not "the run list could not be read"), says so once per change of state, and answers `Pending` so the
//! caller's `--max` still bounds the hold. The hold takes no capacity (ER-43): it is a poll every interval, with no slot, lock or
//! queue entry.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::wait::{Clock, Outcome, Poll, Probe, wait_for};
use paddock_ci_config::settings::PADDOCK_SCCACHE_BACKEND;
use paddock_env::hang_guard::at_most;
use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

/// What one look at a service found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// The server answered with this HTTP status.
    Answered(u16),
    /// No answer: a refused connection or a timeout, with the cause. A service that answered before is held for.
    Down(String),
    /// The address cannot be used at all: a malformed URL or a name that does not resolve (a wrong `--server`). Held for only after
    /// the service has answered once; at the first look it is an error at once, since no wait will ever change it.
    Invalid(String),
}

impl Reach {
    /// `None` when the service is up (any answer below 500), else why it is down.
    pub fn why_down(&self) -> Option<String> {
        match self {
            Reach::Answered(code) if *code < 500 => None,
            Reach::Answered(code) => Some(format!("HTTP {code}")),
            Reach::Down(why) | Reach::Invalid(why) => Some(why.clone()),
        }
    }
}

/// One look at a URL; the tests use a fake or a stub server.
pub trait Reacher {
    /// Asks `url` once and says how it answered. Never blocks for long.
    fn reach(&mut self, url: &str) -> Reach;
    /// Asks the health page `url` once and reads what it says.
    fn healthz(&mut self, url: &str) -> Healthz;
}

/// What the server says of its own parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Healthz {
    /// All of them work.
    Pass,
    /// These fail.
    Fails(Vec<&'static str>),
    /// It could not be asked, or the answer is none that we know; why.
    Unknown(String),
}

/// Where Gitea says how its parts are. It asks for no key.
pub fn healthz_url(server: &str) -> String {
    format!("{}/api/healthz", server.trim_end_matches('/'))
}

/// The parts that Gitea's health page names. Any other word of the server is not repeated.
const PARTS: [&str; 2] = ["database", "cache"];

/// What the health page's answer means. An ill server answers 424 with the reason in the body.
fn read_healthz(http: u16, body: &str) -> Healthz {
    if !matches!(http, 200 | 424) {
        return Healthz::Unknown(format!("its health page answered HTTP {http}"));
    }
    let page: serde_json::Value = match serde_json::from_str(body) {
        Ok(page) => page,
        Err(why) => return Healthz::Unknown(format!("its health page (HTTP {http}) is not JSON: {why}")),
    };
    match (http, page["status"].as_str()) {
        (200, Some("pass")) => Healthz::Pass,
        (_, Some("fail")) => {
            let ill = |looks: &serde_json::Value| looks.as_array().is_some_and(|l| l.iter().any(|one| one["status"] != "pass"));
            let of = |key: &str| {
                PARTS
                    .into_iter()
                    .find(|p| key.split(':').next() == Some(*p))
                    .unwrap_or("another part")
            };
            let mut parts: Vec<&'static str> = page["checks"]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, looks)| ill(looks))
                .map(|(key, _)| of(key))
                .collect();
            if parts.is_empty() {
                parts.push("a part that it doesn't name");
            }
            parts.sort_unstable();
            parts.dedup();
            Healthz::Fails(parts)
        }
        _ => Healthz::Unknown(format!(
            "its health page (HTTP {http}) says neither that it works nor that a part fails"
        )),
    }
}

/// The real look: `curl`, no credentials, no redirects followed, a few seconds at most, standard input closed.
pub struct CurlReach;

/// The longest one look may take to connect, and in all: a service that needs longer is not answering.
const LOOK_SECONDS: (u64, u64) = (4, 8);

impl Reacher for CurlReach {
    fn reach(&mut self, url: &str) -> Reach {
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        match paddock_proc::run_bounded(look(url, &["-o", null]), paddock_proc::Limits::hang_guarded()) {
            Err(e) => Reach::Down(format!("cannot run curl: {e}")),
            Ok(out) => read_look(&out),
        }
    }

    fn healthz(&mut self, url: &str) -> Healthz {
        // 64 KB: the page has 300 bytes.
        let limit = look(url, &["--max-filesize", "65536"]);
        let out = match paddock_proc::run_bounded(limit, paddock_proc::Limits::hang_guarded()) {
            Err(e) => return Healthz::Unknown(format!("curl can't be run: {e}")),
            Ok(out) => out,
        };
        if let Some(why) = out.unfinished() {
            return Healthz::Unknown(format!("curl {why}"));
        }
        if !out.success() {
            let why = classify(false, exit_code(&out), 0, &out.stderr().shown()).why_down();
            return Healthz::Unknown(format!("its health page did not answer: {}", why.unwrap_or_default()));
        }
        // The status stands on a line of its own after the page.
        match out.stdout().text() {
            Err(cut) => Healthz::Unknown(format!("its health page: {cut}")),
            Ok(text) => {
                let (body, http) = text.trim_end().rsplit_once('\n').unwrap_or(("", text.trim_end()));
                read_healthz(http.parse().unwrap_or(0), body)
            }
        }
    }
}

/// The curl of one look at `url`, with what becomes of the page.
fn look(url: &str, page: &[&str]) -> std::process::Command {
    let secs = |shipped| at_most(Duration::from_secs(shipped)).as_secs().to_string();
    let (connect, whole) = (secs(LOOK_SECONDS.0), secs(LOOK_SECONDS.1));
    let mut cmd = paddock_proc::command("curl");
    // clock: matter — how long one look takes; a server that is too slow for it is "down", and the wait looks again
    // `-q` first: no ~/.curlrc. No `--fail`: a 403 is an answer, and the status is what is asked for.
    cmd.args([
        "-q",
        "-sS",
        "-w",
        "\n%{http_code}",
        "--connect-timeout",
        &connect,
        "--max-time",
        &whole,
    ])
    .args(page)
    .args(["--url", url]);
    paddock_env::command::no_prompts(&mut cmd);
    cmd
}

/// What a curl look that ran means.
pub(crate) fn read_look(out: &paddock_proc::Output) -> Reach {
    if let Some(why) = out.unfinished() {
        // Curl's own `--max-time` never ended it. Down, so a wait holds and looks again.
        return Reach::Down(format!("curl {why}"));
    }
    let http = match out.stdout().text() {
        Ok(text) => text.trim().parse::<u16>().unwrap_or(0),
        Err(cut) if out.success() => return Reach::Down(cut.to_string()),
        // conformance: dropped-error — curl failed, so its exit code and error output say why
        Err(_) => 0,
    };
    classify(out.success(), exit_code(out), http, &out.stderr().shown())
}

fn exit_code(out: &paddock_proc::Output) -> Option<i32> {
    match out.outcome {
        paddock_proc::Outcome::Exited(s) => s.code(),
        _ => None,
    }
}

/// curl's own exit codes for an address that can never work: 1 unsupported protocol, 3 malformed URL, 5 and 6 a proxy or host that
/// does not resolve.
const INVALID_CURL_EXITS: [i32; 4] = [1, 3, 5, 6];

/// The parts that fail, as they are said.
pub fn fails(parts: &[&str]) -> String {
    let quoted = |p: &&str| if PARTS.contains(p) { format!("`{p}`") } else { (*p).to_string() };
    let verb = if parts.len() == 1 { "fails" } else { "fail" };
    format!("{} {verb}", parts.iter().map(quoted).collect::<Vec<_>>().join(" and "))
}

/// What a finished curl means: its HTTP status when it got one, else why there was none.
pub(crate) fn classify(success: bool, exit: Option<i32>, http: u16, stderr: &str) -> Reach {
    if success && http != 0 {
        return Reach::Answered(http);
    }
    let why = stderr
        .trim()
        .lines()
        .next()
        .filter(|l| !l.is_empty())
        .unwrap_or("no answer")
        .to_string();
    match exit {
        Some(c) if INVALID_CURL_EXITS.contains(&c) => Reach::Invalid(why),
        _ => Reach::Down(why),
    }
}

/// What a service is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Whether it answers.
    Answers,
    /// What its health page says of its parts. One that fails holds the command.
    Parts,
    /// The same, and one that fails is only said.
    PartsToSay,
}

/// A service the tools depend on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// Its name in messages: `Gitea` or `RustFS`.
    pub name: &'static str,
    /// The URL that is asked.
    pub url: String,
    /// What it is asked there.
    pub ask: Ask,
    /// What to do when it stays down.
    pub next: &'static str,
}

impl Service {
    /// It is down, or ill, and why.
    fn said(&self, why: &str) -> String {
        match self.ask {
            Ask::Answers => format!("{} ({}) is down: {why}", self.name, self.url),
            Ask::Parts | Ask::PartsToSay => format!("{} is ill: {why} ({}). Waiting jobs may not start", self.name, self.url),
        }
    }
}

/// Gitea's own parts, for a command that starts a run.
pub fn parts_of(server: &str) -> Service {
    Service {
        name: "Gitea",
        url: healthz_url(server),
        ask: Ask::Parts,
        next: "a program that Gitea uses fails (`cache` is Redis on the NAS): ask the user to repair that program first, and not to restart Gitea before, because it would not come up",
    }
}

/// The services a command needs: Gitea at `server`, and, only when `rustfs` (a command that compiles through the shared cache) and
/// the environment configures the S3 sccache backend (`PADDOCK_SCCACHE_BACKEND=s3`, [`crate::local_sccache::backend`]), RustFS. A
/// command that only reads Gitea (a dispatch, a wait on a run) never holds on RustFS: it does not need it. The second value is a
/// note when the S3 settings are wrong.
pub fn services(server: &str, env: &HashMap<String, String>, rustfs: bool) -> (Vec<Service>, Option<String>) {
    let mut list = vec![Service {
        name: "Gitea",
        url: format!("{}/api/v1/version", server.trim_end_matches('/')),
        ask: Ask::Answers,
        next: "Gitea runs on the NAS: check that the NAS is up and that the Gitea container answers (`curl -sI <url>`)",
    }];
    let mut note = None;
    if rustfs && env.get(PADDOCK_SCCACHE_BACKEND.name).map(|v| v.trim()) == Some("s3") {
        match crate::local_sccache::backend(env) {
            Ok(crate::local_sccache::Backend::S3(s)) => list.push(Service {
                name: "RustFS",
                url: format!("{}://{}/{}", if s.ssl { "https" } else { "http" }, s.endpoint, s.bucket),
                ask: Ask::Answers,
                next: "RustFS runs on the NAS: check that the NAS is up and that the RustFS container answers on its S3 port",
            }),
            Ok(_) => {}
            Err(e) => note = Some(format!("RustFS is not watched: {e}")),
        }
    }
    (list, note)
}

/// [`parts_of`] for a wait: the run may end all the same, so nothing is held.
pub fn parts_to_say(server: &str) -> Service {
    Service {
        ask: Ask::PartsToSay,
        ..parts_of(server)
    }
}

/// [`services`] for a command that starts a run: with Gitea's own parts ([`parts_of`]), the environment as it is, and a wrong S3 setting (asked
/// for only with `rustfs`) printed as a warning naming `who`.
pub fn real_services(server: &str, who: &str, rustfs: bool) -> Vec<Service> {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let (mut list, note) = services(server, &env, rustfs);
    list.push(parts_of(server));
    if let Some(note) = note {
        eprintln!("::warning::{who}: {note}");
    }
    list
}

/// The services and how to look at them, with the last state seen (for one line per change).
pub struct Health<'a> {
    services: Vec<Service>,
    reach: &'a mut dyn Reacher,
    /// Per service: why it was down at the last look (`None` up); `None` overall before the first look.
    last: Option<Vec<Option<String>>>,
    /// Per service: whether it has answered (any HTTP status) at least once.
    answered: Vec<bool>,
    /// Whether it was said that the state of the server's parts is not known: once.
    unknown_said: bool,
    /// Whether it was said that a part fails, for a service that holds nothing.
    ill_said: bool,
}

/// What one look at every service found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// The services that are down now (name, URL, cause).
    pub down: Vec<String>,
    /// One line per service that changed state since the last look.
    pub notes: Vec<String>,
    /// An address that can never work (a malformed URL, a name that does not resolve) at a service that never answered: no hold
    /// will help, so the wait ends at once with this text.
    pub fatal: Option<String>,
}

impl<'a> Health<'a> {
    /// Watches `services`, looking through `reach`.
    pub fn new(services: Vec<Service>, reach: &'a mut dyn Reacher) -> Health<'a> {
        let answered = vec![false; services.len()];
        Health {
            services,
            reach,
            last: None,
            answered,
            unknown_said: false,
            ill_said: false,
        }
    }

    /// Looks at every service once.
    pub fn check(&mut self) -> Look {
        let mut look = Look::default();
        let mut seen: Vec<Reach> = Vec::new();
        for s in &self.services {
            let found = match s.ask {
                Ask::Answers => self.reach.reach(&s.url),
                // A server that is down can't say how its parts are, and it is held for anyway.
                Ask::Parts | Ask::PartsToSay if seen.iter().any(|r| r.why_down().is_some()) => Reach::Answered(200),
                Ask::Parts | Ask::PartsToSay => match self.reach.healthz(&s.url) {
                    Healthz::Pass => {
                        if std::mem::take(&mut self.ill_said) {
                            look.notes.push(format!("all parts of {} work again", s.name));
                        }
                        Reach::Answered(200)
                    }
                    Healthz::Fails(parts) if s.ask == Ask::PartsToSay => {
                        if !std::mem::replace(&mut self.ill_said, true) {
                            look.notes
                                .push(format!("{}; the wait goes on. Next: {}", s.said(&fails(&parts)), s.next));
                        }
                        Reach::Answered(200)
                    }
                    Healthz::Fails(parts) => Reach::Down(fails(&parts)),
                    Healthz::Unknown(why) => {
                        if !std::mem::replace(&mut self.unknown_said, true) {
                            look.notes
                                .push(format!("whether {} is ill is not known: {why}; going on without it", s.name));
                        }
                        Reach::Answered(200)
                    }
                },
            };
            seen.push(found);
        }
        for (i, r) in seen.iter().enumerate() {
            if matches!(r, Reach::Answered(_)) {
                self.answered[i] = true;
            }
            if let (Reach::Invalid(why), false) = (r, self.answered[i]) {
                let s = &self.services[i];
                look.fatal = Some(format!(
                    "{} cannot be reached at {}: {why}. Check the address (a wrong --server, a typo in the host) or whether the DNS server (the NAS) is down; waiting will not help",
                    s.name, s.url
                ));
            }
        }
        let now: Vec<Option<String>> = seen.iter().map(Reach::why_down).collect();
        for (i, s) in self.services.iter().enumerate() {
            let before = self.last.as_ref().map(|l| l[i].is_some());
            match (&now[i], before) {
                (Some(why), None | Some(false)) => look.notes.push(match s.ask {
                    Ask::Answers => format!("{} is down ({why}) at {}; holding until it answers", s.name, s.url),
                    Ask::Parts | Ask::PartsToSay => format!("{}; holding until that page says `pass`", s.said(why)),
                }),
                (None, Some(true)) => look.notes.push(match s.ask {
                    Ask::Answers => format!("{} answers again", s.name),
                    Ask::Parts | Ask::PartsToSay => format!("all parts of {} work again", s.name),
                }),
                _ => {}
            }
        }
        look.down = self
            .services
            .iter()
            .zip(&now)
            .filter_map(|(s, w)| w.as_ref().map(|w| s.said(w)))
            .collect();
        self.last = Some(now);
        look
    }

    /// The names of the watched services: `Gitea`, or `Gitea or RustFS`.
    pub fn names(&self) -> String {
        let mut names: Vec<&str> = self.services.iter().map(|s| s.name).collect();
        names.dedup();
        names.join(" or ")
    }

    /// What is down as of the last look (empty when everything answered or nothing was looked at).
    pub fn down_now(&self) -> Vec<String> {
        let Some(last) = &self.last else { return Vec::new() };
        self.services
            .iter()
            .zip(last)
            .filter_map(|(s, w)| w.as_ref().map(|w| s.said(w)))
            .collect()
    }

    /// The next step for whatever is down as of the last look.
    pub fn next_step(&self) -> Option<String> {
        let last = self.last.as_ref()?;
        let steps: Vec<&str> = self
            .services
            .iter()
            .zip(last)
            .filter(|(_, w)| w.is_some())
            .map(|(s, _)| s.next)
            .collect();
        (!steps.is_empty()).then(|| format!("{}; then run the command again", steps.join("; and ")))
    }
}

/// A probe that holds while a service is down, then asks `inner`.
pub struct Held<'a, 'b> {
    inner: &'a mut dyn Probe,
    health: &'a mut Health<'b>,
    notes: Vec<String>,
    /// Whether the current run of failed looks has been named already ("server slow"): once per outage.
    slow_said: bool,
}

impl<'a, 'b> Held<'a, 'b> {
    /// Wraps `inner`.
    pub fn new(inner: &'a mut dyn Probe, health: &'a mut Health<'b>) -> Held<'a, 'b> {
        Held {
            inner,
            health,
            notes: Vec::new(),
            slow_said: false,
        }
    }
}

impl Probe for Held<'_, '_> {
    /// The inner probe's own policy: the gate holds, it does not change how failed looks are counted.
    fn policy(&self) -> crate::wait::Policy {
        self.inner.policy()
    }
    fn describe(&self) -> String {
        format!("{} (holding while {} is down)", self.inner.describe(), self.health.names())
    }
    fn poll(&mut self) -> Result<Poll, String> {
        let look = self.health.check();
        self.notes.extend(look.notes);
        if let Some(fatal) = look.fatal {
            return Ok(Poll::Failed(fatal));
        }
        if !look.down.is_empty() {
            // A hold is no answer: the inner look is not made and a run of failed looks before it is not ended.
            return Ok(Poll::Held(format!("{}; holding", look.down.join("; "))));
        }
        let looked = self.inner.poll();
        match &looked {
            // The services answer and the read fails: slow, not down (ER-27). One line per outage, from the one reader of the health.
            Err(e)
                if !self.slow_said && {
                    let policy = self.inner.policy();
                    policy.outlasts && !(policy.permanent)(e) && !(policy.few_looks)(e)
                } =>
            {
                self.slow_said = true;
                self.notes.push(format!(
                    "server slow: {} answers while the read failed; waiting for it with growing pauses",
                    self.health.names()
                ));
            }
            Ok(_) => self.slow_said = false,
            Err(_) => {}
        }
        looked
    }
    fn next_step(&self) -> String {
        self.health.next_step().unwrap_or_else(|| self.inner.next_step())
    }
    fn take_notes(&mut self) -> Vec<String> {
        // The gate's own lines, then the inner probe's (a held 401 shows in the real log).
        let mut notes = std::mem::take(&mut self.notes);
        notes.extend(self.inner.take_notes());
        notes
    }
}

/// [`wait_for`] over `probe`, held while a service of `health` is down (no `health`: exactly [`wait_for`]).
pub fn wait_held(
    probe: &mut dyn Probe,
    health: Option<&mut Health<'_>>,
    clock: &mut dyn Clock,
    max: Duration,
    interval: Duration,
    log: &mut dyn Write,
) -> Outcome {
    match health {
        Some(h) => wait_for(&mut Held::new(probe, h), clock, max, interval, log),
        None => wait_for(probe, clock, max, interval, log),
    }
}

/// `scheme://host[:port]` of an http(s) repository URL, without any user information (a token in a URL is never kept); `None` for
/// a path or another scheme (a `file://` clone has no server to ask), and when the host can't be told from a login.
pub fn server_of(url: &str) -> Option<String> {
    let (scheme, _) = url.split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    paddock_env::shown_host(url).map(|host| format!("{scheme}://{host}"))
}

/// How often [`hold_gitea`] looks while Gitea is down.
pub const PUSH_HOLD_INTERVAL: Duration = Duration::from_secs(10);

/// Holds until Gitea at `server` answers, at most `max` (the caller's own `--max`, never a bound of this module), before a push, so
/// the push is not sent into an outage and fails with a 502 nobody can read. `Ok(waited)` once it answers (zero when it did at
/// once); `Err` is the `::error::` text when it stayed down for `max` or its address can never work. One line per change of state
/// goes to `log`.
pub fn hold_gitea(
    server: &str,
    reach: &mut dyn Reacher,
    clock: &mut dyn Clock,
    max: Duration,
    log: &mut dyn Write,
) -> Result<Duration, String> {
    let (list, _) = services(server, &HashMap::new(), false);
    let mut health = Health::new(list, reach);
    match wait_held(
        &mut Ready("Gitea to answer"),
        Some(&mut health),
        clock,
        max,
        PUSH_HOLD_INTERVAL,
        log,
    ) {
        Outcome::Done { elapsed, .. } => Ok(elapsed),
        Outcome::Failed { detail, .. } => Err(format!("::error::push not sent: {detail}.")),
        _ => Err(format!(
            "::error::push held: {} for the whole bound ({}). Next: {}.",
            health.down_now().join("; "),
            crate::wait::fmt_duration(max),
            health.next_step().unwrap_or_else(|| "run the command again".into())
        )),
    }
}

/// A probe that is done at its first look: the wait is only the hold.
pub struct Ready(pub &'static str);

impl Probe for Ready {
    fn policy(&self) -> crate::wait::Policy {
        crate::wait::Policy::count()
    }
    fn describe(&self) -> String {
        self.0.to_string()
    }
    fn poll(&mut self) -> Result<Poll, String> {
        Ok(Poll::Done("answering".into()))
    }
    fn next_step(&self) -> String {
        "run the command again".into()
    }
    fn take_notes(&mut self) -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
pub(crate) mod tests;
