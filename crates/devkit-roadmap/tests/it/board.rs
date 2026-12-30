//! The board: that every entry stands on it exactly once with all that is written about it, that no text of an entry becomes part of the
//! page, that each thing it could not find out is said with its reason, and that it can be read.

use crate::common::{MONDAY, Place as Folder, at, decision, entry, map, now, with_branch};
use devkit_roadmap::{
    BOARD_MARK, Beside, Blind, Board, Change, Entry, Filter, Kind, Links, LongNote, LongNotes,
    Main, MainState, Mask, Merge, Place, Repository, Roadmap, Run, Seen, Settings, Shelf, State,
    Text, board,
};
use std::collections::BTreeMap;

const WHY: &str = "nobody asked";
const HEAD: &str = "2 changes are not on the server";

/// Everything is known, and there is nothing beside the entries.
fn known() -> Beside<'static> {
    let mut b = Beside::new(Mask::OnThisMachine, &[], None, WHY);
    b.repositories = Ok(vec![Repository {
        name: "site".into(),
        main: Ok(green()),
    }]);
    b.long_notes = Ok(BTreeMap::new());
    b.texts = Ok((Vec::new(), Vec::new()));
    b.changes = Ok(vec![Change {
        at: i64::try_from(MONDAY).unwrap() - 14 * 24 * 3600,
        subject: "chore(roadmap): add x".into(),
    }]);
    b.merges = Ok(Vec::new());
    b.links = Links {
        runs: Ok("https://ci.invalid/runs/".into()),
        roadmap: shelf(&[]),
        project: shelf(&[]),
    };
    b
}

fn shelf(paths: &[&str]) -> Seen<Shelf> {
    Ok(Shelf {
        address: "https://git.invalid/at/98ecb7f4f8/".into(),
        commit: "98ecb7f4f8".into(),
        there: paths.iter().map(|p| p.to_string()).collect(),
    })
}

fn text(file: &str, text: &str) -> Text {
    Text {
        file: file.into(),
        text: text.into(),
    }
}

fn green() -> Main {
    Main {
        state: MainState::Green,
        says: "the counting run".into(),
        run: Some(Run {
            name: "run 412".into(),
            address: "https://ci.invalid/runs/412".into(),
        }),
        at: Some(i64::try_from(MONDAY).unwrap()),
    }
}

fn made(m: &Roadmap, settings: &Settings, tag: Option<&str>, beside: &Beside<'_>) -> Board {
    let filter = Filter {
        tag: tag.map(String::from),
        adrs: false,
    };
    let clock = at(MONDAY + 3 * 3600);
    board(m, settings, &Blind, &clock, &filter, beside)
}

fn page(m: &Roadmap, settings: &Settings, tag: Option<&str>) -> String {
    let head = [HEAD.to_string()];
    let beside = Beside {
        head: &head,
        ..known()
    };
    made(m, settings, tag, &beside)
        .only_for_this_machine()
        .into()
}

/// The list with this id.
fn part<'a>(html: &'a str, id: &str) -> &'a str {
    let from = html.split_once(&format!("<section id=\"{id}\""));
    let from = from.unwrap_or_else(|| panic!("no list {id}")).1;
    from.split_once("</section>").unwrap().0
}

/// The cards of a list, each by its number.
fn ids(list: &str) -> Vec<u32> {
    let id = |c: &str| c.split_once('"').unwrap().0.parse().unwrap();
    list.split("<li id=\"e").skip(1).map(id).collect()
}

/// The card of the entry `id`.
fn card(html: &str, id: u32) -> &str {
    let from = html.split_once(&format!("<li id=\"e{id}\">"));
    let from = from.unwrap_or_else(|| panic!("no card {id}")).1;
    from.split_once("</li>").unwrap().0
}

/// What an open card says under `name`.
fn field<'a>(card: &'a str, name: &str) -> &'a str {
    let from = card.split_once(&format!("<dt>{name}</dt><dd>"));
    let from = from.unwrap_or_else(|| panic!("no {name} in {card}")).1;
    from.split_once("</dd>").unwrap().0
}

fn marks(card: &str) -> Vec<&str> {
    let mark = |m: &'_ str| -> usize { m.find('<').unwrap() };
    let marks = card.split("<span class=\"mark ").skip(1);
    marks
        .map(|m| m.split_once('>').unwrap().1)
        .map(|m| &m[..mark(m)])
        .collect()
}

fn ann() -> Settings {
    let mut s = Settings::default();
    s.me = Some("ann".into());
    s
}

/// One entry of every kind of card.
fn busy() -> Roadmap {
    let mut mine = entry(1, State::Next);
    mine.owner = Some("ann".into());
    let mut blocked = entry(2, State::Next);
    blocked.needs = vec![1, 4];
    let mut question = entry(3, State::Next);
    question.kind = Kind::Question;
    let mut hot = with_branch(5, State::Building);
    hot.urgent = Some("main is red".into());
    let mut ready = with_branch(6, State::Building);
    ready.ready = true;
    let mut cleared = with_branch(8, State::Landing);
    cleared.cleared = Some(devkit_roadmap::Cleared {
        head: "98ecb7f4f8".into(),
        review: "r.md".into(),
        at: now().at,
    });
    let mut theirs = entry(16, State::Next);
    theirs.kind = Kind::Question;
    theirs.owner = Some("bob".into());
    let mut own_but_finished = decision(17);
    own_but_finished.owner = Some("ann".into());
    let mut own_but_blocked = entry(19, State::Next);
    own_but_blocked.owner = Some("ann".into());
    own_but_blocked.needs = vec![1];
    let mut part = entry(11, State::Next);
    part.serves = vec![10];
    let mut finished = entry(12, State::Done);
    finished.serves = vec![10, 13, 17];
    finished.moved = Some(now().at);
    let mut old = entry(14, State::Done);
    old.moved = Some(at(MONDAY - 2 * 86_400).at);
    Roadmap::new(
        vec![
            mine,
            blocked,
            question,
            with_branch(4, State::Building),
            hot,
            ready,
            with_branch(7, State::Review),
            cleared,
            entry(9, State::Inbox),
            decision(10),
            part,
            decision(13),
            theirs,
            own_but_finished,
            own_but_blocked,
            entry(18, State::Building),
            entry(15, State::Parked),
        ],
        vec![finished, old],
    )
}

/// Every entry stands in one list and in no other, whatever its state, its kind and its owner are.
#[test]
fn every_entry_stands_exactly_once() {
    let (mut open, mut finished, mut id) = (Vec::new(), Vec::new(), 0);
    for state in State::ALL {
        for kind in [Kind::Work, Kind::Decision, Kind::Question] {
            for owner in [None, Some("ann"), Some("bob")] {
                for branch in [false, true] {
                    id += 1;
                    let mut e = entry(id, state);
                    if branch {
                        e = with_branch(id, state);
                    }
                    e.kind = kind;
                    e.owner = owner.map(String::from);
                    let to = if state.finished() {
                        &mut finished
                    } else {
                        &mut open
                    };
                    to.push(e);
                }
            }
        }
    }
    let html = page(&Roadmap::new(open, finished), &ann(), None);
    let mut seen = ids(&html);
    seen.sort_unstable();
    assert_eq!(seen, (1..=id).collect::<Vec<u32>>());
    assert!(id == 144, "every state with every kind, owner and branch");
}

#[test]
fn each_list_holds_its_entries_in_its_order() {
    let m = busy();
    let html = page(&m, &ann(), None);
    assert!(html.starts_with(BOARD_MARK));
    let of = |id: &str| ids(part(&html, id));
    assert_eq!(of("for-you"), [1, 3]);
    assert_eq!(of("building"), [4, 5, 6, 18]);
    assert_eq!(of("review"), [7]);
    assert_eq!(of("landing"), [8]);
    assert_eq!(of("next"), [2, 11, 16, 19], "in the order of work");
    assert_eq!(of("inbox"), [9]);
    assert_eq!(of("decisions"), [17, 13, 10]);
    assert_eq!(of("finished"), [12, 14], "the newest first");
    assert_eq!(of("aside"), [15]);
    let lists: Vec<usize> = html
        .match_indices("<section id=")
        .map(|(at, _)| at)
        .collect();
    assert_eq!(
        lists.len(),
        Place::ALL.len() + 2,
        "and the plans and records, and the times"
    );
    let marked = |id: u32, want: &[&str]| assert_eq!(marks(card(&html, id)), want, "{id}");
    marked(1, &["next"]);
    marked(3, &["question", "next"]);
    marked(2, &["waits for 1, 4"]);
    marked(11, &[]);
    marked(16, &["question"]);
    marked(19, &["waits for 1"]);
    marked(4, &[]);
    marked(5, &["urgent: main is red", "not counted"]);
    marked(6, &["ready for review"]);
    marked(18, &["no branch, not counted"]);
    marked(8, &["cleared"]);
    marked(13, &["next", "all its work is done"]);
    marked(15, &["parked"]);
}

