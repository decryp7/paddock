//! The crash proof: a panic in a view, in a worker task, in a worker thread and while a dialog is open each leave a report (message,
//! place, thread, version, adapter, stack), end the program (no process stays), and the next start says what happened and starts with
//! the default layout. The program runs off the screen (the same harness as the pictures); this test starts itself as the child that
//! panics and as the child that starts again. `CRASH_PLANT=no-report` leaves the hook out of the child, which must turn the test red.

#[path = "../support/offscreen.rs"]
mod offscreen;

use gpui_trial::commands::ABOUT;
use offscreen::Offscreen;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

const KINDS: [&str; 4] = ["view", "worker", "thread", "dialog"];
/// A child that has not ended by itself in this time is stuck, and ours to end.
const LIMIT: Duration = Duration::from_secs(120);
const SAVED: &str = "SAVED-BEFORE-THE-CRASH";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--child") => child(&args[1], Path::new(&args[2])),
        Some("--restart") => restart(Path::new(&args[1])),
        _ => parent(),
    }
}

fn child(kind: &str, data: &Path) {
    if std::env::var("CRASH_PLANT").is_err() {
        gpui_trial::crash::install(data, "0.0.0-crash-test", |m| eprintln!("panic: {m}"));
    }
    let mut app = Offscreen::start_in(data, Rc::new(|_| {}), &[]);
    if kind == "dialog" {
        app.command(ABOUT);
    }
    app.cx.update(|cx| gpui_trial::crash::plant(kind, cx)).expect("the crash was planted");
    app.cx.run_until_parked();
    println!("STILL ALIVE after the planted panic");
}

fn restart(data: &Path) {
    let told = Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let t = told.clone();
    let _app = Offscreen::start_in(data, Rc::new(move |m| t.borrow_mut().push(m.to_string())), &[]);
    println!("TOLD {}", told.borrow().len());
    for m in told.borrow().iter() {
        println!("MESSAGE {}", m.replace('\n', " "));
    }
}

fn run(args: &[&str]) -> (Option<i32>, String, String) {
    let child = Command::new(std::env::current_exe().unwrap())
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the child starts");
    // A watcher thread waits on the child; this thread waits on the watcher with the limit (no polling, no sleep).
    let pid = child.id();
    let (send, got) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(child.wait_with_output());
    });
    let out = match got.recv_timeout(LIMIT) {
        Ok(out) => out.expect("the child's output is read"),
        Err(_) => {
            // Only the child started here is ended.
            let _ = Command::new("/bin/kill").arg(pid.to_string()).status();
            panic!("the child {args:?} did not end in {LIMIT:?}: stuck");
        }
    };
    let status = out.status;
    (status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn reports(data: &Path, suffix: &str) -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir(data) else { return vec![] };
    dir.filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("crash-") && n.ends_with(suffix)))
        .collect()
}

fn parent() {
    for kind in KINDS {
        let data = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("crash-{kind}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        let data_s = data.to_str().unwrap();

        let (code, out, err) = run(&["--child", kind, data_s]);
        assert!(!out.contains("STILL ALIVE"), "{kind}: the program went on after the panic\n{out}");
        assert_eq!(code, Some(101), "{kind}: the program must end with 101 by itself, got {code:?}\n{err}");
        let found = reports(&data, ".txt");
        assert_eq!(found.len(), 1, "{kind}: one crash report was expected in {}, found {found:?}\n{err}", data.display());
        let report = std::fs::read_to_string(&found[0]).unwrap();
        for need in ["message: planted: ", "where: ", "thread: ", "version: 0.0.0-crash-test", "adapter: ", "stack:"] {
            assert!(report.contains(need), "{kind}: the report lacks `{need}`:\n{report}");
        }
        assert!(report.lines().count() > 8, "{kind}: the stack is empty:\n{report}");
        if kind == "thread" {
            assert!(report.contains("thread: trial-worker"), "{kind}: the thread is not named:\n{report}");
        }

        // The layout the crashed run had saved (written now: the child's own start would have judged this text unreadable).
        std::fs::write(data.join("workbench-layout.json"), SAVED).unwrap();
        let (code, out, err) = run(&["--restart", data_s]);
        assert_eq!(code, Some(0), "{kind}: the next start failed\n{err}");
        assert!(out.contains("TOLD 1") && out.contains("ended unexpectedly"), "{kind}: the next start did not say what happened:\n{out}");
        assert_eq!(std::fs::read_to_string(data.join("workbench-layout.json.before-crash")).unwrap(), SAVED, "{kind}: the layout was not put aside");
        assert!(reports(&data, ".txt").is_empty() && reports(&data, ".txt.seen").len() == 1, "{kind}: the report was not marked as told");

        let (_, out, _) = run(&["--restart", data_s]);
        assert!(out.contains("TOLD 0"), "{kind}: the crash was told twice:\n{out}");
        println!("{kind}: report with message, place, thread, version, adapter and stack; exit 101; the next start told it once and put the layout aside");
        let _ = std::fs::remove_dir_all(&data);
    }
}
