use super::*;
use crate::clock::FakeClock;
use std::cell::{Cell, RefCell};
use std::sync::Mutex;

/// A machine that shows one figure after the other; the last one stays.
struct Machine(Mutex<Vec<(Option<f64>, Option<u64>)>>);

impl Machine {
    fn now(&self) -> (Option<f64>, Option<u64>) {
        self.0.lock().unwrap()[0]
    }
}

impl LoadSource for Machine {
    fn load(&self) -> Option<[f64; 3]> {
        None
    }
    fn idle_percent(&self) -> Option<f64> {
        self.now().0
    }
    fn available_memory_mb(&self) -> Option<u64> {
        let mut all = self.0.lock().unwrap();
        let memory = all[0].1;
        // The memory is the last thing a look reads.
        if all.len() > 1 {
            all.remove(0);
        }
        memory
    }
}

/// Others: how often the line is taken, and how often work that goes first is seen.
#[derive(Default)]
struct Others {
    taken: Cell<u32>,
    first: Cell<u32>,
}

fn down(n: &Cell<u32>) -> bool {
    let left = n.get();
    n.set(left.saturating_sub(1));
    left > 0
}

impl Line for Others {
    fn front(&self) -> Front {
        if down(&self.taken) {
            Front::Taken
        } else {
            Front::Without("a test".into())
        }
    }
    fn first_waits(&self) -> bool {
        down(&self.first)
    }
    fn announce(&self) -> Announced {
        Announced::Held(None)
    }
}

const GB: u64 = 1024;

/// One wait on a machine that shows `seen`: how it ended, and what was said.
fn waits(seen: &[(Option<f64>, Option<u64>)], line: &Others, first: bool) -> (Room, Vec<String>) {
    let (machine, clock) = (Machine(Mutex::new(seen.to_vec())), FakeClock::at_secs(1));
    let said = RefCell::new(Vec::new());
    let world = World {
        load: &machine,
        clock: &clock,
        line,
        need: &|| 8 * GB,
        first,
        stopped: &|| false,
        say: &|l: &str| said.borrow_mut().push(l.to_string()),
    };
    let room = wait(&world, &Limits::default());
    (room, said.into_inner())
}

/// (idle, memory, need, others, time): what a step does.
#[test]
fn a_step_waits_only_while_the_machine_is_full() {
    let (much, calm) = (Some(64 * GB), Some(90.0));
    // One look says it: no wait, whoever cannot be read.
    for seen in [
        (calm, much),
        (Some(5.0), much),
        (Some(50.0), Some(8 * GB)),
        (None, much),
        (calm, None),
        (None, None),
    ] {
        let (room, said) = waits(&[seen], &Others::default(), false);
        assert_eq!(
            (room.late, room.why, said.len()),
            (None, None, 0),
            "{seen:?}"
        );
        assert!(room.waited < Duration::from_secs(1), "{seen:?} {room:?}");
        assert_eq!(room.seen.idle, seen.0);
    }
    // Full to the end: it starts after the longest wait and says every minute what is missing.
    for (seen, why, word) in [
        ((Some(4.9), much), Why::Processor(4.9), "every processor"),
        (
            (calm, Some(8 * GB - 1)),
            Why::Memory(8 * GB - 1),
            "8.0 GB of memory",
        ),
        ((None, Some(GB)), Why::Memory(GB), "1.0 GB of memory"),
    ] {
        let (room, said) = waits(&[seen], &Others::default(), false);
        assert_eq!(room.late, Some(why));
        let secs = room.waited.as_secs();
        assert!((600..=604).contains(&secs), "{secs}");
        assert_eq!(said.len(), 10, "{said:?}");
        assert!(said.iter().all(|l| l.contains(word)), "{said:?}");
        assert!(room.text().unwrap().contains(word), "{:?}", room.text());
    }
}

#[test]
fn a_short_peak_costs_one_long_look_and_a_waiter_starts_when_there_is_room() {
    let (full, calm) = ((Some(0.0), Some(64 * GB)), (Some(30.0), Some(64 * GB)));
    let (room, said) = waits(&[full, calm], &Others::default(), false);
    assert_eq!((room.waited.as_millis(), said.len()), (3250, 0));
    let (room, said) = waits(&[full, full, full, calm], &Others::default(), false);
    assert_eq!((room.waited.as_millis(), said.len()), (9250, 1));
    assert_eq!((room.late, room.service()), (None, Some("room-processor")));
    assert_eq!(
        room.text().unwrap(),
        "waited 9 s for room; other waiting steps are not seen: a test"
    );
}

