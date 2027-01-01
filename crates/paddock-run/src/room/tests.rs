use super::*;
use crate::clock::FakeClock;
use std::cell::{Cell, RefCell};
use std::sync::Mutex;

/// A machine that shows one share of idle time after the other, one for each look; the last one stays.
struct Machine {
    idle: Mutex<Vec<Option<f64>>>,
    asked: Mutex<u32>,
}

impl Machine {
    fn shows(idle: &[Option<f64>]) -> Machine {
        Machine {
            idle: Mutex::new(idle.to_vec()),
            asked: Mutex::new(0),
        }
    }
}

impl LoadSource for Machine {
    fn load(&self) -> Option<[f64; 3]> {
        None
    }
    fn idle_percent(&self) -> Option<f64> {
        let (mut all, mut asked) = (self.idle.lock().unwrap(), self.asked.lock().unwrap());
        *asked += 1;
        // A look asks twice: the first time only begins the time that it is about.
        if asked.is_multiple_of(2) && all.len() > 1 {
            all.remove(0)
        } else {
            all[0]
        }
    }
}

/// One wait on a machine that shows `seen`, with pauses that `random` decides: how it ended, and what was said.
fn waits(seen: &[Option<f64>], random: f64) -> (Room, Vec<String>) {
    let said = RefCell::new(Vec::new());
    let world = World {
        load: &Machine::shows(seen),
        clock: &FakeClock::at_secs(1),
        turn: &Turn::default(),
        random: &|| random,
        stopped: &|| false,
        say: &|l: &str| said.borrow_mut().push(l.to_string()),
    };
    let room = wait(&world, &Limits::default());
    (room, said.into_inner())
}

/// The rule: (room now, room at the look before, seconds waited) and what follows with a longest wait of 600 s.
#[test]
fn a_step_starts_after_two_looks_that_found_room_or_at_the_end_of_the_longest_wait() {
    for (free, before, secs, want) in [
        (true, true, 1, Next::Start),
        (true, true, 600, Next::Start),
        (true, false, 1, Next::Again),
        (true, false, 599, Next::Again),
        (true, false, 600, Next::Start),
        (false, true, 1, Next::Again),
        (false, false, 1, Next::Again),
        (false, false, 599, Next::Again),
        (false, true, 600, Next::Late),
        (false, false, 600, Next::Late),
    ] {
        // clock: data — the times of the table
        let (waited, longest) = (Duration::from_secs(secs), Duration::from_secs(600));
        let got = next(free, before, waited, longest);
        assert_eq!(got, want, "{free} {before} {secs}");
    }
}

/// What the looks show, one after the other; how long it waits in ms, how often it looks, and what was in the way last.
#[test]
fn a_step_waits_only_while_the_machine_is_full() {
    let (full, calm) = (Some(0.0), Some(30.0));
    for (seen, ms, looks, why) in [
        // Two short looks and a pause of 3 s between them.
        (&[calm][..], 3500, 2, None),
        (&[Some(5.0)], 3500, 2, None),
        // What cannot be read holds nobody up.
        (&[None], 3500, 2, None),
        // A short peak costs one long look.
        (&[full, calm], 6500, 2, None),
        // Another program started in the pause: the next look is a long one again, and two in a row have to find room.
        (&[calm, full, full, calm, calm], 12_750, 4, full),
        (&[full, full, full, calm], 12_500, 4, full),
    ] {
        let (room, said) = waits(seen, 0.5);
        let got = (room.waited.as_millis(), room.looks, room.why, room.late);
        assert_eq!(got, (ms, looks, why.map(Why::Processor), None), "{seen:?}");
        assert_eq!(said.len(), usize::from(why.is_some()), "{seen:?} {said:?}");
    }
    // Full to the end: it starts after the longest wait and says every minute what is missing.
    let (room, said) = waits(&[Some(4.9)], 0.5);
    assert_eq!(room.late, Some(Why::Processor(4.9)));
    let secs = room.waited.as_secs();
    assert!((600..=604).contains(&secs), "{secs}");
    assert_eq!(said.len(), 10, "{said:?}");
    let word = "every processor is in use (5 % idle)";
    assert!(said.iter().all(|l| l.contains(word)), "{said:?}");
    assert!(room.text().unwrap().contains(word), "{:?}", room.text());
}

/// Two programs that looked at the same moment look again at different ones.
#[test]
fn the_pause_is_a_fifth_of_the_longest_up_to_all_of_it() {
    for (random, ms) in [(0.0, 1500), (0.5, 3500), (1.0, 5500)] {
        let (room, _) = waits(&[Some(90.0)], random);
        assert_eq!(room.waited.as_millis(), ms, "{random}");
    }
    let drawn: Vec<f64> = (0..16).map(|_| random()).collect();
    assert!(drawn.iter().all(|r| (0.0..=1.0).contains(r)), "{drawn:?}");
    assert!(drawn.iter().any(|r| *r != drawn[0]), "{drawn:?}");
}

/// What a step says and records of its wait.
#[test]
fn a_wait_names_what_was_in_the_way() {
    let of = |secs, why, late, idle| {
        let room = Room {
            // clock: data — what a made-up wait says it took
            waited: Duration::from_secs(secs),
            looks: 2,
            idle,
            why,
            late,
        };
        (room.service(), room.text().unwrap_or_default())
    };
    let (calm, full, behind) = (Some(30.0), Some(Why::Processor(0.0)), Some(Why::Behind));
    for (got, service, text) in [
        (of(0, None, None, calm), None, ""),
        (
            of(3, None, None, calm),
            None,
            "paused 3 s between its two looks at the machine",
        ),
        (
            of(9, full, None, calm),
            Some("room-processor"),
            "waited 9 s for room; last in the way: every processor is in use (0 % idle)",
        ),
        (
            of(600, behind, behind, calm),
            Some("room-behind"),
            "no room after 600 s: another step of this program looks for room",
        ),
        (of(0, None, None, None), None, "processor idle not measured"),
    ] {
        assert_eq!(got, (service, text.to_string()));
    }
}

