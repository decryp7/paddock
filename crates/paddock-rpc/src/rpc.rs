//! gRPC on one connection. The messages and the service stand here as generated code would write them.

use crate::handover::{Conn, Who};
use crate::load;
use crate::rights::Gate;
use crate::work::{Ended, TwoSteps, Works};
use bytes::Bytes;
use http::uri::PathAndQuery;
use hyper_util::rt::TokioIo;
use paddock_ipc::{AccountId, AccountLimits, Permit, Weight};
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::{Barrier, Notify, oneshot};
use tokio_stream::StreamExt;
use tonic::body::Body;
use tonic::transport::{Channel, Endpoint, Server};
use tonic::{Request, Response, Status, Streaming};
use tonic_prost::ProstCodec;

pub const ECHO: &str = "/trial.Trial/Echo";
const COUNT: &str = "/trial.Trial/Count";
const TOUCH: &str = "/trial.Trial/Touch";
const DRIP: &str = "/trial.Trial/Drip";
const WORK: &str = "/trial.Trial/Work";
pub const CANCEL: &str = "/trial.Trial/Cancel";
const FILE: &str = "/trial.Trial/File";
const EVENTS: &str = "/trial.Trial/Events";
const LARGE: &str = "/trial.Trial/Large";

#[derive(Clone, PartialEq, prost::Message)]
pub struct Echo {
    #[prost(uint64, tag = "1")]
    pub number: u64,
    #[prost(bytes = "bytes", tag = "2")]
    pub body: Bytes,
    /// In an answer: the account that the system named for this request's connection. Empty: none was attached.
    #[prost(string, tag = "3")]
    pub account: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CountTo {
    #[prost(uint64, tag = "1")]
    pub last: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Drip {
    #[prost(uint64, tag = "1")]
    pub items: u64,
    #[prost(uint32, tag = "2")]
    pub size: u32,
}

/// Asks for the two steps, or (`Cancel`) for their end.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Work {
    #[prost(uint64, tag = "1")]
    pub id: u64,
    /// The planted faults: the work doesn't look whether somebody cancels; the work runs inside the call.
    #[prost(bool, tag = "2")]
    pub looks_away: bool,
    #[prost(bool, tag = "3")]
    pub in_the_call: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorkEnd {
    /// 1 finished, 2 cancelled. Anything else is not known. Of `Cancel`: 1 it was at work and has been asked to stop.
    #[prost(uint32, tag = "1")]
    pub how: u32,
}

/// How much the other end may send before we have read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Windows {
    /// For one call or stream.
    pub stream: u32,
    /// For all of them together.
    pub connection: u32,
}

impl Windows {
    /// HTTP/2's largest window.
    const MOST: u32 = (1 << 31) - 1;

    /// What h2 counts for one small frame that waits unread, and the bytes of the smallest message.
    const COST: u64 = 256;
    const SMALLEST: u64 = 5;

    /// So that `streams` streams that nobody reads stop neither the others nor the connection.
    ///
    /// h2 ends the whole connection when the cost of the small frames that wait unread passes half of the connection's window. So that window is
    /// twice what all streams can cost when each is full of the smallest messages. Where HTTP/2 has no window that large, each stream gets less.
    pub fn for_streams(streams: u32) -> Windows {
        let streams = u64::from(streams.max(1));
        let each = 2 * Windows::COST.div_ceil(Windows::SMALLEST);
        let most = u64::from(Windows::MOST);
        let stream = 65_535.min(most / (streams * each)).max(1);
        Windows {
            stream: stream as u32,
            connection: (stream * streams * each).clamp(65_535, most) as u32,
        }
    }

    /// For a server whose callers send one short request with each call: HTTP/2's usual window, and a larger one only where that many
    /// requests could not lie there at once. A large window here would let a caller who means harm fill the memory with small frames.
    pub fn for_requests(streams: u32) -> Windows {
        let needed = 2 * Windows::COST * u64::from(streams);
        Windows {
            stream: 65_535,
            connection: needed.clamp(65_535, u64::from(Windows::MOST)) as u32,
        }
    }

