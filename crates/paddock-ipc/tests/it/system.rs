//! The system endpoint (ADR 0027 §2): the caller's identity from OS facts, the client's check of the server, the access
//! lists. Nothing here touches the user's machine: sockets live in temporary folders, pipes have random names.

use paddock_ipc::endpoint::{self, Access, Listener, Stream, SystemConnectError};
use paddock_ipc::identity::PeerSource;
use paddock_ipc::{AccountId, Untrusted};
use paddock_testkit::HANG_GUARD;
use std::io::{Read, Write};
use std::time::Duration;

#[test]
fn the_helper_access_list_names_system_as_owner_and_the_old_service_list_does_too() {
    for a in [
        Access::system_for_all_users(),
        Access::service_for_interactive_users(),
    ] {
        assert!(a.sddl.starts_with("O:SYD:P("), "{}", a.sddl);
    }
    let all = Access::system_for_all_users();
    assert_eq!(all.mode, 0o666);
    assert!(all.sddl.contains("(D;;GA;;;NU)") && all.sddl.contains("(A;;0x12019b;;;IU)"));
}

/// A connected pair; the server end has read one byte, so Windows may impersonate.
fn served_pair() -> (Stream, Stream) {
    let (mut server, mut client) = endpoint::pair().unwrap();
    client.write_all(b"x").unwrap();
    server.read_exact(&mut [0u8; 1]).unwrap();
    (server, client)
}

#[cfg(unix)]
#[test]
fn the_peer_facts_come_from_the_kernel_not_from_a_pid() {
    use paddock_ipc::identity::{AdminRule, caller_of};
    // SAFETY: plain getters.
    #[allow(unsafe_code)]
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    let (server, _client) = served_pair();
    let raw = server.raw_peer().unwrap();
    assert_eq!(raw.account, AccountId::Uid(uid));
    // The evidence is the peer's supplementary groups (`SO_PEERGROUPS`; `getgrouplist` on macOS): every group the process has
    // appears in it, and a process with none (`setpriv --clear-groups`) has an empty list, not the primary gid.
    let groups = {
        // SAFETY: a size query, then a buffer of that many ids.
        #[allow(unsafe_code)]
        let n = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
        let mut mine = vec![0 as libc::gid_t; usize::try_from(n).unwrap()];
        // SAFETY: `mine` holds `n` ids.
        #[allow(unsafe_code)]
        let n = unsafe { libc::getgroups(n, mine.as_mut_ptr()) };
        mine.truncate(usize::try_from(n).unwrap());
        mine
    };
    let admin_gid = match &raw.admin {
        paddock_ipc::identity::AdminEvidence::Groups(g) => {
            assert!(
                groups.iter().all(|m| g.contains(m)),
                "{g:?} lacks one of {groups:?}"
            );
            groups.first().copied()
        }
        other => panic!("{other:?}"),
    };
    // The pid is only for the audit line.
    assert_eq!(raw.audit.pid_for_log(), Some(std::process::id()));
    // A member of a configured admin group is an administrator; with no supplementary group there is none to configure.
    match admin_gid {
        Some(g) => assert!(caller_of(&server, &AdminRule::new([g])).unwrap().is_admin()),
        None => assert_eq!(
            caller_of(&server, &AdminRule::new([gid]))
                .unwrap()
                .is_admin(),
            uid == 0
        ),
    }
    assert_eq!(
        caller_of(&server, &AdminRule::default())
            .unwrap()
            .is_admin(),
        uid == 0
    );
}

