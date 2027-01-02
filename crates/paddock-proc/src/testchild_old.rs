//! Tiny child processes for the tests: the test binary itself, re-executed with a mode in the environment, so the
//! same helpers work on every OS and nothing outside the test run is started. Every mode ends by itself after
//! [`LIFETIME`] if a failing test never reaps it, so a broken run cannot leave processes behind.

#![allow(dead_code)]

use crate::ProcessId;
use std::io::Write;
use std::process::Command;
use std::time::Duration;

const MODE: &str = "PADDOCK_PROC_MODE";
/// A file a child creates when it has done its first work, the test's signal that it runs: [`Mode::Endless`] after its first block is in
/// the pipe, [`Mode::Tree`] and [`Mode::Leave`] after the line that names the grandchild's pid is. A [`Mode::Sleep`] child (the
/// grandchild too, it inherits the variable) writes `<file>.lived` when [`LIFETIME`] runs out: a test sees that nothing ended it.
const READY_FILE: &str = "PADDOCK_PROC_READY_FILE";
/// How many links a [`Chain`] still starts, the file that tells it to stop, and the second of the epoch at which it ends by itself.
const LEFT: &str = "PADDOCK_PROC_LEFT";
const STOP: &str = "PADDOCK_PROC_STOP";
const UNTIL: &str = "PADDOCK_PROC_UNTIL";
/// How many seconds a sleeper lives instead of [`LIFETIME`].
pub const LIVES: &str = "PADDOCK_PROC_LIVES";
/// When it is set, a sleeper prints a line ten times a second.
pub const PRINTS: &str = "PADDOCK_PROC_PRINTS";
/// Where a child writes its coverage: nowhere. Most tests end their child, and one that is ended while it writes at its own end leaves a cut
/// file, which fails the measurement of all crates (runs 9011 and 12570). This file is left out of the measurement.
pub const NO_PROFILE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };
/// A child never outlives this, whatever the test did.
const LIFETIME: Duration = Duration::from_secs(120);
/// Prefix of the lines a child prints (libtest prints its own banner on the same stream).
const PREFIX: &str = "CHILD:";

/// A shell that pauses itself and ends with 3 once it goes on: when the file `$GO` is there, or after 40 s.
#[cfg(unix)]
pub const PAUSES: &str = r#"(i=0; while [ ! -e "$GO" ] && [ $i -lt 400 ]; do sleep 0.1; i=$((i+1)); done; kill -CONT $$) &
kill -STOP $$
exit 3"#;

/// What the re-executed binary does.
#[derive(Clone, Copy)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // some modes are driven by Unix- or macOS-only tests
pub enum Mode {
    /// Wait for [`LIFETIME`].
    Sleep,
    /// Start a sleeping grandchild that shares the stdout pipe, print its pid, sleep. With the ready file set ([`with_ready_file`]) it
    /// creates it after printing the pid.
    Tree,
    /// Start a sleeping grandchild that shares the pipes, print its pid and exit at once. With the ready file set ([`with_ready_file`])
    /// it creates it after printing the pid, just before it exits.
    Leave,
    /// Write to stdout forever. With `PADDOCK_PROC_READY_FILE` set ([`endless_with_ready_file`]) it first writes one block, then creates
    /// that file.
    Endless,
    /// One link of a [`Chain`]: add a point to its file, start the next link, and end.
    Chain,
    /// Print the environment.
    PrintEnv,
    /// Print a line, then exit with code 3.
    Exit3,
    /// Work until the system has counted [`WORKED`] of processor time for it, then exit with code 3.
    Works,
    /// Write `CHILD:complaint` to stderr and exit with code 1 at once, reading nothing (a `git cat-file` outside a repository).
    Complain,
    /// Ignore SIGTERM, print `ready`, sleep (Unix).
    IgnoreTerm,
    /// Print `ready`, sleep; exits cleanly on SIGTERM (the default action).
    Polite,
    /// A request-and-answer server: for each line read on stdin print `CHILD:len <n>`, then the line's `n` bytes and a newline;
    /// the line `quiet` gets no answer, `exit` ends it, and the end of stdin ends it.
    Answer,
    /// Stop the programs named in `PADDOCK_STOP_IMAGES` in the folder `PADDOCK_STOP_DIR` with `installed::stop_all_here`,
    /// print the exit code, then `alive` and sleep (Windows): the stopper must survive its own folder being cleared.
    #[cfg(windows)]
    StopSelf,
    /// Touch [`FREED_BYTES`] of fresh pages, give them back the way mimalloc does (`MADV_FREE_REUSABLE`, they stay
    /// resident until the kernel needs them), print `ready`, sleep (macOS).
    Freed,
}