    /// Whether `streams` full streams of the smallest messages stay under h2's limit.
    pub fn hold(self, streams: u32) -> bool {
        let frames = u64::from(self.stream).div_ceil(Windows::SMALLEST);
        frames * (Windows::COST - Windows::SMALLEST) * u64::from(streams)
            <= u64::from(self.connection / 2)
    }
}

/// How `Echo` asks the caller something before it answers.
#[derive(Clone)]
pub struct AskBack {
    pub calls: Calls,
    /// The planted fault: the thread waits for the answer.
    pub blocks: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Touch {
    #[prost(string, tag = "1")]
    pub path: String,
    #[prost(bool, tag = "2")]
    pub write: bool,
    /// In an answer: it worked.
    #[prost(bool, tag = "3")]
    pub could: bool,
}

/// The service of the trial.
#[derive(Clone, Default)]
pub struct Trial {
    /// `Echo` answers only when that many calls are here at the same time.
    pub together: Option<Arc<Barrier>>,
    /// How many calls of `Echo` have come in.
    pub arrived: Arc<AtomicUsize>,
    /// Told when `Large` has given its answer to tonic.
    pub answered: Arc<Notify>,
    /// How many items `Drip` has given to tonic, for each of its streams.
    pub dripped: Arc<Mutex<Vec<u64>>>,
    pub ask_back: Option<AskBack>,
    pub works: Option<Works>,
    pub two_steps: TwoSteps,
    /// Without one anybody may call everything.
    pub gate: Option<Gate>,
    /// How many requests each account may have at once. Without one: as many as it likes.
    pub accounts: Option<AccountLimits>,
    /// The account that this connection's requests count for.
    pub counts_as: Option<AccountId>,
    /// Stands for calls that wait for something before anybody reads them: no request is ever read.
    pub reads_nothing: bool,
}

impl Trial {
    pub fn that_waits_for(calls: usize) -> Trial {
        Trial {
            together: Some(Arc::new(Barrier::new(calls))),
            ..Trial::default()
        }
    }

    async fn echo(self, request: Request<Echo>) -> Result<Response<Echo>, Status> {
        let who = request.extensions().get::<Who>().and_then(|w| w.0.as_ref());
        let account = who
            .map(|c| format!("{:?}", c.account()))
            .unwrap_or_default();
        self.arrived.fetch_add(1, Ordering::SeqCst);
        if let Some(all) = &self.together {
            all.wait().await;
        }
        if let Some(back) = self.ask_back {
            let mut calls = back.calls;
            if back.blocks {
                let (say, hear) = std::sync::mpsc::channel();
                tokio::spawn(async move { say.send(calls.echo(Echo::default()).await) });
                hear.recv_timeout(std::time::Duration::from_secs(3))
                    .map_err(|e| Status::deadline_exceeded(e.to_string()))??;
            } else {
                calls.echo(Echo::default()).await?;
            }
        }
        Ok(Response::new(Echo {
            account,
            ..request.into_inner()
        }))
    }

    /// Reads or writes a file on the thread that serves the call.
    async fn touch(self, request: Request<Touch>) -> Result<Response<Touch>, Status> {
        let asked = request.into_inner();
        let could = if asked.path.is_empty() {
            // No file, a network socket: made, never used.
            std::net::UdpSocket::bind("127.0.0.1:0").is_ok()
        } else if asked.write {
            std::fs::write(&asked.path, "written").is_ok()
        } else {
            std::fs::read(&asked.path).is_ok()
        };
        Ok(Response::new(Touch { could, ..asked }))
    }

