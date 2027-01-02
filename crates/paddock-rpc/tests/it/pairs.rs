//! T9: both connections belong to one process, and the end of one process ends the calls of both directions.

use crate::{Child, runtime};
use paddock_ipc::Token;
use paddock_ipc::endpoint::{Listener, Stream};
use paddock_rpc::first::{Way, say};
use paddock_rpc::handover::{Conn, End, to_async};
use paddock_rpc::pair::{Pair, PairError, accept};
use paddock_rpc::rpc::{Calls, Echo, Trial, serve};
use paddock_testkit::{HANG_GUARD, wait_until};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::runtime::Runtime;
use tonic::Code;

/// The time is over on purpose in the tests that use it: nobody else comes.
const OVER: Duration = Duration::from_secs(3);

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
    let pair = accept(&mut listener, &token, child.program.id(), HANG_GUARD).unwrap();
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
    child.program.kill();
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
    app.program.kill();
    let (said, code) = child.rest();
    assert!(
        said.contains("served: Ok(())") && said.contains("my call: Err("),
        "{said}"
    );
    assert_eq!(code, Some(0));
}

/// A child that opens only one of its two connections: the app says which one it has.
#[test]
fn one_connection_alone_is_no_pair() {
    let (mut listener, token, line) = endpoint();
    let mut child = Child::start(&["one"]);
    child.tell(&line);
    let end = accept(&mut listener, &token, child.program.id(), OVER).map(|_| ());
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
    let end = accept(&mut listener, &token, child.program.id(), HANG_GUARD).map(|_| ());
    assert!(
        matches!(end, Err(PairError::Twice(Way::AppCalls))),
        "{end:?}"
    );
}

/// Another program that knows the token opens the second connection. `asked`: does the app look which process it is?
fn a_stranger_with_the_token(asked: bool) -> Result<(), PairError> {
    let (mut listener, token, line) = endpoint();
    let mut child = Child::start(&["one"]);
    child.tell(&line);
    let id = child.program.id();
    assert!(id.is_some());
    let at = listener.name().to_owned();
    std::thread::scope(|s| {
        let stranger = s.spawn(|| {
            let mut stream = Stream::connect(&at, HANG_GUARD).unwrap();
            say(&mut stream, &token, Way::ChildCalls).is_ok()
        });
        let end = accept(&mut listener, &token, id.filter(|_| asked), OVER).map(|_| ());
        assert_eq!(stranger.join().unwrap(), !asked);
        end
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
