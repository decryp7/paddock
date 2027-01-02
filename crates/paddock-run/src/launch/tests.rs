use super::tree::{NO_JUDGE, parents_first};
use super::*;
use crate::programs::{
    About, Answer, AnswerWord, Fact, FileName, Hundredths, Judged, Made, MissReason, ReuseAnswer,
    Sign, Slug, Unread,
    read::{StepRecord, read_folder},
};
use paddock_env::lifeline;
use paddock_proc::{CpuSample, IoBytes, StartTime, TreeRow};
use paddock_testkit::HANG_GUARD;
use paddock_testkit_start::recorded::{look_pid_file, read_pid_file};
use std::collections::BTreeMap;
use std::path::Path;

const MIB: u64 = 1 << 20;

fn id(pid: u32, started: u64) -> ProcessId {
    ProcessId::new(pid, StartTime::from_micros(started))
}

/// The step of the launcher that these tests have in mind.
fn a_step() -> Span {
    Span::step(id(1, 10), 1)
}

fn title(t: &str) -> Title {
    Title::given(Some(t))
}

/// A process as a look finds it: the processor time of itself and of what it waited for (`None`: the system does not keep it), the bytes
/// it read.
fn row(
    at: ProcessId,
    parent: Option<ProcessId>,
    ms: u64,
    waited: Option<u64>,
    read: u64,
) -> TreeRow {
    TreeRow {
        id: at,
        parent,
        sample: Some(CpuSample {
            micros: ms * 1000,
            started: Some(at.started()),
            stopped: None,
            waited_micros: waited.map(|w| w * 1000),
            io: Some(IoBytes {
                read,
                ..IoBytes::default()
            }),
            threads: None,
        }),
        memory: Some(MIB),
        threads: Some(3),
    }
}

struct Names(BTreeMap<u32, &'static str>);

impl Names {
    fn of(&self, id: ProcessId) -> Option<String> {
        self.0.get(&id.pid()).map(|n| n.to_string())
    }
}

fn started(said: &[Said]) -> Vec<(String, String, String)> {
    said.iter()
        .filter_map(|s| match &s.event {
            Event::ProgramStart(p) => Some((
                p.program.as_str().to_string(),
                Span::program(s.id).as_str().to_string(),
                s.parent.as_str().to_string(),
            )),
            _ => None,
        })
        .collect()
}

fn ended(said: &[Said]) -> Vec<(String, &End)> {
    said.iter()
        .filter_map(|s| match &s.event {
            Event::ProgramEnd(e) => Some((Span::program(s.id).as_str().to_string(), e)),
            _ => None,
        })
        .collect()
}

/// A look that comes when it is due.
const SECOND: Since = Since {
    elapsed: Duration::from_secs(1),
    wait: Wait::NONE,
};

fn look(tree: &mut Tree<'_>, second: u64, rows: &[TreeRow], output: u64) -> Vec<Said> {
    tree.look(&Look {
        at: second * 1_000_000,
        since: SECOND,
        over: false,
        waits: false,
        held: false,
        rows,
        output,
        // The made-up processes a look does not hold are over.
        gone: &<[ProcessId]>::to_vec,
    })
}

fn good() -> End {
    // clock: data — the duration written into a record
    end_of(None, By::Itself, Duration::from_secs(4))
}

/// A step that something pauses (App Tamer, `kill -STOP`) is waited for: it ends by itself, with its own exit code. It pauses itself, and
/// a helper of its own lets it go on when the file is there, after 40 s at the latest.
#[cfg(unix)]
#[test]
fn a_paused_step_is_waited_for_and_not_ended() {
    let dir = tempfile::tempdir().unwrap();
    let (go, pid) = (dir.path().join("go"), dir.path().join("pid"));
    let mut command = paddock_proc::command("/bin/sh");
    command
        .args([
            "-c",
            r#"(i=0; while [ ! -e "$GO" ] && [ $i -lt 400 ]; do sleep 0.1; i=$((i+1)); done; kill -CONT $$) &
echo $$ > "$PID.new"; mv "$PID.new" "$PID"
kill -STOP $$
exit 0"#,
        ])
        .env("GO", &go)
        .env("PID", &pid);
    let mut paused = 0;
    let mut stop = || {
        let id = look_pid_file(&pid).ok()?.running()?;
        // Some turns of the wait see it paused before it goes on.
        #[expect(
            clippy::disallowed_methods,
            reason = "one read per turn of the wait under test"
        )]
        let state = paddock_proc::run_state(id);
        paused += u32::from(state == paddock_proc::RunState::Stopped);
        if paused == 5 {
            std::fs::write(&go, "").unwrap();
        }
        None
    };
    let step = Step::new(command, "sh", title("sh"), Work::Test);
    let ended = run(step, None, &mut stop).unwrap_or_else(|_| panic!("the step did not start"));
    assert_eq!(ended.by, By::Itself);
    assert_eq!(ended.status.and_then(|s| s.code()), Some(0), "{ended:?}");
    assert!(paused >= 5, "the wait saw it paused {paused} times");
}

/// A look that misses a program that runs does not end it, so it is not started a second time.
#[test]
fn a_program_that_one_look_misses_is_neither_ended_nor_started_again() {
    let listed = |_: &str| true;
    let name = |id: ProcessId| Some(if id.pid() == 10 { "bash" } else { "node" }.to_string());
    let (root, kid) = (id(10, 100), id(11, 1_500_000));
    let mut tree = Tree::new(root, a_step(), Program::of("bash", listed), &listed, &name);
    let both = [
        row(root, None, 10, Some(0), 5),
        row(kid, Some(root), 20, Some(0), 7),
    ];
    look(&mut tree, 1, &both, 0);
    assert_eq!(started(&look(&mut tree, 2, &both, 0)).len(), 1);
    let missed = tree.look(&Look {
        at: 3_000_000,
        since: SECOND,
        over: false,
        waits: false,
        held: false,
        rows: &both[..1],
        output: 0,
        // It runs, or that cannot be told: not confirmed gone either way.
        gone: &|_| Vec::new(),
    });
    assert_eq!(missed, []);
    assert_eq!(look(&mut tree, 4, &both, 0), []);
    // Once it does not run, it ends.
    let gone = look(&mut tree, 5, &both[..1], 0);
    assert!(
        matches!(&gone[..], [said] if matches!(said.event, Event::ProgramEnd(_))),
        "{gone:?}"
    );
}

/// The launcher ends what a step left, and that can take longer than the pause between two looks. What a look sees then is the launcher's
/// own doing: each program is written once, with the end that the launcher gave it, and the judge counts nothing.
#[test]
fn a_look_after_the_last_one_writes_nothing_and_no_program_starts_twice() {
    let listed = |_: &str| true;
    let name = |id: ProcessId| Some(if id.pid() == 10 { "bash" } else { "node" }.to_string());
    let (root, kid) = (id(10, 100), id(11, 1_500_000));
    let both = [
        row(root, None, 10, Some(0), 5),
        row(kid, Some(root), 20, Some(0), 7),
    ];
    let mut wrong = Vec::new();
    for (last, late, outcome) in [
        (&both[..], None, Outcome::SteppedDown),
        // The late look sees the launcher's end of it, or that of a helper that went on and has ended since.
        (&both, Some(&both[..0]), Outcome::SteppedDown),
        (&both, Some(&both[..0]), Outcome::Released),
        // It still runs at the late look.
        (&both, Some(&both[1..]), Outcome::SteppedDown),
        // The last look itself came so late that the launcher had ended it before.
        (&both[..1], None, Outcome::SteppedDown),
        (&both[..1], None, Outcome::Released),
    ] {
        let mut tree = Tree::new(root, a_step(), Program::of("bash", listed), &listed, &name)
            .judged_by(Some(Limits::default()));
        let mut said = look(&mut tree, 1, &both, 0);
        said.extend(look(&mut tree, 2, &both, 0));
        said.extend(tree.look(&Look {
            over: true,
            since: SECOND,
            ..one_look(last)
        }));
        if let Some(rows) = late {
            said.extend(look(&mut tree, 4, rows, 0));
        }
        let rest = Rest {
            left: &[kid],
            outcome,
            still: &[],
        };
        let (step, rest) = tree.finish(5_000_000, 0, None, &good(), &rest);
        said.extend(rest);
        let ends: Vec<Outcome> = ended(&said).iter().map(|(_, e)| e.outcome).collect();
        let judge = (step.judge.due, step.judge.looks);
        if (started(&said).len(), &ends, judge) != (1, &vec![outcome], (2, 2)) {
            wrong.push(format!(
                "{} starts, ends {ends:?} for {outcome:?}, {judge:?} looks",
                started(&said).len()
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A look in which a program that still runs could not be read whole counts as not measured. The memory that was read was used, so it still
/// counts for the peak. One that has ended has nothing left to read.
#[test]
fn a_look_with_an_unread_program_is_no_whole_measurement() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| Some("node".to_string());
    let (root, kid) = (id(10, 100), id(11, 1_500_000));
    let (one, two) = (
        row(root, None, 10, Some(0), 5),
        row(kid, Some(root), 20, Some(0), 7),
    );
    let no_memory = TreeRow {
        memory: None,
        ..two
    };
    let no_bytes = TreeRow {
        sample: two.sample.map(|s| CpuSample { io: None, ..s }),
        ..two
    };
    let nothing = TreeRow {
        memory: None,
        sample: None,
        ..two
    };
    let mut wrong = Vec::new();
    for (what, kid_row, runs, want) in [
        ("all read", two, true, (Some(2 * MIB), 0)),
        ("no memory", no_memory, true, (Some(MIB), 1)),
        ("no bytes", no_bytes, true, (Some(2 * MIB), 1)),
        ("nothing", nothing, true, (Some(MIB), 1)),
        ("ended, not reaped", nothing, false, (Some(MIB), 0)),
    ] {
        let mut tree = Tree::new(root, a_step(), Program::of("bash", listed), &listed, &name);
        look(&mut tree, 1, &[one], 0);
        tree.look(&Look {
            at: 2_000_000,
            since: SECOND,
            gone: &|ids| if runs { Vec::new() } else { ids.to_vec() },
            ..one_look(&[one, kid_row])
        });
        let rest = Rest {
            left: &[],
            outcome: Outcome::Released,
            still: &[],
        };
        let (step, _) = tree.finish(5_000_000, 0, None, &good(), &rest);
        let got = (step.used.peak_bytes.ok(), step.looks.not_measured);
        if got != want {
            wrong.push(format!("{what}: {got:?}, not {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The first program of a step can have no memory to read, because it ended or was swapped out, while one below it holds a lot.
#[test]
fn what_the_programs_below_hold_counts_also_when_the_first_one_has_nothing_to_read() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| Some("bash".to_string());
    let (root, child) = (id(10, 100), id(11, 101));
    let first = TreeRow {
        memory: None,
        ..row(root, None, 10, Some(0), 5)
    };
    let below = row(child, Some(root), 10, Some(0), 7);
    let mut tree = Tree::new(root, a_step(), Program::of("bash", listed), &listed, &name);
    look(&mut tree, 1, &[first, below], 0);
    let rest = Rest {
        left: &[],
        outcome: Outcome::Released,
        still: &[],
    };
    let (step, _) = tree.finish(5_000_000, 0, None, &good(), &rest);
    assert_eq!(step.used.peak_bytes.ok(), below.memory);
}

/// The look that finds the step's command ended reads no memory of it. Nothing was missed by that, and what earlier looks saw stays; without
/// one, nobody knows the most memory, and it is not 0.
#[test]
fn the_memory_of_a_step_that_ended_before_the_first_look_was_not_read() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| Some("bash".to_string());
    let root = id(10, 100);
    let runs = row(root, None, 10, Some(0), 5);
    let ended = TreeRow {
        memory: None,
        ..runs
    };
    for (before, want) in [(false, None), (true, Some(MIB))] {
        let mut tree = Tree::new(root, a_step(), Program::of("bash", listed), &listed, &name);
        if before {
            look(&mut tree, 1, &[runs], 0);
        }
        look(&mut tree, 2, &[ended], 0);
        let rest = Rest {
            left: &[],
            outcome: Outcome::Released,
            still: &[],
        };
        let (step, _) = tree.finish(5_000_000, 0, None, &good(), &rest);
        let got = (step.used.peak_bytes, step.looks.not_measured);
        assert_eq!(
            got,
            (want.ok_or(Unread::Failed), 0),
            "a look before: {before}"
        );
    }
}

/// What the last look missed and nobody confirmed gone has its end written with the step's, as one that could not be read.
#[test]
fn a_program_still_unaccounted_for_at_the_end_of_the_step_is_said_to_be_not_read() {
    let listed = |_: &str| true;
    let name = |id: ProcessId| Some(if id.pid() == 10 { "bash" } else { "node" }.to_string());
    let (root, kid) = (id(10, 100), id(11, 1_500_000));
    let mut tree = Tree::new(root, a_step(), Program::of("bash", listed), &listed, &name);
    let both = [
        row(root, None, 10, Some(0), 5),
        row(kid, Some(root), 20, Some(0), 7),
    ];
    look(&mut tree, 1, &both, 0);
    look(&mut tree, 2, &both, 0);
    tree.look(&Look {
        at: 3_000_000,
        since: SECOND,
        over: false,
        waits: false,
        held: false,
        rows: &both[..1],
        output: 0,
        gone: &|_| Vec::new(),
    });
    assert_eq!(tree.take_missed(), [kid]);
    let rest = Rest {
        left: &[],
        outcome: Outcome::Released,
        still: &[],
    };
    let (_, said) = tree.finish(4_000_000, 0, None, &good(), &rest);
    assert!(
        // The look that missed it is one in which it was not measured.
        matches!(&said[..], [s] if matches!(&s.event, Event::ProgramEnd(e)
            if e.left == Left::Unread(Unread::Failed) && (e.looks.taken, e.looks.not_measured) == (3, 1))),
        "{said:?}"
    );
}

/// The look the launcher takes asks the system about what it does not hold.
#[cfg(unix)]
#[test]
fn a_look_of_the_launcher_keeps_a_program_that_runs_and_it_does_not_hold() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| Some("node".to_string());
    let spawned = || me("sleep").spawn().unwrap();
    let (mut live, mut over) = (spawned(), spawned());
    let id_of = |c: &std::process::Child| ProcessId::of(c.id()).unwrap();
    let (live_id, over_id) = (id_of(&live), id_of(&over));
    over.kill().unwrap();
    over.wait().unwrap();
    let root = ProcessId::of(std::process::id()).unwrap();
    let mut tree = Tree::new(root, a_step(), Program::of("bash", listed), &listed, &name);
    let all = [
        row(root, None, 10, Some(0), 5),
        row(live_id, Some(root), 20, Some(0), 7),
        row(over_id, Some(root), 20, Some(0), 7),
    ];
    tree.look(&one_look(&all));
    tree.look(&one_look(&all[..1]));
    let known = tree.known();
    live.kill().unwrap();
    live.wait().unwrap();
    assert!(known.contains(&live_id), "{known:?}");
    assert!(!known.contains(&over_id), "{known:?}");
}

#[test]
fn a_program_is_written_once_its_name_is_right_and_ends_with_what_it_used() {
    let names = std::cell::RefCell::new(Names(BTreeMap::from([
        (10, "bash"),
        (11, "sh"),
        (12, "secret-tool"),
    ])));
    let listed = |p: &str| ["bash", "cargo", "node", "sh"].contains(&p);
    let name = |id: ProcessId| names.borrow().of(id);
    let (root, kid, below) = (id(10, 100), id(11, 1_500_000), id(12, 1_600_000));
    let bash = Program::of("bash", listed);
    let mut tree = Tree::new(root, a_step(), bash, &listed, &name);
    let first = [
        row(root, None, 10, Some(0), 5),
        row(kid, Some(root), 20, Some(0), 7),
        row(below, Some(kid), 40, Some(0), 1),
    ];
    assert_eq!(look(&mut tree, 1, &first, 0), [], "a name may still change");
    // The shell became cargo, the starter became node.
    names.borrow_mut().0.extend([(10, "cargo"), (11, "node")]);
    let said = look(&mut tree, 2, &first, 0);
    let want = [
        ("cargo", "10-100", "1-10-1"),
        ("node", "11-1500000", "10-100"),
        ("other", "12-1600000", "11-1500000"),
    ];
    let want = want.map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()));
    assert_eq!(
        started(&said),
        want,
        "a program that is not listed has no name"
    );
    // Both are gone; the middle one had waited for the last, and the system added its time.
    let said = look(&mut tree, 4, &[row(root, None, 10, Some(65), 20)], 0);
    let gone = ended(&said);
    assert_eq!(gone.len(), 2);
    let of = |span: &str| gone.iter().find(|(s, _)| *s == span).unwrap().1;
    let node = of("11-1500000");
    assert_eq!((node.outcome, node.duration_ms), (Outcome::NotKnown, 2500));
    assert_eq!(node.left, Left::Unread(Unread::NotOffered));
    assert_eq!(node.used.cpu_ms, Ok(60), "its own and what it started");
    assert_eq!(
        (node.used.peak_bytes, node.used.output_bytes),
        (Ok(2 * MIB), Err(Unread::NotOffered))
    );
    assert_eq!((node.looks.taken, node.looks.not_measured), (2, 0));
    assert_eq!(of("12-1600000").used.read_bytes, Ok(1));
    assert_eq!(tree.cpu_micros(), 75_000);
    // The step's end closes the program its command became, with the step's own result.
    let rest = Rest {
        left: &[],
        outcome: Outcome::Released,
        still: &[],
    };
    let end = End {
        left: Left::Code(0),
        outcome: Outcome::Ok,
        ..good()
    };
    let totals = TreeTotals {
        cpu_micros: 90_000,
        // The system did not say: the bytes that were seen stay.
        io: None,
    };
    let (step, said) = tree.finish(5_000_000, 9, Some(totals), &end, &rest);
    assert_eq!((step.used.cpu_ms, step.used.output_bytes), (Ok(90), Ok(9)));
    assert!(step.used.read_bytes.is_ok_and(|b| b > 0), "{step:?}");
    assert_eq!(step.used.last_sign, Ok(Sign::Output));
    let last = ended(&said);
    assert_eq!(
        (last.len(), last[0].0.clone(), last[0].1.outcome),
        (1, "10-100".into(), Outcome::Ok)
    );
}

/// Windows gives any pid that is free, and Linux counts a start in hundredths of a second: neither says who started whom.
#[test]
fn a_parent_stands_before_what_it_started_whatever_the_numbers_say() {
    let order = |of: &[(ProcessId, Option<ProcessId>)]| {
        let parent = BTreeMap::from_iter(of.iter().copied());
        parents_first(parent.keys().copied(), |id| parent.get(&id).copied()?)
    };
    let (a, b, c) = (id(30, 100), id(20, 200), id(10, 300));
    assert_eq!(order(&[(c, Some(b)), (b, Some(a)), (a, None)]), [a, b, c]);
    let (b, c) = (id(20, 100), id(10, 100));
    let same = [(c, Some(b)), (b, Some(a)), (a, None)];
    assert_eq!(order(&same), [a, b, c], "one start for all three");
    // The pid of a parent that has ended belongs to another program now.
    let before = id(20, 50);
    assert_eq!(order(&[(c, Some(before)), (b, None)]), [c, b]);
    // Without a parent among them the older one is first.
    let (young, old) = (id(1, 9), id(2, 8));
    assert_eq!(order(&[(young, None), (old, Some(a))]), [old, young]);
    let circle = order(&[(a, Some(c)), (b, Some(a)), (c, Some(b))]);
    assert_eq!(circle.len(), 3, "each once: {circle:?}");
    assert_eq!(order(&[(a, Some(a))]), [a]);
}

/// Three programs, each started by the one before and each with a lower pid than that one, are written below each other, however many of the
/// looks saw them.
#[test]
fn a_program_is_written_below_the_one_that_started_it() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| Some("cc".to_string());
    let (root, a, b, c) = (id(40, 1), id(30, 2), id(20, 3), id(10, 3));
    let all = [
        row(root, None, 1, None, 0),
        row(a, Some(root), 1, None, 0),
        row(b, Some(a), 10, None, 0),
        row(c, Some(b), 100, None, 0),
    ];
    // What an orphan's row says: the one that started it is not in the look.
    let orphan = [all[0], row(c, None, 100, None, 0)];
    let step = a_step().as_str().to_string();
    let want = [("30-2", step.as_str()), ("20-3", "30-2"), ("10-3", "20-3")];
    // Those below end first, among the ones that end together.
    let up = ["10-3", "20-3", "30-2"];
    let last = ["20-3", "30-2", "10-3"];
    type Case<'a> = (&'a str, &'a [&'a [TreeRow]], [&'a str; 3]);
    let looks: [Case<'_>; 6] = [
        ("all stay", &[&all, &all], up),
        ("all are over at once", &[&all, &all[..1]], up),
        ("the last one ends first", &[&all, &all[..3], &all[..3]], up),
        ("the starters end first", &[&all, &orphan, &orphan], last),
        ("they are over with the step", &[&all], up),
        ("the starters end later", &[&all, &all, &orphan], last),
    ];
    for (what, looks, order) in looks {
        let mut tree = Tree::new(root, a_step(), Program::of("cc", listed), &listed, &name);
        let mut said = Vec::new();
        for (rows, at) in looks.iter().zip(1..) {
            said.extend(look(&mut tree, at, rows, 0));
        }
        let rest = Rest {
            left: &[],
            outcome: Outcome::Released,
            still: &[],
        };
        said.extend(tree.finish(9_000_000, 0, None, &good(), &rest).1);
        let starts = started(&said);
        let starts: Vec<_> = starts
            .iter()
            .map(|(_, s, p)| (s.as_str(), p.as_str()))
            .collect();
        assert_eq!(starts, want, "{what}");
        let ends: Vec<_> = ended(&said).into_iter().map(|(s, _)| s).collect();
        assert_eq!(ends, order, "{what}");
    }
    // One without a known parent stands below the program that the step became, also with the same start and a lower pid.
    let mut tree = Tree::new(root, a_step(), Program::of("bash", listed), &listed, &name);
    let beside = [all[0], row(id(5, 1), None, 1, None, 0)];
    let mut said = look(&mut tree, 1, &beside, 0);
    said.extend(look(&mut tree, 2, &beside, 0));
    let starts: Vec<_> = started(&said).into_iter().map(|(_, s, p)| (s, p)).collect();
    let below =
        [("40-1", step.as_str()), ("5-1", "40-1")].map(|(s, p)| (s.to_string(), p.to_string()));
    assert_eq!(starts, below);
    // A look that misses the starter, which goes on: its line comes later, and the one below it names it all the same.
    let mut tree = Tree::new(root, a_step(), Program::of("cc", listed), &listed, &name);
    look(&mut tree, 1, &all, 0);
    let mut said = tree.look(&Look {
        gone: &|_| Vec::new(),
        since: SECOND,
        ..one_look(&[all[0], all[2], all[3]])
    });
    said.extend(look(&mut tree, 3, &all, 0));
    let starts = started(&said).into_iter();
    let starts: BTreeMap<_, _> = starts.map(|(_, s, p)| (s, p)).collect();
    let want = want.map(|(s, p)| (s.to_string(), p.to_string()));
    assert_eq!(starts, BTreeMap::from(want));
}

/// What programs used that are over at the last look stays in the step's sum, whichever of them has the lower pid.
#[test]
fn what_ended_with_the_step_is_counted_whatever_the_pids() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| Some("cc".to_string());
    let root = id(20, 1);
    for (kid, below) in [
        (id(21, 2), id(22, 3)),
        (id(22, 2), id(21, 3)),
        (id(22, 2), id(21, 2)),
    ] {
        let mut tree = Tree::new(root, a_step(), Program::of("cc", listed), &listed, &name);
        let rows = [
            row(root, None, 1, None, 0),
            row(kid, Some(root), 10, None, 0),
            row(below, Some(kid), 100, None, 0),
        ];
        look(&mut tree, 1, &rows, 0);
        // The step printed and used more, but the two are over.
        tree.look(&Look {
            over: true,
            since: SECOND,
            ..one_look(&[row(root, None, 6, None, 0)])
        });
        assert_eq!(tree.cpu_micros(), 116_000, "{kid:?}, {below:?}");
    }
}

/// A step too short for a look, of which the system names the time but not the bytes (Linux, once it has ended).
#[test]
fn bytes_nobody_read_are_not_a_zero() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| None;
    let cc = Program::of("cc", listed);
    let mut tree = Tree::new(id(1, 1), a_step(), cc, &listed, &name);
    let totals = TreeTotals {
        cpu_micros: 4_000,
        io: None,
    };
    let rest = Rest {
        left: &[],
        outcome: Outcome::Released,
        still: &[],
    };
    let (step, _) = tree.finish(1, 0, Some(totals), &good(), &rest);
    assert_eq!(
        (step.used.cpu_ms, step.used.read_bytes),
        (Ok(4), Err(Unread::Failed))
    );
}

/// Without a system that adds up the children, the launcher does it: an ended program's numbers stay in the sum above it.
#[test]
fn what_an_ended_program_used_is_not_lost() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| Some("cc".to_string());
    let (root, kid, below) = (id(1, 1), id(2, 2), id(3, 3));
    let cc = Program::of("cc", listed);
    let mut tree = Tree::new(root, a_step(), cc, &listed, &name);
    look(
        &mut tree,
        1,
        &[
            row(root, None, 1, None, 0),
            row(kid, Some(root), 10, None, 0),
            row(below, Some(kid), 100, None, 0),
        ],
        0,
    );
    look(
        &mut tree,
        2,
        &[
            row(root, None, 1, None, 0),
            row(below, Some(kid), 100, None, 0),
        ],
        0,
    );
    assert_eq!(tree.cpu_micros(), 111_000);
    look(&mut tree, 3, &[row(root, None, 2, None, 0)], 0);
    assert_eq!(tree.cpu_micros(), 112_000);
    assert_eq!(tree.known(), [root], "nobody who is gone is remembered");
}