#[cfg(windows)]
#[test]
fn the_peer_facts_come_from_the_callers_own_token() {
    let (server, _client) = served_pair();
    let raw = server.raw_peer().unwrap();
    assert!(
        matches!(&raw.account, AccountId::Sid(s) if s.starts_with("S-1-")),
        "{:?}",
        raw.account
    );
    let admin = match raw.admin {
        paddock_ipc::identity::AdminEvidence::Token(admin) => {
            matches!(admin, paddock_ipc::identity::TokenAdmin::Admin { .. })
        }
        other => panic!("{other:?}"),
    };
    assert!(raw.audit.program_for_log().is_none());
    // The local VM runs this binary as several accounts and says what each must see (never set in CI): a standard user is
    // no administrator, a full or UAC-filtered administrator token is one (D9), SYSTEM is one.
    if let Ok(expected) = std::env::var("PADDOCK_EXPECT_ADMIN") {
        assert_eq!(admin, expected == "yes", "account {:?}", raw.account);
    }
    if let Ok(sid) = std::env::var("PADDOCK_EXPECT_SID") {
        assert_eq!(raw.account, AccountId::Sid(sid));
    }
}

/// Measured on Windows 11 (build 26300): the OS lets the server impersonate a client that has connected but sent nothing,
/// although the documentation of `ImpersonateNamedPipeClient` says a first read is needed. `PeerError::NotReady` maps the
/// documented error code for systems that behave as documented.
#[cfg(windows)]
#[test]
fn the_caller_is_identified_as_soon_as_it_has_connected() {
    let mut l = Listener::bind().unwrap();
    let name = l.name().to_string();
    let c = std::thread::spawn(move || Stream::connect(&name, HANG_GUARD));
    let (server, _) = l.accept(HANG_GUARD).unwrap();
    let _client = c.join().unwrap().unwrap();
    let raw = server.raw_peer();
    assert!(
        matches!(raw, Ok(_) | Err(paddock_ipc::PeerError::NotReady)),
        "{raw:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_socket_in_a_folder_the_service_does_not_own_is_not_trusted() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: a plain getter.
    #[allow(unsafe_code)]
    let me = unsafe { libc::geteuid() };
    let dir = tempfile::tempdir().unwrap();
    let name = dir
        .path()
        .join("helper.sock")
        .to_string_lossy()
        .into_owned();
    // A folder open to others cannot hold a system socket.
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let e = Listener::bind_system(&name, &Access::system_for_all_users())
        .err()
        .unwrap();
    assert!(matches!(e, Untrusted::FolderWritable { .. }), "{e}");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut listener = Listener::bind_system(&name, &Access::system_for_all_users()).unwrap();
    // The folder is this account's, not root's: a client that expects root refuses before it connects (unless root runs this).
    if me != 0 {
        let e = Stream::connect_system(&name, HANG_GUARD).err().unwrap();
        assert!(
            matches!(e, SystemConnectError::Untrusted(Untrusted::FolderOwner { uid }) if uid == me),
            "{e}"
        );
        assert!(e.to_string().contains("not by the service's account"));
    }
    assert!(
        listener.accept(Duration::from_millis(20)).is_err(),
        "nothing connected"
    );
}

#[cfg(unix)]
#[test]
fn a_system_endpoint_in_a_missing_or_linked_folder_is_refused_with_the_cause() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir
        .path()
        .join("no/such/helper.sock")
        .to_string_lossy()
        .into_owned();
    let e = Listener::bind_system(&missing, &Access::system_for_all_users())
        .err()
        .unwrap();
    assert!(matches!(e, Untrusted::Unreadable { .. }), "{e}");
    // A symlink as the last folder component is not followed.
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let via = link.join("helper.sock").to_string_lossy().into_owned();
    let e = Stream::connect_system(&via, HANG_GUARD).err().unwrap();
    assert!(
        matches!(
            e,
            SystemConnectError::Untrusted(Untrusted::Unreadable { .. })
        ),
        "{e}"
    );
    // A name without a folder part means the current folder, which is checked like any other.
    assert!(Stream::connect_system("helper.sock", HANG_GUARD).is_err());
}

