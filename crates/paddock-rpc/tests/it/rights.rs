//! T2: who calls, and what may they?

use crate::calls::{Running, start_with};
use paddock_ipc::AccountId;
use paddock_rpc::first::Way;
use paddock_rpc::rights::{Fault, Gate};
use paddock_rpc::rpc::{Echo, Trial, Windows};
use paddock_rpc::work::Works;
use tonic::Code;

fn guarded(owner: AccountId, fault: Fault) -> Trial {
    Trial {
        gate: Some(Gate { owner, fault }),
        works: Some(Works::with_places(1)),
        ..Trial::default()
    }
}

fn me() -> (AccountId, bool) {
    let ((_, caller), _) = crate::greeted(Way::ChildCalls);
    (caller.account().clone(), caller.is_admin())
}

fn started(owner: AccountId, fault: Fault) -> Running {
    start_with(
        Way::ChildCalls,
        guarded(owner, fault),
        16,
        Windows::for_streams(16),
    )
}

#[test]
fn the_owner_may_read_and_change_and_nobody_gets_a_method_without_a_row() {
    let (me, _) = me();
    let r = started(me.clone(), Fault::None);
    let mut calls = r.calls.clone();
    r.calling.block_on(async {
        let read = calls.echo(Echo::default()).await.unwrap();
        assert_eq!(read.account, format!("{me:?}"));
        calls.change(None).await.unwrap();
        assert_eq!(
            calls.large(1).await.unwrap_err().code(),
            Code::PermissionDenied
        );
    });
}

/// The planted fault: the requests don't know whose connection they came on. Then nothing is allowed, not even reading.
#[test]
fn without_an_account_nothing_is_allowed() {
    let r = started(me().0, Fault::NoAccount);
    let mut calls = r.calls.clone();
    r.calling.block_on(async {
        assert_eq!(
            calls.echo(Echo::default()).await.unwrap_err().code(),
            Code::Unauthenticated
        );
        assert_eq!(
            calls.change(None).await.unwrap_err().code(),
            Code::Unauthenticated
        );
    });
}

/// What a program of another account was told: to a read, to a change, and to a change that claims to come from the owner.
/// `None`: this test can't start one.
#[cfg(target_os = "linux")]
fn another_account(fault: Fault) -> Option<String> {
    use paddock_ipc::Token;
    use paddock_ipc::endpoint::{Access, Listener};
    use paddock_rpc::first::hear;
    use paddock_rpc::handover::{Conn, End, to_async};
    use paddock_rpc::rpc::serve;
    use paddock_testkit::HANG_GUARD;
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    const NOBODY: u32 = 65534;
    let (me, _) = me();
    let dir = tempfile::tempdir().unwrap();
    let open = |path: &std::path::Path| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap()
    };
    open(dir.path());
    let program = dir.path().join("trial-child");
    std::fs::copy(env!("CARGO_BIN_EXE_paddock-rpc-trial-child"), &program).unwrap();
    open(&program);
    let at = dir.path().join("s");
    let access = Access {
        mode: 0o666,
        ..Access::owner_only()
    };
    let mut listener = Listener::bind_fixed(at.to_str().unwrap(), &access).unwrap();
    let token = Token::random().unwrap();
    let home = tempfile::tempdir().unwrap();
    let mut cmd = paddock_testkit::TestCommand::new_in(&program, home.path())
        .into_parts()
        .0;
    cmd.args(["asks", &me.to_string()])
        .uid(NOBODY)
        .gid(NOBODY)
        .current_dir("/");
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut child = match paddock_proc::Supervised::spawn(cmd) {
        Ok(child) => child,
        Err(e) => {
            println!("no program of another account: {e}");
            return None;
        }
    };
    let mut input = child.take_stdin().unwrap();
    writeln!(input, "{} {}", listener.name(), token.to_hex()).unwrap();
    let (mut stream, _) = listener.accept(HANG_GUARD).unwrap();
    let (_, caller) = hear(&mut stream, &token).unwrap();
    assert_eq!(caller.account(), &AccountId::Uid(NOBODY));
    let rt = crate::runtime();
    let served = {
        let _in = rt.enter();
        let conn = Conn::new(to_async(stream, End::Accepted).unwrap(), Some(caller));
        rt.spawn(serve(conn, guarded(me, fault), 16, std::future::pending()))
    };
    let mut told = String::new();
    child
        .take_stdout()
        .unwrap()
        .read_to_string(&mut told)
        .unwrap();
    rt.block_on(served).unwrap().unwrap();
    println!("{fault:?}: {told}");
    Some(told)
}

#[cfg(not(target_os = "linux"))]
fn another_account(_: Fault) -> Option<String> {
    None
}

const CANT: &str = "this test can't start a program of another account here";

#[test]
fn another_account_may_read_and_not_change_whatever_it_claims() {
    let Some(told) = another_account(Fault::None) else {
        paddock_testkit::not_measured!(CANT);
    };
    assert_eq!(
        told,
        "read: Ok(\"Uid(65534)\")\nchange: Err(PermissionDenied)\nclaimed: Err(PermissionDenied)\n"
    );
}

/// The planted faults: a wrong row lets another account change something, and a believed claim does too.
#[test]
fn a_wrong_row_or_a_believed_claim_would_be_seen() {
    let (Some(row), Some(head)) = (
        another_account(Fault::WrongRow),
        another_account(Fault::HeadBelieved),
    ) else {
        paddock_testkit::not_measured!(CANT);
    };
    assert!(row.contains("change: Ok(())"), "{row}");
    assert!(
        head.contains("change: Err(PermissionDenied)\nclaimed: Ok(())"),
        "{head}"
    );
}