#[test]
fn a_look_in_which_nothing_moved_is_idle_and_one_that_could_not_see_is_not() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| Some("cc".to_string());
    let root = id(1, 1);
    let step = |looks: &[(Option<u64>, u64)]| {
        let mut tree = Tree::new(root, a_step(), Program::of("cc", listed), &listed, &name);
        for (n, (cpu, output)) in looks.iter().enumerate() {
            let mut r = row(root, None, cpu.unwrap_or(0), Some(0), 0);
            r.sample = r.sample.filter(|_| cpu.is_some());
            look(&mut tree, n as u64, &[r], *output);
        }
        let output = looks.last().map_or(0, |l| l.1);
        let rest = Rest {
            left: &[],
            outcome: Outcome::Released,
            still: &[],
        };
        tree.finish(9_000_000, output, None, &good(), &rest).0
    };
    let quiet = step(&[
        (Some(1), 0),
        (Some(1), 0),
        (Some(1), 0),
        (Some(2), 0),
        (Some(2), 0),
    ]);
    assert_eq!(
        (quiet.used.idle_ms, quiet.used.longest_quiet_ms),
        (Ok(3000), Ok(2000))
    );
    assert_eq!(quiet.used.last_sign, Ok(Sign::Cpu));
    let prints = step(&[(Some(1), 0), (Some(1), 5), (Some(1), 6)]);
    assert_eq!(
        (prints.used.idle_ms, prints.used.last_sign),
        (Ok(0), Ok(Sign::Output))
    );
    let blind = step(&[(Some(1), 0), (Some(1), 0), (None, 0), (Some(1), 0)]);
    // The look that could not see adds nothing to the silence and does not end it.
    assert_eq!(
        (blind.used.idle_ms, blind.used.longest_quiet_ms),
        (Ok(2000), Ok(2000))
    );
    assert_eq!((blind.looks.taken, blind.looks.not_measured), (4, 1));
    let never = step(&[(None, 0), (None, 0)]);
    assert_eq!(
        (never.used.cpu_ms, never.used.idle_ms),
        (Err(Unread::Failed), Err(Unread::Failed))
    );
}

/// A program whose threads could not be read has some all the same.
#[test]
fn threads_that_were_not_read_are_no_zero() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| Some("cc".to_string());
    let mut tree = Tree::new(
        id(1, 1),
        a_step(),
        Program::of("cc", listed),
        &listed,
        &name,
    );
    let one = row(id(1, 1), None, 1, None, 0);
    let two = row(id(2, 2), Some(id(1, 1)), 1, None, 0);
    look(&mut tree, 1, &[one, two], 0);
    assert_eq!(tree.counts(), (Ok(2), Ok(6)));
    let blind = TreeRow {
        threads: None,
        ..two
    };
    look(&mut tree, 2, &[one, blind], 0);
    assert_eq!(tree.counts(), (Ok(2), Err(Unread::Failed)));
}

/// What still ran at the end is released, or was ended with the step; what nobody saw go is not known.
#[test]
fn what_a_step_left_is_written_with_what_became_of_it() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| Some("cc".to_string());
    let (root, seen, new, lost) = (id(1, 1), id(2, 2), id(3, 3), id(4, 4));
    for (outcome, left) in [
        (Outcome::Released, Unread::StillRunning),
        (Outcome::SteppedDown, Unread::NotOffered),
        (Outcome::Cancelled, Unread::NotOffered),
    ] {
        let mut tree = Tree::new(root, a_step(), Program::of("cc", listed), &listed, &name);
        look(
            &mut tree,
            1,
            &[
                row(root, None, 1, Some(0), 0),
                row(seen, Some(root), 1, Some(0), 0),
                row(lost, Some(root), 1, Some(0), 0),
            ],
            0,
        );
        let rest = Rest {
            left: &[seen, new],
            outcome,
            still: &[],
        };
        let (_, said) = tree.finish(2_000_000, 0, None, &good(), &rest);
        assert_eq!(started(&said).len(), 3);
        for (span, end) in ended(&said) {
            let want = if span == "4-4" {
                (Outcome::NotKnown, Unread::NotOffered)
            } else {
                (outcome, left)
            };
            assert_eq!(
                (end.outcome, end.left),
                (want.0, Left::Unread(want.1)),
                "{span}"
            );
            assert!(end.outcome.fits(end.left));
        }
    }
}

/// A program that was told to end and still runs is not written as ended, also when only the end itself found it.
#[test]
fn a_program_that_did_not_end_is_written_as_still_running() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| Some("cc".to_string());
    let (root, ends, stays, late) = (id(1, 1), id(2, 2), id(3, 3), id(4, 4));
    let mut tree = Tree::new(root, a_step(), Program::of("cc", listed), &listed, &name);
    look(&mut tree, 1, &[row(root, None, 1, Some(0), 0)], 0);
    let rest = Rest {
        left: &[ends, stays],
        outcome: Outcome::SteppedDown,
        still: &[stays, late],
    };
    let (_, said) = tree.finish(2_000_000, 0, None, &good(), &rest);
    let said: Vec<_> = ended(&said)
        .into_iter()
        .map(|(span, end)| {
            assert!(end.outcome.fits(end.left));
            (span.to_string(), end.outcome, end.left)
        })
        .collect();
    let still = Left::Unread(Unread::StillRunning);
    assert_eq!(
        said,
        [
            // The youngest first.
            ("4-4".into(), Outcome::NotEnded, still),
            ("3-3".into(), Outcome::NotEnded, still),
            (
                "2-2".into(),
                Outcome::SteppedDown,
                Left::Unread(Unread::NotOffered)
            ),
        ]
    );
}

/// The end of a step tells the person and the record who still runs, or that nobody knows; when nobody is left it says nothing.
#[test]
fn a_step_whose_end_left_somebody_says_so_to_the_person_and_to_the_record() {
    let mut helper = Supervised::spawn(me("sleep")).unwrap();
    let id = helper.process().unwrap();
    for (answer, line, fact) in [
        (Leftover::Nobody, None, None),
        (
            Leftover::Programs(vec![id], None),
            Some(format!("({}). Look at the machine's list", id.pid())),
            Some(Ok(StillRuns {
                programs: 1,
                others_unknown: false,
            })),
        ),
        (
            Leftover::Programs(vec![id], Some("no answer".into())),
            Some(format!(
                "({}). Of others it is not known: no answer. Look at the machine's list",
                id.pid()
            )),
            Some(Ok(StillRuns {
                programs: 1,
                others_unknown: true,
            })),
        ),
        (
            Leftover::NotKnown("no answer".into()),
            Some("is not known: no answer. Look at the machine's list".into()),
            Some(Err(Unread::Failed)),
        ),
    ] {
        LEFTOVER.set(Some(answer.clone()));
        KEPT.set(true);
        let target = Arc::new(Errors::default());
        let (ended, r) = launched_to(target.clone(), "sleep", None, true);
        assert_eq!(ended.by, By::Stop(15));
        assert!(LEFTOVER.take().is_none(), "the step's end asked");
        let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
        let told = said
            .lines()
            .filter(|l| l.contains("Look at the machine's list"));
        assert_eq!(
            told.count(),
            usize::from(line.is_some()),
            "{answer:?}: {said}"
        );
        if let Some(line) = &line {
            assert!(said.contains(line.as_str()), "{said}");
        }
        let facts: Vec<_> = r
            .lines
            .iter()
            .filter_map(|l| match &l.event {
                Event::Fact(Fact::Leftover(n)) => Some(*n),
                _ => None,
            })
            .collect();
        assert_eq!(facts, Vec::from_iter(fact), "{answer:?}");
        let still = programs_of(&r)
            .into_iter()
            .any(|(p, end)| p == id && end.outcome == Outcome::NotEnded);
        assert_eq!(still, matches!(answer, Leftover::Programs(..)));
    }
    KEPT.set(false);
    // The end comes a moment later: it is waited for, and neither the person nor the record hears that somebody still runs.
    LEFTOVER.set(Some(Leftover::Programs(vec![id], None)));
    let target = Arc::new(Errors::default());
    let (_, r) = launched_to(target.clone(), "sleep", None, true);
    let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
    let after = said.lines().find(|l| l.contains(" s ended: "));
    let after = after.unwrap_or_else(|| panic!("{said}"));
    assert!(after.contains(&format!("({})", id.pid())), "{said}");
    assert!(!said.contains("Look at the machine's list"), "{said}");
    let left = r
        .lines
        .iter()
        .any(|l| matches!(&l.event, Event::Fact(Fact::Leftover(_))));
    let not_ended = programs_of(&r)
        .iter()
        .any(|(_, end)| end.outcome == Outcome::NotEnded);
    assert!(!left && !not_ended);
    assert_eq!(helper.kill(), Leftover::Nobody);
}

fn a_line(trace: &str, event: Event) -> Line {
    Line {
        at: 1_770_000_000_000_000,
        place: Place {
            trace: Id::new(trace).unwrap(),
            span: a_step(),
            parent: None,
            job: None,
            step: title("build"),
        },
        event,
    }
}

fn start_line(trace: &str) -> Line {
    let start = Start {
        program: Program::of("cc", |_| true),
        process: id(1, 10),
    };
    a_line(
        trace,
        Event::StepStart(start, Work::Compile, About::default()),
    )
}

fn end_line(trace: &str) -> Line {
    a_line(trace, Event::StepEnd(good()))
}

/// The steps of the run `trace`, none of its files refused.
fn steps(folder: &Path, trace: &str) -> Vec<StepRecord> {
    let run = read_folder(folder, &Id::new(trace).unwrap()).unwrap();
    assert_eq!(run.parts().1, [""; 0]);
    run.parts().0.to_vec()
}

/// The same while they are written: the file of a step is there before its first line is, and then holds nothing yet. While no file is there
/// nothing is read: one could come between the two looks.
fn steps_so_far(folder: &Path, trace: &str) -> Vec<StepRecord> {
    let files = std::fs::read_dir(folder.join(trace)).unwrap();
    let paths = files.map(|f| f.unwrap().path());
    // Only the records: the file that tests the disk comes and goes meanwhile.
    let records = paths.filter(|p| {
        p.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("programs-")
    });
    // Asked at the file itself: on Windows the folder's list learns the size of an open file late.
    let sizes: Vec<u64> = records
        .map(|p| std::fs::metadata(p).unwrap().len())
        .collect();
    if !sizes.is_empty() && !sizes.contains(&0) {
        steps(folder, trace)
    } else {
        Vec::new()
    }
}

/// A step's file, in the place the reader looks for it.
fn a_file(folder: &Path) -> PathBuf {
    file_of(folder, &Id::new("one").unwrap(), &a_step())
}

