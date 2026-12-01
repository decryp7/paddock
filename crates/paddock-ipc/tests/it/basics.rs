//! Bodies, tokens, errors, endpoints and the handshake (Debrief's `wire`/`error` and Dyno's `token`/`endpoint`/`host`
//! cases). Nothing here measures time: timeouts are asserted by their outcome.

use crate::common;
use common::GUARD;
use paddock_ipc::endpoint::{self, Access, Listener, Stream};
use paddock_ipc::frame::{self, Frame, FrameLimit, ProtocolVersion};
use paddock_ipc::wire::{Json, decode, encode};
use paddock_ipc::{Client, Host, IpcError, RemoteError, Token, codes, panic_message};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::time::Duration;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Msg {
    name: String,
    args: Json,
    extra: Option<Json>,
}

#[test]
fn json_crosses_as_text_in_postcard_and_as_itself_in_json() {
    let m = Msg {
        name: "x".into(),
        args: json!({"a": [1, 2.5, "é"], "b": null}).into(),
        extra: None,
    };
    let bytes = encode(&m).unwrap();
    assert_eq!(decode::<Msg>(&bytes).unwrap(), m);
    let text = serde_json::to_string(&m).unwrap();
    assert!(text.contains("\"args\":{\"a\""), "{text}");
    assert_eq!(serde_json::from_str::<Msg>(&text).unwrap(), m);
    assert_eq!(m.args.get("b"), Some(&Value::Null));
    assert_eq!(Json::from(json!(1)).into_inner(), json!(1));
}

#[test]
fn a_json_number_crosses_unchanged() {
    // Found by the fuzz target: without exact float parsing a value could change by one unit in the last place each time
    // it crossed the IPC.
    let v: Json = serde_json::from_str::<Value>("55555750000000000179388785717011")
        .unwrap()
        .into();
    let once = decode::<Json>(&encode(&v).unwrap()).unwrap();
    assert_eq!(once, v);
    assert_eq!(decode::<Json>(&encode(&once).unwrap()).unwrap(), v);
}

#[test]
fn bad_bodies_are_errors() {
    let bytes = encode(&7u32).unwrap();
    let mut long = bytes.clone();
    long.push(1);
    assert!(decode::<u32>(&long).unwrap_err().contains("trailing"));
    assert!(decode::<String>(&[200]).is_err());
    assert!(decode::<Json>(&encode(&"{nope").unwrap()).is_err());
}

#[test]
fn typed_errors_roundtrip_and_describe_themselves() {
    let e = RemoteError::new("noModel", "no such model — café").with_data(json!({"limit": 5}));
    assert_eq!(e.to_string(), "no such model — café");
    assert!(e.is("noModel"));
    assert_eq!(
        serde_json::from_str::<RemoteError>(&serde_json::to_string(&e).unwrap()).unwrap(),
        e
    );
    assert_eq!(decode::<RemoteError>(&encode(&e).unwrap()).unwrap(), e);
    let all = [
        IpcError::Spawn("cannot".into()),
        IpcError::Closed("x".into()),
        IpcError::Timeout,
        IpcError::Protocol("p".into()),
        IpcError::TooLarge { len: 2, max: 1 },
        IpcError::Remote(RemoteError::new("c", "r")),
        IpcError::Version("v".into()),
        IpcError::Auth("a".into()),
        IpcError::Denied("d".into()),
        IpcError::io(io::ErrorKind::PermissionDenied, "no"),
    ];
    for e in &all {
        assert!(!e.to_string().is_empty());
    }
    assert_eq!(all[1].to_string(), "the connection ended (x)");
    assert!(IpcError::Timeout.is_process_failure());
    assert!(
        !all[4].is_process_failure()
            && !all[5].is_process_failure()
            && !all[8].is_process_failure()
    );
    assert!(matches!(
        IpcError::from(io::Error::from(io::ErrorKind::BrokenPipe)),
        IpcError::Closed(_)
    ));
    assert!(matches!(
        IpcError::from(io::Error::new(io::ErrorKind::PermissionDenied, "no")),
        IpcError::Io {
            kind: io::ErrorKind::PermissionDenied,
            ..
        }
    ));
    assert_eq!(panic_message(&"s"), "s");
    assert_eq!(panic_message(&String::from("t")), "t");
    assert_eq!(panic_message(&5u8), "unknown panic");
}