/// A step that has not got the turn of its program does not look, and the time behind the other one belongs to the longest wait.
#[test]
fn the_steps_of_one_program_look_one_at_a_time() {
    for (held, ms, looks, late) in [(5, 9000, 2, None), (9999, 600_000, 0, Some(Why::Behind))] {
        let (clock, turn) = (FakeClock::at_secs(1), Turn::default());
        let other = RefCell::new(turn.take());
        assert!(other.borrow().is_some() && turn.take().is_none());
        let world = World {
            load: &Machine::shows(&[Some(90.0)]),
            clock: &clock,
            turn: &turn,
            random: &|| 0.5,
            stopped: &|| {
                if clock.passed() >= Duration::from_secs(held) {
                    other.take();
                }
                false
            },
            say: &|_| {},
        };
        let room = wait(&world, &Limits::default());
        let got = (room.waited.as_millis(), room.looks, room.why, room.late);
        assert_eq!(got, (ms, looks, Some(Why::Behind), late));
        assert_eq!(
            turn.take().is_some(),
            late.is_none(),
            "who started gives the turn back"
        );
    }
}

/// The turn is the one of the program around the step: all its steps have it, and another program does not.
#[test]
fn a_step_takes_the_turn_of_the_program_that_runs_it() {
    use crate::launch::LogFile;
    use crate::program::{Around, Job, job};
    use crate::runner::{Given, RunOpts};
    let dir = tempfile::tempdir().unwrap();
    let env = [
        ("HOME", dir.path().display().to_string()),
        ("USERPROFILE", dir.path().display().to_string()),
        ("DEVKIT_RUN_WAIT_IDLE", "0".into()),
        // clock: expires — the longest wait behind the other step
        ("DEVKIT_RUN_WAIT_MAX", "0.2".into()),
    ];
    let env = std::collections::HashMap::from(env.map(|(k, v)| (k.to_string(), v)));
    let program = || Around {
        state: Some(dir.path().join("state")),
        ..Around::default()
    };
    let (push, other) = (program(), program());
    let held = push.turn.take().unwrap();
    let says = |around: &Around, name: &str| {
        let kept = dir.path().join(name);
        let step = Job {
            name,
            given: Given {
                argv: crate::safe::Argv::new(["vitest", "run"]),
                command: Box::new(|_| paddock_proc::command("true")),
                target: std::sync::Arc::new(LogFile::new(std::fs::File::create(&kept).unwrap())),
                started: None,
            },
            opts: RunOpts::default(),
            row: None,
        };
        job(step, around, &env, &|| None);
        let said = std::fs::read_to_string(kept).unwrap();
        said.contains("another step of this program looks for room")
    };
    // Each row may get a copy of it.
    let behind = [says(&push, "one"), says(&push.clone(), "two")];
    assert_eq!((behind, says(&other, "other")), ([true; 2], false));
    drop(held);
    assert!(!says(&push, "three"));
}

/// Somebody sets the clock of the machine while a step waits: that makes the longest wait neither longer nor shorter.
#[test]
fn a_wait_is_not_measured_by_the_time_of_day() {
    for to in [1, 9_000_000] {
        let clock = FakeClock::at_secs(1_000_000);
        let set = Cell::new(false);
        let world = World {
            load: &Machine::shows(&[Some(0.0)]),
            clock: &clock,
            turn: &Turn::default(),
            random: &|| 0.5,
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
    let clock = FakeClock::at_secs(1);
    let from = clock.now_micros();
    let world = World {
        load: &Machine::shows(&[Some(0.0)]),
        clock: &clock,
        turn: &Turn::default(),
        random: &|| 0.5,
        stopped: &|| clock.now_micros() > from + 20_000_000,
        say: &|_| {},
    };
    let room = wait(&world, &Limits::default());
    assert!(
        room.late.is_none() && room.waited < Duration::from_secs(21),
        "{room:?}"
    );
}

#[test]
fn the_numbers_come_from_a_variable_then_the_settings_file_then_the_code() {
    let of = |vars: &[(&str, &str)], file: Option<&str>| {
        let get = |k: &str| vars.iter().find(|v| v.0 == k).map(|v| v.1.to_string());
        Limits::of(&get, file)
    };
    assert_eq!(of(&[], None), (Limits::default(), vec![]));
    let file = "wait_idle = 10\nwait_max = 60 # here\nwait_pause = 1.5\n[other]\nwait_look = 9\n";
    let (limits, wrong) = of(&[("DEVKIT_RUN_WAIT_IDLE", "20")], Some(file));
    let want = Limits {
        idle: 20.0,
        // clock: data — the value read from the settings
        pause: Duration::from_millis(1500),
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
        (
            "cargo install cargo-x --locked",
            "cargo install --jobs=1 cargo-x --locked",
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
        // Another tool's subcommand: it waits as before, and is never given an option it may refuse (cargo-fuzz does).
        "cargo fuzz build",
        "cargo +nightly fuzz build a -- -runs=1",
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
        // It reads the lock file and compiles nothing.
        "cargo deny --all-features --workspace check",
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
