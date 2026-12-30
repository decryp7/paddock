// ci-runs-reader: names the address of a sent file; it reads no run
//! Sends one file to the run of the job that this program runs in, as the file itself: the server's artifact action can only make zips, and a
//! zip doesn't open in a browser.
//!
//! Four requests of the server's artifact service, version 4 (Gitea 28.5: `routers/api/actions/artifactsv4.go`): `CreateArtifact` with the
//! job's own token answers the address for the bytes, the bytes go there and then the list of their blocks, and `FinalizeArtifact` closes the
//! upload. With a kind such as `text/html` the server shows the file at `<repository>/actions/runs/<run>/artifacts/<name>`.
//!
//! All of them may be repeated, also with other bytes: the same name is the same artifact, the one block is named by the SHA-256 of its bytes,
//! and the list names that block alone. So a block that an upload left behind when it was cut is never looked at.

use crate::packages::net::{CurlNet, Net, NoReply, Reply};
use crate::wait::Clock;
use paddock_secrets::Secret;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::Duration;

/// Why the run doesn't have the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotKept(pub String);

impl std::fmt::Display for NotKept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the run did not get the file: {}", self.0)
    }
}

/// The pause before the second try; each one after it is twice as long.
const FIRST_PAUSE: Duration = Duration::from_secs(2);
/// No try begins later than this, and the pauses are together no longer. A server that is away for longer costs this one file: the job that
/// sends it has ten minutes, and has to be able to say why the file is missing.
const TRIES_WITHIN: Duration = Duration::from_secs(2 * 60);

/// The run of this job, and what the server lets the job send to it.
pub struct ThisRun {
    /// Where the artifact service answers.
    service: String,
    run: String,
    /// `Bearer <the job's token>`.
    authorization: Secret,
}

impl ThisRun {
    /// From the job's environment.
    pub fn of(env: &HashMap<String, String>) -> Result<ThisRun, NotKept> {
        let get = |name: &str| {
            let value = env.get(name).map(|v| v.trim()).filter(|v| !v.is_empty());
            value.ok_or_else(|| {
                NotKept(format!(
                    "{name} is not set. Only a step of a CI job that keeps its token can send one"
                ))
            })
        };
        let token = Secret::new(format!("Bearer {}", get("ACTIONS_RUNTIME_TOKEN")?));
        Ok(ThisRun {
            service: format!(
                "{}/twirp/github.actions.results.api.v1.ArtifactService",
                get("ACTIONS_RESULTS_URL")?.trim_end_matches('/')
            ),
            run: get("GITHUB_RUN_ID")?.to_string(),
            authorization: token.map_err(|e| NotKept(format!("the job's token cannot be used: {e}")))?,
        })
    }

    /// Sends `bytes` as the file `name` of the kind `kind` (`text/html`), kept for `days` or for as long as the server allows, whichever is less.
    pub fn send(&self, name: &str, kind: &str, bytes: &[u8], days: u32) -> Result<(), NotKept> {
        // clock: data — the day that the server is told
        let until = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(i64::from(days) * 24);
        self.send_by(
            &mut CurlNet,
            &mut crate::wait::SystemClock::new(),
            &File { name, kind, bytes, until },
        )
    }

    /// [`ThisRun::send`] over the network and the clock.
    fn send_by(&self, net: &mut dyn Net, clock: &mut dyn Clock, file: &File<'_>) -> Result<(), NotKept> {
        let begun = clock.elapsed();
        let mut pauses = paddock_env::patience::pauses_within(FIRST_PAUSE, TRIES_WITHIN);
        loop {
            let Failed { why, passes } = match self.once(net, file) {
                Ok(()) => return Ok(()),
                Err(failed) => failed,
            };
            // A server that took the connection and stayed silent has had its time.
            let took = clock.elapsed().saturating_sub(begun);
            match pauses.next().filter(|pause| passes && took + *pause <= TRIES_WITHIN) {
                Some(pause) => clock.sleep(pause),
                None => return Err(NotKept(why)),
            }
        }
    }