#[test]
fn a_file_that_is_there_is_never_written_into() {
    let dir = tempfile::tempdir().unwrap();
    let file = a_file(dir.path());
    let mut writer = Writer::start(record::make(&file).unwrap()).unwrap();
    let why = record::make(&file).unwrap_err();
    assert!(why.contains("programs-1-10-1.clef"), "{why}");
    writer.line(&start_line("one"));
    writer.end(end_line("one"), HANG_GUARD).unwrap();
    let steps = steps(dir.path(), "one");
    assert!(steps.len() == 1 && steps[0].whole(), "{steps:?}");
}

/// Room comes back for every kind of line: a long step whose disk keeps up writes many times what may wait, and loses nothing.
#[test]
fn a_long_step_gets_back_the_room_of_each_line_that_is_on_the_disk() {
    let dir = tempfile::tempdir().unwrap();
    let file = a_file(dir.path());
    let mut writer = Writer::start(record::make(&file).unwrap()).unwrap();
    writer.line(&start_line("one"));
    let sample = crate::programs::Sample {
        cores_busy: Ok(Hundredths(1)),
        free_bytes: Ok(1),
        pressure: Err(Unread::NotOffered),
        other_cores: Ok(Hundredths(1)),
        disk_free_bytes: Ok(1),
        step_programs: Ok(1),
        step_threads: Ok(1),
        all_programs: Err(Unread::NotOffered),
        all_threads: Ok(1),
        disk_answer: Ok(crate::programs::DiskAnswer::After(1)),
    };
    let line = a_line("one", Event::Sample(sample));
    let size = line.text().len() + 1;
    // A quarter of a kind's share at a time, until twice of all that may wait went through.
    let (round, rounds) = (crate::programs::WAITING / 40 / size, 80);
    for n in 1..=rounds {
        for _ in 0..round {
            writer.line(&line);
        }
        let on_disk =
            || std::fs::metadata(&file).is_ok_and(|m| m.len() >= (n * round * size) as u64);
        paddock_testkit::wait::wait_until("the lines are on the disk", on_disk);
    }
    writer.end(end_line("one"), HANG_GUARD).unwrap();
    let step = steps(dir.path(), "one").remove(0);
    assert_eq!((step.dropped, step.lines.len()), (0, rounds * round + 2));
}

/// What a slow disk leaves no room for is counted in the last line, so a reader sees that the rest is not all. Facts wait for the disk.
#[test]
fn a_step_with_very_many_lines_keeps_its_end_and_counts_what_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let mut writer = Writer::start(record::make(&a_file(dir.path())).unwrap()).unwrap();
    writer.line(&start_line("one"));
    let sample = crate::programs::Sample {
        cores_busy: Ok(Hundredths(1)),
        free_bytes: Ok(1),
        pressure: Err(Unread::NotOffered),
        other_cores: Ok(Hundredths(1)),
        disk_free_bytes: Ok(1),
        step_programs: Ok(1),
        step_threads: Ok(1),
        all_programs: Err(Unread::NotOffered),
        all_threads: Ok(1),
        disk_answer: Ok(crate::programs::DiskAnswer::After(1)),
    };
    for _ in 0..20_000 {
        writer.line(&a_line("one", Event::Sample(sample)));
    }
    writer.lost(3);
    let service = Fact::Service(crate::programs::Service {
        service: crate::programs::Slug::new("package-registry").unwrap(),
        tries: 1,
        duration_ms: 1,
        answer: crate::programs::Answer::Status(200),
    });
    let until = Instant::now() + HANG_GUARD;
    for _ in 0..20_000 {
        writer.fact(&a_line("one", Event::Fact(service.clone())), until);
    }
    writer.end(end_line("one"), HANG_GUARD).unwrap();
    let step = steps(dir.path(), "one").remove(0);
    assert!(step.whole(), "{:?}", step.why);
    let is_fact = |l: &&Line| matches!(l.event, Event::Fact(_));
    assert_eq!(step.lines.iter().filter(is_fact).count(), 20_000);
    let kept = u64::try_from(step.lines.len()).unwrap() - 2;
    assert_eq!(kept + step.dropped, 40_003);
}

#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_stops_the_record_with_a_reason() {
    let full = std::fs::OpenOptions::new().write(true).open("/dev/full");
    let mut writer = Writer::start(full.unwrap()).unwrap();
    writer.line(&start_line("one"));
    let why = writer.end(end_line("one"), HANG_GUARD).unwrap_err();
    assert!(why.contains("space"), "{why}");
}

#[test]
fn only_the_one_value_switches_the_record_on() {
    let on = |vars: &[(&str, &str)]| {
        let vars: BTreeMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        is_on(|k| vars.get(k).cloned())
    };
    assert!(on(&[(RECORD_VAR, "1")]));
    assert!(
        !on(&[])
            && !on(&[(RECORD_VAR, "")])
            && !on(&[(RECORD_VAR, "0")])
            && !on(&[(RECORD_VAR, "true")])
    );
}

const CHILD: &str = "LAUNCH_TEST_CHILD";
/// The file into which a deaf helper writes its process id once it no longer hears a SIGTERM.
const DEAF: &str = "LAUNCH_TEST_DEAF";
/// Set: a program that stays and the helper it hides end by themselves after a minute, not after [`SLEEPER`].
const A_MINUTE: &str = "LAUNCH_TEST_A_MINUTE";

/// A program that this one starts from now on does not get its output.
#[cfg(windows)]
#[allow(unsafe_code)]
fn keep_the_output() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    for h in [
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        // SAFETY: a plain call on this process's own standard handle, which stays open.
        assert_ne!(
            unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0) },
            0
        );
    }
}

/// Not a test: the program the tests below run, this binary once more.
#[test]
fn child() {
    let Ok(what) = std::env::var(CHILD) else {
        return;
    };
    let sleeper = || {
        let mut c = me("sleep");
        if !what.ends_with("with its output") {
            c.stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
        }
        c.spawn().unwrap().id()
    };
    if ["still", "starts one", "computes"].contains(&what.as_str()) {
        std::thread::sleep(Duration::from_secs(4));
    }
    let code = match what.as_str() {
        "sleep" => {
            stay();
            0
        }
        // Its helper is in no group of the step and has no parent once this program has ended.
        "hides a deaf one" => {
            let mut helper = me("deaf");
            helper
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let env = paddock_proc::DetachedEnv::Only(&[DEAF, A_MINUTE]);
            let mut deaf = paddock_proc::spawn_detached(&mut helper, env).unwrap();
            stay();
            deaf.wait().unwrap();
            0
        }
        // Its helper is an ordinary program below it.
        "starts one" => {
            let mut below = me("deaf");
            below
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let mut below = below.spawn().unwrap();
            stay();
            below.wait().unwrap();
            0
        }
        // At work without a sign but its processor time, until its test ends it or is gone. It looks for its test seldom: a look reads, and that
        // is a sign of life too.
        "computes" => {
            println!("at work");
            let test = ProcessId::of(test());
            let (since, mut looked, mut n) = (Instant::now(), Instant::now(), 0_u64);
            // clock: expires — it is ended long before
            while since.elapsed() < HANG_GUARD {
                // clock: data — the time between two looks at its test, longer than the limit of a still step under test
                if looked.elapsed() > SLEEPER / 60 {
                    if test.is_none_or(|t| t.has_ended()) {
                        break;
                    }
                    looked = Instant::now();
                }
                for _ in 0..10_000_000 {
                    n = std::hint::black_box(n.wrapping_add(1));
                }
            }
            124
        }
        // Its helper needs a moment to clean up once it is told to stop; the command itself ends at once.
        "has one that cleans up" => {
            std::fs::write(marker("command"), format!("{}\n", std::process::id())).unwrap();
            let mut helper = me("cleans up");
            helper
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let env = paddock_proc::DetachedEnv::Only(&[DEAF]);
            let mut cleaner = paddock_proc::spawn_detached(&mut helper, env).unwrap();
            stay();
            cleaner.wait().unwrap();
            0
        }
        "cleans up" => {
            #[cfg(unix)]
            {
                let told = Arc::new(std::sync::atomic::AtomicBool::new(false));
                signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&told))
                    .unwrap();
                std::fs::write(marker("ready"), format!("{}\n", std::process::id())).unwrap();
                paddock_testkit::wait::wait_until("the helper is told to stop", || {
                    told.load(std::sync::atomic::Ordering::SeqCst)
                });
                paddock_testkit::wait::wait_until("the test lets the helper finish", || {
                    marker("release").try_exists().unwrap()
                });
                std::fs::write(marker("cleaned"), "").unwrap();
            }
            0
        }
        // Told to stop, it starts a helper that does not hear it, and ends.
        "starts one late" => {
            #[cfg(unix)]
            {
                let told = Arc::new(std::sync::atomic::AtomicBool::new(false));
                signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&told))
                    .unwrap();
                std::fs::write(marker("ready"), format!("{}\n", std::process::id())).unwrap();
                paddock_testkit::wait::wait_until("the command is told to stop", || {
                    told.load(std::sync::atomic::Ordering::SeqCst)
                });
                let mut helper = me("deaf");
                helper
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                let env = paddock_proc::DetachedEnv::Only(&[DEAF]);
                drop(paddock_proc::spawn_detached(&mut helper, env).unwrap());
                paddock_testkit::wait::wait_until("the test lets the command end", || {
                    marker("release").try_exists().unwrap()
                });
            }
            0
        }
        // It takes its own folder away, and ends once a sample behind that has the disk's answer.
        "removes its folder" => {
            std::fs::remove_dir(std::env::current_dir().unwrap()).unwrap();
            let record = PathBuf::from(std::env::var_os(DEAF).unwrap());
            let (records, trace) = (record.parent().unwrap(), record.file_name().unwrap());
            paddock_testkit::wait::wait_until("a sample of the folder that is gone", || {
                free_rooms(records, trace.to_str().unwrap()).contains(&Err(Unread::Failed))
            });
            0
        }
        "nothing" => 0,
        "facts that cannot be opened" => {
            let file = std::env::var(FACTS_FILE_VAR).unwrap();
            // A way that leads to itself, and on Windows a folder: neither can be opened, by an administrator either.
            #[cfg(unix)]
            std::os::unix::fs::symlink(&file, &file).unwrap();
            #[cfg(windows)]
            std::fs::create_dir(&file).unwrap();
            0
        }
        "deaf" => {
            #[cfg(unix)]
            signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::default()).unwrap();
            let file = PathBuf::from(std::env::var(DEAF).unwrap());
            std::fs::write(file, format!("{}\n", std::process::id())).unwrap();
            stay();
            0
        }
        "facts" => {
            let fact = Reuse {
                key: crate::programs::Key::new("ab12").unwrap(),
                kind: Slug::new("test-pass").unwrap(),
                answer: ReuseAnswer::Hit(None),
            };
            let line = crate::programs::FactLine {
                at: SystemClock.now_micros(),
                fact: Fact::Reuse(fact),
            };
            // As cargo says it, with no test line before it on the line.
            println!("\n   Compiling one v1.2.3\n    Finished `dev` profile in 1s");
            std::fs::write(
                std::env::var(FACTS_FILE_VAR).unwrap(),
                format!("{}\nno fact\n", line.text()),
            )
            .unwrap();
            0
        }
        // Until the helper and a sample with everything that the tests read are in the record.
        "leaves"
        | "leaves and fails"
        | "leaves one with its output"
        | "leaves one that inherits nothing" => {
            #[cfg(windows)]
            if what.ends_with("inherits nothing") {
                keep_the_output();
            }
            let record = std::env::var(FACTS_FILE_VAR)
                .unwrap()
                .replace("facts-", "programs-");
            let helper = sleeper();
            paddock_testkit::wait::wait_until("the record of the helper", || {
                let text = std::fs::read_to_string(&record).unwrap();
                let lines: Vec<Line> = text
                    .lines()
                    .filter_map(|l| Line::parse(l.as_bytes()).ok())
                    .collect();
                let has = |f: &dyn Fn(&Event) -> bool| lines.iter().any(|l| f(&l.event));
                has(&|e| matches!(e, Event::Sample(s) if says_all(s)))
                    && has(&|e| matches!(e, Event::ProgramStart(p) if p.process.pid() == helper))
            });
            if what == "leaves and fails" { 3 } else { 0 }
        }
        // Many lines of its own in both streams, and then the end of one that is ended or of one that is well.
        talk if talk.starts_with("talk ") => {
            for n in 0..TALK {
                println!("{talk} out {n}");
                eprintln!("{talk} err {n}");
            }
            if talk.ends_with("waits") {
                stay();
            }
            0
        }
        // Each way of this crate to say something to the person while programs may be ended.
        "speaks to nobody" => {
            let state = std::env::var(DEAF).unwrap();
            crate::warnings::hear();
            log::warn!("no run yet");
            crate::runner::announce(false, &Secrets::default(), "one", None, 1, "why", "next");
            let get = |k: &str| (k == "DEVKIT_RUN_DIR").then(|| state.clone());
            let host = crate::places::Host::none();
            let (mut cfg, _) = crate::config::Config::from_env(&get, &host);
            cfg.verbose = true;
            let session = crate::boot::session(cfg, &[], "one", "run");
            (session.say)("a line of the run");
            session.log.info("test", "seen", &[]);
            7
        }
        "three" => 3,
        // Prints what the test wants and is then still, in one read that needs no processor, until the test lets it go on. The second one has
        // started a helper before, which is in no group of the step.
        "still" | "hides one and is still" => {
            if what != "still" {
                let mut helper = me("sleep");
                helper
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                let env = paddock_proc::DetachedEnv::Only(&[]);
                drop(paddock_proc::spawn_detached(&mut helper, env).unwrap());
            }
            let at = std::env::var(LETS_GO).unwrap();
            let mut test = std::net::TcpStream::connect(at).unwrap();
            print!("{}", std::env::var(PRINTS).unwrap());
            std::io::Write::flush(&mut std::io::stdout()).unwrap();
            // It ends when its test closes the line, at the latest with the test itself, and after a minute in any case.
            test.set_read_timeout(Some(HANG_GUARD / 5)).unwrap();
            let _ = test.read(&mut [0]);
            0
        }
        other => panic!("{other}"),
    };
    std::process::exit(code);
}

fn me(what: &str) -> Command {
    let mut c = paddock_proc::command(std::env::current_exe().unwrap());
    c.args(["--exact", "launch::tests::child", "--nocapture"])
        .env(CHILD, what)
        .env(lifeline::VAR, test().to_string());
    c
}

/// The process of the test: this one, or the one that a program below it was given.
fn test() -> u32 {
    lifeline::from_env().unwrap_or_else(std::process::id)
}

/// Stands for a program that does not end. The launcher ends it; without that it ends when its test is gone, however that ended, or after
/// [`SLEEPER`].
fn stay() {
    let test = ProcessId::of(test());
    // Rests between two looks, and always as long: it stands for a program that does nothing, and a look is a sign of life.
    let gone = || test.is_none_or(|t| t.has_ended());
    let short = std::env::var_os(A_MINUTE).is_some();
    let life = if short { HANG_GUARD / 5 } else { SLEEPER };
    // One that outlives its test by so much was not ended by anybody: said by its exit code, never as a good end.
    if !paddock_testkit::wait::retry_within(life, SLEEPER / 120, gone) {
        std::process::exit(124);
    }
}

/// Set for the test program that is killed: where a program of its step writes its pid.
const KILLED: &str = "PADDOCK_RUN_KILLED";

/// Not a test of its own: a step that goes on, in a test program that is killed.
#[test]
fn a_step_of_a_killed_test() {
    let Some(file) = std::env::var_os(KILLED) else {
        return;
    };
    let mut command = me("hides a deaf one");
    command.env(DEAF, file);
    let step = Step::new(command, "cc", title("build"), Work::Test);
    assert!(run(step, None, &mut || None).is_ok());
}

/// A test run that is stopped from outside kills its tests, and no clean-up of theirs runs.
#[test]
fn a_killed_test_leaves_no_program_behind() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("deaf");
    let mut killed = paddock_proc::command(std::env::current_exe().unwrap())
        .args(["--exact", "launch::tests::a_step_of_a_killed_test"])
        .env(KILLED, &file)
        .env_remove(lifeline::VAR)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let helper = read_pid_file(&file, "the helper").expect_running("the helper");
    let above = ProcessId::of(killed.id()).unwrap();
    let mut all = paddock_proc::descendants_of(above).unwrap();
    assert!(!all.is_empty());
    all.push(helper);
    killed.kill().unwrap();
    killed.wait().unwrap();
    let left = || all.iter().any(|id| !id.has_ended());
    let gone = paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || !left());
    for id in all {
        kill_tree(id);
    }
    assert!(gone, "programs of a killed test still run");
}

/// How long a program lives that stands for one that does not end: longer than any wait for its end, or its natural end would pass for ours.
const SLEEPER: Duration = paddock_testkit::HANG_GUARD.saturating_mul(2);

/// A target that keeps the step's errors and the launcher's own lines.
#[derive(Default)]
struct Errors(std::sync::Mutex<Vec<u8>>);

