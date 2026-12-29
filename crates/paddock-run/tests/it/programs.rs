//! The record of the programs a step ran (`paddock_run::programs`): the sample files read back as they were written, and every
//! broken form of them is refused or "not whole", with its reason. The samples are written by [`samples`] with the functions a launcher uses;
//! text is edited by hand only to damage it.

use paddock_proc::{ProcessId, StartTime};
use paddock_run::mask::Secrets;
use paddock_run::programs::read::*;
use paddock_run::programs::*;
use paddock_run::timefmt::{parse_rfc3339_micros, rfc3339_micros};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::path::Path;

const LINUX: &str = include_str!("../fixtures/programs/linux.clef");
const SECOND: &str = include_str!("../fixtures/programs/linux-second.clef");
const WINDOWS: &str = include_str!("../fixtures/programs/windows.clef");
const MACOS: &str = include_str!("../fixtures/programs/macos.clef");
const FACTS: &str = include_str!("../fixtures/programs/facts.clef");

fn id(text: &str) -> Id {
    Id::new(text).unwrap_or_else(|| panic!("{text}"))
}

/// The step of a file named by the ids of its first own line that can be read.
fn read(text: &str) -> Result<StepRecord, String> {
    let own = |l: &Line| !l.place.span.is_program();
    let first = text
        .lines()
        .find_map(|l| Line::parse(l.as_bytes()).ok().filter(own));
    let (trace, span) = first.map_or((id("t"), Span::step(process(1), 1)), |l| {
        (l.place.trace, l.place.span)
    });
    read_step(&trace, &span, text.as_bytes())
}

fn step(text: &str) -> StepRecord {
    read(text).expect("a record of this version")
}

/// A writer of records for the tests. It makes every id, name, title and count with the functions a launcher uses, so a rule the contract
/// leaves open shows here too; text is written by hand only to damage it.
struct Writer {
    launcher: ProcessId,
    place: Place,
    room: Room,
    about: About,
    file: String,
}

/// The process `pid` of the samples. Every reader of a process gets the same start.
fn process(pid: u32) -> ProcessId {
    ProcessId::new(pid, StartTime::from_micros(at(0.0) + u64::from(pid)))
}

/// Seconds after the samples' first moment.
fn at(secs: f64) -> u64 {
    parse_rfc3339_micros("2026-12-23T10:00:00.000250Z").unwrap() + (secs * 1e6) as u64
}

fn named(program: &str, process: ProcessId) -> Start {
    let listed = |n: &str| {
        [
            "cargo",
            "cargo-nextest",
            "makensis",
            "node",
            "npm",
            "sccache",
        ]
        .contains(&n)
    };
    Start {
        program: Program::of(program, listed),
        process,
    }
}

impl Writer {
    /// The first step of the launcher `launcher`, below the step of the launcher around it.
    fn new(
        trace: &str,
        job: Option<&str>,
        launcher: u32,
        step: &str,
        outer: Option<&Writer>,
    ) -> Writer {
        let place = Place {
            trace: id(trace),
            span: Span::step(process(launcher), 1),
            parent: outer.map(|o| o.place.span.clone()),
            job: job.map(|j| Title::given(Some(j))),
            step: Title::given(Some(step)),
        };
        Writer {
            launcher: process(launcher),
            place,
            room: Room::default(),
            about: About {
                host: Some(Host {
                    os: Version::new("linux-24.04"),
                    cores: Ok(16),
                    memory_bytes: Ok(64 << 30),
                }),
                ..About::default()
            },
            file: String::new(),
        }
    }

    fn line(&mut self, secs: f64, place: Place, event: Event) -> bool {
        let line = Line {
            at: at(secs),
            place,
            event,
        };
        let text = line.text();
        let taken = self.room.takes(&line, &text);
        if taken {
            self.file += &(text + "\n");
        }
        taken
    }

    /// A line of the step itself.
    fn own(&mut self, secs: f64, event: Event) -> bool {
        self.line(secs, self.place.clone(), event)
    }

    fn begin(&mut self, secs: f64, program: &str, pid: u32, kind: Work) -> bool {
        self.begin_as(secs, program, process(pid), kind)
    }

    fn begin_as(&mut self, secs: f64, program: &str, command: ProcessId, kind: Work) -> bool {
        self.own(
            secs,
            Event::StepStart(named(program, command), kind, self.about.clone()),
        )
    }

    /// A program the step's command started, or its end.
    fn program(&mut self, secs: f64, process: ProcessId, event: Event) -> bool {
        let place = self.place.program(process, &self.place.span);
        self.line(secs, place, event)
    }

    fn starts(&mut self, secs: f64, program: &str, process: ProcessId) -> bool {
        self.program(secs, process, Event::ProgramStart(named(program, process)))
    }

    fn ends(&mut self, secs: f64, process: ProcessId, end: End) -> bool {
        self.program(secs, process, Event::ProgramEnd(end))
    }

    fn fact(&mut self, fact: FactLine) -> bool {
        let line = fact.at_place(self.place.clone());
        self.own((line.at - at(0.0)) as f64 / 1e6, line.event)
    }

    /// `step.end` and `record.end`; both always have room.
    fn close(&mut self, secs: f64, end: End) -> &str {
        assert!(self.own(secs, Event::StepEnd(end)) && self.own(secs, self.room.end()));
        assert!(self.file.len() <= WAITING, "{}", self.file.len());
        &self.file
    }

    /// Puts the file where a launcher puts it.
    fn save(&self, folder: &Path) {
        let file = file_of(folder, &self.place.trace, &self.place.span);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, &self.file).unwrap();
    }

    fn read(&self) -> StepRecord {
        read_step(&self.place.trace, &self.place.span, self.file.as_bytes())
            .expect("a record of this version")
    }
}

/// An end that ran `ms` with a second between its looks.
fn end(left: Left, outcome: Outcome, ms: u64, used: Used) -> End {
    let n = ms / 1000;
    let judge = Judge {
        found: Ok(Judged::Alive),
        due: n,
        looks: n,
        not_measured: 0,
    };
    End {
        left,
        outcome,
        duration_ms: ms,
        used,
        looks: Looks {
            taken: n,
            not_measured: 0,
        },
        judge,
    }
}

fn used([cpu, idle, peak, read, written, output, quiet]: [u64; 7], sign: Sign) -> Used {
    Used {
        cpu_ms: Ok(cpu),
        idle_ms: Ok(idle),
        peak_bytes: Ok(peak),
        read_bytes: Ok(read),
        written_bytes: Ok(written),
        output_bytes: Ok(output),
        longest_quiet_ms: Ok(quiet),
        last_sign: Ok(sign),
    }
}

/// A short program that ended well.
fn fine() -> End {
    end(
        Left::Code(0),
        Outcome::Ok,
        2_000,
        used([1_500, 0, 1 << 20, 10, 20, 30, 100], Sign::Cpu),
    )
}

fn facts() -> [FactLine; 5] {
    let reuse = |key, kind, answer| {
        Fact::Reuse(Reuse {
            key: Key::new(key).unwrap(),
            kind: Slug::new(kind).unwrap(),
            answer,
        })
    };
    [
        reuse(
            "00000000000000aa",
            "test-result",
            ReuseAnswer::Hit(Some(id("ci-11990-1-crates"))),
        ),
        reuse(
            "00000000000000bb",
            "tree",
            ReuseAnswer::Miss(MissReason::NoRecord),
        ),
        Fact::Service(Service {
            service: Slug::new("package-registry").unwrap(),
            tries: 2,
            duration_ms: 1_840,
            answer: Answer::Status(200),
        }),
        Fact::Build(Build {
            program: named("cargo", process(1)).program,
            built: Ok(34),
            fresh: Err(Unread::NotOffered),
            from_cache: Err(Unread::NotOffered),
            stale: Ok(Stale::Source),
        }),
        Fact::Output(Made::File {
            file: FileName::new("Demo App_1.0.0_x64-setup.exe").unwrap(),
            bytes: Ok(5_242_880),
            sha256: Ok(Key::new(&"0f".repeat(32)).unwrap()),
        }),
    ]
    .into_iter()
    .zip(6u8..)
    .map(|(fact, secs)| FactLine {
        at: at(secs.into()),
        fact,
    })
    .collect::<Vec<_>>()
    .try_into()
    .unwrap()
}