    fn once(&self, net: &mut dyn Net, file: &File<'_>) -> Result<(), Failed> {
        let made = self.ask(
            net,
            "CreateArtifact",
            &json!({
                "workflow_run_backend_id": self.run, "name": file.name, "version": 7,
                "mime_type": file.kind, "expires_at": file.until.to_string(),
            }),
        )?;
        let place = made["signedUploadUrl"].as_str().filter(|url| url.starts_with("http"));
        let place = place.ok_or_else(|| Failed::for_good("CreateArtifact named no address for the bytes".into()))?;
        let hash: String = Sha256::digest(file.bytes).iter().map(|b| format!("{b:02x}")).collect();
        // The address is its own permission: the token doesn't go there.
        let sent = net.put(&format!("{place}&comp=block&blockid={hash}"), file.bytes);
        good("the bytes", sent)?;
        let list = format!("<BlockList><Latest>{hash}</Latest></BlockList>");
        good("the list of blocks", net.put(&format!("{place}&comp=blocklist"), list.as_bytes()))?;
        let size = file.bytes.len().to_string();
        let end = json!({"workflow_run_backend_id": self.run, "name": file.name, "size": size, "hash": format!("sha256:{hash}")});
        self.ask(net, "FinalizeArtifact", &end).map(drop)
    }

    /// One question of the service; an answer that isn't `ok` is a refusal.
    fn ask(&self, net: &mut dyn Net, what: &str, body: &Value) -> Result<Value, Failed> {
        let url = format!("{}/{what}", self.service);
        let reply = good(what, net.post(&url, Some(&self.authorization), Some(&body.to_string())))?;
        let answer: Value = serde_json::from_str(&reply.body).map_err(|e| Failed::for_good(format!("{what} answered no JSON: {e}")))?;
        if answer["ok"] != json!(true) {
            return Err(Failed::for_good(format!("{what} answered without `ok`: {}", short(&reply.body))));
        }
        Ok(answer)
    }
}

/// The file on its way.
struct File<'a> {
    name: &'a str,
    kind: &'a str,
    bytes: &'a [u8],
    until: jiff::Timestamp,
}

/// Why one try failed, and whether that can pass by itself.
struct Failed {
    why: String,
    passes: bool,
}

impl Failed {
    fn for_good(why: String) -> Failed {
        Failed { why, passes: false }
    }
}

/// The answer when it is a good one. No answer, "wait" and an error inside the server can pass; a refusal stays, and so does what kept us from
/// asking.
fn good(what: &str, reply: Result<Reply, NoReply>) -> Result<Reply, Failed> {
    let reply = reply.map_err(|e| Failed {
        passes: matches!(e, NoReply::None(_)),
        why: format!("{what}: {}", String::from(e)),
    })?;
    match reply.status {
        200..=299 => Ok(reply),
        status => Err(Failed {
            why: format!("{what}: the server answered {status}: {}", short(&reply.body)),
            passes: matches!(status, 408 | 429 | 500..=599),
        }),
    }
}

