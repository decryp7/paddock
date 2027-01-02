//! The other end of the trial's tests. Standard input: one line with the endpoint and the token; its end ends this program.
//!
//! - `pair`: opens both connections, serves on one and calls on the other, until the app closes. Its own call is never answered; it prints how
//!   that call ended.
//! - `one`, `twice`: opens only the connection on which the app calls, or that one two times, says "that was all" and waits.
//! - `asks <account>`: only calls. It prints what it was told: to a read, to a change, and to a change that claims to come from `<account>`.
//! - `ends-with-app`: serves until the app closes.
//! - `ends-at-once`: the planted fault. It ends as soon as tonic says that the first answer is out.
//! - `worker`: opens both connections; its own call comes first, then it serves until the app closes.
//! - `locks-itself`: the same, and it locks itself before tokio starts. `locks-too-late`, the planted fault: after that.
//! - `filters-first`, `filters-late`: the same pair on Linux with a filter in Landlock's place (see `refuse_files_on_this_thread`).
//! - `moves <stream> <connection>`: T7 with these windows. It reads the file and serves the events, and prints the seconds for the file and the most
//!   memory it needed. `moves-ours`: the same with our own frames.
//! - `few-files`, `few-files-gives-up`: a server that sets a low limit of open files for itself and uses them all up. It prints endpoint and token,
//!   then what its server says; each line on standard input frees them again. The second is the planted fault.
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
use paddock_rpc::pair::{Whose, accept};
use paddock_rpc::rpc::{Calls, Echo, Trial, serve};
use std::io::{BufRead, Read};
use std::time::Duration;

#[global_allocator]
static MEMORY: paddock_rpc::counted::Counted = paddock_rpc::counted::Counted;

/// The other program may be slow to start on a busy machine; that is no fault.
const FIRST: Duration = paddock_env::hang_guard::HANG_GUARD;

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
    #[cfg(unix)]
    if mode.starts_with("few-files") {
        return few_files(mode == "few-files-gives-up");
    }
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).unwrap();
    // Debrief's starter sends its line as JSON.
    let line = serde_json::from_str::<String>(&line).unwrap_or(line);
    let (at, token) = line.trim_end().rsplit_once(' ').unwrap();
    let token = Token::from_hex(token).unwrap();
    if mode == "asks" {
        return asks(open(at, &token, Way::ChildCalls));
    }
    let app_calls = open(at, &token, Way::AppCalls);
    let other = match mode.as_str() {
        "pair" | "worker" | "locks-itself" | "locks-too-late" | "filters-first"
        | "filters-late" => Some(open(at, &token, Way::ChildCalls)),
        "moves" | "moves-ours" => Some(open(at, &token, Way::ChildCalls)),
        "twice" => Some(open(at, &token, Way::AppCalls)),
        _ => None,
    };
    if matches!(mode.as_str(), "one" | "twice") {
        println!("that was all");
        return until_stdin_ends();
    }
    if mode.starts_with("moves") {
        return moves(&mode, app_calls, other.unwrap());
    }
    match mode.as_str() {
        "locks-itself" => lock(),
        "filters-first" => refuse_files_on_this_thread(),
        _ => {}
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
    if matches!(mode.as_str(), "locks-too-late" | "filters-late") {
        // One task on each of the two threads at the same time, so both have started.
        let both = std::sync::Arc::new(std::sync::Barrier::new(3));
        for _ in 0..2 {
            let both = both.clone();
            rt.spawn(async move { both.wait() });
        }
        both.wait();
        if mode == "filters-late" {
            refuse_files_on_this_thread();
        } else {
            lock();
        }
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
            "worker" | "locks-itself" | "locks-too-late" | "filters-first" | "filters-late" => {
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

fn moves(mode: &str, app_calls: Stream, child_calls: Stream) {
    use paddock_rpc::counted;
    use paddock_rpc::load::{Seen, receive_file, send_events};
    use paddock_rpc::rpc::Windows;
    use tokio_stream::StreamExt;
    let before = counted::begin();
    let (seen, took) = if mode == "moves-ours" {
        let out = std::thread::spawn(move || send_events(app_calls));
        let end = receive_file(child_calls);
        out.join().unwrap();
        end
    } else {
        let number = |n| std::env::args().nth(n).unwrap().parse().unwrap();
        let windows = Windows {
            stream: number(2),
            connection: number(3),
        };
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let served = tokio::spawn(serve(
                opened(app_calls),
                Trial::default(),
                16,
                std::future::pending(),
            ));
            let mut calls = Calls::with(opened(child_calls).0, windows).await.unwrap();
            let begun = std::time::Instant::now();
            let mut pieces = calls.file().await.unwrap();
            let mut seen = Seen::default();
            while let Some(piece) = pieces.next().await {
                seen.piece(&piece.unwrap().body);
            }
            let took = begun.elapsed();
            drop((pieces, calls));
            served.await.unwrap().unwrap();
            (seen, took)
        })
    };
    assert_eq!(seen, Seen::whole_file());
    println!("{} {}", took.as_secs_f64(), counted::most() - before);
    until_stdin_ends();
}

#[cfg(unix)]
fn few_files(gives_up: bool) {
    use paddock_rpc::helper::Helper;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let helper = Helper {
        gives_up,
        ..Helper::new(Trial::default())
    };
    let (said, stop) = (helper.said.clone(), helper.stop.clone());
    let listener = Listener::bind().unwrap();
    let token = Token::random().unwrap();
    println!("{} {}", listener.name(), token.to_hex());
    let handle = rt.handle().clone();
    let server = std::thread::spawn(move || helper.run(listener, &token, &handle));
    let mut limits = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: plain calls with a pointer to a local value; the limit is this program's own.
    #[allow(unsafe_code)]
    unsafe {
        assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limits), 0);
        limits.rlim_cur = 64;
        assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limits), 0);
    }
    let mut files = Vec::new();
    // Another thread may give one back for a moment, so this goes on until the server has met the fault.
    let heard = loop {
        files.extend(std::iter::from_fn(|| std::fs::File::open("/dev/null").ok()));
        if server.is_finished() {
            break "the server is gone".to_owned();
        }
        if let Some(first) = said.lock().unwrap().first() {
            break first.clone();
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    println!("{heard}");
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).unwrap();
    drop(files);
    println!("free again");
    until_stdin_ends();
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    println!(
        "the server: {:?}",
        server.join().unwrap().map_err(|e| e.raw_os_error())
    );
}