impl Target for Errors {
    fn out(&self, _: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
    fn err(&self, piece: &[u8]) -> std::io::Result<()> {
        self.0.lock().unwrap().extend_from_slice(piece);
        Ok(())
    }
    fn one_place(&self) -> bool {
        false
    }
}

/// Runs the child in `what`, told to stop as soon as it runs when `stopped`, and gives its record.
fn launched(what: &str, limit: Option<Duration>, stopped: bool) -> (Ended, StepRecord) {
    launched_to(Arc::new(Own), what, limit, stopped)
}

/// [`launched`], with its output for `target`.
fn launched_to(
    target: Arc<dyn Target>,
    what: &str,
    limit: Option<Duration>,
    stopped: bool,
) -> (Ended, StepRecord) {
    let dir = tempfile::tempdir().unwrap();
    launched_in(dir.path(), target, what, limit, stopped)
}

/// [`launched_to`], with its record below `dir`.
fn launched_in(
    dir: &Path,
    target: Arc<dyn Target>,
    what: &str,
    limit: Option<Duration>,
    stopped: bool,
) -> (Ended, StepRecord) {
    let step = Step {
        target,
        limit,
        ..Step::new(me(what), "cc", title("build"), Work::Test)
    };
    let key = Reuse {
        key: crate::programs::Key::new("0f").unwrap(),
        kind: Slug::new("tree").unwrap(),
        answer: ReuseAnswer::Miss(MissReason::NoRecord),
    };
    let record = Record {
        folder: dir.to_path_buf(),
        trace: Id::new("ci-1-1-job").unwrap(),
        parent: Some(Span::step(id(7, 70), 3)),
        job: Some(title("job (linux, 1/2)")),
        // clock: data — how often a sample is taken; no verdict waits for one
        sample: Duration::from_secs(1),
        judge: None,
        listed: Arc::new(|p| p == "cc"),
        key: Some(Box::new(move || Some(key))),
        local: None,
        about: About::default(),
        made: None,
    };
    // The launcher asks while the command runs, so the first question is the moment to stop it.
    let mut due = stopped;
    let mut stop = || std::mem::take(&mut due).then_some(15);
    let ended = run(step, Some(record), &mut stop).unwrap_or_else(|e| match e {
        NotRun::Unrecorded(_, why) | NotRun::NoStart(_, why) => panic!("{why}"),
    });
    // The last test of the disk may still be on its way; on Windows its file has its name until then.
    paddock_testkit::wait::wait_until("the record alone, without the facts file", || {
        let left = std::fs::read_dir(dir.join("ci-1-1-job")).unwrap();
        left.count() == 1
    });
    let mut all = steps(dir, "ci-1-1-job");
    assert_eq!(all.len(), 1);
    let step = all.remove(0);
    assert!(step.whole(), "{:?}", step.why);
    (ended, step)
}

fn step_end(r: &StepRecord) -> &End {
    match &r.lines.last().unwrap().event {
        Event::StepEnd(e) => e,
        other => panic!("{other:?}"),
    }
}

fn step_pid(r: &StepRecord) -> u32 {
    match &r.lines[0].event {
        Event::StepStart(s, ..) => s.process.pid(),
        other => panic!("{other:?}"),
    }
}

/// The programs the step started with their ends; its own process runs under this test's name, not the one it was given.
fn programs_of(r: &StepRecord) -> Vec<(ProcessId, &End)> {
    let end = |span: &Span| {
        r.lines.iter().find_map(|l| match &l.event {
            Event::ProgramEnd(e) if l.place.span == *span => Some(e),
            _ => None,
        })
    };
    r.lines
        .iter()
        .filter_map(|l| match &l.event {
            Event::ProgramStart(p) if p.process.pid() != step_pid(r) => {
                Some((p.process, end(&l.place.span).expect("every program ends")))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_steps_result_and_its_tools_facts_are_in_the_record() {
    let (ended, r) = launched("facts", None, false);
    assert_eq!(
        (ended.status.unwrap().code(), ended.by),
        (Some(0), By::Itself)
    );
    let first = &r.lines[0];
    assert!(
        matches!(&first.event, Event::StepStart(s, Work::Test, about) if s.program.as_str() == "cc" && about.host.as_ref().is_some_and(|h| h.cores.is_ok()))
    );
    assert_eq!(first.place.parent.as_ref().unwrap().as_str(), "7-70-3");
    let facts = r
        .lines
        .iter()
        .filter(|l| matches!(l.event, Event::Fact(_)))
        .count();
    assert_eq!(
        (facts, r.dropped),
        (3, 1),
        "the step's key, the tool's fact, its build, and a line that is none"
    );
    let end = step_end(&r);
    assert_eq!((end.left, end.outcome), (Left::Code(0), Outcome::Ok));
    assert!(
        end.used.cpu_ms.is_ok() && end.used.output_bytes.is_ok_and(|b| b > 0),
        "{end:?}"
    );
    let (ended, r) = launched("three", None, false);
    assert_eq!(ended.status.unwrap().code(), Some(3));
    assert_eq!(
        (step_end(&r).left, step_end(&r).outcome),
        (Left::Code(3), Outcome::Failed)
    );
}

/// Whether a reading has the disk's free room, and more than one program and thread of the step.
fn says_all(s: &crate::programs::Sample) -> bool {
    s.disk_free_bytes.is_ok_and(|b| b > 0)
        && s.step_programs.is_ok_and(|n| n > 1)
        && s.step_threads.is_ok_and(|n| n > 1)
}

/// The disk is always slow here: it says its free room only when a reading without it stands behind the helper in the record. The step goes on
/// until a reading has all.
#[test]
fn a_helper_goes_on_after_a_good_step_and_ends_with_a_failed_one() {
    let dir = tempfile::tempdir().unwrap();
    let slow = disk::tests::hang(disk::tests::Asked::Room, dir.path());
    let records = dir.path().to_path_buf();
    let disk = std::thread::spawn(move || {
        paddock_testkit::wait::wait_until("a reading without the free room", || {
            let there = records.join("ci-1-1-job").try_exists().unwrap();
            let steps = there.then(|| steps_so_far(&records, "ci-1-1-job"));
            // The first line can be half written still.
            let mut begun = steps.iter().flatten().filter(|s| !s.lines.is_empty());
            begun.any(|step| {
                let own = step_pid(step);
                let helper = |l: &&Line| matches!(&l.event, Event::ProgramStart(p) if p.process.pid() != own);
                let mut behind = step.lines.iter().skip_while(|l| !helper(l));
                behind.any(|l| matches!(&l.event, Event::Sample(s) if s.disk_free_bytes.is_err()))
            })
        });
        drop(slow);
    });
    let (_, r) = launched_in(dir.path(), Arc::new(Own), "leaves", None, false);
    disk.join().unwrap();
    let [(helper, end)] = programs_of(&r)[..] else {
        panic!("{r:?}")
    };
    assert_eq!(
        (end.outcome, end.left),
        (Outcome::Released, Left::Unread(Unread::StillRunning))
    );
    assert!(helper.confirmed_running(), "the helper still runs");
    kill_tree(helper);
    let seen = r
        .lines
        .iter()
        .any(|l| matches!(&l.event, Event::Sample(s) if says_all(s)));
    assert!(seen, "{r:?}");
    assert!(step_end(&r).used.idle_ms.is_ok());
    let (_, r) = launched("leaves and fails", None, false);
    let [(helper, end)] = programs_of(&r)[..] else {
        panic!("{r:?}")
    };
    assert_eq!(end.outcome, Outcome::SteppedDown);
    // The launcher has sent the end and does not wait for it; the system takes a moment.
    paddock_testkit::wait::wait_until("the helper of a failed step has ended", || {
        helper.has_ended()
    });
}

/// What a record says of the output that is not there.
fn cuts(of: &StepRecord) -> Vec<Cut> {
    let cut = |l: &Line| match &l.event {
        Event::Fact(Fact::Cut(cut)) => Some(*cut),
        _ => None,
    };
    of.lines.iter().filter_map(cut).collect()
}

/// A helper that still has the step's output can hold back the command's last lines, so the log says it, beside the helper's name.
#[test]
fn an_output_that_is_still_held_open_at_the_end_is_said() {
    // On Windows a helper inherits the command's own output, too, although its output is closed. The third row is the control for that.
    for (what, held) in [
        ("leaves one with its output", true),
        ("leaves", cfg!(windows)),
        ("leaves one that inherits nothing", false),
    ] {
        let target = Arc::new(Errors::default());
        let (ended, r) = launched_to(target.clone(), what, None, false);
        for (helper, _) in programs_of(&r) {
            kill_tree(helper);
        }
        assert!(ended.status.unwrap().success());
        let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
        let line = said.lines().find(|l| l.contains("the step left 1 that"));
        let line = line.unwrap_or_else(|| panic!("{said}"));
        assert_eq!(
            line.contains("its last lines may be missing"),
            held,
            "{said}"
        );
        // The record says it too, for whoever has no log.
        let want: &[Cut] = if held { &[Cut::MayMissLast] } else { &[] };
        assert_eq!(cuts(&r), want, "{what}");
    }
}

/// A command that the system does not end holds no step for ever: the step has the result it would have had, and says who may still run.
#[test]
fn a_step_whose_command_does_not_end_is_over_with_its_own_result() {
    // Once after a fault of the launcher's own, and once with the command itself still there: it had its wait and gets no second one.
    for (fault, runs) in [(false, false), (true, false), (false, true)] {
        let target = Arc::new(Errors::default());
        STAYS.set(true);
        if !runs {
            LEFTOVER.set(Some(Leftover::NotKnown("told to end".into())));
        }
        let mut step = Step {
            target: target.clone(),
            limit: Some(Duration::ZERO),
            ..Step::new(me("sleep"), "cc", title("build"), Work::Test)
        };
        step.command.env(A_MINUTE, "");
        let mut stop = || {
            assert!(!fault, "the test's own fault");
            None
        };
        let ended = run(step, None, &mut stop);
        STAYS.set(false);
        let Ok(ended) = ended else {
            panic!("it did not run")
        };
        assert_eq!((ended.by, ended.status), (By::Limit, None));
        let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
        assert_eq!(said.contains("is not known: told to end"), !runs, "{said}");
        assert_eq!(
            said.contains("1 of the step's programs did not end"),
            runs,
            "{said}"
        );
        assert!(!said.contains("told to end once more"), "{said}");
        assert!(said.contains(": a line about the wait"), "{said}");
    }
}

#[test]
fn a_step_over_its_limit_and_one_that_is_stopped_are_cancelled() {
    // clock: expires — `me("sleep")`, which does not end
    let (ended, r) = launched("sleep", Some(Duration::from_millis(300)), false);
    assert_eq!(ended.by, By::Limit);
    assert_eq!(step_end(&r).outcome, Outcome::Cancelled);
    let (ended, r) = launched("sleep", None, true);
    assert_eq!(ended.by, By::Stop(15));
    assert_eq!(step_end(&r).outcome, Outcome::Cancelled);
    #[cfg(unix)]
    assert_eq!(
        step_end(&r).left,
        Left::Signal(15),
        "the signal itself was passed on"
    );
}

/// A stop finds what no look at the step's group or its tree finds any more: a helper with a group of its own that does not hear the
/// signal, whose parent does.
#[test]
fn a_stop_leaves_no_helper_that_hid_itself_and_does_not_hear_it() {
    stopped_with_a_hidden_helper(false);
}

/// Of a helper that cannot be looked at nobody knows that it has ended: the end of the step deals with it too.
#[test]
fn a_helper_that_cannot_be_looked_at_is_not_taken_for_ended() {
    stopped_with_a_hidden_helper(true);
}

fn stopped_with_a_hidden_helper(unread: bool) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("deaf");
    let mut command = me("hides a deaf one");
    command.env(DEAF, &file);
    let step = Step::new(command, "cc", title("build"), Work::Test);
    let mut helper = None;
    // Asked for once, when the helper no longer hears it.
    let mut stop = || {
        if helper.is_none() {
            let said = look_pid_file(&file).ok();
            helper = said.map(|r| r.expect_running("the helper"));
            UNREAD.with_borrow_mut(|ids| ids.extend(helper.filter(|_| unread)));
            return helper.map(|_| 15);
        }
        None
    };
    let Ok(ended) = run(step, None, &mut stop) else {
        panic!("it did not run")
    };
    let helper = helper.unwrap();
    // The launcher has sent the end and does not wait for it; the system takes a moment.
    let gone = std::panic::catch_unwind(|| {
        paddock_testkit::wait::wait_until("the helper has ended", || helper.has_ended());
    });
    kill_tree(helper);
    assert!(gone.is_ok(), "the helper still runs");
    assert_eq!(ended.by, By::Stop(15));
}

/// Runs a step whose helper hid itself and does not hear a stop, stops it, and then calls `turn` with the helper each time the launcher asks
/// for a stop. What the launcher said is the answer. Nobody of it is left.
#[cfg(unix)]
fn stopped_and_watched(turn: &mut dyn FnMut(ProcessId)) -> (Ended, String) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("deaf");
    let mut command = me("hides a deaf one");
    command.env(DEAF, &file).env(A_MINUTE, "");
    let target = Arc::new(Errors::default());
    let step = Step {
        target: target.clone(),
        ..Step::new(command, "cc", title("build"), Work::Test)
    };
    let mut helper = None;
    let mut stop = || {
        if let Some(helper) = helper {
            turn(helper);
            return None;
        }
        let said = look_pid_file(&file).ok();
        helper = said.map(|r| r.expect_running("the helper"));
        helper.map(|_| 15)
    };
    let ended = run(step, None, &mut stop);
    kill_tree(helper.expect("it was started"));
    UNREAD.take();
    let Ok(ended) = ended else {
        panic!("it did not run")
    };
    let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
    (ended, said)
}

/// One look below a stopped command that failed can have missed somebody whom no later look finds, so it is said although the next one works.
#[cfg(unix)]
#[test]
fn a_look_below_that_failed_once_is_said_at_the_end() {
    for blind in [false, true] {
        LOOKS.take();
        BLIND.set(blind);
        let (_, said) = stopped_and_watched(&mut |helper| {
            if LOOKS.with_borrow(Vec::len) >= 3 {
                kill_tree(helper);
            }
        });
        assert!(!BLIND.get(), "the look was taken");
        assert_eq!(said.contains(BELOW_UNREAD), blind, "{said}");
    }
}

/// Whether a helper that cannot be looked at has ended is not known, so the end of the command is not the end of the wait for it.
#[cfg(unix)]
#[test]
fn the_wait_after_a_stop_goes_on_for_a_helper_that_cannot_be_looked_at() {
    LOOKS.take();
    let mut turns = 0;
    let (ended, _) = stopped_and_watched(&mut |helper| {
        UNREAD.with_borrow_mut(|ids| {
            if turns == 0 {
                ids.push(helper);
            }
        });
        // The command has ended: the launcher took a look because of that.
        if LOOKS.with_borrow(|looks| looks.iter().any(|(_, ended)| *ended)) {
            turns += 1;
        }
        if turns == 3 {
            kill_tree(helper);
            paddock_testkit::wait::wait_until("the helper has ended", || helper.has_ended());
            UNREAD.take();
        }
    });
    assert!(turns >= 3, "it asked {turns} times after the command's end");
    assert_eq!(ended.by, By::Stop(15));
}

/// A stop was passed on, and then the launcher's own code failed: a command that doesn't hear the stop is still ended when its time is over.
#[cfg(unix)]
#[test]
fn a_fault_after_a_stop_does_not_keep_a_deaf_command_alive() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("deaf");
    let mut command = me("deaf");
    command.env(DEAF, &file).env(A_MINUTE, "");
    let step = Step::new(command, "cc", title("build"), Work::Test);
    let mut told = false;
    let mut stop = || {
        assert!(!told, "the test's own fault");
        told = file.try_exists().unwrap();
        told.then_some(15)
    };
    let Ok(ended) = run(step, None, &mut stop) else {
        panic!("it did not run")
    };
    assert_eq!(ended.by, By::Stop(15));
    // One that nobody ends gives up by itself after a minute, with a code of its own.
    let status = ended.status.unwrap();
    assert_eq!(status.code(), None, "{status}");
}

/// A step that ended well leaves its helpers alone. One that cannot be looked at is said to be unknown, and never left out.
#[test]
fn a_good_step_says_which_helper_it_could_not_look_at() {
    let dir = tempfile::tempdir().unwrap();
    let test = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    test.set_nonblocking(true).unwrap();
    let mut command = me("hides one and is still");
    command
        .env(LETS_GO, test.local_addr().unwrap().to_string())
        .env(PRINTS, "");
    let target = Arc::new(Errors::default());
    let step = Step {
        target: target.clone(),
        ..Step::new(command, "cc", title("build"), Work::Test)
    };
    let record = Record {
        folder: dir.path().into(),
        trace: Id::new("one").unwrap(),
        parent: None,
        job: None,
        sample: HANG_GUARD,
        judge: None,
        listed: Arc::new(|_| true),
        key: None,
        local: None,
        about: About::default(),
        made: None,
    };
    let (mut its, mut helper) = (None, None);
    let mut let_go = || {
        its = its.take().or_else(|| test.accept().ok().map(|(s, _)| s));
        // The watcher has written it down: from here on it is known without its parent.
        let run = read_folder(dir.path(), &Id::new("one").unwrap()).ok();
        let seen = run
            .as_ref()
            .and_then(|run| run.parts().0.first())
            .and_then(|s| {
                // The command itself has such a line too, once it is another program than the one that was typed.
                let command = step_pid(s);
                let program = |l: &Line| match &l.event {
                    Event::ProgramStart(s) if s.process.pid() != command => Some(s.process),
                    _ => None,
                };
                s.lines.iter().find_map(program)
            });
        if helper.is_none() && its.is_some() && seen.is_some() {
            helper = seen;
            UNREAD.with_borrow_mut(|ids| ids.extend(seen));
            its = None;
        }
        None
    };
    let ended = run(step, Some(record), &mut let_go);
    let helper = helper.expect("the helper was seen");
    let lives = !helper.has_ended();
    kill_tree(helper);
    let Ok(ended) = ended else {
        panic!("it did not run")
    };
    assert!(ended.status.unwrap().success() && lives, "{ended:?}");
    let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
    if cfg!(windows) {
        // Nobody hides from the job, and who is in it runs: that is an answer, whatever a look at the program itself says.
        let named = format!("({})", helper.pid());
        assert!(
            said.contains("the step left 1 that goes on") && said.contains(&named),
            "{said}"
        );
        return;
    }
    let named = format!("({}) could not be looked at", helper.pid());
    assert!(
        said.contains("is not known: ") && said.contains(&named),
        "{said}"
    );
    let all = steps(dir.path(), "one");
    let left = |l: &Line| matches!(l.event, Event::Fact(Fact::Leftover(Err(Unread::Failed))));
    assert!(all[0].lines.iter().any(left), "{:?}", all[0]);
}

/// After a fault of the launcher's own the step still has its limit, and its programs are still looked at: here only a look ends it.
#[test]
fn a_fault_of_the_launcher_takes_neither_the_limit_nor_the_looks_away() {
    // clock: data — how long a step may take that never ends by itself
    let limit = Duration::from_secs(1);
    let judge = Limits {
        silence: limit,
        spin: HANG_GUARD,
        ends: true,
    };
    for (limit, judge) in [(Some(limit), None), (None, Some(judge))] {
        let dir = tempfile::tempdir().unwrap();
        let target = Arc::new(Errors::default());
        let step = Step {
            target: target.clone(),
            limit,
            ..Step::new(me("sleep"), "cc", title("build"), Work::Test)
        };
        let record = Record {
            folder: dir.path().into(),
            trace: Id::new("one").unwrap(),
            parent: None,
            job: None,
            sample: HANG_GUARD,
            judge,
            listed: Arc::new(|_| true),
            key: None,
            local: None,
            about: About::default(),
            made: None,
        };
        let Ok(ended) = run(step, Some(record), &mut || panic!("a stop")) else {
            panic!("it did not run")
        };
        let by = ended.by;
        assert!(
            if limit.is_some() {
                by == By::Limit
            } else {
                matches!(by, By::Judge(_))
            },
            "{ended:?}"
        );
        let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
        assert!(said.contains("own watch over this step failed"), "{said}");
    }
}

/// The system does not say whether the command has ended: the step has its limit all the same, and one that ends keeps its result.
#[test]
fn a_command_that_the_system_says_nothing_of_is_still_watched() {
    // clock: data — how long a step may take that never ends by itself
    let limit = Some(Duration::from_secs(1));
    for (what, limit) in [("sleep", limit), ("three", None)] {
        SILENT.set(true);
        let target = Arc::new(Errors::default());
        let (ended, _) = launched_to(target.clone(), what, limit, false);
        SILENT.set(false);
        if limit.is_some() {
            assert_eq!(ended.by, By::Limit);
        } else {
            let code = ended.status.unwrap().code();
            assert_eq!((code, ended.by), (Some(3), By::Itself));
        }
        let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
        assert!(
            said.contains("whether the command had ended: no word"),
            "{said}"
        );
    }
}

/// A program that looks gone still runs while the system can say that it does: then the step is not over, and its status is not lost.
#[test]
fn a_command_that_only_looks_gone_is_waited_for() {
    SILENT.set(true);
    LOOKS_GONE.set(true);
    let (ended, _) = launched("three", None, false);
    SILENT.set(false);
    LOOKS_GONE.set(false);
    let code = ended.status.and_then(|s| s.code());
    assert_eq!((code, ended.by), (Some(3), By::Itself));
}

/// The same with a real one: its first thread has ended, and Linux shows it as gone while another thread runs on.
#[cfg(target_os = "linux")]
#[test]
fn a_command_without_its_first_thread_keeps_its_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    let (gone, release) = (dir.path().join("gone"), dir.path().join("release"));
    let tool = paddock_testkit::StandIn::new(dir.path(), "tool")
        .answers(paddock_testkit::Actions::new().loses_its_first_thread(&gone, &release))
        .install()
        .unwrap();
    let command = paddock_proc::attached_command(tool.program());
    let step = Step::new(command, "tool", title("build"), Work::Test);
    // The launcher asks this at each turn, right after its look at the command.
    let mut looks = 0;
    let mut stop = || {
        looks += u32::from(gone.try_exists().unwrap());
        if looks == 5 {
            std::fs::write(&release, "").unwrap();
        }
        None
    };
    SILENT.set(true);
    let ended = run(step, None, &mut stop);
    SILENT.set(false);
    let Ok(ended) = ended else {
        panic!("it did not run")
    };
    let code = ended.status.and_then(|s| s.code());
    assert_eq!((code, ended.by), (Some(3), By::Itself));
}

/// A file of a test's child, beside the file named by [`DEAF`].
fn marker(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(DEAF).unwrap()).with_extension(name)
}

