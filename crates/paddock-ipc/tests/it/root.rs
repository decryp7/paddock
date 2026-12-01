//! Tests that need root or a second account: the real uid halves of the owner-lock checks and what a standard user can and cannot do
//! to a root owner. CI's Linux jobs run as root in a container and have `setpriv` (the guardian step runs as uid 65534 the same
//! way); a developer's machine is not root. Temporary folders only (ER-14): nothing here touches a real service, a real folder or
//! another account's files. The accounts are named by uid and never made.
//!
//! Every test here is `#[ignore]` (shown as skipped, registered in docs/gates.toml) and is run on purpose by the Linux crate leg
//! (`crate (ubuntu-latest)`, a root container) with `--run-ignored only --no-tests=fail`. Inside, a missing precondition (not root,
//! no `setpriv`) always panics: a check that did not run is never a pass (ER-33). A plain `cargo nextest run` skips them, and
//! Windows has no such tests (the first pipe instance is the lock there).

use paddock_ipc::Untrusted;
use paddock_ipc::endpoint::{self, Access, Guard, Listener, OwnerError};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::Stdio;

/// The account the tests stand a standard user in for (`nobody` on Linux; the number is only a uid here, never looked up).
const USER_UID: u32 = 65534;

/// Panics unless this process is root: these tests are run only where root is given (see the module doc), never skipped quietly.
fn require_root(test: &str) {
    // SAFETY: `geteuid` has no arguments and cannot fail.
    #[allow(unsafe_code)]
    let euid = unsafe { libc::geteuid() };
    assert_eq!(
        euid, 0,
        "{test}: this process is not root, so the check cannot run; it runs in the Linux job `crate (ubuntu-latest)` (a root container) with --run-ignored (a check that did not run is not a pass)"
    );
}

/// `chown` to `uid` (this account's group is kept): only root may, which is why these tests are root tests.
fn chown(path: &Path, uid: u32) {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: `c` is a valid NUL-terminated path that outlives the call; `u32::MAX` leaves the group as it is.
    #[allow(unsafe_code)]
    let done = unsafe { libc::chown(c.as_ptr(), uid, u32::MAX) };
    assert_eq!(
        done,
        0,
        "chown {} failed: {}",
        path.display(),
        std::io::Error::last_os_error()
    );
}

/// A folder of root's, 0755 (a standard user can look in it but change nothing), as a system service's folders are.
fn root_folder() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    d
}

