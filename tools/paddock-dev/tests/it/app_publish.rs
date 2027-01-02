// windows-twin: none: the step it runs is a bash script of a Linux job
//! The last step of an app's release (`.gitea/workflows/app-release.yml`), and the step that makes its tag (`tag.yml`), taken out of the workflows
//! and run with the real `curl` against a small server on this computer, which answers as Gitea does (routers/api/v1/repo/release.go and release_attachment.go, read 31 December 2026).
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::app_release::started::{Job, of_the_file, of_the_job, said};
use paddock_testkit::exe::write_program;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Output;
use std::sync::{Arc, Mutex};

const MOVING: &str = "paddock-dyno-latest";
const FILES: [&str; 3] = ["Dyno_1.2.3_amd64.deb", "Dyno_1.2.3_amd64.deb.sig", "Dyno_1.2.3_x64-setup.exe.sig"];

struct Asset {
    id: u64,
    name: String,
    bytes: Vec<u8>,
}

struct Release {
    id: u64,
    tag: String,
    draft: bool,
    prerelease: bool,
    body: String,
    assets: Vec<Asset>,
}

#[derive(Default)]
struct State {
    url: String,
    releases: Vec<Release>,
    ids: u64,
    /// What changed something, in its order.
    did: Vec<String>,
    /// After so many changes nobody answers any more, as when the job is cut short.
    answers: Option<usize>,
    /// The server keeps only the first byte of a file.
    loses: bool,
    /// The server keeps a file under another name than the one it was given.
    renames: bool,
    /// Requests of this kind get this code and do nothing; 0 is no answer.
    turns_away: Option<(&'static str, u16)>,
    /// It makes a page and hangs up before it says so.
    hangs_up: bool,
}

impl State {
    fn id(&mut self) -> u64 {
        self.ids += 1;
        self.ids
    }

    fn shown(&self, release: &Release) -> Value {
        let assets: Vec<_> = release.assets.iter().map(|a| self.asset(release, a)).collect();
        json!({"id": release.id, "tag_name": release.tag, "draft": release.draft, "prerelease": release.prerelease, "body": release.body, "assets": assets})
    }

    fn asset(&self, release: &Release, asset: &Asset) -> Value {
        let name = asset.name.replace(' ', "%20");
        let url = format!("{}/we/ours/releases/download/{}/{name}", self.url, release.tag);
        json!({"id": asset.id, "name": asset.name, "size": asset.bytes.len(), "browser_download_url": url})
    }

    /// What everybody can download from the page of `tag`.
    fn public(&self, tag: &str) -> Option<&Release> {
        self.releases.iter().find(|r| r.tag == tag && !r.draft)
    }

    /// The version that installed copies find.
    fn list(&self) -> Option<String> {
        let list = self.public(MOVING)?.assets.iter().find(|a| a.name == "latest.json")?;
        Some(
            serde_json::from_slice::<Value>(&list.bytes).unwrap()["version"]
                .as_str()
                .unwrap()
                .into(),
        )
    }

