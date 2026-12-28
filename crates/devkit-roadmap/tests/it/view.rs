//! The page and every warning, each with its control: the same case without the fault says nothing.

use crate::common::{MONDAY, at, decision, entry, map, now, with_branch};
use devkit_roadmap::{
    Blind, Clearance, Filter, Overview, Roadmap, Seen, Settings, Sight, State, overview, show,
    warnings,
};

/// A machine as a test wants it.
struct Eyes {
    worktrees: Seen<Vec<String>>,
    landing: Seen<Option<String>>,
    holds: Seen<bool>,
}

impl Sight for Eyes {
    fn worktrees(&self) -> Seen<Vec<String>> {
        self.worktrees.clone()
    }
    fn landing(&self) -> Seen<Option<String>> {
        self.landing.clone()
    }
    fn holds(&self, _: &str, _: &str) -> Seen<bool> {
        self.holds.clone()
    }
    fn branches(&self) -> Seen<Vec<devkit_roadmap::Branch>> {
        Ok(vec![])
    }
    fn lines_with(&self, _: &[String], _: &[String]) -> Seen<Vec<devkit_roadmap::Line>> {
        Ok(vec![])
    }
    fn records(&self, _: &[String]) -> (Vec<devkit_roadmap::Text>, Vec<String>) {
        (vec![], vec![])
    }
}

fn well() -> Eyes {
    Eyes {
        worktrees: Ok(vec!["work/1".into()]),
        landing: Ok(None),
        holds: Ok(true),
    }
}

fn found(m: &Roadmap, eyes: &Eyes) -> Vec<(&'static str, String)> {
    let (found, _) = warnings(m, &Settings::default(), eyes, &now());
    found.into_iter().map(|w| (w.rule, w.text)).collect()
}

/// What cannot start yet waits for something else, not for the person.
#[test]
fn what_is_blocked_does_not_wait_for_you() {
    let mut settings = Settings::default();
    settings.me = Some("ann".into());
    let mut mine = entry(1, State::Next);
    mine.owner = Some("ann".into());
    mine.needs = vec![3];
    let mut question = entry(2, State::Next);
    question.kind = devkit_roadmap::Kind::Question;
    question.needs = vec![3];
    let page =
        |m: &Roadmap| overview(m, &settings, &well(), &now(), &Filter::default(), &[], None).text;
    let blocked = page(&map(vec![
        mine.clone(),
        question.clone(),
        entry(3, State::Next),
    ]));
    assert!(
        blocked.contains("FOR YOU (0)") && blocked.contains("2 more wait for other entries first"),
        "{blocked}"
    );
    let free = page(&Roadmap::new(
        vec![mine, question],
        vec![entry(3, State::Done)],
    ));
    assert!(
        free.contains("FOR YOU (2)") && !free.contains("wait for other entries"),
        "{free}"
    );
}

fn cleared() -> Roadmap {
    let mut m = map(vec![with_branch(1, State::Review)]);
    let what = Clearance {
        head: "98ecb7f4f8".into(),
        review: "review.md".into(),
    };
    m.cleared(1, what, &now()).unwrap();
    m
}

#[test]
fn cleared_work_that_lies_still_is_named_at_once_with_the_command() {
    let m = cleared();
    let said = found(&m, &well());
    assert_eq!(
        said,
        [(
            "cleared",
            "1 is cleared and no landing runs: land work/1".to_string()
        )]
    );
    let runs = Eyes {
        landing: Ok(Some("work/1".into())),
        ..well()
    };
    assert!(found(&m, &runs).is_empty(), "the control: a landing runs");
}

#[test]
fn a_landed_branch_is_out_of_the_warning_and_the_other_one_asks_for_its_review() {
    let mut e = with_branch(1, State::Review);
    e.branch.push("work/1b".into());
    let mut m = map(vec![e]);
    let what = Clearance {
        head: "98ecb7f4f8".into(),
        review: "review.md".into(),
    };
    m.cleared(1, what, &now()).unwrap();
    assert!(
        found(&m, &well())[0].1.contains("land work/1"),
        "the control"
    );
    let landed = devkit_roadmap::Landing {
        branch: "work/1".into(),
        commit: "abc1234".into(),
        run: None,
        at: i64::try_from(MONDAY).unwrap(),
    };
    m.landed(&[landed], &now());
    assert!(found(&m, &well()).is_empty(), "{:?}", found(&m, &well()));
}