#[test]
fn tokens_are_random_roundtrip_through_hex_and_compare_exactly() {
    let t = Token::random().unwrap();
    assert_ne!(t.as_bytes(), Token::random().unwrap().as_bytes());
    let hex = t.to_hex();
    assert_eq!(hex.len(), 64);
    assert!(Token::from_hex(&hex).unwrap().matches(t.as_bytes()));
    let mut other = *t.as_bytes();
    other[31] ^= 1;
    assert!(!t.matches(&other));
    assert!(Token::from_hex("zz").is_none());
    assert!(Token::from_hex(&"g".repeat(64)).is_none());
    assert!(Token::from_hex(&"é".repeat(32)).is_none());
    assert_eq!(format!("{t:?}"), "Token(..)");
    assert!(Token::from_bytes([1; 32]).matches(&[1; 32]));
}

fn pair_with_pid() -> (Stream, Stream, Option<u32>) {
    let mut l = Listener::bind().unwrap();
    let name = l.name().to_string();
    let client = std::thread::spawn(move || Stream::connect(&name, GUARD).unwrap());
    let (server, pid) = l.accept(GUARD).unwrap();
    (server, client.join().unwrap(), pid)
}

#[test]
fn endpoints_are_random_private_and_carry_bytes_both_ways() {
    let a = Listener::bind().unwrap();
    let b = Listener::bind().unwrap();
    assert_ne!(a.name(), b.name());
    assert!(a.name().contains("paddock-"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::path::Path::new(a.name())
            .parent()
            .unwrap()
            .to_path_buf();
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        drop(a);
        assert!(!dir.exists(), "the private folder goes with the listener");
    }
    let (mut s, mut c, pid) = pair_with_pid();
    if cfg!(any(windows, target_os = "linux", target_os = "macos")) {
        assert_eq!(pid, Some(std::process::id()));
    }
    #[cfg(unix)]
    assert!(s.peer_uid().is_some());
    c.write_all(b"ping").unwrap();
    let mut buf = [0u8; 4];
    s.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"ping");
    s.write_all(b"pong").unwrap();
    s.flush().unwrap();
    c.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"pong");
}

#[test]
fn an_endpoint_goes_in_the_runtime_folder_when_the_path_fits() {
    let dir = tempfile::tempdir().unwrap();
    let l = Listener::bind_in(dir.path()).unwrap();
    #[cfg(unix)]
    assert!(
        l.name().starts_with(&*dir.path().to_string_lossy()) || dir.path().as_os_str().len() > 60,
        "{}",
        l.name()
    );
    let name = l.name().to_string();
    drop(l);
    assert!(Stream::connect(&name, Duration::from_millis(10)).is_err());
    // A folder too deep for a socket path falls back to the temporary folder.
    let deep = dir.path().join("d".repeat(120));
    assert!(Listener::bind_in(&deep).is_ok());
}

#[test]
fn reading_and_writing_on_two_threads_do_not_block_each_other() {
    let (s, mut c, _) = pair_with_pid();
    let mut reader = s.try_clone().unwrap();
    let mut writer = s;
    let r = std::thread::spawn(move || {
        let mut buf = [0u8; 5];
        reader.read_exact(&mut buf).map(|()| buf)
    });
    writer.write_all(b"hello").unwrap();
    let mut buf = [0u8; 5];
    c.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"hello");
    c.write_all(b"world").unwrap();
    assert_eq!(&r.join().unwrap().unwrap(), b"world");
}

#[test]
fn accept_and_reads_time_out_and_the_listener_still_works() {
    let mut l = Listener::bind().unwrap();
    assert_eq!(
        l.accept(Duration::from_millis(1)).err().map(|e| e.kind()),
        Some(io::ErrorKind::TimedOut)
    );
    let name = l.name().to_string();
    let client = std::thread::spawn(move || Stream::connect(&name, GUARD).unwrap());
    let (mut s, _) = l.accept(GUARD).unwrap();
    let _c = client.join().unwrap();
    s.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
    let err = s.read(&mut [0u8; 1]).unwrap_err();
    assert!(
        matches!(
            err.kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
        ),
        "{err:?}"
    );
    s.set_read_timeout(None).unwrap();
    assert!(
        Stream::connect(
            &format!("{}-gone", Listener::bind().unwrap().name()),
            Duration::from_millis(1)
        )
        .is_err()
    );
}