/// The newest decision comes first by the day it was written down, the newest finished one by the moment it was finished.
#[test]
fn what_is_behind_us_begins_with_the_newest() {
    let on = |id, day: &str| {
        let mut e = decision(id);
        e.added = day.parse().unwrap();
        e
    };
    let done = |id, moved: Option<&str>| {
        let mut e = entry(id, State::Done);
        e.moved = moved.map(|m| m.parse().unwrap());
        e
    };
    let m = Roadmap::new(
        vec![
            on(1, "2026-02-01"),
            on(2, "2026-03-01"),
            on(3, "2026-02-14"),
        ],
        vec![
            done(4, Some("2026-03-01T10:00:00+08:00")),
            done(5, Some("2026-03-01T03:00:00Z")),
            done(6, None),
        ],
    );
    let html = page(&m, &ann(), None);
    assert_eq!(ids(part(&html, "decisions")), [2, 3, 1]);
    // Without a moment the day it was written down counts, which is the second of March.
    assert_eq!(ids(part(&html, "finished")), [6, 5, 4]);
    assert!(
        card(&html, 5).contains("5 \u{b7} 2026-03-01 11:00</span>"),
        "by the clock of the page"
    );
}

/// An open card shows every field, and says of one that a reader may miss that it is empty.
#[test]
fn an_open_card_says_everything_that_is_written_down() {
    let mut e = with_branch(1, State::Landing);
    e.hours = Some(4.5);
    e.note = Some("ask bob".into());
    e.source = Some("ann, on Monday".into());
    e.serves = vec![2, 77];
    e.needs = vec![3];
    e.adr = vec!["site/0012".into()];
    e.done_when = Some("the tide is right".into());
    e.evidence = Some("run 412".into());
    e.due = Some("2026-03-09".parse().unwrap());
    e.cleared = Some(devkit_roadmap::Cleared {
        head: "98ecb7f4f8".into(),
        review: "r.md".into(),
        at: now().at,
    });
    e.tags = vec!["docs".into()];
    let mut gone = entry(4, State::Dropped);
    gone.serves = vec![2];
    let m = Roadmap::new(
        vec![e, entry(2, State::Next), entry(3, State::Next)],
        vec![gone],
    );
    let mut beside = known();
    beside.long_notes = Ok(BTreeMap::from([(1, Ok("# Tides\n\n| a | b |".into()))]));
    let html = made(&m, &ann(), None, &beside);
    let html = html.only_for_this_machine();
    let full = card(html, 1);
    let line = |id: u32, state: &str| {
        format!("<span class=\"line\"><a href=\"#e{id}\">{id} entry {id}</a>, {state}</span>")
    };
    for (name, says) in [
        ("Note", "ask bob".to_string()),
        ("Hours", "4.5 (estimate)".into()),
        ("Source", "ann, on Monday".into()),
        (
            "Serves",
            line(2, "next") + "<span class=\"line\">77: <b>not known</b>, there is no such entry</span>",
        ),
        ("Needs", line(3, "next")),
        ("Branch", "work/1".into()),
        ("Decision records", "site/0012".into()),
        ("Cleared", "98ecb7f4f8 by r.md, 2026-03-02 09:00".into()),
        ("Done when", "the tide is right".into()),
        ("Proof", "run 412".into()),
        (
            "Goes on when",
            "its branch lands; else `roadmap back 1`".into(),
        ),
        (
            "Dates",
            "written down 2026-03-02; begun 2026-03-02 09:00; moved here 2026-03-02 09:00; due 2026-03-09".into(),
        ),
        ("Long note", "<div class=\"long\"># Tides\n\n| a | b |</div>".into()),
    ] {
        assert_eq!(field(full, name), says, "{name}");
    }
    assert!(full.contains("<span class=\"mark topic\">docs</span>"));
    assert!(
        full.contains("1 \u{b7} 4.5 h \u{b7} for 3 h</span>"),
        "{full}"
    );
    let bare = card(html, 3);
    for (name, says) in [
        ("Note", "none"),
        ("Hours", "not estimated"),
        ("Source", "no source"),
    ] {
        assert_eq!(field(bare, name), says, "{name}");
    }
    assert!(!bare.contains("Long note"));
    assert_eq!(
        field(card(html, 2), "Work for it"),
        "0 of 2 done, 1 dropped:".to_string() + &line(1, "landing") + &line(4, "dropped")
    );
    assert_eq!(field(card(html, 4), "Dates"), "written down 2026-03-02");
}

/// The proof of a finished entry is what a reader looks for: without one the card says so.
#[test]
fn a_finished_entry_without_a_proof_says_so() {
    let html = page(
        &map(vec![entry(1, State::Done), entry(2, State::Dropped)]),
        &ann(),
        None,
    );
    assert_eq!(field(card(&html, 1), "Proof"), "none is written down");
    assert!(
        !card(&html, 2).contains("Proof"),
        "nobody proves what was dropped"
    );
}

/// What the page of a phone shows as "for you" is what the board shows there.
#[test]
fn for_you_is_what_only_the_person_can_do_or_answer() {
    let of =
        |m: &Roadmap, s: &Settings| -> Vec<u32> { m.for_you(s).iter().map(|e| e.id).collect() };
    assert_eq!(of(&busy(), &ann()), [1, 3]);
    // Nobody is named in the settings: a question that nobody owns still waits for the person.
    assert_eq!(of(&busy(), &Settings::default()), [3]);
}

/// The count and the limit stand on top; over the limit is a word, not only a colour. The urgent one does not count.
#[test]
fn a_list_says_its_count_and_its_limit() {
    let html = page(&busy(), &ann(), None);
    let used = busy().holding(State::Building).len();
    let head = |id: &str| part(&html, id).split_once("</h2>").unwrap().0;
    let building = head("building");
    assert!(
        building.contains(&format!("{used} of 1")) && building.contains("over the limit"),
        "{building}"
    );
    let review = head("review");
    assert!(
        review.contains("1 of 1") && !review.contains("over"),
        "{review}"
    );
    assert!(html.contains(&format!("<a href=\"#building\">building {used} of 1</a>")));
    assert!(html.contains("<a href=\"#finished\">finished 2</a>"));
    assert!(part(&page(&map(vec![]), &ann(), None), "next").contains("nothing here"));
}

/// The first lines answer what matters most, before anything else of the page: is main good, what is being done, what comes next.
#[test]
fn the_first_lines_say_whether_main_is_green_what_is_built_and_what_is_next() {
    let first = |html: &str| {
        let (_, header) = html.split_once("<header>\n").unwrap();
        assert!(header.starts_with("<ul class=\"now\">"), "{header}");
        header.split_once("</ul>").unwrap().0.to_string()
    };
    let now = first(&page(&busy(), &ann(), None));
    let lines: Vec<&str> = now.lines().collect();
    assert_eq!(
        lines[0],
        "<ul class=\"now\"><li><b class=\"name\">site</b> <span class=\"mark good\">green</span>the counting run, \
         <a href=\"https://ci.invalid/runs/412\">run 412</a>, 2026-03-02 09:00</li>"
    );
    assert!(
        lines[1]
            .contains("building</b>: <a href=\"#e4\">4 entry 4</a>; <a href=\"#e5\">5 entry 5</a>")
    );
    assert!(lines[2].contains("review</b>: <a href=\"#e7\">7 entry 7</a>"));
    assert!(lines[3].contains("landing</b>: <a href=\"#e8\">8 entry 8</a>"));
    assert!(
        lines[4].contains("next</b>: <a href=\"#e11\">11 entry 11</a>"),
        "{}",
        lines[4]
    );
    let idle = first(&page(&map(vec![entry(1, State::Inbox)]), &ann(), None));
    assert!(idle.contains("building</b>: nothing</li>"), "{idle}");
    assert!(
        idle.contains("next</b>: nothing that could begin now</li>"),
        "{idle}"
    );
}