/// The programs below a stopped command have the time the command has: one that cleans up finishes it.
#[cfg(unix)]
#[test]
fn a_program_below_has_time_to_clean_up_after_a_stop() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("x");
    let mut command = me("has one that cleans up");
    command.env(DEAF, &file);
    let step = Step::new(command, "cc", title("build"), Work::Test);
    let mut sent = false;
    let mut stop = || {
        if !sent {
            sent = file.with_extension("ready").try_exists().unwrap();
            return sent.then_some(15);
        }
        let above = look_pid_file(&file.with_extension("command")).ok();
        if above.is_some_and(|r| r.has_ended()) {
            std::fs::write(file.with_extension("release"), "").unwrap();
        }
        None
    };
    let Ok(ended) = run(step, None, &mut stop) else {
        panic!("it did not run")
    };
    assert_eq!(ended.by, By::Stop(15));
    assert!(
        file.with_extension("cleaned").try_exists().unwrap(),
        "the clean-up of the program below was cut off"
    );
}

/// Each look reads every process of the machine, so a waiting stop takes one only now and then, and one more when the command has ended.
/// Both are asked of the looks that were taken: load can only put them further apart.
#[cfg(unix)]
#[test]
fn a_waiting_stop_looks_below_seldom_and_once_more_at_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let (ready, release) = (dir.path().join("ready"), dir.path().join("release"));
    let script = format!(
        r#"trap 'while [ ! -e {} ]; do sleep 0.01; done; exit 0' TERM; sleep 60 & : > {}; wait"#,
        release.display(),
        ready.display()
    );
    let mut command = paddock_proc::attached_command("sh");
    command.args(["-c", &script]);
    let step = Step::new(command, "sh", title("build"), Work::Test);
    let mut sent = false;
    let mut stop = || {
        if !sent {
            sent = ready.try_exists().unwrap();
            return sent.then_some(15);
        }
        // Two looks are all the test asks for. A number of turns can outlast the time after which everything is ended.
        if LOOKS.with_borrow(Vec::len) == 2 {
            std::fs::write(&release, "").unwrap();
        }
        None
    };
    let Ok(_) = run(step, None, &mut stop) else {
        panic!("it did not run")
    };
    let looks = LOOKS.with_borrow(Clone::clone);
    let end = looks.iter().position(|(_, ended)| *ended);
    let while_it_ran = &looks[..end.expect("no look was taken once the command had ended")];
    assert!(while_it_ran.len() > 1, "{looks:?}");
    for pair in while_it_ran.windows(2) {
        assert!(
            pair[1].0 - pair[0].0 >= LOOK_BELOW,
            "looked again too soon: {looks:?}"
        );
    }
}

/// A helper that the command starts while it is being stopped does not stay (ER-51).
#[cfg(unix)]
#[test]
fn a_helper_started_during_a_stop_is_gone_afterwards() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("deaf");
    let mut command = me("starts one late");
    command.env(DEAF, &file);
    let step = Step::new(command, "cc", title("build"), Work::Test);
    let (mut sent, mut turns, mut released, mut helper) = (false, 0, false, None);
    // The launcher looks below every LOOK_BELOW and sleeps a TURN at least between two questions: so many questions hold one look.
    let holds_a_look = LOOK_BELOW.as_millis() / TURN.as_millis() + 1;
    let mut stop = || {
        if !sent {
            sent = file.with_extension("ready").try_exists().unwrap();
            return sent.then_some(15);
        }
        if helper.is_none() {
            helper = look_pid_file(&file)
                .ok()
                .map(|r| r.expect_running("the helper"));
            return None;
        }
        turns += 1;
        if turns <= holds_a_look {
            return None;
        }
        if !std::mem::replace(&mut released, true) {
            std::fs::write(file.with_extension("release"), "").unwrap();
        }
        None
    };
    let Ok(ended) = run(step, None, &mut stop) else {
        panic!("it did not run")
    };
    let helper = helper.expect("the helper was started");
    let gone = std::panic::catch_unwind(|| {
        paddock_testkit::wait::wait_until("the late helper has ended", || helper.has_ended());
    });
    kill_tree(helper);
    assert!(gone.is_ok(), "the late helper still runs");
    assert_eq!(ended.by, By::Stop(15));
}

/// The free room of each sample of the run `trace` so far.
fn free_rooms(records: &Path, trace: &str) -> Vec<crate::programs::Reading<u64>> {
    if !records.join(trace).try_exists().unwrap() {
        return Vec::new();
    }
    let all = steps_so_far(records, trace);
    let lines = all.iter().flat_map(|s| &s.lines);
    let room = |l: &Line| match &l.event {
        Event::Sample(s) => Some(s.disk_free_bytes),
        _ => None,
    };
    lines.filter_map(room).collect()
}

/// The free space of a sample is that of the disk the step works on: asked at the step's own folder, not at some other one. The disk is
/// always slow here: it answers only when the folder is gone and four samples without an answer lie behind that.
#[cfg(unix)]
#[test]
fn the_disk_of_a_sample_is_asked_at_the_steps_folder() {
    let dir = tempfile::tempdir().unwrap();
    let (folder, records) = (dir.path().join("work"), dir.path().join("records"));
    std::fs::create_dir(&folder).unwrap();
    let mut command = me("removes its folder");
    command.env(DEAF, records.join("disk")).current_dir(&folder);
    let step = Step::new(command, "cc", title("build"), Work::Test);
    let (_, mut record, _) = talking(
        dir.path(),
        "alone",
        std::fs::File::create(dir.path().join("x")).unwrap(),
    );
    record.trace = Id::new("disk").unwrap();
    // clock: data — how often a sample is taken; the command ends when one is there
    record.sample = Duration::from_millis(50);
    let slow = disk::tests::hang(disk::tests::Asked::Room, &records);
    let over = Arc::new(AtomicBool::new(false));
    let (is_over, seen) = (Arc::clone(&over), records.clone());
    let disk = std::thread::spawn(move || {
        let mut gone_at = None;
        paddock_testkit::wait::wait_until("four samples without an answer", || {
            let taken = free_rooms(&seen, "disk").len();
            if gone_at.is_none() && !folder.try_exists().unwrap() {
                gone_at = Some(taken);
            }
            gone_at.is_some_and(|n| taken >= n + 4) || is_over.load(Ordering::SeqCst)
        });
        drop(slow);
    });
    let ended = run(step, Some(record), &mut || None);
    over.store(true, Ordering::SeqCst);
    disk.join().unwrap();
    let Ok(ended) = ended else {
        panic!("it did not run")
    };
    assert_eq!(ended.by, By::Itself);
    let rooms = free_rooms(&records, "disk");
    assert!(rooms.contains(&Err(Unread::Failed)), "{rooms:?}");
}

/// What the wait for room could not do is in the record, not only on the screen (ER-33): a late step was not given its one thread.
#[test]
fn what_the_wait_for_room_could_not_do_is_in_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let records = dir.path().join("records");
    let (_, mut record, _) = talking(
        dir.path(),
        "alone",
        std::fs::File::create(dir.path().join("x")).unwrap(),
    );
    record.trace = Id::new("room").unwrap();
    let mut step = Step::new(me("facts"), "cc", title("build"), Work::Test);
    // clock: data — how long the record says the wait was
    let held = Duration::from_secs(3);
    step.facts = [
        ("room-processor", AnswerWord::Silent),
        ("room-threads", AnswerWord::Unchanged),
    ]
    .into_iter()
    .filter_map(|(service, word)| Service::waited_for(service, held, word))
    .map(Fact::Service)
    .collect();
    let Ok(_) = run(step, Some(record), &mut || None) else {
        panic!("it did not run")
    };
    let read = read_folder(&records, &Id::new("room").unwrap()).unwrap();
    let said: Vec<(String, Answer)> = read.parts().0[0]
        .lines
        .iter()
        .filter_map(|l| match &l.event {
            Event::Fact(Fact::Service(s)) => Some((s.service.as_str().to_string(), s.answer)),
            _ => None,
        })
        .filter(|(service, _)| service.starts_with("room-"))
        .collect();
    let want = [
        ("room-processor", AnswerWord::Silent),
        ("room-threads", AnswerWord::Unchanged),
    ];
    assert_eq!(
        said,
        want.map(|(service, word)| (service.to_string(), Answer::Word(word)))
    );
}

/// The step's end stands before what takes long to measure, and a file that was not measured in time says so.
#[test]
fn a_steps_end_is_written_before_what_it_made() {
    let dir = tempfile::tempdir().unwrap();
    let records = dir.path().join("records");
    let (_, mut record, _) = talking(
        dir.path(),
        "alone",
        std::fs::File::create(dir.path().join("x")).unwrap(),
    );
    record.trace = Id::new("made").unwrap();
    record.made = Some(Box::new(|_| {
        vec![Made::File {
            file: FileName::new("part.bin").unwrap(),
            bytes: Err(Unread::Failed),
            sha256: Err(Unread::Failed),
        }]
    }));
    let step = Step::new(me("facts"), "cc", title("build"), Work::Test);
    let Ok(_) = run(step, Some(record), &mut || None) else {
        panic!("it did not run")
    };
    let read = read_folder(&records, &Id::new("made").unwrap()).unwrap();
    let step = &read.parts().0[0];
    assert!(step.whole(), "{:?}", step.why);
    let at = |want: fn(&Event) -> bool| step.lines.iter().position(|l| want(&l.event)).unwrap();
    let ended = at(|e| matches!(e, Event::StepEnd(_)));
    let made = at(|e| matches!(e, Event::Fact(Fact::Output(_))));
    assert!(ended < made, "the end at {ended}, what was made at {made}");
}

/// A target that says it made the step wait, and ends no line of it.
struct Slow(Duration);

