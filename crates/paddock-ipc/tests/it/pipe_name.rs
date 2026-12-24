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
        // clock: data — a part of the name, never compared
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

/// The one decision of every client that opens a pipe: "taken" asks again for as long as the client waits, "refused" only for the
/// moment in which a server claims the name, and "not there" is the answer.
#[test]
fn a_client_asks_again_when_the_pipe_is_taken_and_for_a_moment_when_it_is_refused() {
    use paddock_ipc::endpoint::ask_again;
    use std::io::Error;
    use std::time::Duration;
    let (refused, taken, not_there) = (5, 231, 2);
    for (code, waited_ms, again) in [
        (taken, 0, true),
        (taken, 60_000, true),
        (refused, 0, true),
        (refused, 249, true),
        (refused, 250, false),
        (not_there, 0, false),
    ] {
        // clock: data — an input of the pure decision, no time passes
        let waited = Duration::from_millis(waited_ms);
        assert_eq!(
            ask_again(&Error::from_raw_os_error(code), waited),
            again,
            "error {code} after {waited:?}"
        );
    }
    assert!(!ask_again(&Error::other("no OS error"), Duration::ZERO));
}

#[cfg(windows)]
mod windows {
    use super::guard::{checked, fresh_name};
    use paddock_ipc::endpoint::{Access, Listener, PipeName, Stream};
    use paddock_testkit::HANG_GUARD;
    use std::io::{Read, Write};
    use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PIPE_BUSY, GENERIC_READ,
        GENERIC_WRITE, GetLastError, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, GetKernelObjectSecurity,
        GetSecurityDescriptorLength, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        SECURITY_ATTRIBUTES, SetKernelObjectSecurity,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
        SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Pipes::{
        CreateNamedPipeW, GetNamedPipeHandleStateW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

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
        raw_create_max(name, first, PIPE_UNLIMITED_INSTANCES)
    }