#[test]
fn a_closer_wakes_a_blocked_reader_and_the_other_side_sees_the_end() {
    let (s, mut c, _) = pair_with_pid();
    let closer = s.try_clone().unwrap().closer().unwrap();
    let mut reader = s;
    let r = std::thread::spawn(move || reader.read(&mut [0u8; 1]));
    closer.close();
    closer.close();
    assert_eq!(r.join().unwrap().unwrap(), 0);
    drop(closer);
    assert_eq!(c.read(&mut [0u8; 1]).unwrap_or(0), 0);
}

#[test]
fn a_fixed_endpoint_replaces_a_stale_socket_but_nothing_else() {
    let access = Access::owner_only();
    assert_ne!(Access::service_for_interactive_users().sddl, access.sddl);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock").to_string_lossy().into_owned();
        let l = Listener::bind_fixed(&path, &access).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        drop(l);
        // A crashed run leaves the socket file (and no holder): the next one replaces it.
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        assert!(std::path::Path::new(&path).exists());
        let l = Listener::bind_fixed(&path, &access).unwrap();
        drop(l);
        assert!(!std::path::Path::new(&path).exists());
        let file = dir.path().join("f").to_string_lossy().into_owned();
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            Listener::bind_fixed(&file, &access).err().map(|e| e.kind()),
            Some(io::ErrorKind::AlreadyExists)
        );
        assert!(Listener::bind_fixed(&"x".repeat(200), &access).is_err());
    }
    let (_, _) = endpoint::pair().unwrap();
}

fn host(protocol: ProtocolVersion) -> Host {
    Host::listen(FrameLimit::default(), protocol)
        .unwrap()
        .named("Debrief")
}

fn connect_from_thread(
    h: &Host,
    token: Token,
    protocol: ProtocolVersion,
) -> std::thread::JoinHandle<Result<paddock_ipc::Connection, IpcError>> {
    let name = h.endpoint().to_string();
    std::thread::spawn(move || Client::connect(&name, &token, FrameLimit::default(), protocol))
}

#[test]
fn the_handshake_authenticates_the_token_and_the_pid() {
    let mut h = host(ProtocolVersion::new(1, 2));
    assert_eq!(h.limit(), FrameLimit::default());
    assert_eq!(h.protocol(), ProtocolVersion::new(1, 2));
    let client = connect_from_thread(&h, h.token().clone(), ProtocolVersion::new(1, 1));
    let conn = h.accept(GUARD).unwrap();
    assert_eq!(conn.peer_pid(), Some(std::process::id()));
    assert_eq!(conn.protocol(), ProtocolVersion::new(1, 1));
    assert_eq!(conn.limit(), FrameLimit::default());
    #[cfg(unix)]
    assert!(conn.peer_uid().is_some());
    let theirs = client.join().unwrap().unwrap();
    assert_eq!(theirs.protocol(), ProtocolVersion::new(1, 2));
    assert_eq!(theirs.peer_pid(), None);

    // A wrong token is refused on both sides.
    let client = connect_from_thread(&h, Token::from_bytes([9; 32]), ProtocolVersion::new(1, 0));
    assert!(matches!(h.accept(GUARD), Err(IpcError::Auth(m)) if m.contains("token")));
    let got = client.join().unwrap();
    assert!(matches!(got, Err(IpcError::Auth(_))), "{got:?}");

    // Only the process this host started.
    let client = connect_from_thread(&h, h.token().clone(), ProtocolVersion::new(1, 0));
    assert!(matches!(
        h.accept_while(Some(std::process::id() + 1), GUARD, &mut || Ok(())),
        Err(IpcError::Auth(_))
    ));
    assert!(matches!(client.join().unwrap(), Err(IpcError::Auth(_))));

    // Nobody came, or the caller stops waiting.
    assert_eq!(h.accept(Duration::ZERO).err(), Some(IpcError::Timeout));
    assert_eq!(
        h.accept_while(None, GUARD, &mut || Err(IpcError::Spawn("gone".into())))
            .err(),
        Some(IpcError::Spawn("gone".into()))
    );
}

#[test]
fn a_client_of_another_protocol_is_told_which_side_to_update() {
    let mut h = host(ProtocolVersion::new(2, 3));
    let client = connect_from_thread(&h, h.token().clone(), ProtocolVersion::new(2, 4));
    let ours = h.accept(GUARD).unwrap_err();
    assert!(
        matches!(&ours, IpcError::Version(m) if m.contains("needs a newer Debrief")),
        "{ours:?}"
    );
    assert!(matches!(client.join().unwrap(), Err(IpcError::Version(m)) if m.contains("2.4")));
    let client = connect_from_thread(&h, h.token().clone(), ProtocolVersion::new(1, 9));
    assert!(matches!(h.accept(GUARD), Err(IpcError::Version(m)) if m.contains("too old")));
    assert!(client.join().unwrap().is_err());
}