impl Target for Slow {
    fn out(&self, _: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
    fn err(&self, _: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
    fn one_place(&self) -> bool {
        true
    }
    fn held(&self) -> Duration {
        self.0
    }
}

/// The time in which the step's own log held it up is in its record, as the service that the step waited for, and is no time of its limit.
#[test]
fn the_time_a_step_was_held_by_its_log_is_a_fact_of_its_record_and_not_its_own() {
    let dir = tempfile::tempdir().unwrap();
    // clock: data — the time a target says it held the step up
    let hour = Duration::from_secs(3600);
    // A step that was not held needs a program that does not end by itself, or it can be over before its limit is looked at.
    for (held, program, want) in [(hour, "talk alone", 1), (Duration::ZERO, "sleep", 0)] {
        let trace = format!("held-{want}");
        let (step, mut record, _) = talking(
            dir.path(),
            "alone",
            std::fs::File::create(dir.path().join("x")).unwrap(),
        );
        record.trace = Id::new(&trace).unwrap();
        // Over at once, but for the time that is not the step's.
        let step = Step {
            target: Arc::new(Slow(held)),
            limit: Some(Duration::ZERO),
            command: me(program),
            ..step
        };
        let Ok(ended) = run(step, Some(record), &mut || None) else {
            panic!("it did not run")
        };
        assert_eq!(ended.by, [By::Limit, By::Itself][want], "{held:?}");
        let all = steps(&dir.path().join("records"), &trace);
        let waited: Vec<(&str, u64)> = all[0]
            .lines
            .iter()
            .filter_map(|l| match &l.event {
                Event::Fact(Fact::Service(s)) => Some((s.service.as_str(), s.duration_ms)),
                _ => None,
            })
            .collect();
        assert_eq!(waited, [("run-log", 3_600_000)][..want]);
    }
}

/// Without a record a step has its output, its limits and its result all the same.
#[test]
fn a_step_without_a_record_has_its_limits_and_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (said, known) = channel();
    let step = Step {
        // clock: expires — `me("sleep")`, which shows no sign of life
        still: Still::Ends(Duration::from_millis(400)),
        started: Some(Box::new(move |id| said.send(id).unwrap())),
        ..Step::new(me("sleep"), "cc", title("a"), Work::Test)
    };
    let Ok(ended) = run(step, None, &mut || None) else {
        panic!("it did not run")
    };
    assert_eq!(ended.by, By::Still);
    assert!(ended.quiet.is_some_and(|q| q >= Duration::from_millis(400)));
    let id = known.recv().unwrap().expect("who it is");
    assert!(id.has_ended());
    // The control: the same limit, and a command that ends by itself.
    let step = Step {
        still: Still::Ends(HANG_GUARD),
        ..Step::new(me("three"), "cc", title("a"), Work::Test)
    };
    let Ok(ended) = run(step, None, &mut || None) else {
        panic!("it did not run")
    };
    assert_eq!(
        (ended.status.unwrap().code(), ended.by),
        (Some(3), By::Itself)
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// How many lines a step of the tests below prints to each stream.
const TALK: usize = 2000;

/// A step that talks into `log`, recorded below `dir`.
fn talking(dir: &Path, what: &str, log: std::fs::File) -> (Step, Record, Arc<LogFile>) {
    let target = Arc::new(LogFile::new(log));
    let command = me(&format!("talk {what}"));
    let step = Step {
        target: Arc::clone(&target) as Arc<dyn Target>,
        ..Step::new(command, "cc", title(what), Work::Test)
    };
    let record = Record {
        folder: dir.join("records"),
        trace: Id::new("push-1").unwrap(),
        parent: None,
        job: None,
        // clock: data — how often a sample is taken; no verdict waits for one
        sample: Duration::from_secs(5),
        judge: None,
        listed: Arc::new(|_| true),
        key: None,
        local: None,
        about: About::default(),
        made: None,
    };
    (step, record, target)
}

/// Two rows of a push check at once, one of them cancelled: each has its log with its own lines and only those, and the other is well.
#[test]
fn two_steps_at_once_write_two_logs_and_a_stop_of_one_leaves_the_other_alone() {
    let dir = tempfile::tempdir().unwrap();
    let log = |what: &str| dir.path().join(format!("{what}.log"));
    let read = |what: &str| std::fs::read_to_string(log(what)).unwrap_or_default();
    let begin = std::sync::Barrier::new(2);
    let row = |what: &str, stop: Stop<'_>| {
        let file = std::fs::File::create(log(what)).unwrap();
        let (step, record, target) = talking(dir.path(), what, file);
        begin.wait();
        let Ok(ended) = run(step, Some(record), stop) else {
            panic!("{what} did not run")
        };
        assert_eq!(target.fault(), None);
        ended
    };
    let (stopped, well) = std::thread::scope(|s| {
        // It is stopped once it has said everything, so that its log is known whole.
        let one = s.spawn(|| {
            let (mut told, last) = (false, format!("err {}\n", TALK - 1));
            row("one waits", &mut || {
                let due = !told && read("one waits").contains(&last);
                told |= due;
                due.then_some(15)
            })
        });
        let two = s.spawn(|| row("two", &mut || None));
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_eq!(stopped.by, By::Stop(15));
    assert_eq!(
        (well.status.unwrap().code(), well.by),
        (Some(0), By::Itself)
    );
    for (what, other) in [("one waits", "two"), ("two", "one waits")] {
        let text = read(what);
        assert!(!text.contains(&format!("talk {other}")), "{what}");
        // One pipe: the lines stand in the order in which they were said.
        let said: Vec<&str> = text.lines().filter(|l| l.contains("talk ")).collect();
        let want: Vec<String> = (0..TALK)
            .flat_map(|n| ["out", "err"].map(|to| format!("talk {what} {to} {n}")))
            .collect();
        assert_eq!(said.len(), want.len(), "{what}");
        for (said, want) in said.iter().zip(&want) {
            // The first one stands behind what the test program says itself.
            assert!(said.ends_with(want.as_str()), "{said} / {want}");
        }
    }
}

/// A log on a disk that takes nothing: the step is well and prints to its end, and the log says why it is short.
#[test]
fn a_log_that_cannot_be_written_costs_the_log_and_not_the_step() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.log");
    std::fs::write(&path, "").unwrap();
    // Opened to read: every write is refused.
    let file = std::fs::File::open(&path).unwrap();
    let (step, record, target) = talking(dir.path(), "alone", file);
    let Ok(ended) = run(step, Some(record), &mut || None) else {
        panic!("it did not run")
    };
    assert_eq!(
        (ended.status.unwrap().code(), ended.by),
        (Some(0), By::Itself)
    );
    assert!(target.fault().is_some());
    assert_eq!(std::fs::read(&path).unwrap(), b"");
    // Nobody can read it in the log itself.
    let all = steps(&dir.path().join("records"), "push-1");
    assert_eq!(cuts(&all[0]), [Cut::Lost]);
}

/// A record of the run `trace` that asks for nothing but itself.
fn plain_record(folder: &Path, trace: &str) -> Record {
    Record {
        folder: folder.to_path_buf(),
        trace: Id::new(trace).unwrap(),
        parent: None,
        job: None,
        sample: HANG_GUARD,
        judge: None,
        listed: Arc::new(|_| true),
        key: None,
        local: None,
        about: About::default(),
        made: None,
    }
}

/// What a record should have and has not is counted in it and said with its reason: the facts of the tools that cannot be opened, a key
/// whose thread stopped, and the file of the command line.
#[test]
fn what_a_record_has_not_is_counted_and_said() {
    let dir = tempfile::tempdir().unwrap();
    let ran = |trace: &str, what: &str, change: &dyn Fn(&mut Record)| {
        let target = Arc::new(Errors::default());
        let mut record = plain_record(dir.path(), trace);
        change(&mut record);
        let step = Step {
            target: target.clone(),
            ..Step::new(me(what), "cc", title("build"), Work::Test)
        };
        assert!(run(step, Some(record), &mut || None).is_ok(), "{trace}");
        let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
        let left = steps(dir.path(), trace)[0].clone();
        (left.dropped, said)
    };
    let (none, said) = ran("whole", "nothing", &|_| ());
    assert_eq!((none, said.as_str()), (0, ""));
    let (one, said) = ran("facts", "facts that cannot be opened", &|_| ());
    assert!(
        one == 1 && said.contains("tools could not be read: "),
        "{one}, {said}"
    );
    let (one, said) = ran("key", "nothing", &|r| {
        r.key = Some(Box::new(|| panic!("a key")))
    });
    assert!(
        one == 1 && said.contains("key of its result was not worked out: its thread"),
        "{one}, {said}"
    );
    // The file of the command line is no part of the record, so nothing is missing in that. Where it should be made, one stands already.
    let own = ProcessId::of(std::process::id()).unwrap();
    let first: u32 = next_span(own)
        .as_str()
        .rsplit('-')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    std::fs::create_dir(dir.path().join("local")).unwrap();
    for n in first..first + 500 {
        let file = local_file_of(dir.path(), &Id::new("local").unwrap(), &Span::step(own, n));
        std::fs::write(file, "").unwrap();
    }
    let (none, said) = ran("local", "nothing", &|r| {
        r.local = Some(LocalCommand {
            shown: "cc".into(),
            repeat: crate::safe::Repeat::Masked,
        });
    });
    assert!(
        none == 0 && said.contains("no file of its command line"),
        "{none}, {said}"
    );
}

/// A target whose output fails with this, and whose errors come through.
struct Fails(std::io::ErrorKind, Errors);

impl Target for Fails {
    fn out(&self, _: &[u8]) -> std::io::Result<()> {
        Err(self.0.into())
    }
    fn err(&self, piece: &[u8]) -> std::io::Result<()> {
        self.1.err(piece)
    }
    fn one_place(&self) -> bool {
        false
    }
}

/// `run -- command > file` on a full disk: the command succeeds and a part of the file is missing. That is said. A reader that has closed
/// wanted no more, and that is not.
#[test]
fn output_that_could_not_be_passed_on_is_said() {
    use std::io::ErrorKind::{BrokenPipe, StorageFull};
    for (kind, is_said) in [(StorageFull, true), (BrokenPipe, false)] {
        let target = Arc::new(Fails(kind, Errors::default()));
        let dir = tempfile::tempdir().unwrap();
        let step = Step {
            target: target.clone(),
            ..Step::new(me("facts"), "cc", title("build"), Work::Test)
        };
        let record = plain_record(dir.path(), "one");
        assert!(run(step, Some(record), &mut || None).is_ok());
        let said = String::from_utf8(target.1.0.lock().unwrap().clone()).unwrap();
        assert_eq!(
            said.contains("printed is lost"),
            is_said,
            "{kind:?}: {said}"
        );
        let want: &[Cut] = if is_said { &[Cut::Lost] } else { &[] };
        assert_eq!(cuts(&steps(dir.path(), "one")[0]), want, "{kind:?}");
    }
}

/// What a step made can take longer to measure than its end may take: that is no silent disk, the record is whole, and the time is not the
/// step's.
#[test]
fn a_long_measurement_is_no_silent_disk_and_no_time_of_the_step() {
    // clock: data — the end may take twice this, which is longer than the longest time a runner's disk stood still (29.2 s, run 12825)
    let lines = Duration::from_secs(15);
    let dir = tempfile::tempdir().unwrap();
    let mut record = plain_record(dir.path(), "one");
    let begun = Instant::now();
    let at = Arc::new(OnceLock::new());
    let measures = Arc::clone(&at);
    record.made = Some(Box::new(move |_| {
        // clock: data — when the measuring began; the command had ended before it, however busy the machine is
        measures.set(begun.elapsed()).unwrap();
        let since = Instant::now();
        paddock_testkit::wait::wait_until("the limit of the end is over", || {
            // clock: data — the measuring has to outlast the limit of the end; a slow machine only makes it longer
            since.elapsed() > lines * 2
        });
        Vec::new()
    }));
    let target = Arc::new(Errors::default());
    let step = Step {
        target: target.clone(),
        ..Step::new(me("nothing"), "cc", title("build"), Work::Test)
    };
    let ended = run_waiting(step, Some(record), &mut || None, lines);
    let Ok(ended) = ended else {
        panic!("it did not run")
    };
    let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
    assert!(!ended.silent && said.is_empty(), "{said}");
    assert!(steps(dir.path(), "one")[0].whole());
    assert!(ended.took < *at.get().unwrap(), "{ended:?}");
}

/// A disk that is late and a writer that has stopped are not the same: only the first one can still write it.
#[test]
fn why_the_end_was_not_written_is_what_was_seen() {
    let dir = tempfile::tempdir().unwrap();
    let ended = |stopped: bool| {
        let to = record::make(&dir.path().join(format!("{stopped}.clef"))).unwrap();
        let mut writer = record::Writer::start(to).unwrap();
        let say = writer.answered_by_another();
        let still_there = (!stopped).then_some(say);
        let said = writer.close(start_line("one"), Duration::ZERO);
        drop(still_there);
        said.unwrap_err()
    };
    assert_eq!(ended(true), "the thread that writes it has stopped");
    let late = ended(false);
    assert!(late.starts_with("it was not written within 0 s"), "{late}");
}

/// A step whose watcher is held in a look from before the command's end until `goes_on`, asked with when the command was let go and
/// with whether the step is over. Its end waits as `lines` says. What was said of it, and its record.
fn held_in_a_look(
    lines: Duration,
    goes_on: impl Fn(Instant, bool) -> bool + Send + Sync + 'static,
) -> (Ended, String, Vec<StepRecord>) {
    let dir = tempfile::tempdir().unwrap();
    let test = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    test.set_nonblocking(true).unwrap();
    let mut command = me("still");
    command
        .env(LETS_GO, test.local_addr().unwrap().to_string())
        .env(PRINTS, "");
    let mut record = plain_record(dir.path(), "one");
    let over = Arc::new(AtomicBool::new(false));
    let is_over = Arc::clone(&over);
    let let_go_at = Arc::new(OnceLock::new());
    let begins = Arc::clone(&let_go_at);
    let asks = Arc::new(AtomicU32::new(0));
    let asked = Arc::clone(&asks);
    record.listed = Arc::new(move |_| {
        // The name as typed is asked for by the launcher, before the step runs; the next one by the watcher, for the program it saw.
        if asks.fetch_add(1, Ordering::SeqCst) > 0 {
            paddock_testkit::wait::wait_until("the look goes on", || {
                begins
                    .get()
                    .is_some_and(|at: &Instant| goes_on(*at, is_over.load(Ordering::SeqCst)))
            });
        }
        true
    });
    let target = Arc::new(Errors::default());
    let step = Step {
        target: target.clone(),
        ..Step::new(command, "cc", title("build"), Work::Test)
    };
    // The step lives until the watcher has seen it and asks for its name: one that ends at once is not seen on a fast machine.
    let mut its = None;
    let mut let_go = || {
        its = its.take().or_else(|| test.accept().ok().map(|(s, _)| s));
        if its.is_some() && asked.load(Ordering::SeqCst) > 1 {
            let_go_at.get_or_init(Instant::now);
            its = None;
        }
        None
    };
    let ended = run_waiting(step, Some(record), &mut let_go, lines);
    over.store(true, Ordering::SeqCst);
    let Ok(ended) = ended else {
        panic!("it did not run")
    };
    let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
    // One that was given up is still written.
    let all = if ended.silent {
        Vec::new()
    } else {
        steps(dir.path(), "one")
    };
    (ended, said, all)
}

/// A watcher that gave no answer once is waited for again only shortly, and what is said is what was seen.
#[test]
fn a_watcher_that_did_not_answer_is_waited_for_a_moment_more() {
    let (ended, said, _) = held_in_a_look(LAST_LINES, |_, over| over);
    let want = "its end was not written within 2 s (a slow disk or a busy machine)";
    assert!(ended.silent && said.contains(want), "{said}");
}

/// Whether a disk that is slow since `since` answers: after longer than the end of a person's step waits for its record.
fn slow_disk_answers(since: Instant) -> bool {
    // clock: data — how slow the disk is; a slow machine only makes it slower
    since.elapsed() > LAST_LINES * 2 + AGAIN
}

/// The tests of this crate read a record right after the step's end, so there a slow disk only takes longer: in the last look.
#[test]
fn a_last_look_that_a_slow_disk_holds_up_is_waited_for() {
    let (ended, said, all) =
        held_in_a_look(last_lines(), |let_go_at, _| slow_disk_answers(let_go_at));
    assert!(!ended.silent && said.is_empty(), "{said}");
    assert!(all[0].whole(), "{:?}", all[0].why);
}

/// The same between the last look and the record's end.
#[test]
fn an_end_that_a_slow_disk_holds_up_is_waited_for() {
    let dir = tempfile::tempdir().unwrap();
    let mut record = plain_record(dir.path(), "one");
    record.key = Some(Box::new(|| {
        let since = Instant::now();
        paddock_testkit::wait::wait_until("the disk answers", || slow_disk_answers(since));
        None
    }));
    let target = Arc::new(Errors::default());
    let step = Step {
        target: target.clone(),
        ..Step::new(me("nothing"), "cc", title("build"), Work::Test)
    };
    let Ok(ended) = run(step, Some(record), &mut || None) else {
        panic!("it did not run")
    };
    let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
    assert!(!ended.silent && said.is_empty(), "{said}");
    let all = steps(dir.path(), "one");
    assert!(all[0].whole(), "{:?}", all[0].why);
}

/// The same after what the step made was measured.
#[test]
fn a_slow_disk_after_the_measuring_is_waited_for() {
    let target: Arc<dyn Target> = Arc::new(Errors::default());
    let (_dir, _ends, mut watcher) = watcher(&target, None);
    let (file, mut disk) = record::held_file();
    watcher.writer = record::Writer::start(file).unwrap();
    // More than the disk takes before somebody reads it, and less than may wait for it: the last wait is the only one.
    let many = 600;
    let one = || crate::programs::Made::File {
        file: crate::programs::FileName::new("made").unwrap(),
        bytes: Ok(1),
        sha256: Err(Unread::Failed),
    };
    watcher.made = Some(Box::new(move |_| (0..many).map(|_| one()).collect()));
    let end = Finish {
        // Only what a good step made is measured.
        end: End {
            left: Left::Code(0),
            outcome: Outcome::Ok,
            ..good()
        },
        left: Vec::new(),
        left_as: Outcome::Released,
        still: Vec::new(),
        totals: None,
        facts: Vec::new(),
    };
    let (ask, asked) = channel();
    let (say, answer) = channel();
    let times = EndTimes::of(last_lines() * 2);
    ask.send(Ask::Finish(Box::new(end), times, say)).unwrap();
    let watches = std::thread::spawn(move || watcher.watch(&asked));
    assert_eq!(paddock_testkit::wait::recv("the measuring", &answer), None);
    let since = Instant::now();
    paddock_testkit::wait::wait_until("the disk answers", || slow_disk_answers(since));
    let mut text = String::new();
    std::io::Read::read_to_string(&mut disk, &mut text).unwrap();
    let end = paddock_testkit::wait::recv("the end", &answer);
    assert_eq!(end, Some(Ok(())));
    watches.join().unwrap();
}

/// The launcher's own loop fails while the step runs: the step's result is still the step's.
#[test]
fn a_fault_of_the_launcher_does_not_change_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let step = Step::new(me("three"), "cc", title("build"), Work::Test);
    let record = Record {
        folder: dir.path().to_path_buf(),
        trace: Id::new("one").unwrap(),
        parent: None,
        job: None,
        // clock: data — how often a sample is taken; no verdict waits for one
        sample: Duration::from_secs(1),
        judge: None,
        // Only the name as typed is asked for before the step runs.
        listed: Arc::new(|p| p == "cc" || panic!("a name")),
        key: Some(Box::new(|| panic!("a key"))),
        local: None,
        about: About::default(),
        made: None,
    };
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run(step, Some(record), &mut || panic!("a stop"))
    }));
    let Ok(Ok(ended)) = ended else {
        panic!("the step was lost")
    };
    assert_eq!(
        (ended.status.unwrap().code(), ended.by),
        (Some(3), By::Itself)
    );
}

#[test]
fn a_command_that_cannot_start_and_a_record_that_cannot_be_opened_say_so() {
    let dir = tempfile::tempdir().unwrap();
    let step = |command: Command| Step::new(command, "gone", title("build"), Work::Test);
    let record = |folder: PathBuf| Record {
        folder,
        trace: Id::new("one").unwrap(),
        parent: None,
        job: None,
        // clock: data — how often a sample is taken; no verdict waits for one
        sample: Duration::from_secs(1),
        judge: None,
        listed: Arc::new(|_| true),
        key: None,
        local: None,
        about: About::default(),
        made: None,
    };
    let gone = paddock_proc::command(dir.path().join("gone"));
    match run(step(gone), Some(record(dir.path().join("a"))), &mut || None) {
        Err(NotRun::NoStart(127, why)) => assert!(why.contains("`gone`"), "{why}"),
        _ => panic!("it did not start"),
    }
    let left = read_folder(&dir.path().join("a"), &Id::new("one").unwrap()).unwrap();
    assert_eq!(left, Default::default(), "nothing ran");
    std::fs::write(dir.path().join("file"), "").unwrap();
    match run(
        step(me("three")),
        Some(record(dir.path().join("file/a"))),
        &mut || None,
    ) {
        Err(NotRun::Unrecorded(step, why)) => {
            assert!(why.contains(".clef") && step.program == "gone")
        }
        _ => panic!("a file is no folder"),
    }
}

/// What the launcher does for the record once the command runs neither ends the command nor keeps its time limit from it.
#[test]
fn a_record_that_panics_or_stalls_once_the_command_runs_costs_it_nothing() {
    // clock: absence — the limit is served although the folder never answers; load makes that later, not different
    let limit = Duration::from_millis(200);
    for (disk, what, limit, code, by) in [
        (local::faults::PANICS, "three", None, Some(3), By::Itself),
        (local::faults::STALLS, "sleep", Some(limit), None, By::Limit),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        let step = Step {
            limit,
            target: Arc::new(LogFile::new(std::fs::File::create(&log).unwrap())),
            ..Step::new(me(what), "cc", title("build"), Work::Test)
        };
        let record = Record {
            folder: dir.path().join(disk),
            trace: Id::new("one").unwrap(),
            parent: None,
            job: None,
            sample: HANG_GUARD,
            judge: None,
            listed: Arc::new(|_| true),
            key: None,
            local: Some(LocalCommand {
                shown: "cc".into(),
                repeat: crate::safe::Repeat::Masked,
            }),
            about: About::default(),
            made: None,
        };
        let ended = run_waiting(step, Some(record), &mut || None, LAST_LINES);
        let Ok(ended) = ended else {
            panic!("{disk}: it did not run")
        };
        assert_eq!(ended.by, by, "{disk}");
        // Who waits for the same disk next is told that it had its time.
        assert_eq!(ended.silent, disk == local::faults::STALLS);
        if code.is_some() {
            assert_eq!(ended.status.and_then(|s| s.code()), code, "{disk}");
        }
        // The thread that still waits there ends.
        local::faults::answer(dir.path());
        let said = std::fs::read_to_string(&log).unwrap();
        let why = if disk == local::faults::STALLS {
            "its first lines were not written within 10 s"
        } else {
            "the part that writes it stopped before its first line"
        };
        let why = format!("the record of this step is not whole: {why}");
        assert!(said.contains(&why), "{disk}: {said}");
    }
}

/// A step that ended well names who goes on, and beside them that it is not known of others.
#[test]
fn a_good_step_says_who_goes_on_and_that_it_is_not_known_of_others() {
    let mut sleeps = me("sleep");
    sleeps.env(A_MINUTE, "");
    let mut helper = Supervised::spawn(sleeps).unwrap();
    let id = helper.process().unwrap();
    BEHIND.set(Some(Leftover::Programs(vec![id], Some("no answer".into()))));
    let target = Arc::new(Errors::default());
    let (ended, _) = launched_to(target.clone(), "nothing", None, false);
    let lives = !id.has_ended();
    assert_eq!(helper.kill(), Leftover::Nobody);
    assert!(ended.status.unwrap().success() && lives);
    let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
    let goes_on = said.contains("the step left 1 that goes on");
    let named = said.contains(&format!("({})", id.pid()));
    assert!(goes_on && named, "{said}");
    assert!(said.contains("is not known: no answer"), "{said}");
}