#[cfg(unix)]
#[test]
fn a_client_finding_no_folder_or_no_socket_sees_nothing_listening_not_an_untrusted_server() {
    // Measured in a clean macOS VM: before the helper is installed its socket folder does not exist, and the agent called that
    // an endpoint it did not trust ("Not trusted") instead of "Off". Nothing there is nothing listening.
    let dir = tempfile::tempdir().unwrap();
    let missing = dir
        .path()
        .join("no/such/helper.sock")
        .to_string_lossy()
        .into_owned();
    let e = Stream::connect_system(&missing, HANG_GUARD).err().unwrap();
    assert!(
        matches!(&e, SystemConnectError::Connect(io) if io.kind() == std::io::ErrorKind::NotFound),
        "{e}"
    );
    // A folder that exists and is the client's own is still refused (not root's), whether or not a socket is in it. Root owns
    // its own folders, so under root (the CI containers) the folder is the service's and the answer is "nothing listening".
    // SAFETY: a plain getter.
    #[allow(unsafe_code)]
    let me = unsafe { libc::geteuid() };
    let own = dir.path().join("own.sock").to_string_lossy().into_owned();
    let e = Stream::connect_system(&own, HANG_GUARD).err().unwrap();
    if me != 0 {
        assert!(
            matches!(
                e,
                SystemConnectError::Untrusted(Untrusted::FolderOwner { .. })
            ),
            "{e}"
        );
    } else {
        assert!(
            matches!(&e, SystemConnectError::Connect(io) if io.kind() == std::io::ErrorKind::NotFound),
            "{e}"
        );
    }
}

#[cfg(windows)]
#[test]
fn a_pipe_not_owned_by_system_is_refused_before_anything_is_sent() {
    // The test's own account creates the pipe, so it owns it: the same thing a squatter's pipe looks like.
    let mut squatter = Listener::bind().unwrap();
    let name = squatter.name().to_string();
    let t = std::thread::spawn(move || {
        squatter
            // clock: data — the squatter waits only so its thread ends; the result is discarded
            .accept(Duration::from_secs(2))
            .err()
            .map(|e| e.kind())
    });
    match Stream::connect_system(&name, HANG_GUARD) {
        Err(e) => assert!(
            matches!(&e, SystemConnectError::Untrusted(Untrusted::PipeOwner { owner }) if owner != "S-1-5-18"),
            "{e}"
        ),
        // Run as SYSTEM (the local VM does), the test's own pipe is SYSTEM's and a client rightly trusts it.
        Ok(_) => assert_eq!(
            std::env::var("PADDOCK_EXPECT_SID").as_deref(),
            Ok("S-1-5-18")
        ),
    }
    let _ = t.join();
}

#[cfg(windows)]
#[test]
fn only_system_can_create_a_system_owned_pipe_and_the_first_instance_wins() {
    let name = format!(r"\\.\pipe\paddock-test-{}", std::process::id());
    match Listener::bind_system(&name, &Access::system_for_all_users()) {
        // Not SYSTEM: a user cannot name SYSTEM as owner (ERROR_INVALID_OWNER, 1307).
        Err(e) => assert!(e.to_string().contains("1307"), "{e}"),
        // SYSTEM (the local VM runs this test as LocalSystem): the pipe is owned by SYSTEM, so a client trusts it.
        Ok(mut listener) => {
            let server = std::thread::spawn(move || listener.accept(HANG_GUARD).map(|_| ()));
            let client = Stream::connect_system(&name, HANG_GUARD);
            assert!(client.is_ok(), "{:?}", client.err());
            server.join().unwrap().unwrap();
        }
    }
    // The first instance wins: a second pipe with the same name fails, it never shares.
    let name = format!(r"\\.\pipe\paddock-test-first-{}", std::process::id());
    let _first = Listener::bind_fixed(&name, &Access::owner_only()).unwrap();
    assert!(Listener::bind_system(&name, &Access::owner_only()).is_err());
}

#[test]
fn a_connection_error_reads_as_a_missing_service() {
    let e = SystemConnectError::Connect(std::io::Error::other("refused"));
    assert!(e.to_string().contains("could not be reached") && e.to_string().contains("refused"));
}

#[test]
fn interactive_users_are_never_granted_the_right_to_create_pipe_instances() {
    // `GRGW` would map to GENERIC_WRITE, which includes FILE_APPEND_DATA = FILE_CREATE_PIPE_INSTANCE on a pipe.
    for a in [
        Access::system_for_all_users(),
        Access::service_for_interactive_users(),
    ] {
        assert!(
            !a.sddl.contains("GRGW") && !a.sddl.contains("GW"),
            "{}",
            a.sddl
        );
        assert!(a.sddl.contains("(A;;0x12019b;;;IU)"), "{}", a.sddl);
    }
    // 0x12019b has no FILE_APPEND_DATA (0x4) bit.
    assert_eq!(0x0012_019bu32 & 0x4, 0);
}