fn asks(stream: Stream) {
    let claimed = std::env::args().nth(2).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut calls = Calls::on(opened(stream).0).await.unwrap();
        println!(
            "read: {:?}",
            calls
                .echo(Echo::default())
                .await
                .map(|e| e.account)
                .map_err(|e| e.code())
        );
        println!(
            "change: {:?}",
            calls.change(None).await.map_err(|e| e.code())
        );
        println!(
            "claimed: {:?}",
            calls.change(Some(&claimed)).await.map_err(|e| e.code())
        );
    });
}

fn until_stdin_ends() {
    let mut rest = Vec::new();
    std::io::stdin().lock().read_to_end(&mut rest).unwrap();
}

fn app(child: u32) {
    let mut listener = Listener::bind().unwrap();
    let token = Token::random().unwrap();
    println!("{} {}", listener.name(), token.to_hex());
    let pair = accept(&mut listener, &token, Whose::Child(child), FIRST).unwrap();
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

/// A stand-in for Landlock where the system has it switched off: this thread and those it starts from now on can't open files. Threads that run
/// already still can, as with Landlock. Debrief's own filter goes to all threads and so can't show that.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn refuse_files_on_this_thread() {
    use libc::{BPF_ABS, BPF_JEQ, BPF_JMP, BPF_K, BPF_LD, BPF_RET, BPF_W, sock_filter};
    let line = |code: u32, jt, k| sock_filter {
        code: code as u16,
        jt,
        jf: 0,
        k,
    };
    // The number of the call stands at the start of what the filter sees.
    let mut program = vec![line(BPF_LD | BPF_W | BPF_ABS, 0, 0)];
    for call in [libc::SYS_openat, libc::SYS_openat2] {
        let refuse = libc::SECCOMP_RET_ERRNO | libc::EACCES as u32;
        program.push(sock_filter {
            jf: 1,
            ..line(BPF_JMP | BPF_JEQ | BPF_K, 0, call as u32)
        });
        program.push(line(BPF_RET | BPF_K, 0, refuse));
    }
    program.push(line(BPF_RET | BPF_K, 0, libc::SECCOMP_RET_ALLOW));
    let filter = libc::sock_fprog {
        len: program.len() as u16,
        filter: program.as_mut_ptr(),
    };
    // SAFETY: documented arguments, and `filter` points at `program`, which lives until after the calls.
    unsafe {
        assert_eq!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), 0);
        let set = libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER,
            &raw const filter,
        );
        assert_eq!(set, 0, "{}", std::io::Error::last_os_error());
    }
}

#[cfg(not(target_os = "linux"))]
fn refuse_files_on_this_thread() {
    panic!("only Linux has a lock for single threads");
}