/// How much the [`Mode::Freed`] child touches and frees.
#[cfg(target_os = "macos")]
pub const FREED_BYTES: usize = 512 << 20;

/// How much processor time the [`Mode::Works`] child has used when it ends: several of the system's ticks, 10 ms on Linux and 16 ms on Windows.
/// A child that ends sooner than a tick may be counted with none at all.
pub const WORKED: Duration = Duration::from_millis(60);

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Sleep => "sleep",
            Mode::Tree => "tree",
            Mode::Leave => "leave",
            Mode::Endless => "endless",
            Mode::Chain => "chain",
            Mode::PrintEnv => "print_env",
            Mode::Exit3 => "exit3",
            Mode::Works => "works",
            Mode::Complain => "complain",
            Mode::IgnoreTerm => "ignore_term",
            Mode::Polite => "polite",
            Mode::Answer => "answer",
            #[cfg(windows)]
            Mode::StopSelf => "stop_self",
            Mode::Freed => "freed",
        }
    }
}

/// What makes this test binary a child.
pub const CHILD_ARGS: [&str; 4] = [
    "--exact",
    "testchild_old::helper_main",
    "--nocapture",
    "--test-threads=1",
];

/// A command that re-executes this test binary in `mode`.
pub fn child(mode: Mode) -> Command {
    child_of(
        &std::env::current_exe().expect("the test binary has a path"),
        mode,
    )
}

/// A command that runs `exe` (a copy of this test binary, for tests that need a program in a folder of their own) in `mode`.
pub fn child_of(exe: &std::path::Path, mode: Mode) -> Command {
    let mut c = crate::command(exe);
    c.args(CHILD_ARGS);
    c.env(MODE, mode.name());
    c.env("LLVM_PROFILE_FILE", NO_PROFILE);
    c
}

/// An [`Mode::Endless`] child that creates `ready` once its first block (smaller than any pipe buffer, so it needs no reader) is in the
/// pipe. A test gates the run's start on that file (`run_bounded_noting`'s callback returns before the run's timer starts), so a
/// timeout cannot pass while a slow start (Windows loads this whole test binary, antivirus scans it) still keeps the child from
/// writing: the timeout then ends a child that has written, whatever the load.
pub fn endless_with_ready_file(ready: &std::path::Path) -> Command {
    with_ready_file(Mode::Endless, ready)
}

/// A child of `mode` that creates `ready` once it has done its first work: [`Mode::Endless`] its first block, [`Mode::Tree`] and
/// [`Mode::Leave`] the line that names the grandchild's pid (already in the pipe, which needs no reader). A sleeper that lives out its
/// [`LIFETIME`] (nothing ended it) writes `<ready>.lived`: see [`lived_marker`].
pub fn with_ready_file(mode: Mode, ready: &std::path::Path) -> Command {
    let mut c = child(mode);
    c.env(READY_FILE, ready);
    c
}

/// A step whose programs each start the next one and end. The last of its [`LINKS`] stays and goes on adding points until it is told to stop,
/// 60 s at most, so a chain that was missed is seen without many programs.
pub struct Chain {
    /// Each link adds a point, the one that ends the chain by itself an `E`, and one that can't start the next an `X` with the reason.
    links: std::path::PathBuf,
    stop: std::path::PathBuf,
    until: u64,
}