/// Each answer about a main branch, and each way of having none.
#[test]
fn main_is_green_only_when_somebody_said_so() {
    let first = |repositories| {
        let beside = Beside {
            repositories,
            ..known()
        };
        let made = made(&map(vec![]), &ann(), None, &beside);
        let html = made.only_for_this_machine();
        let line = html
            .split_once("<li>")
            .unwrap()
            .1
            .split_once("</li>")
            .unwrap()
            .0;
        let foot = html.split_once("<footer>").unwrap().1;
        let foot = foot.split_once("</footer>").unwrap().0;
        (line.to_string(), foot.to_string())
    };
    let one = |main| {
        first(Ok(vec![Repository {
            name: "site".into(),
            main,
        }]))
    };
    for (state, word) in [
        (MainState::Green, "good\">green"),
        (MainState::Red, "bad\">red"),
        (MainState::Running, "you\">still running"),
    ] {
        let (line, foot) = one(Ok(Main { state, ..green() }));
        assert!(
            line.contains(word) && !foot.contains("main"),
            "{line} {foot}"
        );
    }
    let (line, foot) = one(Ok(Main {
        at: None,
        run: None,
        says: String::new(),
        ..green()
    }));
    assert!(line.ends_with("green</span>when is not known"), "{line}");
    assert!(
        foot.contains("when main of site was tested (no time was given)"),
        "{foot}"
    );
    for (answer, says) in [
        (one(Err("401".into())), "401"),
        (first(Err("no server".into())), "no server"),
        (first(Ok(Vec::new())), "no repository was named"),
    ] {
        let (line, foot) = answer;
        assert!(
            line.contains(&format!("<b>not known</b>, because: {says}")),
            "{line}"
        );
        assert!(
            !line.contains("class=\"mark") && foot.contains(&format!("green ({says})")),
            "{foot}"
        );
    }
}

/// Everything that could not be found out stands at the end with its reason, once, and the head counts it.
#[test]
fn what_is_not_known_is_said_with_its_reason_and_counted() {
    let m = map(vec![
        entry(1, State::Next),
        entry(2, State::Next),
        entry(3, State::Next),
    ]);
    let head = [];
    let html = made(
        &m,
        &ann(),
        None,
        &Beside::new(Mask::OnThisMachine, &head, None, WHY),
    );
    let html = html.only_for_this_machine();
    let foot = html.split_once("<footer>").unwrap().1;
    for what in [
        "whether main is green (nobody asked)",
        "the long notes (nobody asked)",
        "branches (not connected)",
    ] {
        assert_eq!(foot.matches(what).count(), 1, "{what}: {foot}");
    }
    let n = foot.matches("<li>").count();
    assert!(html.contains(&format!(
        "<a href=\"#not-known\">{n} things not known here</a>"
    )));
    assert!(html.contains("<h2 id=\"not-known\">"));
    // A card doesn't say that it has no long note when nobody could look.
    assert_eq!(
        field(card(html, 1), "Long note"),
        "<b>not known</b>, because: nobody asked"
    );
    let mut beside = known();
    beside.long_notes = Ok(BTreeMap::from([(2, Err("it is not UTF-8 text".into()))]));
    let one = made(&m, &ann(), None, &beside);
    let one = one.only_for_this_machine();
    assert_eq!(
        field(card(one, 2), "Long note"),
        "<b>not known</b>, because: it is not UTF-8 text"
    );
    assert!(!card(one, 3).contains("Long note"));
    assert!(
        one.split_once("<footer>")
            .unwrap()
            .1
            .contains("the long note of 2 (it is not UTF-8 text)")
    );
}

/// The page names its warnings itself, folded, and a text in one stays a text.
#[test]
fn the_warnings_stand_on_the_page_folded() {
    let none = page(&map(vec![entry(1, State::Next)]), &ann(), None);
    assert!(!none.contains("warning"));
    let mut late = entry(1, State::Next);
    late.due = Some("2026-02-01".parse().unwrap());
    let mut twice = with_branch(2, State::Building);
    twice.branch = vec!["<b>".into()];
    let html = page(
        &map(vec![late, twice, with_branch(3, State::Building)]),
        &ann(),
        None,
    );
    let (_, folded) = html
        .split_once("<details><summary>2 warnings</summary>")
        .unwrap();
    let folded = folded.split_once("</details>").unwrap().0;
    assert!(
        folded.contains("<li>date: 1 was due 2026-02-01") && folded.contains("--due &lt;day&gt;"),
        "{folded}"
    );
    assert!(
        folded.contains("<li>limit: ") && !html.contains("<b><"),
        "{folded}"
    );
}

/// Entries that only wait for a word of a person are named in the head: those whose work is done, and those whose work was dropped.
#[test]
fn what_is_to_close_and_what_is_to_go_on_with_stands_in_the_head() {
    let mut part = entry(3, State::Done);
    part.serves = vec![1];
    let mut gone = entry(4, State::Dropped);
    gone.serves = vec![2];
    let m = Roadmap::new(
        vec![entry(1, State::Next), entry(2, State::Next)],
        vec![part, gone],
    );
    let html = page(&m, &ann(), None);
    let under = |head: &str| {
        let (_, rest) = html
            .split_once(&format!("<summary>{head}</summary>"))
            .unwrap();
        rest.split_once("</details>").unwrap().0.to_string()
    };
    let link = |id: u32| format!("<ul><li><a href=\"#e{id}\">{id} entry {id}</a></li></ul>");
    assert_eq!(under("1 to close: all their work is done").trim(), link(1));
    assert_eq!(
        under("1 to go on with, to drop or to close: work of theirs was dropped").trim(),
        link(2)
    );
    assert_eq!(
        marks(card(&html, 2)),
        ["4 served it and was dropped: go on, drop it, or is it done?"]
    );
}

#[test]
fn a_tag_shows_only_its_entries_and_the_limits_stay_whole() {
    let mut tagged = entry(20, State::Next);
    tagged.tags = vec!["docs".into()];
    tagged.serves = vec![1];
    let mut all = busy().open().to_vec();
    all.push(tagged);
    // Two that landed, one of them with the tag.
    let landed = |id: u32| {
        let mut e = with_branch(id, State::Done);
        e.evidence = Some(format!("work/{id} landed as 98ecb7f4f8"));
        e
    };
    let mut done = vec![landed(30), landed(31)];
    done[1].tags = vec!["docs".into()];
    // When this one landed is not known, and a board without it doesn't tell.
    done.push(landed(32));
    done[2].moved = None;
    let html = page(&Roadmap::new(all, done), &ann(), Some("docs"));
    let times = part(&html, "times");
    assert!(times.contains("31 entry 31") && !times.contains("30 entry 30"));
    assert!(!html.contains("is no moment") && !times.contains("32"));
    assert_eq!(ids(&html), [20, 31]);
    assert!(html.contains("only entries tagged docs") && part(&html, "review").contains("1 of 1"));
    // An entry without a card here is named, and is no link into nothing.
    assert_eq!(
        field(card(&html, 20), "Serves"),
        "<span class=\"line\">1 entry 1, next</span>"
    );
}

/// The file with the finished entries is broken: the board shows the last committed ones and says so, and none is missing.
#[test]
fn a_broken_file_of_finished_entries_is_said_and_loses_nobody() {
    let (place, store) = Folder::with_roadmap();
    let mut quiet = |_: &str| {};
    store
        .write("two", &now(), &mut quiet, |m, _| {
            m.add(crate::common::titled("one"), State::Next, &now())?;
            m.add(crate::common::titled("two"), State::Next, &now())?;
            m.done(1, "run 412", &now())?;
            Ok(vec![])
        })
        .unwrap();
    std::fs::write(
        place.file(devkit_roadmap::DONE_FILE),
        "format = 1\n\n[[entry]]\nid = ",
    )
    .unwrap();
    let seen = store.read().unwrap();
    let broken = seen.broken.unwrap().to_string();
    let beside = Beside {
        broken: Some(&broken),
        ..known()
    };
    let html = made(&seen.roadmap, &seen.settings, None, &beside);
    let html = html.only_for_this_machine();
    assert_eq!(ids(part(html, "finished")), [1]);
    let (_, said) = html.split_once("broken file</span> ").unwrap();
    assert!(
        said.starts_with("roadmap-done.toml")
            && said.contains("The board shows the last committed version."),
        "{said}"
    );
}