/// The beginning of an answer, on one line.
fn short(body: &str) -> String {
    body.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A service that notes what it is asked and gives the answers of `says`, one after the other, then good ones.
    #[derive(Default)]
    struct Service {
        asked: Vec<(String, bool, String)>,
        says: Vec<Result<Reply, NoReply>>,
    }

    /// A clock that goes on by `each` at every look at it, and by every pause.
    #[derive(Default)]
    struct Pauses {
        each: Duration,
        now: std::cell::Cell<Duration>,
        slept: Vec<Duration>,
    }

    impl Clock for Pauses {
        fn elapsed(&self) -> Duration {
            self.now.replace(self.now.get() + self.each)
        }
        fn sleep(&mut self, pause: Duration) {
            self.now.set(self.now.get() + pause);
            self.slept.push(pause);
        }
    }

    fn reply(status: u16, body: &str) -> Result<Reply, NoReply> {
        Ok(Reply { status, body: body.into() })
    }

    impl Service {
        fn answer(&mut self, url: &str, token: bool, body: &str) -> Result<Reply, NoReply> {
            self.asked.push((url.to_string(), token, body.to_string()));
            if !self.says.is_empty() {
                return self.says.remove(0);
            }
            if url.ends_with("CreateArtifact") {
                return reply(200, r#"{"ok":true,"signedUploadUrl":"http://s/up?sig=a"}"#);
            }
            reply(200, r#"{"ok":true,"artifactId":"4"}"#)
        }
    }

    impl Net for Service {
        fn get(&mut self, url: &str, _: Option<&Secret>) -> Result<Reply, NoReply> {
            Err(NoReply::NotSent(format!("nobody reads {url}")))
        }
        fn post(&mut self, url: &str, token: Option<&Secret>, json: Option<&str>) -> Result<Reply, NoReply> {
            assert_eq!(token.map(Secret::expose), Some("Bearer tok-one-two"));
            self.answer(url, true, json.unwrap_or(""))
        }
        fn put(&mut self, url: &str, bytes: &[u8]) -> Result<Reply, NoReply> {
            self.answer(url, false, &String::from_utf8_lossy(bytes))
        }
    }

    fn env() -> HashMap<String, String> {
        [
            ("ACTIONS_RESULTS_URL", "http://s/"),
            ("ACTIONS_RUNTIME_TOKEN", "tok-one-two"),
            ("GITHUB_RUN_ID", "21"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .into()
    }

    fn sent(service: &mut Service) -> (Result<(), NotKept>, Vec<Duration>) {
        sent_by(service, Pauses::default())
    }

    fn sent_by(service: &mut Service, mut clock: Pauses) -> (Result<(), NotKept>, Vec<Duration>) {
        let file = File {
            name: "run-page.html",
            kind: "text/html",
            bytes: b"<p>hi",
            until: "2027-01-02T03:04:05Z".parse().unwrap(),
        };
        let done = ThisRun::of(&env()).map_err(|e| e.0).unwrap().send_by(service, &mut clock, &file);
        (done, clock.slept)
    }

    #[test]
    fn a_file_goes_as_it_is_and_the_token_only_to_the_service() {
        let mut s = Service::default();
        assert_eq!(sent(&mut s), (Ok(()), Vec::new()));
        let (urls, bodies): (Vec<_>, Vec<_>) = s.asked.iter().map(|(url, token, body)| ((url.as_str(), *token), body)).unzip();
        let base = "http://s/twirp/github.actions.results.api.v1.ArtifactService";
        // The sum was counted with `shasum -a 256`.
        let sum = "e24523bbf0b1805b6d6dbc6f0bd5851f8ab0c661c5fd610541277058c5bce3bf";
        assert_eq!(
            urls,
            [
                (format!("{base}/CreateArtifact").as_str(), true),
                (format!("http://s/up?sig=a&comp=block&blockid={sum}").as_str(), false),
                ("http://s/up?sig=a&comp=blocklist", false),
                (format!("{base}/FinalizeArtifact").as_str(), true),
            ]
        );
        let of = |n: usize| serde_json::from_str::<Value>(bodies[n]).unwrap();
        assert_eq!(
            of(0),
            json!({"workflow_run_backend_id": "21", "name": "run-page.html", "version": 7, "mime_type": "text/html",
                "expires_at": "2027-01-02T03:04:05Z"})
        );
        assert_eq!(bodies[1], "<p>hi");
        assert_eq!(*bodies[2], format!("<BlockList><Latest>{sum}</Latest></BlockList>"));
        assert_eq!(
            of(3),
            json!({"workflow_run_backend_id": "21", "name": "run-page.html", "size": "5", "hash": format!("sha256:{sum}")})
        );
    }

    /// With the real curl: a page that is longer than curl lets a line of its settings be arrives whole, with its length and without the token.
    #[test]
    fn a_long_page_arrives_whole_and_with_its_length() {
        use std::io::{Read, Write};
        let page = "<p>\"line\"\n".repeat(40_000);
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/up?sig=a%2Bb&comp=block", listener.local_addr().unwrap());
        let length = page.len();
        let server = std::thread::spawn(move || {
            let (mut from, _) = listener.accept().unwrap();
            let (mut got, mut told) = (Vec::new(), false);
            loop {
                let mut piece = [0u8; 65536];
                let n = from.read(&mut piece).unwrap();
                got.extend_from_slice(&piece[..n]);
                let head = got.windows(4).position(|w| w == b"\r\n\r\n");
                if head.is_some() && !told {
                    told = true;
                    from.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
                }
                if n == 0 || head.is_some_and(|at| got.len() >= at + 4 + length) {
                    from.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                        .unwrap();
                    return String::from_utf8(got).unwrap();
                }
            }
        });
        let reply = CurlNet.put(&url, page.as_bytes());
        assert_eq!(reply.map(|r| (r.status, r.body)), Ok((201, "ok".into())));
        let got = server.join().unwrap();
        let (head, body) = got.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("PUT /up?sig=a%2Bb&comp=block "), "{head}");
        let head = head.to_lowercase();
        assert!(
            head.contains(&format!("content-length: {length}")) && !head.contains("authorization"),
            "{head}"
        );
        assert!(body == page, "{} bytes of {length} arrived", body.len());
    }

    /// The whole of it is made again, with the same names: whether the last answer got lost or the upload did, the server ends with one file.
    #[test]
    fn what_can_pass_is_tried_again_and_a_refusal_is_not() {
        let mut s = Service {
            says: vec![Err(NoReply::None("no answer".into())), reply(503, "busy")],
            ..Service::default()
        };
        assert_eq!(sent(&mut s), (Ok(()), vec![Duration::from_secs(2), Duration::from_secs(4)]));
        assert_eq!(s.asked.len(), 6);

        for (said, why) in [
            (
                Err(NoReply::NotSent("cannot start curl: not found".into())),
                "CreateArtifact: cannot start curl",
            ),
            (reply(401, "bad\n token"), "CreateArtifact: the server answered 401: bad token"),
            (reply(200, "<html>"), "CreateArtifact answered no JSON"),
            (reply(200, "{}"), "CreateArtifact answered without `ok`: {}"),
            (reply(200, r#"{"ok":true}"#), "CreateArtifact named no address"),
        ] {
            let mut s = Service {
                says: vec![said],
                ..Service::default()
            };
            let (done, slept) = sent(&mut s);
            let got = done.unwrap_err().0;
            assert!(got.starts_with(why) && slept.is_empty() && s.asked.len() == 1, "{got}");
        }
    }

    #[test]
    fn a_server_that_stays_away_ends_the_tries_with_its_last_words() {
        let mut s = Service {
            says: (0..99).map(|_| reply(500, "Error list chunks")).collect(),
            ..Service::default()
        };
        let (done, slept) = sent(&mut s);
        assert_eq!(
            done,
            Err(NotKept("CreateArtifact: the server answered 500: Error list chunks".into()))
        );
        assert_eq!(slept.iter().sum::<Duration>(), TRIES_WITHIN);
    }

    /// The job has ten minutes and has to say why its file is missing: after a request that waited for five, none follows.
    #[test]
    fn a_silent_server_is_not_asked_again() {
        for (each, tries) in [(1, 6), (60, 2), (300, 1)] {
            let mut s = Service {
                says: (0..99).map(|_| Err(NoReply::None("no byte for 300 s".into()))).collect(),
                ..Service::default()
            };
            let clock = Pauses {
                each: Duration::from_secs(each),
                ..Pauses::default()
            };
            let (done, _) = sent_by(&mut s, clock);
            assert_eq!(done, Err(NotKept("CreateArtifact: no byte for 300 s".into())));
            assert_eq!(s.asked.len(), tries, "{each} s for each try");
        }
    }

    #[test]
    fn outside_a_job_the_missing_setting_is_named_and_no_token_is_shown() {
        for name in ["ACTIONS_RESULTS_URL", "ACTIONS_RUNTIME_TOKEN", "GITHUB_RUN_ID"] {
            let mut env = env();
            env.insert(name.into(), " ".into());
            let why = ThisRun::of(&env).err().unwrap().to_string();
            assert!(why.contains(&format!("{name} is not set")) && !why.contains("tok-one-two"), "{why}");
        }
    }
}