/// The time behind others belongs to the longest wait, and work that goes first waits for nobody but the machine.
#[test]
fn others_and_work_that_goes_first() {
    let calm = [(Some(90.0), Some(64 * GB))];
    let others = |taken, first| Others {
        taken: Cell::new(taken),
        first: Cell::new(first),
    };
    let (room, _) = waits(&calm, &others(4, 0), false);
    assert_eq!(
        (room.why, room.waited.as_millis()),
        (Some(Why::Behind), 5000)
    );
    let (room, _) = waits(&calm, &others(0, 6), false);
    assert_eq!(
        (room.why, room.waited.as_millis()),
        (Some(Why::First), 6000)
    );
    let (room, _) = waits(&calm, &others(0, 6), true);
    assert_eq!((room.why, room.waited.as_millis()), (None, 250));
    let (room, _) = waits(&calm, &others(u32::MAX, 0), false);
    assert_eq!((room.late, room.waited.as_secs()), (Some(Why::Behind), 600));
}

/// Work that goes first comes while a step looks at a machine with room: the step lets it go first.
#[test]
fn work_that_goes_first_counts_also_when_it_comes_during_a_look() {
    struct Later<'a>(&'a FakeClock);
    impl Line for Later<'_> {
        fn front(&self) -> Front {
            Front::Without("a test".into())
        }
        fn first_waits(&self) -> bool {
            // It comes after the step was let through to its look, and has its room soon.
            (1..2000).contains(&self.0.passed().as_millis())
        }
        fn announce(&self) -> Announced {
            unreachable!("this one does not go first")
        }
    }
    let machine = Machine(Mutex::new(vec![(Some(90.0), Some(64 * GB))]));
    let clock = FakeClock::at_secs(1);
    let world = World {
        load: &machine,
        clock: &clock,
        line: &Later(&clock),
        need: &|| 8 * GB,
        first: false,
        stopped: &|| false,
        say: &|_| {},
    };
    let room = wait(&world, &Limits::default());
    assert_eq!((room.why, room.late), (Some(Why::First), None));
}

/// Somebody sets the clock of the machine while a step waits: that makes the longest wait neither longer nor shorter.
#[test]
fn a_wait_is_not_measured_by_the_time_of_day() {
    for to in [1, 9_000_000] {
        let machine = Machine(Mutex::new(vec![(Some(0.0), None)]));
        let clock = FakeClock::at_secs(1_000_000);
        let set = Cell::new(false);
        let world = World {
            load: &machine,
            clock: &clock,
            line: &Others::default(),
            need: &|| 8 * GB,
            first: false,
            stopped: &|| false,
            say: &|_| {
                if !set.replace(true) {
                    clock.set_secs(to);
                }
            },
        };
        let secs = wait(&world, &Limits::default()).waited.as_secs();
        assert!((600..=604).contains(&secs), "set to {to}: {secs} s");
    }
}

#[test]
fn a_waiter_that_is_told_to_stop_stops() {
    let (machine, clock) = (
        Machine(Mutex::new(vec![(Some(0.0), None)])),
        FakeClock::at_secs(1),
    );
    let from = clock.now_micros();
    let world = World {
        load: &machine,
        clock: &clock,
        line: &Others::default(),
        need: &|| 8 * GB,
        first: false,
        stopped: &|| clock.now_micros() > from + 20_000_000,
        say: &|_| {},
    };
    let room = wait(&world, &Limits::default());
    assert!(
        room.late.is_none() && room.waited < Duration::from_secs(21),
        "{room:?}"
    );
}

/// Whoever asks whether work that goes first waits holds that lock for a moment, and its first try can fall into it (CI run 12039).
#[test]
fn a_first_one_is_seen_also_when_somebody_looked_at_its_first_try() {
    let dir = tempfile::tempdir().unwrap();
    let line = Files::of(dir.path());
    let Front::Mine(Some(_front)) = line.front() else {
        panic!("nobody has it");
    };
    let asks = HeldLock::try_lock(Files::open(&line.first).unwrap(), Mode::Exclusive).unwrap();
    let asks = RefCell::new(Some(asks.expect("nobody has it")));
    let (rounds, seen) = (Cell::new(0), Cell::new(false));
    let machine = Machine(Mutex::new(vec![(Some(90.0), Some(64 * GB))]));
    let room = Ask {
        root: dir.path(),
        limits: Limits::default(),
        need: &|| 8 * GB,
        first: true,
        load: &machine,
        clock: &FakeClock::at_secs(1),
        // Asked once in each round, after the try.
        stopped: &|| {
            rounds.set(rounds.get() + 1);
            if asks.take().is_none() {
                seen.set(line.first_waits());
            }
            seen.get() || rounds.get() == 5
        },
        say: &|_| {},
    }
    .wait();
    assert_eq!((seen.get(), rounds.get()), (true, 2), "{room:?}");
    assert!(!line.first_waits(), "its wait is over");
}

