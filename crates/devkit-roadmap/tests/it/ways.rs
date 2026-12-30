//! Every state has a way out. One table over every situation an entry can be in and every event, so that a new state or event that leaves
//! an entry behind goes red here (the class: a state that nobody corrects).

use crate::common::{MONDAY, decision, entry, map, now, with_branch};
use devkit_roadmap::{
    Blind, Clearance, Entry, Filter, Kind, Landing, Limits, Refusal, Roadmap, Settings, Stand,
    StartAs, State, overview,
};

const ONE: Limits = Limits {
    building: 1,
    review: 1,
};

/// Where entry 1 can stand, with what is around it.
const SITUATIONS: [&str; 15] = [
    "inbox",
    "next",
    "heading",
    "question",
    "judge",
    "work dropped",
    "building",
    "no branch",
    "ready",
    "review",
    "landing",
    "landed",
    "parked",
    "done",
    "dropped",
];

const EVENTS: [&str; 14] = [
    "start",
    "hand-back",
    "cleared",
    "back",
    "done",
    "to inbox",
    "to next",
    "to parked",
    "to dropped",
    "one branch landed",
    "all branches landed",
    "landing stopped",
    "the rest of its work is finished",
    "answered",
];

/// What each event makes of each situation, in the order of [`EVENTS`]; `-` is a refusal or no change. The entry has two branches.
const TABLE: [(&str, [&str; 14]); 15] = [
    (
        "inbox",
        [
            "building", "-", "-", "-", "done", "-", "next", "parked", "dropped", "-", "-", "-",
            "-", "-",
        ],
    ),
    (
        "next",
        [
            "building", "-", "-", "-", "done", "inbox", "-", "parked", "dropped", "-", "-", "-",
            "-", "-",
        ],
    ),
    (
        "heading",
        [
            "building", "-", "-", "-", "done", "inbox", "-", "parked", "dropped", "-", "-", "-",
            "judge", "-",
        ],
    ),
    (
        "question",
        [
            "building", "-", "-", "-", "done", "-", "-", "parked", "dropped", "-", "-", "-", "-",
            "done",
        ],
    ),
    (
        "judge",
        [
            "building", "-", "-", "-", "done", "inbox", "-", "parked", "dropped", "-", "-", "-",
            "-", "-",
        ],
    ),
    (
        "work dropped",
        [
            "building", "-", "-", "-", "done", "inbox", "-", "parked", "dropped", "-", "-", "-",
            "judge", "-",
        ],
    ),
    (
        "building",
        [
            "-", "review", "-", "-", "done", "inbox", "next", "parked", "dropped", "-", "done",
            "-", "-", "-",
        ],
    ),
    (
        "no branch",
        [
            "building", "review", "-", "-", "done", "inbox", "next", "parked", "dropped", "-", "-",
            "-", "-", "-",
        ],
    ),
    (
        "ready",
        [
            "building", "-", "-", "building", "done", "inbox", "next", "parked", "dropped", "-",
            "done", "-", "-", "-",
        ],
    ),
    (
        "review",
        [
            "building", "-", "landing", "building", "done", "inbox", "next", "parked", "dropped",
            "-", "done", "-", "-", "-",
        ],
    ),
    (
        "landing",
        [
            "building", "-", "-", "building", "done", "inbox", "next", "parked", "dropped",
            "review", "done", "-", "-", "-",
        ],
    ),
    (
        "landed",
        [
            "building",
            "-",
            "-",
            "no branch",
            "done",
            "inbox",
            "next",
            "parked",
            "dropped",
            "-",
            "-",
            "-",
            "-",
            "-",
        ],
    ),
    (
        "parked",
        [
            "building", "-", "-", "-", "done", "inbox", "next", "-", "dropped", "-", "-", "-", "-",
            "-",
        ],
    ),
    (
        "done",
        [
            "-", "-", "-", "-", "-", "inbox", "next", "parked", "dropped", "-", "-", "-", "-", "-",
        ],
    ),
    (
        "dropped",
        [
            "-", "-", "-", "-", "done", "inbox", "next", "parked", "-", "-", "-", "-", "-", "-",
        ],
    ),
];

fn clearance() -> Clearance {
    Clearance {
        head: "98ecb7f4f8".into(),
        review: "review.md".into(),
    }
}

fn two(state: State) -> Entry {
    let mut e = with_branch(1, state);
    e.branch.push("work/1b".into());
    e
}