#[test]
fn a_first_frame_that_is_not_a_hello_or_of_another_frame_version_is_refused() {
    let mut h = host(ProtocolVersion::UNVERSIONED);
    for bytes in [
        frame::encode(&Frame::Cancel { id: 1 }, FrameLimit::default()).unwrap(),
        {
            // A version-1 hello: refused by its frame version.
            let body = postcard::to_stdvec(&(0u32, 1u16, [1u8; 32], 7u32)).unwrap();
            let mut b = (body.len() as u32).to_le_bytes().to_vec();
            b.extend(body);
            b
        },
        // A hello with a valid start but a broken rest.
        vec![3, 0, 0, 0, 0, 2, 0],
    ] {
        let name = h.endpoint().to_string();
        let t = std::thread::spawn(move || {
            let mut s = Stream::connect(&name, GUARD).unwrap();
            s.write_all(&bytes).unwrap();
            frame::read_frame(&mut s, FrameLimit::default())
        });
        let e = h.accept(GUARD).unwrap_err();
        assert!(
            matches!(e, IpcError::Protocol(_) | IpcError::Version(_)),
            "{e:?}"
        );
        // The client is told why, not left with a closed stream.
        let told = t.join().unwrap();
        assert!(
            matches!(&told, Ok(Frame::Fail { id: 0, error }) if error.is(codes::INVALID) || error.is(codes::VERSION)),
            "{told:?}"
        );
    }
    // A client that leaves before its hello.
    let name = h.endpoint().to_string();
    std::thread::spawn(move || drop(Stream::connect(&name, GUARD).unwrap()))
        .join()
        .unwrap();
    assert!(matches!(h.accept(GUARD), Err(IpcError::Closed(_))));
    // A host that answers garbage, or closes.
    let mut l = Listener::bind().unwrap();
    let name = l.name().to_string();
    let t = std::thread::spawn(move || {
        Client::connect(
            &name,
            &Token::from_bytes([1; 32]),
            FrameLimit::default(),
            ProtocolVersion::UNVERSIONED,
        )
    });
    let (mut s, _) = l.accept(GUARD).unwrap();
    let _hello = frame::read_frame(&mut s, FrameLimit::default()).unwrap();
    frame::write_frame(&mut s, &Frame::Cancel { id: 1 }, FrameLimit::default()).unwrap();
    assert!(matches!(t.join().unwrap(), Err(IpcError::Protocol(_))));
    let name = l.name().to_string();
    let t = std::thread::spawn(move || {
        Client::connect(
            &name,
            &Token::from_bytes([1; 32]),
            FrameLimit::default(),
            ProtocolVersion::UNVERSIONED,
        )
    });
    let (s, _) = l.accept(GUARD).unwrap();
    drop(s);
    assert!(t.join().unwrap().is_err());
    assert!(codes::TOO_LARGE != codes::BUSY);
}

/// A credential source the test controls (IP1 item 5).
#[cfg(unix)]
struct FakeUid(Option<u32>);

#[cfg(unix)]
impl paddock_ipc::handshake::PeerCredentials for FakeUid {
    fn peer_uid(&self) -> Option<u32> {
        self.0
    }
}

#[cfg(unix)]
fn authenticate_with(
    h: &mut Host,
    uid: Option<u32>,
) -> (Result<paddock_ipc::Connection, IpcError>, bool) {
    let client = connect_from_thread(h, h.token().clone(), ProtocolVersion::UNVERSIONED);
    let (stream, pid) = h.accept_raw(GUARD).unwrap();
    let result = h
        .authenticator()
        .authenticate_as(stream, pid, None, &FakeUid(uid));
    let client_ok = match &result {
        // Keep the connection open until the client has finished its own handshake.
        Ok(_) => client.join().unwrap().is_ok(),
        Err(_) => client.join().unwrap().is_err(),
    };
    (result, client_ok)
}

