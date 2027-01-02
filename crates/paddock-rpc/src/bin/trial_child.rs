//! The other end of the trial's tests. Standard input: one line with the endpoint and the token; its end ends this program.
//!
//! - `pair`: opens both connections, serves on one and calls on the other, until the app closes. Its own call is never answered; it prints how
//!   that call ended.
//! - `one`, `twice`: opens only the connection on which the app calls, or that one two times, and waits.
//! - `ends-with-app`: serves until the app closes.
//! - `ends-at-once`: the planted fault. It ends as soon as tonic says that the first answer is out.
//! - `worker`: opens both connections; its own call comes first, then it serves until the app closes.
//! - `locks-itself`: the same, and it locks itself before tokio starts. `locks-too-late`, the planted fault: after that.
//! - `app <pid>`: plays the app for the process `<pid>`. It prints endpoint and token, serves, and never answers. It prints `paired` when the child's
//!   call is here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a program for tests may stop at the first surprise"
)]

use paddock_ipc::Token;
use paddock_ipc::endpoint::{Listener, Stream};
use paddock_rpc::first::{Way, say};
use paddock_rpc::handover::{Conn, End, to_async};
use paddock_rpc::pair::accept;
use paddock_rpc::rpc::{Calls, Echo, Trial, serve};
use std::io::{BufRead, Read};
use std::time::Duration;

const FIRST: Duration = Duration::from_secs(60);

fn open(at: &str, token: &Token, way: Way) -> Stream {
    let mut stream = Stream::connect(at, FIRST).unwrap();
    say(&mut stream, token, way).unwrap();
    stream
}

fn opened(stream: Stream) -> (Conn, tokio::sync::oneshot::Receiver<()>) {
    Conn::new(to_async(stream, End::Opened).unwrap(), None)
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    if mode == "app" {
        return app(std::env::args().nth(2).unwrap().parse().unwrap());
    }
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).unwrap();
    // Debrief's starter sends its line as JSON.
    let line = serde_json::from_str::<String>(&line).unwrap_or(line);
    let (at, token) = line.trim_end().rsplit_once(' ').unwrap();
    let token = Token::from_hex(token).unwrap();
    let app_calls = open(at, &token, Way::AppCalls);
    let other = match mode.as_str() {
        "pair" | "worker" | "locks-itself" | "locks-too-late" => {
            Some(open(at, &token, Way::ChildCalls))
        }
        "twice" => Some(open(at, &token, Way::AppCalls)),
        _ => None,
    };
    if matches!(mode.as_str(), "one" | "twice") {
        return until_stdin_ends();
    }
    if mode == "locks-itself" {
        lock();
    }
    std::thread::spawn(|| {
        until_stdin_ends();
        std::process::exit(9);
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    if mode == "locks-too-late" {
        // One task on each of the two threads at the same time, so both have started.
        let both = std::sync::Arc::new(std::sync::Barrier::new(3));
        for _ in 0..2 {
            let both = both.clone();
            rt.spawn(async move { both.wait() });
        }
        both.wait();
        lock();
    }
    rt.block_on(async {
        let service = Trial::default();
        let answered = service.answered.clone();
        match mode.as_str() {
            "pair" => {
                let mut calls = Calls::on(opened(other.unwrap()).0).await.unwrap();
                let mine = tokio::spawn(async move { calls.echo(Echo::default()).await });
                let quiet = Trial::that_waits_for(tokio::sync::Semaphore::MAX_PERMITS);
                println!(
                    "served: {:?}",
                    serve(opened(app_calls), quiet, 1000, std::future::pending()).await
                );
                println!("my call: {:?}", mine.await.unwrap().map_err(|e| e.code()));
            }
            "worker" | "locks-itself" | "locks-too-late" => {
                let mut calls = Calls::on(opened(other.unwrap()).0).await.unwrap();
                calls.echo(Echo::default()).await.unwrap();
                serve(opened(app_calls), service, 16, std::future::pending())
                    .await
                    .unwrap();
            }
            "ends-with-app" => serve(opened(app_calls), service, 16, std::future::pending())
                .await
                .unwrap(),
            "ends-at-once" => serve(opened(app_calls), service, 16, answered.notified())
                .await
                .unwrap(),
            _ => panic!("what is {mode:?}?"),
        }
    });
    std::process::exit(0);
}

fn until_stdin_ends() {
    let mut rest = Vec::new();
    std::io::stdin().lock().read_to_end(&mut rest).unwrap();
}

fn app(child: u32) {
    let mut listener = Listener::bind().unwrap();
    let token = Token::random().unwrap();
    println!("{} {}", listener.name(), token.to_hex());
    let pair = accept(&mut listener, &token, Some(child), FIRST).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let (stream, caller) = pair.child_calls;
        let conn = Conn::new(to_async(stream, End::Accepted).unwrap(), Some(caller));
        let _mine =
            Calls::on(Conn::new(to_async(pair.app_calls.0, End::Accepted).unwrap(), None).0)
                .await
                .unwrap();
        let quiet = Trial::that_waits_for(tokio::sync::Semaphore::MAX_PERMITS);
        let here = quiet.arrived.clone();
        let served = tokio::spawn(serve(conn, quiet, 1000, std::future::pending()));
        while here.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        println!("paired");
        served.await.unwrap().unwrap();
    });
}

/// The lock of Debrief's own workers: no files, no network, no programs.
fn lock() {
    let notes = debrief_ipc::sandbox::lockdown(&debrief_ipc::sandbox::SandboxSpec::locked(), false)
        .unwrap();
    for note in notes {
        eprintln!("{}", note.log_line());
    }
}