    /// The code and the body for a request; `None` when nobody answers.
    fn answer(&mut self, method: &str, path: &str, token: bool, body: &[u8]) -> Option<(u16, Vec<u8>)> {
        let path = path.replace("%20", " ");
        if let Some(file) = path.strip_prefix("/we/ours/releases/download/") {
            let (tag, name) = file.split_once('/').unwrap();
            let file = self.public(tag).and_then(|r| r.assets.iter().find(|a| a.name == name));
            return Some(file.map_or((404, Vec::new()), |a| (200, a.bytes.clone())));
        }
        let path = path
            .strip_prefix("/api/v1/repos/we/ours/releases")
            .expect("an address that the server has");
        assert!(token, "{method} {path} without the token of the job");
        if let Some((_, code)) = self.turns_away.filter(|(what, _)| *what == method) {
            return (code != 0).then(|| (code, b"no".to_vec()));
        }
        if method != "GET" {
            if self.answers == Some(self.did.len()) {
                return None;
            }
            self.did.push(format!("{method} {path}"));
        }
        let at = |state: &State, id: &str| state.releases.iter().position(|r| r.id.to_string() == id);
        let words: Vec<_> = path.split(['/', '?']).skip(1).collect();
        let ok = |value: Value| Some((200, value.to_string().into_bytes()));
        match (method, words.as_slice()) {
            ("GET", ["limit=50"]) => ok(self.releases.iter().rev().map(|r| self.shown(r)).collect()),
            ("GET", ["tags", tag]) => match self.public(tag) {
                Some(release) => ok(self.shown(release)),
                None => Some((404, Vec::new())),
            },
            ("POST", []) => {
                let asked: Value = serde_json::from_slice(body).unwrap();
                let tag = asked["tag_name"].as_str().unwrap().to_string();
                if self.releases.iter().any(|r| r.tag == tag) {
                    return Some((409, Vec::new()));
                }
                let id = self.id();
                self.releases.push(Release {
                    id,
                    tag,
                    draft: asked["draft"] == json!(true),
                    prerelease: asked["prerelease"] == json!(true),
                    body: asked["body"].as_str().unwrap().into(),
                    assets: Vec::new(),
                });
                if self.hangs_up {
                    return None;
                }
                ok(self.shown(self.releases.last().unwrap()))
            }
            ("GET", [id]) => ok(self.shown(&self.releases[at(self, id)?])),
            ("PATCH", [id]) => {
                let asked: Value = serde_json::from_slice(body).unwrap();
                let at = at(self, id)?;
                self.releases[at].draft = asked["draft"].as_bool().unwrap();
                ok(self.shown(&self.releases[at]))
            }
            ("POST", [release, "assets", name]) => {
                let (at, id) = (at(self, release)?, self.id());
                let mut bytes = part(body);
                if self.loses {
                    bytes.truncate(1);
                }
                let mut name = name.strip_prefix("name=").unwrap().to_string();
                if self.renames {
                    name = name.replace('_', ".");
                }
                self.releases[at].assets.push(Asset { id, name, bytes });
                let release = &self.releases[at];
                ok(self.asset(release, release.assets.last().unwrap()))
            }
            ("DELETE", [release, "assets", id]) => {
                let at = at(self, release)?;
                let before = self.releases[at].assets.len();
                self.releases[at].assets.retain(|a| a.id.to_string() != *id);
                assert_eq!(self.releases[at].assets.len() + 1, before);
                Some((204, Vec::new()))
            }
            ("PATCH", [release, "assets", id]) => {
                let asked: Value = serde_json::from_slice(body).unwrap();
                let at = at(self, release)?;
                let asset = self.releases[at].assets.iter_mut().find(|a| a.id.to_string() == *id).unwrap();
                asset.name = asked["name"].as_str().unwrap().into();
                ok(json!({}))
            }
            _ => panic!("the server has no {method} {path}"),
        }
    }
}

/// The one file in a form that `curl -F` sent.
fn part(body: &[u8]) -> Vec<u8> {
    let find = |what: &[u8]| body.windows(what.len()).position(|w| w == what).unwrap();
    let line = &body[..find(b"\r\n")];
    let from = find(b"\r\n\r\n") + 4;
    let end = [b"\r\n", line].concat();
    let to = body[from..].windows(end.len()).position(|w| w == end).unwrap();
    body[from..from + to].to_vec()
}

fn serve(stream: TcpStream, state: &Mutex<State>) -> Option<()> {
    let mut read = BufReader::new(stream);
    let mut line = String::new();
    read.read_line(&mut line).ok()?;
    let mut words = line.split_whitespace();
    let (method, path) = (words.next()?.to_string(), words.next()?.to_string());
    let (mut length, mut token) = (0, false);
    loop {
        let mut header = String::new();
        read.read_line(&mut header).ok()?;
        let header = header.trim();
        if header.is_empty() {
            break;
        }
        if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length: ") {
            length = value.parse().unwrap();
        }
        token |= header == "Authorization: token job";
    }
    let mut body = vec![0; length];
    read.read_exact(&mut body).ok()?;
    let (code, body) = state.lock().unwrap().answer(&method, &path, token, &body)?;
    let mut stream = read.into_inner();
    let head = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(&[head.as_bytes(), &body].concat()).ok()
}

/// A job that has the signed packages, and its server. `lists` are the names and versions of the lists that the server has already.
struct Try {
    job: Job,
    server: Arc<Mutex<State>>,
}

