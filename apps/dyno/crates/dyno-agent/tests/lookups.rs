#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Right-click search, hash search, startup filter and network change events end to end over the fake
//! platform: a real IPC connection and a real SQLite file in a temp folder. Files are created only in temp folders.

use dyno_agent::cli::{ask, ask_as, connect, run_job};
use dyno_agent::paths::Dirs;
use dyno_agent::Running;
use dyno_core::history::HistoryRange;
use dyno_core::jobs::{JobOutput, JobSpec};
use dyno_core::netchange::{Link, LinkKind, NetState};
use dyno_core::process::ProcessRef;
use dyno_core::protocol::{LiveDetail, Message, Reply, Request, TimelineEventKind};
use dyno_core::read_at::Wants;
use dyno_core::startup::{ImpactRating, StartupEntry, StartupFilter, StartupImpact, StartupLocation, StartupState};
use dyno_core::time::Timestamp;
use dyno_core::weblinks::HashSource;
use dyno_platform::fake::{process, Fake};
use paddock_ipc::{BodyOptions, BodyPeer};
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::Duration;

struct Harness {
    running: Option<Running>,
    fake: Fake,
    dirs: Dirs,
    tmp: paddock_testkit::PrivateTemp,
}

impl Harness {
    fn start(setup: impl FnOnce(&Fake)) -> Harness {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let dirs = Dirs::at(tmp.path().join("data"));
        let fake = Fake::new();
        fake.add_process(process(100, "calm", 1.0));
        setup(&fake);
        let running = Running::start(dirs.clone(), fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
        Harness {
            running: Some(running),
            fake,
            dirs,
            tmp,
        }
    }

    fn client(&self) -> BodyPeer<Message> {
        connect(&self.dirs).unwrap().0
    }

    /// Waits until the agent's process table holds `pid`: the sampler fills it on its own thread after the start, and
    /// the agent answers only for processes it has sampled.
    fn wait_for_process(&self, pid: u32) {
        let d = dyno_agent::discovery::Discovery::read(&self.dirs.discovery()).unwrap();
        let conn = dyno_agent::wire::connect(&d.endpoint, &d.token().unwrap()).unwrap();
        let (tx, rx) = channel();
        let peer = BodyPeer::start(
            conn,
            BodyOptions::new("the agent").on_push(move |m| {
                if let Message::Live(l) = m {
                    let _ = tx.send(*l);
                }
            }),
        )
        .unwrap();
        ask(
            &peer,
            Request::Subscribe {
                detail: LiveDetail::Processes,
            },
        )
        .unwrap();
        loop {
            let live = rx
                .recv_timeout(Duration::from_secs(10))
                .expect("a live update with the process table");
            if live.processes.is_some_and(|ps| ps.iter().any(|p| p.pid == pid)) {
                return;
            }
        }
    }

    fn shared(&self) -> Arc<dyno_agent::agent::Shared> {
        self.running.as_ref().unwrap().shared.clone()
    }

    /// A folder made for the test, canonical (macOS temp folders are links).
    fn folder(&self, name: &str) -> PathBuf {
        let p = std::fs::canonicalize(self.tmp.path()).unwrap().join(name);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(r) = self.running.take() {
            r.stop();
        }
    }
}

#[test]
fn a_search_seed_is_redacted_and_the_url_is_built_from_the_confirmed_text_only() {
    let h = Harness::start(|_| {});
    let peer = h.client();
    let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
    let text = format!("Slack crashed for {user} at 10.1.2.3 {{123e4567-e89b-12d3-a456-426614174000}}");
    let Reply::SearchSeed(seed) = ask(&peer, Request::SearchSeed { text }).unwrap() else {
        panic!("seed")
    };
    assert!(seed.text.starts_with("Slack crashed"));
    assert!(!seed.text.contains("10.1.2.3") && !seed.text.contains("123e4567"));
    assert!(seed.removed.iter().any(|r| r.contains("IP address")) && seed.removed.iter().any(|r| r.contains("GUID")));
    let Reply::Url(u) = ask(
        &peer,
        Request::WebSearch {
            query: "kernel_task high cpu".into(),
        },
    )
    .unwrap() else {
        panic!("url")
    };
    assert_eq!(u, "https://duckduckgo.com/?q=kernel_task+high+cpu");
    assert!(ask(&peer, Request::WebSearch { query: "  ".into() })
        .unwrap_err()
        .contains("Type something"));
}

/// Hashes through a job and waits for it.
fn hash(peer: &BodyPeer<Message>, source: HashSource) -> Result<dyno_core::weblinks::FileHashInfo, String> {
    match run_job(peer, JobSpec::FileHash { source }, Duration::from_secs(30))? {
        JobOutput::FileHash(info) => Ok(info),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_file_hash_is_computed_here_and_the_virustotal_address_holds_only_the_hash() {
    let h = Harness::start(|_| {});
    let peer = h.client();
    let f = h.folder("progs").join("tool.bin");
    std::fs::write(&f, b"abc").unwrap();
    let info = hash(&peer, HashSource::Path(f.to_string_lossy().into_owned())).unwrap();
    assert_eq!(info.sha256, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    let Reply::Url(u) = ask(
        &peer,
        Request::VirusTotalUrl {
            sha256: info.sha256.clone(),
        },
    )
    .unwrap() else {
        panic!("url")
    };
    assert_eq!(u, format!("https://www.virustotal.com/gui/file/{}", info.sha256));
    assert!(ask(&peer, Request::VirusTotalUrl { sha256: "nope".into() })
        .unwrap_err()
        .contains("64 hexadecimal"));
    // A relative path, a folder and a missing file are refused with a reason.
    for bad in ["relative", h.tmp.path().to_str().unwrap(), "/definitely/not/here"] {
        let e = hash(&peer, HashSource::Path(bad.into())).unwrap_err();
        assert!(!e.is_empty(), "{bad}");
    }
    // A process that is not running (a reused pid) is not found.
    let gone = ProcessRef {
        pid: 100,
        started: Some(Timestamp(1)),
    };
    assert!(hash(&peer, HashSource::Process(gone)).unwrap_err().contains("exited"));
}

#[test]
fn a_running_process_is_hashed_from_the_file_it_runs_from() {
    let tmp_exe = paddock_testkit::private_tempdir().unwrap();
    let exe = tmp_exe.path().join("runner.bin");
    std::fs::write(&exe, b"abc").unwrap();
    let mut p = process(300, "runner", 1.0);
    p.exe = Some(exe.to_string_lossy().into_owned());
    let target = p.reference();
    let h = Harness::start(|f| f.add_process(p));
    let peer = h.client();
    h.wait_for_process(300);
    let answer = hash(&peer, HashSource::Process(target)).unwrap();
    assert_eq!(answer.sha256, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
}

fn startup(name: &str, exe: &str) -> StartupEntry {
    StartupEntry {
        id: format!("agent:user:{name}"),
        name: name.into(),
        command: exe.into(),
        exe: Some(exe.into()),
        location: StartupLocation::UserLaunchAgent,
        state: StartupState::Enabled,
        impact: StartupImpact {
            cpu_secs: 0.0,
            disk_bytes: 0,
            rating: ImpactRating::NotMeasured,
        },
    }
}

#[test]
fn the_startup_list_is_filtered_by_the_engine_with_counts() {
    // Names that are OS-owned on every OS the test may run on: system folders of macOS, Linux and a Windows folder.
    let (os_exe, os_name) = if cfg!(windows) {
        ("C:\\Windows\\System32\\sec.exe", "SecurityHealth")
    } else if cfg!(target_os = "macos") {
        ("/System/Library/CoreServices/x", "com.apple.thing")
    } else {
        ("/usr/libexec/thing", "thing")
    };
    let h = Harness::start(|f| {
        f.with(|s| {
            s.startup = vec![
                startup(os_name, os_exe),
                startup("Slack", "/Applications/Slack.app/slack"),
                startup("mystery", "/tmp/mystery"),
            ]
        })
    });
    let peer = h.client();
    let get = |filter: StartupFilter| {
        let Reply::StartupOverview(o) = ask(&peer, Request::StartupOverview { filter }).unwrap() else {
            panic!("overview")
        };
        *o
    };
    let all = get(StartupFilter::default());
    assert_eq!((all.entries.len(), all.total, all.os_count), (3, 3, 1));
    let hidden = get(StartupFilter { hide_os: true });
    assert_eq!(
        hidden.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        ["Slack", "mystery"]
    );
    assert_eq!((hidden.total, hidden.os_count), (3, 1));
    // A failing startup source is an error with a reason, not an empty list.
    h.fake.fail(
        dyno_platform::fake::FakeOp::StartupList,
        dyno_core::ports::PlatformError::AccessDenied("no".into()),
    );
    assert!(ask(
        &peer,
        Request::StartupOverview {
            filter: StartupFilter::default()
        }
    )
    .is_err());
}

/// The Mac's login items are kept for five minutes. Only a person who reads again waits for the system.
#[test]
fn the_startup_list_is_read_anew_only_for_a_person_who_reads_again() {
    let h = Harness::start(|f| f.with(|s| s.startup = vec![startup("a", "/tmp/a")]));
    h.wait_for_process(100);
    let peer = h.client();
    let overview = || Request::StartupOverview {
        filter: StartupFilter::default(),
    };
    for request in [overview(), Request::Health] {
        let refreshes = |wants| {
            let before = h.fake.with(|s| s.startup_refreshes);
            ask_as(&peer, request.clone(), wants, Duration::from_secs(30)).unwrap();
            h.fake.with(|s| s.startup_refreshes) - before
        };
        assert_eq!((refreshes(Wants::WhatIsKept), refreshes(Wants::Anew)), (0, 1), "{request:?}");
    }
}

#[test]
fn the_overview_carries_what_the_reader_covers() {
    let ask_overview = |h: &Harness| {
        let peer = h.client();
        let Reply::StartupOverview(o) = ask(
            &peer,
            Request::StartupOverview {
                filter: StartupFilter::default(),
            },
        )
        .unwrap() else {
            panic!("overview")
        };
        *o
    };
    // A reader that says nothing about it.
    let reads = Harness::start(|f| f.with(|s| s.startup = vec![startup("a", "/tmp/a")]));
    let o = ask_overview(&reads);
    assert_eq!(o.coverage, None);
    // The Windows reader covers a stated set.
    let some = Harness::start(|f| f.with(|s| s.startup_coverage = Some("Lists X.".into())));
    let o = ask_overview(&some);
    assert_eq!(o.coverage.as_deref(), Some("Lists X."));
}

fn net(links: Vec<Link>, ssid: Option<&str>) -> NetState {
    NetState {
        links,
        ssid: ssid.map(str::to_string),
    }
}

fn link(name: &str, kind: LinkKind, addr: &str) -> Link {
    Link {
        name: name.into(),
        kind,
        addresses: vec![addr.parse().unwrap()],
    }
}

#[test]
fn network_changes_land_on_the_timeline() {
    let h = Harness::start(|f| f.with(|s| s.net = Some(net(vec![link("en0", LinkKind::Wifi, "192.168.1.5")], Some("Home")))));
    let shared = h.shared();
    // The first look is a baseline.
    assert!(shared.netwatch.look(&shared).is_empty());
    h.fake.with(|s| {
        s.net = Some(net(
            vec![link("en0", LinkKind::Wifi, "10.0.0.9"), link("utun4", LinkKind::Vpn, "10.8.0.2")],
            Some("Cafe"),
        ))
    });
    let changes = shared.netwatch.look(&shared);
    assert_eq!(changes.len(), 4, "left, joined, vpn up, ip change: {changes:?}");
    let peer = h.client();
    let Reply::History(hist) = ask(
        &peer,
        Request::History {
            range: HistoryRange::Hour,
            end: None,
        },
    )
    .unwrap() else {
        panic!("history")
    };
    let labels: Vec<&str> = hist
        .events
        .iter()
        .filter(|e| e.kind == TimelineEventKind::Network)
        .map(|e| e.label.as_str())
        .collect();
    assert!(labels.contains(&"Left Wi-Fi “Home”"), "{labels:?}");
    assert!(labels.contains(&"Joined Wi-Fi “Cafe”"));
    assert!(labels.contains(&"VPN up (utun4)"));
    assert!(labels.iter().any(|l| l.starts_with("IP address on en0 changed")));
    // A machine that cannot be read is skipped quietly and keeps the baseline.
    h.fake.with(|s| s.net = None);
    assert!(shared.netwatch.look(&shared).is_empty());
}
