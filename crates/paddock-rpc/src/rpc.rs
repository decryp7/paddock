//! gRPC on one connection. The messages and the service stand here as generated code would write them.

use crate::handover::{Conn, Who};
use bytes::Bytes;
use http::uri::PathAndQuery;
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::sync::{Barrier, Notify, oneshot};
use tokio_stream::StreamExt;
use tonic::body::Body;
use tonic::transport::{Channel, Endpoint, Server};
use tonic::{Request, Response, Status, Streaming};
use tonic_prost::ProstCodec;

const ECHO: &str = "/trial.Trial/Echo";
const COUNT: &str = "/trial.Trial/Count";
const TOUCH: &str = "/trial.Trial/Touch";
const DRIP: &str = "/trial.Trial/Drip";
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

    /// So that `streams` streams that nobody reads stop neither the others nor the connection.
    ///
    /// h2 counts up to 256 bytes for each small frame that waits unread, and ends the whole connection when that passes half of the connection's
    /// window. The smallest message has 5 bytes, so a full stream can cost about 50 times its window, and the window has to be twice that.
    pub fn for_streams(streams: u32) -> Windows {
        let stream = 65_535;
        let connection = (u64::from(stream) * u64::from(streams)).saturating_mul(100);
        Windows {
            stream,
            connection: u32::try_from(connection)
                .unwrap_or(u32::MAX)
                .min(Windows::MOST),
        }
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
    /// How many items `Drip` has given to tonic.
    pub dripped: Arc<AtomicU64>,
    pub ask_back: Option<AskBack>,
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

    /// Items that each travel in a frame of their own.
    async fn drip(
        self,
        request: Request<Drip>,
    ) -> Result<Response<impl futures_core::Stream<Item = Result<Echo, Status>> + Send>, Status>
    {
        let Drip { items, size } = request.into_inner();
        let body = Bytes::from(vec![7; size as usize]);
        let dripped = self.dripped;
        Ok(Response::new(tokio_stream::iter(1..=items).then(
            move |number| {
                let (body, dripped) = (body.clone(), dripped.clone());
                async move {
                    // tonic puts items that are ready together into one frame.
                    tokio::task::yield_now().await;
                    dripped.fetch_add(1, Ordering::SeqCst);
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

    fn call(&mut self, request: http::Request<Body>) -> Self::Future {
        let this = self.clone();
        Box::pin(async move {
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
                DRIP => {
                    let method = tower::service_fn(move |r: Request<Drip>| this.clone().drip(r));
                    tonic::server::Grpc::new(ProstCodec::<Echo, Drip>::default())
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

/// Serves one connection until it is gone or `end` comes.
///
/// tonic's server takes a stream of connections and never says that one has ended, so the connection itself says it (`gone`).
pub async fn serve(
    (conn, gone): (Conn, oneshot::Receiver<()>),
    service: Trial,
    streams: u32,
    end: impl Future<Output = ()>,
) -> Result<(), tonic::transport::Error> {
    let windows = Windows::for_streams(streams);
    let one = tokio_stream::once(Ok::<_, io::Error>(conn)).chain(tokio_stream::pending());
    Server::builder()
        .accept_http1(false)
        .max_concurrent_streams(streams)
        .initial_stream_window_size(windows.stream)
        .initial_connection_window_size(windows.connection)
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

    pub async fn with(conn: Conn, windows: Windows) -> Result<Calls, tonic::transport::Error> {
        let once = Arc::new(Mutex::new(Some(conn)));
        let connect = tower::service_fn(move |_: http::Uri| {
            let conn = once.lock().unwrap_or_else(|p| p.into_inner()).take();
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
