//! T9: both connections belong to one process, and the end of one process ends the calls of both directions.

use crate::{Child, runtime};
use paddock_ipc::Token;
use paddock_ipc::endpoint::{Listener, Stream};
use paddock_rpc::first::{FirstError, LENGTH, LIMIT, Way, hear, message, say, say_as};
use paddock_rpc::handover::{Conn, End, to_async};
use paddock_rpc::pair::{Pair, PairError, Whose, accept, accept_pairs, accept_unless};
use paddock_rpc::rpc::{Calls, Echo, Trial, serve};
use paddock_testkit::{HANG_GUARD, wait_until};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use tokio::runtime::Runtime;
use tonic::Code;

fn whose(child: &Child) -> Whose {
    Whose::Child(child.program.id().unwrap())
}

fn endpoint() -> (Listener, Token, String) {
    let listener = Listener::bind().unwrap();
    let token = Token::random().unwrap();
    let line = format!("{} {}", listener.name(), token.to_hex());
    (listener, token, line)
}

/// The app's end of a pair: it calls on one connection and serves on the other.
struct App {
    rt: Runtime,
    calls: Calls,
    service: Trial,
    served: tokio::task::JoinHandle<Result<(), tonic::transport::Error>>,
}

/// Starts the app's end and waits until the child's own call has come in.
fn app(pair: Pair) -> App {
    let rt = runtime();
    let service = Trial::that_waits_for(1000);
    let (calls, served) = {
        let _entered = rt.enter();
        let (stream, caller) = pair.child_calls;
        let conn = Conn::new(to_async(stream, End::Accepted).unwrap(), Some(caller));
        let served = rt.spawn(serve(conn, service.clone(), 1000, std::future::pending()));
        let conn = Conn::new(to_async(pair.app_calls.0, End::Accepted).unwrap(), None).0;
        (rt.block_on(Calls::on(conn)).unwrap(), served)
    };
    wait_until("the child's call is here", || {
        service.arrived.load(Ordering::SeqCst) == 1
    });
    App {
        rt,
        calls,
        service,
        served,
    }
}

/// When the child dies, 50 calls of the app that wait for it end with an error, and so does the connection on which the child called.
#[test]
fn the_death_of_the_child_ends_the_calls_of_both_directions() {
    let (mut listener, token, line) = endpoint();
    let mut child = Child::start(&["pair"]);
    child.tell(&line);
    let pair = accept(&mut listener, &token, whose(&child), HANG_GUARD).unwrap();
    let app = app(pair);
    let waiting: Vec<_> = (0..50)
        .map(|number| {
            let mut calls = app.calls.clone();
            app.rt.spawn(async move {
                calls
                    .echo(Echo {
                        number,
                        ..Echo::default()
                    })
                    .await
            })
        })
        .collect();
    drop(child.program.kill());
    let ends: Vec<_> = app.rt.block_on(async {
        let mut ends = Vec::new();
        for call in waiting {
            ends.push(call.await.unwrap().map(|_| ()).map_err(|e| e.code()));
        }
        ends
    });
    assert!(
        ends.iter()
            .all(|e| matches!(e, Err(Code::Unavailable | Code::Unknown | Code::Cancelled))),
        "{ends:?}"
    );
    app.rt.block_on(app.served).unwrap().unwrap();
    assert_eq!(app.service.arrived.load(Ordering::SeqCst), 1);
}

/// When the app dies, the child's waiting call ends with an error and its serving ends, so it can end itself.
#[test]
fn the_death_of_the_app_ends_the_child() {
    let mut child = Child::start(&["pair"]);
    let mut app = Child::start(&["app", &child.program.id().unwrap().to_string()]);
    let line = app.line();
    child.tell(&line);
    assert_eq!(app.line(), "paired");
    drop(app.program.kill());
    let (said, code) = child.rest();
    assert!(
        said.contains("served: Ok(())") && said.contains("my call: Err("),
        "{said}"
    );
    assert_eq!(code, Some(0));
}

/// A child that opens only one of its two connections: the app says which one it has. The time is over when that one is there and the child has
/// said that it opens no other.
#[test]
fn one_connection_alone_is_no_pair() {
    let (mut listener, token, line) = endpoint();
    let mut child = Child::start(&["one"]);
    child.tell(&line);
    let (whose, no_more) = (whose(&child), AtomicBool::new(false));
    let end = std::thread::scope(|s| {
        s.spawn(|| no_more.store(child.line() == "that was all", Ordering::SeqCst));
        let over = |halves| halves == 1 && no_more.load(Ordering::SeqCst);
        accept_unless(&mut listener, &token, whose, 1, HANG_GUARD, &over).map(|_| ())
    });
    assert!(no_more.load(Ordering::SeqCst));
    assert!(
        matches!(end, Err(PairError::Alone(Way::AppCalls))),
        "{end:?}"
    );
}