    async fn work(self, mut request: Request<Work>) -> Result<Response<WorkEnd>, Status> {
        let place = request.extensions_mut().remove::<Place>();
        let asked = request.into_inner();
        let works = self
            .works
            .ok_or_else(|| Status::unimplemented("no work here"))?;
        let steps = self.two_steps;
        let ended = if asked.in_the_call {
            let (_never, never) = tokio::sync::watch::channel(false);
            steps.work(crate::work::Asked::from(never), false).await
        } else {
            let work = works.run(asked.id, |stop| async move {
                // The account's place belongs to the work, not to the call.
                let _place = place;
                steps.work(stop, !asked.looks_away).await
            });
            work.await.map_err(Status::resource_exhausted)?
        };
        let how = match ended {
            Ended::Finished => 1,
            Ended::Cancelled => 2,
            Ended::NotKnown => 0,
        };
        Ok(Response::new(WorkEnd { how }))
    }

    async fn cancel(self, request: Request<Work>) -> Result<Response<WorkEnd>, Status> {
        let works = self
            .works
            .ok_or_else(|| Status::unimplemented("no work here"))?;
        let how = u32::from(works.cancel(request.into_inner().id));
        Ok(Response::new(WorkEnd { how }))
    }

    /// Items that each travel in a frame of their own.
    async fn drip(
        self,
        request: Request<Drip>,
    ) -> Result<Response<impl futures_core::Stream<Item = Result<Echo, Status>> + Send>, Status>
    {
        let Drip { items, size } = request.into_inner();
        let body = Bytes::from(vec![7; size as usize]);
        let dripped = self.dripped;
        let at = {
            let mut all = dripped.lock().unwrap_or_else(PoisonError::into_inner);
            all.push(0);
            all.len() - 1
        };
        Ok(Response::new(tokio_stream::iter(1..=items).then(
            move |number| {
                let (body, dripped) = (body.clone(), dripped.clone());
                async move {
                    // tonic puts items that are ready together into one frame.
                    tokio::task::yield_now().await;
                    dripped.lock().unwrap_or_else(PoisonError::into_inner)[at] += 1;
                    Ok(Echo {
                        number,
                        body,
                        ..Echo::default()
                    })
                }
            },
        )))
    }

    /// One answer of that many bytes.
    async fn large(self, request: Request<CountTo>) -> Result<Response<Echo>, Status> {
        let bytes = request.into_inner().last;
        let size = usize::try_from(bytes).map_err(|e| Status::invalid_argument(e.to_string()))?;
        self.answered.notify_one();
        Ok(Response::new(Echo {
            number: bytes,
            body: vec![7; size].into(),
            ..Echo::default()
        }))
    }