/// What stands in the way of the lock can go while it waits. Until then the reason is said once, and never kept back.
#[test]
fn a_first_one_that_cannot_be_announced_says_so_and_tries_again() {
    for goes in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let line = Files::of(dir.path());
        std::fs::create_dir(&line.first).unwrap();
        let machine = Machine(Mutex::new(vec![(Some(0.0), Some(64 * GB))]));
        let clock = FakeClock::at_secs(1);
        let (said, seen) = (RefCell::new(Vec::new()), Cell::new(false));
        let room = Ask {
            root: dir.path(),
            limits: Limits::default(),
            need: &|| 8 * GB,
            first: true,
            load: &machine,
            clock: &clock,
            stopped: &|| {
                if goes && clock.passed() > Duration::from_secs(60) {
                    let _ = std::fs::remove_dir(&line.first);
                }
                seen.set(seen.get() || line.first_waits());
                false
            },
            say: &|l| said.borrow_mut().push(l.to_string()),
        }
        .wait();
        assert_eq!(seen.get(), goes, "{room:?}");
        let said = said.into_inner();
        let told = said.iter().filter(|l| l.contains("goes first")).count();
        assert_eq!(told, 1, "{said:?}");
        let text = room.text().unwrap();
        assert_eq!(text.contains("others never knew"), !goes, "{text}");
        assert!(matches!(room.unheard, Some(Unheard::NoLock(_))) != goes);
    }
}

/// The real files: one looks at a time, the right comes back when it is dropped, and work that goes first is seen while it waits.
#[test]
fn the_line_is_two_files_that_everyone_of_the_folder_shares() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (Files::of(dir.path()), Files::of(dir.path()));
    let Front::Mine(Some(held)) = one.front() else {
        panic!("nobody has it");
    };
    assert!(matches!(two.front(), Front::Taken));
    drop(held);
    assert!(matches!(two.front(), Front::Mine(Some(_))));
    assert!(!two.first_waits());
    let (a, b) = (one.announce(), one.announce());
    let held = |of: &Announced| matches!(of, Announced::Held(Some(_)));
    assert!(held(&a) && held(&b) && two.first_waits());
    drop(a);
    assert!(two.first_waits(), "the other one still waits");
    drop(b);
    assert!(!two.first_waits());
    // A folder that is a file: nobody else is seen, and nobody waits for that.
    let file = dir.path().join("file");
    std::fs::write(&file, "").unwrap();
    assert!(matches!(Files::of(&file).front(), Front::Without(_)));
}

#[test]
fn the_numbers_come_from_a_variable_then_the_settings_file_then_the_code() {
    let of = |vars: &[(&str, &str)], file: Option<&str>| {
        let get = |k: &str| vars.iter().find(|v| v.0 == k).map(|v| v.1.to_string());
        Limits::of(&get, file)
    };
    assert_eq!(of(&[], None), (Limits::default(), vec![]));
    let file =
        "wait_idle = 10\nwait_max = 60 # here\nwait_memory_gb = 1.5\n[other]\nwait_apart = 1\n";
    let (limits, wrong) = of(
        &[
            ("DEVKIT_RUN_WAIT_IDLE", "20"),
            ("DEVKIT_RUN_WAIT_LOOK", "1"),
        ],
        Some(file),
    );
    let want = Limits {
        idle: 20.0,
        // clock: data — the value read from the settings
        look: Duration::from_secs(1),
        memory_mb: 1536,
        // clock: data — the value read from the settings
        longest: Duration::from_secs(60),
        ..Limits::default()
    };
    assert_eq!((limits, wrong.len()), (want, 0));
    for bad in ["x", "-1", "NaN", "1e9", "\"5\""] {
        let (limits, wrong) = of(&[("DEVKIT_RUN_WAIT_IDLE", bad)], None);
        assert_eq!((limits, wrong.len()), (Limits::default(), 1), "{bad}");
    }
}