/// Work that others serve is a heading only while one of them is open. When the last is finished it comes back, whatever its kind.
#[test]
fn a_heading_comes_back_when_its_work_is_finished() {
    for kind in [devkit_roadmap::Kind::Work, devkit_roadmap::Kind::Decision] {
        let mut head = decision(1);
        head.kind = kind;
        let mut part = entry(2, State::Next);
        part.serves = vec![1];
        let mut m = map(vec![head, part]);
        let text = page(&m, &Settings::default(), &Filter::default()).text;
        assert!(
            !text.contains("entry 1") && text.contains("LEFT          1 open"),
            "{text}"
        );
        m.done(2, "run 1", &now()).unwrap();
        m.settle(&Settings::default().limits, &now());
        let text = page(&m, &Settings::default(), &Filter::default()).text;
        assert!(
            text.contains("TO CLOSE (1)  1 entry 1  `roadmap done 1 --evidence <proof>`")
                && text.contains("FOR YOU (0)")
                && text.contains("LEFT          1 open, 0 with hours (0 h)"),
            "{kind:?}: {text}"
        );
    }
}

#[test]
fn a_push_after_the_review_asks_for_another_review_whether_a_landing_runs_or_not() {
    let m = cleared();
    for landing in [None, Some("work/1".to_string())] {
        let moved = Eyes {
            holds: Ok(false),
            landing: Ok(landing),
            ..well()
        };
        let said = found(&m, &moved);
        assert!(
            said.len() == 1
                && said[0]
                    .1
                    .contains("older commit (98ecb7f4f8): review again, then `roadmap cleared 1 "),
            "{said:?}"
        );
    }
}

#[test]
fn building_without_a_worktree_is_named_unless_it_is_ready_for_review() {
    let gone = Eyes {
        worktrees: Ok(vec!["work/9".into()]),
        ..well()
    };
    let mut m = map(vec![
        with_branch(1, State::Building),
        with_branch(2, State::Review),
    ]);
    let said = found(&m, &gone);
    assert!(
        said.len() == 1
            && said[0].0 == "worktree"
            && said[0].1.contains("work/1")
            && said[0].1.contains("`roadmap edit 1 --state next`"),
        "{said:?}"
    );
    assert!(
        found(&m, &well()).is_empty(),
        "the control: the worktree is there"
    );
    m.hand_back(1, &Settings::default().limits, &now()).unwrap();
    assert!(found(&m, &gone).is_empty(), "handed back, so it needs none");
}

#[test]
fn over_the_limit_is_named_for_both_places_and_the_urgent_one_is_not_counted() {
    for state in [State::Building, State::Review] {
        let mut m = map(vec![with_branch(1, state)]);
        let eyes = Eyes {
            worktrees: Ok(vec!["work/1".into(), "work/2".into()]),
            ..well()
        };
        assert!(found(&m, &eyes).is_empty(), "the control: at the limit");
        let mut second = with_branch(2, state);
        m = map(vec![with_branch(1, state), second.clone()]);
        let said = found(&m, &eyes);
        assert!(
            said.len() == 1 && said[0].0 == "limit" && said[0].1.contains("2 of 1"),
            "{said:?}"
        );
        second.urgent = Some("main is red".into());
        assert!(found(&map(vec![with_branch(1, state), second]), &eyes).is_empty());
    }
}

/// A return from review can bring a second urgent one into building. Nothing refuses it, so a warning says it.
#[test]
fn two_urgent_entries_in_building_are_named() {
    let urgent = |id, state| {
        let mut e = with_branch(id, state);
        e.urgent = Some("main is red".into());
        e
    };
    let eyes = Eyes {
        worktrees: Ok(vec!["work/1".into(), "work/2".into()]),
        ..well()
    };
    let with = |second| found(&map(vec![urgent(1, State::Building), second]), &eyes);
    assert!(with(urgent(2, State::Review)).is_empty(), "the control");
    let said = with(urgent(2, State::Building));
    assert!(
        said.len() == 1 && said[0].0 == "limit" && said[0].1.contains("2 urgent entries"),
        "{said:?}"
    );
}