/// The links of one chain. All chains of a test run together must stay under 10,000 starts, also when no end works: many starts broke
/// macOS's program checker for the whole Mac (27 December 2026). That is for one try of each test. A chain has one more program, the step itself or the last link.
const LINKS: usize = 280;
/// How many chains one test ends.
const ROUNDS: usize = 10;
/// The tests that call [`chains_end_whole`]. Each has a chain more, as its control. Count a new caller here.
const CHAIN_TESTS: usize = 3;
const _: () = assert!(CHAIN_TESTS * (ROUNDS + 1) * (LINKS + 2) < 10_000);

impl Chain {
    fn new(dir: &std::path::Path, name: &str) -> Chain {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        Chain {
            links: dir.join(name),
            stop: dir.join(format!("{name}.stop")),
            until: (now + paddock_testkit::HANG_GUARD / 5).as_secs(),
        }
    }

    /// Tells `first` how the chain goes on, and gives it the piped output that closes when no link is left.
    pub fn give(&self, first: &mut Command) {
        first
            .env(MODE, Mode::Chain.name())
            .env(READY_FILE, &self.links)
            .env(STOP, &self.stop)
            .env(UNTIL, self.until.to_string())
            .env(LEFT, LINKS.to_string())
            .envs(
                HOLDS
                    .get()
                    .then(|| ("MEASURE_HOLD", self.links.with_extension("held"))),
            )
            .stdout(std::process::Stdio::piped());
    }

    fn links(&self) -> u64 {
        std::fs::metadata(&self.links).map_or(0, |m| m.len())
    }

    /// How the chain ended when nobody ended it.
    fn own_end(&self) -> Option<String> {
        let links = std::fs::read_to_string(&self.links).unwrap();
        links.find(['E', 'X']).map(|at| links[at..].to_string())
    }
}

/// Ends [`ROUNDS`] chains while they run, and sees that nobody goes on once that is done. `start` starts one.
pub fn chains_end_whole(mut start: impl FnMut(&Chain) -> crate::Supervised) {
    // In a container nobody else may collect the links. They stay listed, and an end reads all of them before its first signal: with 12,000 it
    // took 6 s, and the chain was over by itself (run 12029).
    crate::own::become_child_subreaper();
    let dir = tempfile::tempdir().unwrap();
    let mut begin = |name: &str| {
        let chain = Chain::new(dir.path(), name);
        let mut step = start(&chain);
        let mut output = step.take_stdout().unwrap();
        // Read all the time: a link of a full pipe would wait.
        let reader = std::thread::spawn(move || std::io::copy(&mut output, &mut std::io::sink()));
        // The step's own two are collected by its end.
        let own = [step.group_leader(), step.process()].map(|id| id.unwrap().pid());
        let closed = std::thread::spawn(move || {
            while !reader.is_finished() {
                collect_group(own);
                // pace: how often the ended links are collected
                std::thread::sleep(Duration::from_millis(1));
            }
            collect_group(own);
            reader.join().unwrap()
        });
        paddock_testkit::wait_for("the chain to run", || (chain.links() > 1).then_some(()));
        (chain, step, closed)
    };
    // Whether the chain goes on from here. One link may have written while it was ended; a chain that was missed goes on past that.
    let on = |chain: &Chain, closed: &std::thread::JoinHandle<_>| {
        let then = chain.links();
        let goes_on = || chain.links() > then + 1;
        paddock_testkit::wait_for("the end of the chain, or its next links", || {
            (closed.is_finished() || goes_on()).then_some(())
        });
        goes_on()
    };
    let mut on_their_way = 0;
    for round in 0..ROUNDS {
        let (chain, mut step, closed) = begin(&round.to_string());
        let (before, asked) = (chain.links(), std::time::Instant::now());
        if HOLDS.get() {
            std::fs::write(chain.links.with_extension("held"), "").unwrap();
            paddock_testkit::wait_for("the refused start", || chain.own_end());
        }
        let left = step.kill();
        let took = asked.elapsed();
        println!(
            "round {round}: the end took {took:?}, from {before} links to {}",
            chain.links()
        );
        on_their_way += usize::from(chain.links() < LINKS as u64);
        let missed = on(&chain, &closed);
        std::fs::write(&chain.stop, "").unwrap();
        closed.join().unwrap().unwrap();
        assert!(
            !missed,
            "round {round}: goes on after its end, which said {left:?}"
        );
        assert_eq!(left, crate::Leftover::Nobody, "round {round}");
        assert_eq!(
            chain.own_end(),
            None,
            "round {round}: over before its end, which shows nothing"
        );
    }
    println!("{on_their_way} of {ROUNDS} chains were ended while they still started programs");
    // Positive control: a chain that nobody ends goes on until it is told to stop, and the same look sees it.
    // measure: nobody lets the control go on, so it has no hold.
    let held = HOLDS.replace(false);
    let (chain, mut step, closed) = begin("control");
    assert!(on(&chain, &closed), "{:?}", chain.own_end());
    std::fs::write(&chain.stop, "").unwrap();
    let end = paddock_testkit::wait_for("its own end", || chain.own_end());
    assert_eq!(end, "E");
    drop(step.kill());
    closed.join().unwrap().unwrap();
    if on_their_way == 0 && !held {
        paddock_testkit::not_measured!(
            "every chain had reached its last link before its end",
            "give `testchild::LINKS` more links and `ROUNDS` fewer rounds"
        );
    }
}

