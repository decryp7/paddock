//! The IPC server: accepts apps on the agent's private endpoint, answers their requests and feeds each subscriber
//! its own bounded queue (ADR 0002). Writes `agent.json` so the app can find the endpoint and token.
//!
//! # Local API versioning (design note, no behaviour here)
//!
//! The app protocol is [`PROTOCOL_VERSION`] plus the append-only rule in `dyno_core::protocol`: new `Request`, `Reply`
//! and `Message` variants go at the END of their enums, so an older peer reading a newer variant fails that one frame
//! (reported as a protocol error) instead of misreading others. Anything else (reordering, removing or changing a
//! variant, changing a field's type) bumps `PROTOCOL_VERSION`, which `connect` checks in the handshake.
//!
//! A command-line client (`dyno status`, `dyno capture`, `dyno alarms`...) is meant to be a second kind of peer on the
//! SAME endpoint: it reads the same discovery file (`agent.json`: endpoint, token, protocol version), connects with
//! the same token and speaks the same `Request`/`Reply` frames, so a request added for the app is available to the CLI
//! without new server code, and every handler keeps validating its arguments because it cannot know who is asking.
//! The CLI must therefore check `protocolVersion` in `agent.json` before connecting and say "update Dyno" when it is
//! newer than the CLI knows.