#[test]
fn what_nobody_answers_is_not_measured_and_never_well() {
    let mut m = cleared();
    let (said, unread) = warnings(&m, &Settings::default(), &Blind, &now());
    assert!(said.is_empty(), "{said:?}");
    assert!(
        unread.iter().any(|u| u.contains("landing")) && unread.iter().any(|u| u.contains("work/1")),
        "{unread:?}"
    );
    m = map(vec![with_branch(1, State::Building)]);
    assert!(warnings(&m, &Settings::default(), &Blind, &now()).1[0].contains("worktrees"));
    // The commit cannot be compared, but that nothing lands can be seen: work that lies still is named all the same.
    let half = Eyes {
        holds: Err("no such commit".into()),
        ..well()
    };
    let (said, unread) = warnings(&cleared(), &Settings::default(), &half, &now());
    assert!(said.len() == 1 && unread.len() == 1, "{said:?} {unread:?}");
}

fn page(m: &Roadmap, settings: &Settings, filter: &Filter) -> Overview {
    let head = ["2 changes are not on the server".to_string()];
    overview(
        m,
        settings,
        &well(),
        &at(MONDAY + 3 * 3600),
        filter,
        &head,
        None,
    )
}

fn busy() -> (Roadmap, Settings) {
    let mut waiting = entry(4, State::Next);
    waiting.needs = vec![1];
    waiting.hours = Some(5.0);
    waiting.tags = vec!["docs".into()];
    let mut dated = entry(5, State::Inbox);
    dated.due = Some("2026-03-01".parse().unwrap());
    let mut far = entry(6, State::Inbox);
    far.due = Some("2026-06-01".parse().unwrap());
    let mut mine = entry(7, State::Next);
    mine.owner = Some("maintainer".into());
    let mut part = entry(8, State::Done);
    part.serves = vec![10];
    part.moved = Some(now().at);
    let mut record = decision(9);
    record.adr = vec!["docs/0004".into()];
    let all = vec![
        with_branch(1, State::Building),
        waiting,
        dated,
        far,
        mine,
        part,
        record,
        decision(10),
    ];
    let settings =
        "format = 1\nme = \"maintainer\"\ntags = [\"docs\"]\nnames = { building = \"doing\" }\n";
    (
        map(all),
        Settings::parse("settings.toml", settings).unwrap(),
    )
}

#[test]
fn the_page_answers_what_runs_waits_comes_next_and_is_left() {
    let (m, settings) = busy();
    let o = page(&m, &settings, &Filter::default());
    let want = "\
2026-03-02 12:00; 2 changes are not on the server
RUNS NOW      doing 1 of 1, review 0 of 1, landing 0
              doing        1  entry 1  [work/1]  3 h
FOR YOU (1)   7 entry 7
TO CLOSE (1)  10 entry 10  `roadmap done 10 --evidence <proof>`
NEXT          4 entry 4  (after 1)
              7 entry 7
              9 entry 9
DATES         2026-03-01 OVERDUE  5 entry 5
TODAY         finished 1, added 8
LEFT          7 open, 1 with hours (5 h); no hours for the others
ASIDE         inbox 2, parked 0: `roadmap edit <number> --state next` takes one in
WARNINGS (1)  date      5 was due 2026-03-01: finish it, or `roadmap edit 5 --due <day>`";
    assert_eq!(o.text, want);
    assert_eq!(
        o.json["building"],
        serde_json::json!({"used": 1, "limit": 1})
    );
    assert_eq!(o.json["open"].as_array().unwrap().len(), 7);
    assert_eq!(o.json["open"][2]["due"], "2026-03-01");
    assert_eq!(
        (o.json["judge"][0].as_u64(), o.json["finished"].as_u64()),
        (Some(10), Some(1))
    );
}

