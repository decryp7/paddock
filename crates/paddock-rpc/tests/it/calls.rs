//! T1: tonic over our pipe and our socket, in both directions.

use super::{greeted, runtime};
use paddock_rpc::first::Way;
use paddock_rpc::handover::{Conn, End, to_async};
use paddock_rpc::rpc::{Calls, Echo, Trial, Windows, serve};
use std::sync::atomic::Ordering;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};
use tokio_stream::StreamExt;

const CALLS: usize = 1000;
const ITEMS: u64 = 200_000;

/// One connection with gRPC on it, and a runtime for each end.
pub struct Running {
    pub calls: Calls,
    pub calling: Runtime,
    serving: Runtime,
    served: JoinHandle<Result<(), tonic::transport::Error>>,
    /// Held, so that only the end of the connection ends the server.
    _never: oneshot::Sender<()>,
}

fn start(way: Way, service: Trial, streams: u32) -> Running {
    start_with(way, service, streams, Windows::for_streams(streams))
}

pub fn start_with(way: Way, service: Trial, streams: u32, windows: Windows) -> Running {
    let ((accepted, caller), opened) = greeted(way);
    let (calling, serving) = (runtime(), runtime());
    let take = |rt: &Runtime, stream, end, caller| {
        let _in = rt.enter();
        Conn::new(to_async(stream, end).unwrap(), caller)
    };
    let (caller_end, server_end) = match way {
        Way::AppCalls => (
            take(&calling, accepted, End::Accepted, Some(caller)),
            take(&serving, opened, End::Opened, None),
        ),
        Way::ChildCalls => (
            take(&calling, opened, End::Opened, None),
            take(&serving, accepted, End::Accepted, Some(caller)),
        ),
    };
    let (_never, never) = oneshot::channel::<()>();
    let served = serving.spawn(serve(server_end, service, streams, async {
        let _: Result<(), _> = never.await;
    }));
    let calls = calling
        .block_on(Calls::with(caller_end.0, windows))
        .unwrap();
    Running {
        calls,
        calling,
        serving,
        served,
        _never,
    }
}

impl Running {
    /// The calling end lets go; the serving end then ends by itself.
    fn end(self) {
        drop(self.calls);
        self.serving.block_on(self.served).unwrap().unwrap();
    }
}

async fn all_at_once(calls: &Calls, account: &str) {
    let mut open = JoinSet::new();
    for number in 0..CALLS as u64 {
        let mut calls = calls.clone();
        let body = vec![number as u8; (number as usize * 37) % 20_000];
        open.spawn(async move {
            let sent = Echo {
                number,
                body: body.into(),
                account: String::new(),
            };
            let got = calls.echo(sent.clone()).await.unwrap();
            assert_eq!((got.number, &got.body), (number, &sent.body));
            got.account
        });
    }
    let mut answers = 0;
    while let Some(said) = open.join_next().await {
        assert_eq!(said.unwrap(), account);
        answers += 1;
    }
    assert_eq!(answers, CALLS);
}

async fn in_order(calls: &mut Calls) {
    let mut items = calls.count(ITEMS).await.unwrap();
    let mut last = 0;
    while let Some(item) = items.next().await {
        last += 1;
        assert_eq!(item.unwrap().number, last);
    }
    assert_eq!(last, ITEMS);
}

/// The service answers the first call only when the thousandth is there, so they really are side by side.
fn thousand_calls_and_a_stream(way: Way) {
    let own = {
        let ((_, caller), _) = greeted(way);
        format!("{:?}", caller.account())
    };
    let account = if way == Way::ChildCalls {
        own
    } else {
        String::new()
    };
    let mut r = start(way, Trial::that_waits_for(CALLS), CALLS as u32);
    r.calling.block_on(async {
        all_at_once(&r.calls, &account).await;
        let mut beside = r.calls.clone();
        let many = r.calls.clone();
        tokio::join!(
            in_order(&mut r.calls),
            all_at_once(&many, &account),
            in_order(&mut beside)
        );
    });
    r.end();
}

#[test]
fn the_child_calls_and_the_app_serves() {
    thousand_calls_and_a_stream(Way::ChildCalls);
}

#[test]
fn the_app_calls_and_the_child_serves_although_it_connected() {
    thousand_calls_and_a_stream(Way::AppCalls);
}

/// The planted fault: with room for one call less, the thousandth doesn't get in, and the service answers nobody.
#[test]
fn a_server_with_too_little_room_would_be_seen() {
    let service = Trial::that_waits_for(CALLS);
    let arrived = service.arrived.clone();
    let r = start(Way::ChildCalls, service, CALLS as u32 - 1);
    r.calling.block_on(async {
        let mut open = JoinSet::new();
        for number in 0..CALLS as u64 {
            let mut calls = r.calls.clone();
            open.spawn(async move {
                calls
                    .echo(Echo {
                        number,
                        ..Echo::default()
                    })
                    .await
            });
        }
        while arrived.load(Ordering::SeqCst) < CALLS - 1 {
            tokio::task::yield_now().await;
        }
        // Everybody else gets many more turns; the last call still can't come in.
        for _ in 0..50_000 {
            tokio::task::yield_now().await;
        }
        assert_eq!(arrived.load(Ordering::SeqCst), CALLS - 1);
        assert!(open.try_join_next().is_none(), "nobody has an answer");
    });
}