#[cfg(unix)]
#[test]
fn a_host_for_its_own_account_refuses_a_client_of_another_user() {
    // SAFETY: `geteuid` has no arguments and cannot fail.
    #[allow(unsafe_code)]
    let me = unsafe { libc::geteuid() };
    let mut h = host(ProtocolVersion::UNVERSIONED).same_account_only();
    let (other, client_saw_refusal) = authenticate_with(&mut h, Some(me.wrapping_add(1)));
    assert!(
        matches!(&other, Err(IpcError::Auth(m)) if m.contains("another user")),
        "{other:?}"
    );
    assert!(
        client_saw_refusal,
        "the client must be refused, not left waiting"
    );
    let (unknown, _) = authenticate_with(&mut h, None);
    assert!(
        matches!(&unknown, Err(IpcError::Auth(m)) if m.contains("could not be read")),
        "{unknown:?}"
    );
    let (same, client_ok) = authenticate_with(&mut h, Some(me));
    assert_eq!(same.unwrap().peer_uid(), Some(me));
    assert!(client_ok);
}

#[cfg(unix)]
#[test]
fn a_service_host_without_the_rule_serves_other_accounts() {
    let mut h = host(ProtocolVersion::UNVERSIONED);
    let (conn, client_ok) = authenticate_with(&mut h, Some(0xFFFF_0001));
    assert_eq!(conn.unwrap().peer_uid(), Some(0xFFFF_0001));
    assert!(client_ok);
}

/// The OS is the real credentials source of a stream (IP1 item 5).
#[cfg(unix)]
#[test]
fn a_streams_credentials_are_the_os_answer() {
    use paddock_ipc::PeerCredentials;
    let (a, b) = endpoint::pair().unwrap();
    // SAFETY: `geteuid` has no arguments and cannot fail.
    #[allow(unsafe_code)]
    let me = unsafe { libc::geteuid() };
    assert_eq!(PeerCredentials::peer_uid(&a), Some(me));
    assert_eq!(PeerCredentials::peer_uid(&b), a.peer_uid());
}

/// A second fixed bind must not take the endpoint from a live owner: the first stays reachable and the second is told it is
/// in use (rule 53: the held lock decides, never a connect).
#[cfg(unix)]
#[test]
fn a_second_fixed_bind_never_takes_the_endpoint_from_a_live_owner() {
    let access = Access::owner_only();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock").to_string_lossy().into_owned();
    let mut first = Listener::bind_fixed(&path, &access).unwrap();
    let second = Listener::bind_fixed(&path, &access);
    assert_eq!(
        second.err().map(|e| e.kind()),
        Some(io::ErrorKind::AddrInUse),
        "a live owner's endpoint was taken"
    );
    let client = std::thread::spawn({
        let path = path.clone();
        move || std::os::unix::net::UnixStream::connect(path).map(|_| ())
    });
    assert!(first.accept(std::time::Duration::from_secs(5)).is_ok());
    client.join().unwrap().unwrap();
    // The owner going away frees the endpoint again.
    drop(first);
    assert!(Listener::bind_fixed(&path, &access).is_ok());
}

/// Two binds at once: exactly one wins, the other gets "in use".
#[cfg(unix)]
#[test]
fn two_simultaneous_fixed_binds_have_exactly_one_winner() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock").to_string_lossy().into_owned();
    let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
    let run = |gate: std::sync::Arc<std::sync::Barrier>, path: String| {
        std::thread::spawn(move || {
            gate.wait();
            Listener::bind_fixed(&path, &Access::owner_only())
        })
    };
    let (a, b) = (run(gate.clone(), path.clone()), run(gate, path));
    let results = [a.join().unwrap(), b.join().unwrap()];
    let won = results.iter().filter(|r| r.is_ok()).count();
    let busy = results
        .iter()
        .filter(|r| matches!(r, Err(e) if e.kind() == io::ErrorKind::AddrInUse))
        .count();
    assert_eq!((won, busy), (1, 1));
}

/// A server that was displaced (its socket replaced by a successor's) removes nothing when it ends.
#[cfg(unix)]
#[test]
fn a_displaced_server_leaves_its_successors_socket() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock").to_string_lossy().into_owned();
    let first = Listener::bind_fixed(&path, &Access::owner_only()).unwrap();
    std::fs::remove_file(&path).unwrap();
    let successor = std::os::unix::net::UnixListener::bind(&path).unwrap();
    drop(first);
    assert!(
        std::path::Path::new(&path).exists(),
        "the successor's socket was unlinked"
    );
    drop(successor);
}