/// Linux: collects the ended orphans of a group, which are this process's since it became their reaper. `own` are the group's leader and the
/// child: a [`crate::Supervised`] holds them and wants their end itself.
fn collect_group(own: [u32; 2]) {
    #[cfg(target_os = "linux")]
    // A look that missed whoever is there finds them the next time.
    for id in crate::sys::group_pids(own[0]).unwrap_or_default() {
        if !own.contains(&id)
            && let Some(id) = crate::ProcessId::of(id)
        {
            crate::own::reap_zombie(id);
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _: [u32; 2] = own;
}

thread_local! {
    /// What the logger does on this thread after each line, as one does that uses this crate itself.
    pub static ON_LINE: std::cell::Cell<Option<fn()>> = const { std::cell::Cell::new(None) };
}

/// The log lines of this thread since the last call, each as `LEVEL text`. From the first call on they are kept.
pub fn log_lines() -> Vec<String> {
    use std::cell::RefCell;
    thread_local! {
        static LINES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }
    struct PerThread;
    impl log::Log for PerThread {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            let line = format!("{} {}", record.level(), record.args());
            // A thread that is ending has nobody left who asks.
            let _ = LINES.try_with(|l| l.borrow_mut().push(line));
            if let Ok(Some(ask)) = ON_LINE.try_with(std::cell::Cell::get) {
                ask();
            }
        }
        fn flush(&self) {}
    }
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| {
        log::set_logger(&PerThread).unwrap();
        log::set_max_level(log::LevelFilter::Trace);
    });
    LINES.take()
}

/// The payload of the lines a child printed.
pub fn lines(text: &str) -> Vec<&str> {
    // libtest starts the first line with "test name ... ", so the prefix is searched for, not required at the start.
    text.lines()
        .filter_map(|l| l.find(PREFIX).map(|i| &l[i + PREFIX.len()..]))
        .collect()
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{PREFIX}{line}");
    let _ = out.flush();
}

fn sleep_out() {
    let lives = std::env::var(LIVES).map_or(LIFETIME, |s| Duration::from_secs(s.parse().unwrap()));
    // clock: matter — a program that its test forgets must end by itself
    let until = std::time::Instant::now() + lives;
    let step = match std::env::var_os(PRINTS) {
        Some(_) => Duration::from_millis(100),
        None => lives,
    };
    while std::time::Instant::now() < until {
        std::thread::sleep(step);
        // Nobody may read it any more.
        let _ = writeln!(std::io::stdout(), "{PREFIX}still here");
    }
    // Nothing ended it in time: say so, for a test that asserts its limit really ended the tree.
    if let Some(ready) = std::env::var_os(READY_FILE) {
        let _ = std::fs::write(lived_marker(std::path::Path::new(&ready)), b"lived");
    }
}