    async fn count(
        self,
        request: Request<CountTo>,
    ) -> Result<Response<impl futures_core::Stream<Item = Result<Echo, Status>> + Send>, Status>
    {
        let last = request.into_inner().last;
        Ok(Response::new(tokio_stream::iter((1..=last).map(
            |number| {
                Ok(Echo {
                    number,
                    ..Echo::default()
                })
            },
        ))))
    }
}

impl tower::Service<http::Request<Body>> for Trial {
    type Response = http::Response<Body>;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Infallible>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut request: http::Request<Body>) -> Self::Future {
        let this = self.clone();
        Box::pin(async move {
            if let Some(Err(no)) = this.gate.as_ref().map(|gate| gate.ask(&request)) {
                return Ok(no.into_http());
            }
            if this.reads_nothing {
                std::future::pending::<()>().await;
            }
            // Before anything is read: what an account sends beyond its places costs no memory.
            if let (Some(limits), Some(account)) = (&this.accounts, &this.counts_as) {
                let slow = request.uri().path() == WORK;
                let weight = if slow { Weight::Slow } else { Weight::Light };
                match limits.try_acquire(account, weight) {
                    Ok(permit) => drop(request.extensions_mut().insert(Place(Arc::new(permit)))),
                    Err(busy) => {
                        return Ok(Status::resource_exhausted(busy.to_string()).into_http());
                    }
                }
            }
            Ok(match request.uri().path() {
                ECHO => {
                    let method = tower::service_fn(move |r: Request<Echo>| this.clone().echo(r));
                    tonic::server::Grpc::new(ProstCodec::<Echo, Echo>::default())
                        .unary(method, request)
                        .await
                }
                COUNT => {
                    let method =
                        tower::service_fn(move |r: Request<CountTo>| this.clone().count(r));
                    tonic::server::Grpc::new(ProstCodec::<Echo, CountTo>::default())
                        .server_streaming(method, request)
                        .await
                }
                TOUCH => {
                    let method = tower::service_fn(move |r: Request<Touch>| this.clone().touch(r));
                    tonic::server::Grpc::new(ProstCodec::<Touch, Touch>::default())
                        .unary(method, request)
                        .await
                }
                WORK => {
                    let method = tower::service_fn(move |r: Request<Work>| this.clone().work(r));
                    tonic::server::Grpc::new(ProstCodec::<WorkEnd, Work>::default())
                        .unary(method, request)
                        .await
                }
                CANCEL => {
                    let method = tower::service_fn(move |r: Request<Work>| this.clone().cancel(r));
                    tonic::server::Grpc::new(ProstCodec::<WorkEnd, Work>::default())
                        .unary(method, request)
                        .await
                }
                DRIP => {
                    let method = tower::service_fn(move |r: Request<Drip>| this.clone().drip(r));
                    tonic::server::Grpc::new(ProstCodec::<Echo, Drip>::default())
                        .server_streaming(method, request)
                        .await
                }
                FILE => {
                    let method = tower::service_fn(move |_: Request<CountTo>| async {
                        let piece = Bytes::from(vec![7; load::PIECE]);
                        let pieces = (0..load::PIECES).map(move |number| {
                            Ok(Echo {
                                number,
                                body: piece.clone(),
                                ..Echo::default()
                            })
                        });
                        Ok::<_, Status>(Response::new(tokio_stream::iter(pieces)))
                    });
                    tonic::server::Grpc::new(ProstCodec::<Echo, CountTo>::default())
                        .server_streaming(method, request)
                        .await
                }
                EVENTS => {
                    let method = tower::service_fn(move |_: Request<CountTo>| async {
                        let batches = (0..load::EVENTS / load::BATCH).map(|n| Ok(load::batch(n)));
                        Ok::<_, Status>(Response::new(tokio_stream::iter(batches)))
                    });
                    tonic::server::Grpc::new(ProstCodec::<load::Batch, CountTo>::default())
                        .server_streaming(method, request)
                        .await
                }
                LARGE => {
                    let method =
                        tower::service_fn(move |r: Request<CountTo>| this.clone().large(r));
                    tonic::server::Grpc::new(ProstCodec::<Echo, CountTo>::default())
                        .unary(method, request)
                        .await
                }
                _ => Status::unimplemented("there is no such method").into_http(),
            })
        })
    }
}

/// The place of a request among those of its account. It travels with the request; the last copy frees it.
#[derive(Clone)]
struct Place(#[allow(dead_code, reason = "it is held, not read")] Arc<Permit>);

/// The limits of one served connection.
#[derive(Debug, Clone)]
pub struct Wire {
    pub streams: u32,
    pub windows: Windows,
    /// All fields of a request's head together; hyper takes 16 KiB without it, h2 alone 16 MiB.
    pub head: Option<u32>,
    /// How long a connection may live, and how long its last calls may then still take.
    pub session: Option<(Duration, Duration)>,
}

impl Wire {
    pub fn with_streams(streams: u32) -> Wire {
        Wire {
            streams,
            windows: Windows::for_requests(streams),
            head: None,
            session: None,
        }
    }

    /// For Dyno's helper.
    pub fn helper() -> Wire {
        Wire {
            head: Some(8 << 10),
            session: Some((Duration::from_secs(120), Duration::from_secs(5))),
            ..Wire::with_streams(16)
        }
    }
}

/// Serves one connection until it is gone or `end` comes.
///
/// tonic's server takes a stream of connections and never says that one has ended, so the connection itself says it (`gone`).
pub async fn serve(
    conn: (Conn, oneshot::Receiver<()>),
    service: Trial,
    streams: u32,
    end: impl Future<Output = ()>,
) -> Result<(), tonic::transport::Error> {
    serve_as(conn, service, Wire::with_streams(streams), end).await
}

/// [`serve`] with limits of its own.
pub async fn serve_as(
    (conn, gone): (Conn, oneshot::Receiver<()>),
    service: Trial,
    wire: Wire,
    end: impl Future<Output = ()>,
) -> Result<(), tonic::transport::Error> {
    let mut server = Server::builder();
    if let Some((age, grace)) = wire.session {
        server = server
            .max_connection_age(age)
            .max_connection_age_grace(grace);
    }
    let one = tokio_stream::once(Ok::<_, io::Error>(conn)).chain(tokio_stream::pending());
    server
        .accept_http1(false)
        .max_concurrent_streams(wire.streams)
        .http2_max_header_list_size(wire.head)
        .initial_stream_window_size(wire.windows.stream)
        .initial_connection_window_size(wire.windows.connection)
        .serve_with_incoming_shutdown(service, one, async {
            tokio::select! {
                _ = gone => {}
                () = end => {}
            }
        })
        .await
}

/// The calling end of one connection. After a break tonic asks for a new connection at the next call; it gets an error.
#[derive(Clone)]
pub struct Calls(tonic::client::Grpc<Channel>);

impl Calls {
    pub async fn on(conn: Conn) -> Result<Calls, tonic::transport::Error> {
        Calls::with(conn, Windows::for_streams(1000)).await
    }

    /// The planted fault: when the connection has ended, the next call makes another one out of `spare`.
    pub async fn that_connect_again(
        conn: Conn,
        spare: Conn,
    ) -> Result<Calls, tonic::transport::Error> {
        Calls::out_of(vec![spare, conn], Windows::for_streams(16)).await
    }

    pub async fn with(conn: Conn, windows: Windows) -> Result<Calls, tonic::transport::Error> {
        Calls::out_of(vec![conn], windows).await
    }

    /// Takes the connections from the end of `conns`.
    async fn out_of(conns: Vec<Conn>, windows: Windows) -> Result<Calls, tonic::transport::Error> {
        let once = Arc::new(Mutex::new(conns));
        let connect = tower::service_fn(move |_: http::Uri| {
            let conn = once.lock().unwrap_or_else(|p| p.into_inner()).pop();
            async move {
                conn.map(TokioIo::new)
                    .ok_or_else(|| io::Error::other("the connection has ended"))
            }
        });
        let channel = Endpoint::from_static("http://trial.invalid")
            .initial_stream_window_size(windows.stream)
            .initial_connection_window_size(windows.connection)
            .connect_with_connector(connect)
            .await?;
        Ok(Calls(tonic::client::Grpc::new(channel)))
    }

    async fn ready(&mut self) -> Result<(), Status> {
        self.0
            .ready()
            .await
            .map_err(|e| Status::unavailable(e.to_string()))
    }

    pub async fn echo(&mut self, message: Echo) -> Result<Echo, Status> {
        self.ready().await?;
        let codec = ProstCodec::<Echo, Echo>::default();
        let answer = self
            .0
            .unary(
                Request::new(message),
                PathAndQuery::from_static(ECHO),
                codec,
            )
            .await?;
        Ok(answer.into_inner())
    }

    /// Could the other end read (or write) the file?
    pub async fn touch(&mut self, path: &std::path::Path, write: bool) -> Result<bool, Status> {
        self.ready().await?;
        let asked = Touch {
            path: path.to_string_lossy().into(),
            write,
            could: false,
        };
        let codec = ProstCodec::<Touch, Touch>::default();
        let path = PathAndQuery::from_static(TOUCH);
        Ok(self
            .0
            .unary(Request::new(asked), path, codec)
            .await?
            .into_inner()
            .could)
    }

    /// Asks for the work and waits for its end.
    pub async fn work(&mut self, work: Work) -> Result<Ended, Status> {
        self.ready().await?;
        let codec = ProstCodec::<Work, WorkEnd>::default();
        let path = PathAndQuery::from_static(WORK);
        let end = self
            .0
            .unary(Request::new(work), path, codec)
            .await?
            .into_inner();
        Ok(match end.how {
            1 => Ended::Finished,
            2 => Ended::Cancelled,
            _ => Ended::NotKnown,
        })
    }

    /// Asks the work `id` to stop, and waits at most `limit` for what the `waiting` call then says. Only the worker says "cancelled".
    pub async fn cancel(
        &mut self,
        id: u64,
        waiting: &mut tokio::task::JoinHandle<Result<Ended, Status>>,
        limit: std::time::Duration,
    ) -> Ended {
        let asked = async {
            self.ready().await?;
            let codec = ProstCodec::<Work, WorkEnd>::default();
            let path = PathAndQuery::from_static(CANCEL);
            let work = Work {
                id,
                ..Work::default()
            };
            self.0.unary(Request::new(work), path, codec).await
        };
        let both = async { tokio::join!(asked, waiting) };
        // Whether the cancel itself got through doesn't matter: the first call's answer is the truth.
        match tokio::time::timeout(limit, both).await {
            Ok((_, Ok(Ok(ended)))) => ended,
            _ => Ended::NotKnown,
        }
    }

    /// Calls a method that changes something. `says`: what the request claims about its caller.
    pub async fn change(&mut self, says: Option<&str>) -> Result<(), Status> {
        self.ready().await?;
        let mut request = Request::new(Work::default());
        if let Some(says) = says {
            let says = says
                .parse()
                .map_err(|_| Status::invalid_argument("no such account"))?;
            request.metadata_mut().insert("account", says);
        }
        let codec = ProstCodec::<Work, WorkEnd>::default();
        let path = PathAndQuery::from_static(CANCEL);
        self.0.unary(request, path, codec).await.map(|_| ())
    }

    /// Calls a method by its path.
    pub async fn any(mut self, path: &'static str) -> Result<(), Status> {
        self.ready().await?;
        let codec = ProstCodec::<Echo, Echo>::default();
        let path = PathAndQuery::from_static(path);
        self.0
            .unary(Request::new(Echo::default()), path, codec)
            .await
            .map(|_| ())
    }

    pub async fn drip(&mut self, items: u64, size: u32) -> Result<Streaming<Echo>, Status> {
        self.ready().await?;
        let codec = ProstCodec::<Drip, Echo>::default();
        let path = PathAndQuery::from_static(DRIP);
        let answer = self
            .0
            .server_streaming(Request::new(Drip { items, size }), path, codec)
            .await?;
        Ok(answer.into_inner())
    }

    pub async fn file(&mut self) -> Result<Streaming<Echo>, Status> {
        self.ready().await?;
        let codec = ProstCodec::<CountTo, Echo>::default();
        let path = PathAndQuery::from_static(FILE);
        let answer = self
            .0
            .server_streaming(Request::new(CountTo::default()), path, codec)
            .await?;
        Ok(answer.into_inner())
    }

    pub async fn events(&mut self) -> Result<Streaming<load::Batch>, Status> {
        self.ready().await?;
        let codec = ProstCodec::<CountTo, load::Batch>::default();
        let path = PathAndQuery::from_static(EVENTS);
        let answer = self
            .0
            .server_streaming(Request::new(CountTo::default()), path, codec)
            .await?;
        Ok(answer.into_inner())
    }

    pub async fn large(&mut self, bytes: u64) -> Result<Echo, Status> {
        self.ready().await?;
        let codec = ProstCodec::<CountTo, Echo>::default();
        let path = PathAndQuery::from_static(LARGE);
        let answer = self
            .0
            .unary(Request::new(CountTo { last: bytes }), path, codec)
            .await?;
        Ok(answer.into_inner())
    }

    pub async fn count(&mut self, last: u64) -> Result<Streaming<Echo>, Status> {
        self.ready().await?;
        let codec = ProstCodec::<CountTo, Echo>::default();
        let answer = self
            .0
            .server_streaming(
                Request::new(CountTo { last }),
                PathAndQuery::from_static(COUNT),
                codec,
            )
            .await?;
        Ok(answer.into_inner())
    }
}