#[test]
fn a_tag_and_the_records_narrow_the_page() {
    let (m, settings) = busy();
    let docs = Filter {
        tag: Some("docs".into()),
        adrs: false,
    };
    let o = page(&m, &settings, &docs);
    assert!(
        o.text.contains("LEFT          1 open") && !o.text.contains("entry 7"),
        "{}",
        o.text
    );
    assert!(
        o.text.contains("doing 1 of 1"),
        "a limit counts everything: {}",
        o.text
    );
    let adrs = Filter {
        tag: None,
        adrs: true,
    };
    let o = page(&m, &settings, &adrs);
    assert!(
        o.text
            .contains("RECORDS (1)   docs/0004  next      9 entry 9"),
        "{}",
        o.text
    );
    assert_eq!(o.json["open"].as_array().unwrap().len(), 1);
}

#[test]
fn over_ten_warnings_the_oldest_ten_are_shown_and_the_rest_is_a_count() {
    let landing: Vec<_> = (1..=12)
        .map(|id| {
            let mut e = with_branch(id, State::Landing);
            e.moved = Some(at(MONDAY - u64::from(id)).at);
            e.cleared = Some(devkit_roadmap::Cleared {
                head: "98ecb7f4f8".into(),
                review: "review.md".into(),
                at: now().at,
            });
            e
        })
        .collect();
    let o = page(&map(landing), &Settings::default(), &Filter::default());
    assert_eq!(o.warnings.len(), 12);
    let shown: Vec<&str> = o
        .text
        .split("WARNINGS (12)")
        .nth(1)
        .unwrap()
        .lines()
        .collect();
    assert_eq!(shown.len(), 11);
    assert!(
        shown[0].contains(" 12 is cleared") && shown[10].contains("and 2 more"),
        "{shown:?}"
    );
}

/// A long list shows only its first lines, so the person's own entries stand before the ones that wait for anybody.
#[test]
fn a_persons_own_entries_come_first_and_are_not_behind_the_count() {
    let mut all = Vec::new();
    for id in 1..=9 {
        let mut question = entry(id, State::Next);
        question.kind = devkit_roadmap::Kind::Question;
        all.push(question);
    }
    let mut mine = entry(10, State::Next);
    mine.owner = Some("ann".into());
    all.push(mine);
    let mut settings = Settings::default();
    settings.me = Some("ann".into());
    let text = page(&map(all), &settings, &Filter::default()).text;
    assert!(
        text.contains("FOR YOU (10)  10 entry 10\n              question 1:"),
        "{text}"
    );
    assert!(text.contains("and 5 more"), "{text}");
}

#[test]
fn a_broken_file_is_the_first_warning_of_the_page() {
    let o = overview(
        &map(vec![]),
        &Settings::default(),
        &well(),
        &now(),
        &Filter::default(),
        &[],
        Some("roadmap.toml:4: x. Correct it."),
    );
    assert_eq!((o.warnings.len(), o.warnings[0].rule), (1, "file"));
    assert!(
        o.text.contains("WARNINGS (1)  file      roadmap.toml:4")
            && o.text.contains("last committed"),
        "{}",
        o.text
    );
}

#[test]
fn one_entry_shows_its_fields_its_work_and_its_long_text() {
    let (m, settings) = busy();
    let text = show(
        &m,
        &settings,
        &at(MONDAY + 7200),
        m.get(1).unwrap(),
        Some("the whole story\n"),
    );
    assert!(
        text.starts_with("1 entry 1\n  state      doing (building), for 2 h\n"),
        "{text}"
    );
    assert!(
        text.contains("branch     [\"work/1\"]") && text.ends_with("\nthe whole story"),
        "{text}"
    );
    let text = show(&m, &settings, &now(), m.get(10).unwrap(), None);
    assert!(text.contains("1 of 1 finished:\n    8 done"), "{text}");
    let text = show(&m, &settings, &now(), m.get(4).unwrap(), None);
    assert!(text.contains("linked:\n    1 doing"), "{text}");
}