/// The step's own file of what else was busy is not worth a step, but a line that is missing there is said. That nothing is said of a file with
/// every line is tested at `Local::end`, which has the time for it: a step waits only a moment.
#[test]
fn a_line_that_is_not_in_the_steps_own_file_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let target = Arc::new(Errors::default());
    let step = Step {
        target: target.clone(),
        ..Step::new(me("three"), "cc", title("build"), Work::Test)
    };
    let record = Record {
        folder: dir.path().join(local::faults::FULL),
        trace: Id::new("one").unwrap(),
        parent: None,
        job: None,
        sample: HANG_GUARD,
        judge: None,
        listed: Arc::new(|_| true),
        key: None,
        local: Some(LocalCommand {
            shown: "cc".into(),
            repeat: crate::safe::Repeat::Masked,
        }),
        about: About::default(),
        made: None,
    };
    let Ok(ended) = run(step, Some(record), &mut || None) else {
        panic!("it did not run")
    };
    assert_eq!(ended.status.and_then(|s| s.code()), Some(3));
    let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
    let what = "lines are missing from this step's own file of what else was busy: ";
    assert_eq!(said.matches(what).count(), 1, "{said}");
}

/// A person can close the reader of our lines (`run … 2>&1 | head`). Nobody is left to tell, and the step must still be seen to.
#[test]
fn a_line_that_nobody_reads_does_not_end_the_launcher() {
    let dir = tempfile::tempdir().unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut speaks = me("speaks to nobody");
    speaks.env(DEAF, dir.path()).stderr(writer);
    let ended = speaks.spawn().unwrap().wait().unwrap();
    assert_eq!(ended.code(), Some(7), "101 is a panic");
}

/// Each look below a stopped command reads every process of the machine: seldom, and once more when the command has ended.
#[test]
fn the_programs_below_are_looked_for_seldom_and_once_more_at_the_commands_end() {
    // clock: data — rows of a table of a pure function
    let ms = |n| Some(Duration::from_millis(n));
    for (since, ended, looked_at_end, due) in [
        (None, false, false, true),
        (ms(5), false, false, false),
        (ms(50), false, false, true),
        (ms(5), true, false, true),
        (ms(5), true, true, false),
        (ms(50), true, true, true),
    ] {
        assert_eq!(
            look_due(since, ended, looked_at_end),
            due,
            "{since:?} {ended} {looked_at_end}"
        );
    }
}

/// Where a still program finds its test, and what it prints first.
const LETS_GO: &str = "LAUNCH_TEST_LETS_GO";
const PRINTS: &str = "LAUNCH_TEST_PRINTS";

/// Comes back once `log` holds `what`. The times without a sign of life and the judge's looks count from there on, so a program that starts
/// late is not still before its first line.
fn once_said(log: &Path, what: &str) -> Started {
    let (log, what) = (log.to_path_buf(), what.to_string());
    Box::new(move |_| {
        paddock_testkit::wait::wait_until("the program has said its line", || {
            std::fs::read_to_string(&log).unwrap().contains(&what)
        });
    })
}

/// Runs a step that prints `prints` and is still from then on, judged by `judge`, until its log holds `until` (`None`: nobody lets it go
/// on). Its log, how it ended and the end in its record.
fn still_step(prints: &str, judge: Option<Limits>, until: Option<&str>) -> (String, Ended, End) {
    still_step_with(prints, judge, until, |_| {})
}

/// [`still_step`] with a step changed by `change`.
fn still_step_with(
    prints: &str,
    judge: Option<Limits>,
    until: Option<&str>,
    change: impl FnOnce(&mut Step),
) -> (String, Ended, End) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let test = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    test.set_nonblocking(true).unwrap();
    let mut command = me("still");
    command
        .env(LETS_GO, test.local_addr().unwrap().to_string())
        .env(PRINTS, prints);
    let mut step = Step {
        target: Arc::new(LogFile::new(std::fs::File::create(&log).unwrap())),
        started: Some(once_said(&log, prints)),
        ..Step::new(command, "cc", title("build"), Work::Test)
    };
    change(&mut step);
    let record = Record {
        folder: dir.path().into(),
        trace: Id::new("one").unwrap(),
        parent: None,
        job: None,
        sample: HANG_GUARD,
        judge,
        listed: Arc::new(|_| true),
        key: None,
        local: None,
        about: About::default(),
        made: None,
    };
    let mut its = None;
    let mut let_go = || {
        its = its.take().or_else(|| test.accept().ok().map(|(s, _)| s));
        let said = std::fs::read_to_string(&log).unwrap();
        if until.is_some_and(|u| said.contains(u)) {
            // Its end of the line is closed: the read in the program is over.
            its = None;
        }
        None
    };
    let Ok(ended) = run(step, Some(record), &mut let_go) else {
        panic!("it did not run")
    };
    let said = std::fs::read_to_string(&log).unwrap();
    let all = steps(dir.path(), "one");
    (said, ended, step_end(&all[0]).clone())
}

/// A step that shows no sign of life is told as stuck, once, and goes on: the judge only reports. The same silence after cargo's line is a
/// wait, and only while that line is the last one.
#[test]
fn a_step_without_a_sign_of_life_is_told_as_stuck_and_goes_on() {
    // clock: absence — the program is still from the judge's first look until the finding is in its log; load makes that later, not different
    let limits = Limits {
        silence: Duration::from_secs(2),
        spin: HANG_GUARD,
        ends: false,
    };
    let lock = "    Blocking waiting for file lock on build directory\n";
    for (prints, found, line) in [
        ("at work\n".to_string(), Judged::Silence, "stuck? nothing"),
        (
            lock.to_string(),
            Judged::Waiting,
            "waiting for a lock of cargo",
        ),
        (
            format!("{lock}   Compiling one v1.0.0\n"),
            Judged::Silence,
            "stuck? nothing",
        ),
    ] {
        let (said, ended, end) = still_step(&prints, Some(limits), Some(line));
        assert_eq!(ended.by, By::Itself);
        assert_eq!(ended.status.and_then(|s| s.code()), Some(0));
        assert_eq!(end.judge.found, Ok(found), "{prints}: {said}");
        assert_eq!(end.outcome, Outcome::Ok);
        assert_eq!(said.matches(line).count(), 1, "{said}");
        assert!(end.judge.looks <= end.judge.due, "{:?}", end.judge);
        // At least a second lies between two looks.
        let most = end.duration_ms / 1000 + 2;
        assert!(end.judge.looks <= most, "{:?} in {most} s", end.judge);
    }
    let (said, _, end) = still_step("at work\n", None, Some("at work"));
    assert_eq!(end.judge, NO_JUDGE);
    assert!(!said.contains("the judge only reports"), "{said}");
}

/// A still step is ended with the program below it, whoever found it still. The watch begins when that program has said that it is there:
/// before, it may not have been started yet, and nothing would have been shown.
#[test]
fn a_step_without_a_sign_of_life_is_ended_with_the_program_below_it() {
    // clock: expires — two programs that do nothing
    let silence = Duration::from_secs(1);
    for judged in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("below");
        let mut command = me("starts one");
        command.env(DEAF, &file).env(A_MINUTE, "");
        let (say, below) = channel();
        let started: Started = Box::new(move |_| {
            say.send(read_pid_file(&file, "the program below").expect_running("it"))
                .unwrap();
        });
        let step = Step {
            still: if judged {
                Still::NotRead
            } else {
                Still::Ends(silence)
            },
            started: Some(started),
            ..Step::new(command, "cc", title("build"), Work::Test)
        };
        let mut record = plain_record(dir.path(), "one");
        record.judge = judged.then_some(Limits {
            silence,
            spin: HANG_GUARD,
            ends: true,
        });
        let Ok(ended) = run(step, Some(record), &mut || None) else {
            panic!("it did not run")
        };
        let below = below.recv().unwrap();
        // It would end by itself only after a minute, and the launcher has sent the end: the system takes a moment.
        let gone = paddock_testkit::poll_until_within(HANG_GUARD / 20, || below.has_ended());
        kill_tree(below);
        assert!(gone, "the program below still runs: {ended:?}");
        let by_judge = matches!(ended.by, By::Judge(f) if f.what == Ok(Judged::Silence));
        assert!(
            if judged {
                by_judge
            } else {
                ended.by == By::Still
            },
            "{ended:?}"
        );
    }
}

/// A step that prints, reads and writes nothing and only computes is not still. It is stopped once it has computed for twice the limit, by its
/// own processor time: on a slow machine that takes longer, and nothing else changes.
#[test]
fn a_step_that_only_computes_is_not_still() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    // clock: absence — a step at work is ended as still
    let limit = Duration::from_secs(2);
    let (say, command) = channel();
    let at_work = once_said(&log, "at work");
    let step = Step {
        target: Arc::new(LogFile::new(std::fs::File::create(&log).unwrap())),
        still: Still::Ends(limit),
        started: Some(Box::new(move |id| {
            at_work(id);
            say.send(id.expect("who it is")).unwrap();
        })),
        ..Step::new(me("computes"), "cc", title("build"), Work::Test)
    };
    // Its processor time so far in microseconds.
    let used = |id| tree_progress(id).map_or(0, |p| u128::from(p.cpu_micros));
    let enough = (limit * 2).as_micros();
    let mut its = None;
    let mut stop = || {
        its = its.or_else(|| command.try_recv().ok().map(|id| (id, used(id))));
        its.is_some_and(|(id, before)| used(id).saturating_sub(before) >= enough)
            .then_some(15)
    };
    let Ok(ended) = run(step, None, &mut stop) else {
        panic!("it did not run")
    };
    assert_eq!(ended.by, By::Stop(15), "{ended:?}");
}

/// A finished child that its parent never asks about is no program that cannot be read; one that runs is.
#[test]
fn a_finished_child_that_nobody_reaps_does_not_blind_the_judge() {
    let listed = |_: &str| true;
    let name = |_: ProcessId| None;
    let judge = |child: ProcessId| {
        let root = id(1, 1);
        let mut unread = row(child, Some(root), 0, None, 0);
        unread.sample = None;
        let rows = [row(root, None, 10, Some(0), 5), unread];
        let mut tree = Tree::new(root, a_step(), Program::of("sh", listed), &listed, &name)
            .judged_by(Some(Limits::default()));
        for _ in 0..5 {
            tree.look(&one_look(&rows));
        }
        let rest = Rest {
            left: &[],
            still: &[],
            outcome: Outcome::Released,
        };
        tree.finish(9_000_000, 0, None, &good(), &rest).0.judge
    };
    let mut child = me("sleep").spawn().unwrap();
    let running = ProcessId::of(child.id()).unwrap();
    // The first look saw the step itself use the processor, a moment ago.
    let runs = judge(running);
    assert_eq!((runs.found, runs.not_measured), (Ok(Judged::Alive), 4));
    child.kill().unwrap();
    paddock_testkit::wait::wait_until("the child has ended", || running.has_ended());
    let over = judge(running);
    child.wait().unwrap();
    assert_eq!((over.found, over.not_measured), (Ok(Judged::Alive), 0));
}

/// The note is uploaded with the record, which never holds a path (ADR 0118).
#[test]
fn a_note_for_a_step_without_a_record_holds_no_path() {
    let dir = tempfile::tempdir().unwrap();
    let taken = dir.path().join("secret-folder");
    std::fs::create_dir(&taken).unwrap();
    std::fs::write(taken.join("x.clef"), "").unwrap();
    let why = record::make(&taken.join("x.clef")).unwrap_err();
    assert!(
        !why.contains("secret-folder") && why.contains("x.clef"),
        "{why}"
    );
    let id = Id::new("one").unwrap();
    // A value that only the step's own environment knows, not this process's.
    let value = ["quiet", "Harbour", "72"].concat();
    not_recorded(
        dir.path(),
        &id,
        "Test",
        &format!(r"C:\runner\secret-folder\y.toml: denied, see /home/r/secret-folder/z as {value}"),
        &Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]),
    )
    .unwrap();
    let note = read_folder(dir.path(), &id).unwrap().parts().1.join(" ");
    assert!(
        !note.contains("secret-folder") && note.contains("y.toml: denied"),
        "{note}"
    );
    assert!(!note.contains(&value), "{note}");
}

/// Where not even the note can be written, the reader of the records sees nothing, so the caller is told that too.
#[cfg(unix)]
#[test]
fn a_note_that_cannot_be_left_is_said() {
    let dir = tempfile::tempdir().unwrap();
    // A file stands in the place of the folder.
    let folder = dir.path().join("records");
    std::fs::write(&folder, "").unwrap();
    let step = Step {
        command: paddock_env::command::command("true"),
        target: Arc::new(Own),
        program: "true".into(),
        title: title("true"),
        work: Work::Other,
        limit: None,
        still: Still::NotRead,
        low: false,
        at_terminal: false,
        started: None,
        facts: Vec::new(),
    };
    let record = Record {
        folder,
        trace: Id::new("run-1").unwrap(),
        parent: None,
        job: None,
        sample: HANG_GUARD,
        judge: None,
        listed: Arc::new(|_| false),
        key: None,
        local: None,
        about: About::default(),
        made: None,
    };
    let said = std::cell::RefCell::new(Vec::new());
    let tell = |why: &str| said.borrow_mut().push(why.to_string());
    let ran = run_or_unrecorded(step, Some(record), &mut || None, &tell, &Secrets::default());
    assert!(ran.is_ok_and(|e| e.status.is_some_and(|s| s.success())));
    let said = said.into_inner();
    assert!(
        said.len() == 2 && said[1].starts_with("nothing beside the records says so either: "),
        "{said:?}"
    );
}

/// A step whose record cannot be made runs without one, and where its records would be stands that it has none (ER-33).
#[cfg(unix)]
#[test]
fn a_step_that_runs_without_its_record_leaves_a_note_in_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let trace = Id::new("run-1").unwrap();
    // The files of the first steps of this process are there already, so the record of this one cannot be made.
    let own = ProcessId::of(std::process::id()).unwrap();
    std::fs::create_dir_all(dir.path().join(trace.as_str())).unwrap();
    for n in 1..100 {
        std::fs::write(
            file_of(dir.path(), &trace, &Span::step(own, n)),
            "another's",
        )
        .unwrap();
    }
    let step = Step {
        command: paddock_env::command::command("true"),
        target: Arc::new(Own),
        program: "true".into(),
        title: title("true"),
        work: Work::Other,
        limit: None,
        still: Still::NotRead,
        low: false,
        at_terminal: false,
        started: None,
        facts: Vec::new(),
    };
    let record = Record {
        folder: dir.path().into(),
        trace: trace.clone(),
        parent: None,
        job: None,
        sample: HANG_GUARD,
        judge: None,
        listed: Arc::new(|_| false),
        key: None,
        local: None,
        about: About::default(),
        made: None,
    };
    let said = std::cell::RefCell::new(Vec::new());
    let tell = |why: &str| said.borrow_mut().push(why.to_string());
    let none = Secrets::default();
    let ran = run_or_unrecorded(step, Some(record), &mut || None, &tell, &none);
    assert!(ran.is_ok_and(|e| e.status.is_some_and(|s| s.success())));
    assert_eq!(said.borrow().len(), 1, "{said:?}");
    let steps = crate::programs::read::read_folder(dir.path(), &trace).unwrap();
    let (_, missing) = steps.parts();
    assert!(
        missing
            .iter()
            .any(|m| m.contains("step is not recorded: true: ")),
        "{missing:?}"
    );
}

/// The watcher of a step that is this test's own process, its lines and its output going to `target`; its folder and the ends of its output
/// are kept by the caller.
fn watcher(target: &Arc<dyn Target>, judge: Option<Limits>) -> (tempfile::TempDir, Ends, Watcher) {
    let dir = tempfile::tempdir().unwrap();
    let (output, ends) = Output::start(target).unwrap();
    let record = Record {
        folder: dir.path().into(),
        trace: Id::new("miss").unwrap(),
        parent: None,
        job: None,
        sample: HANG_GUARD,
        judge,
        listed: Arc::new(|_| false),
        key: None,
        local: None,
        about: About::default(),
        made: None,
    };
    let files = files(&record, "sh").unwrap();
    let watcher = Watcher::of(
        Looker::of(ProcessId::of(std::process::id()).unwrap()),
        record,
        files,
        title("t"),
        Work::Other,
        Arc::new(output),
        dir.path().into(),
    );
    (dir, ends, watcher)
}

/// Everything the watcher waits for at a step's end comes one after the other, and the last wait is over before the launcher stops waiting.
#[test]
fn the_waits_at_the_end_are_over_before_the_launchers() {
    for most in [AGAIN, LAST_LINES * 2] {
        let now = Instant::now();
        let times = EndTimes::from(now, most);
        let ends = [times.key, times.facts, times.local, times.record].map(|t| t.at);
        assert!(now < ends[0] && ends.is_sorted_by(|a, b| a < b));
        assert!(ends[3] < now + most, "{most:?}");
    }
}

/// The time of the launcher is the one that counts, for a key that never comes, for a file whose disk hangs and for the record.
#[test]
fn the_watcher_waits_as_long_as_the_launcher_says() {
    let target = Arc::new(Errors::default());
    let to: Arc<dyn Target> = target.clone();
    let (dir, _ends, mut watcher) = watcher(&to, None);
    let command = LocalCommand {
        shown: "cc".into(),
        repeat: crate::safe::Repeat::Masked,
    };
    let mut local = Local::start(&dir.path().join("local.clef"), &command, dir.path(), 5).unwrap();
    let (stuck, reader) = record::Lines::stuck();
    local.writes_to(stuck);
    watcher.local = Some(local);
    let still_there = watcher.writer.answered_by_another();
    let (hold, held) = channel::<()>();
    watcher.key = Some(Box::new(move || {
        let _ = held.recv();
        None
    }));
    let (ask, asked) = channel();
    let (say, answer) = channel();
    let end = Finish {
        end: good(),
        left: Vec::new(),
        left_as: Outcome::Released,
        still: Vec::new(),
        totals: None,
        facts: Vec::new(),
    };
    // clock: expires — the key that never comes
    let times = EndTimes::of(Duration::from_millis(400));
    ask.send(Ask::Finish(Box::new(end), times, say)).unwrap();
    let watches = std::thread::spawn(move || watcher.watch(&asked));
    let end = paddock_testkit::wait::recv("the end", &answer);
    let late = end.unwrap().unwrap_err();
    drop((hold, reader, still_there));
    watches.join().unwrap();
    let said = String::from_utf8(target.0.lock().unwrap().clone()).unwrap();
    assert!(said.contains("was not worked out within 0.1 s"), "{said}");
    // What the waits before it have left; a busy machine leaves less.
    let busy = "own file of what else was busy: it was not written within 0";
    assert!(said.contains(busy), "{said}");
    assert!(late.starts_with("it was not written within 0"), "{late}");
}