use crate::agent::{lock, JobSlot, Pending, ScanSlot, Shared, Sub, VolumesSlot};
use crate::discovery::Discovery;
use crate::handlers::{handle, Conn};
use dyno_core::protocol::{AgentError, ErrorCode, Message, PROTOCOL_VERSION};
use paddock_ipc::{codes, BodyOptions, BodyPeer, Connection, Door, DoorLimits, Host, IpcError, RemoteError};
use std::sync::atomic::AtomicU8;
use std::sync::mpsc::{sync_channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Frames waiting for a slow app, per connection.
const QUEUE: usize = 4;

/// Binds the endpoint and writes the discovery file. Returns the host and the file's content.
pub fn bind(shared: &Shared) -> std::io::Result<(Host, Discovery)> {
    let host = crate::wire::listen()?;
    let d = Discovery {
        endpoint: host.endpoint().to_string(),
        token: host.token().to_hex(),
        pid: std::process::id(),
        started: crate::agent::now().millis(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        protocol: PROTOCOL_VERSION,
        build: crate::build_id::own_build_id(),
    };
    d.write(&shared.dirs.discovery())?;
    Ok((host, d))
}

/// Far more than the window, the message area and the `dyno` command need at once. Who is over it is told that the agent is busy.
const LIMITS: DoorLimits = DoorLimits { open: 64, checks: 16 };

/// The connections that are open.
struct Inside {
    shared: Arc<Shared>,
    peers: Mutex<Vec<(u64, BodyPeer<Message>, Instant)>>,
    /// The same fingerprint the app writes when it connects: a connect in the app's log and this run's lines are one story.
    run: String,
}

impl Inside {
    /// Runs on the thread that checked the connection. After the agent's stop it is closed: the stop doesn't wait for the checks.
    fn enter(&self, conn: Connection) {
        let (id, peer) = match connect(&self.shared, conn, answers, on_a_thread) {
            Ok(made) => made,
            Err(e) => return log::error!("dyno-agent: could not start a connection: {e}"),
        };
        {
            let mut peers = lock(&self.peers);
            if !self.shared.stopped() {
                log::info!(ConnectionId = id, AgentRun = self.run.as_str(), SinceStartMs = crate::logging::elapsed_ms(); "Client connected");
                peers.push((id, peer, Instant::now()));
                return;
            }
        }
        peer.close();
    }

    /// A closed connection loses its subscription; dropping the sender ends its push thread.
    fn forget_closed(&self) {
        let mut gone = Vec::new();
        lock(&self.peers).retain(|(id, peer, since)| {
            // Asked once: one that closes between two questions would go without a word.
            let closed = peer.is_closed();
            if closed {
                gone.push((*id, since.elapsed()));
            }
            !closed
        });
        if gone.is_empty() {
            return;
        }
        for (id, connected) in &gone {
            log::info!(ConnectionId = *id, ConnectedMs = u64::try_from(connected.as_millis()).unwrap_or(u64::MAX); "Client disconnected");
        }
        lock(&self.shared.subs).retain(|s| !gone.iter().any(|(id, _)| *id == s.id));
        self.shared.wake_sampler();
    }
}

/// Lets connections in until the agent stops. Each one is checked on a thread of its own, so one that stays silent holds nobody up,
/// the agent's stop included.
pub fn serve(shared: &Arc<Shared>, host: Host) {
    serve_at_most(LIMITS, shared, host);
}

fn serve_at_most(limits: DoorLimits, shared: &Arc<Shared>, host: Host) {
    let inside = Arc::new(Inside {
        shared: shared.clone(),
        peers: Mutex::default(),
        run: paddock_log::fingerprint(host.endpoint()),
    });
    let mut door = Door::new(host, limits);
    while !shared.stopped() {
        inside.forget_closed();
        let theirs = inside.clone();
        door.admit(
            Duration::from_millis(400),
            || lock(&inside.peers).len(),
            refused,
            move |checked| match checked {
                Ok(conn) => theirs.enter(conn),
                Err(e) => refused(e),
            },
        );
    }
    // Out of the list first: nothing of a connection's end waits for it then.
    let peers = std::mem::take(&mut *lock(&inside.peers));
    for (_, p, _) in &peers {
        p.close();
    }
    Discovery::remove_if_mine(&shared.dirs.discovery());
}

/// Silent, with the wrong token or version, or one too many. Logged without content.
fn refused(e: IpcError) {
    log::error!("dyno-agent: refused a connection: {e}");
}

/// A connection on the list of those that get the news. It is on it before its first request is answered: else a job that begins and ends
/// at once would be told to nobody, and its page would wait for good. Off the list when this is dropped.
struct Listed {
    shared: Arc<Shared>,
    id: u64,
    detail: Arc<AtomicU8>,
    rx: Receiver<Message>,
    scans: Arc<ScanSlot>,
    volumes: Arc<VolumesSlot>,
    pending: Arc<Pending>,
    jobs: Arc<JobSlot>,
}

impl Listed {
    /// Only for a [`Connection`]: whoever it is from has shown the token by then.
    fn new(shared: &Arc<Shared>, _checked: &Connection) -> Self {
        let (tx, rx) = sync_channel::<Message>(QUEUE);
        let listed = Self {
            shared: shared.clone(),
            id: shared.new_conn_id(),
            detail: Arc::default(),
            rx,
            scans: Arc::default(),
            volumes: Arc::default(),
            pending: Arc::default(),
            jobs: Arc::default(),
        };
        lock(&shared.subs).push(Sub {
            id: listed.id,
            detail: listed.detail.clone(),
            tx,
            scans: listed.scans.clone(),
            volumes: listed.volumes.clone(),
            pending: listed.pending.clone(),
            jobs: listed.jobs.clone(),
        });
        listed
    }

    /// Sends the news until the app goes away or is taken off the list.
    fn sends(&self, to: &BodyPeer<Message>) {
        let slots = Slots {
            scans: &self.scans,
            volumes: &self.volumes,
            pending: &self.pending,
            jobs: &self.jobs,
        };
        pump(&self.rx, &slots, |m| to.push(m).is_ok());
    }
}

impl Drop for Listed {
    fn drop(&mut self) {
        lock(&self.shared.subs).retain(|s| s.id != self.id);
    }
}

/// Answers what the app of one connection asks.
fn answers(shared: Arc<Shared>, conn: Conn) -> impl Fn(Message) -> Result<Message, RemoteError> + Send + Sync + 'static {
    move |m| match m {
        Message::Request { request, wants } => Ok(Message::Reply(Box::new(handle(&shared, &conn, *request, wants)))),
        _ => Err(RemoteError::new(codes::UNIMPLEMENTED, "The agent only answers requests.")),
    }
}

type Work = Box<dyn FnOnce() + Send>;

fn on_a_thread(name: String, work: Work) -> std::io::Result<()> {
    std::thread::Builder::new().name(name).spawn(work).map(drop)
}

/// `answers` makes what answers the app, and the connection is on the list by then. `begins` runs what sends the news.
fn connect<H>(
    shared: &Arc<Shared>,
    conn: Connection,
    answers: impl FnOnce(Arc<Shared>, Conn) -> H,
    begins: impl FnOnce(String, Work) -> std::io::Result<()>,
) -> Result<(u64, BodyPeer<Message>), IpcError>
where
    H: Fn(Message) -> Result<Message, RemoteError> + Send + Sync + 'static,
{
    let listed = Listed::new(shared, &conn);
    let id = listed.id;
    let detail = listed.detail.clone();
    let answers = answers(shared.clone(), Conn { detail });
    let peer = BodyPeer::start(conn, BodyOptions::new("the app").serve(answers).calls(4, 64))?;
    // One thread per connection drains its queue; it ends when the app goes away or its `Sub` is dropped.
    let to = peer.clone();
    begins(format!("dyno-push-{id}"), Box::new(move || listed.sends(&to))).map_err(|e| {
        // It would go on answering an app that never gets any news.
        peer.close();
        IpcError::io(e.kind(), format!("could not start the push thread: {e}"))
    })?;
    Ok((id, peer))
}

/// What waits for one connection outside its queue.
pub(crate) struct Slots<'a> {
    pub scans: &'a ScanSlot,
    pub volumes: &'a VolumesSlot,
    pub pending: &'a Pending,
    pub jobs: &'a JobSlot,
}