/// A second `CreateNamedPipeW` on a running pipe needs `FILE_CREATE_PIPE_INSTANCE`. The rights the interactive users get are
/// granted here to the creating account itself, so this process is in the position of such a user: its attempt must be denied.
#[cfg(windows)]
#[test]
fn a_second_instance_of_a_running_pipe_is_refused_to_an_account_with_only_the_interactive_rights() {
    let name = format!(r"\\.\pipe\paddock-ipc-instance-{}", std::process::id());
    let access = Access {
        mode: 0o600,
        sddl: "D:P(A;;0x12019b;;;OW)".into(),
    };
    let _first = paddock_ipc::endpoint::Listener::bind_fixed(&name, &access).unwrap();
    let second = paddock_ipc::endpoint::Listener::bind_fixed(&name, &access);
    assert_eq!(
        second.err().map(|e| e.kind()),
        Some(std::io::ErrorKind::PermissionDenied)
    );
}

/// ADR 0092 DF-3: the client reads the serving process's account from its token before it sends anything. Here the server is this
/// process, so the accounts match and the connect passes. Owed to the Windows runner or VM (never run on the host).
#[cfg(windows)]
#[test]
fn a_pipe_served_by_our_own_account_passes_the_server_check() {
    let mut l = Listener::bind().unwrap();
    let name = l.name().to_string();
    let c = std::thread::spawn(move || Stream::connect(&name, HANG_GUARD));
    let (_server, _) = l.accept(HANG_GUARD).unwrap();
    let client = c.join().unwrap().unwrap();
    client.check_server_is_me().unwrap();
}

/// The trustees of the allow entries of `sddl` (the form `ConvertSecurityDescriptorToStringSecurityDescriptorW` gives, with the owner
/// first: `O:<sid>D:P(A;;<rights>;;;<trustee>)...`) that are not the owner, SYSTEM or Administrators. Pure, so its positive control runs
/// on every OS. A deny entry gives nothing away and is not counted; a trustee spelled as a SID is compared as written, so `S-1-1-0`
/// (Everyone) is a finding as `WD` is.
fn trustees_beyond_owner_system_and_administrators(sddl: &str) -> Vec<String> {
    let owner = sddl
        .strip_prefix("O:")
        .and_then(|r| r.split(['G', 'D']).next())
        .map(|o| o.trim_end_matches(':').to_string())
        .unwrap_or_default();
    let dacl = sddl.split_once("D:").map_or("", |(_, d)| d);
    let dacl = dacl.split("S:").next().unwrap_or(dacl);
    let mut found = Vec::new();
    for ace in dacl.split('(').skip(1) {
        let ace = ace.split(')').next().unwrap_or("");
        let f: Vec<&str> = ace.split(';').collect();
        let (kind, trustee) = (
            f.first().copied().unwrap_or(""),
            f.get(5).copied().unwrap_or(""),
        );
        let allowed =
            ["OW", "CO", "SY", "BA"].contains(&trustee) || (!owner.is_empty() && trustee == owner);
        if kind.starts_with('A') && !allowed {
            found.push(trustee.to_string());
        }
    }
    found
}