impl Try {
    fn new(lists: &[(&str, &str)]) -> Try {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mut state = State {
            url: url.clone(),
            ids: 100,
            ..State::default()
        };
        let old = |(at, (name, version)): (usize, &(&str, &str))| Asset {
            id: 70 + at as u64,
            name: (*name).into(),
            bytes: format!("{{\"version\":\"{version}\"}}").into_bytes(),
        };
        let release = |id, tag: &str, assets| Release {
            id,
            tag: tag.into(),
            draft: false,
            prerelease: false,
            body: String::new(),
            assets,
        };
        state.releases.push(release(7, MOVING, lists.iter().enumerate().map(old).collect()));
        // Another version whose name begins the same way.
        state.releases.push(release(4, "dyno-v1.2.30", Vec::new()));
        let server = Arc::new(Mutex::new(state));
        let shared = Arc::clone(&server);
        // It ends with the test's process.
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                // `None`: it hangs up without an answer.
                let _ended = serve(stream, &shared);
            }
        });
        let mut job = Job::new();
        for folder in ["work/signed", "work/texts"] {
            std::fs::create_dir(job.at(folder)).unwrap();
        }
        for file in FILES {
            job.write(&format!("work/signed/{file}"), &format!("the bytes of {file}"));
        }
        job.write("work/texts/notes.md", "### New\n\n- \"A\" thing\n");
        job.set("GITHUB_SERVER_URL", url);
        job.set("GITEA_TOKEN", "job");
        job.set("MOVING", MOVING);
        job.set("TAG", "dyno-v1.2.3");
        let run = Try { job, server };
        run.names("dyno-v1.2.3");
        run
    }

    /// The new list names the package on the page of `tag`.
    fn names(&self, tag: &str) {
        let file = FILES[0].replace(' ', "%20");
        let url = self.state(|state| format!("{}/we/ours/releases/download/{tag}/{file}", state.url));
        let list = json!({"version": "1.2.3", "platforms": {"linux-x86_64-deb": {"url": url}}});
        self.job.write("work/texts/latest.json", &list.to_string());
    }

    fn publish(&self) -> Output {
        self.job.run(&of_the_job("publish", "Publish the release"))
    }

    fn state<T>(&self, ask: impl FnOnce(&mut State) -> T) -> T {
        ask(&mut self.server.lock().unwrap())
    }

    /// The page has every file, whole, and installed copies find the version.
    fn assert_done(&self, how: &str) {
        self.state(|state| {
            let page = state.public("dyno-v1.2.3").unwrap_or_else(|| panic!("{how}: no page"));
            let mut there: Vec<_> = page.assets.iter().map(|a| (a.name.as_str(), a.bytes.clone())).collect();
            there.sort();
            let files = FILES.map(|file| (file, format!("the bytes of {file}").into_bytes()));
            assert_eq!(there, files, "{how}");
            assert_eq!(page.body, "### New\n\n- \"A\" thing\n");
            assert_eq!(state.list().as_deref(), Some("1.2.3"), "{how}");
            assert_eq!(state.public(MOVING).unwrap().assets.len(), 1, "{how}: one list");
        });
    }
}

#[test]
fn a_page_is_shown_when_every_file_is_there_and_installed_copies_hear_of_it_last() {
    let run = Try::new(&[("latest.json", "1.2.2")]);
    let out = run.publish();
    assert!(out.status.success(), "{}", said(&out));
    run.assert_done("once");
    run.state(|state| {
        assert_eq!(
            state.did,
            [
                "POST ".to_string(),
                format!("POST /101/assets?name={}", FILES[0]),
                format!("POST /101/assets?name={}", FILES[1]),
                format!("POST /101/assets?name={}", FILES[2]),
                "PATCH /101".into(),
                "POST /7/assets?name=latest-1.2.3.json".into(),
                "DELETE /7/assets/70".into(),
                "PATCH /7/assets/105".into(),
            ]
        );
    });
    // The first release finds no list.
    let first = Try::new(&[]);
    assert!(first.publish().status.success());
    first.assert_done("the first release");
}

/// After each change the job ends, and the next one goes on. Nobody ever sees a page with a part of the files.
#[test]
fn a_job_that_was_cut_short_anywhere_shows_nothing_half_done_and_the_next_one_finishes_it() {
    let mut seen = 0;
    for changes in 0..8 {
        let run = Try::new(&[("latest.json", "1.2.2")]);
        run.state(|state| state.answers = Some(changes));
        let out = run.publish();
        assert!(!out.status.success(), "{changes}: {}", said(&out));
        run.state(|state| {
            assert_eq!(state.did.len(), changes);
            if let Some(page) = state.public("dyno-v1.2.3") {
                assert_eq!(
                    page.assets.len(),
                    FILES.len(),
                    "cut after {changes} changes: people saw a page with a part of the files"
                );
                seen += 1;
            }
            // Between two changes there is none; it says so, and never names a wrong one.
            assert_eq!(state.list().as_deref(), (changes < 7).then_some("1.2.2"), "{changes}");
            state.answers = None;
        });
        let out = run.publish();
        assert!(out.status.success(), "{changes}: {}", said(&out));
        run.assert_done(&format!("cut after {changes} changes"));
    }
    assert_eq!(seen, 3, "the page was visible before the list was done");
}