/// The samples: a step on Linux with every kind of line; one that failed; a landing's step on macOS that was silent; a crash on Windows.
fn samples() -> [(&'static str, String); 5] {
    let [hit, miss, service, build, output] = facts();
    let mut linux = Writer::new("ci-12001-1-crates", Some("crates"), 4090, "Test", None);
    linux.about.commit = Version::new(&"5a".repeat(20));
    linux.about.purpose = Title::new("landing");
    linux.about.repeats = Id::new("ci-11990");
    linux.begin(0.0, "cargo", 4100, Work::Test);
    linux.starts(0.0, "cargo-nextest", process(4107));
    linux.own(
        5.0,
        Event::Sample(Sample {
            cores_busy: Ok(Hundredths(725)),
            free_bytes: Ok(9 << 30),
            pressure: Ok(Hundredths(1250)),
            other_cores: Ok(Hundredths(310)),
            disk_free_bytes: Ok(120 << 30),
            step_programs: Ok(9),
            step_threads: Ok(41),
            all_programs: Err(Unread::NotOffered),
            all_threads: Ok(1_412),
            disk_answer: Ok(DiskAnswer::After(4_200)),
        }),
    );
    for fact in [hit, miss, service] {
        linux.fact(fact);
    }
    let not_known = Left::Unread(Unread::NotOffered);
    let work = |cpu| {
        used(
            [cpu, 2_000, 2 << 30, 73_400_320, 10_485_760, 18_230, 1_000],
            Sign::Output,
        )
    };
    linux.ends(
        61.0,
        process(4107),
        end(not_known, Outcome::NotKnown, 60_800, work(412_000)),
    );
    let linux = linux
        .close(62.0, end(Left::Code(0), Outcome::Ok, 61_900, work(413_100)))
        .to_string();

    let mut second = Writer::new("ci-12001-1-crates", Some("crates"), 4290, "Lint", None);
    second.begin(63.0, "private-tool", 4300, Work::Check);
    second.fact(build);
    second.room.lost(3);
    let mut failed = end(
        Left::Code(101),
        Outcome::Failed,
        2_100,
        used([1_900, 0, 50 << 20, 4_096, 0, 512, 0], Sign::Cpu),
    );
    failed.judge = Judge {
        found: Err(Unread::SwitchedOff),
        due: 0,
        looks: 0,
        not_measured: 0,
    };
    let second = second.close(65.0, failed).to_string();

    let push = Writer::new("landing-20261223-1", None, 490, "local checks", None);
    let mut macos = Writer::new("landing-20261223-1", None, 500, "ui tests", Some(&push));
    macos.about = About {
        session: Id::new("0b1c-22"),
        host: Some(Host {
            os: None,
            cores: Err(Unread::Failed),
            memory_bytes: Err(Unread::Failed),
        }),
        ..About::default()
    };
    macos.begin(0.0, "npm", 501, Work::Test);
    for (secs, name, pid) in [
        (1.0, "sccache", 502),
        (1.0, "node", 503),
        (2.0, "private-app", 504),
    ] {
        macos.starts(secs, name, process(pid));
    }
    let quiet = |sign| used([1_200, 957_000, 80_000_000, 1_024, 0, 64, 901_000], sign);
    let mut silent = end(
        Left::Signal(9),
        Outcome::EndedByJudge,
        959_000,
        quiet(Sign::Output),
    );
    silent.judge.found = Ok(Judged::Silence);
    macos.ends(960.0, process(503), silent);
    macos.ends(
        961.0,
        process(504),
        end(
            Left::Signal(15),
            Outcome::SteppedDown,
            959_000,
            quiet(Sign::Cpu),
        ),
    );
    let no: Reading<u64> = Err(Unread::NotAllowed);
    let unseen = Used {
        cpu_ms: no,
        idle_ms: no,
        peak_bytes: no,
        read_bytes: no,
        written_bytes: no,
        output_bytes: no,
        longest_quiet_ms: no,
        last_sign: Err(Unread::NotAllowed),
    };
    let mut released = end(
        Left::Unread(Unread::StillRunning),
        Outcome::Released,
        961_000,
        unseen,
    );
    released.looks.not_measured = 961;
    released.judge = Judge {
        found: Err(Unread::NotAllowed),
        due: 960,
        looks: 960,
        not_measured: 960,
    };
    macos.ends(962.0, process(502), released);
    let mut step = end(
        Left::Code(137),
        Outcome::Failed,
        962_000,
        quiet(Sign::Output),
    );
    step.judge.found = Ok(Judged::Silence);
    let macos = macos.close(962.0, step).to_string();

    let mut windows = Writer::new(
        "ci-12001-1-windows",
        Some("windows"),
        9110,
        "Build installer",
        None,
    );
    windows.begin(0.0, "powershell", 9120, Work::Installer);
    windows.starts(1.0, "makensis.exe", process(9188));
    windows.own(
        5.0,
        Event::Sample(Sample {
            cores_busy: Ok(Hundredths(600)),
            free_bytes: Ok(4 << 30),
            pressure: Err(Unread::NotOffered),
            other_cores: Err(Unread::Failed),
            disk_free_bytes: Ok(80 << 30),
            step_programs: Ok(2),
            step_threads: Err(Unread::Failed),
            all_programs: Ok(170),
            all_threads: Ok(2_900),
            disk_answer: Ok(DiskAnswer::NotYet(12_000_000)),
        }),
    );
    windows.fact(FactLine {
        at: at(5.5),
        ..output
    });
    let store = Service {
        service: Slug::new("artifact-store").unwrap(),
        tries: 3,
        duration_ms: 30_500,
        answer: Answer::Word(AnswerWord::Unreachable),
    };
    windows.fact(FactLine {
        at: at(6.0),
        fact: Fact::Service(store),
    });
    let crash = used([7_000, 0, 100 << 20, 2_048, 2_048, 0, 0], Sign::Io);
    windows.ends(
        9.0,
        process(9188),
        end(
            Left::Code(-1_073_741_819),
            Outcome::Failed,
            8_000,
            crash.clone(),
        ),
    );
    windows.fact(FactLine {
        at: at(9.5),
        fact: Fact::Cut(Cut::MayMissLast),
    });
    let windows = windows
        .close(10.0, end(Left::Code(1), Outcome::Failed, 10_000, crash))
        .to_string();

    let facts = facts().iter().map(|f| f.text() + "\n").collect();
    [
        ("linux", linux),
        ("linux-second", second),
        ("macos", macos),
        ("windows", windows),
        ("facts", facts),
    ]
}

/// The samples on the disk are what the functions write today. A difference is a change of the format: raise `V`, or take it back. Rewrite
/// them with `PADDOCK_UPDATE_GOLDEN=1`.
#[test]
fn the_samples_are_written_by_the_functions_of_a_launcher() {
    for (name, text) in samples() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("tests/fixtures/programs/{name}.clef"));
        paddock_testkit::golden::assert_golden(&path, &text);
    }
}

/// A sample as a later version would write it.
fn later(text: &str) -> String {
    let new = text.replace(&format!("\"V\":{V},"), &format!("\"V\":{},", V + 1));
    assert_ne!(new, text);
    new
}

/// Line `n` (from 0) of a sample with `change` made to its object.
fn changed(text: &str, n: usize, change: impl Fn(&mut serde_json::Map<String, Value>)) -> String {
    let mut v: Value = serde_json::from_str(text.lines().nth(n).unwrap()).unwrap();
    change(v.as_object_mut().unwrap());
    v.to_string()
}

fn refused(line: &str) -> Refusal {
    Line::parse(line.as_bytes()).expect_err(line)
}