fn words(line: &str) -> Vec<String> {
    line.split(' ').map(String::from).collect()
}

/// The one table of the thread options, and of who waits.
#[test]
fn threads_go_where_the_command_takes_them() {
    for (line, want) in [
        ("cargo build", "cargo build --jobs=1"),
        (
            "cargo test -p a -- --test-threads 4",
            "cargo test --jobs=1 -p a -- --test-threads 4",
        ),
        (
            "cargo +nightly clippy -j 8 -p a",
            "cargo +nightly clippy --jobs=1 -p a",
        ),
        ("cargo check -j8", "cargo check --jobs=1"),
        (
            "cargo --locked doc --jobs 3 --jobs=4",
            "cargo --locked doc --jobs=1",
        ),
        (
            "cargo xwin clippy --target t",
            "cargo xwin clippy --jobs=1 --target t",
        ),
        (
            "cargo nextest run -p a",
            "cargo nextest run --build-jobs=1 --test-threads=1 -p a",
        ),
        (
            "cargo nextest run --build-jobs 9 -j 4 --test-threads=8 -- --x",
            "cargo nextest run --build-jobs=1 --test-threads=1 -- --x",
        ),
        (
            "cargo nextest archive",
            "cargo nextest archive --build-jobs=1",
        ),
        ("/x/cargo.exe build", "/x/cargo.exe build --jobs=1"),
        (
            "cargo -Zunstable --color never --config a=b build",
            "cargo -Zunstable --color never --config a=b build --jobs=1",
        ),
        (
            "cargo +nightly -C build --config=test check -p fuzz",
            "cargo +nightly -C build --config=test check --jobs=1 -p fuzz",
        ),
        (
            "cargo +stable xwin build --release",
            "cargo +stable xwin build --jobs=1 --release",
        ),
        (
            "cargo nextest --config-file run list --workspace",
            "cargo nextest --config-file run list --build-jobs=1 --workspace",
        ),
        (
            "playwright test --workers 4 a.spec",
            "playwright test --workers=1 a.spec",
        ),
        ("vitest run --maxWorkers=9", "vitest --maxWorkers=1 run"),
    ] {
        assert!(is_heavy(&words(line)), "{line}");
        assert_eq!(with_threads(&words(line), 1), Some(words(want)), "{line}");
    }
    assert_eq!(
        with_threads(&words("cargo build"), 6),
        Some(words("cargo build --jobs=6"))
    );
    for line in [
        // Another tool's subcommand: it waits as before, and is never given an option it may refuse (cargo-fuzz and cargo-deny do).
        "cargo fuzz build",
        "cargo +nightly fuzz build a -- -runs=1",
        "cargo deny --all-features --workspace check",
        "cargo mutants --in-diff d --timeout 9 test",
        "cargo tauri build",
        "cargo --an-unknown-option build",
        "npm run build",
        "npm test",
        "npm run test:tokens",
        "ng build",
    ] {
        assert!(
            is_heavy(&words(line)) && with_threads(&words(line), 1).is_none(),
            "{line}"
        );
    }
    for line in [
        "cargo fmt",
        "cargo metadata",
        "cargo xwin env",
        "cargo nextest --version",
        "git status",
        "npm ci",
        "bash -c x",
        "cargo",
        "cargo run -- build",
        "playwright install",
    ] {
        assert!(
            !is_heavy(&words(line)) && with_threads(&words(line), 1).is_none(),
            "{line}"
        );
    }
    assert_eq!(with_threads(&[], 1), None);
}

/// nextest's other names for the number of its tests, and what it refuses beside an archive.
#[test]
fn a_nextest_line_keeps_a_form_that_nextest_takes() {
    for (line, want) in [
        (
            "cargo nextest run --jobs 4 -p a",
            "cargo nextest run --build-jobs=1 --test-threads=1 -p a",
        ),
        (
            "cargo nextest run --jobs=4",
            "cargo nextest run --build-jobs=1 --test-threads=1",
        ),
        (
            "cargo nextest run --archive-file a.tar.zst",
            "cargo nextest run --test-threads=1 --archive-file a.tar.zst",
        ),
        (
            "cargo nextest run --archive-file=a.tar.zst -j 8",
            "cargo nextest run --test-threads=1 --archive-file=a.tar.zst",
        ),
    ] {
        let got = with_threads(&words(line), 1).map(|w| w.join(" "));
        assert_eq!(got.as_deref(), Some(want), "{line}");
    }
}
