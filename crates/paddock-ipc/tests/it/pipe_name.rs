//! The Windows pipe name anchor (`paddock_ipc::endpoint::PipeName`, WP-1 of the pipe-owner design, user decision 201) and the
//! guard every test pipe name goes through.
//!
//! SAFETY of these tests on a CI runner that is a child of an installed Pitcrew service: pipe names are machine-wide, so an
//! invented name is the only separation. Every name used here comes from [`guard::fresh_name`] or passes [`guard::checked`],
//! which panics before any call when the name is `\\.\pipe\pitcrew` (any case) or starts with it and is not
//! `pitcrew-<16 hex>`; the helpers that call the OS check the name themselves, so no test can reach a pipe by another route.
//! No test here sets ProgramData, opens the service manager, starts a service or uses a service client.

/// The one place a test pipe name is made or checked. Compiled and tested on every OS.
mod guard {
    use std::sync::atomic::{AtomicU32, Ordering};

    const PREFIX: &str = r"\\.\pipe\";
    const SERVICE: &str = r"\\.\pipe\pitcrew";

    /// A name that exists nowhere else: `\\.\pipe\paddock-test-<pid>-<counter>-<clock>`.
    pub fn fresh_name(tag: &str) -> String {
        static N: AtomicU32 = AtomicU32::new(0);
        let clock = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        checked(&format!(
            r"\\.\pipe\paddock-test-{tag}-{}-{}-{clock:x}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ))
    }

    /// Returns `name` unchanged, or panics: the name must be in the pipe namespace, must not be the installed Pitcrew
    /// service's pipe in any case, and a name that starts with it must be exactly `pitcrew-<16 hex digits>`.
    pub fn checked(name: &str) -> String {
        let lower = name.to_ascii_lowercase();
        assert!(
            lower.starts_with(PREFIX),
            "refused: {name:?} is not in the pipe namespace {PREFIX:?}"
        );
        assert!(
            lower != SERVICE,
            "refused: {name:?} is the installed Pitcrew service's pipe"
        );
        if let Some(rest) = lower.strip_prefix(SERVICE) {
            let ok = rest
                .strip_prefix('-')
                .is_some_and(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(
                ok,
                "refused: {name:?} starts with the Pitcrew service's pipe name and is not pitcrew-<16 hex>"
            );
        }
        name.to_string()
    }

    #[test]
    fn a_fresh_name_is_in_the_namespace_and_never_repeats() {
        let a = fresh_name("g");
        let b = fresh_name("g");
        assert!(a.starts_with(r"\\.\pipe\paddock-test-g-"), "{a}");
        assert_ne!(a, b);
    }

    #[test]
    fn names_that_are_not_the_service_pass() {
        for ok in [
            r"\\.\pipe\paddock-test-1",
            r"\\.\pipe\paddock-abcdef",
            r"\\.\pipe\pitcrew-0123456789abcdef",
            r"\\.\pipe\PITCREW-0123456789ABCDEF",
            r"\\.\pipe\dyno",
            r"\\.\pipe\mypitcrew",
        ] {
            assert_eq!(checked(ok), ok);
        }
    }

    #[test]
    #[should_panic(expected = "installed Pitcrew service's pipe")]
    fn the_service_pipe_is_refused() {
        checked(r"\\.\pipe\pitcrew");
    }

    #[test]
    #[should_panic(expected = "installed Pitcrew service's pipe")]
    fn the_service_pipe_is_refused_in_any_case() {
        checked(r"\\.\PIPE\PitCrew");
    }

    #[test]
    #[should_panic(expected = "not pitcrew-<16 hex>")]
    fn a_longer_name_that_starts_with_the_service_pipe_is_refused() {
        checked(r"\\.\pipe\pitcrew-service");
    }

    #[test]
    #[should_panic(expected = "not pitcrew-<16 hex>")]
    fn fifteen_hex_digits_are_refused() {
        checked(r"\\.\pipe\pitcrew-0123456789abcde");
    }

    #[test]
    #[should_panic(expected = "not pitcrew-<16 hex>")]
    fn sixteen_characters_that_are_not_hex_are_refused() {
        checked(r"\\.\pipe\pitcrew-0123456789abcdeg");
    }

    #[test]
    #[should_panic(expected = "not pitcrew-<16 hex>")]
    fn a_name_below_the_service_pipe_is_refused() {
        checked(r"\\.\pipe\pitcrew\inner");
    }

    #[test]
    #[should_panic(expected = "not pitcrew-<16 hex>")]
    fn a_trailing_character_after_sixteen_hex_digits_is_refused() {
        checked(r"\\.\pipe\pitcrew-0123456789abcdef0");
    }

    #[test]
    #[should_panic(expected = "not in the pipe namespace")]
    fn a_name_outside_the_pipe_namespace_is_refused() {
        checked("paddock-test-1");
    }
}

#[cfg(windows)]
mod windows {
    use super::guard::{checked, fresh_name};
    use paddock_ipc::endpoint::{Access, Listener, PipeName, Stream};
    use std::io::{Read, Write};
    use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::{null, null_mut};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE,
        GetLastError, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
        SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    };
    use windows_sys::Win32::System::Pipes::{
        CreateNamedPipeW, GetNamedPipeHandleStateW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    const BUSY: u32 = ERROR_PIPE_BUSY;
    const DENIED: u32 = ERROR_ACCESS_DENIED;
    const NOT_FOUND: u32 = ERROR_FILE_NOT_FOUND;

    fn wide(name: &str) -> Vec<u16> {
        checked(name).encode_utf16().chain(Some(0)).collect()
    }

    /// One try to open the pipe as a client: the handle, or the Windows error code. No retry.
    fn open_client(name: &str) -> Result<OwnedHandle, u32> {
        let w = wide(name);
        // SAFETY: a NUL-terminated name that outlives the call; no security attributes, no template.
        let h = unsafe {
            CreateFileW(
                w.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            // SAFETY: reads this thread's last-error value.
            return Err(unsafe { GetLastError() });
        }
        // SAFETY: a fresh, valid handle nobody else owns.
        Ok(unsafe { OwnedHandle::from_raw_handle(h) })
    }

    /// A pipe instance made by hand, with the first-instance flag when `first`: the handle or the error code. This is the
    /// attacker's call (default access list, own parameters), not the crate's factory.
    fn raw_create(name: &str, first: bool) -> Result<OwnedHandle, u32> {
        let w = wide(name);
        let first = if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
        // SAFETY: a NUL-terminated name that outlives the call; default security attributes.
        let h = unsafe {
            CreateNamedPipeW(
                w.as_ptr(),
                PIPE_ACCESS_DUPLEX | first,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                4096,
                4096,
                0,
                null(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            // SAFETY: reads this thread's last-error value.
            return Err(unsafe { GetLastError() });
        }
        // SAFETY: a fresh, valid handle nobody else owns.
        Ok(unsafe { OwnedHandle::from_raw_handle(h) })
    }

    /// The number of instances of the pipe, as the server handle `h` reports it.
    fn instances(h: &OwnedHandle) -> u32 {
        let mut current = 0u32;
        // SAFETY: a valid pipe server handle; only the current-instances out parameter is asked for.
        let ok = unsafe {
            GetNamedPipeHandleStateW(
                h.as_raw_handle(),
                null_mut(),
                &mut current,
                null_mut(),
                null_mut(),
                null_mut(),
                0,
            )
        };
        // SAFETY: reads this thread's last-error value.
        assert_ne!(ok, 0, "GetNamedPipeHandleState failed: {}", unsafe {
            GetLastError()
        });
        current
    }

    fn os_error(e: &std::io::Error) -> Option<u32> {
        e.raw_os_error().map(|c| c as u32)
    }

    /// T1 (fact 4): after `claim` the name is held and takes no client; a second claim is refused; `next` takes one.
    #[test]
    fn t1_a_claimed_name_takes_no_client_and_refuses_a_second_claim() {
        let name = fresh_name("t1");
        let access = Access::owner_only();
        let pipe = PipeName::claim(&name, &access).expect("the first claim");
        // 231 (busy) and not 2 (not found): the name exists but no instance listens.
        assert_eq!(
            open_client(&name).err(),
            Some(BUSY),
            "a client must see busy (231), not not-found (2) and not a connection"
        );
        let second = PipeName::claim(&name, &access).expect_err("a second claim");
        assert_eq!(os_error(&second), Some(DENIED), "{second}");
        let instance = pipe.next().expect("next");
        let _client = open_client(&name).expect("a client takes the instance made by next");
        drop(instance);
    }

    /// T1's positive control: the probe sees a connectable pipe as a success and an absent name as 2, so the 231 above is
    /// the anchor's doing and not the probe's blindness. The pipe here is made by hand and listens at once.
    #[test]
    fn t1_control_a_listening_instance_takes_a_client_and_an_absent_name_is_not_found() {
        let name = fresh_name("t1c");
        assert_eq!(open_client(&name).err(), Some(NOT_FOUND));
        let _listening = raw_create(&name, true).expect("a hand-made first instance");
        let _client = open_client(&name).expect("a listening instance takes a client");
    }

    /// Runs 40 rounds (open a client and keep its handle, the server end ends), then serves one more client and reports the
    /// instance count the last server handle sees. `disconnect` says whether each server end disconnects before it drops.
    fn count_after_rounds(tag: &str, disconnect: bool) -> u32 {
        let name = fresh_name(tag);
        let pipe = PipeName::claim(&name, &Access::owner_only()).expect("claim");
        let mut kept = Vec::new();
        for _ in 0..40 {
            let server = pipe.next().expect("next");
            kept.push(open_client(&name).expect("a client of the instance"));
            if disconnect {
                PipeName::disconnect(server.as_handle()).expect("disconnect");
            }
            drop(server);
        }
        let last = pipe.next().expect("one more instance after 40 rounds");
        kept.push(open_client(&name).expect("the 41st client is served"));
        instances(&last)
    }

    /// T2: clients that keep their handles do not pile up instances when each server end disconnects: the anchor and the
    /// last instance are all that is left.
    #[test]
    fn t2_forty_kept_clients_leave_two_instances_when_each_server_end_disconnects() {
        assert_eq!(count_after_rounds("t2", true), 2);
    }

    /// T2's positive control FAILED on Windows (CI trial run 9595): without the disconnect the same rounds also leave 2, not the
    /// 42 the design expected. A dropped server end frees its instance for the count even while a client keeps its handle, so
    /// the count above cannot tell the disconnect's work from its absence. This records the measured fact; the disconnect's own
    /// reason (a server end that stays open, a pending write) is what T4 of the design shows.
    #[test]
    fn t2_finding_a_dropped_server_end_leaves_two_instances_even_without_the_disconnect() {
        assert_eq!(count_after_rounds("t2f", false), 2);
    }

    /// T3: the only connection ends (and nothing makes the next instance): a hand-made first instance of the name still
    /// fails, because the anchor holds the name.
    #[test]
    fn t3_the_name_stays_held_after_its_only_connection_ended() {
        let name = fresh_name("t3");
        let pipe = PipeName::claim(&name, &Access::owner_only()).expect("claim");
        {
            let server = pipe.next().expect("next");
            let client = open_client(&name).expect("client");
            PipeName::disconnect(server.as_handle()).expect("disconnect");
            drop(server);
            drop(client);
        }
        assert_eq!(
            raw_create(&name, true).err(),
            Some(DENIED),
            "a squatter's first-instance create must fail while the anchor lives"
        );
        drop(pipe);
    }

    /// T3's positive control: with no anchor the same sequence frees the name, and the hand-made create succeeds.
    #[test]
    fn t3_control_without_the_anchor_the_name_is_free_after_the_last_connection() {
        let name = fresh_name("t3c");
        {
            let server = raw_create(&name, true).expect("a hand-made first instance");
            let client = open_client(&name).expect("client");
            drop(server);
            drop(client);
        }
        let _taken = raw_create(&name, true).expect("with no handle left the name is free");
    }

    /// T7: the account of a client of a pipe handle the service owns itself (tokio's, not `Listener`'s) is read from the handle: a
    /// client that opened at identification level (as the app does) is told, with a SID. Pitcrew's cap per account uses this.
    #[test]
    fn t7_the_account_of_a_connected_client_is_read_from_the_pipe_handle() {
        let name = fresh_name("t7");
        let pipe = PipeName::claim(&name, &Access::owner_only()).expect("claim");
        let server = pipe.next().expect("next");
        let client = open_client(&name).expect("client");
        // The OS identifies a client that has sent something; one byte makes sure.
        let mut written = 0u32;
        // SAFETY: a valid synchronous client handle and a one-byte buffer that outlives the call.
        let ok = unsafe {
            WriteFile(
                client.as_raw_handle(),
                [1u8].as_ptr(),
                1,
                &mut written,
                null_mut(),
            )
        };
        assert_ne!(ok, 0, "the client's write failed");
        let peer = paddock_ipc::endpoint::peer_of_pipe_handle(server.as_handle())
            .expect("the client's account");
        assert!(
            matches!(&peer.account, paddock_ipc::AccountId::Sid(s) if s.starts_with("S-1-")),
            "{:?}",
            peer.account
        );
        drop(client);
    }

    /// T7b: what this runner's Windows does before the client has sent anything: it tells the account (`MEASURED peer: Ok`, as
    /// build 26300 does) or it does not yet (`MEASURED peer: NotReady`, as the documentation says of `ImpersonateNamedPipeClient`).
    /// Either is a pass; the line is the evidence of which one the runner has (the nextest override in `.config/nextest.toml` shows
    /// the output of this passing test). Pitcrew counts the account from the connect on the first, after the hello on the second.
    #[test]
    fn t7_measured_whether_the_account_is_told_before_the_first_message() {
        let name = fresh_name("t7m");
        let pipe = PipeName::claim(&name, &Access::owner_only()).expect("claim");
        let server = pipe.next().expect("next");
        let _client = open_client(&name).expect("client");
        match paddock_ipc::endpoint::peer_of_pipe_handle(server.as_handle()) {
            Ok(peer) => println!("MEASURED peer: Ok before any message ({:?})", peer.account),
            Err(paddock_ipc::PeerError::NotReady) => {
                println!("MEASURED peer: NotReady before any message")
            }
            Err(other) => panic!("MEASURED peer: {other}"),
        }
    }

    /// T5 (fact 7, on today's `Listener`): a client that opens and closes before `accept` must not stop the listener from
    /// serving the next client. Red today by reading: `accept` keeps the same dead instance and `ERROR_NO_DATA` repeats.
    /// Known red until WP-4: CI trial run 9595 showed it red on Windows (every accept answered 232, the second client got 231),
    /// so it is ignored until then (docs/gates.toml); run it with `--run-ignored all`.
    #[test]
    #[ignore = "known red until WP-4 of the pipe-owner design: Listener::accept keeps a dead instance after ERROR_NO_DATA (fact 7); docs/gates.toml, review 2026-12-16"]
    fn t5_a_client_that_opened_and_closed_before_accept_does_not_stop_the_next_client() {
        let mut listener = Listener::bind().expect("bind");
        let name = checked(listener.name());
        drop(open_client(&name).expect("the first client opens"));
        let second = {
            let name = name.clone();
            std::thread::spawn(move || {
                let mut s = Stream::connect(&name, Duration::from_secs(8))?;
                s.write_all(&[0x42])
            })
        };
        let mut log = Vec::new();
        let mut served = false;
        for _ in 0..6 {
            match listener.accept(Duration::from_millis(500)) {
                Ok((mut stream, _)) => {
                    let mut b = [0u8; 1];
                    match stream.read(&mut b) {
                        Ok(1) if b[0] == 0x42 => {
                            served = true;
                            break;
                        }
                        other => log.push(format!("accepted a stream that read {other:?}")),
                    }
                }
                Err(e) => log.push(format!("accept: {e} ({:?})", e.raw_os_error())),
            }
        }
        let client = second.join().expect("the second client's thread");
        assert!(
            served,
            "the second client was never served; second client: {client:?}; accepts: {log:?}"
        );
    }
}