#[test]
fn the_same_way_twice_is_no_pair() {
    let (mut listener, token, line) = endpoint();
    let mut child = Child::start(&["twice"]);
    child.tell(&line);
    let end = accept(&mut listener, &token, whose(&child), HANG_GUARD).map(|_| ());
    assert!(
        matches!(end, Err(PairError::Twice(Way::AppCalls))),
        "{end:?}"
    );
}

/// Another program that knows the token opens the second connection. `asked`: does the app look which process it is? The time is over when the
/// child's half is there and the stranger has been sent away.
fn a_stranger_with_the_token(asked: bool) -> Result<(), PairError> {
    let (mut listener, token, line) = endpoint();
    let mut child = Child::start(&["one"]);
    child.tell(&line);
    let whose = if asked {
        whose(&child)
    } else {
        Whose::NotAsked
    };
    let (at, sent_away) = (listener.name().to_owned(), AtomicBool::new(false));
    std::thread::scope(|s| {
        let stranger = s.spawn(|| {
            let mut stream = Stream::connect(&at, HANG_GUARD).unwrap();
            let let_in = say(&mut stream, &token, Way::ChildCalls).is_ok();
            sent_away.store(!let_in, Ordering::SeqCst);
        });
        let over = |halves| halves == 1 && sent_away.load(Ordering::SeqCst);
        let end = accept_unless(&mut listener, &token, whose, 1, HANG_GUARD, &over);
        stranger.join().unwrap();
        assert_eq!(sent_away.load(Ordering::SeqCst), asked);
        end.map(|_| ())
    })
}

#[test]
fn a_second_connection_from_another_process_is_refused() {
    let end = a_stranger_with_the_token(true);
    assert!(
        matches!(end, Err(PairError::Alone(Way::AppCalls))),
        "{end:?}"
    );
}

/// The control: without the question who it is, two processes make one pair.
#[test]
fn without_the_question_a_stranger_would_be_half_of_the_pair() {
    a_stranger_with_the_token(false).unwrap();
}

/// Two pairs of this one process, opened crosswise. Each half then says whose it is: how many pairs fit together, or the refusal.
fn two_pairs_crosswise(whose: Whose) -> Result<usize, PairError> {
    let (mut listener, token, _line) = endpoint();
    let at = listener.name().to_owned();
    std::thread::scope(|s| {
        let clients = s.spawn(|| {
            let mut open = Vec::new();
            for (pair, way) in [
                (1, Way::AppCalls),
                (2, Way::AppCalls),
                (2, Way::ChildCalls),
                (1, Way::ChildCalls),
            ] {
                // With the planted fault the app gives up in between, and there is nobody left to talk to.
                let patience = if whose == Whose::NotAsked {
                    LIMIT
                } else {
                    HANG_GUARD
                };
                let Ok(mut stream) = Stream::connect(&at, patience) else {
                    break;
                };
                if say_as(&mut stream, &token, way, [pair; 16]).is_ok() {
                    drop(stream.write_all(&[pair]));
                }
                open.push(stream);
            }
            open
        });
        let pairs = accept_pairs(&mut listener, &token, whose, 2, HANG_GUARD);
        drop(listener);
        let _open = clients.join().unwrap();
        let mut right = 0;
        for mut pair in pairs? {
            let (mut one, mut other) = ([0], [0]);
            pair.app_calls.0.read_exact(&mut one).unwrap();
            pair.child_calls.0.read_exact(&mut other).unwrap();
            right += usize::from(one == other);
        }
        Ok(right)
    })
}

#[test]
fn two_clients_at_once_are_never_mixed() {
    assert_eq!(two_pairs_crosswise(Whose::Anybody).unwrap(), 2);
}

/// The planted fault: without the pair number the app takes what comes, and that is not the other half.
#[test]
fn without_the_pair_number_two_clients_get_mixed() {
    let end = two_pairs_crosswise(Whose::NotAsked);
    assert!(
        matches!(end, Err(PairError::Twice(Way::AppCalls))),
        "{end:?}"
    );
}