#[test]
fn every_line_of_the_samples_reads_back_as_it_was_written() {
    for (name, text) in [
        ("linux", LINUX),
        ("second", SECOND),
        ("windows", WINDOWS),
        ("macos", MACOS),
    ] {
        for (n, l) in text.lines().enumerate() {
            let line =
                Line::parse(l.as_bytes()).unwrap_or_else(|e| panic!("{name} line {}: {e}", n + 1));
            let (want, got): (Value, Value) = (
                serde_json::from_str(l).unwrap(),
                serde_json::from_str(&line.text()).unwrap(),
            );
            assert_eq!(got, want, "{name} line {}", n + 1);
            assert_eq!(Line::parse(line.text().as_bytes()), Ok(line));
        }
        assert_eq!(step(text).why, None, "{name}");
    }
}

#[test]
fn a_step_is_read_from_its_file() {
    let of = |text| (step(text).lines.len(), step(text).dropped);
    assert_eq!((of(LINUX), of(SECOND)), ((8, 0), (3, 3)));
    let Event::ProgramEnd(e) = &step(WINDOWS).lines[5].event else {
        panic!("not an end")
    };
    assert_eq!(
        (e.left, e.outcome),
        (Left::Code(-1_073_741_819), Outcome::Failed)
    );
    let mac = step(MACOS);
    let Event::ProgramEnd(e) = &mac.lines[6].event else {
        panic!("not an end")
    };
    assert_eq!(
        (e.left, e.used.cpu_ms),
        (Left::Unread(Unread::StillRunning), Err(Unread::NotAllowed))
    );
}

/// The word came later than the others. A reader that doesn't know it refuses that line by its number and keeps the rest.
#[test]
fn a_store_that_could_not_be_read_is_a_reason_of_its_own() {
    let facts = include_str!("../fixtures/programs/facts.clef");
    let unread = facts.replace("\"no record\"", "\"could not be read\"");
    let read = read_facts(unread.as_bytes());
    assert_eq!(read.refused, Vec::<String>::new());
    assert!(read.facts.iter().any(|l| matches!(
        &l.fact,
        Fact::Reuse(Reuse {
            answer: ReuseAnswer::Miss(MissReason::Unread),
            ..
        })
    )));
    let later = read_facts(
        facts
            .replace("\"no record\"", "\"a later word\"")
            .as_bytes(),
    );
    assert_eq!(
        (later.facts.len(), later.refused.len()),
        (read.facts.len() - 1, 1)
    );
}

#[test]
fn an_unknown_key_event_or_word_is_refused_by_name() {
    let key = changed(LINUX, 0, |o| {
        drop(o.insert("Args".into(), json!("--token x")))
    });
    assert_eq!(refused(&key), Refusal::UnknownKey("Args".into()));
    let event = changed(LINUX, 0, |o| {
        drop(o.insert("Event".into(), json!("program.paused")))
    });
    assert_eq!(refused(&event), Refusal::Event("program.paused".into()));
    let word = changed(LINUX, 7, |o| {
        drop(o.insert("Outcome".into(), json!("fine")))
    });
    assert_eq!(refused(&word), Refusal::Value("Outcome"));
    let gone = changed(LINUX, 7, |o| drop(o.remove("CpuMs")));
    assert_eq!(refused(&gone), Refusal::Missing("CpuMs"));
    for bad in [key, event] {
        let why = step(&LINUX.replacen(LINUX.lines().next().unwrap(), &bad, 1)).why;
        assert!(
            why.as_ref().unwrap().starts_with("line 1: unknown "),
            "{why:?}"
        );
    }
}

#[test]
fn a_later_version_refuses_the_whole_file_naming_all() {
    let two = changed(LINUX, 7, |o| {
        o.insert("V".into(), json!(V + 1));
        // A later version may hold anything: the version is judged first.
        o.insert("New".into(), json!(true));
    });
    assert_eq!(refused(&two), Refusal::Version(V + 1));
    let e = read(&LINUX.replacen(LINUX.lines().nth(7).unwrap(), &two, 1)).unwrap_err();
    assert!(
        e.contains("line 8")
            && e.contains(&format!("version {}", V + 1))
            && e.contains(&format!("knows 1 to {V}")),
        "{e}"
    );
    let none = changed(LINUX, 0, |o| drop(o.remove("V")));
    assert_eq!(refused(&none), Refusal::Missing("V"));
}

#[test]
fn a_value_that_was_not_read_needs_its_reason_and_nothing_else_has_one() {
    let bare = changed(LINUX, 7, |o| drop(o.insert("CpuMs".into(), Value::Null)));
    assert_eq!(refused(&bare), Refusal::Value("CpuMs"));
    let own_words = changed(LINUX, 7, |o| {
        o.insert("CpuMs".into(), Value::Null);
        o.insert("CpuMsWhy".into(), json!("cannot open /home/someone"));
    });
    assert_eq!(refused(&own_words), Refusal::Value("CpuMs"));
    let both = changed(LINUX, 7, |o| {
        drop(o.insert("CpuMsWhy".into(), json!("not offered")))
    });
    assert_eq!(refused(&both), Refusal::UnknownKey("CpuMsWhy".into()));
}

/// Who is left of an ended step is a number or not known, and never "0": nobody left has no line.
#[test]
fn who_is_left_of_an_ended_step_reads_back_and_nobody_is_refused() {
    let two = |others_unknown| {
        Ok(StillRuns {
            programs: 2,
            others_unknown,
        })
    };
    for still in [two(false), two(true), Err(Unread::Failed)] {
        let told = FactLine {
            at: 1_770_000_000_000_000,
            fact: Fact::Leftover(still),
        };
        assert_eq!(FactLine::parse(told.text().as_bytes()), Ok(told));
    }
    let text = FactLine {
        at: 1_770_000_000_000_000,
        fact: Fact::Leftover(two(false)),
    }
    .text();
    let nobody = text.replace("\"Programs\":2", "\"Programs\":0");
    assert_ne!(nobody, text);
    assert_eq!(
        FactLine::parse(nobody.as_bytes()),
        Err(Refusal::Value("Programs"))
    );
}

/// The output of a step is whole, or a line says in what way it is not.
#[test]
fn what_is_missing_of_the_output_reads_back() {
    for cut in Cut::ALL {
        let told = FactLine {
            at: at(1.0),
            fact: Fact::Cut(*cut),
        };
        assert_eq!(FactLine::parse(told.text().as_bytes()), Ok(told));
    }
}

/// The disk's time and whether it is an answer come together or not at all: a time alone could pass for an answer that never came.
#[test]
fn the_time_of_the_disk_needs_the_word_whether_it_answered() {
    let sample = |change: &dyn Fn(&mut serde_json::Map<String, Value>)| {
        Line::parse(changed(LINUX, 2, change).as_bytes()).map(|l| match l.event {
            Event::Sample(s) => s.disk_answer,
            other => panic!("{other:?}"),
        })
    };
    assert_eq!(sample(&|_| ()), Ok(Ok(DiskAnswer::After(4_200))));
    let open = sample(&|o| drop(o.insert("DiskAnswered".into(), json!(false))));
    assert_eq!(open, Ok(Ok(DiskAnswer::NotYet(4_200))));
    let bare = sample(&|o| drop(o.remove("DiskAnswered")));
    assert_eq!(bare, Err(Refusal::Missing("DiskAnswered")));
    let none = sample(&|o| {
        o.insert("DiskAnswerMicros".into(), Value::Null);
        o.insert("DiskAnswerMicrosWhy".into(), json!("not allowed"));
    });
    assert_eq!(none, Err(Refusal::UnknownKey("DiskAnswered".into())));
}