/// The file a sleeper writes when it outlived [`LIFETIME`], for the ready file `ready` of its test.
pub fn lived_marker(ready: &std::path::Path) -> std::path::PathBuf {
    let mut name = ready.as_os_str().to_owned();
    name.push(".lived");
    name.into()
}

/// Each kind of command here comes from [`child_of`], and a child starts the next one through it too. The child is asked itself, so that a
/// profile path that came from this process would be seen; the control shows that the look sees one.
#[test]
fn a_child_does_not_write_into_the_coverage_of_the_tests() {
    let told = |c: Command| {
        // clock: matter — a test that hangs must end at last, and this one is red then
        let out = crate::run_bounded(c, crate::Limits::new(paddock_testkit::HANG_GUARD)).unwrap();
        let text = out.stdout().text().unwrap();
        let of_profile = |l: &&str| l.starts_with("LLVM_PROFILE_FILE=");
        lines(&text).into_iter().find(of_profile).map(str::to_owned)
    };
    let without = format!("LLVM_PROFILE_FILE={NO_PROFILE}");
    assert_eq!(told(child(Mode::PrintEnv)).as_ref(), Some(&without));
    let dir = tempfile::tempdir().unwrap();
    let ready = with_ready_file(Mode::PrintEnv, &dir.path().join("ready"));
    assert_eq!(told(ready).as_ref(), Some(&without));
    let mut control = child(Mode::PrintEnv);
    // In the test's own folder: under a coverage run this child does write it.
    let elsewhere = dir.path().join("elsewhere.profraw");
    control.env("LLVM_PROFILE_FILE", &elsewhere);
    let with = format!("LLVM_PROFILE_FILE={}", elsewhere.display());
    assert_eq!(told(control).unwrap(), with);
}