#[test]
fn a_page_that_people_have_seen_is_never_changed() {
    let run = Try::new(&[]);
    assert!(run.publish().status.success());
    run.state(|state| state.did.clear());
    // The same files: only the list is written again.
    assert!(run.publish().status.success());
    run.assert_done("a second time");
    run.state(|state| assert!(state.did.iter().all(|did| did.contains("/7/")), "{:?}", state.did));
    // A run that built and signed once more has other files, and the list would name signatures that are nowhere.
    run.job.write(&format!("work/signed/{}", FILES[1]), "another signature");
    run.state(|state| state.did.clear());
    let out = run.publish();
    assert!(
        !out.status.success() && said(&out).contains("isn't the one on its page"),
        "{}",
        said(&out)
    );
    run.state(|state| assert_eq!(state.did, Vec::<String>::new()));
}

#[test]
fn a_version_to_try_changes_nothing_for_installed_copies() {
    let mut run = Try::new(&[("latest.json", "1.2.2")]);
    run.job.set("VERSION", "1.2.3-rc.1");
    run.job.set("TAG", "dyno-v1.2.3-rc.1");
    run.names("dyno-v1.2.3-rc.1");
    let out = run.publish();
    assert!(out.status.success(), "{}", said(&out));
    run.state(|state| {
        let page = state.public("dyno-v1.2.3-rc.1").unwrap();
        assert!(page.prerelease && page.assets.len() == FILES.len());
        assert_eq!(state.list().as_deref(), Some("1.2.2"));
        assert!(state.did.iter().all(|did| !did.contains("/7/")), "{:?}", state.did);
    });
}

#[test]
fn nothing_is_published_when_installed_copies_could_not_learn_of_it_or_have_a_newer_one() {
    let missing = Try::new(&[]);
    missing.state(|state| state.releases.retain(|r| r.tag != MOVING));
    let unread = Try::new(&[("latest.json", "1.2.2")]);
    unread.state(|state| state.releases[0].assets[0].bytes = b"no json".to_vec());
    let newer = |lists: &[(&str, &str)]| (Try::new(lists), "1.10.0 is published already, and 1.2.3 is older");
    for (run, why) in [
        (missing, "paddock-dyno-latest could not be read"),
        (unread, "nobody knows whether 1.2.3 is newer"),
        newer(&[("latest.json", "1.10.0")]),
        // A run was cut off before the newest list got its name.
        newer(&[("latest-1.10.0.json", "1.10.0")]),
        newer(&[("latest.json", "1.2.2"), ("latest-1.10.0.json", "1.10.0")]),
    ] {
        let out = run.publish();
        assert!(!out.status.success() && said(&out).contains(why), "{why}: {}", said(&out));
        run.state(|state| assert_eq!(state.did, Vec::<String>::new(), "{why}"));
    }
}

#[test]
fn a_file_that_arrived_in_part_is_never_shown() {
    let run = Try::new(&[("latest.json", "1.2.2")]);
    run.state(|state| state.loses = true);
    let out = run.publish();
    assert!(!out.status.success() && said(&out).contains("another size"), "{}", said(&out));
    run.state(|state| {
        assert!(state.public("dyno-v1.2.3").is_none());
        assert_eq!(state.list().as_deref(), Some("1.2.2"));
        state.loses = false;
    });
    assert!(run.publish().status.success());
    run.assert_done("the next run");
}

/// The server keeps the package under another name than the list says. Then an installed copy finds the version and never gets it.
#[test]
fn an_address_that_nobody_can_download_from_is_told_to_no_installed_copy() {
    for (tag, version) in [("dyno-v1.2.3", "1.2.3"), ("dyno-v1.2.3-rc.1", "1.2.3-rc.1")] {
        let mut run = Try::new(&[("latest.json", "1.2.2")]);
        run.job.set("TAG", tag);
        run.job.set("VERSION", version);
        run.names(tag);
        run.state(|state| state.renames = true);
        let out = run.publish();
        let address = format!("nobody can download {}", run.state(|state| state.url.clone()));
        assert!(!out.status.success() && said(&out).contains(&address), "{tag}: {}", said(&out));
        run.state(|state| {
            assert_eq!(state.list().as_deref(), Some("1.2.2"), "{tag}");
            assert!(state.did.iter().all(|did| !did.contains("/7/")), "{tag}: {:?}", state.did);
        });
    }
}