/// The owner lock is private and never followed: a symlink, a non-regular file or a file others can open refuses the bind.
#[cfg(unix)]
#[test]
fn the_owner_lock_refuses_a_symlink_and_a_non_regular_file_and_tightens_a_loose_mode() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let access = Access::owner_only();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock").to_string_lossy().into_owned();
    let lock = format!("{path}.lock");
    let kind = |p: &str| Listener::bind_fixed(p, &access).err().map(|e| e.kind());
    // A symlink (even to a file we own).
    let target = dir.path().join("target");
    std::fs::write(&target, b"").unwrap();
    symlink(&target, &lock).unwrap();
    assert_eq!(kind(&path), Some(io::ErrorKind::InvalidInput));
    std::fs::remove_file(&lock).unwrap();
    // A directory.
    std::fs::create_dir(&lock).unwrap();
    assert!(kind(&path).is_some());
    std::fs::remove_dir(&lock).unwrap();
    // Our own file with a loose mode is made 0600 and used.
    std::fs::write(&lock, b"").unwrap();
    std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o666)).unwrap();
    let l = Listener::bind_fixed(&path, &access).unwrap();
    assert_eq!(
        std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
        0o600
    );
    drop(l);
}

/// An older owner that holds no lock but still answers keeps its endpoint (the connect probe only ever refuses); the socket
/// of one that is gone is replaced.
#[cfg(unix)]
#[test]
fn an_owner_without_a_lock_that_still_answers_keeps_its_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock").to_string_lossy().into_owned();
    let old = std::os::unix::net::UnixListener::bind(&path).unwrap();
    assert_eq!(
        Listener::bind_fixed(&path, &Access::owner_only())
            .err()
            .map(|e| e.kind()),
        Some(io::ErrorKind::AddrInUse)
    );
    assert!(
        std::os::unix::net::UnixStream::connect(&path).is_ok(),
        "the old owner was displaced"
    );
    drop(old);
    assert!(Listener::bind_fixed(&path, &Access::owner_only()).is_ok());
}

/// The public probe says what a bind would see: a listener answers, a socket nobody listens on and a missing one do not.
#[cfg(unix)]
#[test]
fn the_public_probe_sees_a_listener_and_not_a_dead_socket() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock");
    assert!(
        !endpoint::endpoint_answers(&path),
        "a missing socket answered"
    );
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    assert!(
        endpoint::endpoint_answers(&path),
        "a listener did not answer"
    );
    drop(listener);
    assert!(!endpoint::endpoint_answers(&path), "a dead socket answered");
}

/// The endpoint's folder must be ours and closed to group and others, or no lock is taken and nothing is bound.
#[cfg(unix)]
#[test]
fn a_folder_others_can_write_to_refuses_the_bind() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock").to_string_lossy().into_owned();
    for mode in [0o777, 0o770, 0o707] {
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(
            Listener::bind_fixed(&path, &Access::owner_only())
                .err()
                .map(|e| e.kind()),
            Some(io::ErrorKind::PermissionDenied),
            "{mode:o}"
        );
        assert!(!std::path::Path::new(&format!("{path}.lock")).exists());
    }
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Listener::bind_fixed(&path, &Access::owner_only()).is_ok());
}

/// The lock holders of the tests below run in a CHILD process (a lock held by this process proves nothing: `flock` conflicts per
/// open file, so only another process shows what a real second service sees). Each child is this test binary started again on one
/// of the two `child_*` tests, told what to do by the environment; run by themselves they do nothing.
#[cfg(unix)]
mod child {
    use std::io::{BufRead, BufReader, Read};
    use std::path::Path;
    use std::process::{Child, Stdio};

    const HOLD: &str = "PADDOCK_TEST_HOLD_LOCK";
    const TRY: &str = "PADDOCK_TEST_TRY_LOCK";