fn situation(name: &str) -> Roadmap {
    let served = |state| {
        let mut part = entry(3, state);
        part.serves = vec![1];
        map(vec![entry(1, State::Next), part])
    };
    let mut m = match name {
        "inbox" => map(vec![entry(1, State::Inbox)]),
        "next" => map(vec![entry(1, State::Next)]),
        "heading" => served(State::Next),
        "question" => {
            let mut q = entry(1, State::Next);
            q.kind = Kind::Question;
            map(vec![q, decision(9)])
        }
        "judge" => served(State::Done),
        "work dropped" => served(State::Dropped),
        "building" => map(vec![two(State::Building)]),
        "no branch" => map(vec![entry(1, State::Building)]),
        "ready" => {
            let mut m = map(vec![two(State::Building), with_branch(2, State::Review)]);
            m.hand_back(1, &ONE, &now()).unwrap();
            m
        }
        "review" => map(vec![two(State::Review)]),
        "landing" => {
            let mut m = map(vec![two(State::Review)]);
            m.cleared(1, clearance(), &now()).unwrap();
            m
        }
        "landed" => {
            let mut e = with_branch(1, State::Building);
            e.kind = Kind::Decision;
            e.source = Some("said on Monday".into());
            map(vec![e])
        }
        "parked" => map(vec![entry(1, State::Parked)]),
        "done" => map(vec![entry(1, State::Done)]),
        "dropped" => map(vec![entry(1, State::Dropped)]),
        other => panic!("no such situation: {other}"),
    };
    if name == "landed" {
        m.landed(&landings(&["work/1"]), &now());
    }
    assert_eq!(where_is(&m), name, "the situation is what it says");
    m
}

fn landings(branches: &[&str]) -> Vec<Landing> {
    branches
        .iter()
        .map(|b| Landing {
            branch: (*b).into(),
            commit: "abc1234".into(),
            run: None,
            at: i64::try_from(MONDAY).unwrap(),
        })
        .collect()
}

/// The situation entry 1 is in now.
fn where_is(m: &Roadmap) -> &'static str {
    let e = m.get(1).unwrap();
    let judged = m.to_judge().iter().any(|j| j.id == 1);
    let given_up = m.work_given_up().iter().any(|j| j.id == 1);
    let headed = m.serving(1).any(|s| !s.state.finished());
    match e.state {
        State::Inbox | State::Next if e.kind == Kind::Question => "question",
        State::Inbox => "inbox",
        State::Next if judged => "judge",
        State::Next if given_up => "work dropped",
        State::Next if headed => "heading",
        State::Next => "next",
        State::Building if e.ready => "ready",
        State::Building if e.branch.is_empty() => "no branch",
        State::Building => "building",
        State::Review => "review",
        State::Landing if judged => "landed",
        State::Landing => "landing",
        State::Parked => "parked",
        State::Done => "done",
        State::Dropped => "dropped",
    }
}

fn event(m: &mut Roadmap, name: &str) -> Result<(), Refusal> {
    let on = || StartAs {
        branch: Some("work/1".into()),
        ..StartAs::default()
    };
    match name {
        "start" => m.start(1, on(), &ONE, &now()).map(drop),
        "hand-back" => m.hand_back(1, &ONE, &now()).map(drop),
        "cleared" => m.cleared(1, clearance(), &now()).map(drop),
        "back" => m.back(1, &now()).map(drop),
        "done" => m.done(1, "run 1", &now()).map(drop),
        "to inbox" => m.put(1, State::Inbox, &now()).map(drop),
        "to next" => m.put(1, State::Next, &now()).map(drop),
        "to parked" => m.put(1, State::Parked, &now()).map(drop),
        "to dropped" => m.put(1, State::Dropped, &now()).map(drop),
        "one branch landed" => {
            m.landed(&landings(&["work/1b"]), &now());
            Ok(())
        }
        "all branches landed" => {
            m.landed(&landings(&["work/1", "work/1b"]), &now());
            Ok(())
        }
        "answered" => m.answered(1, 9, &now()).map(drop),
        "landing stopped" => {
            m.not_landed("work/1", "the run was red");
            Ok(())
        }
        "the rest of its work is finished" => {
            if m.get(3).is_some_and(|e| e.state != State::Done) {
                m.done(3, "run 3", &now())?;
            }
            Ok(())
        }
        other => panic!("no such event: {other}"),
    }
}