#[test]
fn values_that_contradict_each_other_are_refused() {
    let cases = [
        (LINUX, 7, "Signal", json!(9), "ExitCode"),
        (LINUX, 7, "ExitCode", json!(101), "Outcome"),
        (SECOND, 2, "ExitCode", json!(0), "Outcome"),
        (LINUX, 6, "Outcome", json!("ok"), "Outcome"),
        (LINUX, 6, "Outcome", json!("failed"), "Outcome"),
        (LINUX, 6, "Outcome", json!("released"), "Outcome"),
        (LINUX, 6, "ExitCodeWhy", json!("still running"), "Outcome"),
        (LINUX, 7, "Outcome", json!("not known"), "Outcome"),
        (MACOS, 4, "Outcome", json!("ok"), "Outcome"),
        (MACOS, 6, "Outcome", json!("not known"), "Outcome"),
        (LINUX, 0, "Kind", json!("tests"), "Kind"),
        (LINUX, 7, "EndedBy", json!("judge"), "EndedBy"),
        (MACOS, 4, "Judged", json!("alive"), "Judged"),
        (MACOS, 4, "Judged", json!("waiting"), "Judged"),
        (SECOND, 1, "Stale", json!("file x"), "Stale"),
        (SECOND, 1, "Stale", json!("nothing"), "Stale"),
        (SECOND, 1, "Built", json!(0), "Stale"),
        (LINUX, 1, "Pid", json!(4108), "Pid"),
        (LINUX, 0, "Pid", json!(4108), "Pid"),
        (
            LINUX,
            0,
            "CommandSpan",
            json!(Span::step(process(4100), 1).as_str()),
            "CommandSpan",
        ),
        (LINUX, 3, "Reason", json!("too old"), "Reason"),
        (LINUX, 4, "ReusedFrom", json!("ci-1"), "ReusedFrom"),
        (LINUX, 4, "Reason", Value::Null, "Reason"),
        (
            LINUX,
            5,
            "Answer",
            json!("503 for https://host/x"),
            "Answer",
        ),
    ];
    for (text, n, key, value, blamed) in cases {
        let line = changed(text, n, |o| drop(o.insert(key.into(), value.clone())));
        assert_eq!(refused(&line), Refusal::Value(blamed), "{key} = {value}");
    }
    // A wait for a lock is a finding of its own; only it never ends a program (the case above).
    let waiting = changed(LINUX, 7, |o| {
        drop(o.insert("Judged".into(), json!("waiting")))
    });
    let Event::StepEnd(e) = Line::parse(waiting.as_bytes()).unwrap().event else {
        panic!("not an end")
    };
    assert_eq!(e.judge.found, Ok(Judged::Waiting));
    let signal = changed(LINUX, 7, |o| {
        o.insert("ExitCode".into(), Value::Null);
        o.insert("Signal".into(), json!(9));
    });
    assert_eq!(
        refused(&signal),
        Refusal::Value("Outcome"),
        "ok with a signal"
    );
    let released = changed(LINUX, 7, |o| {
        o.insert("ExitCode".into(), Value::Null);
        o.insert("ExitCodeWhy".into(), json!("still running"));
        o.insert("Outcome".into(), json!("released"));
    });
    assert_eq!(
        refused(&released),
        Refusal::Value("Outcome"),
        "a step's own command is never released"
    );
}

#[test]
fn a_program_is_named_only_when_the_settings_list_it() {
    let listed = |n: &str| n == "cargo" || n == "a/b";
    let name = |file: &str| Program::of(file, listed).as_str().to_string();
    assert_eq!(
        (name("cargo"), name("Cargo.EXE")),
        ("cargo".into(), "cargo".into())
    );
    for foreign in [
        "private-app",
        "a/b",
        "/usr/bin/cargo",
        "C:\\tools\\cargo.exe",
        "",
    ] {
        assert_eq!(name(foreign), OTHER, "{foreign}");
    }
    for form in ["/usr/bin/cargo", "cargo test", "Cargo", ""] {
        let line = changed(LINUX, 0, |o| drop(o.insert("Program".into(), json!(form))));
        assert_eq!(refused(&line), Refusal::Value("Program"), "{form}");
    }
}

/// Forty hex digits, as a token has them. Made here: no file holds a value of that shape (ER-62).
fn token_shaped() -> String {
    "0123456789abcdef".chars().cycle().take(40).collect()
}

#[test]
fn a_service_has_a_plain_name_and_never_an_address_or_a_token() {
    let token = &token_shaped();
    for bad in [
        "192.0.2.7",
        "host.example",
        "https://host",
        token,
        "Registry",
        "s3--x",
        "-s3",
        // clock: data — a name that is no slug
        "3s",
        "",
    ] {
        assert_eq!(Slug::new(bad), None, "{bad}");
        for (n, key) in [(5, "Service"), (3, "KeyKind")] {
            let line = changed(LINUX, n, |o| drop(o.insert(key.into(), json!(bad))));
            assert_eq!(refused(&line), Refusal::Value(key), "{bad}");
        }
    }
    assert!(Slug::new("package-registry").is_some() && Slug::new("s3-store").is_some());
    assert_eq!(Key::new("Cargo.toml"), None);
    let short = changed(WINDOWS, 3, |o| {
        drop(o.insert("Sha256".into(), json!("0f0f")))
    });
    assert_eq!(refused(&short), Refusal::Value("Sha256"));
}

#[test]
fn a_title_keeps_its_words_and_puts_a_mark_for_a_path_an_address_or_a_setting() {
    for good in [
        "Tests with the optional features off",
        "crate (ubuntu-latest, 1/3)",
        "Clippy (workspace, every feature)",
        "Test cache: record",
        "Größe",
    ] {
        assert_eq!(Title::given(Some(good)).as_str(), good);
    }
    let token = &token_shaped();
    for (bad, want) in [
        ("Build ./dev", "Build ?"),
        ("Run ./.gitea/actions/setup-rust", "Run ?"),
        ("cat /etc/hosts now", "cat ? now"),
        ("to host.example", "to ?"),
        ("ask 192.0.2.7", "ask ?"),
        ("TOKEN=abc", UNNAMED),
        ("C:\\tools", UNNAMED),
        ("echo $HOME", "echo ?"),
        ("two\nlines", "two lines"),
        (token, UNNAMED),
        ("", UNNAMED),
        // No mark of a command: only the caller can keep it out, and the contract says so.
        ("npm run build", "npm run build"),
    ] {
        let title = Title::given(Some(bad));
        assert_eq!(title.as_str(), want, "{bad}");
        assert_eq!(Title::given(Some(want)), title, "a title given again stays");
        assert_eq!(Title::new(want), Some(title));
        if bad != want {
            let line = changed(LINUX, 0, |o| drop(o.insert("Step".into(), json!(bad))));
            assert_eq!(refused(&line), Refusal::Value("Step"), "{bad}");
        }
    }
    assert_eq!(Title::given(None).as_str(), UNNAMED);
    let long = Title::given(Some(&"word ".repeat(90)));
    assert!(long.as_str().ends_with("word ?") && Title::new(long.as_str()) == Some(long.clone()));
    assert!((190..=200).contains(&long.as_str().len()));
}

#[test]
fn an_id_is_a_plain_name_of_a_folder_and_a_file() {
    let span = Span::step(process(4100), 2);
    let file = file_of(Path::new("records"), &id("ci-12001-1-crates"), &span);
    let name = format!("programs-{}.clef", span.as_str());
    assert_eq!(
        file.iter().collect::<Vec<_>>(),
        ["records", "ci-12001-1-crates", name.as_str()]
    );
    for bad in [".", "..", "a.", ".a", "-a", "a/b", "a\\b", "c:", ""] {
        assert_eq!(Id::new(bad), None, "{bad}");
        let line = changed(LINUX, 0, |o| drop(o.insert("TraceId".into(), json!(bad))));
        assert_eq!(refused(&line), Refusal::Value("TraceId"), "{bad}");
    }
}