    /// [`raw_create`] with an instance cap, as Pitcrew's service sets one (`MAX_CONNECTIONS + 1`).
    fn raw_create_max(name: &str, first: bool, max: u32) -> Result<OwnedHandle, u32> {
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
                max,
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

    /// A client that asks without a pause while the name is claimed must never get in: what it would get is the anchor, which cuts it
    /// off. Red before 2026-12-23 (run 11782: both ending tests of Pitcrew's service, on every round).
    #[test]
    fn t1_no_client_opens_the_pipe_while_its_name_is_claimed() {
        for round in 0..200 {
            let name = fresh_name("t1w");
            let claimed = std::sync::atomic::AtomicBool::new(false);
            let asking = std::sync::Barrier::new(2);
            std::thread::scope(|s| {
                let client = s.spawn(|| {
                    asking.wait();
                    let mut answers = Vec::new();
                    while !claimed.load(std::sync::atomic::Ordering::SeqCst) {
                        let answer = open_client(&name).err();
                        if answers.last() != Some(&answer) {
                            answers.push(answer);
                        }
                    }
                    answers
                });
                asking.wait();
                let pipe = PipeName::claim(&name, &Access::owner_only());
                claimed.store(true, std::sync::atomic::Ordering::SeqCst);
                let answers = client.join().expect("the client's thread");
                pipe.expect("claim");
                assert!(
                    answers.iter().all(Option::is_some),
                    "round {round}: a client opened the anchor; its answers: {answers:?}"
                );
            });
        }
    }

    /// The real client that starts while the name is claimed gets a connection that is served, on every round: it asks again when it is
    /// refused in that moment, and it never gets a connection that is cut off.
    #[test]
    fn t1_the_real_client_that_starts_during_the_claim_is_served() {
        for round in 0..200 {
            let name = fresh_name("t1r");
            let asking = std::sync::Barrier::new(2);
            std::thread::scope(|s| {
                let client = s.spawn(|| {
                    asking.wait();
                    let started = std::time::Instant::now();
                    loop {
                        match Stream::connect(&name, HANG_GUARD) {
                            // The name does not exist yet: the caller's own "not running".
                            Err(e)
                                if os_error(&e) == Some(NOT_FOUND)
                                    && started.elapsed() < HANG_GUARD => {}
                            Err(e) => return Err(e),
                            // Handed back open: a client that closed before the accept would be T5's case (error 232, run 11794).
                            Ok(mut stream) => return stream.write_all(&[0x42]).map(|()| stream),
                        }
                    }
                });
                asking.wait();
                let mut listener =
                    Listener::bind_fixed(&name, &Access::owner_only()).expect("bind");
                let served = listener.accept(HANG_GUARD).and_then(|(mut stream, _)| {
                    let mut b = [0u8; 1];
                    stream.read(&mut b).map(|n| (n, b[0]))
                });
                let asked = client.join().expect("the client's thread");
                assert!(asked.is_ok(), "round {round}: {:?}", asked.err());
                assert_eq!(served.expect("accept"), (1, 0x42), "round {round}");
            });
        }
    }

    /// The security descriptor (owner, group, access list) of the pipe behind `h`, as Windows returns it.
    fn descriptor(h: &OwnedHandle) -> Result<Vec<u8>, u32> {
        const WHAT: u32 =
            OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let mut bytes = vec![0u8; 4096];
        let mut len = 0u32;
        // SAFETY: a valid handle and a buffer of the length given.
        let ok = unsafe {
            GetKernelObjectSecurity(
                h.as_raw_handle(),
                WHAT,
                bytes.as_mut_ptr().cast(),
                4096,
                &mut len,
            )
        };
        if ok == 0 {
            // SAFETY: reads this thread's last-error value.
            return Err(unsafe { GetLastError() });
        }
        // `len` is only set when the buffer is too small (0 on success, run 11791): the descriptor says its own length.
        // SAFETY: Windows filled the buffer with a valid descriptor.
        let len = unsafe { GetSecurityDescriptorLength(bytes.as_mut_ptr().cast()) } as usize;
        // More than the header of 20 bytes: an owner, a group and a list were read.
        assert!(
            len > 20 && len <= bytes.len(),
            "a descriptor of {len} bytes"
        );
        bytes.truncate(len);
        Ok(bytes)
    }

    /// A descriptor in Windows' own form, freed with this value.
    struct Parsed(PSECURITY_DESCRIPTOR);

    impl Parsed {
        fn new(sddl: &str) -> Parsed {
            let text: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
            let mut sd: PSECURITY_DESCRIPTOR = null_mut();
            // SAFETY: a NUL-terminated text that outlives the call.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    text.as_ptr(),
                    SDDL_REVISION_1,
                    &mut sd,
                    null_mut(),
                )
            };
            assert_ne!(ok, 0, "{sddl} is not a descriptor");
            Parsed(sd)
        }
    }

    impl Drop for Parsed {
        fn drop(&mut self) {
            // SAFETY: allocated by the conversion in `new`.
            unsafe {
                LocalFree(self.0);
            }
        }
    }

    /// The descriptor of a pipe that is created with `sddl` at once, as `claim` did until 2026-12-23.
    fn created_at_once(sddl: &str) -> Result<Vec<u8>, u32> {
        let w = wide(&fresh_name("t6h"));
        let parsed = Parsed::new(sddl);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: parsed.0,
            bInheritHandle: 0,
        };
        // SAFETY: a NUL-terminated name and valid attributes for the duration of the call.
        let h = unsafe {
            CreateNamedPipeW(
                w.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                4096,
                4096,
                0,
                &attributes,
            )
        };
        if h == INVALID_HANDLE_VALUE {
            // SAFETY: reads this thread's last-error value.
            return Err(unsafe { GetLastError() });
        }
        // SAFETY: a fresh, valid handle nobody else owns.
        descriptor(&unsafe { OwnedHandle::from_raw_handle(h) })
    }

    /// T6: after `claim` the pipe has the descriptor it would have if it were created with it, byte for byte, owner included. An
    /// account that may not set the owner (SYSTEM's lists, on a runner that is not SYSTEM) gets the same error both ways.
    #[test]
    fn t6_the_claimed_pipe_has_the_descriptor_it_was_given_byte_for_byte() {
        let lists = [
            Access::owner_only().sddl,
            Access::service_for_interactive_users().sddl,
            Access::system_for_all_users().sddl,
            Access::service_for_interactive_users()
                .sddl
                .replace("O:SY", ""),
            Access::service_for_interactive_users()
                .sddl
                .replace("O:SY", "O:BA"),
        ];
        let mut read = Vec::new();
        for sddl in lists {
            let at_once = created_at_once(&sddl);
            let access = Access { mode: 0o600, sddl };
            let claimed = PipeName::claim(&fresh_name("t6c"), &access)
                .and_then(|pipe| Ok(descriptor(&pipe.next()?)))
                .unwrap_or_else(|e| Err(os_error(&e).expect("an OS error")));
            assert_eq!(claimed, at_once, "{}", access.sddl);
            println!("{}: {:?}", access.sddl, claimed.as_ref().map(Vec::len));
            read.push(claimed.is_ok());
        }
        assert!(read[0] && read[3], "nothing was compared: {read:?}");
    }

    /// T6's control: the comparison sees two lists that differ, in an entry and in one right.
    #[test]
    fn t6_control_two_different_lists_compare_unequal() {
        let owner = created_at_once("D:P(A;;GA;;;OW)").expect("the owner's list");
        let read_only = created_at_once("D:P(A;;GR;;;OW)").expect("a list with one right less");
        let two = created_at_once("D:P(A;;GA;;;OW)(A;;GA;;;SY)").expect("a list of two entries");
        println!("{} {} {}", owner.len(), read_only.len(), two.len());
        assert_ne!(owner, read_only);
        assert_ne!(owner, two);
    }

    /// Only the anchor may change the access list: an instance that serves a client may not.
    #[test]
    fn t6_an_instance_of_a_client_cannot_change_the_access_list() {
        let pipe = PipeName::claim(&fresh_name("t6w"), &Access::owner_only()).expect("claim");
        let instance = pipe.next().expect("next");
        let before = descriptor(&instance);
        assert!(before.is_ok(), "{before:?}");
        let everyone = Parsed::new("D:P(A;;GA;;;WD)");
        // SAFETY: a valid handle and a valid descriptor for the duration of the call.
        let ok = unsafe {
            SetKernelObjectSecurity(
                instance.as_raw_handle(),
                DACL_SECURITY_INFORMATION,
                everyone.0,
            )
        };
        // SAFETY: reads this thread's last-error value.
        assert_eq!((ok, unsafe { GetLastError() }), (0, DENIED));
        assert_eq!(descriptor(&instance), before);
    }

    /// A list that cannot be set is an error of the claim, and the name is free again: no pipe is left that lets nobody in.
    #[test]
    fn t6_a_list_that_cannot_be_set_frees_the_name() {
        let name = fresh_name("t6f");
        let access = Access {
            mode: 0o600,
            sddl: "D:P(A;;GA;;;no such account)".into(),
        };
        assert!(PipeName::claim(&name, &access).is_err());
        raw_create(&name, true).expect("the name is free");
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

    /// A server handle held by an overlapped write that has not finished, as tokio's `NamedPipeServer` holds it (mio does not
    /// cancel a pending write on drop, so the write keeps the handle). Dropping this cancels the write and waits for it, so the
    /// buffer and `OVERLAPPED` never outlive the operation.
    struct Holder {
        server: OwnedHandle,
        ov: Box<OVERLAPPED>,
        event: OwnedHandle,
        _buf: Vec<u8>,
    }

    impl Holder {
        /// Starts a write of `len` bytes on `server`; the client never reads, so it must stay pending.
        fn start(server: OwnedHandle, len: usize) -> Holder {
            let buf = vec![0u8; len];
            // SAFETY: no security attributes, no name; the handle is owned below.
            let e = unsafe { CreateEventW(null(), 1, 0, null()) };
            assert!(!e.is_null(), "CreateEventW failed");
            // SAFETY: a fresh, valid handle nobody else owns.
            let event = unsafe { OwnedHandle::from_raw_handle(e) };
            // SAFETY: OVERLAPPED is plain data; all-zero is its documented initial state.
            let mut ov: Box<OVERLAPPED> = Box::new(unsafe { std::mem::zeroed() });
            ov.hEvent = event.as_raw_handle();
            let len32 = u32::try_from(len).expect("a write below 4 GiB");
            // SAFETY: `buf`, `ov` and `server` are kept in the returned value, which waits for the write before they go.
            let ok = unsafe {
                WriteFile(
                    server.as_raw_handle(),
                    buf.as_ptr(),
                    len32,
                    null_mut(),
                    &mut *ov,
                )
            };
            // SAFETY: reads this thread's last-error value.
            let err = unsafe { GetLastError() };
            let holder = Holder {
                server,
                ov,
                event,
                _buf: buf,
            };
            assert!(
                ok == 0 && err == ERROR_IO_PENDING,
                "the write must stay pending (ok {ok}, error {err}): the client does not read"
            );
            holder
        }

        /// Whether the write has finished, asked at once.
        fn done(&self) -> bool {
            self.wait(0)
        }

        /// Waits for the write to finish, [`HANG_GUARD`] at most.
        fn finished(&self) -> bool {
            self.wait(u32::try_from(HANG_GUARD.as_millis()).expect("a wait below 49 days"))
        }

        /// Waits up to `ms` for the write to finish.
        fn wait(&self, ms: u32) -> bool {
            // SAFETY: a valid event handle.
            unsafe { WaitForSingleObject(self.event.as_raw_handle(), ms) == WAIT_OBJECT_0 }
        }
    }

    impl Drop for Holder {
        fn drop(&mut self) {
            // SAFETY: cancels only this operation, then waits until it is over; `ov` and the buffer are still alive.
            unsafe {
                CancelIoEx(self.server.as_raw_handle(), &*self.ov);
                let mut n = 0u32;
                GetOverlappedResult(self.server.as_raw_handle(), &*self.ov, &mut n, 1);
            }
        }
    }

    /// Opens a client, makes one instance with `next`, starts a never-finishing write on it, and returns the holder, the
    /// client (kept open) and a second instance whose count shows how many instances there are.
    fn pending_write_setup(tag: &str) -> (PipeName, Holder, OwnedHandle, OwnedHandle) {
        let name = fresh_name(tag);
        let pipe = PipeName::claim(&name, &Access::owner_only()).expect("claim");
        let server = pipe.next().expect("next");
        let client = open_client(&name).expect("client");
        let probe = pipe.next().expect("probe instance");
        let holder = Holder::start(server, 4 * 1024 * 1024);
        assert!(!holder.done(), "the write must be pending");
        (pipe, holder, client, probe)
    }

    /// T4 (fact 2, at the OS): a write that cannot finish keeps the server handle, and the instance, while the client keeps its
    /// own handle and does not read. Disconnect fails that write at once, so the holder lets the handle go and the instance is
    /// gone. Anchor + probe are what is left.
    #[test]
    fn t4_disconnect_finishes_a_pending_write_and_frees_the_instance() {
        let (_pipe, holder, _client, probe) = pending_write_setup("t4");
        assert_eq!(
            instances(&probe),
            3,
            "anchor, the held server end and the probe"
        );
        PipeName::disconnect(holder.server.as_handle()).expect("disconnect");
        assert!(
            holder.finished(),
            "disconnect must finish the pending write"
        );
        drop(holder);
        assert_eq!(instances(&probe), 2);
    }

    /// T4's positive control: with no disconnect the write is still pending and the held handle keeps the instance: the count
    /// stays 3 and the write has not finished. (The write is cancelled when the holder drops.)
    #[test]
    fn t4_control_without_the_disconnect_the_pending_write_keeps_the_instance() {
        let (_pipe, holder, _client, probe) = pending_write_setup("t4c");
        assert!(!holder.done());
        assert_eq!(instances(&probe), 3);
    }

    /// I26 (ratchet, Windows `busy`): what stopped the 33rd client. 33 instances with a cap of 33 (32 connected, one
    /// listening, as Pitcrew's `MAX_CONNECTIONS + 1`), then a 34th create: 231 from the cap alone. Dropping the 32 connected
    /// server ends while their clients keep their handles frees the count: a create succeeds again. So the stop came from the
    /// cap with live server ends, and kept client handles do not hold the count.
    #[test]
    fn i26_the_cap_alone_gives_231_and_kept_client_handles_do_not_hold_the_count() {
        let name = fresh_name("i26");
        let mut servers = Vec::new();
        let mut clients = Vec::new();
        for i in 0..33 {
            servers.push(raw_create_max(&name, i == 0, 33).expect("an instance within the cap"));
            if i < 32 {
                clients.push(open_client(&name).expect("a client of the new instance"));
            }
        }
        assert_eq!(
            raw_create_max(&name, false, 33).err(),
            Some(BUSY),
            "the 34th instance must fail with 231 from the cap alone"
        );
        let listening = servers.pop().expect("the listening instance");
        drop(servers);
        let _again = raw_create_max(&name, false, 33)
            .expect("with the 32 server ends gone the cap has room, whatever the clients hold");
        drop(listening);
        drop(clients);
    }

    /// T5 (fact 7, on today's `Listener`): a client that opens and closes before `accept` must not stop the listener from
    /// serving the next client.
    /// Red before WP-4 (CI trial run 9595: every accept answered 232, the second client got 231); green with the anchor.
    #[test]
    fn t5_a_client_that_opened_and_closed_before_accept_does_not_stop_the_next_client() {
        let mut listener = Listener::bind().expect("bind");
        let name = checked(listener.name());
        drop(open_client(&name).expect("the first client opens"));
        // The second client stays connected until the test has read its byte: a client that closed at once would be
        // the very case under test (a client gone before the wait), not a second client.
        let (done, wait_done) = std::sync::mpsc::channel::<()>();
        let second = {
            let name = name.clone();
            std::thread::spawn(move || {
                let mut s = Stream::connect(&name, HANG_GUARD)?;
                s.write_all(&[0x42])?;
                // Ends at the test's signal or when the test drops the sender (a failed assertion); the bound is a hang guard.
                let _ = wait_done.recv_timeout(HANG_GUARD);
                Ok::<(), std::io::Error>(())
            })
        };
        let mut log = Vec::new();
        let mut kinds = Vec::new();
        let mut served = false;
        // A dead instance answers at once every time, so six answers show it; a live one waits for the client.
        for _ in 0..6 {
            match listener.accept(HANG_GUARD) {
                Ok((mut stream, _)) => {
                    let mut b = [0u8; 1];
                    match stream.read(&mut b) {
                        Ok(1) if b[0] == 0x42 => {
                            served = true;
                            let _ = done.send(());
                            break;
                        }
                        other => log.push(format!("accepted a stream that read {other:?}")),
                    }
                }
                Err(e) => {
                    kinds.push(e.kind());
                    log.push(format!("accept: {e} ({:?})", e.raw_os_error()));
                }
            }
        }
        drop(done);
        // The name goes with it, so a client that was never served ends too.
        drop(listener);
        let client = second.join().expect("the second client's thread");
        assert!(
            served,
            "the second client was never served; second client: {client:?}; accepts: {log:?}"
        );
        // Dyno's helper goes on at once after this kind, so a client that left must have no other.
        assert!(
            kinds.iter().all(|k| *k == std::io::ErrorKind::BrokenPipe),
            "{kinds:?}"
        );
    }
}