fn page(m: &Roadmap) -> String {
    let none = Filter::default();
    overview(m, &Settings::default(), &Blind, &now(), &none, &[], None).text
}

/// The commands the tool prints for entry 1, each carried out the way the program does it.
fn carry_out(m: &mut Roadmap, command: &str) -> Result<(), Refusal> {
    let words: Vec<&str> = command.split(' ').collect();
    match words.as_slice() {
        ["start", "1"] => m.start(1, StartAs::default(), &ONE, &now()).map(drop),
        ["hand-back", "1"] => event(m, "hand-back"),
        ["back", "1"] => event(m, "back"),
        ["cleared", "1", "--head", "<commit>", "--review", "<file>"] => event(m, "cleared"),
        ["answered", "1", "--by", "<decision>"] => event(m, "answered"),
        ["done", "1", "--evidence", "<proof>"] => event(m, "done"),
        ["edit", "1", "--state", state] => m.put(1, State::parse(state).unwrap(), &now()).map(drop),
        other => panic!("no command of the tool: {other:?}"),
    }
}

/// The file a writer would make of it is good.
fn is_good(m: &Roadmap) {
    let file = |entries: &[Entry]| devkit_roadmap::parse("f", &devkit_roadmap::render(entries));
    let of = |entries: &[Entry]| file(entries).unwrap().into_iter().map(|(_, e)| e).collect();
    let read = Roadmap::new(of(m.open()), of(m.finished()));
    assert_eq!(read.check(&Settings::default()), []);
}

#[test]
fn every_event_does_in_every_situation_what_the_table_says_and_loses_nobody() {
    assert_eq!(TABLE.map(|(name, _)| name), SITUATIONS);
    for (from, row) in TABLE {
        for (what, want) in EVENTS.iter().zip(row) {
            let mut m = situation(from);
            let before = m.clone();
            let result = event(&mut m, what);
            m.settle(&ONE, &now());
            let to = where_is(&m);
            let want = if want == "-" { from } else { want };
            assert_eq!(to, want, "{from}, {what}: {result:?}");
            if result.is_err() {
                assert_eq!(m, before, "{from}, {what}: a refusal changes nothing");
            }
            is_good(&m);
        }
    }
}

/// The two tests above and below see every state and every row of the crate's table.
#[test]
fn the_situations_cover_every_state_and_every_row() {
    let seen: Vec<State> = SITUATIONS
        .iter()
        .map(|name| situation(name).get(1).unwrap().state)
        .collect();
    for state in State::ALL {
        assert!(seen.contains(&state), "{state:?}");
    }
    for stand in Stand::ALL {
        let name = name_of(*stand);
        assert!(SITUATIONS.contains(&name), "{name} is not in the table");
        let m = situation(name);
        assert_eq!(m.stand(m.get(1).unwrap()), *stand, "{name}");
    }
}

/// The situation that shows a row of the ways. A new row does not compile without one.
fn name_of(stand: Stand) -> &'static str {
    match stand {
        Stand::Inbox => "inbox",
        Stand::Next => "next",
        Stand::Heading => "heading",
        Stand::Question => "question",
        Stand::Judge => "judge",
        Stand::WorkDropped => "work dropped",
        Stand::Building => "building",
        Stand::NoBranch => "no branch",
        Stand::Ready => "ready",
        Stand::Review => "review",
        Stand::Landing => "landing",
        Stand::Parked => "parked",
        Stand::Done => "done",
        Stand::Dropped => "dropped",
    }
}

/// Work with a branch of its own goes on, whatever serves it: it is not for a person to judge yet.
#[test]
fn an_entry_with_a_branch_at_work_is_not_judged_when_its_parts_are_finished() {
    let mut part = entry(3, State::Done);
    part.serves = vec![1];
    let mut m = map(vec![two(State::Building), part]);
    assert_eq!(m.stand(m.get(1).unwrap()), Stand::Building);
    m.put(1, State::Next, &now()).unwrap();
    assert_eq!(m.stand(m.get(1).unwrap()), Stand::Judge, "the control");
}