/// What a text names and what is there is a link, at the commit of the page. What is not there stays a word, and so does an address:
/// a text can't lead anybody to a place of its own.
#[test]
fn a_text_links_to_what_it_names_and_an_address_in_it_is_no_link() {
    let mut e = entry(1, State::Next);
    e.note = Some("entry 2, run 4120, plan-b and https://evil.invalid/plan-b.md; plan-c.md".into());
    e.source = Some("review-a.md".into());
    e.adr = vec!["adr/0012".into()];
    let mut done = entry(2, State::Done);
    done.evidence = Some("run 4121; entry 3".into());
    let m = map(vec![e, done]);
    let links = Links {
        roadmap: shelf(&["plan-b.md", "review-a.md"]),
        project: shelf(&["docs/adr/0012-tides.md"]),
        ..known().links
    };
    let mut beside = Beside { links, ..known() };
    beside.long_notes = Ok(BTreeMap::from([(1, Ok("as in plan-b.md".into()))]));
    let one = made(&m, &ann(), None, &beside);
    let of = |id, name| field(card(one.only_for_this_machine(), id), name).to_string();
    let git = "https://git.invalid/at/98ecb7f4f8";
    assert_eq!(
        of(1, "Note"),
        format!(
            "<a href=\"#e2\">entry 2</a>, run <a href=\"https://ci.invalid/runs/4120\">4120</a>, <a href=\"{git}/plan-b.md\">plan-b</a> \
             and https://evil.invalid/plan-b.md; plan-c.md"
        )
        .replace("<a href=\"#e2\">entry 2</a>", "entry <a href=\"#e2\">2</a>")
    );
    assert_eq!(
        of(1, "Source"),
        format!("<a href=\"{git}/review-a.md\">review-a.md</a>")
    );
    assert_eq!(
        of(1, "Decision records"),
        format!("<a href=\"{git}/docs/adr/0012-tides.md\">adr/0012</a>")
    );
    assert!(of(1, "Long note").contains(&format!("as in <a href=\"{git}/plan-b.md\">")));
    assert_eq!(
        of(2, "Proof"),
        "run <a href=\"https://ci.invalid/runs/4121\">4121</a>; entry 3"
    );

    // Nobody knows where these places are: the words stay, and the page says it once.
    beside.links = Beside::new(Mask::OnThisMachine, &[], None, WHY).links;
    let blind = made(&m, &ann(), None, &beside);
    let html = blind.only_for_this_machine();
    assert_eq!(field(card(html, 1), "Source"), "review-a.md");
    let foot = html.split_once("<footer>").unwrap().1;
    for what in ["runs", "notes and plans", "files of the project"] {
        assert!(
            foot.contains(&format!("where {what} can be opened ({WHY})")),
            "{foot}"
        );
    }
}

/// A link is made only of what the mask left alone: a path that holds a secret stands nowhere, not even in an address.
#[test]
fn a_link_holds_nothing_that_the_mask_took_out() {
    let mut e = entry(1, State::Next);
    e.source = Some("plan-a=secret+1.md".into());
    let mask = |text: &str| text.replace("a=secret+1", "***");
    let beside = Beside {
        mask: Mask::With(&mask),
        texts: Ok((
            vec![text("plan-a=secret+1.md", "# About a=secret+1")],
            vec![],
        )),
        links: Links {
            roadmap: shelf(&["plan-a=secret+1.md"]),
            ..known().links
        },
        ..known()
    };
    let made = made(&map(vec![e]), &ann(), None, &beside);
    let html = made.to_send().unwrap();
    assert!(html.contains("About ***") && !html.contains("secret"));
}

/// The plans, notes and records: by their title, each a link when the server has it, and never a note that is on a card already.
#[test]
fn the_plans_and_records_stand_with_their_titles() {
    let texts = vec![
        text("notes/1.md", "# on its card"),
        text("notes/77.md", "# of nobody"),
        text("plan b/#1?.md", "no heading"),
        text("/elsewhere/c.md", "\n##  \n## A <b>plan</b>\n# later"),
    ];
    let mut beside = Beside {
        links: Links {
            roadmap: shelf(&["notes/77.md", "plan b/#1?.md"]),
            ..known().links
        },
        ..known()
    };
    beside.texts = Ok((texts, vec!["d.md (no right)".into()]));
    let m = map(vec![entry(1, State::Next)]);
    let one = made(&m, &ann(), None, &beside);
    let html = one.only_for_this_machine();
    let list = part(html, "texts");
    let lines: Vec<&str> = list
        .split("<li>")
        .skip(1)
        .map(|l| l.split_once("</li>").unwrap().0)
        .collect();
    let git = "https://git.invalid/at/98ecb7f4f8";
    assert_eq!(
        lines,
        [
            format!("<p><a href=\"{git}/notes/77.md\">of nobody</a><span class=\"foot\">notes/77.md</span></p>"),
            format!("<p><a href=\"{git}/plan%20b/%231%3F.md\">plan b/#1?.md</a><span class=\"foot\">plan b/#1?.md</span></p>"),
            "<p>A &lt;b&gt;plan&lt;/b&gt;<span class=\"foot\">/elsewhere/c.md (not on the server)</span></p>".into(),
        ]
    );
    assert!(html.contains("<a href=\"#texts\">plans and records 3</a>"));
    assert!(
        html.split_once("<footer>")
            .unwrap()
            .1
            .contains("a note or plan: d.md (no right)")
    );
    beside.texts = Err("no folder".into());
    let blind = made(&m, &ann(), None, &beside);
    assert!(
        blind
            .only_for_this_machine()
            .contains("<li>the notes and plans (no folder)</li>")
    );
    let list = part(blind.only_for_this_machine(), "texts");
    assert!(
        list.contains("0, the rest not known")
            && list.contains("<b>not known</b>, because: no folder"),
        "{list}"
    );
}

/// Every text of an entry and of what stands beside it, each with a word of its own that no code of ours holds.
fn all_texts() -> (Roadmap, Settings, Vec<&'static str>) {
    let words = [
        "\u{3a9}title",
        "\u{3a9}owner",
        "\u{3a9}urgent",
        "\u{3a9}note",
        "\u{3a9}source",
        "\u{3a9}branch",
        "\u{3a9}adr",
        "\u{3a9}review",
        "\u{3a9}when",
        "\u{3a9}proof",
        "\u{3a9}tag",
        "\u{3a9}other",
        "\u{3a9}state",
        "\u{3a9}over-the-limit",
    ];
    let text = |n: usize| words[n].to_string();
    let mut e = with_branch(1, State::Landing);
    e.title = text(0);
    e.owner = Some(text(1));
    e.urgent = Some(text(2));
    e.note = Some(text(3));
    e.source = Some(text(4));
    e.branch = vec![text(5)];
    e.adr = vec![text(6)];
    e.cleared = Some(devkit_roadmap::Cleared {
        head: "98ecb7f4f8".into(),
        review: text(7),
        at: now().at,
    });
    e.done_when = Some(text(8));
    e.evidence = Some(text(9));
    e.tags = vec![text(10)];
    e.serves = vec![2];
    let mut other: Entry = entry(2, State::Next);
    other.title = text(11);
    let mut s = ann();
    s.names.insert(State::Next, text(12));
    // A limit that is passed is a warning, and it names the state.
    s.names.insert(State::Review, text(13));
    (
        map(vec![
            e,
            other,
            with_branch(3, State::Review),
            with_branch(4, State::Review),
        ]),
        s,
        words.to_vec(),
    )
}