/// One caller says nothing, one stops in the middle of its message, one says it a byte at a time: a good client beside them has its pair
/// before their time is over. Heard one after the other, the silent one alone would use up all of the app's time
/// (`heard_one_after_the_other_a_silent_caller_holds_up_all`), and there would be no pair.
#[test]
fn silent_and_slow_callers_hold_up_only_themselves() {
    let (mut listener, token, _line) = endpoint();
    let at = listener.name().to_owned();
    let connect = || Stream::connect(&at, HANG_GUARD).unwrap();
    std::thread::scope(|s| {
        let clients = s.spawn(|| {
            let silent = connect();
            let mut half = connect();
            half.write_all(&message(&token, Way::AppCalls, [9; 16])[..LENGTH / 2])
                .unwrap();
            let mut slow = connect();
            let mut good = [connect(), connect()];
            for (stream, way) in good.iter_mut().zip([Way::AppCalls, Way::ChildCalls]) {
                // The slow one goes on between the two of the good one.
                slow.write_all(b"P").unwrap();
                say_as(stream, &token, way, [1; 16]).unwrap();
            }
            (silent, half, slow, good)
        });
        let pairs = accept_pairs(&mut listener, &token, Whose::Anybody, 1, HANG_GUARD).unwrap();
        assert_eq!(pairs.len(), 1);
        drop(clients.join().unwrap());
    });
}

/// The planted fault: heard one after the other, the silent caller keeps everybody waiting until its time is over.
#[test]
fn heard_one_after_the_other_a_silent_caller_holds_up_all() {
    let (mut listener, token, _line) = endpoint();
    let _silent = Stream::connect(listener.name(), HANG_GUARD).unwrap();
    let (mut stream, _) = listener.accept(HANG_GUARD).unwrap();
    let begun = Instant::now();
    let end = hear(&mut stream, &token).map(|_| ());
    assert!(matches!(end, Err(FirstError::Io(_))), "{end:?}");
    assert!(begun.elapsed() >= LIMIT);
}

/// The child closes only the connection on which it calls. `tied`: do the two belong together for the app? Whether the app's waiting call on
/// the other one ends. Untied, a later call still comes through there, and that is how this knows that it lives.
fn one_half_ends(tied: bool) -> bool {
    let (calls_out, calls_in) = (
        crate::greeted(Way::AppCalls),
        crate::greeted(Way::ChildCalls),
    );
    let (app, child) = (runtime(), runtime());
    let quiet = Trial::that_waits_for(tokio::sync::Semaphore::MAX_PERMITS);
    let arrived = quiet.arrived.clone();
    let serving = {
        let _in = child.enter();
        let conn = Conn::new(to_async(calls_out.1, End::Opened).unwrap(), None);
        child.spawn(serve(conn, quiet, 16, std::future::pending()))
    };
    let (mut out, mut into) = {
        let _in = app.enter();
        (
            Conn::new(to_async(calls_out.0.0, End::Accepted).unwrap(), None),
            Conn::new(
                to_async(calls_in.0.0, End::Accepted).unwrap(),
                Some(calls_in.0.1),
            ),
        )
    };
    if tied {
        Conn::tie(&mut out.0, &mut into.0);
    }
    let served = app.spawn(serve(into, Trial::default(), 16, std::future::pending()));
    let mut calls = app.block_on(Calls::on(out.0)).unwrap();
    let mut late = calls.clone();
    let mut waiting = app.spawn(async move { calls.echo(Echo::default()).await.map(|_| ()) });
    wait_until("the call is at the child", || {
        arrived.load(Ordering::SeqCst) == 1
    });
    drop(calls_in.1);
    app.block_on(served).unwrap().unwrap();
    if !tied {
        app.spawn(async move { late.echo(Echo::default()).await.map(|_| ()) });
        wait_until("a later call is at the child too", || {
            arrived.load(Ordering::SeqCst) == 2
        });
        return waiting.is_finished();
    }
    let ended = app.block_on(async { tokio::time::timeout(HANG_GUARD, &mut waiting).await });
    drop(serving);
    ended.unwrap().unwrap().unwrap_err();
    true
}

#[test]
fn when_one_half_ends_the_other_ends_too() {
    assert!(one_half_ends(true));
}

/// The planted fault: nothing ties them, and the call on the other half waits on.
#[test]
fn without_the_tie_the_other_half_lives_on() {
    assert!(!one_half_ends(false));
}