/// The step of tag.yml that makes a tag, for the tag `tag`, with a `git` that only writes down what it was asked. The server has Dyno's page.
fn tagging(tag: &str) -> Try {
    let mut run = Try::new(&[("latest.json", "1.2.2")]);
    let git = "#!/bin/bash\necho \"$*\" >> \"$HERE/git\"\nif [ \"$1\" = init ]; then mkdir -p \"${@: -1}\"; fi\n";
    write_program(run.job.at("bin/git"), git).unwrap();
    for (key, name) in [("RUNNER_TEMP", "tmp"), ("GITHUB_STEP_SUMMARY", "summary")] {
        let at = run.job.at(name).to_str().unwrap().to_string();
        run.job.set(key, at);
    }
    run.job.set("TAG", tag);
    run.job.set("SHA", "a".repeat(40));
    run.job.set("JOB_TOKEN", "another");
    run.job.set("RELEASE_BOT_TOKEN", "job");
    run
}

impl Try {
    fn tag(&self) -> Output {
        self.job
            .run(&of_the_file("tag.yml", "push", "Make the tag as release-bot and push it"))
    }

    /// Whether the tag was pushed.
    fn pushed(&self) -> bool {
        self.job.read("git").lines().any(|line| line.contains(" push "))
    }
}

#[test]
fn an_apps_first_tag_makes_the_page_that_installed_copies_read_and_no_later_one_changes_it() {
    let run = tagging("two-words-v1.0.0");
    for _ in 0..2 {
        let out = run.tag();
        assert!(out.status.success() && run.pushed(), "{}", said(&out));
        run.state(|state| {
            assert_eq!(state.did, ["POST "], "made once");
            let page = state.public("paddock-two-words-latest").unwrap();
            assert!(page.prerelease && page.assets.is_empty());
            assert!(
                state.public("two-words-v1.0.0").is_none(),
                "the version's page comes from its own run"
            );
        });
    }
    // One that is there, and the shared crates, which are no app.
    for tag in ["dyno-v1.2.3", "v0.4.0"] {
        let run = tagging(tag);
        let out = run.tag();
        assert!(out.status.success() && run.pushed(), "{tag}: {}", said(&out));
        run.state(|state| assert_eq!(state.did, Vec::<String>::new(), "{tag}"));
    }
}

#[test]
fn without_the_page_or_without_an_answer_about_it_no_tag_is_made() {
    let not_known = "nobody knows whether the page paddock-debrief-latest is there";
    let not_made = "release-bot could not make the page paddock-debrief-latest";
    for (method, code, why, said_code) in [
        ("GET", 500, not_known, "said 500"),
        ("GET", 401, not_known, "said 401"),
        ("GET", 0, not_known, "said 000"),
        // A page of something that stands in front of the server.
        ("GET", 200, not_known, "said 200"),
        ("POST", 403, not_made, "said 403"),
        ("POST", 422, not_made, "said 422"),
        ("POST", 0, not_made, "said 000"),
    ] {
        let run = tagging("debrief-v2.0.0");
        run.state(|state| state.turns_away = Some((method, code)));
        let out = run.tag();
        let said = said(&out);
        assert!(!out.status.success() && !run.pushed(), "{method} {code}: {said}");
        assert!(said.contains(why) && said.contains(said_code), "{method} {code}: {said}");
        run.state(|state| {
            assert_eq!(state.did, Vec::<String>::new(), "{method} {code}");
            state.turns_away = None;
        });
        // The next step that it names: the same request again.
        let out = run.tag();
        assert!(out.status.success() && run.pushed(), "{method} {code}: {}", self::said(&out));
    }
}

/// The page is there, and nobody said so: it is no reason to stop, and it is not made a second time.
#[test]
fn a_page_whose_making_had_no_answer_is_found_by_looking() {
    let run = tagging("debrief-v2.0.0");
    run.state(|state| state.hangs_up = true);
    let out = run.tag();
    assert!(out.status.success() && run.pushed(), "{}", said(&out));
    run.state(|state| {
        assert_eq!(state.did, ["POST "]);
        assert!(state.public("paddock-debrief-latest").is_some());
    });
}