/// What serves an entry, in every mix of its states, and where the entry then stands. Work that was dropped was not done (roadmap 1889).
#[test]
fn an_entry_is_to_close_only_when_all_that_serves_it_was_done() {
    use State::{Building, Done, Dropped, Inbox, Landing, Next, Parked, Review};
    let rows: [(&[State], Stand); 14] = [
        (&[], Stand::Next),
        (&[Inbox], Stand::Heading),
        (&[Next], Stand::Heading),
        (&[Building], Stand::Heading),
        (&[Review], Stand::Heading),
        (&[Landing], Stand::Heading),
        (&[Parked], Stand::Heading),
        (&[Done], Stand::Judge),
        (&[Done, Done], Stand::Judge),
        (&[Dropped], Stand::WorkDropped),
        (&[Done, Dropped], Stand::WorkDropped),
        (&[Dropped, Done], Stand::WorkDropped),
        (&[Done, Dropped, Next], Stand::Heading),
        (&[Dropped, Parked], Stand::Heading),
    ];
    for state in State::ALL {
        assert!(rows.iter().any(|(s, _)| *s == [state]), "{state:?}");
    }
    for (serving, stand) in rows {
        let mut all = vec![entry(1, Next)];
        for (id, state) in (2..).zip(serving) {
            let mut part = entry(id, *state);
            part.serves = vec![1];
            all.push(part);
        }
        let m = map(all);
        assert_eq!(m.stand(m.get(1).unwrap()), stand, "{serving:?}");
        let text = page(&m);
        assert_eq!(
            text.contains("TO CLOSE (1)  1 entry 1"),
            stand == Stand::Judge,
            "{serving:?}: {text}"
        );
        let dropped: Vec<String> = (2..)
            .zip(serving)
            .filter(|(_, s)| **s == Dropped)
            .map(|(id, _)| id.to_string())
            .collect();
        let asks = format!(
            "GO ON? (1)    1 entry 1: {} served it and was dropped: go on, drop it, or is it done?  `roadmap start 1`, `roadmap edit 1 --state dropped`, `roadmap done 1 --evidence <proof>`",
            dropped.join(", ")
        );
        assert_eq!(
            text.contains(&asks),
            stand == Stand::WorkDropped,
            "{serving:?}: {text}"
        );
    }
}

/// One's own entry whose work was done or dropped is asked about in its own block, and doesn't stand a second time without that reason.
#[test]
fn an_own_entry_whose_work_is_closed_stands_once_on_the_page() {
    let mut settings = Settings::default();
    settings.me = Some("ann".into());
    for (state, block, yours) in [
        (State::Done, "TO CLOSE (1)", 0),
        (State::Dropped, "GO ON? (1)", 0),
        (State::Next, "FOR YOU (1)", 1),
    ] {
        let (mut mine, mut part) = (entry(1, State::Next), entry(3, state));
        mine.owner = Some("ann".into());
        part.serves = vec![1];
        let m = map(vec![mine, part]);
        let none = Filter::default();
        let text = overview(&m, &settings, &Blind, &now(), &none, &[], None).text;
        assert!(text.contains(block), "{state:?}: {text}");
        assert!(text.contains(&format!("FOR YOU ({yours})")), "{text}");
        assert_eq!(text.matches("entry 1").count(), 1, "{state:?}: {text}");
        assert_eq!(m.for_you(&settings).len(), yours, "{state:?}");
    }
}

/// Every command the tool prints for a situation is accepted there and moves the entry on, and the page shows the entry or says how many
/// stand aside and how to take one in.
#[test]
fn every_situation_prints_a_way_out_that_works() {
    for from in SITUATIONS {
        let m = situation(from);
        let ways: Vec<String> = m
            .stand(m.get(1).unwrap())
            .way()
            .commands
            .iter()
            .map(|c| c.replace("{id}", "1"))
            .collect();
        assert!(!ways.is_empty(), "{from} has no way out");
        for way in &ways {
            let mut after = m.clone();
            carry_out(&mut after, way).unwrap_or_else(|no| panic!("{from}, {way}: {no}"));
            assert_ne!(where_is(&after), from, "{way} moves nothing on");
        }
        let text = page(&m);
        let shown = match from {
            "inbox" => text.contains("inbox 1") && text.contains("--state next`"),
            "parked" => text.contains("parked 1") && text.contains("--state next`"),
            "heading" => text.contains("entry 3"),
            "done" | "dropped" => !text.contains("entry 1"),
            "next" | "building" | "no branch" => text.contains("entry 1"),
            // The review place, a review, a landing and a person's judgement: the page names the command.
            _ => text.contains("entry 1") && text.contains(&format!("`roadmap {}`", ways[0])),
        };
        assert!(shown, "{from}:\n{text}");
    }
}
