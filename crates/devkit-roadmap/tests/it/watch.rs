//! The warnings that look around: branches, end dates, ages and decision records. Each has its control, the same case without the fault,
//! and the start from zero.

use crate::common::{MONDAY, at, decision, entry, map, now, with_branch};
use devkit_roadmap::{
    Blind, Branch, Days, Entry, Filter, Limits, Line, Record, Roadmap, Seen, Settings, Sight,
    State, Text, overview, warnings,
};
use std::cell::RefCell;

const DAY: u64 = 86_400;

/// What a project holds.
#[derive(Default)]
struct Eyes {
    branches: Vec<(&'static str, u64)>,
    /// Branches whose content is on the main branch under other commits.
    merged: Vec<&'static str>,
    lines: Vec<(&'static str, usize, &'static str)>,
    records: Vec<(&'static str, &'static str)>,
    /// What was asked of `unmerged`.
    compared: RefCell<Vec<Vec<String>>>,
}

impl Sight for Eyes {
    fn worktrees(&self) -> Seen<Vec<String>> {
        Ok(self.branches.iter().map(|(b, _)| (*b).into()).collect())
    }
    fn landing(&self) -> Seen<Option<String>> {
        Ok(None)
    }
    fn holds(&self, _: &str, _: &str) -> Seen<bool> {
        Ok(true)
    }
    fn branches(&self) -> Seen<Vec<Branch>> {
        let of = |(name, last): &(&str, u64)| Branch {
            name: (*name).into(),
            last: i64::try_from(*last).unwrap(),
            pushed: !name.starts_with("here/"),
        };
        Ok(self.branches.iter().map(of).collect())
    }
    fn unmerged(&self, names: &[String]) -> Seen<Vec<String>> {
        self.compared.borrow_mut().push(names.to_vec());
        let open = |n: &&String| !self.merged.contains(&n.as_str());
        Ok(names.iter().filter(open).cloned().collect())
    }
    fn lines_with(&self, words: &[String], not_in: &[String]) -> Seen<Vec<Line>> {
        let has = |t: &str| words.iter().any(|w| t.to_lowercase().contains(w.as_str()));
        let left_out = |f: &str| not_in.iter().any(|n| n == f);
        Ok(self
            .lines
            .iter()
            .filter(|(f, _, t)| has(t) && !left_out(f))
            .map(|(f, line, t)| line_of(f, *line, t))
            .collect())
    }
    fn records(&self, folders: &[String]) -> (Vec<Text>, Vec<String>) {
        let below = |f: &str| folders.iter().any(|d| f.starts_with(d.as_str()));
        let of = |(file, text): &(&str, &str)| Text {
            file: (*file).into(),
            text: format!("# A title\n\nThe status of things.\n{text}\n\n- Status: accepted\n"),
        };
        let texts = self.records.iter().filter(|(f, _)| below(f));
        (texts.map(of).collect(), vec![])
    }
    fn record(&self, folder: &str, key: &str) -> Seen<Record> {
        Blind.record(folder, key)
    }
}

fn line_of(file: &str, line: usize, text: &str) -> Line {
    Line {
        file: file.into(),
        line,
        text: text.into(),
    }
}

/// The warnings of `rule` for a look on Monday, `days` after it.
fn said(m: &Roadmap, settings: &Settings, eyes: &Eyes, days: u64) -> Vec<(&'static str, String)> {
    let (found, unread) = warnings(m, settings, eyes, &at(MONDAY + days * DAY));
    assert_eq!(unread, Vec::<String>::new());
    found.into_iter().map(|w| (w.rule, w.text)).collect()
}

fn of(rule: &'static str, text: &str) -> (&'static str, String) {
    (rule, text.to_string())
}

fn none() -> Vec<(&'static str, String)> {
    Vec::new()
}

fn day(text: &str) -> Option<devkit_roadmap::Datetime> {
    Some(text.parse().unwrap())
}

fn from(text: &str) -> Settings {
    let mut settings = Settings::default();
    settings.from = day(text);
    settings
}

#[test]
fn a_branch_without_an_entry_is_named_after_two_quiet_days() {
    let eyes = Eyes {
        branches: vec![
            ("feat/lost", MONDAY),
            ("work/1", MONDAY),
            ("feat/fresh", MONDAY + 2 * DAY),
        ],
        ..Eyes::default()
    };
    // work/1 has an entry; it is in review, so only its own age counts.
    let m = map(vec![with_branch(1, State::Landing)]);
    let m = Roadmap::new(m.open().iter().cloned().map(cleared).collect(), vec![]);
    let branch = |days| -> Vec<_> {
        let all = said(&m, &Settings::default(), &eyes, days);
        all.into_iter().filter(|(r, _)| *r == "branch").collect()
    };
    assert_eq!(branch(2), none(), "exactly two days is not over two days");
    assert_eq!(
        branch(3),
        [of(
            "branch",
            "feat/lost has work that is not on the main branch, no commit for 3 d and no entry: `roadmap add \"<what it is>\" --branch \
             feat/lost`"
        )]
    );
}

fn cleared(mut e: Entry) -> Entry {
    e.cleared = Some(devkit_roadmap::Cleared {
        head: "98ecb7f4f8".into(),
        review: "r.md".into(),
        at: now().at,
    });
    e
}

#[test]
fn a_branch_whose_content_is_on_main_is_no_warning_and_only_quiet_ones_are_compared() {
    let eyes = Eyes {
        branches: vec![("feat/copied", MONDAY), ("feat/fresh", MONDAY + 5 * DAY)],
        merged: vec!["feat/copied"],
        ..Eyes::default()
    };
    assert_eq!(said(&map(vec![]), &Settings::default(), &eyes, 5), none());
    assert_eq!(*eyes.compared.borrow(), [["feat/copied".to_string()]]);
}

/// Old branches are one number on the page, so the rule starts at zero; a new commit brings one back.
#[test]
fn branches_from_before_the_start_are_a_number_until_they_get_a_commit() {
    let mut eyes = Eyes {
        branches: vec![("feat/old", MONDAY - DAY), ("here/old", MONDAY - 40 * DAY)],
        ..Eyes::default()
    };
    let m = map(vec![]);
    let settings = from("2026-03-02");
    assert_eq!(said(&m, &settings, &eyes, 6), none());
    let page = overview(&m, &settings, &eyes, &now(), &Filter::default(), &[], None).text;
    assert!(
        page.contains(
            "2 more branches without an entry are from before 2026-03-02; a new commit brings one back"
        ),
        "{page}"
    );
    assert!(eyes.compared.borrow().is_empty());
    eyes.branches[0].1 = MONDAY + DAY;
    let all = said(&m, &settings, &eyes, 5);
    assert!(
        all.len() == 1 && all[0].1.starts_with("feat/old has work"),
        "{all:?}"
    );
}

/// Finished work that nobody landed is on the server and in no entry: one line, however many there are, and nothing is compared.
#[test]
fn forgotten_branches_on_the_server_are_one_line_with_the_oldest_three() {
    let eyes = Eyes {
        branches: vec![
            ("fix/b", MONDAY - 8 * DAY),
            ("fix/a", MONDAY - 9 * DAY),
            ("fix/d", MONDAY - 7 * DAY),
            ("fix/c", MONDAY - 7 * DAY - 1),
            ("fix/e", MONDAY - 7 * DAY - 2),
            ("here/x", MONDAY - 90 * DAY),
            ("work/1", MONDAY - 90 * DAY),
        ],
        ..Eyes::default()
    };
    let m = map(vec![with_branch(1, State::Building)]);
    let all = said(&m, &from("2026-03-02"), &eyes, 0);
    let all: Vec<_> = all.into_iter().filter(|(r, _)| *r == "branch").collect();
    assert_eq!(
        all,
        [of(
            "branch",
            "4 pushed branches have work that is not in the main branch, no entry and no commit for over 7 d, the oldest fix/a, fix/b, fix/e: \
             `git branch --remotes --no-merged` lists all"
        )],
        "seven days are not over seven days; not the one that is only here, not the one with an entry"
    );
    assert!(eyes.compared.borrow().is_empty());
}

#[test]
fn more_branches_than_can_be_compared_are_a_number() {
    let names: Vec<String> = (0..60).map(|n| format!("feat/{n}")).collect();
    let eyes = Eyes {
        branches: names.iter().map(|n| (&*n.clone().leak(), MONDAY)).collect(),
        ..Eyes::default()
    };
    let all = said(&map(vec![]), &Settings::default(), &eyes, 5);
    assert_eq!(eyes.compared.borrow()[0].len(), 50);
    assert!(
        all.len() == 51 && all[50].1.starts_with("10 more branches have no entry"),
        "{all:?}"
    );
}

#[test]
fn an_entry_past_its_date_is_overdue_and_a_parked_one_is_not() {
    let mut e = decision(1);
    e.due = day("2026-03-03");
    let mut aside = entry(2, State::Parked);
    aside.due = day("2026-03-03");
    let m = map(vec![e, aside]);
    let settings = Settings::default();
    assert_eq!(
        said(&m, &settings, &Eyes::default(), 1),
        none(),
        "on the day itself"
    );
    let want = "1 was due 2026-03-03: finish it, or `roadmap edit 1 --due <day>`";
    assert_eq!(said(&m, &settings, &Eyes::default(), 2), [of("date", want)]);
}

/// Many of them are one line, so that they do not push every other warning off the page.
#[test]
fn many_entries_past_their_date_are_one_line_with_the_oldest() {
    let late = |id: u32, at: &str| {
        let mut e = entry(id, State::Next);
        e.due = day(at);
        e
    };
    let mut all: Vec<_> = (1..=6).map(|id| late(id, "2026-02-20")).collect();
    all.push(late(7, "2026-02-01"));
    let found = said(&map(all), &Settings::default(), &Eyes::default(), 0);
    let want = "7 entries are past their date: 7 (2026-02-01), 1 (2026-02-20), 2 (2026-02-20), 3 (2026-02-20), 4 (2026-02-20) and 2 \
                more: finish each, or `roadmap edit <number> --due <day>`";
    assert_eq!(found, [of("date", want)]);
}

fn dated() -> Eyes {
    Eyes {
        lines: vec![
            (
                "docs/list.toml",
                5,
                "# Review date 2026-03-20: this list must be empty.",
            ),
            (
                "RULES.md",
                38,
                "- Steps start at once (decision 12, 2026-02-28; a five-day trial).",
            ),
        ],
        ..Eyes::default()
    }
}

/// The second one is the trial that ended without anybody noticing: its length and its first day are all that is written.
#[test]
fn an_end_date_in_a_file_is_named_fourteen_days_before_and_after_it_has_passed() {
    let settings = from("2026-03-02");
    let m = map(vec![]);
    let trial = of(
        "date",
        "RULES.md:38 ends 2026-03-05 (5-day trial): settle it there, or `roadmap add \"RULES.md ends 2026-03-05\" --source RULES.md --due \
         2026-03-05 --next`",
    );
    let list = of(
        "date",
        "docs/list.toml:5 ends 2026-03-20 (review date): settle it there, or `roadmap add \"docs/list.toml ends 2026-03-20\" --source \
         docs/list.toml --due 2026-03-20 --next`",
    );
    assert_eq!(
        said(&m, &settings, &dated(), 3),
        std::slice::from_ref(&trial)
    );
    assert_eq!(
        said(&m, &settings, &dated(), 4),
        [trial.clone(), list.clone()]
    );
    assert_eq!(
        said(&m, &settings, &dated(), 40),
        [trial, list],
        "it is not forgotten when it has passed"
    );
    // The controls: from before the start, and in a place that is left out.
    assert_eq!(said(&m, &from("2026-04-01"), &dated(), 40), none());
    let mut without = settings;
    without.dates.not_in = vec!["RULES.md".into(), "docs/list.toml".into()];
    assert_eq!(said(&m, &without, &dated(), 4), none());
}

/// The entry that the warning's own command makes silences it: until its date, and after it the entry itself is overdue.
#[test]
fn an_entry_with_the_date_silences_the_file() {
    let mut e = entry(1, State::Next);
    e.title = "docs/list.toml ends 2026-03-20".into();
    e.source = Some("docs/list.toml".into());
    e.due = day("2026-03-20");
    let mut other = entry(2, State::Next);
    other.title = "RULES.md".into();
    other.due = day("2026-03-05");
    let settings = from("2026-03-02");
    // How many warnings name the file itself.
    let names_it = |m: &Roadmap| {
        let all = said(m, &settings, &dated(), 4);
        all.iter()
            .filter(|(_, t)| t.starts_with("docs/list.toml:5 ends"))
            .count()
    };
    let open = map(vec![e.clone(), other.clone()]);
    assert_eq!(names_it(&open), 0);
    assert_eq!(said(&open, &settings, &dated(), 3), none());
    // Another end in the same file is another matter, a longer path is another file, and without its date the entry holds nothing.
    let mut wrong = e.clone();
    wrong.title = "docs/list.toml ends 2026-03-09".into();
    wrong.due = day("2026-03-30");
    assert_eq!(names_it(&map(vec![wrong, other.clone()])), 1);
    let mut longer = e.clone();
    longer.title = "old/docs/list.toml ends 2026-03-20".into();
    longer.source = None;
    assert_eq!(names_it(&map(vec![longer, other.clone()])), 1);
    // When it is finished and the file still says it, the file speaks again.
    e.state = State::Done;
    let done = Roadmap::new(vec![other], vec![e]);
    assert_eq!(said(&done, &settings, &dated(), 3), none());
    assert_eq!(names_it(&done), 1);
}

#[test]
fn an_end_written_in_an_entry_needs_its_date() {
    let mut e = entry(1, State::Next);
    e.note = Some("Began 2026-03-02 as a five-day trial".into());
    let settings = Settings::default();
    let want = "1 names an end, 2026-03-07 (5-day trial), and has no date: `roadmap edit 1 --due 2026-03-07`";
    assert_eq!(
        said(&map(vec![e.clone()]), &settings, &Eyes::default(), 0),
        [of("date", want)]
    );
    // The controls: with its own date, and with an entry that serves it and has one.
    let mut own = e.clone();
    own.due = day("2026-03-07");
    assert_eq!(
        said(&map(vec![own]), &settings, &Eyes::default(), 0),
        none()
    );
    let mut judge = entry(2, State::Next);
    judge.serves = vec![1];
    judge.due = day("2026-03-07");
    assert_eq!(
        said(&map(vec![e, judge]), &settings, &Eyes::default(), 0),
        none()
    );
}

#[test]
fn work_that_stands_still_is_named_with_its_command() {
    let mut building = with_branch(1, State::Building);
    building.title = "one".into();
    let m = map(vec![building, with_branch(2, State::Review)]);
    let mut eyes = Eyes {
        branches: vec![("work/1", MONDAY), ("work/2", MONDAY)],
        ..Eyes::default()
    };
    let settings = Settings::default();
    assert_eq!(said(&m, &settings, &eyes, 1), none());
    let review =
        "2 has not moved in review for 3 d: `roadmap cleared 2 --head <commit> --review <file>`";
    let build = "1 has not moved in building for 3 d: `roadmap hand-back 1`";
    assert_eq!(
        said(&m, &settings, &eyes, 3),
        [of("age", build), of("age", review)]
    );
    // A commit is a movement in building; a review waits for its reviewer all the same.
    eyes.branches = vec![("work/1", MONDAY + 2 * DAY), ("work/2", MONDAY + 2 * DAY)];
    assert_eq!(said(&m, &settings, &eyes, 3), [of("age", review)]);
}

#[test]
fn what_waits_too_long_is_one_line_for_its_state_and_the_command_silences_it() {
    let mut m = map((1..=7).map(|id| entry(id, State::Inbox)).collect());
    let settings = Settings::default();
    let eyes = Eyes::default();
    assert_eq!(said(&m, &settings, &eyes, 7), none());
    let text = "7 in inbox for over 7 days: 1, 2, 3, 4, 5 and 2 more. Still wanted: `roadmap edit 1 --state next`; else `roadmap edit 1 \
                --state dropped`";
    assert_eq!(said(&m, &settings, &eyes, 8), [of("age", text)]);
    // The ages count from the start day.
    assert_eq!(said(&m, &from("2026-03-09"), &eyes, 8), none());
    for id in 1..=7 {
        m.put(id, State::Next, &at(MONDAY + 8 * DAY)).unwrap();
    }
    assert_eq!(said(&m, &settings, &eyes, 38), none());
    let old = said(&m, &settings, &eyes, 39);
    assert!(
        old.len() == 1 && old[0].1.starts_with("7 in next for over 30 days"),
        "{old:?}"
    );
    // "Still wanted" is said with the same state, and the time begins anew.
    for id in 1..=7 {
        m.put(id, State::Next, &at(MONDAY + 39 * DAY)).unwrap();
    }
    assert_eq!(said(&m, &settings, &eyes, 60), none());
}

#[test]
fn a_heading_does_not_age_its_work_does() {
    let mut work = entry(2, State::Next);
    work.serves = vec![1];
    let all = said(
        &map(vec![decision(1), work]),
        &Settings::default(),
        &Eyes::default(),
        40,
    );
    assert!(
        all.len() == 1 && all[0].1.starts_with("1 in next for over 30 days: 2."),
        "{all:?}"
    );
}

#[test]
fn an_accepted_record_without_an_entry_is_named_and_a_proposed_one_waits_for_you() {
    let mut settings = Settings::default();
    settings.adr = [("site".to_string(), "docs/adr".to_string())].into();
    let eyes = Eyes {
        records: vec![
            (
                "docs/adr/0011-one.md",
                "- **Status:** Accepted (2026-02-01)",
            ),
            ("docs/adr/0012-two.md", "## Status\n\n*Accepted*, amended"),
            ("docs/adr/0013-three.md", "* Status: Proposed"),
            ("docs/adr/0014-four.md", "## Status\n\nSuperseded by 0012"),
            ("docs/adr/NEW-five.md", "Status: accepted"),
            (
                "docs/adr/amendments/0011-more-2026-03-01.md",
                "Status: accepted",
            ),
        ],
        ..Eyes::default()
    };
    let mut e = entry(1, State::Done);
    e.adr = vec![
        "site/0011".into(),
        "site/NEW-five".into(),
        "other/0012".into(),
    ];
    let m = Roadmap::new(vec![], vec![e.clone()]);
    let line = |id: &str| {
        of(
            "record",
            &format!(
                "{id} is accepted and no entry names it: `roadmap add \"<what is left of it>\" --adr {id}`"
            ),
        )
    };
    // An amendment is a text of its own: that its record has an entry says nothing about it.
    let amendment = line("site/amendments/0011-more-2026-03-01");
    assert_eq!(
        said(&m, &settings, &eyes, 0),
        [line("site/0012"), amendment]
    );
    let page = overview(&m, &settings, &eyes, &now(), &Filter::default(), &[], None).text;
    assert!(
        page.contains("1 decision records say Proposed: site/0013"),
        "{page}"
    );
    // The control: with the commands of the warnings carried out nothing is left. Another folder's name for the amendment is as good.
    e.adr
        .extend(["site/0012".into(), "site/amend/0011-more-2026-03-01".into()]);
    assert_eq!(
        said(&Roadmap::new(vec![], vec![e]), &settings, &eyes, 0),
        none()
    );
}

/// Nobody answers: each question is not measured by its name, and nothing is said to be well.
#[test]
fn what_nobody_answers_is_not_measured() {
    let blind =
        |settings: &Settings| warnings(&map(vec![]), settings, &devkit_roadmap::Blind, &now()).1;
    let mut settings = Settings::default();
    assert_eq!(
        blind(&settings),
        [
            "branches (not connected)",
            "end dates in the files (not connected)",
            "decision records (not connected)"
        ]
    );
    settings.adr.clear();
    assert!(
        !blind(&settings).iter().any(|u| u.contains("records")),
        "a project without them is not asked"
    );
}

#[test]
fn the_settings_are_read_and_a_wrong_day_is_a_fault() {
    let text = "format = 1\nfrom = 2026-03-02\nnotes = [\".\"]\n[days]\ninbox = 3\n[adr]\nsite = \"docs/adr\"\n[dates]\nnot_in = [\"old\"]\n";
    let s = Settings::parse("settings.toml", text).unwrap();
    assert_eq!(
        s.days,
        Days {
            inbox: 3,
            ..Days::default()
        }
    );
    assert_eq!((s.from, s.limits), (day("2026-03-02"), Limits::default()));
    assert_eq!((s.adr.len(), s.notes.len(), s.dates.words.len()), (1, 1, 7));
    let wrong =
        Settings::parse("settings.toml", "format = 1\nfrom = 2026-03-02T09:00:00Z\n").unwrap_err();
    assert!(wrong.to_string().contains("`from` is no day"), "{wrong}");
}