#[test]
fn helper_main() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    match mode.as_str() {
        "sleep" => sleep_out(),
        "tree" | "leave" => {
            let mut g = child(Mode::Sleep);
            let Ok(grandchild) = g.spawn() else { return };
            let id = ProcessId::of(grandchild.id()).expect("its start can be read");
            say(&format!("pid {} {}", id.pid(), id.started().as_micros()));
            // The test's signal that the pid line is in the pipe (a slow start, a loaded runner, comes before it, never after).
            if let Some(ready) = std::env::var_os(READY_FILE) {
                let _ = std::fs::write(ready, b"ready");
            }
            if mode == "tree" {
                sleep_out();
            }
        }
        "endless" => {
            let mut out = std::io::stdout().lock();
            let block = [b'x'; 4096];
            let first = std::env::var_os(READY_FILE).map(|ready| (ready, &block[..2048]));
            if let Some((ready, first)) = first {
                // silent: a reader that is gone ends the loop below; the test then reports a missing ready file
                let _ = out
                    .write_all(first)
                    .and_then(|()| out.flush())
                    .map(|()| std::fs::write(ready, b"ready"));
            }
            while out.write_all(&block).is_ok() {}
        }
        "chain" => {
            let number = |name| std::env::var(name).ok().and_then(|n| n.parse::<u64>().ok());
            let (left, until) = (number(LEFT).unwrap_or(0), number(UNTIL).unwrap_or(0));
            let over = || {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(u64::MAX, |d| d.as_secs());
                let told = std::env::var_os(STOP)
                    .is_none_or(|f| std::path::Path::new(&f).try_exists().unwrap());
                now >= until || told
            };
            let mark = |text: &str| {
                if let Some(links) = std::env::var_os(READY_FILE) {
                    let mut file = std::fs::File::options();
                    file.append(true).create(true);
                    // silent: the test counts the links
                    let _ = file
                        .open(links)
                        .and_then(|mut f| f.write_all(text.as_bytes()));
                }
            };
            // The last link stays.
            while left == 0 && !over() {
                mark(".");
                // pace: how often it says that it is there
                std::thread::sleep(Duration::from_millis(10));
            }
            if over() {
                mark("E");
                return;
            }
            mark(".");
            // measure: the second link holds before its start until the test has begun the end, and then tells what Windows told on 2 January.
            if let Some(held) =
                std::env::var_os("MEASURE_HOLD").filter(|_| left == LINKS as u64 - 1)
            {
                while !std::path::Path::new(&held).try_exists().unwrap() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let why = std::io::Error::from_raw_os_error(5);
                mark(&format!("X {why}"));
                return;
            }
            if let Err(why) = child(Mode::Chain).env(LEFT, (left - 1).to_string()).spawn() {
                mark(&format!("X {why}"));
            }
        }
        "print_env" => {
            for (k, v) in paddock_env::vars() {
                say(&format!("{k}={v}"));
            }
        }
        "exit3" => {
            say("bye");
            std::process::exit(3);
        }
        "works" => {
            use crate::ProcessSource;
            let enough = u64::try_from(WORKED.as_micros()).unwrap_or(u64::MAX);
            // One that cannot read itself ends at once, and the test says that the time is missing.
            let system = crate::OsSource::default();
            while system
                .cpu_micros(std::process::id())
                .is_some_and(|used| used < enough)
            {}
            std::process::exit(3);
        }
        "complain" => {
            eprintln!("CHILD:complaint");
            std::process::exit(1);
        }
        "ignore_term" => {
            #[cfg(unix)]
            crate::sys::ignore_sigterm();
            say("ready");
            sleep_out();
        }
        #[cfg(target_os = "macos")]
        "freed" => {
            crate::sys::touch_and_free(FREED_BYTES);
            say("ready");
            sleep_out();
        }
        #[cfg(windows)]
        "stop_self" => {
            let dir = std::env::var("PADDOCK_STOP_DIR").unwrap_or_default();
            let images: Vec<String> = std::env::var("PADDOCK_STOP_IMAGES")
                .unwrap_or_default()
                .split(',')
                .map(str::to_owned)
                .collect();
            let report = crate::installed::stop_all_here(
                std::path::Path::new(&dir),
                &images,
                &crate::installed::Bounds::default(),
            );
            say(&format!(
                "exit {} actions {}",
                report.exit_code(),
                report.actions.len()
            ));
            say("alive");
            sleep_out();
        }
        "polite" => {
            say("ready");
            sleep_out();
        }
        "answer" => {
            use std::io::BufRead;
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                match line.as_str() {
                    "quiet" => continue,
                    "exit" => break,
                    _ => {}
                }
                let mut out = std::io::stdout().lock();
                let _ = write!(out, "{PREFIX}len {}\n{line}\n", line.len());
                let _ = out.flush();
            }
        }
        _ => {}
    }
}

/// The process that a [`Mode::Tree`] or [`Mode::Leave`] child told of in `line`: its number and its start, read while its own parent held it.
pub(crate) fn told(line: &str) -> Option<ProcessId> {
    let (pid, start) = line.strip_prefix("pid ")?.trim().split_once(' ')?;
    let start = crate::StartTime::from_micros(start.parse().ok()?);
    Some(ProcessId::new(pid.parse().ok()?, start))
}

/// The [`told`] process in the whole output of such a child.
pub(crate) fn told_in(output: &str) -> Option<ProcessId> {
    lines(output).into_iter().find_map(told)
}

/// Whether `id` ends within a few seconds. A shared pipe reaches EOF when the last holder closes its files, which happens a
/// moment before the process shows as a zombie, so a check made right after EOF has to wait for that state (a deadline, not a sleep).
pub(crate) fn is_gone(id: ProcessId) -> bool {
    // clock: matter — a test that hangs must end at last, and this one is red then
    let end_at = std::time::Instant::now() + paddock_testkit::HANG_GUARD;
    while !id.has_ended() {
        if std::time::Instant::now() >= end_at {
            return false;
        }
        std::thread::yield_now();
    }
    true
}

thread_local! {
    /// measure: whether the chains of this test have the hold.
    pub static HOLDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// measure: the test as it was, with the hold.
#[test]
fn measure_the_old_test_with_a_refused_start() {
    HOLDS.set(true);
    chains_end_whole(|chain| {
        let mut first = child(Mode::Chain);
        chain.give(&mut first);
        crate::Supervised::spawn(first).unwrap()
    });
}