/// Sends a connection's frames until the app goes away (`send` returns false) or the queue is closed. Disk scan statuses, the
/// volume list, job statuses and the wake list do not travel through the queue: their messages there only wake this loop, and after every
/// message the newest of each is taken from its slot and sent.
pub(crate) fn pump(rx: &Receiver<Message>, slots: &Slots<'_>, mut send: impl FnMut(Message) -> bool) {
    while let Ok(m) = rx.recv() {
        if !matches!(
            m,
            Message::DiskScan(_)
                | Message::DiskVolumes(_)
                | Message::Job(_)
                | Message::WolChanged(_)
                | Message::PowerChanged(_)
                | Message::WakesChanged(_)
                | Message::WidgetLayoutChanged(_)
                | Message::Alarm(_)
                | Message::Alert(_)
                | Message::Activity(_)
                | Message::EventsLost(_)
        ) && !send(m)
        {
            return;
        }
        if !slots.pending.drain(&mut send) {
            return;
        }
        if let Some(v) = slots.volumes.take() {
            if !send(Message::DiskVolumes(v)) {
                return;
            }
        }
        for status in slots.scans.take() {
            if !send(Message::DiskScan(Box::new(status))) {
                return;
            }
        }
        for status in slots.jobs.take() {
            if !send(Message::Job(Box::new(status))) {
                return;
            }
        }
    }
}