#[test]
fn a_span_comes_from_a_process_and_says_whose_it_is() {
    let (program, step) = (Span::program(process(7)), Span::step(process(7), 3));
    assert!(program.is_program() && !step.is_program());
    let started = process(7).started().as_micros();
    assert_eq!(program.as_str(), format!("7-{started}"));
    assert_eq!(step.as_str(), format!("7-{started}-3"));
    for span in [&program, &step] {
        assert_eq!(Span::read(span.as_str()).as_ref(), Some(span));
    }
    for bad in [
        "7", "7-", "s1.1", "7-5-1-1", "07-5", "+7-5", "7--5", "7-5-01", "../7-5", "",
    ] {
        assert_eq!(Span::read(bad), None, "{bad}");
        for key in ["SpanId", "ParentSpanId"] {
            let line = changed(LINUX, 1, |o| drop(o.insert(key.into(), json!(bad))));
            assert_eq!(refused(&line), Refusal::Value(key), "{bad}");
        }
    }
    // A program's line has a program's span, and a step's line a step's.
    for (n, span) in [
        (1, &step),
        (6, &step),
        (0, &program),
        (2, &program),
        (7, &program),
        (8, &program),
    ] {
        let line = changed(LINUX, n, |o| {
            drop(o.insert("SpanId".into(), json!(span.as_str())))
        });
        assert_eq!(refused(&line), Refusal::Value("SpanId"), "line {n}");
    }
}

/// The sample with the lines of `at` replaced, taken out (`None`) or, in `after`, followed by another line.
fn edited(at: usize, line: Option<String>, after: Option<String>) -> String {
    let mut out: Vec<String> = LINUX.lines().map(str::to_string).collect();
    out.splice(at..=at, line.into_iter().chain(after));
    out.join("\n") + "\n"
}

/// `line` of the sample's first step with its `record.end` counting `n` lines.
fn counting(text: &str, n: u64) -> String {
    let end = LINUX.lines().nth(8).unwrap();
    text.replacen(
        end,
        &changed(LINUX, 8, |o| drop(o.insert("Lines".into(), json!(n)))),
        1,
    )
}

#[test]
fn a_step_is_whole_only_with_one_end_and_nothing_of_another_step() {
    let line = |n: usize| LINUX.lines().nth(n).unwrap().to_string();
    let with = |n: usize, key: &str, value: Value| {
        changed(LINUX, n, |o| drop(o.insert(key.into(), value.clone())))
    };
    let other = |n: usize, key: &str, value: Value| edited(n, Some(with(n, key, value)), None);
    let cases = [
        (
            "no end",
            counting(&edited(7, None, None), 7),
            "no `step.end`",
        ),
        (
            "two ends",
            counting(&edited(7, Some(line(7)), Some(line(7))), 9),
            "after `step.end`",
        ),
        (
            "a line after the end",
            counting(&edited(7, Some(line(7)), Some(line(2))), 9),
            "after `step.end`",
        ),
        (
            "two starts",
            counting(&edited(0, Some(line(0)), Some(line(0))), 9),
            "second `step.start`",
        ),
        (
            "a line after all",
            edited(8, Some(line(8)), Some(line(2))),
            "after `record.end`",
        ),
        (
            "another run",
            other(2, "TraceId", json!("ci-11999-1-ui")),
            "line 3: `TraceId`",
        ),
        (
            "another step",
            other(2, "Step", json!("Lint")),
            "line 3: `Step`",
        ),
        ("another job", other(1, "Job", json!("ui")), "line 2: `Job`"),
        (
            "another span",
            other(2, "SpanId", json!(Span::step(process(4090), 2).as_str())),
            "line 3: `SpanId`",
        ),
        (
            "a program in the step's span",
            other(1, "SpanId", json!(Span::step(process(4090), 1).as_str())),
            "line 2: `SpanId`",
        ),
        (
            "another parent",
            other(3, "ParentSpanId", json!(Span::program(process(9)).as_str())),
            "line 4: `ParentSpanId`",
        ),
        (
            "another step's record.end",
            other(8, "SpanId", json!(Span::step(process(4090), 2).as_str())),
            "line 9: `SpanId`",
        ),
        (
            "a start from nowhere",
            edited(0, Some(line(2)), None),
            "not begin with `step.start`",
        ),
        (
            "a start alone",
            counting(&edited(6, None, None), 7),
            " has no end",
        ),
        (
            "an end alone",
            counting(&edited(1, None, None), 7),
            " ends without a start",
        ),
        (
            "a program ends twice",
            counting(&edited(6, Some(line(6)), Some(line(6))), 9),
            " ends twice",
        ),
        (
            "a program starts twice",
            counting(&edited(1, Some(line(1)), Some(line(1))), 9),
            " starts twice",
        ),
        (
            "an end below another",
            other(6, "ParentSpanId", json!(Span::program(process(9)).as_str())),
            " has another parent",
        ),
    ];
    for (name, text, says) in cases {
        let why = step(&text).why.unwrap_or_else(|| panic!("{name}: whole"));
        assert!(why.contains(says), "{name}: {why}");
    }
}

#[test]
fn a_file_belongs_to_the_run_and_the_step_in_its_name() {
    let (trace, span) = (id("ci-12001-1-crates"), Span::step(process(4090), 1));
    let why = |t: &Id, s: &Span| read_step(t, s, LINUX.as_bytes()).unwrap().why;
    assert_eq!(why(&trace, &span), None);
    assert!(why(&id("ci-1"), &span).unwrap().contains("`TraceId`"));
    let next = Span::step(process(4090), 2);
    assert!(why(&trace, &next).unwrap().contains("`SpanId`"));
}

const RUN: &str = "ci-2-1-crates";

/// The programs of a run: who each is counted in, and its pid.
fn counted(folder: &Path) -> Vec<(u32, u32)> {
    let run = read_folder(folder, &id(RUN)).unwrap();
    assert_eq!(run.parts().1, [""; 0]);
    let pid = |s: &Span| s.as_str().split('-').next().unwrap().parse().unwrap();
    let mut all: Vec<_> = run
        .programs()
        .iter()
        .map(|p| (pid(&p.step.span), p.start.process.pid()))
        .collect();
    all.sort_unstable();
    all
}

/// Three launchers one inside another, as `ci step -- ./dev ci run` with a gate in it writes them: each sees every process below its command.
/// Launcher 10 runs 11 (the next launcher, by its command), launcher 20 runs 21, launcher 30 runs 31, and 31 starts 32.
fn nested(folder: &Path, start_seen_by: impl Fn(u32, u32) -> ProcessId) {
    let mut around: Vec<Writer> = Vec::new();
    for (launcher, command) in [(10, 11), (20, 21), (30, 31)] {
        let mut w = Writer::new(RUN, Some("crates"), launcher, "gate", around.last());
        w.begin(f64::from(launcher), "cargo", command, Work::Check);
        around.push(w);
    }
    for (n, w) in around.iter_mut().enumerate() {
        let below: Vec<u32> = [20, 21, 30, 31, 32]
            .into_iter()
            .filter(|p| *p > 11 + 10 * n as u32)
            .collect();
        for pid in &below {
            w.starts(
                f64::from(*pid) + 0.5,
                "cargo",
                start_seen_by(w.launcher.pid(), *pid),
            );
        }
        for pid in below.iter().rev() {
            w.ends(
                100.0 - f64::from(*pid),
                start_seen_by(w.launcher.pid(), *pid),
                fine(),
            );
        }
        w.close(120.0 - 10.0 * n as f64, fine());
        w.save(folder);
    }
}