/// Every text goes through the caller's mask, and a board that was made without one can't be sent.
#[test]
fn every_text_is_masked_and_an_unmasked_board_is_not_sent() {
    let (m, s, mut words) = all_texts();
    let more = [
        "\u{3a9}head",
        "\u{3a9}broken",
        "\u{3a9}long",
        "\u{3a9}site",
        "\u{3a9}says",
        "\u{3a9}run",
        "\u{3a9}why",
        "\u{3a9}file",
        "\u{3a9}head2",
        "\u{3a9}unread",
    ];
    words.extend(more);
    let head = [more[0].to_string()];
    let main = Main {
        says: more[4].into(),
        run: Some(Run {
            name: more[5].into(),
            address: "https://reader:\u{3a9}word@ci.invalid/1".into(),
        }),
        ..green()
    };
    let of = |mask| {
        let main: Seen<Main> = Ok(main.clone());
        let beside = Beside {
            texts: Ok((
                vec![text(more[7], &format!("# {}", more[8]))],
                vec![more[9].into()],
            )),
            broken: Some(more[1]),
            long_notes: Ok(BTreeMap::from([
                (1, Ok(more[2].into())),
                (2, Err(more[6].into())),
            ])),
            repositories: Ok(vec![Repository {
                name: more[3].into(),
                main,
            }]),
            ..Beside::new(mask, &head, None, more[6])
        };
        made(&m, &s, None, &beside)
    };
    let open = of(Mask::OnThisMachine);
    for word in &words {
        assert!(
            open.only_for_this_machine().contains(word),
            "the control: {word} is on the page"
        );
    }
    let refused = open.to_send().unwrap_err();
    assert!(
        refused.why.contains("without a look for secrets"),
        "{refused}"
    );
    assert!(
        open.only_for_this_machine()
            .contains("not searched for secrets, so this page stays on this machine")
    );
    let mask = |text: &str| text.replace('\u{3a9}', "*");
    let masked = of(Mask::With(&mask));
    let sent = masked.to_send().unwrap();
    let left: Vec<&&str> = words.iter().filter(|w| sent.contains(**w)).collect();
    assert!(left.is_empty() && !sent.contains('\u{3a9}'), "{left:?}");
    assert!(sent.contains("*title") && !sent.contains("not searched for secrets"));
    let warnings = |html: &str| {
        html.split_once("limit: ")
            .unwrap()
            .1
            .split_once("</ul>")
            .unwrap()
            .0
            .to_string()
    };
    assert!(
        warnings(open.only_for_this_machine()).contains("over-the-limit"),
        "the control"
    );
    assert!(warnings(sent).contains("*over-the-limit"));
    // Without the mask's change the same address is a link.
    assert!(
        open.only_for_this_machine()
            .contains("href=\"https://reader:")
            && !sent.contains("reader:")
    );
}

const BAD: &str = "</p></head><script>document.title='x'</script><img src=x onerror=\"document.title='y'\">&amp; 'q'";

/// Every text of an entry and beside it holds signs that mean something in HTML.
#[test]
fn no_text_becomes_part_of_the_page() {
    let (m, mut s, _) = all_texts();
    let mut all = m.open().to_vec();
    for e in &mut all {
        e.title = BAD.into();
        for text in [
            &mut e.owner,
            &mut e.urgent,
            &mut e.note,
            &mut e.source,
            &mut e.done_when,
            &mut e.evidence,
        ] {
            *text = Some(BAD.into());
        }
        for texts in [&mut e.branch, &mut e.adr, &mut e.tags] {
            *texts = vec![BAD.into()];
        }
    }
    s.names
        .insert(State::Next, "\" onfocus=\"x\"><script>x</script>".into());
    let head = [BAD.to_string()];
    let beside = Beside {
        broken: Some(BAD),
        long_notes: Ok(BTreeMap::from([(1, Ok(BAD.into())), (2, Err(BAD.into()))])),
        texts: Ok((vec![text(BAD, &format!("# {BAD}"))], vec![BAD.into()])),
        links: Links {
            runs: Err(BAD.into()),
            roadmap: shelf(&[BAD]),
            project: Err(BAD.into()),
        },
        repositories: Ok(vec![
            Repository {
                name: BAD.into(),
                main: Ok(Main {
                    says: BAD.into(),
                    run: Some(Run {
                        name: BAD.into(),
                        address: "javascript:alert(1)".into(),
                    }),
                    ..green()
                }),
            },
            Repository {
                name: BAD.into(),
                main: Err(BAD.into()),
            },
        ]),
        ..Beside::new(Mask::OnThisMachine, &head, None, BAD)
    };
    let whole = made(&map(all.clone()), &s, None, &beside);
    let tagged = made(&map(all), &s, Some(BAD), &beside);
    for html in [&whole, &tagged].map(Board::only_for_this_machine) {
        for tag in ["<script>document", "<img", "</p></head>"] {
            assert!(!html.contains(tag), "{tag} got into the page");
        }
        assert_eq!(html.matches("</head>").count(), 1);
        assert_eq!(html.matches("<script").count(), 1, "the page's own");
        assert!(!html.contains("\" onfocus=") && !html.contains("href=\"javascript"));
    }
    // The control: the texts are there, as texts, one for each place.
    let shown = whole
        .only_for_this_machine()
        .matches("&lt;script&gt;document.title=&#39;x&#39;")
        .count();
    assert!(shown > 30, "{shown}");
}

/// The page is opened from the disk and is all there is: no picture, no style or address from elsewhere, and its rule stands before
/// everything that a browser could load.
#[test]
fn the_page_loads_nothing() {
    let html = page(&busy(), &ann(), None);
    let rule = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'";
    let (before, _) = html.split_once(rule).unwrap();
    assert!(
        before.ends_with("<head>\n<meta charset=\"utf-8\">\n"),
        "{before}"
    );
    for sign in ["<img", "<link", "<iframe", "src=", "url(", "@import"] {
        assert!(!html.contains(sign), "{sign}");
    }
    // The links lead to a run or to a part of this page.
    for address in html.split("href=\"").skip(1) {
        assert!(
            address.starts_with('#') || address.starts_with("https://ci.invalid/"),
            "{address}"
        );
    }
}

/// Every jump on the page has a place to go to.
#[test]
fn no_link_of_the_page_leads_into_nothing() {
    let html = page(&busy(), &ann(), None);
    let to: Vec<&str> = html
        .split("href=\"#")
        .skip(1)
        .map(|a| a.split_once('"').unwrap().0)
        .collect();
    assert!(to.len() > 20);
    for id in to {
        assert_eq!(html.matches(&format!("id=\"{id}\"")).count(), 1, "{id}");
    }
}

/// A long title takes six lines of a closed card; the open one shows all of it.
#[test]
fn a_long_title_is_cut_by_the_style_of_a_closed_card_and_whole_in_the_page() {
    let mut e = entry(1, State::Next);
    e.title = "long \"title\" ".repeat(60).trim().into();
    let html = page(&map(vec![e]), &ann(), None);
    let whole = "long &quot;title&quot; ".repeat(60);
    assert!(html.contains(&format!("<span class=\"title\">{}</span>", whole.trim())));
    assert!(
        html.contains(".cut li > details:not([open]) .title {")
            && html.contains("-webkit-line-clamp: 6;")
    );
    // What waits for the person is read whole: an exception at its end must not be missed.
    let begins = |id: &str| part(&html, id).split_once('>').unwrap().0.to_string();
    assert!(begins("next").contains("cut") && !begins("for-you").contains("cut"));
}

/// Whoever refuses a page that is too big can say what makes it big.
#[test]
fn a_board_names_its_largest_parts() {
    let m = map((1..=30).map(|id| entry(id, State::Next)).collect());
    let mut beside = known();
    beside.long_notes = Ok(BTreeMap::from([(7, Ok("x".repeat(9_000)))]));
    let made = made(&m, &ann(), None, &beside);
    let names: Vec<&str> = made.parts.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names[..2], ["next", "entry 7"]);
    assert!(made.parts[0].1 > made.parts[1].1 && made.parts[1].1 > 9_000);
    assert!(made.parts[0].1 < made.only_for_this_machine().len());
}

/// The data behind the cards, without a page.
#[test]
fn a_card_knows_the_entries_around_it() {
    let mut a = entry(1, State::Next);
    a.needs = vec![2, 99];
    let mut b = entry(2, State::Building);
    b.serves = vec![1];
    let m = map(vec![a, b]);
    let notes: LongNotes = Ok(BTreeMap::from([
        (1, Ok("text".into())),
        (2, Err("no right".into())),
    ]));
    let cards = m.cards(&ann(), &Filter::default(), &notes);
    let [work, wanted] = &cards[..] else {
        panic!("{cards:?}")
    };
    assert_eq!((work.place, wanted.place), (Place::Building, Place::Next));
    assert_eq!(wanted.waits_for, [2], "an unknown number holds nobody up");
    let needs: Vec<(u32, bool)> = wanted
        .needs
        .iter()
        .map(|l| (l.id, l.to.is_some()))
        .collect();
    assert_eq!(needs, [(2, true), (99, false)]);
    assert_eq!(wanted.served_by[0].id, 2);
    assert_eq!(
        (wanted.long, work.long),
        (LongNote::Text("text"), LongNote::NotKnown("no right"))
    );
}