    fn start(test: &str, var: &str, lock: &Path) -> Child {
        paddock_proc::command(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env(var, lock)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// The line the child prints once it did what it was asked (empty if it ended without).
    fn first_line(child: &mut Child) -> String {
        let out = child.stdout.take().unwrap();
        let mut r = BufReader::new(out);
        let mut line = String::new();
        loop {
            line.clear();
            if r.read_line(&mut line).unwrap() == 0 {
                return String::new();
            }
            if let Some(v) = line.trim().strip_prefix("CHILD ") {
                return v.to_string();
            }
        }
    }

    /// A child that holds the lock at `lock` until the guard drops.
    pub struct Holder(Child);

    pub fn hold(lock: &Path) -> Holder {
        let mut c = start("basics::child::child_holds_lock", HOLD, lock);
        assert_eq!(
            first_line(&mut c),
            "HOLDING",
            "the child could not take the lock"
        );
        Holder(c)
    }

    impl Drop for Holder {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.wait();
        }
    }

    /// What a child that tries to take the lock at `lock` finds: `HELD` or `ACQUIRED`.
    pub fn try_claim(lock: &Path) -> String {
        let mut c = start("basics::child::child_tries_lock", TRY, lock);
        let line = first_line(&mut c);
        let _ = c.wait();
        line
    }

    #[test]
    fn child_holds_lock() {
        let Some(path) = std::env::var_os(HOLD) else {
            return;
        };
        let paddock_proc::Claim::Acquired(held) =
            paddock_proc::InstanceLock::claim_private(Path::new(&path)).unwrap()
        else {
            return;
        };
        println!("CHILD HOLDING");
        let _ = std::io::stdin().read(&mut [0u8; 1]);
        drop(held);
    }

    #[test]
    fn child_tries_lock() {
        let Some(path) = std::env::var_os(TRY) else {
            return;
        };
        match paddock_proc::InstanceLock::claim_private(Path::new(&path)).unwrap() {
            paddock_proc::Claim::Held => println!("CHILD HELD"),
            _ => println!("CHILD ACQUIRED"),
        }
    }
}

/// A lock held by another process and no listener at all: the bind is refused as "in use". Alone this fails when the socket lock,
/// the handling of a held lock or the lock itself is removed, which the connect probe would otherwise hide.
#[cfg(unix)]
#[test]
fn a_held_socket_lock_refuses_a_bind_although_nobody_listens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock").to_string_lossy().into_owned();
    let holder = child::hold(&dir.path().join("s.sock.lock"));
    assert_eq!(
        Listener::bind_fixed(&path, &Access::owner_only())
            .err()
            .map(|e| e.kind()),
        Some(io::ErrorKind::AddrInUse)
    );
    assert!(
        !std::path::Path::new(&path).exists(),
        "a refused bind left a socket"
    );
    drop(holder);
    assert!(Listener::bind_fixed(&path, &Access::owner_only()).is_ok());
}

/// The listener keeps the lock for its whole life: another process cannot take it while the listener exists, and can when it is gone.
#[cfg(unix)]
#[test]
fn a_listener_holds_its_lock_for_its_life() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock").to_string_lossy().into_owned();
    let lock = dir.path().join("s.sock.lock");
    let l = Listener::bind_fixed(&path, &Access::owner_only()).unwrap();
    assert_eq!(child::try_claim(&lock), "HELD");
    drop(l);
    assert_eq!(child::try_claim(&lock), "ACQUIRED");
}

/// A system endpoint binds under the lock its service took in its own data folder, not one beside the socket: the lock file is in a
/// folder the runtime folder's removal cannot touch. (Removing the runtime folder here only shows where the lock lives; it is
/// not a claim that the live socket survives that on a real host: that is the unit's `RuntimeDirectoryPreserve=yes`.)
#[cfg(unix)]
#[test]
fn a_system_endpoints_lock_lives_in_the_data_folder_and_survives_the_runtime_folder() {
    let (data, run) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let lock = data.path().join("helper.lock");
    let owner = endpoint::claim_owner(&lock).unwrap();
    let sock = run
        .path()
        .join("helper.sock")
        .to_string_lossy()
        .into_owned();
    let l = Listener::bind_system(&sock, &Access::system_for_all_users(), owner).unwrap();
    assert!(
        !std::path::Path::new(&format!("{sock}.lock")).exists(),
        "a lock was put beside the socket"
    );
    std::fs::remove_dir_all(run.path()).unwrap();
    assert_eq!(child::try_claim(&lock), "HELD");
    drop(l);
    assert_eq!(child::try_claim(&lock), "ACQUIRED");
}

/// The owner lock held by another process is `OwnerError::Held`, and only that: not the probe, not a folder or file guard.
#[cfg(unix)]
#[test]
fn a_held_owner_lock_is_refused_as_held_by_claim_owner() {
    let data = tempfile::tempdir().unwrap();
    let lock = data.path().join("helper.lock");
    let holder = child::hold(&lock);
    let e = endpoint::claim_owner(&lock).expect_err("a held lock was claimed");
    assert!(matches!(e, endpoint::OwnerError::Held { .. }), "{e:?}");
    drop(holder);
    assert!(endpoint::claim_owner(&lock).is_ok());
}