#[test]
fn launchers_inside_one_another_count_every_program_once() {
    // 21 and 31 are the commands of steps, so they are steps and not programs; 20 and 30 are the launchers themselves.
    let want = [(10, 20), (20, 30), (30, 32)];
    let dir = tempfile::tempdir().unwrap();
    nested(dir.path(), |_, pid| process(pid));
    assert_eq!(counted(dir.path()), want);

    // On Linux the launchers can read boot times one second apart.
    let dir = tempfile::tempdir().unwrap();
    let late = |launcher, pid| {
        let start = process(pid).started().as_micros();
        ProcessId::new(
            pid,
            StartTime::from_micros(start + if launcher == 20 { 1_000_000 } else { 0 }),
        )
    };
    nested(dir.path(), late);
    assert_eq!(counted(dir.path()), want);

    // One pid used again later is another program.
    let mut again = Writer::new(RUN, Some("crates"), 40, "gate", None);
    again.begin(200.0, "cargo", 41, Work::Check);
    for secs in [201.0, 203.0] {
        let later = ProcessId::new(
            32,
            StartTime::from_micros(process(32).started().as_micros() + (secs * 1e6) as u64),
        );
        again.starts(secs, "cargo", later);
        again.ends(secs + 1.0, later, fine());
    }
    // So is a pid that was the command of a step before.
    let later = ProcessId::new(31, StartTime::from_micros(at(205.0)));
    again.starts(205.0, "cargo", later);
    again.ends(206.0, later, fine());
    again.close(210.0, fine());
    again.save(dir.path());
    assert_eq!(
        counted(dir.path()),
        [(10, 20), (20, 30), (30, 32), (40, 31), (40, 32), (40, 32)]
    );
}

#[test]
fn a_pid_handed_out_again_at_once_is_a_program_and_then_a_command() {
    // Windows can give a freed pid to the next process at once, and a launcher writes an end only at its next look: the end of the first 500
    // stands after the start of the step whose command is the second 500.
    let first = process(500);
    let second = ProcessId::new(
        500,
        StartTime::from_micros(first.started().as_micros() + 300_000),
    );
    let dir = tempfile::tempdir().unwrap();
    let mut outer = Writer::new(RUN, None, 400, "outer", None);
    outer.begin(0.0, "npm", 401, Work::Test);
    outer.starts(1.0, "node", first);
    let mut inner = Writer::new(RUN, None, 450, "inner", Some(&outer));
    inner.begin_as(2.0, "cargo", second, Work::Check);
    outer.starts(2.5, "cargo", second);
    outer.ends(3.0, first, fine());
    inner.close(5.0, fine());
    outer.ends(5.5, second, fine());
    outer.close(6.0, fine());
    outer.save(dir.path());
    inner.save(dir.path());
    // The first is a program of the outer step, the second is the inner step.
    let run = read_folder(dir.path(), &id(RUN)).unwrap();
    assert!(run.parts().0.len() == 2 && run.parts().0.iter().all(StepRecord::whole));
    let programs: Vec<_> = run.programs().iter().map(|p| p.start.process).collect();
    assert_eq!(programs, [first]);
}

#[test]
fn a_cut_file_in_the_middle_does_not_part_the_steps_around_it() {
    let dir = tempfile::tempdir().unwrap();
    nested(dir.path(), |_, pid| process(pid));
    let middle = file_of(dir.path(), &id(RUN), &Span::step(process(20), 1));
    let text = std::fs::read_to_string(&middle).unwrap();
    std::fs::write(&middle, &text[..text.len() / 2]).unwrap();
    // What only the middle one could say falls back to the outer one: 21 is the command of a step whose end is not known.
    assert_eq!(
        counted(dir.path()),
        [(10, 20), (10, 21), (10, 30), (30, 32)]
    );
}

#[test]
fn a_run_is_its_own_folder_and_steps_beside_each_other_stay_apart() {
    let dir = tempfile::tempdir().unwrap();
    let mut old = Writer::new("ci-1-1-crates", Some("crates"), 90, "left behind", None);
    for (w, launcher) in [
        (&mut old, 90),
        (&mut Writer::new(RUN, None, 50, "a", None), 50),
        (&mut Writer::new(RUN, None, 60, "b", None), 60),
    ] {
        w.begin(1.0, "npm", launcher + 1, Work::Test);
        w.starts(2.0, "node", process(launcher + 2));
        w.ends(3.0, process(launcher + 2), fine());
        w.close(4.0, fine());
        w.save(dir.path());
    }
    let run = read_folder(dir.path(), &id(RUN)).unwrap();
    assert!(run.parts().0.len() == 2 && run.parts().0.iter().all(StepRecord::whole));
    assert_eq!(counted(dir.path()), [(50, 52), (60, 62)]);
    let none = read_folder(dir.path(), &id("ci-3-1-crates"));
    assert!(none.unwrap_err().contains("no record"));
}

#[test]
fn a_bad_file_of_a_run_is_named_and_hides_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let trace = id(RUN);
    let small = |pid: u32| {
        let mut w = Writer::new(RUN, None, pid, "small", None);
        w.begin(1.0, "npm", pid + 1, Work::Other);
        w.close(2.0, fine());
        w.save(dir.path());
    };
    small(900);
    let file = |pid: u32| file_of(dir.path(), &trace, &Span::step(process(pid), 1));
    std::fs::write(file(1), "").unwrap();
    // Larger than a reader takes, and first by its name.
    std::fs::File::create(file(2))
        .unwrap()
        .set_len(MAX_BYTES as u64 + 1)
        .unwrap();
    std::fs::write(file(3), later(LINUX)).unwrap();
    std::fs::create_dir(file(4)).unwrap();
    // One that is gone is not called something else.
    let gone = paddock_run::programs::read::file_bytes(&file(6)).unwrap_err();
    assert!(!gone.contains("not a file"), "{gone}");
    let folder = file(1).parent().unwrap().to_path_buf();
    for name in ["programs-..clef", "programs-5-5.clef", "facts-1-1-1.clef"] {
        std::fs::write(folder.join(name), LINUX).unwrap();
    }
    let run = read_folder(dir.path(), &trace).unwrap();
    assert!(run.parts().0.len() == 1 && run.parts().0[0].whole());
    let mut refused = run.parts().1.to_vec();
    refused.sort();
    let says = [
        "the file is empty",
        "more than",
        &format!("version {}", V + 1),
        "not a file",
        "no usable span",
        "no usable span",
    ];
    assert_eq!(refused.len(), says.len(), "{refused:?}");
    for say in says {
        assert!(
            refused.iter().any(|r| r.contains(say)),
            "{say}: {refused:?}"
        );
    }
}

fn busy() -> Writer {
    let mut w = Writer::new(RUN, Some("crates"), 10, "Test", None);
    assert!(w.begin(0.0, "cargo", 11, Work::Test));
    w
}

fn sample() -> Event {
    let Event::Sample(s) = Line::parse(LINUX.lines().nth(2).unwrap().as_bytes())
        .unwrap()
        .event
    else {
        panic!("not a sample")
    };
    Event::Sample(s)
}

#[test]
fn the_first_program_ends_last_after_thousands_and_its_end_is_there() {
    let mut w = busy();
    let first = process(12);
    assert!(w.starts(0.0, "cargo-nextest", first));
    for pid in 100..3424 {
        let started = w.starts(1.0, "node", process(pid));
        assert_eq!(
            w.ends(2.0, process(pid), fine()),
            started,
            "{pid}: an end goes with its start"
        );
    }
    assert_eq!(w.room.open().collect::<Vec<_>>(), [&Span::program(first)]);
    assert!(w.ends(3.0, first, fine()), "the first program ends last");
    w.close(4.0, fine());
    let s = w.read();
    assert_eq!(s.why, None);
    let kept = s.lines.len() as u64;
    assert!(
        kept > 2_500 && s.dropped > 0,
        "{kept} lines, {} left out",
        s.dropped
    );
    assert_eq!(
        kept + s.dropped,
        2 * 3324 + 4,
        "every line is one of the two"
    );
    let run = RunRecord::new(vec![s], Vec::new());
    assert!(
        run.programs()
            .iter()
            .any(|p| p.start.process.pid() == first.pid())
    );
}

#[test]
fn a_disk_that_keeps_up_loses_no_line_however_many_there_are() {
    let mut w = busy();
    // Far more than may wait at once.
    for n in 0..30_000 {
        let line = Line {
            at: at(1.0),
            place: w.place.clone(),
            event: sample(),
        };
        let text = line.text();
        assert!(w.room.takes(&line, &text), "line {n}");
        w.room.written(Room::share(&line), text.len() + 1);
    }
    for pid in 100..20_100 {
        for event in [
            Event::ProgramStart(named("node", process(pid))),
            Event::ProgramEnd(fine()),
        ] {
            let line = Line {
                at: at(1.0),
                place: w.place.program(process(pid), &w.place.span),
                event,
            };
            let text = line.text();
            assert!(w.room.takes(&line, &text), "{pid}");
            w.room.written(Room::share(&line), text.len() + 1);
        }
    }
    let Event::RecordEnd { lines, dropped } = w.room.end() else {
        panic!()
    };
    assert_eq!((lines, dropped), (1 + 30_000 + 40_000, 0));
}