/// The colours of one look, by name.
fn colours(style: &str) -> std::collections::BTreeMap<&str, [f64; 3]> {
    let part =
        |hex: &str, at: usize| f64::from(u8::from_str_radix(&hex[at..at + 2], 16).unwrap()) / 255.0;
    style
        .split(['{', ';'])
        .filter_map(|d| d.trim().strip_prefix("--")?.split_once(": #"))
        .map(|(name, hex)| (name, [part(hex, 0), part(hex, 2), part(hex, 4)]))
        .collect()
}

/// WCAG's relative luminance.
fn light(rgb: [f64; 3]) -> f64 {
    let [r, g, b] = rgb.map(|v| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Every text on every ground the style puts it on, in the light and in the dark look: WCAG AA for small text.
#[test]
fn every_text_can_be_read_in_the_light_and_in_the_dark_look() {
    let html = page(&busy(), &ann(), None);
    let style = html
        .split_once("<style>")
        .unwrap()
        .1
        .split_once("</style>")
        .unwrap()
        .0;
    let (first, rest) = style
        .split_once("@media (prefers-color-scheme: dark) {")
        .unwrap();
    let dark = colours(rest.split_once("\n}").unwrap().0);
    let bright = colours(first);
    assert!(
        light(bright["bg"]) > 0.8 && light(dark["bg"]) < 0.05,
        "which look is which"
    );
    for look in [&bright, &dark] {
        for (text, grounds) in [
            ("text", &["bg", "column", "card", "plain"][..]),
            ("soft", &["bg", "column", "card"]),
            ("focus", &["column"]),
            ("on-you", &["you"]),
            ("on-good", &["good"]),
            ("on-bad", &["bad"]),
            // Another page writes its links in it.
            ("focus", &["bg", "card"]),
        ] {
            for ground in grounds {
                let found = contrast(look[text], look[ground]);
                assert!(found >= 4.5, "{text} on {ground}: {found:.2}");
            }
        }
        for ground in ["bg", "column"] {
            assert!(
                contrast(look["focus"], look[ground]) >= 3.0,
                "the focus on {ground}"
            );
        }
    }
    // The control: a pair that is too close is seen.
    assert!(contrast(bright["line"], bright["card"]) < 4.5);
    // No colour stands in the style beside the named ones, so none escapes this test.
    let named = bright.len() + dark.len();
    assert_eq!(style.matches('#').count(), named);
}

/// Every "not known" of a card stands at the end of the page too, each with its reason and once; without any the page says so.
#[test]
fn what_an_entry_leaves_open_is_counted_too() {
    let mut e = with_branch(1, State::Building);
    e.moved = None;
    e.serves = vec![77, 78];
    let mut f = entry(2, State::Next);
    f.needs = vec![77];
    let foot = |made: &Board| {
        let foot = made
            .only_for_this_machine()
            .split_once("<footer>")
            .unwrap()
            .1;
        foot.split_once("</footer>").unwrap().0.to_string()
    };
    let own = made(&map(vec![e, f]), &ann(), None, &known());
    let html = own.only_for_this_machine();
    assert!(card(html, 1).contains("since when is not known</span>"));
    let foot_of = foot(&own);
    for what in [
        "since when 1 is in building (its `moved` is no moment, or missing)",
        "the entry 77 that 1 names (there is none)",
        "the entry 78 that 1 names (there is none)",
        "the entry 77 that 2 names (there is none)",
    ] {
        assert_eq!(foot_of.matches(what).count(), 1, "{what}: {foot_of}");
    }
    assert!(!foot_of.contains("was answered"));
    // Two sources that miss the same thing are one line.
    let twice = Beside {
        texts: Ok((
            vec![],
            vec!["d.md (no right)".into(), "d.md (no right)".into()],
        )),
        ..known()
    };
    assert_eq!(
        foot(&made(&map(vec![]), &ann(), None, &twice))
            .matches("d.md")
            .count(),
        1
    );
}

/// Sees everything, and there is nothing to see.
struct Clear;

impl devkit_roadmap::Sight for Clear {
    fn worktrees(&self) -> Seen<Vec<String>> {
        Ok(vec![])
    }
    fn landing(&self) -> Seen<Option<String>> {
        Ok(None)
    }
    fn holds(&self, _: &str, _: &str) -> Seen<bool> {
        Ok(true)
    }
    fn branches(&self) -> Seen<Vec<devkit_roadmap::Branch>> {
        Ok(vec![])
    }
    fn unmerged(&self, _: &[String]) -> Seen<Vec<String>> {
        Ok(vec![])
    }
    fn lines_with(&self, _: &[String], _: &[String]) -> Seen<Vec<devkit_roadmap::Line>> {
        Ok(vec![])
    }
    fn records(&self, _: &[String]) -> (Vec<Text>, Vec<String>) {
        (vec![text("docs/adr/0012-tides.md", "# Tides")], vec![])
    }
    fn record(&self, _: &str, _: &str) -> Seen<devkit_roadmap::Record> {
        Err("not asked".into())
    }
    fn facts(&self) -> Vec<String> {
        vec!["main 98ecb7f4f8".into()]
    }
}

/// Only a page with every answer says so, and what the caller knows stands in its head.
#[test]
fn a_page_with_every_answer_says_so() {
    let m = map(vec![entry(1, State::Next)]);
    let made = board(&m, &ann(), &Clear, &now(), &Filter::default(), &known());
    let html = made.only_for_this_machine();
    assert!(html.contains("<footer>Every source that this page reads was answered.</footer>"));
    assert!(!html.contains("not known here"));
    let head = html.split_once("<div class=\"facts\">").unwrap().1;
    assert!(
        head.split_once("</div>")
            .unwrap()
            .0
            .contains("; main 98ecb7f4f8;"),
        "{head}"
    );
    assert!(
        part(html, "texts")
            .contains("<p>Tides<span class=\"foot\">docs/adr/0012-tides.md (not on the server)")
    );
}

/// The long note of what is behind us is a link to its file; the one of open work stands on the page.
#[test]
fn the_long_note_of_a_finished_entry_is_a_link() {
    let m = map(vec![
        entry(1, State::Next),
        entry(2, State::Done),
        entry(3, State::Dropped),
        entry(4, State::Parked),
    ]);
    let notes: Vec<(u32, Seen<String>)> =
        (1..=4).map(|id| (id, Ok(format!("long {id}")))).collect();
    let beside = Beside {
        long_notes: Ok(notes.into_iter().collect()),
        links: Links {
            roadmap: shelf(&["notes/1.md", "notes/2.md"]),
            ..known().links
        },
        ..known()
    };
    let one = made(&m, &ann(), None, &beside);
    let of = |id| field(card(one.only_for_this_machine(), id), "Long note").to_string();
    assert_eq!(of(1), "<div class=\"long\">long 1</div>");
    assert_eq!(of(4), "<div class=\"long\">long 4</div>");
    let git = "https://git.invalid/at/98ecb7f4f8";
    assert_eq!(
        of(2),
        format!("<a href=\"{git}/notes/2.md\">notes/2.md</a>")
    );
    assert_eq!(of(3), "notes/3.md (not on the server)");
}

/// What ended long ago is one line with its number, its title, how and when it ended and where the rest stands. What is open is never one,
/// however old it is, and the last 60 days are cards.
#[test]
fn what_ended_long_ago_is_one_line() {
    let ended = |id: u32, state: State, day: Option<&str>| {
        let mut e = entry(id, state);
        e.added = "2025-10-01".parse().unwrap();
        e.moved = day.map(|d| format!("{d}T12:00:00+08:00").parse().unwrap());
        e.note = Some("the tide".into());
        e.tags = vec!["docs".into()];
        e
    };
    // The page is made on 2 March 2026, 12:00: 60 days before is 1 January.
    let m = map(vec![
        ended(1, State::Done, Some("2026-01-02")),
        ended(2, State::Done, Some("2026-01-01")),
        ended(3, State::Dropped, Some("2025-12-01")),
        ended(4, State::Done, None),
        ended(5, State::Next, Some("2025-10-01")),
        ended(6, State::Parked, Some("2025-10-01")),
    ]);
    let notes = [2, 5].map(|id| (id, Ok("a long story".to_string())));
    let beside = Beside {
        long_notes: Ok(BTreeMap::from(notes)),
        links: Links {
            roadmap: shelf(&["roadmap-done.toml"]),
            ..known().links
        },
        ..known()
    };
    let one = made(&m, &ann(), None, &beside);
    let html = one.only_for_this_machine();
    for id in [1, 5, 6] {
        assert_eq!(field(card(html, id), "Note"), "the tide", "{id}");
    }
    assert!(field(card(html, 5), "Long note").contains("a long story"));
    let file =
        "<a href=\"https://git.invalid/at/98ecb7f4f8/roadmap-done.toml\">roadmap-done.toml</a>";
    let line = |id: u32, how: &str, more: &str| {
        format!(
            "<p><span class=\"title\">entry {id}</span><span class=\"mark topic\">docs</span>\
             <span class=\"foot\">{id} \u{b7} {how} \u{b7} {file}{more}</span></p>"
        )
    };
    assert_eq!(
        card(html, 2),
        line(
            2,
            "done 2026-01-01 12:00",
            ", notes/2.md (not on the server)"
        )
    );
    assert_eq!(card(html, 3), line(3, "dropped 2025-12-01 12:00", ""));
    assert_eq!(card(html, 4), line(4, "done 2025-10-01", ""));
    assert!(!html.contains("one line each"), "that is how it always is");
}

/// A page over its limit gives fewer days of finished entries as cards, by halves, and says so. Open entries lose nothing, and every entry
/// stays.
#[test]
fn a_page_over_its_limit_shows_fewer_days_of_finished_entries() {
    let mut all = vec![entry(1, State::Next), decision(2)];
    // One for each of the last 60 days.
    for id in 3..=62 {
        let mut e = entry(id, State::Done);
        let at = jiff::Timestamp::from_second(
            i64::try_from(MONDAY).unwrap() - i64::from(id - 3) * 86_400,
        )
        .unwrap();
        e.moved = Some(at.to_string().parse().unwrap());
        e.note = Some("tide ".repeat(100));
        all.push(e);
    }
    let m = map(all);
    let mask = |text: &str| text.to_string();
    let of = |most: usize| {
        let beside = Beside {
            mask: Mask::With(&mask),
            most,
            long_notes: Ok(BTreeMap::from([(1, Ok("x".repeat(9_000)))])),
            ..known()
        };
        made(&m, &ann(), None, &beside)
    };
    let sent = |board: &Board| board.to_send().unwrap().to_string();
    let cards = |html: &str| {
        ids(part(html, "finished"))
            .iter()
            .filter(|id| card(html, **id).contains("<details>"))
            .count()
    };
    let whole = sent(&of(8_000_000));
    assert_eq!(cards(&whole), 60);
    let mut size = whole.len();
    // The page holds the line that it is large; with room for that too it stays as it is.
    assert_eq!(cards(&sent(&of(size + 600))), 60);
    for days in [30, 15, 7, 0] {
        let html = sent(&of(size - 1));
        assert_eq!(cards(&html), days);
        let says = match days {
            0 => "All finished entries are one line each, because the page would be too large."
                .to_string(),
            days => format!(
                "Finished entries older than {days} days are one line each, because the page would be too large."
            ),
        };
        assert!(
            html.contains(&format!("<div class=\"facts\">{says}</div>")),
            "{days}"
        );
        let mut every = ids(&html);
        every.sort_unstable();
        assert_eq!(every, (1..=62).collect::<Vec<u32>>());
        assert!(
            html.contains(&"x".repeat(9_000)) && field(card(&html, 2), "Hours") == "not estimated"
        );
        assert!(html.len() < size);
        size = html.len();
    }
    // Nothing more goes: the page is there to look at, and is not sent. The way out is a smaller part of the roadmap.
    let none = of(size - 1);
    assert_eq!(none.only_for_this_machine().len(), size);
    let refused = none.to_send().unwrap_err();
    assert!(
        refused.why.contains(&format!("{size} bytes"))
            && refused.why.contains(&format!("may have {}", size - 1)),
        "{refused}"
    );
    assert!(
        refused.next.contains("boards of one tag each")
            && refused.next.contains("The largest parts are next ("),
        "{refused}"
    );
}

/// The file of the script, as it is in the page.
fn script(html: &str) -> (&str, &str) {
    let (before, rest) = html.split_once("<script>").unwrap();
    let allowed = before.split_once("script-src 'sha256-").unwrap().1;
    (
        rest.split_once("</script>").unwrap().0,
        allowed.split_once('\'').unwrap().0,
    )
}

/// The browser runs the script only when its text has the hash in the head, and then it is the only one.
#[test]
fn the_one_script_has_the_hash_that_the_page_allows() {
    use base64::Engine;
    use sha2::Digest;
    let html = page(&busy(), &ann(), None);
    let (text, allowed) = script(&html);
    let real = sha2::Sha256::digest(text.as_bytes());
    let real = base64::engine::general_purpose::STANDARD.encode(real);
    assert_eq!(
        allowed, real,
        "src/board.js was changed: try search, topics and jumps by hand in a browser, for no test does that; then write this into board.rs"
    );
    assert_eq!(
        (
            html.matches("<script").count(),
            html.matches("script-src").count()
        ),
        (1, 1)
    );
}

/// The script loads nothing and writes no markup, and it can't end its own element.
#[test]
fn the_script_loads_nothing_and_writes_no_markup() {
    let html = page(&busy(), &ann(), None);
    let (text, _) = script(&html);
    for word in [
        "innerHTML",
        "outerHTML",
        "insertAdjacent",
        "document.write",
        "eval",
        "Function",
        "import",
        "fetch",
        "XMLHttp",
        "WebSocket",
        "http",
        "postMessage",
        "storage",
        "cookie",
        "<!--",
        "</",
    ] {
        assert!(!text.contains(word), "{word}");
    }
    assert!(text.is_ascii(), "it means the same in every encoding");
}

/// Without the script nothing is missing: every card, every jump and every number is in the page, nothing is hidden, and no part of the
/// page waits for the script.
#[test]
fn the_page_is_complete_without_its_script() {
    let html = page(&busy(), &ann(), None);
    let (text, _) = script(&html);
    let without = html.replace(text, "");
    let body = without.split_once("<body>").unwrap().1;
    for id in busy().all().map(|e| e.id) {
        assert!(card(body, id).contains(&format!("entry {id}")));
    }
    for sign in [" hidden", "<input", "<button", "<noscript", "onclick"] {
        assert!(!body.contains(sign), "{sign}");
    }
    // What the script looks for is there.
    for part in ["<main>", "<p class=\"jump\">", "<ol tabindex=\"0\">"] {
        assert!(body.contains(part), "{part}");
    }
}

/// How long landed work took: this week beside the one before, and each item with its steps. A week without a landing says that nothing
/// landed; a time that nobody can know is said to be not known, and never 0.
#[test]
fn the_times_of_what_landed_stand_on_the_page() {
    let landed = |id: u32, began: Option<&str>, at: &str| {
        let mut e = with_branch(id, State::Done);
        e.started = began.map(|b| b.parse().unwrap());
        e.moved = Some(at.parse().unwrap());
        e.evidence = Some(format!("work/{id} landed as 98ecb7f4f{id}, run 4120"));
        e
    };
    let secs = |hours: i64| i64::try_from(MONDAY).unwrap() + hours * 3600;
    let change = |hours: i64, subject: &str| Change {
        at: secs(hours),
        subject: format!("chore(roadmap): {subject}"),
    };
    // The page is made on 2 March, 12:00.
    let m = map(vec![
        landed(
            1,
            Some("2026-03-01T09:00:00+08:00"),
            "2026-03-02T09:00:00+08:00",
        ),
        landed(2, None, "2026-03-02T10:00:00+08:00"),
        entry(3, State::Next),
        // In the week before, and before that one.
        landed(4, None, "2026-02-20T10:00:00+08:00"),
        landed(5, None, "2026-02-16T10:00:00+08:00"),
        // Its landing left no moment.
        Entry {
            moved: None,
            ..landed(6, None, "2026-02-20T10:00:00+08:00")
        },
    ]);
    let mut beside = known();
    beside.changes = Ok(vec![
        change(-24 * 14, "add x"),
        change(-20, "hand back 1"),
        change(-18, "back 1"),
        change(-17, "hand back 1"),
        change(-12, "cleared 1"),
    ]);
    beside.merges = Ok(vec![Merge {
        branch: "work/1".into(),
        commit: "98ecb7f4f1".into(),
        conflicts: Ok(vec!["a.rs".into(), "b.rs".into()]),
    }]);
    let one = made(&m, &ann(), None, &beside);
    let html = one.only_for_this_machine();
    let list = part(html, "times");
    let row = |name: &str| {
        let row = list
            .split_once(&format!("<tr><th>{name}</th>"))
            .unwrap_or_else(|| panic!("{name}: {list}"))
            .1;
        row.split_once("</tr>")
            .unwrap()
            .0
            .replace("<td>", "")
            .replace("</td>", "|")
    };
    for (name, says) in [
        ("Landed", "2|1|"),
        (
            "From start to main",
            "1 d (known of 1)|<b>not known</b> of any|",
        ),
        ("Building", "4 h (known of 1)|<b>not known</b> of any|"),
        (
            "Review, with the wait for it",
            "7 h (known of 1)|<b>not known</b> of any|",
        ),
        ("Repairs", "1 h (known of 1)|<b>not known</b> of any|"),
        ("Landing", "12 h (known of 1)|<b>not known</b> of any|"),
        ("Rounds of review", "2 in 1 item|<b>not known</b> of any|"),
    ] {
        assert_eq!(row(name), says, "{name}");
    }
    let items: Vec<&str> = list.split("<li><details>").skip(1).collect();
    assert_eq!(items.len(), 4);
    assert!(items[0].contains("2 entry 2") && items[0].contains("2026-03-02 10:00 \u{b7} how long it took is <b>not known</b>, because: nobody wrote down when it began"));
    assert_eq!(
        field(items[0], "Steps"),
        "<b>not known</b>, because: nobody wrote down when it began"
    );
    assert_eq!(
        field(items[0], "Files with conflicts"),
        "<b>not known</b>, because: its merge is not among those that were read"
    );
    assert!(items[1].contains("2026-03-02 09:00 \u{b7} 1 d from start to main"));
    for (name, says) in [
        ("Entry", "<a href=\"#e1\">1</a>"),
        ("Building", "4 h"),
        ("Repairs", "1 h"),
        ("Rounds of review", "2"),
        ("Files with conflicts", "2"),
    ] {
        assert_eq!(field(items[1], name), says, "{name}");
    }
    let foot = html.split_once("<footer>").unwrap().1;
    assert!(
        foot.contains(
            "of 2, 4, 5: how long the steps of its work took (nobody wrote down when it began)"
        ),
        "{foot}"
    );

    assert!(
        foot.contains("of 6: when it landed (its `moved` is no moment, or missing)"),
        "{foot}"
    );

    // Work without repairs. It is known of one of two, and says so.
    beside.changes = Ok(vec![
        change(-24 * 14, "add x"),
        change(-20, "hand back 1"),
        change(-12, "cleared 1"),
    ]);
    let calm = made(&m, &ann(), None, &beside);
    let list = part(calm.only_for_this_machine(), "times");
    assert!(
        list.contains("<tr><th>Repairs</th><td>under a minute, or none (known of 1)</td>"),
        "{list}"
    );
    let item = list.split("<li><details>").nth(2).unwrap();
    assert_eq!(field(item, "Repairs"), "none");

    // Nobody read the commits: the count stays known, the steps are not.
    beside.changes = Err("no history".into());
    let blind = made(&m, &ann(), None, &beside);
    let html = blind.only_for_this_machine();
    let list = part(html, "times");
    assert!(
        list.contains("<tr><th>Building</th><td><b>not known</b> of any</td></tr>"),
        "{list}"
    );
    assert!(html.contains("of 1: how long the steps of its work took (no history)"));
    assert!(html.contains("since when landings and steps are written down (no history)"));
    // The commands began to write it down within the week before. What stands there is a part of that week, so nothing is compared with it.
    let head = |hours: i64| {
        let beside = Beside {
            changes: Ok(vec![change(hours, "add x")]),
            ..known()
        };
        let one = made(&m, &ann(), None, &beside);
        let list = part(one.only_for_this_machine(), "times");
        let row = |from: &str| {
            let row = list.split_once(from).unwrap().1;
            row.split_once("</tr>").unwrap().0.to_string()
        };
        (
            row("<table><tr><td></td>"),
            row("<th>Landed</th>"),
            list.contains(
                "The 7 days before are not compared: only a part of them is written down.",
            ),
        )
    };
    let both = "<th>last 7 days</th><th>7 days before</th>".to_string();
    // The page is made three hours after MONDAY.
    assert_eq!(
        head(3 - 24 * 14),
        (both, "<td>2</td><td>1</td>".into(), false)
    );
    assert_eq!(
        head(4 - 24 * 14),
        ("<th>last 7 days</th>".into(), "<td>2</td>".into(), true)
    );
    assert_eq!(
        head(3 - 24 * 7),
        ("<th>last 7 days</th>".into(), "<td>2</td>".into(), true)
    );
    assert_eq!(
        head(4 - 24 * 7),
        (
            "<th>since 2026-02-23 13:00</th>".into(),
            "<td>2</td>".into(),
            true
        )
    );
    // What landed before the first of it is written down stands in the list, and not under "since".
    assert_eq!(
        head(1),
        (
            "<th>since 2026-03-02 10:00</th>".into(),
            "<td>1</td>".into(),
            true
        )
    );
    // And a roadmap in which nothing landed.
    let none = made(&map(vec![]), &ann(), None, &known());
    let list = part(none.only_for_this_machine(), "times");
    assert_eq!(list.matches("nothing landed").count(), 14);
    let table = list
        .split_once("<table>")
        .unwrap()
        .1
        .split_once("</table>")
        .unwrap()
        .0;
    assert!(
        !table.contains('0'),
        "no time and no number of nothing: {table}"
    );
}

/// Many entries with the same gap are one line at the end that names the first of them and how many more there are.
#[test]
fn many_items_with_the_same_gap_are_one_line() {
    let landed = |id: u32| {
        let mut e = with_branch(id, State::Done);
        e.evidence = Some(format!("work/{id} landed as 98ecb7f4f8"));
        e
    };
    let beside = Beside {
        merges: Err("no merges".into()),
        ..known()
    };
    let one = made(&map((1..=23).map(landed).collect()), &ann(), None, &beside);
    let foot = one
        .only_for_this_machine()
        .split_once("<footer>")
        .unwrap()
        .1;
    assert!(
        foot.contains("5, 4 and 3 more: whether its merge had conflicts (no merges)"),
        "{foot}"
    );
}

/// From three quarters of its limit on the page says how large it is, what takes the room and what helps. The refusal surprises nobody then.
#[test]
fn a_page_near_its_limit_says_what_helps() {
    let mut all = vec![entry(1, State::Next), entry(2, State::Inbox)];
    all[0].note = Some("tide ".repeat(2_000));
    let m = map(all);
    let of = |most: usize| {
        let beside = Beside { most, ..known() };
        made(&m, &ann(), None, &beside)
            .only_for_this_machine()
            .to_string()
    };
    let plain = of(8_000_000);
    let says = "<p><span class=\"mark\">large page</span> ";
    assert!(!plain.contains(says));
    // Three quarters of a limit are 1.5 times its half.
    let limit = plain.len() * 4 / 3;
    assert_eq!(of(limit + 4), plain);
    let near = of(limit - 4);
    let line = near
        .split_once(says)
        .unwrap()
        .1
        .split_once("</p>")
        .unwrap()
        .0;
    let size = format!(
        "It has {} KB and may have {} KB. The largest parts are next (",
        plain.len() / 1_000,
        (limit - 4) / 1_000
    );
    assert!(line.starts_with(&size), "{line}");
    assert!(line.ends_with("Over the limit, finished entries become one line sooner; when that is not enough, the page is not sent. What helps: shorten long notes, and close open entries, for a finished one shows its long note only as a link."), "{line}");
    assert!(near.find(says) < near.find("<main"));
}