/// Runs `script` with `sh -c` as the standard user (`setpriv`, as the guardian step does: no groups, no new privileges), with the
/// folder and lock names in the environment, and returns what it printed. A machine without `setpriv`, a `setpriv` that does not
/// run the shell, or output that is not the scripts' own markers panics (never a pass).
fn as_standard_user(script: &str, env: &[(&str, &Path)]) -> String {
    let mut c = paddock_proc::command("setpriv");
    c.arg(format!("--reuid={USER_UID}"))
        .arg(format!("--regid={USER_UID}"))
        .args(["--clear-groups", "--no-new-privs", "--", "sh", "-c", script]);
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("setpriv (util-linux) did not start: install it in the image, a check that did not run is not a pass");
    assert!(
        out.status.success(),
        "setpriv or the shell failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("UTF-8 markers")
}

/// `script` as the standard user must print `ALLOWED` (it succeeded) or `REFUSED` (it failed), and nothing else: a syntax error or
/// a missing program gives no marker and panics, so a refusal is only ever the permission the test names. Standard error is dropped.
fn standard_user_may(script: &str, env: &[(&str, &Path)]) -> bool {
    let wrapped = format!("if ( {script} ) 2>/dev/null; then echo ALLOWED; else echo REFUSED; fi");
    match as_standard_user(&wrapped, env).trim() {
        "ALLOWED" => true,
        "REFUSED" => false,
        other => panic!("the shell printed {other:?} for {script:?}, not a marker"),
    }
}

/// The real uid half of the file check (no injected uid): a lock file that belongs to another account is refused by the file-owner
/// guard, and the real uid half of the folder check refuses another account's folder, which is neither changed nor written to.
#[test]
#[ignore = "needs root: run by the Linux crate leg with --run-ignored"]
fn a_lock_file_or_folder_of_another_account_is_refused_by_the_real_uid_checks() {
    require_root("a_lock_file_or_folder_of_another_account");
    // The lock file of another account, in a folder of ours.
    let d = root_folder();
    let lock = d.path().join("helper.lock");
    drop(endpoint::claim_owner(&lock).unwrap());
    chown(&lock, USER_UID);
    let e = endpoint::claim_owner(&lock).expect_err("another account's lock file was claimed");
    assert!(
        matches!(&e, OwnerError::Refused(r) if r.guard == Guard::FileOwner),
        "{e:?}"
    );
    // Another account's folder, loose: refused by its own guard, left exactly as it was, nothing written into it.
    let other = tempfile::tempdir().unwrap();
    std::fs::set_permissions(other.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    chown(other.path(), USER_UID);
    let before = std::fs::metadata(other.path()).unwrap();
    let e = endpoint::claim_owner(&other.path().join("helper.lock"))
        .expect_err("another account's folder was claimed");
    assert!(
        matches!(&e, OwnerError::Refused(r) if r.guard == Guard::FolderOwner),
        "{e:?}"
    );
    let after = std::fs::metadata(other.path()).unwrap();
    assert_eq!(
        (after.uid(), after.mode()),
        (before.uid(), before.mode()),
        "another account's folder was changed"
    );
    assert!(
        !other.path().join("helper.lock").exists(),
        "a lock file was made in another account's folder"
    );
}

/// A second start of root's own service (a hand-started `dyno-helper serve`, say) while the first one runs: refused by the lock, and
/// again by the probe when the second brings a lock of its own (an older helper without the shared one). The live owner's socket is
/// the same file and still answers; the second never replaces it.
#[test]
#[ignore = "needs root: run by the Linux crate leg with --run-ignored"]
fn a_second_root_owner_is_refused_and_the_live_owners_socket_is_never_replaced() {
    require_root("a_second_root_owner");
    let (data, run) = (root_folder(), root_folder());
    let lock = data.path().join("helper.lock");
    let sock = run.path().join("helper.sock");
    let name = sock.to_string_lossy().into_owned();
    let live = Listener::bind_system(
        &name,
        &Access::system_for_all_users(),
        endpoint::claim_owner(&lock).unwrap(),
    )
    .unwrap();
    let inode = std::fs::symlink_metadata(&sock).unwrap().ino();
    // Same lock: refused as held.
    let e = endpoint::claim_owner(&lock).expect_err("a second owner took the held lock");
    assert!(matches!(e, OwnerError::Held { .. }), "{e:?}");
    // Its own lock (so the lock cannot be what refuses): the probe refuses.
    let own = endpoint::claim_owner(&data.path().join("second.lock")).unwrap();
    let Err(e) = Listener::bind_system(&name, &Access::system_for_all_users(), own) else {
        panic!("a second owner took a live socket");
    };
    assert!(matches!(e, Untrusted::AlreadyServed { .. }), "{e}");
    assert_eq!(
        std::fs::symlink_metadata(&sock).unwrap().ino(),
        inode,
        "the live owner's socket was replaced"
    );
    assert!(
        std::os::unix::net::UnixStream::connect(&sock).is_ok(),
        "the live owner's socket stopped answering"
    );
    drop(live);
}

/// What a standard user can do to a root owner: open its 0600 lock file (no), claim the lock (no: the folder is root's), take
/// the socket's place or remove it (no: root's folder), or make a lock of its own beside it (no). Each is tried as uid 65534 in a
/// shell; the root owner is still bound and still holds its lock afterwards.
#[test]
#[ignore = "needs root and setpriv: run by the Linux crate leg with --run-ignored"]
fn a_standard_user_can_neither_hold_nor_replace_a_root_owners_lock_or_socket() {
    require_root("a_standard_user_can_neither_hold_nor_replace");
    let (data, run) = (root_folder(), root_folder());
    let lock = data.path().join("helper.lock");
    let sock = run.path().join("helper.sock");
    let live = Listener::bind_system(
        &sock.to_string_lossy(),
        &Access::system_for_all_users(),
        endpoint::claim_owner(&lock).unwrap(),
    )
    .unwrap();
    // A folder of the user's own, for the control and for the file the user tries to move over the socket.
    let mine = tempfile::tempdir().unwrap();
    chown(mine.path(), USER_UID);
    let env = [
        ("LOCK", lock.as_path()),
        ("SOCK", sock.as_path()),
        ("DATA", data.path()),
        ("RUN", run.path()),
        ("MINE", mine.path()),
    ];
    // Positive controls, as the same user on the same paths the refusals below use: the user can reach and see the lock, the
    // socket and both folders (0755), and can make, move and remove files where it owns the folder. So a refusal below is the
    // permission to change them, not an unreachable path, a missing program or a shell that failed.
    for (what, script) in [
        ("see the lock file", r#"test -e "$LOCK""#),
        ("see the socket", r#"test -S "$SOCK""#),
        (
            "enter the data folder",
            r#"test -d "$DATA" && test -x "$DATA""#,
        ),
        (
            "enter the run folder",
            r#"test -d "$RUN" && test -x "$RUN""#,
        ),
        (
            "make, move and remove a file of its own",
            r#": > "$MINE/a" && mv -f "$MINE/a" "$MINE/b" && rm -f "$MINE/b""#,
        ),
        (
            "open a file of its own for reading and writing",
            r#"exec 3<>"$MINE/c" && rm -f "$MINE/c""#,
        ),
    ] {
        assert!(
            standard_user_may(script, &env),
            "the control failed (the user cannot {what}), so a refusal below would prove nothing"
        );
    }
    let inode = std::fs::symlink_metadata(&sock).unwrap().ino();
    for (what, script) in [
        (
            "open the lock file for reading and writing",
            r#"exec 3<>"$LOCK""#,
        ),
        ("read the lock file", r#"exec 3<"$LOCK""#),
        ("remove the socket", r#"rm -f "$SOCK""#),
        // A file of the user's own moved over the socket (a rename needs write access to the run folder; opening a socket file
        // for writing is refused for root too, so it would prove nothing).
        (
            "replace the socket with a file of its own",
            r#": > "$MINE/x" && mv -f "$MINE/x" "$SOCK""#,
        ),
        (
            "make a lock beside the socket",
            r#": > "$RUN/helper.sock.lock""#,
        ),
        (
            "make a file in the data folder",
            r#": > "$DATA/other.lock""#,
        ),
    ] {
        assert!(
            !standard_user_may(script, &env),
            "a standard user could {what}"
        );
    }
    assert_eq!(
        std::fs::symlink_metadata(&sock).unwrap().ino(),
        inode,
        "the root owner's socket is another file now"
    );
    assert!(
        std::os::unix::net::UnixStream::connect(&sock).is_ok(),
        "the root owner's socket stopped answering"
    );
    let e = endpoint::claim_owner(&lock).expect_err("the lock was free while the root owner ran");
    assert!(matches!(e, OwnerError::Held { .. }), "{e:?}");
    assert!(
        !run.path().join("helper.sock.lock").exists() && !data.path().join("other.lock").exists()
    );
    drop(live);
}