/// Facts that find no room wait for the disk as long as the launcher gives them, and not for a time of their own.
#[test]
fn the_facts_of_the_tools_wait_for_the_disk_as_long_as_the_launcher_says() {
    let target = Arc::new(Errors::default());
    let to: Arc<dyn Target> = target.clone();
    let (_dir, _ends, mut watcher) = watcher(&to, None);
    let (file, mut disk) = record::held_file();
    watcher.writer = record::Writer::start(file).unwrap();
    let fact = Reuse {
        key: crate::programs::Key::new("ab12").unwrap(),
        kind: Slug::new("test-pass").unwrap(),
        answer: ReuseAnswer::Hit(None),
    };
    let line = crate::programs::FactLine {
        at: 5,
        fact: Fact::Reuse(fact),
    };
    // More than may wait for the disk at once.
    let line = format!("{}\n", line.text());
    let many = crate::programs::WAITING / 4 / line.len();
    std::fs::write(&watcher.facts, line.repeat(many)).unwrap();
    let end = Finish {
        end: good(),
        left: Vec::new(),
        left_as: Outcome::Released,
        still: Vec::new(),
        totals: None,
        facts: Vec::new(),
    };
    let (ask, asked) = channel();
    let (say, answer) = channel();
    ask.send(Ask::Finish(Box::new(end), EndTimes::of(HANG_GUARD), say))
        .unwrap();
    let since = Instant::now();
    let watches = std::thread::spawn(move || watcher.watch(&asked));
    paddock_testkit::wait::wait_until("the disk has taken nothing for a while", || {
        // clock: data — longer than the time that the facts once had for themselves; a slow machine only makes it longer
        since.elapsed() > LAST_LINES + AGAIN
    });
    let mut text = String::new();
    std::io::Read::read_to_string(&mut disk, &mut text).unwrap();
    let end = paddock_testkit::wait::recv("the end", &answer);
    assert_eq!(end, Some(Ok(())));
    watches.join().unwrap();
    assert_eq!(text.matches("test-pass").count(), many);
}

/// After the look that finds the command ended, the watcher only waits for the end: it doesn't look at the machine either. When the launcher
/// is gone and nobody will ask for the end, it stops.
#[test]
fn the_watcher_waits_for_the_end_without_a_look() {
    let target: Arc<dyn Target> = Arc::new(Errors::default());
    let samples = |steps: &[StepRecord]| {
        let lines = steps.iter().flat_map(|s| &s.lines);
        lines
            .filter(|l| matches!(l.event, Event::Sample(_)))
            .count()
    };
    for asks in [true, false] {
        // Each writes a sample with each look. The other one is asked nothing: once it has looked twice, a look of the first has had its time.
        let (dir, _ends, mut first) = watcher(&target, None);
        let (other_dir, _other_ends, mut other) = watcher(&target, None);
        (first.sample, other.sample) = (Duration::ZERO, Duration::ZERO);
        let (ask, asked) = channel();
        let (say, answer) = channel();
        // Asked before it begins, so that it has not looked yet and would not wait before the next look.
        ask.send(Ask::Last(say)).unwrap();
        let watches = std::thread::spawn(move || first.watch(&asked));
        paddock_testkit::wait::recv("the last look", &answer);
        if asks {
            let (keep, nothing) = channel();
            let looks = std::thread::spawn(move || other.watch(&nothing));
            let twice = || samples(&steps_so_far(other_dir.path(), "miss")) >= 2;
            paddock_testkit::wait::wait_until("the other one has looked twice", twice);
            drop(keep);
            looks.join().unwrap();
            let end = Finish {
                end: good(),
                left: Vec::new(),
                left_as: Outcome::Released,
                still: Vec::new(),
                totals: None,
                facts: Vec::new(),
            };
            let (say, answer) = channel();
            ask.send(Ask::Finish(Box::new(end), EndTimes::of(HANG_GUARD), say))
                .unwrap();
            assert_eq!(answer.recv().unwrap(), Some(Ok(())));
            let all = steps(dir.path(), "miss");
            let [step] = &all[..] else { panic!("one step") };
            step_end(step);
            assert_eq!(samples(&all), 0);
        }
        drop(ask);
        paddock_testkit::wait::wait_until("the watcher ends", || watches.is_finished());
    }
}

/// What the launcher hands to the judge, each seen at the launcher's own call: when the look before was, whether the command had ended,
/// whether the output is held, and whether a program is paused (on Unix: on Windows nobody asks).
#[test]
fn the_launcher_tells_the_judge_what_it_measured() {
    // clock: data — the looks are made at once, each with a time before it that is given by hand
    let ten = Duration::from_secs(10);
    let limits = |ends: bool| Limits {
        silence: ten,
        spin: ten,
        ends,
    };
    /// Holds the output for as long as it is told to.
    struct Slow(Errors, AtomicBool);
    impl Target for Slow {
        fn out(&self, _: &[u8]) -> std::io::Result<()> {
            paddock_testkit::wait::wait_until("the test has looked", || {
                !self.1.load(Ordering::SeqCst)
            });
            Ok(())
        }
        fn err(&self, piece: &[u8]) -> std::io::Result<()> {
            self.0.err(piece)
        }
        fn one_place(&self) -> bool {
            false
        }
    }
    let mut child = me("sleep").spawn().unwrap();
    let kid = ProcessId::of(child.id()).unwrap();
    let listed = |_: &str| false;
    let name = |_: ProcessId| None;
    let told = Mutex::new(String::new());
    // A program below the command, and the looks, each with the time since the one before in seconds, its processor time and whether the
    // command had ended.
    let run_with = |kid: TreeRow, looks: &[(u64, u64, bool)], ends: bool, held: bool| {
        let slow = Arc::new(Slow(Errors::default(), AtomicBool::new(held)));
        let target: Arc<dyn Target> = slow.clone();
        let (_dir, pipes, mut watcher) = watcher(&target, Some(limits(ends)));
        if held {
            // It prints as a test program does, and ends.
            let mut prints = me("three");
            pipes.give(&mut prints);
            assert_eq!(prints.status().unwrap().code(), Some(3));
            paddock_testkit::wait::wait_until("the output is held", || {
                watcher.printed.is_writing()
            });
        }
        let root = watcher.looker.root();
        let mut tree = Tree::new(root, a_step(), Program::of("sh", listed), &listed, &name)
            .judged_by(Some(limits(ends)));
        for &(elapsed, cpu, over) in looks {
            let rows = [
                row(root, None, cpu * 1_000_000, Some(0), 5),
                TreeRow {
                    parent: Some(root),
                    ..kid
                },
            ];
            // clock: data — when the look before this one was
            let before = Instant::now() - Duration::from_secs(elapsed);
            let mut looked = before;
            watcher.look_with(&mut tree, &mut looked, Wait::NONE, over, &|_, _| {
                rows.to_vec()
            });
            assert!(looked > before || elapsed == 0, "the next gap begins now");
        }
        slow.1.store(false, Ordering::SeqCst);
        *told.lock().unwrap() = String::from_utf8(slow.0.0.lock().unwrap().clone()).unwrap();
        let rest = Rest {
            left: &[],
            still: &[],
            outcome: Outcome::Released,
        };
        let judge = tree.finish(1, 0, None, &good(), &rest).0.judge;
        let ended = watcher.judged.get().and_then(|f| f.what.ok());
        (judge.found, judge.due, ended)
    };
    let kid = row(kid, None, 1, Some(0), 5);
    let run = |looks: &[(u64, u64, bool)], ends, held| run_with(kid, looks, ends, held);
    let still: Vec<_> = (0..12).map(|_| (1, 1, false)).collect();
    let works: Vec<_> = (0..12).map(|s| (1, s, false)).collect();
    let silence = Some(Judged::Silence);
    assert_eq!(run(&still, true, false), (Ok(Judged::Silence), 12, silence));
    assert_eq!(run(&still, false, false), (Ok(Judged::Silence), 12, None));
    // A machine that slept was not quiet for that long, and the looks that were due then did not come.
    let slept = [(0, 1, false), (60, 1, false)];
    assert_eq!(run(&slept, true, false), (Err(Unread::Failed), 61, None));
    let line = "not known whether it is at work: no sign of life was seen for 60 s (the judge only reports)";
    assert_eq!(told.lock().unwrap().matches(line).count(), 1);
    // After the end nothing is judged.
    let over = [(0, 1, false), (1, 1, true), (1, 1, true)];
    assert_eq!(run(&over, true, false), (Ok(Judged::Alive), 1, None));
    assert_eq!(run(&still, true, true).0, Err(Unread::Failed), "held");
    // On macOS a spin ends nothing.
    let spin = (!cfg!(target_os = "macos")).then_some(Judged::Spin);
    assert_eq!(run(&works, true, false), (Ok(Judged::Spin), 12, spin));
    child.kill().unwrap();
    child.wait().unwrap();
    // A program below the command is paused: its row is the one of a real look.
    #[cfg(unix)]
    {
        // It pauses itself, and its guard ends it, however this test ends.
        let mut paused = paddock_testkit::TestCommand::new("/bin/sh");
        let paused = paused.args(["-c", "kill -STOP $$"]).spawn().unwrap();
        let kid = ProcessId::of(paused.id()).unwrap();
        #[expect(clippy::disallowed_methods, reason = "the test waits for the pause")]
        let is_paused = || run_state(kid) == RunState::Stopped;
        paddock_testkit::wait::wait_until("it is paused", is_paused);
        let kid = Looker::of(kid).look(&[])[0];
        let found = run_with(kid, &still, true, false);
        assert_eq!(found, (Ok(Judged::Paused), 12, None));
    }
}

/// The launcher says each miss where its own lines go, a program that comes and goes only so often, and counts the look against it.
#[cfg(unix)]
#[test]
fn a_miss_is_said_by_the_launcher_so_often_and_no_oftener() {
    let said = Arc::new(Errors::default());
    let target: Arc<dyn Target> = said.clone();
    let (_dir, _ends, mut watcher) = watcher(&target, None);
    let root = watcher.looker.root();
    let mut live = me("sleep").spawn().unwrap();
    let live_id = ProcessId::of(live.id()).unwrap();
    let listed = |_: &str| false;
    let name = |_: ProcessId| None;
    let mut tree = Tree::new(root, a_step(), Program::of("sh", listed), &listed, &name);
    let both = [
        row(root, None, 10, Some(0), 5),
        row(live_id, Some(root), 20, Some(0), 7),
    ];
    let mut looked = Instant::now();
    for _ in 0..=tree::MISSES_SAID {
        watcher.look_with(&mut tree, &mut looked, Wait::NONE, false, &|_, _| {
            both.to_vec()
        });
        watcher.look_with(&mut tree, &mut looked, Wait::NONE, false, &|_, _| {
            both[..1].to_vec()
        });
    }
    let text = String::from_utf8(said.0.lock().unwrap().clone()).unwrap();
    live.kill().unwrap();
    live.wait().unwrap();
    let lines = text
        .matches(&format!(
            "a look missed a program that is not confirmed gone: pid {}",
            live_id.pid()
        ))
        .count();
    assert_eq!(lines, tree::MISSES_SAID as usize, "{text}");
    // Each line says what is known of the read of that program's start, as this system can know it.
    let kept = cfg!(any(target_os = "linux", target_os = "macos"));
    let read = start_read(&[], live_id.pid(), kept);
    let told = format!("started {:?}, {read}, reads ", live_id.started());
    assert_eq!(text.matches(&told).count(), lines, "{text}");
    assert_eq!(tree.misses_left_out(), 1);
}

/// "No read failed" is said only where it is known: a system that keeps no failed reads, or a full list, knows nothing.
#[test]
fn the_line_of_a_miss_says_what_is_known_of_the_read_of_its_start() {
    let failed = |pid| FailedStart {
        pid,
        errno: 3,
        len: 0,
    };
    let full: Vec<FailedStart> = (0..paddock_proc::FAILED_STARTS as u32)
        .map(failed)
        .collect();
    assert_eq!(start_read(&[], 7, true), "no read of its start failed");
    assert_eq!(
        start_read(&[failed(7)], 7, true),
        "the read of its start failed with error 3 and length 0"
    );
    for unknown in [start_read(&full, 1000, true), start_read(&[], 7, false)] {
        assert_eq!(unknown, "whether the read of its start failed is not known");
    }
}

/// Where the settings say so, the same finding ends the step, and its record says who did. A wait for cargo's lock still ends nothing.
#[test]
fn a_finding_ends_the_step_only_where_the_settings_say_so() {
    // clock: absence — as in the test above
    let limits = Limits {
        silence: Duration::from_secs(2),
        spin: HANG_GUARD,
        ends: true,
    };
    // It is the same end as every other: who may be left is said here too.
    LEFTOVER.set(Some(Leftover::NotKnown("no answer".into())));
    let (said, ended, end) = still_step("at work\n", Some(limits), None);
    assert!(said.contains("is not known: no answer"), "{said}");
    assert!(
        matches!(ended.by, By::Judge(f) if f.what == Ok(Judged::Silence)),
        "{ended:?}: {said}"
    );
    assert_eq!(
        (end.outcome, end.judge.found),
        (Outcome::EndedByJudge, Ok(Judged::Silence))
    );
    assert_eq!(said.matches("the step is ended").count(), 1, "{said}");

    // At a terminal a person sees it, and it may wait for one.
    let (said, ended, end) = still_step_with("at work\n", Some(limits), Some("stuck?"), |s| {
        s.at_terminal = true
    });
    assert_eq!((ended.by, end.outcome), (By::Itself, Outcome::Ok), "{said}");
    assert!(said.contains("the judge only reports"), "{said}");

    let lock = "    Blocking waiting for file lock on build directory\n";
    let line = "waiting for a lock of cargo";
    let (said, ended, end) = still_step(lock, Some(limits), Some(line));
    assert_eq!((ended.by, end.outcome), (By::Itself, Outcome::Ok), "{said}");
    assert!(said.contains("the judge only reports"), "{said}");
}

/// A disk that refuses the test's file: the reading says that it failed, a line says why, and the step's result is its own.
#[test]
fn a_disk_that_cannot_be_tested_is_said_and_costs_the_step_nothing() {
    let dir = tempfile::tempdir().unwrap();
    disk::tests::hang(disk::tests::Asked::File, dir.path())
        .send(std::io::ErrorKind::StorageFull)
        .unwrap();
    let mut record = plain_record(dir.path(), "full");
    // clock: data — how often a sample is taken; the test waits for the sample itself
    record.sample = Duration::from_millis(20);
    let said = Arc::new(Errors::default());
    let step = Step {
        target: said.clone(),
        ..Step::new(me("sleep"), "cc", title("build"), Work::Test)
    };
    let failed = |of: &StepRecord| {
        of.lines
            .iter()
            .any(|l| matches!(&l.event, Event::Sample(s) if s.disk_answer == Err(Unread::Failed)))
    };
    let mut stop = || {
        let seen = steps_so_far(dir.path(), "full");
        seen.first().is_some_and(failed).then_some(15)
    };
    let Ok(ended) = run(step, Some(record), &mut stop) else {
        panic!("it did not run")
    };
    assert_eq!(ended.by, By::Stop(15));
    let said = String::from_utf8(said.0.lock().unwrap().clone()).unwrap();
    let why = std::io::Error::from(std::io::ErrorKind::StorageFull).to_string();
    let line = format!("is not known for a part of this step: {why}");
    assert_eq!(said.matches(&line).count(), 1, "{said}");
}

/// A disk that does not answer: the readings go on and say so, and neither a stop nor the end of the step waits for it.
#[test]
fn a_disk_that_hangs_holds_up_no_reading_no_stop_and_no_end() {
    a_disk_hangs(disk::tests::Asked::File);
}

/// The same for the question for its free room.
#[test]
fn a_disk_that_does_not_say_its_free_room_holds_up_no_reading_no_stop_and_no_end() {
    a_disk_hangs(disk::tests::Asked::Room);
}

fn a_disk_hangs(asked: disk::tests::Asked) {
    use crate::programs::DiskAnswer;
    let dir = tempfile::tempdir().unwrap();
    let goes_on = disk::tests::hang(asked, dir.path());
    let mut record = plain_record(dir.path(), "hangs");
    // clock: data — how often a sample is taken; the test waits for the samples themselves
    record.sample = Duration::from_millis(20);
    let step = Step::new(me("sleep"), "cc", title("build"), Work::Test);
    let samples = |of: &StepRecord| -> Vec<u64> {
        let open = |l: &Line| match &l.event {
            Event::Sample(s) => match s.disk_answer {
                Ok(DiskAnswer::NotYet(micros)) => {
                    assert_eq!(s.disk_free_bytes, Err(Unread::NoLook));
                    Some(micros)
                }
                _ => None,
            },
            _ => None,
        };
        of.lines.iter().filter_map(open).collect()
    };
    // Stopped once two readings, one after the other, say that the question it hangs in has no answer for longer and longer. Those before
    // it was asked don't count, and one more may have been on its way then.
    let mut from = None;
    let mut stop = || {
        if !disk::tests::is_met(dir.path()) {
            return None;
        }
        let seen = steps_so_far(dir.path(), "hangs");
        let seen = seen.first().map(samples).unwrap_or_default();
        let hangs = seen.get(*from.get_or_insert(seen.len() + 1)..);
        (hangs.is_some_and(|s| s.windows(2).any(|w| w[0] < w[1]))).then_some(15)
    };
    let Ok(ended) = run(step, Some(record), &mut stop) else {
        panic!("it did not run")
    };
    assert_eq!(ended.by, By::Stop(15));
    assert!(disk::tests::is_met(dir.path()), "the disk was asked");
    let record = steps(dir.path(), "hangs").remove(0);
    assert!(record.whole(), "{:?}", record.why);
    // It hung until here.
    drop(goes_on);
}