#[test]
fn the_pipe_check_names_everyone_users_interactive_and_authenticated_users_and_passes_the_owner_system_and_administrators()
 {
    // The positive control (ER-33): a wide access list is a finding for each of the four, spelled as an alias or as a SID.
    for wide in [
        "WD",
        "BU",
        "IU",
        "AU",
        "S-1-1-0",
        "S-1-5-32-545",
        "S-1-5-4",
        "S-1-5-11",
    ] {
        let sddl = format!("O:S-1-5-21-1-2-3-1001D:P(A;;GA;;;OW)(A;;GA;;;{wide})");
        assert_eq!(
            trustees_beyond_owner_system_and_administrators(&sddl),
            [wide.to_string()],
            "{sddl}"
        );
    }
    // Good: the owner (as a SID, as OW or CO), SYSTEM and Administrators only; a deny entry for anyone is not a grant.
    let good = "O:S-1-5-21-1-2-3-1001D:P(A;;0x12019b;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;S-1-5-21-1-2-3-1001)(D;;GA;;;WD)";
    assert!(trustees_beyond_owner_system_and_administrators(good).is_empty());
    // An empty list gives nothing away, but a text this reader cannot parse is not a pass: it has no owner to compare with.
    assert_eq!(
        trustees_beyond_owner_system_and_administrators("D:P(A;;GA;;;S-1-5-21-9)"),
        ["S-1-5-21-9"]
    );
}

/// The access list of the pipe that `Listener::bind` really creates, read back from Windows (`GetSecurityInfo` on a handle opened for
/// READ_CONTROL only), as the string form of its security descriptor. ADR 0092 DF-3 stands on this: a pipe only its owner, SYSTEM and
/// Administrators can reach is one no other account can serve or open, so the client's server check never meets another account.
#[cfg(windows)]
#[allow(unsafe_code)]
fn real_security_descriptor_of(pipe: &str) -> String {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
        SE_KERNEL_OBJECT,
    };
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, READ_CONTROL,
    };
    let wide: Vec<u16> = std::ffi::OsStr::new(pipe)
        .encode_wide()
        .chain(Some(0))
        .collect();
    // SAFETY: a NUL-terminated name; READ_CONTROL only, so nothing is read from or written to the pipe; every pointer below is a local
    // that outlives its call, the handle is closed and the two Windows allocations are freed.
    unsafe {
        let h = CreateFileW(
            wide.as_ptr(),
            READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        );
        assert_ne!(
            h,
            INVALID_HANDLE_VALUE,
            "the pipe could not be opened for READ_CONTROL: {}",
            std::io::Error::last_os_error()
        );
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        let rc = GetSecurityInfo(
            h,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            &mut sd,
        );
        CloseHandle(h);
        assert_eq!(rc, 0, "GetSecurityInfo failed with {rc}");
        let mut text: *mut u16 = null_mut();
        let ok = ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd,
            SDDL_REVISION_1,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut text,
            null_mut(),
        );
        assert_ne!(
            ok,
            0,
            "the descriptor has no string form: {}",
            std::io::Error::last_os_error()
        );
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        LocalFree(sd);
        s
    }
}

/// The real pipe of `Listener::bind`: only its owner, SYSTEM and Administrators have access; Everyone, Users, Interactive and
/// Authenticated Users have none. Windows says so itself (the descriptor is read back from the pipe), not the string this crate set.
#[cfg(windows)]
#[test]
fn the_real_pipe_of_bind_is_open_to_its_owner_system_and_administrators_only() {
    let listener = Listener::bind().unwrap();
    let sddl = real_security_descriptor_of(listener.name());
    assert!(sddl.contains("(A;"), "no allow entry was read back: {sddl}");
    assert_eq!(
        trustees_beyond_owner_system_and_administrators(&sddl),
        Vec::<String>::new(),
        "{sddl}"
    );
}

/// The positive control on the real OS (ER-33): a pipe made with Everyone full control reads back as a finding, so the check above
/// can see the thing it guards.
#[cfg(windows)]
#[test]
fn a_real_pipe_made_open_to_everyone_is_found_by_the_same_read_back() {
    let name = format!(r"\\.\pipe\paddock-ipc-wide-{}", std::process::id());
    let access = Access {
        mode: 0o666,
        sddl: "D:P(A;;GA;;;WD)".into(),
    };
    let _listener = Listener::bind_fixed(&name, &access).unwrap();
    let sddl = real_security_descriptor_of(&name);
    let found = trustees_beyond_owner_system_and_administrators(&sddl);
    assert!(
        !found.is_empty(),
        "an Everyone entry was not seen in {sddl}"
    );
}