/// The error a request gets when it can't be read at all.
pub fn unreadable() -> AgentError {
    AgentError::new(ErrorCode::BadRequest, "Dyno could not read that request.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{AlarmSlot, EVENT_QUEUE, MAX_PENDING_ALARMS};
    use dyno_core::disk::scan::*;
    use paddock_jobs::time::FakeClock;
    use std::sync::mpsc::sync_channel;

    /// A new ticket for an alarm change, as `Shared::broadcast_alarm` takes one.
    fn next_ticket() -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    }

    fn status(scan: u64, seq: u64, state: ScanState) -> DiskScanStatus {
        DiskScanStatus {
            scan,
            seq,
            name: "x".into(),
            target: DiskTarget::Folder { path: "/x".into() },
            volume: None,
            state,
            phase: ScanPhase::ReadingFolders,
            progress: ScanProgress::default(),
            truncated: false,
            unreadable_first: vec![],
            needs_full_disk_access: false,
            items_per_second: None,
            eta_seconds: None,
            hidden_bytes: None,
            scanned_at: None,
            origin: ScanOrigin::Live,
            changed_bytes: None,
            replaces: None,
            not_saved: None,
        }
    }

    fn made(data: &std::path::Path) -> Arc<Shared> {
        let fake = dyno_platform::fake::Fake::new();
        let dirs = crate::paths::Dirs::at(data.join("data"));
        Shared::build(dirs, fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(())))
            .unwrap()
            .0
    }

    /// Nobody can be answered before that which answers them is made.
    #[test]
    fn who_may_ask_already_gets_the_news() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let shared = made(tmp.path());
        let mut host = crate::wire::listen().unwrap();
        let (endpoint, token) = (host.endpoint().to_string(), host.token().clone());
        let app = std::thread::spawn(move || crate::wire::connect(&endpoint, &token).unwrap());
        let conn = host.accept(paddock_testkit::HANG_GUARD).unwrap();
        let mut was_listed = false;
        let answers = |shared: Arc<Shared>, conn: Conn| {
            was_listed = lock(&shared.subs).iter().any(|s| Arc::ptr_eq(&s.detail, &conn.detail));
            answers(shared, conn)
        };
        let made = connect(&shared, conn, answers, on_a_thread);
        assert!(made.is_ok() && was_listed, "a job that ends at once would be told to nobody");
        drop(app.join());
    }

    /// The app hears that its connection is closed, and connects again.
    #[test]
    fn a_connection_that_can_get_no_news_is_closed() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let shared = made(tmp.path());
        let mut host = crate::wire::listen().unwrap();
        let (endpoint, token) = (host.endpoint().to_string(), host.token().clone());
        let app = std::thread::spawn(move || {
            let conn = crate::wire::connect(&endpoint, &token).unwrap();
            BodyPeer::<Message>::start(conn, BodyOptions::new("the agent")).unwrap()
        });
        let conn = host.accept(paddock_testkit::HANG_GUARD).unwrap();
        let app = app.join().unwrap();
        let made = connect(&shared, conn, answers, |_, _| Err(std::io::Error::other("no thread is left")));
        assert!(made.is_err());
        assert!(app.wait_closed(Some(paddock_testkit::HANG_GUARD)), "the app is told");
        assert!(lock(&shared.subs).is_empty());
    }

    /// Whoever doesn't show the token gets no news either.
    #[test]
    fn a_connection_that_is_not_checked_gets_no_news() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let shared = made(tmp.path());
        let host = crate::wire::listen().unwrap();
        let (endpoint, token) = (host.endpoint().to_string(), host.token().clone());
        let agent = {
            let shared = shared.clone();
            std::thread::spawn(move || serve(&shared, host))
        };
        let ids = || lock(&shared.subs).iter().map(|s| s.id).collect::<Vec<_>>();
        let another = crate::wire::listen().unwrap().token().clone();
        assert!(crate::wire::connect(&endpoint, &another).is_err());
        assert_eq!(ids().len(), 0);
        let conn = crate::wire::connect(&endpoint, &token).unwrap();
        let app = BodyPeer::start(conn, BodyOptions::new("the agent")).unwrap();
        crate::cli::ask(&app, dyno_core::protocol::Request::Jobs).unwrap();
        assert_eq!(ids(), [1], "the one with the token is the first that was ever on the list");
        app.close();
        shared.request_stop();
        agent.join().unwrap();
    }

    /// The silent one is never timed out here: its clock stands still.
    #[test]
    fn a_silent_connection_holds_up_neither_the_others_nor_the_stop() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let shared = made(tmp.path());
        let clock = FakeClock::new();
        let host = crate::wire::listen()
            .unwrap()
            .with_clock(Arc::new(clock.clone()), Duration::from_secs(10));
        let (endpoint, token) = (host.endpoint().to_string(), host.token().clone());
        let (ended, has_ended) = std::sync::mpsc::channel();
        let agent = {
            let shared = shared.clone();
            std::thread::spawn(move || {
                serve(&shared, host);
                ended.send(()).unwrap();
            })
        };
        let silent = paddock_ipc::endpoint::Stream::connect(&endpoint, paddock_testkit::HANG_GUARD).unwrap();
        assert!(
            clock.wait_for_started(1, paddock_testkit::HANG_GUARD),
            "the silent one is being checked"
        );
        let conn = crate::wire::connect(&endpoint, &token).expect("the next one gets in");
        let app = BodyPeer::start(conn, BodyOptions::new("the agent")).unwrap();
        crate::cli::ask(&app, dyno_core::protocol::Request::Jobs).unwrap();
        shared.request_stop();
        has_ended
            .recv_timeout(paddock_testkit::HANG_GUARD)
            .expect("the stop doesn't wait for the silent one");
        agent.join().unwrap();
        assert!(app.wait_closed(Some(paddock_testkit::HANG_GUARD)));
        drop(silent);
    }

    /// One more than the limit is told that the agent is busy; the one inside goes on.
    #[test]
    fn one_more_than_may_be_open_is_told_that_the_agent_is_busy() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let shared = made(tmp.path());
        let host = crate::wire::listen().unwrap();
        let (endpoint, token) = (host.endpoint().to_string(), host.token().clone());
        let agent = {
            let shared = shared.clone();
            // Two checks, so that only the open one can be too many.
            std::thread::spawn(move || serve_at_most(DoorLimits { open: 1, checks: 2 }, &shared, host))
        };
        let conn = crate::wire::connect(&endpoint, &token).unwrap();
        let app = BodyPeer::start(conn, BodyOptions::new("the agent")).unwrap();
        let ask = || crate::cli::ask(&app, dyno_core::protocol::Request::Jobs);
        ask().unwrap();
        let second = crate::wire::connect(&endpoint, &token).map(drop);
        assert!(matches!(&second, Err(IpcError::Remote(e)) if e.code == codes::BUSY), "{second:?}");
        ask().unwrap();
        app.close();
        shared.request_stop();
        agent.join().unwrap();
    }

    /// A connection whose check ends after the stop is closed.
    #[test]
    fn who_comes_in_after_the_stop_is_closed() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let shared = made(tmp.path());
        let mut host = crate::wire::listen().unwrap();
        let (endpoint, token) = (host.endpoint().to_string(), host.token().clone());
        let app = std::thread::spawn(move || {
            let conn = crate::wire::connect(&endpoint, &token).unwrap();
            BodyPeer::<Message>::start(conn, BodyOptions::new("the agent")).unwrap()
        });
        let conn = host.accept(paddock_testkit::HANG_GUARD).unwrap();
        let app = app.join().unwrap();
        let inside = Inside {
            shared: shared.clone(),
            peers: Mutex::default(),
            run: String::new(),
        };
        shared.request_stop();
        inside.enter(conn);
        assert!(app.wait_closed(Some(paddock_testkit::HANG_GUARD)), "the app is told");
        assert!(lock(&inside.peers).is_empty());
    }

    /// A slow app: its queue is full of other frames while a scan runs, ends and runs again. The final state must still arrive.
    #[test]
    fn a_final_scan_state_survives_a_full_queue() {
        let (tx, rx) = sync_channel::<Message>(QUEUE);
        let slot = ScanSlot::default();
        let alert = || Message::request(dyno_core::protocol::Request::Health);
        for _ in 0..QUEUE {
            tx.try_send(alert()).unwrap();
        }
        // Statuses arrive while the queue is full: their wake-ups are refused, as the real broadcast does.
        for (seq, state) in [
            (1, ScanState::Running),
            (2, ScanState::Running),
            (3, ScanState::Done),
            (4, ScanState::Running),
        ] {
            let s = status(7, seq, state);
            slot.put(s.clone());
            assert!(tx.try_send(Message::DiskScan(Box::new(s))).is_err(), "the queue is full");
        }
        slot.put(status(8, 1, ScanState::Cancelled));
        slot.put(status(7, 2, ScanState::Running)); // an older event arriving late changes nothing
        drop(tx);
        let mut got = Vec::new();
        pump(
            &rx,
            &Slots {
                scans: &slot,
                volumes: &VolumesSlot::default(),
                pending: &Pending::default(),
                jobs: &JobSlot::default(),
            },
            |m| {
                got.push(m);
                true
            },
        );
        let scans: Vec<_> = got
            .iter()
            .filter_map(|m| {
                if let Message::DiskScan(s) = m {
                    Some((s.scan, s.seq))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(scans, vec![(7, 4), (8, 1)], "the newest event of each scan, once");
        assert_eq!(got.len(), QUEUE + 2, "the other frames are all there too");
    }

    fn full_queue() -> (std::sync::mpsc::SyncSender<Message>, Receiver<Message>) {
        let (tx, rx) = sync_channel::<Message>(QUEUE);
        for _ in 0..QUEUE {
            tx.send(Message::request(dyno_core::protocol::Request::Health)).unwrap();
        }
        (tx, rx)
    }

    /// Pumps everything waiting in `rx` and returns what was sent, after the app's queue was full while `pending` filled up.
    fn pumped(rx: &Receiver<Message>, pending: &Pending) -> Vec<Message> {
        let mut got = Vec::new();
        pump(
            rx,
            &Slots {
                scans: &ScanSlot::default(),
                volumes: &VolumesSlot::default(),
                pending,
                jobs: &JobSlot::default(),
            },
            |m| {
                got.push(m);
                true
            },
        );
        got
    }

    /// A slow app: its queue is full of other frames while a whole-state event changes twice. The newest state must still arrive, once,
    /// and the other frames after it (a lost push left a window showing an old state; Linux CI lost the wake list about once in 20 runs).
    #[test]
    fn a_state_event_survives_a_full_queue_and_only_the_newest_arrives() {
        let list = |enabled| dyno_core::wol::WolView {
            enabled,
            devices: vec![],
            can_send: dyno_core::power::Capability::default(),
        };
        let wakes = |n: usize| dyno_core::power::schedule::WakesView {
            rows: Vec::with_capacity(n),
            route: dyno_core::power::schedule::WakeRouteState::Agent {
                note: String::new(),
                cant_tell: vec![],
            },
        };
        let (tx, rx) = full_queue();
        let pending = Pending::default();
        for round in 0..2 {
            pending.wol.put(round as u64 + 1, list(round == 1));
            pending.power.put(round as u64 + 1, dyno_core::power::PowerView::default());
            pending.wakes.put(round as u64 + 1, wakes(round));
            pending.layout.put(
                round as u64 + 1,
                if round == 0 {
                    dyno_core::widgets::DynoSurface::MenuBar
                } else {
                    dyno_core::widgets::DynoSurface::Popover
                },
            );
            assert!(
                tx.try_send(Message::WolChanged(Box::new(list(round == 1)))).is_err(),
                "the queue is full"
            );
        }
        drop(tx);
        let got = pumped(&rx, &pending);
        let wol: Vec<bool> = got
            .iter()
            .filter_map(|m| if let Message::WolChanged(v) = m { Some(v.enabled) } else { None })
            .collect();
        assert_eq!(wol, [true], "the newest wake list, once");
        assert_eq!(
            got.iter().filter(|m| matches!(m, Message::PowerChanged(_))).count(),
            1,
            "the power view"
        );
        assert_eq!(
            got.iter().filter(|m| matches!(m, Message::WakesChanged(_))).count(),
            1,
            "the wake schedules"
        );
        let layouts: Vec<_> = got
            .iter()
            .filter(|m| matches!(m, Message::WidgetLayoutChanged(dyno_core::widgets::DynoSurface::Popover)))
            .collect();
        assert_eq!(layouts.len(), 1, "the newest widget layout");
        assert_eq!(got.iter().filter(|m| matches!(m, Message::WidgetLayoutChanged(_))).count(), 1);
        assert_eq!(got.len(), QUEUE + 4, "the other frames are all there too");
    }

    fn alarm(id: u64, kind: dyno_core::alarms::ChangeKind, notify: bool) -> dyno_core::alarms::AlarmChange {
        dyno_core::alarms::AlarmChange {
            ticket: next_ticket(),
            kind,
            alarm: dyno_core::alarms::Alarm {
                id,
                rule: String::new(),
                key: format!("k{id}"),
                severity: dyno_core::health::Severity::Warning,
                state: dyno_core::alarms::AlarmState::Active,
                title: String::new(),
                detail: String::new(),
                first_seen: dyno_core::time::Timestamp(0),
                last_seen: dyno_core::time::Timestamp(0),
                repeat_count: 1,
                times_begun: 1,
                current_value: None,
                metric: None,
                notes: vec![],
                acknowledged_at: None,
                cleared_at: None,
                shelved: None,
                muted: false,
                chattering: false,
                expires_at: None,
                not_known_since: None,
                shelved_at: None,
            },
            notify,
            at: dyno_core::time::Timestamp(id as i64),
        }
    }

    /// Raised and cleared before the app read either: the notification still goes out, and the tray ends with the final state.
    #[test]
    fn an_alarm_raised_and_cleared_behind_a_full_queue_still_notifies_and_ends_final() {
        use dyno_core::alarms::ChangeKind::{Raised, Returned};
        let (tx, rx) = full_queue();
        let pending = Pending::default();
        pending.alarms.put(alarm(7, Raised, true));
        assert!(tx.try_send(Message::Alarm(Box::new(alarm(7, Raised, true)))).is_err());
        pending.alarms.put(alarm(7, Returned, false));
        pending.alarms.put(alarm(9, Raised, true));
        drop(tx);
        let got: Vec<(u64, dyno_core::alarms::ChangeKind, bool)> = pumped(&rx, &pending)
            .into_iter()
            .filter_map(|m| {
                if let Message::Alarm(c) = m {
                    Some((c.alarm.id, c.kind, c.notify))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            got,
            [(7, Raised, true), (7, Returned, false), (9, Raised, true)],
            "the notifying change first, the final state last"
        );
    }

    /// Changes that do not notify are merged into the latest: nothing user-visible is lost, and no stale "first" is delivered.
    #[test]
    fn quiet_alarm_changes_are_merged_and_a_later_notifying_one_is_kept() {
        use dyno_core::alarms::ChangeKind::{Acknowledged, Raised, Returned};
        let pending = Pending::default();
        pending.alarms.put(alarm(5, Acknowledged, false));
        pending.alarms.put(alarm(5, dyno_core::alarms::ChangeKind::Muted, false));
        pending.alarms.put(alarm(5, Returned, false));
        let (changes, lost) = pending.alarms.take();
        assert_eq!(
            (changes.iter().map(|c| c.kind).collect::<Vec<_>>(), lost),
            (vec![Returned], 0),
            "only the final state"
        );
        pending.alarms.put(alarm(6, Acknowledged, false));
        pending.alarms.put(alarm(6, Raised, true));
        pending.alarms.put(alarm(6, Returned, false));
        let kinds: Vec<_> = pending.alarms.take().0.iter().map(|c| (c.kind, c.notify)).collect();
        assert_eq!(
            kinds,
            [(Raised, true), (Returned, false)],
            "the notifying change is kept even when it was not the first"
        );
    }

    #[test]
    fn alerts_given_up_by_the_bound_are_counted_apart_from_activity() {
        let pending = Pending::default();
        let alert = |n: usize| dyno_core::alerts::Alert {
            id: format!("x{n}"),
            at: dyno_core::time::Timestamp(0),
            kind: dyno_core::alerts::AlertKind::LowDisk,
            severity: dyno_core::health::Severity::Warning,
            title: String::new(),
            detail: String::new(),
        };
        for n in 0..EVENT_QUEUE + 2 {
            pending.events.push(Message::Alert(alert(n)));
        }
        let (items, activity, alerts) = pending.events.take();
        assert_eq!((items.len(), activity, alerts), (EVENT_QUEUE, 0, 2));
    }

    /// Dyno ADR 0034: a change that was read earlier but arrives after a newer one of its alarm is refused, also after the app took the
    /// newer one; another alarm is not affected.
    #[test]
    fn an_older_alarm_change_arriving_late_is_refused() {
        use dyno_core::alarms::ChangeKind::{Raised, Returned};
        let slot = AlarmSlot::default();
        let at = |ticket, mut c: dyno_core::alarms::AlarmChange| {
            c.ticket = ticket;
            c
        };
        assert!(slot.put(at(5, alarm(7, Returned, false))));
        assert!(!slot.put(at(4, alarm(7, Raised, true))), "older than the stored change of alarm 7");
        let (got, _) = slot.take();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].kind, Returned);
        assert!(!slot.put(at(3, alarm(7, Raised, true))), "still refused after the take");
        assert!(slot.put(at(3, alarm(8, Raised, true))), "another alarm is its own sequence");
    }

    /// Dyno ADR 0034 (P2-4): the power view read earlier, pushed later, never replaces the newer one, also after the newer was taken.
    #[test]
    fn an_older_power_view_arriving_late_is_refused() {
        let pending = Pending::default();
        let on = dyno_core::power::PowerView::default();
        assert!(pending.power.put(2, on.clone()));
        assert!(!pending.power.put(1, on));
        assert!(pending.power.take().is_some());
        assert!(!pending.power.put(1, dyno_core::power::PowerView::default()));
        assert!(pending.power.take().is_none());
    }

    #[test]
    fn the_pending_alarms_are_bounded_and_say_how_many_were_lost() {
        use dyno_core::alarms::ChangeKind::Raised;
        let pending = Pending::default();
        for id in 0..(MAX_PENDING_ALARMS as u64 + 5) {
            pending.alarms.put(alarm(id, Raised, true));
        }
        let (changes, lost) = pending.alarms.take();
        assert_eq!((changes.len(), lost), (MAX_PENDING_ALARMS, 5));
        assert_eq!(changes[0].alarm.id, 5, "the oldest were the ones given up");
    }

    fn activity(n: usize) -> dyno_core::activity::ActivityEntry {
        dyno_core::activity::ActivityEntry {
            id: format!("a{n}"),
            at: dyno_core::time::Timestamp(n as i64),
            kind: dyno_core::activity::ActivityKind::System,
            title: format!("entry {n}"),
            detail: String::new(),
        }
    }

    /// Events are appended, never merged: a slow app gets them in order up to a bound, then the oldest go and the count is told.
    #[test]
    fn activity_behind_a_full_queue_arrives_in_order_and_an_overflow_is_counted() {
        let (tx, rx) = full_queue();
        let pending = Pending::default();
        let total = EVENT_QUEUE + 3;
        for n in 0..total {
            pending.events.push(Message::Activity(activity(n)));
            assert!(tx.try_send(Message::Activity(activity(n))).is_err());
        }
        pending.events.push(Message::Alert(dyno_core::alerts::Alert {
            id: "x".into(),
            at: dyno_core::time::Timestamp(0),
            kind: dyno_core::alerts::AlertKind::LowDisk,
            severity: dyno_core::health::Severity::Warning,
            title: String::new(),
            detail: String::new(),
        }));
        drop(tx);
        let got = pumped(&rx, &pending);
        let ids: Vec<String> = got
            .iter()
            .filter_map(|m| if let Message::Activity(a) = m { Some(a.id.clone()) } else { None })
            .collect();
        assert_eq!(ids.len(), EVENT_QUEUE - 1, "the bound, minus the slot the alert took");
        assert_eq!(ids.first().map(String::as_str), Some("a4"), "the oldest were given up");
        assert_eq!(ids.last().map(String::as_str), Some(format!("a{}", total - 1).as_str()));
        let lost: Vec<_> = got
            .iter()
            .filter_map(|m| if let Message::EventsLost(l) = m { Some(*l) } else { None })
            .collect();
        assert_eq!(
            lost,
            [dyno_core::protocol::LostEvents {
                activity: 4,
                alerts: 0,
                alarms: 0
            }],
            "four rows were lost, once"
        );
        assert!(
            got.iter().any(|m| matches!(m, Message::Alert(_))),
            "alerts travel in the same queue"
        );
    }

    #[test]
    fn the_final_state_wins_over_everything_before_it() {
        let slot = ScanSlot::default();
        slot.put(status(1, 5, ScanState::Done));
        slot.put(status(1, 4, ScanState::Running));
        let taken = slot.take();
        assert_eq!((taken.len(), taken[0].state.clone()), (1, ScanState::Done));
        assert!(slot.take().is_empty());
    }

    #[test]
    fn the_pump_stops_when_the_app_is_gone() {
        let (tx, rx) = sync_channel::<Message>(QUEUE);
        let slot = ScanSlot::default();
        slot.put(status(1, 1, ScanState::Done));
        tx.try_send(Message::DiskScan(Box::new(status(1, 1, ScanState::Done)))).unwrap();
        tx.try_send(Message::request(dyno_core::protocol::Request::Health)).unwrap();
        pump(
            &rx,
            &Slots {
                scans: &slot,
                volumes: &VolumesSlot::default(),
                pending: &Pending::default(),
                jobs: &JobSlot::default(),
            },
            |_| false,
        );
        slot.put(status(2, 1, ScanState::Done));
        tx.try_send(Message::request(dyno_core::protocol::Request::Health)).unwrap();
        let mut sent = 0;
        pump(
            &rx,
            &Slots {
                scans: &slot,
                volumes: &VolumesSlot::default(),
                pending: &Pending::default(),
                jobs: &JobSlot::default(),
            },
            |_| {
                sent += 1;
                false
            },
        );
        assert_eq!(sent, 1);
    }

    #[test]
    fn the_newest_volume_list_survives_a_full_queue_and_an_older_one_never_replaces_it() {
        use dyno_core::process::ListOrReason;
        let volume = |id: &str| dyno_core::disk::volume::Volume {
            id: id.into(),
            name: id.into(),
            mount: format!("/{id}"),
            fs: "apfs".into(),
            location: dyno_core::disk::volume::VolumeLocation::Internal,
            capacity: None,
            free: None,
            rotational: None,
            identity: None,
            read_only: false,
            reachable: true,
            whole_volume: true,
            measured_at: None,
            freshness: Default::default(),
        };
        let (tx, rx) = sync_channel::<Message>(QUEUE);
        let (scans, volumes) = (ScanSlot::default(), VolumesSlot::default());
        for _ in 0..QUEUE {
            tx.try_send(Message::request(dyno_core::protocol::Request::Health)).unwrap();
        }
        volumes.put(3, ListOrReason::capped(vec![volume("new")]));
        volumes.put(2, ListOrReason::capped(vec![volume("older")]));
        assert!(
            tx.try_send(Message::DiskVolumes(ListOrReason::capped(Vec::new()))).is_err(),
            "the queue is full: the wake-up is refused"
        );
        drop(tx);
        let mut got = Vec::new();
        pump(
            &rx,
            &Slots {
                scans: &scans,
                volumes: &volumes,
                pending: &Pending::default(),
                jobs: &JobSlot::default(),
            },
            |m| {
                got.push(m);
                true
            },
        );
        let lists: Vec<Vec<String>> = got
            .iter()
            .filter_map(|m| {
                if let Message::DiskVolumes(v) = m {
                    Some(v.items().unwrap().iter().map(|x| x.id.clone()).collect())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(lists, vec![vec!["new".to_string()]], "once, the newest listing's");
    }

    #[test]
    fn the_newest_status_of_each_job_survives_a_full_queue_and_a_final_state_is_never_dropped() {
        use paddock_jobs::wire::{WireSnapshot, WireState};
        let job = |id: u64, seq: u64, state: WireState| WireSnapshot {
            id,
            kind: "find-files".into(),
            title: "Finding files".into(),
            subject: None,
            state,
            seq,
            elapsed_ms: 0,
            eta_ms: None,
            cancellable: true,
            not_cancellable_reason: None,
        };
        let (tx, rx) = sync_channel::<Message>(QUEUE);
        for _ in 0..QUEUE {
            tx.try_send(Message::request(dyno_core::protocol::Request::Health)).unwrap();
        }
        let jobs = JobSlot::default();
        for (seq, state) in [(1, WireState::Queued), (2, WireState::Running(None)), (3, WireState::Done)] {
            jobs.put(job(7, seq, state.clone()));
            assert!(
                tx.try_send(Message::Job(Box::new(job(7, seq, state)))).is_err(),
                "the queue is full"
            );
        }
        jobs.put(job(7, 2, WireState::Running(None))); // an older event arriving late changes nothing
        jobs.put(job(8, 1, WireState::Cancelled(paddock_jobs::CancelReason::User)));
        drop(tx);
        let mut got = Vec::new();
        pump(
            &rx,
            &Slots {
                scans: &ScanSlot::default(),
                volumes: &VolumesSlot::default(),
                pending: &Pending::default(),
                jobs: &jobs,
            },
            |m| {
                got.push(m);
                true
            },
        );
        let seen: Vec<_> = got
            .iter()
            .filter_map(|m| {
                if let Message::Job(j) = m {
                    Some((j.id, j.seq, j.is_terminal()))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            seen,
            vec![(7, 3, true), (8, 1, true)],
            "the newest of each job, once, and the end of each"
        );
    }
}

#[cfg(test)]
mod red_proofs {
    const FAULTS: &[(&str, &str, &str)] = &[(
        "old-answer",
        "server::tests::a_connection_that_is_not_checked_gets_no_news",
        "called `Result::unwrap()`",
    )];

    #[test]
    fn each_fault_is_seen_by_its_own_test() {
        dyno_core::red::proves(FAULTS);
    }
}
