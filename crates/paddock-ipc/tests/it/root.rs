//! Tests that need root or a second account: the real uid halves of the owner-lock checks and what a standard user can and cannot do
//! to a root owner. CI's Linux jobs run as root in a container and have `setpriv` (the guardian step runs as uid 65534 the same
//! way); a developer's machine is not root. Temporary folders only (ER-14): nothing here touches a real service, a real folder or
//! another account's files. The accounts are named by uid and never made.
//!
//! Where a test needs root and the process is not root it says `NOT MEASURED` and ends on a developer's machine, and FAILS in a CI
//! job on Linux (a job that cannot give root did not run the check, and a check that did not run is not a pass, ER-33). Windows has
//! no such tests (the first pipe instance is the lock there).

use paddock_ipc::Untrusted;
use paddock_ipc::endpoint::{self, Access, Guard, Listener, OwnerError};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};

/// The account the tests stand a standard user in for (`nobody` on Linux; the number is only a uid here, never looked up).
const USER_UID: u32 = 65534;

/// Whether this process is root. Not root: `NOT MEASURED` on a developer's machine, a failure in a Linux CI job.
fn is_root(test: &str) -> bool {
    // SAFETY: `geteuid` has no arguments and cannot fail.
    #[allow(unsafe_code)]
    if unsafe { libc::geteuid() } == 0 {
        return true;
    }
    assert!(
        !(cfg!(target_os = "linux") && std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")),
        "{test}: this CI job is not root, so the check did not run; run the Linux crates job as root (a check that did not run is not a pass)"
    );
    eprintln!("NOT MEASURED {test}: needs root (CI's Linux jobs run it)");
    false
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
/// folder and lock names in the environment; returns whether it exited 0. A machine without `setpriv` is `NOT MEASURED` (None) on
/// a developer's machine and a failure in a Linux CI job, like the root check.
fn as_standard_user(test: &str, script: &str, env: &[(&str, &Path)]) -> Option<bool> {
    let has_setpriv = Command::new("setpriv")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !has_setpriv {
        assert!(
            !(cfg!(target_os = "linux")
                && std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")),
            "{test}: setpriv (util-linux) is missing, so the check could not run as a standard user; install util-linux in the image"
        );
        eprintln!("NOT MEASURED {test}: needs setpriv (util-linux)");
        return None;
    }
    let mut c = Command::new("setpriv");
    c.arg(format!("--reuid={USER_UID}"))
        .arg(format!("--regid={USER_UID}"))
        .args(["--clear-groups", "--no-new-privs", "--", "sh", "-c", script]);
    for (k, v) in env {
        c.env(k, v);
    }
    Some(
        c.stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("setpriv ran")
            .success(),
    )
}

/// The real uid half of the file check (no injected uid): a lock file that belongs to another account is refused by the file-owner
/// guard, and the real uid half of the folder check refuses another account's folder, which is neither changed nor written to.
#[test]
fn a_lock_file_or_folder_of_another_account_is_refused_by_the_real_uid_checks() {
    if !is_root("a_lock_file_or_folder_of_another_account") {
        return;
    }
    // The lock file of another account, in a folder of ours.
    let d = root_folder();
    let lock = d.path().join("helper.lock");
    drop(endpoint::claim_owner(&lock).unwrap());
    chown(&lock, USER_UID);
    let e = endpoint::claim_owner(&lock)
        .err()
        .expect("another account's lock file was claimed");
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
        .err()
        .expect("another account's folder was claimed");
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
fn a_second_root_owner_is_refused_and_the_live_owners_socket_is_never_replaced() {
    if !is_root("a_second_root_owner") {
        return;
    }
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
    let e = endpoint::claim_owner(&lock)
        .err()
        .expect("a second owner took the held lock");
    assert!(matches!(e, OwnerError::Held { .. }), "{e:?}");
    // Its own lock (so the lock cannot be what refuses): the probe refuses.
    let own = endpoint::claim_owner(&data.path().join("second.lock")).unwrap();
    let e = Listener::bind_system(&name, &Access::system_for_all_users(), own)
        .err()
        .expect("a second owner took a live socket");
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
fn a_standard_user_can_neither_hold_nor_replace_a_root_owners_lock_or_socket() {
    if !is_root("a_standard_user_can_neither_hold_nor_replace") {
        return;
    }
    let (data, run) = (root_folder(), root_folder());
    let lock = data.path().join("helper.lock");
    let sock = run.path().join("helper.sock");
    let live = Listener::bind_system(
        &sock.to_string_lossy(),
        &Access::system_for_all_users(),
        endpoint::claim_owner(&lock).unwrap(),
    )
    .unwrap();
    let env = [
        ("LOCK", lock.as_path()),
        ("SOCK", sock.as_path()),
        ("DATA", data.path()),
        ("RUN", run.path()),
    ];
    // Positive control: the same shell as root-equivalent can do what the user cannot, so a failing command is the permission, not
    // the shell. The control runs as the standard user on a folder the user owns.
    let mine = tempfile::tempdir().unwrap();
    chown(mine.path(), USER_UID);
    let control = [("MINE", mine.path())];
    match as_standard_user(
        "a_standard_user control",
        r#"exec 3<>"$MINE/x" && rm -f "$MINE/x""#,
        &control,
    ) {
        None => return,
        Some(ok) => assert!(
            ok,
            "the control (a folder of the user's own) failed, so a refusal below would prove nothing"
        ),
    }
    for (what, script) in [
        (
            "open the lock file for reading and writing",
            r#"exec 3<>"$LOCK""#,
        ),
        ("read the lock file", r#"exec 3<"$LOCK""#),
        ("remove the socket", r#"rm -f "$SOCK""#),
        ("replace the socket", r#"rm -f "$SOCK"; : > "$SOCK""#),
        (
            "make a lock beside the socket",
            r#": > "$RUN/helper.sock.lock""#,
        ),
        (
            "make a file in the data folder",
            r#": > "$DATA/other.lock""#,
        ),
    ] {
        assert_eq!(
            as_standard_user(what, script, &env),
            Some(false),
            "a standard user could {what}"
        );
    }
    assert!(
        std::os::unix::net::UnixStream::connect(&sock).is_ok(),
        "the root owner's socket stopped answering"
    );
    let e = endpoint::claim_owner(&lock)
        .err()
        .expect("the lock was free while the root owner ran");
    assert!(matches!(e, OwnerError::Held { .. }), "{e:?}");
    assert!(
        !run.path().join("helper.sock.lock").exists() && !data.path().join("other.lock").exists()
    );
    drop(live);
}