/// A lock file that is a link is refused by the file-link guard of the private claim, and `claim_owner` says so.
#[cfg(unix)]
#[test]
fn a_lock_file_that_is_a_link_is_refused_as_a_guard_not_as_held() {
    let data = tempfile::tempdir().unwrap();
    let target = data.path().join("target");
    std::fs::write(&target, b"").unwrap();
    let lock = data.path().join("helper.lock");
    std::os::unix::fs::symlink(&target, &lock).unwrap();
    let e = endpoint::claim_owner(&lock).expect_err("a linked lock file was claimed");
    assert!(
        matches!(&e, endpoint::OwnerError::Refused(r) if r.guard == paddock_proc::Guard::FileLink),
        "{e:?}"
    );
}

/// Review 3, finding 1: a root service's loose data folder is evidence, so `claim_owner` refuses it and changes NOTHING (it used to
/// tighten the folder first, which made the service's own "is it protected?" check pass on what it exists to catch). The folder
/// keeps its mode and its contents, and no lock file is made.
#[cfg(unix)]
#[test]
fn claim_owner_refuses_a_loose_folder_and_changes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let data = tempfile::tempdir().unwrap();
    let planted = data.path().join("planted");
    std::fs::write(&planted, b"x").unwrap();
    std::fs::set_permissions(data.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let lock = data.path().join("helper.lock");
    let e = endpoint::claim_owner(&lock).expect_err("a loose folder was claimed");
    assert!(
        matches!(&e, endpoint::OwnerError::Refused(r) if r.guard == paddock_proc::Guard::FolderMode),
        "{e:?}"
    );
    let mode = std::fs::metadata(data.path()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o777, "the refused claim changed the folder");
    assert!(
        planted.exists() && !lock.exists(),
        "the refused claim changed the folder's contents"
    );
}

/// Review 3, finding 1: a lock file that is a hard link to another file is refused by its own guard, and the other file's mode is
/// left alone (the claim used to chmod it 0600 through the link).
#[cfg(unix)]
#[test]
fn a_hard_linked_lock_file_is_refused_and_the_other_file_is_left_alone() {
    use std::os::unix::fs::PermissionsExt;
    let data = tempfile::tempdir().unwrap();
    let victim = data.path().join("victim");
    std::fs::write(&victim, b"x").unwrap();
    std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o644)).unwrap();
    let lock = data.path().join("helper.lock");
    std::fs::hard_link(&victim, &lock).unwrap();
    let e = endpoint::claim_owner(&lock).expect_err("a hard-linked lock file was claimed");
    assert!(
        matches!(&e, endpoint::OwnerError::Refused(r) if r.guard == paddock_proc::Guard::FileLinks),
        "{e:?}"
    );
    assert_eq!(
        std::fs::metadata(&victim).unwrap().permissions().mode() & 0o777,
        0o644
    );
}

/// The connect probe alone refuses a system bind when a live owner without a lock answers on the socket (an older version): its own
/// `Untrusted::AlreadyServed`, with the owner lock free and the folder fine, so no other guard can be what refused. The old
/// owner's socket is neither replaced nor unlinked.
#[cfg(unix)]
#[test]
fn a_live_owner_without_a_lock_is_refused_by_the_probe_and_keeps_its_socket() {
    use std::os::unix::fs::MetadataExt;
    let (data, run) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let owner = endpoint::claim_owner(&data.path().join("helper.lock")).unwrap();
    let sock = run.path().join("helper.sock");
    let old = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let inode = std::fs::symlink_metadata(&sock).unwrap().ino();
    let Err(e) = Listener::bind_system(
        &sock.to_string_lossy(),
        &Access::system_for_all_users(),
        owner,
    ) else {
        panic!("a live owner's socket was taken");
    };
    assert!(
        matches!(e, paddock_ipc::Untrusted::AlreadyServed { .. }),
        "{e}"
    );
    assert_eq!(
        std::fs::symlink_metadata(&sock).unwrap().ino(),
        inode,
        "the socket was replaced"
    );
    assert!(
        std::os::unix::net::UnixStream::connect(&sock).is_ok(),
        "the old owner stopped answering"
    );
    drop(old);
}