#[test]
fn programs_that_all_run_at_once_keep_room_for_every_end() {
    let mut w = busy();
    let started: Vec<u32> = (100..5_100)
        .filter(|p| w.starts(1.0, "node", process(*p)))
        .collect();
    assert!(started.len() > 500, "{}", started.len());
    for pid in &started {
        assert!(w.ends(2.0, process(*pid), fine()), "{pid}");
    }
    assert!(
        !w.ends(2.0, process(5_099), fine()),
        "its start was left out"
    );
    w.close(3.0, fine());
    assert_eq!(w.read().why, None);
}

#[test]
fn full_samples_or_programs_leave_room_for_a_fact_and_a_fact_for_them() {
    let kinds = ["programs", "samples", "facts"];
    let [fact, ..] = facts();
    for full in kinds {
        let mut w = busy();
        let mut pid = 100;
        let mut next = |w: &mut Writer, kind| {
            pid += 1;
            match kind {
                "programs" => {
                    w.starts(1.0, "node", process(pid)) && w.ends(2.0, process(pid), fine())
                }
                "samples" => w.own(5.0, sample()),
                _ => w.fact(fact.clone()),
            }
        };
        let filled = (0..20_000).any(|_| !next(&mut w, full));
        assert!(filled, "the share of {full} has no end");
        for other in kinds.into_iter().filter(|k| *k != full) {
            assert!(next(&mut w, other), "{other} after a full share of {full}");
        }
        assert!(
            full != "samples" || w.file.lines().count() > 720,
            "an hour of samples, one every 5 s"
        );
        w.room.lost(4);
        w.close(9.0, fine());
        let s = w.read();
        assert_eq!(
            (s.why, s.dropped),
            (None, 5),
            "one line did not fit, four facts were refused"
        );
    }
}

#[test]
fn the_longest_line_is_shorter_than_a_line_may_be() {
    let end = changed(MACOS, 6, |o| {
        for key in ["Job", "Step"] {
            o.insert(key.into(), json!(vec!["\u{20000}".repeat(24); 8].join(" ")));
        }
        o.insert("TraceId".into(), json!("i".repeat(128)));
        let longest = ProcessId::new(u32::MAX, StartTime::from_micros(u64::MAX));
        o.insert("SpanId".into(), json!(Span::program(longest).as_str()));
        o.insert(
            "ParentSpanId".into(),
            json!(Span::step(longest, u32::MAX).as_str()),
        );
        for key in [
            "DurationMs",
            "Looks",
            "LooksNotMeasured",
            "JudgeDue",
            "JudgeLooks",
            "JudgeNotMeasured",
        ] {
            o.insert(key.into(), json!(u64::MAX));
        }
    });
    assert!(
        Line::parse(end.as_bytes()).is_ok() && end.len() < MAX_LINE,
        "{}",
        end.len()
    );
}

/// Until 30 December 2026 a program that had ended before the first look was written down with 0 bytes. No program uses none.
#[test]
fn a_most_memory_of_0_was_not_read() {
    let peak = |bytes: u64| {
        let n = LINUX.lines().position(|l| l.contains("PeakBytes")).unwrap();
        let text = changed(LINUX, n, |o| {
            drop(o.insert("PeakBytes".into(), json!(bytes)))
        });
        match Line::parse(text.as_bytes()).unwrap().event {
            Event::ProgramEnd(end) | Event::StepEnd(end) => end.used.peak_bytes,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!((peak(0), peak(1)), (Err(Unread::Failed), Ok(1)));
}

#[test]
fn an_end_is_never_longer_than_the_room_its_start_kept() {
    let mut place = Line::parse(LINUX.lines().nth(1).unwrap().as_bytes()).unwrap();
    place.place.step = Title::new(&vec!["\u{20000}".repeat(24); 8].join(" ")).unwrap();
    let start = place.text().len();
    for reading in [Ok(u64::MAX), Err(Unread::Gone)] {
        let used = Used {
            cpu_ms: reading,
            idle_ms: reading,
            peak_bytes: reading,
            read_bytes: reading,
            written_bytes: reading,
            output_bytes: reading,
            longest_quiet_ms: reading,
            last_sign: Err(Unread::Gone),
        };
        let judge = Judge {
            found: Err(Unread::Gone),
            due: u64::MAX,
            looks: u64::MAX,
            not_measured: u64::MAX,
        };
        let looks = Looks {
            taken: u64::MAX,
            not_measured: u64::MAX,
        };
        let end = End {
            left: Left::Unread(Unread::Gone),
            outcome: Outcome::SteppedDown,
            duration_ms: u64::MAX,
            used,
            looks,
            judge,
        };
        let text = Line {
            event: Event::ProgramEnd(end),
            ..place.clone()
        }
        .text();
        assert!(text.len() <= start + 1024, "{} after {start}", text.len());
    }
}

#[test]
fn a_missing_line_a_missing_end_and_a_cut_file_are_not_whole() {
    let why = |n: usize| step(&edited(n, None, None)).why.expect("not whole");
    assert!(
        why(2).contains("wrote 8 lines and 7 are here"),
        "{}",
        why(2)
    );
    assert!(why(8).contains("no `record.end`"), "{}", why(8));
    // Cut at every byte: never whole, never a panic.
    for cut in 1..LINUX.len() - 1 {
        assert!(!step(&LINUX[..cut]).whole(), "cut at {cut}");
    }
    assert!(read("").unwrap_err().contains("empty"));
    assert_eq!(
        Line::parse(&vec![b' '; MAX_LINE + 1]),
        Err(Refusal::TooLong(MAX_LINE + 1))
    );
}

#[test]
fn a_fact_gets_its_place_from_the_launcher_and_may_not_bring_one() {
    let Facts {
        facts,
        refused,
        lost,
    } = read_facts(FACTS.as_bytes());
    assert_eq!((facts.len(), refused.len(), lost), (5, 0, 0));
    let Ok(want) = Line::parse(LINUX.lines().nth(3).unwrap().as_bytes()) else {
        panic!("sample")
    };
    assert_eq!(
        FactLine::parse(facts[0].text().as_bytes()).as_ref(),
        Ok(&facts[0])
    );
    assert_eq!(facts[0].clone().at_place(want.place.clone()), want);

    let placed = LINUX.lines().nth(3).unwrap();
    let start = LINUX.lines().next().unwrap();
    let three = changed(FACTS, 0, |o| drop(o.insert("V".into(), json!(V + 1))));
    let Facts {
        facts,
        refused,
        lost,
    } = read_facts(format!("{placed}\n{start}\n{three}\n{FACTS}").as_bytes());
    assert_eq!((facts.len(), lost), (5, 3));
    assert!(refused[0].contains("line 1: unknown key"), "{refused:?}");
    assert!(
        refused[1].contains("line 2: unknown event \"step.start\""),
        "{refused:?}"
    );
    assert!(
        refused[2].contains(&format!("version {}", V + 1))
            && refused[2].contains(&format!("knows 1 to {V}")),
        "{refused:?}"
    );
}

#[test]
fn a_time_reads_back_only_as_it_is_written() {
    assert_eq!(
        parse_rfc3339_micros("2026-12-23T10:00:00.000250Z")
            .map(rfc3339_micros)
            .as_deref(),
        Some("2026-12-23T10:00:00.000250Z")
    );
    for bad in [
        "2026-02-30T10:00:00.000000Z",
        "2026-12-23T24:00:00.000000Z",
        "2026-12-23T10:00:00Z",
        "2026-12-23T10:00:00.000000+01:00",
        "1969-12-31T23:59:59.000000Z",
        "2026-12-23T10:00:00.00000é",
    ] {
        assert_eq!(parse_rfc3339_micros(bad), None, "{bad}");
    }
}

fn reading() -> impl Strategy<Value = Reading<u64>> {
    prop_oneof![
        any::<u64>().prop_map(Ok),
        proptest::sample::select(Unread::ALL).prop_map(Err)
    ]
}

fn left() -> impl Strategy<Value = Left> {
    prop_oneof![
        Just(Left::Code(0)),
        any::<i32>().prop_map(Left::Code),
        any::<i32>().prop_map(Left::Signal),
        proptest::sample::select(Unread::ALL).prop_map(Left::Unread)
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    #[test]
    fn no_bytes_make_the_reader_panic(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
        let _ = Line::parse(&bytes);
        let _ = read_step(&id("t"), &Span::step(process(1), 1), &bytes);
        let _ = read_facts(&bytes);
    }

    /// One byte of a good file changed: the reader answers, and a line break or a brace more or less is never "whole and shorter".
    #[test]
    fn a_damaged_record_is_never_whole_with_lines_missing(at in 0..LINUX.len(), byte in 0x20u8..0x7f) {
        let mut b = LINUX.as_bytes().to_vec();
        b[at] = byte;
        if let Ok(s) = read_step(&id("ci-12001-1-crates"), &Span::step(process(4090), 1), &b) {
            prop_assert!(!s.whole() || s.lines.len() == 8);
        }
    }

    #[test]
    fn an_end_reads_back(
        left in left(), outcome in proptest::sample::select(Outcome::ALL), at in 0u64..4_000_000_000_000_000, duration_ms in any::<u64>(),
        r in proptest::array::uniform7(reading()), sign in proptest::sample::select(Sign::ALL), n in proptest::array::uniform5(any::<u64>()),
    ) {
        let used = Used {
            cpu_ms: r[0], idle_ms: r[1], peak_bytes: r[2].map(|b| b.max(1)), read_bytes: r[3], written_bytes: r[4], output_bytes: r[5],
            longest_quiet_ms: r[6], last_sign: Ok(sign),
        };
        let judge = Judge { found: Ok(Judged::Silence), due: n[0], looks: n[1], not_measured: n[2] };
        let end = End { left, outcome, duration_ms, used, looks: Looks { taken: n[3], not_measured: n[4] }, judge };
        let place = Place { trace: id("t"), span: Span::program(process(2)), parent: Some(Span::step(process(1), 1)), job: None, step: Title::new("Größe").unwrap() };
        let line = Line { at, place, event: Event::ProgramEnd(end) };
        prop_assert!(line.text().len() <= MAX_LINE);
        // What the reader takes is what the outcome allows: every pair of the two is tried.
        let want = if outcome.fits(left) { Ok(line.clone()) } else { Err(Refusal::Value("Outcome")) };
        prop_assert_eq!(Line::parse(line.text().as_bytes()), want);
    }

    #[test]
    fn two_decimals_read_back(h in any::<u32>()) {
        let text = changed(LINUX, 2, |o| drop(o.insert("CoresBusy".into(), json!(f64::from(h) / 100.0))));
        let line = Line::parse(text.as_bytes()).unwrap();
        let Event::Sample(s) = line.event else { return Err(TestCaseError::fail("not a sample")) };
        prop_assert_eq!(s.cores_busy, Ok(Hundredths(h)));
    }
}

/// What version 1 wrote (until December 2026) reads as it did, and what it did not have yet reads as nothing said. Goes with [`READ`]'s 1.
#[test]
fn a_file_of_version_1_still_reads() {
    let files = [
        include_str!("../fixtures/programs/v1/linux.clef"),
        include_str!("../fixtures/programs/v1/linux-second.clef"),
        include_str!("../fixtures/programs/v1/macos.clef"),
        include_str!("../fixtures/programs/v1/windows.clef"),
    ];
    for text in files {
        let s = step(text);
        assert_eq!(
            (s.why.as_ref(), s.lines.len()),
            (None, text.lines().count() - 1)
        );
        let Event::StepStart(_, _, about) = &s.lines[0].event else {
            panic!("not a start")
        };
        assert_eq!(*about, About::default());
    }
    let sample = |l: &Line| match &l.event {
        Event::Sample(s) => Some((s.cores_busy, s.disk_free_bytes, s.all_threads)),
        _ => None,
    };
    let none = Err(Unread::NotOffered);
    assert_eq!(
        step(files[0]).lines.iter().find_map(sample),
        Some((Ok(Hundredths(725)), none, none))
    );
    // A key of version 2 has no place in a line of version 1.
    let mixed = changed(files[0], 0, |o| {
        drop(o.insert("Purpose".into(), Value::Null))
    });
    assert_eq!(refused(&mixed), Refusal::UnknownKey("Purpose".into()));
}

/// The same for version 2 (until the end of December 2026): only what version 3 brought is not there.
#[test]
fn a_file_of_version_2_still_reads() {
    let files = [
        (include_str!("../fixtures/programs/v2/linux.clef"), LINUX),
        (
            include_str!("../fixtures/programs/v2/linux-second.clef"),
            SECOND,
        ),
        (include_str!("../fixtures/programs/v2/macos.clef"), MACOS),
        (
            include_str!("../fixtures/programs/v2/windows.clef"),
            WINDOWS,
        ),
    ];
    for (old, new) in files {
        let mut want = step(new);
        want.lines
            .retain(|l| !matches!(l.event, Event::Fact(Fact::Cut(_))));
        for l in &mut want.lines {
            if let Event::Sample(s) = &mut l.event {
                s.disk_answer = Err(Unread::NotOffered);
            }
        }
        assert_eq!(step(old), want);
    }
    // A key of version 3 has no place in a line of version 2.
    let mixed = changed(files[0].0, 2, |o| {
        drop(o.insert("DiskAnswered".into(), json!(true)))
    });
    assert_eq!(refused(&mixed), Refusal::UnknownKey("DiskAnswered".into()));
}

/// What the environment says of a run: a value that is no id is left out, and a secret in the words is hidden.
#[test]
fn a_run_says_what_it_is_for() {
    let secret = ["un", "guess", "able", "-value"].concat();
    let vars = [
        ("AGENT_SESSION", "0b1c-22".to_string()),
        ("DEVKIT_PURPOSE", format!("try {secret} again")),
        ("DEVKIT_REPEATS", "not an id".into()),
    ];
    let get = |k: &str| vars.iter().find(|v| v.0 == k).map(|v| v.1.clone());
    let secrets = Secrets::of([("MY_TOKEN".to_string(), secret.clone())]);
    let about = About::of(get, Some("AGENT_SESSION"), &secrets);
    assert_eq!(about.session, Id::new("0b1c-22"));
    assert_eq!(about.repeats, None);
    let purpose = about.purpose.unwrap();
    assert!(
        purpose.as_str().starts_with("try ") && !purpose.as_str().contains(&secret),
        "{purpose:?}"
    );
    assert_eq!(About::of(|_| None, None, &secrets), About::default());
    // Not a word of it can be kept: no purpose, and not the title of a step without a name.
    let path = |k: &str| (k == "DEVKIT_PURPOSE").then(|| "/a/b".into());
    assert_eq!(About::of(path, None, &secrets), About::default());
}

/// What was asked for and is not there is a line of its own, and reads back as written.
#[test]
fn a_file_that_was_asked_for_and_is_not_there_reads_back() {
    for why in [Missing::NotThere, Missing::NameRefused, Missing::Unread] {
        let line = FactLine {
            at: at(1.0),
            fact: Fact::Output(Made::Missed {
                asked: Asked::new("out/part-*.bin").unwrap(),
                why,
            }),
        };
        assert_eq!(
            FactLine::parse(line.text().as_bytes()).as_ref(),
            Ok(&line),
            "{}",
            line.text()
        );
    }
}
