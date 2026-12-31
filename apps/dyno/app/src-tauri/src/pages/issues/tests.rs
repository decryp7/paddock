//! What the page says of made-up logs and programs, and the page in a window in memory. No test reads a log of this computer.

use super::model::*;
use crate::pages::parts::Tone;
use dyno_core::issues::{
    build_overview, Issue, IssueKind, IssueSourceId, IssuesOverview, Known, ReadTimes, SavedIssues, SourceState, SourceStatus,
};
use dyno_core::time::{FixedZone, Timestamp, DAY, HOUR, MINUTE};
use dyno_core::unusual::baseline::Learning;
use dyno_core::unusual::{Level, Reason, Signing, Status, UnusualItem, UnusualOverview};
use gpui::number::Region;
use jiff::civil::date;
use jiff::tz::TimeZone;
use std::collections::HashSet;

const LOGS: [IssueSourceId; 2] = [IssueSourceId::MacReports, IssueSourceId::MacLog];
/// 10:00 on 11 April 1970.
const NOW: i64 = 100 * DAY + 10 * HOUR;

fn british() -> Region {
    Region::new("en-GB").unwrap()
}

/// Without the spaces that don't break a line.
fn plain(text: &str) -> String {
    text.replace('\u{a0}', " ")
}

fn issue(at: i64, kind: IssueKind, app: &str, title: &str, evidence: &str) -> Issue {
    Issue::new(LOGS[0], Timestamp(at), kind, app, title, evidence, &format!("{at}-{app}"))
}

fn crash(at: i64, app: &str) -> Issue {
    issue(at, IssueKind::AppCrash, app, &format!("{app} quit unexpectedly"), "Version 4.11.")
}

fn log(source: IssueSourceId, state: SourceState) -> SourceStatus {
    SourceStatus {
        state,
        ..SourceStatus::pending(source)
    }
}

fn both_read() -> Vec<SourceStatus> {
    LOGS.map(|source| log(source, SourceState::Read(0))).into()
}

/// The last read of it left something out.
fn in_part() -> SourceStatus {
    SourceStatus {
        missing: Some("2 reports could not be read.".into()),
        ..log(LOGS[0], SourceState::Read(0))
    }
}

fn refused() -> SourceState {
    SourceState::Unavailable("not allowed".into())
}

/// Two weeks, of which the logs that can be read were read from so many days ago on.
fn read_since(days: i64, issues: &[Issue], sources: Vec<SourceStatus>) -> IssuesOverview {
    let mut read = ReadTimes::default();
    for SourceStatus { source, .. } in sources.iter().filter(|log| log.is_whole()) {
        read.add(*source, Timestamp(NOW - days * DAY), Timestamp(NOW), true);
    }
    build_overview(
        Timestamp(NOW),
        14,
        &FixedZone::UTC,
        issues,
        sources,
        Some(Timestamp(NOW - 5 * MINUTE)),
        &read,
    )
}

fn whole(issues: &[Issue]) -> IssuesOverview {
    read_since(40, issues, both_read())
}

fn trend_of(read: &IssuesOverview) -> Option<String> {
    trend(read, &british()).map(|t| plain(&t))
}

#[test]
fn no_number_when_no_log_could_be_read() {
    let of = |sources| score(&read_since(40, &[], sources));
    for (sources, why) in [
        (Vec::new(), "There is no log on this system that Dyno can read."),
        (
            vec![SourceStatus::pending(LOGS[0]), log(LOGS[1], refused())],
            "The system logs have not been read yet.",
        ),
        (
            vec![log(LOGS[0], refused()), log(LOGS[1], refused())],
            "No system log could be read.",
        ),
    ] {
        let read = read_since(40, &[], sources.clone());
        assert_eq!(of(sources), Score::NotKnown(why));
        assert_eq!(trend_of(&read), None, "{why}");
        let (id, _, more) = empty(&read, &Look::default(), &british());
        assert_eq!((id, more), ("nothing-read", why));
        assert_eq!(was_read(&read, &british()).0, Tone::Warning);
    }
}

/// The days that were read stay known when the logs are refused later.
#[test]
fn a_refusal_takes_nothing_away_that_was_read() {
    let mut read = whole(&[]);
    read.sources = LOGS.map(|source| log(source, refused())).into();
    read.trend.left_out = Some("made up".into());
    assert_eq!(
        score(&read),
        Score::Is("At most 100 of 100".into(), "Stable, as far as the logs could be read".into())
    );
    assert_eq!(empty(&read, &Look::default(), &british()).0, "no-readable-issues");
    assert_eq!(was_read(&read, &british()), (Tone::Warning, "No system log could be read.".into()));
    // Refused since yesterday: today is not known, and it is not only a matter of time.
    if let Some(today) = read.daily.last_mut() {
        (today.known, today.score) = (Known::Nothing, None);
    }
    (read.score, read.rating) = (None, None);
    assert_eq!(score(&read), Score::NotKnown("No system log could be read."));
}

#[test]
fn the_score_says_when_it_can_only_be_worse() {
    let is = |score: &str, means: &str| Score::Is(score.into(), means.into());
    assert_eq!(score(&whole(&[])), is("100 of 100", "Stable"));
    let one = vec![log(LOGS[0], SourceState::Read(0)), log(LOGS[1], refused())];
    assert_eq!(
        score(&read_since(40, &[], one.clone())),
        is("At most 100 of 100", "Stable, as far as the logs could be read")
    );
    let kinds = [
        IssueKind::BadShutdown,
        IssueKind::MemoryError,
        IssueKind::DiskError,
        IssueKind::Overheating,
    ];
    let bad: Vec<Issue> = kinds.iter().map(|kind| issue(NOW, *kind, "", "Made up", "")).collect();
    let Score::Is(words, means) = score(&read_since(40, &bad, one)) else {
        panic!("a score")
    };
    assert!(words.starts_with("At most ") && means == "Unstable", "{words}, {means}");
    // Days that nobody read long ago say nothing about today.
    assert_eq!(score(&read_since(3, &[], both_read())), is("100 of 100", "Stable"));
}

#[test]
fn issues_are_compared_only_with_a_time_that_was_read() {
    let now = |n: i64| (0..n).map(|i| crash(NOW - i * HOUR, "Mail")).collect::<Vec<_>>();
    let before = |n: i64| (0..n).map(|i| crash(NOW - 20 * DAY - i * HOUR, "Mail")).collect::<Vec<_>>();
    for (current, previous, says) in [
        (0, 0, "No issues in 14 days"),
        (1, 0, "1 issue in 14 days, 1 more than the 14 before"),
        (2, 2, "2 issues in 14 days, the same as the 14 before"),
        (0, 3, "No issues in 14 days, 3 fewer than the 14 before"),
    ] {
        assert_eq!(trend_of(&whole(&[now(current), before(previous)].concat())).unwrap(), says);
    }
    let of = |days, n| trend_of(&read_since(days, &now(n), both_read())).unwrap();
    assert_eq!(of(15, 2), "2 issues in 14 days", "nobody read the 14 before");
    assert_eq!(of(7, 2), "At least 2 issues in 14 days");
    assert_eq!(of(7, 0), "No issue in 14 days in what was read");
}

#[test]
fn the_days_that_nobody_read_are_counted_and_have_no_column() {
    let missed = |days| days_missed(&read_since(days, &[], both_read()));
    assert_eq!(missed(40), None);
    let why = "Its first read goes back 7 days; it reads the new days while it runs.";
    for (days, n) in [(12, 1), (7, 6)] {
        assert_eq!(
            missed(days),
            Some(format!("Dyno has not read the logs of {n} of these 14 days. {why}"))
        );
    }

    let read = read_since(7, &[crash(NOW, "Mail")], both_read());
    let known: Vec<Known> = read.daily.iter().map(|d| d.known).collect();
    assert_eq!((known[5], known[6], known[7]), (Known::Nothing, Known::Part, Known::Whole));
    let drawn = readings(&read);
    assert!(drawn[..6].iter().all(|r| r.value.is_none()), "{drawn:?}");
    assert_eq!((drawn[6].value, drawn[13].value), (Some(100.0), Some(92.0)));
    let says = |i: usize| plain(&said_of_a_day(&read.daily[i], true, &british()));
    assert_eq!(says(0), "Not known: the logs of this day were not read");
    assert_eq!(says(6), "at most 100 of 100, no issue in what was read");
    assert_eq!(says(7), "100 of 100, no issues");
    assert_eq!(says(13), "92 of 100, 1 issue");
    assert_eq!(
        plain(&said_of_a_day(&read.daily[13], false, &british())),
        "at most 92 of 100, at least 1 issue"
    );
}

#[test]
fn an_empty_list_says_why_it_is_empty() {
    let search = Look {
        search: "x".into(),
        ..Look::default()
    };
    let of = |read: &IssuesOverview, look: &Look| {
        let (id, title, more) = empty(read, look, &british());
        (id, plain(&title), more)
    };
    let all = Look::default();
    let (id, title, more) = of(&whole(&[]), &all);
    assert_eq!(
        (id, title.as_str(), more),
        (
            "no-issues",
            "No issues in the last 14 days",
            "The system logged no crash and no other problem."
        )
    );
    assert_eq!(
        of(&whole(&[]), &search).0,
        "no-issues",
        "clearing the search would show nothing either"
    );
    let (id, _, more) = of(&read_since(7, &[], both_read()), &all);
    assert_eq!((id, more), ("no-readable-issues", "There may be others: not every day was read."));
    let one = vec![log(LOGS[0], SourceState::Read(0)), log(LOGS[1], refused())];
    let (id, _, more) = of(&read_since(40, &[], one), &all);
    assert_eq!(
        (id, more),
        ("no-readable-issues", "There may be others: not every log could be read.")
    );
    let mut read = whole(&[crash(NOW, "Mail")]);
    assert_eq!(of(&read, &search).1, "Nothing matches this filter");
    read.total = 900;
    assert_eq!(of(&read, &search).1, "None of the newest 1 issues matches");
    assert_eq!(
        cut(&read, &british()).map(|c| plain(&c)).as_deref(),
        Some("The newest 1 of 900 issues are listed.")
    );
    assert_eq!(cut(&whole(&[]), &british()), None);
}

#[test]
fn a_log_that_was_not_read_is_named_with_the_reason() {
    let sources = [log(LOGS[0], SourceState::Read(3)), log(LOGS[1], refused())];
    assert_eq!(gaps(&sources), ["System log could not be read: not allowed"]);
    assert_eq!(gaps(&[SourceStatus::pending(LOGS[0])]), ["Crash reports: not read yet."]);
    assert_eq!(
        gaps(&[in_part()]),
        ["Crash reports: only a part could be read. 2 reports could not be read."]
    );
    let mut read = read_since(40, &[], sources.into());
    let says = |read: &IssuesOverview| plain(&logs(read, Timestamp(NOW), &british()));
    assert_eq!(says(&read), "1 of 2 logs read, 5 minutes ago");
    read.sources.truncate(1);
    assert_eq!(says(&read), "1 of 1 log read, 5 minutes ago");
    read.scanned_at = None;
    assert_eq!(says(&read), "The system logs have not been read yet. Dyno reads them by itself.");
    read.sources.clear();
    assert_eq!(says(&read), "There is no log to read on this system.");
}

#[test]
fn the_end_of_a_read_promises_only_what_was_read() {
    let of = |read: &IssuesOverview| {
        let (tone, words) = was_read(read, &british());
        (tone, plain(&words))
    };
    assert_eq!(
        of(&whole(&[])),
        (Tone::Good, "Read the system logs: no issues in the last 14 days.".into())
    );
    assert_eq!(
        of(&read_since(7, &[crash(NOW, "Mail")], both_read())),
        (
            Tone::Good,
            "Read the system logs: 1 issue in the last 14 days, in what was read of them.".into()
        )
    );
    let one = vec![log(LOGS[0], SourceState::Read(0)), log(LOGS[1], refused())];
    assert_eq!(
        of(&read_since(40, &[], one)),
        (
            Tone::Warning,
            "Not every system log could be read. The others tell of no issue in the last 14 days.".into()
        )
    );
}

#[test]
fn issues_stand_under_their_local_day() {
    let zone = TimeZone::get("Europe/Berlin").unwrap();
    let at = |day: i8, hour: i8, minute: i8| {
        let at = date(2026, 10, day).at(hour, minute, 0, 0).to_zoned(zone.clone()).unwrap();
        at.timestamp().as_millisecond()
    };
    // 25 October 2026 has 25 hours there.
    let issues = [
        crash(at(26, 0, 0), "A"),
        crash(at(25, 23, 59), "B"),
        crash(at(25, 0, 0), "C"),
        crash(at(24, 23, 59), "D"),
    ];
    let day = |d| Some(date(2026, 10, d));
    let of =
        |look: &Look, folded: &[Option<jiff::civil::Date>]| rows(&issues, look, &folded.iter().copied().collect::<HashSet<_>>(), &zone);
    let all = Look::default();
    assert_eq!(
        of(&all, &[]),
        [
            Row::Day(day(26), 1),
            Row::At(0),
            Row::Day(day(25), 2),
            Row::At(1),
            Row::At(2),
            Row::Day(day(24), 1),
            Row::At(3)
        ]
    );
    assert_eq!(
        of(&all, &[day(25)]),
        [
            Row::Day(day(26), 1),
            Row::At(0),
            Row::Day(day(25), 2),
            Row::Day(day(24), 1),
            Row::At(3)
        ]
    );
    let only = Look {
        app: Some("C".into()),
        ..Look::default()
    };
    assert_eq!(of(&only, &[]), [Row::Day(day(25), 1), Row::At(2)]);
    for (d, name) in [(26, "Today"), (25, "Yesterday"), (24, "24 Oct 2026")] {
        assert_eq!(day_named(day(d), day(26), &british()), name);
    }
    assert_eq!(day_named(None, day(26), &british()), "At a time that is not known");
}

#[test]
fn the_search_looks_at_all_that_is_known_of_an_issue() {
    let issues = [
        issue(1, IssueKind::AppCrash, "Mail", "Mail quit", "EXC_CRASH"),
        issue(2, IssueKind::BadShutdown, "", "The Mac shut down", "cause: 0"),
    ];
    let found = |search: &str| {
        let look = Look {
            search: search.into(),
            ..Look::default()
        };
        let rows = rows(&issues, &look, &HashSet::new(), &TimeZone::UTC);
        rows.into_iter()
            .filter_map(|r| if let Row::At(i) = r { Some(i) } else { None })
            .collect::<Vec<_>>()
    };
    for (search, are) in [
        ("", vec![0, 1]),
        (" mail ", vec![0]),
        ("shut DOWN", vec![1]),
        ("exc_", vec![0]),
        ("unexpected shutdown", vec![1]),
        ("nothing", vec![]),
    ] {
        assert_eq!(found(search), are, "{search}");
    }
    let look = Look {
        app: Some("Mail".into()),
        kind: Some(IssueKind::AppCrash),
        ..Look::default()
    };
    assert_eq!(look.words().as_deref(), Some("Only Mail and App crash."));
    assert_eq!(Look::default().words(), None);
}

#[test]
fn an_issue_is_told_by_what_the_system_said() {
    let notes = issue(
        NOW,
        IssueKind::AppCrash,
        "Notes",
        "Notes quit unexpectedly",
        "Version 4.11.\nEXC_CRASH",
    );
    let bare = issue(NOW, IssueKind::BadShutdown, "", "The Mac shut down", "");
    assert_eq!((detail(&notes), detail(&bare)), ("Version 4.11.", "The Mac shut down"));
    assert_eq!((about(&notes), about(&bare)), ("Notes", "The Mac shut down"));
    assert_eq!(searched(&notes), "Notes quit unexpectedly. Version 4.11.\nEXC_CRASH");
    assert_eq!(searched(&bare), "The Mac shut down");
    assert_eq!(
        searched(&issue(1, IssueKind::ServiceFailure, "cups", "A service failed", "code 5")),
        "cups A service failed. code 5"
    );
    let of = |i: &Issue| copied(i, Timestamp(NOW), &TimeZone::UTC, &british());
    assert_eq!(of(&notes), "App crash: Notes quit unexpectedly\n10:00\nVersion 4.11.\nEXC_CRASH");
    assert_eq!(of(&bare), "Unexpected shutdown: The Mac shut down\n10:00");
}

#[test]
fn a_saved_file_is_named() {
    let of = |count, left_out: Option<&str>| {
        let file = SavedIssues {
            path: "/made/up.jsonl".into(),
            count,
            bytes: 9,
            left_out: left_out.map(str::to_owned),
        };
        let (tone, words) = was_saved(&file, &british());
        (tone, plain(&words))
    };
    assert_eq!(of(2, None), (Tone::Good, "Saved 2 issues to /made/up.jsonl".into()));
    let why = "System journal: Not allowed.";
    assert_eq!(
        of(0, Some(why)),
        (Tone::Warning, format!("Saved 0 issues to /made/up.jsonl. There may be more. {why}"))
    );
}

fn program(name: &str) -> UnusualItem {
    UnusualItem {
        key: name.into(),
        name: name.into(),
        exe: Some(format!("/made/up/{name}")),
        signing: Signing::Unsigned,
        first_seen: Timestamp(NOW - HOUR),
        last_seen: Some(Timestamp(NOW)),
        running: true,
        level: Level::Unusual,
        score: 60,
        status: Status::New,
        reasons: vec![Reason::FirstSeen.text(), "is not signed by any publisher".into()],
    }
}

fn programs(items: Vec<UnusualItem>) -> UnusualOverview {
    UnusualOverview {
        at: Timestamp(NOW),
        looked_at: Some(Timestamp(NOW)),
        enabled: true,
        learning: Learning {
            active: false,
            until: Some(Timestamp(NOW - DAY)),
        },
        learning_days: 7,
        known: 40,
        items,
    }
}

#[test]
fn off_learning_and_nothing_new_are_three_texts() {
    let mut read = programs(Vec::new());
    assert_eq!(no_programs(&read).0, "no-programs");
    read.learning.active = true;
    assert_eq!(no_programs(&read).0, "programs-learning");
    read.learning = Learning {
        active: false,
        until: None,
    };
    assert_eq!(no_programs(&read).0, "programs-learning");
    read.enabled = false;
    assert_eq!(no_programs(&read).0, "programs-off");

    let says = |read: &UnusualOverview| plain(&learns(read, &TimeZone::UTC, &british()));
    let mut read = programs(Vec::new());
    assert_eq!(says(&read), "Watching 40 known programs.");
    read.learning = Learning {
        active: true,
        until: Some(Timestamp(NOW + HOUR)),
    };
    assert_eq!(says(&read), "Learning what is normal here until 11:00.");
    read.learning.until = None;
    assert_eq!(says(&read), "Dyno is about to start learning what is normal here.");
}

#[test]
fn a_program_says_why_it_is_listed() {
    let mut item = program("tool");
    assert_eq!(why(&item), "Unusual because it is not signed by any publisher");
    item.level = Level::New;
    assert_eq!(why(&item), "New on this computer; it is not signed by any publisher");
    item.reasons.truncate(1);
    assert_eq!(why(&item), "New on this computer");
    assert_eq!(reasons(&item), [format!("It {}.", Reason::FirstSeen.text())]);
}

/// What ran while Dyno didn't look, nobody knows.
#[test]
fn a_program_runs_or_does_not_only_when_dyno_looked() {
    let mut item = program("tool");
    let of = |item: &UnusualItem, looked| {
        let last = last_seen(item, looked, Timestamp(NOW), &TimeZone::UTC, &british());
        (runs(item, looked), plain(&last))
    };
    assert_eq!(of(&item, true), ("Running", "Running".into()));
    item.running = false;
    assert_eq!(of(&item, true), ("Not running", "10:00. Dyno has not seen it run since.".into()));
    assert_eq!(of(&item, false), ("Not known", "10:00. Dyno has not looked again yet.".into()));
    item.last_seen = None;
    let never = "Dyno has not seen it run. It starts at login.";
    assert_eq!(of(&item, true), ("Not running", never.into()));
}

#[test]
fn the_number_of_new_programs_is_told_only_when_dyno_looks() {
    let of = |n: usize, enabled| {
        let items = (0..n).map(|i| program(&i.to_string())).collect();
        let read = UnusualOverview {
            enabled,
            ..programs(items)
        };
        how_many(&read, &british()).map(|w| plain(&w))
    };
    assert_eq!((of(0, true), of(1, false)), (None, None));
    assert_eq!(of(1, true).as_deref(), Some("1 new or unusual program"));
    assert_eq!(of(200, true).as_deref(), Some("At least 200 new or unusual programs"));
}

mod in_a_window {
    use super::super::asks::{Days, Programs};
    use super::{programs, refused, LOGS};
    use crate::app::tests::Stage;
    use crate::data::Asked;
    use crate::dto::CommandError;
    use crate::pages::sizes;
    use dyno_core::issues::{Begins, Issue, IssueKind, IssueSource, IssueSourceId, LogRead, ReadControl};
    use dyno_core::ports::PlatformError;
    use dyno_core::time::{Timestamp, DAY, MINUTE};
    use gpui::test_support::Page;
    use gpui::{point, px, TestAppContext};
    use paddock_desktop::dialogs;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    /// A log that tells what the test wants.
    #[derive(Clone)]
    struct Made {
        id: IssueSourceId,
        tells: Arc<Mutex<Result<Vec<Issue>, PlatformError>>>,
        /// While this is set, a read goes on until it is cancelled.
        waits: Arc<(Mutex<bool>, Condvar)>,
        reads: Arc<AtomicU32>,
    }

    impl Made {
        fn new(id: IssueSourceId, issues: Vec<Issue>) -> Self {
            Self {
                id,
                tells: Arc::new(Mutex::new(Ok(issues))),
                waits: Arc::default(),
                reads: Arc::default(),
            }
        }

        fn tells(&self, what: Result<Vec<Issue>, PlatformError>) {
            *self.tells.lock().unwrap() = what;
        }
    }

    impl IssueSource for Made {
        fn id(&self) -> IssueSourceId {
            self.id
        }

        fn read(&self, since: Timestamp, _: Timestamp) -> Result<LogRead, PlatformError> {
            self.tells
                .lock()
                .unwrap()
                .clone()
                .and_then(|issues| LogRead::of(issues, since, Begins::At(since)))
        }

        fn controllable(&self) -> bool {
            true
        }

        fn read_controlled(&self, since: Timestamp, until: Timestamp, control: &dyn ReadControl) -> Result<LogRead, PlatformError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let waits = self.waits.clone();
            let _until = control.on_cancel(Box::new(move || {
                *waits.0.lock().unwrap() = false;
                waits.1.notify_all();
            }));
            let (waits, changed) = &*self.waits;
            drop(changed.wait_while(waits.lock().unwrap(), |waits| *waits).unwrap());
            self.read(since, until)
        }
    }

    fn since_now(past: i64) -> Timestamp {
        Timestamp(jiff::Timestamp::now().as_millisecond() - past)
    }

    fn logged(past: i64, kind: IssueKind, app: &str, title: &str) -> Issue {
        let evidence = format!("What the system said of {title}");
        Issue::new(LOGS[0], since_now(past), kind, app, title, &evidence, &format!("{past}-{title}"))
    }

    /// Two of Mail and one of the computer, the newest first.
    fn three() -> Vec<Issue> {
        vec![
            logged(MINUTE, IssueKind::AppCrash, "Mail", "Mail quit"),
            logged(2 * MINUTE, IssueKind::AppHang, "Mail", "Mail hangs"),
            logged(3 * MINUTE, IssueKind::BadShutdown, "", "The Mac shut down"),
        ]
    }

    /// The page with the logs, before the agent has read them.
    fn page(cx: &TestAppContext, logs: Vec<Made>) -> (Stage, Page) {
        let stage = Stage::new(cx);
        let logs = logs.into_iter().map(|log| Box::new(log) as Box<dyn IssueSource>).collect();
        stage.agent.shared().issues.read_with(logs);
        let main = stage.main();
        main.resize(1200.0, 1600.0);
        main.click("issues");
        stage.until("the page has an answer", || main.shows("Stability today"));
        (stage, main)
    }

    /// The person has the logs read, and the page tells the end.
    fn reads(stage: &Stage, main: &Page) {
        main.click("read-logs");
        stage.until("the read has ended", || main.shows("issues-say"));
    }

    fn page_with_three(cx: &TestAppContext) -> (Stage, Page, Made) {
        let log = Made::new(LOGS[0], three());
        let (stage, main) = page(cx, vec![log.clone()]);
        reads(&stage, &main);
        stage.until("the list has them", || main.shows("row-1"));
        (stage, main, log)
    }

    fn dialog(stage: &Stage) -> Option<Page> {
        let main = stage.main().window().window_id();
        let window = stage.cx.read(|cx| dialogs::blocking(main, cx))?;
        Some(Page::new("dialog", window, &stage.cx))
    }

    fn opened(stage: &Stage) -> Page {
        stage.until("the dialog is open", || dialog(stage).is_some());
        dialog(stage).unwrap()
    }

    fn copied(stage: &Stage) -> String {
        stage.cx.read(|cx| cx.read_from_clipboard()).and_then(|c| c.text()).unwrap()
    }

    /// Clicks the row of one of the two short lists. Their rows have the names of the rows below.
    fn clicks_most(main: &Page, list: &str, row: u32) {
        let (list, head, high) = (
            main.bounds(list).unwrap(),
            main.bounds("table-head").unwrap(),
            main.bounds("row-1").unwrap(),
        );
        let below =
            list.bottom() - high.size.height * f32::from(u16::try_from(rows_of(list, head, high) - row).unwrap()) + high.size.height / 2.0;
        main.click_at(point(list.left() + px(40.0), below));
    }

    fn rows_of(list: gpui::Bounds<gpui::Pixels>, head: gpui::Bounds<gpui::Pixels>, row: gpui::Bounds<gpui::Pixels>) -> u32 {
        // The title above the list is lower than a row.
        ((list.size.height - head.size.height) / row.size.height) as u32
    }

    /// So many rows has the list of the issues, its days among them. The short lists above it have rows of the same names.
    fn listed(main: &Page) -> usize {
        let above = main.bounds("search-issues").unwrap().bottom();
        let is = |n: &usize| main.bounds(&format!("row-{n}")).is_some_and(|row| row.top() > above);
        (0..100).take_while(is).count()
    }

    #[gpui::test]
    fn the_logs_are_read_when_the_person_asks(cx: &mut TestAppContext) {
        let (stage, main) = page(cx, vec![Made::new(LOGS[0], three())]);
        assert!(main.shows("Not known") && main.shows("The system logs have not been read yet.") && main.shows("nothing-read"));
        assert!(!main.shows("logs-not-read"), "said once, not as a fault");
        reads(&stage, &main);
        stage.until("the page has the issues", || main.shows("row-3"));
        assert!(main.shows("most-apps") && !main.shows("logs-not-read"));
        // The first read goes back 7 days, and 14 are shown.
        assert!(main.shows("At least 3\u{a0}issues in 14 days"));
        main.click("dismiss");
        assert!(!main.shows("issues-say"));
    }

    #[gpui::test]
    fn a_log_that_is_refused_is_named_and_made_up_for_later(cx: &mut TestAppContext) {
        let (good, bad) = (Made::new(LOGS[0], Vec::new()), Made::new(LOGS[1], Vec::new()));
        let dyno_core::issues::SourceState::Unavailable(why) = refused() else {
            panic!("a reason")
        };
        bad.tells(Err(PlatformError::Failed(why.clone())));
        let (stage, main) = page(cx, vec![good.clone(), bad.clone()]);
        reads(&stage, &main);
        stage.until("the page has the answer", || main.shows("no-readable-issues"));
        assert!(main.shows(&format!("System log could not be read: {why}")));
        assert!(main.shows("At most 100 of 100") && main.shows("Stable, as far as the logs could be read"));
        // Three days ago: the read after the one that failed goes as far back as the first.
        bad.tells(Ok(vec![logged(3 * DAY, IssueKind::BadShutdown, "", "The Mac shut down")]));
        main.click("read-logs");
        stage.until("the issue of the bad days is there", || main.shows("row-1"));
        assert!(!main.shows("logs-not-read") && main.shows("100 of 100"));
    }

    #[gpui::test]
    fn a_stopped_read_leaves_the_page_as_it_was(cx: &mut TestAppContext) {
        let (stage, main, log) = page_with_three(cx);
        main.click("dismiss");
        *log.waits.0.lock().unwrap() = true;
        log.tells(Ok(vec![logged(4 * MINUTE, IssueKind::DiskError, "", "A disk error")]));
        let before = log.reads.load(Ordering::SeqCst);
        main.click("read-logs");
        // A job that is stopped before it reaches the log doesn't read it at all.
        let reads = || log.reads.load(Ordering::SeqCst);
        stage.until("it reads the log", || main.shows("Cancel") && reads() > before);
        // One read at a time, also after the page was left.
        main.click("read-logs").click("lists").click("issues");
        stage.until("the running read is shown again", || main.shows("Cancel"));
        main.click("Cancel");
        stage.until("it was stopped", || main.shows("Stopped reading the system logs."));
        assert_eq!(reads(), before + 1);
        stage.until("the issues are there", || main.shows("row-3"));
        assert!(!main.shows("row-4") && !main.shows("Cancel"));
    }

    #[gpui::test]
    fn an_answer_for_another_period_is_dropped(cx: &mut TestAppContext) {
        let old = logged(10 * DAY, IssueKind::DiskError, "", "A disk error");
        let (stage, main) = page(cx, vec![Made::new(LOGS[0], [three(), vec![old]].concat())]);
        reads(&stage, &main);
        stage.until("both days are there", || main.shows("row-5"));
        main.click("range-7");
        stage.until("the old one went", || main.shows("row-3") && !main.shows("row-5"));
        main.click("range-30").click("range-7").click("range-14");
        stage.until("the last choice counts", || main.shows("row-5"));
        let chosen = stage.cx.update(|cx| Asked::<Days>::kept(cx).read(cx).chosen().cloned());
        assert_eq!(chosen, Some(Days(14)));
    }

    #[gpui::test]
    fn a_click_on_a_program_or_a_kind_shows_only_its_issues(cx: &mut TestAppContext) {
        let (stage, main, _) = page_with_three(cx);
        clicks_most(&main, "most-apps", 0);
        stage.until("only those of Mail", || main.shows("Only Mail."));
        assert!(listed(&main) == 3);
        // The same row again takes nothing back, and neither does the next answer.
        clicks_most(&main, "most-apps", 0);
        stage.later(super::super::EACH);
        assert!(main.shows("Only Mail.") && listed(&main) == 3);
        clicks_most(&main, "most-kinds", 0);
        assert!(listed(&main) == 2, "of Mail one of the kind");
        main.click("clear-filter");
        assert!(listed(&main) == 4 && !main.shows("clear-filter"));
        main.click("search-issues").type_text("shut down");
        assert!(listed(&main) == 2);
        main.type_text(" never");
        assert!(main.shows("nothing-matches"));
        main.click("clear-filter");
        assert_eq!(listed(&main), 4);
    }

    #[gpui::test]
    fn the_details_have_a_button_for_each_thing_to_do(cx: &mut TestAppContext) {
        let (stage, main, log) = page_with_three(cx);
        main.click("row-1");
        assert!(main.shows("What the system said") && main.shows("close-details"));
        let size = main.frame().size;
        sizes::fits_everywhere(&main);
        // It draws no frame of its own, so nothing above says when it is cut away. In a narrow window one scrolls to it.
        main.resize(1440.0, 900.0);
        assert!(main.shows("close-details"), "beside the list");
        main.resize(size.width.into(), size.height.into());
        main.click("copy-shown-issue");
        let words = copied(&stage);
        assert!(
            words.starts_with("App crash: Mail quit\n") && words.ends_with("What the system said of Mail quit"),
            "{words}"
        );
        main.click("only-shown-app");
        assert!(main.shows("Only Mail.") && listed(&main) == 3);
        // The issue leaves the list; its details stay.
        log.tells(Ok(Vec::new()));
        main.click("search-issues").type_text("nothing has this");
        assert!(main.shows("nothing-matches") && main.shows("close-details"));
        main.press("escape");
        assert!(!main.shows("close-details"));
        main.click("clear-filter").click("row-3");
        assert!(main.shows("close-details") && !main.shows("only-shown-app"), "it names no program");
        main.press("escape");
        assert!(!main.shows("close-details") && main.has_keyboard());
        main.press("up");
        assert!(main.shows("close-details"), "the list has the keyboard again");
    }

    /// The page in a window of this size, scrolled only so far that the first issue is in sight. No details are open.
    fn shows_the_first(main: &Page, width: f32, height: f32) {
        // So high that the whole page has room and stands at its top again.
        main.press("escape").resize(width, 1600.0);
        let high = |main: &Page| main.bounds("issues-all").unwrap().size.height;
        let first = main.bounds("row-1").unwrap().bottom() - main.bounds("issues-all").unwrap().top();
        main.resize(width, height);
        let below = f32::from(first - high(main)).max(0.0);
        main.point_at("issues-all", 0.0, 6.0 - f32::from(high(main)) / 2.0);
        main.scroll_here(0.0, -below.ceil(), gpui::Modifiers::default());
        assert!(in_sight(main, "row-1") && !in_sight(main, "close-details"), "at {width}");
    }

    fn in_sight(main: &Page, name: &str) -> bool {
        let page = main.bounds("issues-all").unwrap();
        main.bounds(name)
            .is_some_and(|it| it.top() >= page.top() && it.bottom() <= page.bottom())
    }

    /// Below the list the details can be out of sight, and then a choice would seem to do nothing.
    #[gpui::test]
    fn in_a_narrow_window_a_chosen_issue_brings_its_details_in_sight(cx: &mut TestAppContext) {
        let (_stage, main, _) = page_with_three(cx);
        for (width, height) in [(1024.0, 768.0), (900.0, 600.0)] {
            shows_the_first(&main, width, height);
            main.click("row-1");
            assert!(in_sight(&main, "close-details") && in_sight(&main, "row-1"), "a click at {width}");
            shows_the_first(&main, width, height);
            let before = main.bounds("search-issues");
            main.press("down up");
            assert!(before.is_some());
            assert_eq!(main.bounds("search-issues"), before, "the arrow keys move no list at {width}");
            assert!(!in_sight(&main, "close-details"), "at {width}");
            main.press("enter");
            assert!(in_sight(&main, "close-details") && in_sight(&main, "row-1"), "Enter at {width}");
        }
        // Beside the list the details begin where it begins.
        shows_the_first(&main, 1200.0, 600.0);
        let before = main.bounds("search-issues");
        main.click("row-1");
        assert!(before.is_some());
        assert_eq!(main.bounds("search-issues"), before, "beside the list nothing moves");
    }

    /// Only on this branch: which message stands over the first issue.
    #[gpui::test]
    fn look_which_message_stands_there(cx: &mut TestAppContext) {
        let (stage, main, _) = page_with_three(cx);
        shows_the_first(&main, 900.0, 600.0);
        main.scroll_here(0.0, -2_000.0, gpui::Modifiers::default());
        println!("LOOK the row {:?}", main.bounds("row-1"));
        let tell = |when: &str| {
            for n in 1..6 {
                println!("LOOK {when}: message {n} {:?}", main.bounds(&format!("notice-card-{n}")));
            }
        };
        tell("now");
        stage.later(std::time::Duration::from_secs(60));
        tell("a minute later");
    }

    /// After the first click another issue stands under the pointer.
    #[gpui::test]
    fn a_double_click_shows_the_issue_that_was_clicked(cx: &mut TestAppContext) {
        let (stage, main, _) = page_with_three(cx);
        shows_the_first(&main, 900.0, 600.0);
        let row = main.bounds("row-1").unwrap();
        // The page stands one row above its end.
        main.scroll_here(0.0, -2_000.0, gpui::Modifiers::default());
        main.scroll_here(0.0, row.size.height.into(), gpui::Modifiers::default());
        assert!(in_sight(&main, "row-1"));
        // Its left part: over the right one a message can stand.
        let at = main.bounds("row-1").unwrap().origin + point(px(100.0), row.size.height / 2.0);
        main.click_at(at);
        assert!(main.bounds("row-2").unwrap().contains(&at), "the second issue stands there now");
        main.click_again_at(at);
        // "Copy" stands further down in the details.
        main.resize(900.0, 1600.0).click("copy-shown-issue");
        assert!(copied(&stage).starts_with("App crash: Mail quit\n"));
    }

    #[gpui::test]
    fn the_menu_of_a_row_does_the_same(cx: &mut TestAppContext) {
        let (stage, main, _) = page_with_three(cx);
        main.click_other("row-2").click("copy-issue");
        assert!(copied(&stage).starts_with("App not responding: Mail hangs\n"));
        main.click_other("row-2").click("only-kind");
        assert!(main.shows("Only App not responding.") && listed(&main) == 2);
        main.click("clear-filter");
        main.click_other("row-2").click("only-app");
        assert!(main.shows("Only Mail.") && listed(&main) == 3);
        main.click("clear-filter");
        main.click_other("row-3");
        assert!(main.shows("only-kind") && !main.shows("only-app"));
    }

    /// The search has the system's own words; nothing goes out before the click.
    #[gpui::test]
    fn the_web_is_searched_for_what_the_system_said(cx: &mut TestAppContext) {
        let (stage, main, _) = page_with_three(cx);
        let sent = || stage.opened();
        main.click("row-1").click("search-shown-issue");
        let page = opened(&stage);
        assert!(page.shows("About Mail"), "the short name, not the whole text");
        stage.until("the agent cleaned it", || page.shows("search-for"));
        assert_eq!(sent(), None);
        page.click("search-go");
        stage.until("it is closed", || dialog(&stage).is_none());
        let url = sent().unwrap();
        assert!(url.contains("Mail+quit") && url.contains("system+said"), "{url}");
        main.click_other("row-3").click("search-issue");
        let page = opened(&stage);
        assert!(page.shows("About The Mac shut down"));
        page.press("escape");
        stage.until("it is closed", || dialog(&stage).is_none());
        assert_eq!(sent().unwrap(), url);
    }

    #[gpui::test]
    fn the_issues_are_saved_where_the_person_says(cx: &mut TestAppContext) {
        let old = logged(10 * DAY, IssueKind::DiskError, "", "A disk error");
        let (stage, main) = page(cx, vec![Made::new(LOGS[0], [three(), vec![old]].concat())]);
        reads(&stage, &main);
        main.click("dismiss").click("range-7");
        stage.until("the answer is there", || main.shows("row-3") && !main.shows("row-5"));
        main.click("export-issues");
        stage.until("the dialog is open", || stage.cx.did_prompt_for_new_path());
        stage.cx.simulate_new_path_selection(|_| None);
        stage.until("another can be opened", || {
            main.click("export-issues");
            stage.cx.did_prompt_for_new_path()
        });
        assert!(!main.shows("issues-say"), "a closed dialog needs no words");
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let file = tmp.path().join("issues.jsonl");
        let to = file.clone();
        stage.cx.simulate_new_path_selection(move |_| Some(to));
        stage.until("the page says where", || main.shows("issues-say"));
        let lines = || std::fs::read_to_string(&file).unwrap().lines().count();
        assert_eq!(lines(), 3, "those of the chosen days");
        let saved = |n: u8| format!("Saved {n}\u{a0}issues to {}", file.display());
        assert!(main.shows(&saved(3)), "all 7 days were read");
        // The first read went back a week, and 14 days are to be saved.
        main.click("range-14");
        stage.until("the old one is there", || main.shows("row-5"));
        main.click("export-issues");
        stage.until("the dialog is open", || stage.cx.did_prompt_for_new_path());
        let to = file.clone();
        stage.cx.simulate_new_path_selection(move |_| Some(to));
        let more = format!(
            "There may be more. {}: not all of this time was read, or the log does not go back that far.",
            LOGS[0].label()
        );
        stage.until("it is said", || main.shows(&format!("{}. {more}", saved(4))));
        assert_eq!(lines(), 5, "the last line says it too");
    }

    /// Whoever looks closer at some days goes on with them when the next answer is about the same days.
    #[gpui::test]
    fn a_closer_look_at_some_days_stays(cx: &mut TestAppContext) {
        use super::super::log::Log;
        use dyno_core::time::HOUR;
        let stage = Stage::new(cx);
        let read = stage.cx.update(Asked::<Days>::kept);
        let answers = |answer| stage.cx.update(|cx| read.update(cx, |read, cx| read.answer(Ok(answer), cx)));
        stage.cx.update(|cx| read.update(cx, |read, cx| read.ask(Days(14), cx)));
        stage.until("the agent answered", || stage.cx.read(|cx| read.read(cx).current(cx).is_ok()));
        answers(super::whole(&[]));
        let mut cx = stage.cx.clone();
        let window = cx.add_window(Log::new);
        let axis = window.read_with(&cx, |log, _| log.axis.clone()).unwrap();
        let seen = || stage.cx.read(|cx| axis.read(cx).seen());
        let all = seen();
        let closer = (all.0 + 2.0 * DAY as f64, all.0 + 4.0 * DAY as f64);
        axis.update(&mut cx, |axis, _| axis.show(closer.0, closer.1));
        assert_eq!(seen(), closer);
        answers(super::whole(&[super::crash(super::NOW - HOUR, "Mail")]));
        cx.run_until_parked();
        assert_eq!(seen(), closer, "the same days");
        // Other days are seen whole.
        let mut week = super::whole(&[]);
        week.daily.drain(..7);
        answers(week);
        cx.run_until_parked();
        assert_eq!(seen(), (all.0 + 7.0 * DAY as f64, all.1));
    }

    /// The page with these programs. The agent isn't asked again until the clock moves.
    fn page_with_programs(cx: &TestAppContext, items: Vec<dyno_core::unusual::UnusualItem>) -> (Stage, Page) {
        let (stage, main) = page(cx, Vec::new());
        main.click("tab-programs");
        stage.until("the agent answered", || main.shows("forget-programs"));
        stage
            .cx
            .update(|cx| Asked::<Programs>::kept(cx).update(cx, |read, cx| read.answer(Ok(programs(items)), cx)));
        (stage, main)
    }

    #[gpui::test]
    fn a_new_program_is_shown_with_what_can_be_done(cx: &mut TestAppContext) {
        let mut hidden = super::program("hidden");
        hidden.exe = None;
        let (stage, main) = page_with_programs(cx, vec![super::program("tool"), hidden]);
        assert!(main.shows("Watching 40\u{a0}known programs.") && main.shows("2\u{a0}new or unusual programs"));
        assert!(!main.shows("read-logs"), "it is about the logs");
        main.click("row-0");
        assert!(main.shows("copy-shown-path") && main.shows("It is not signed by any publisher."));
        assert!(main.shows("Dyno never ends or removes a program because of what is shown here."));
        main.click("copy-shown-path");
        assert_eq!(copied(&stage), "/made/up/tool");
        main.click("search-shown-program");
        let page = opened(&stage);
        assert!(page.shows("About tool"));
        page.press("escape");
        stage.until("it is closed", || dialog(&stage).is_none());
        main.press("escape");
        assert!(!main.shows("copy-shown-path"));
        main.click_other("row-0").click("copy-path");
        assert_eq!(copied(&stage), "/made/up/tool");
        main.click_other("row-0").click("search-program");
        opened(&stage).press("escape");
        stage.until("it is closed", || dialog(&stage).is_none());
        // Without a path there is nothing to copy and no file to read.
        main.click_other("row-1");
        assert!(main.shows("show-program") && !main.shows("copy-path") && !main.shows("hash-program"));
        main.click("show-program");
        assert!(main.shows("close-details") && !main.shows("copy-shown-path") && !main.shows("hash-shown-program"));
        assert_eq!(stage.opened(), None);
    }

    /// The button and the entry of the menu take the file of their own program.
    #[gpui::test]
    fn the_hash_is_that_of_the_programs_file(cx: &mut TestAppContext) {
        const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let made = |name: &str, holds: &str| {
            let file = tmp.path().join(name);
            std::fs::write(&file, holds).unwrap();
            let mut item = super::program(name);
            item.exe = Some(file.to_str().unwrap().into());
            item
        };
        let (stage, main) = page_with_programs(cx, vec![made("other", "abcd"), made("tool", "abc")]);
        let hashes = |from: &str| {
            let page = opened(&stage);
            stage.until("the hash is there", || page.shows("hash-copy"));
            page.click("hash-copy");
            assert_eq!(copied(&stage), ABC, "{from}");
            page.press("escape");
            stage.until("it is closed", || dialog(&stage).is_none());
        };
        main.click_other("row-1").click("copy-path");
        main.click_other("row-1").click("hash-program");
        hashes("the menu");
        main.click("row-1").click("copy-shown-path").click("hash-shown-program");
        hashes("the button");
        assert_eq!(stage.opened(), None);
    }

    // clock: data — the windows' clock stands still until the test moves it
    #[gpui::test]
    fn dyno_forgets_the_programs_only_after_a_question(cx: &mut TestAppContext) {
        let (stage, main) = page_with_programs(cx, vec![super::program("tool")]);
        main.click("forget-programs");
        opened(&stage).press("escape");
        stage.until("it is closed", || dialog(&stage).is_none());
        assert!(main.shows("row-0") && !main.shows("programs-say"));
        main.click("forget-programs");
        opened(&stage).click("forget");
        stage.until("they are forgotten", || main.shows("programs-say"));
        assert!(main.shows("programs-learning") && !main.shows("row-0"));
        main.click("dismiss-programs");
        assert!(!main.shows("programs-say"));
        // The agent goes while the question is open.
        main.click("forget-programs");
        let question = opened(&stage);
        stage.agent_goes();
        question.click("forget");
        stage.until("the reason is there", || main.shows("programs-say"));
        assert!(!main.shows("Dyno forgot the programs it knew and starts learning again."));
        // Nobody could forget them.
        main.click("forget-programs");
        stage.later(Duration::from_millis(100));
        assert!(dialog(&stage).is_none());
    }

    #[gpui::test]
    fn a_day_folds_and_opens_again(cx: &mut TestAppContext) {
        let old = logged(3 * DAY, IssueKind::DiskError, "", "A disk error");
        let (stage, main) = page(
            cx,
            vec![Made::new(LOGS[0], vec![logged(0, IssueKind::AppCrash, "Mail", "Mail quit"), old])],
        );
        reads(&stage, &main);
        stage.until("both days are there", || listed(&main) == 4);
        main.click("row-0").press("left");
        assert_eq!(listed(&main), 3, "its issue is hidden, the other day stays");
        assert!(!main.shows("close-details"));
        main.press("right");
        assert_eq!(listed(&main), 4);
    }

    #[gpui::test]
    fn a_page_without_an_answer_says_why_and_asks_again(cx: &mut TestAppContext) {
        let (stage, main, _) = page_with_three(cx);
        let fails = |stage: &Stage| {
            stage.cx.update(|cx| {
                Asked::<Days>::kept(cx).update(cx, |read, cx| read.answer(Err(CommandError::internal("No list came.")), cx));
                Asked::<Programs>::kept(cx).update(cx, |read, cx| read.answer(Err(CommandError::internal("No programs came.")), cx));
            });
        };
        fails(&stage);
        assert!(main.shows("Try again") && main.shows("row-3"), "what was there stays");
        main.click("Try again");
        stage.until("the reason went", || !main.shows("Try again"));
        fails(&stage);
        main.click("tab-programs");
        assert!(main.shows("Try again"));
        main.click("Try again");
        stage.until("the reason went", || !main.shows("Try again") && main.shows("forget-programs"));
    }

    #[gpui::test]
    fn a_file_that_cannot_be_saved_is_said(cx: &mut TestAppContext) {
        let (stage, main, _) = page_with_three(cx);
        main.click("dismiss").click("export-issues");
        stage.until("the dialog is open", || stage.cx.did_prompt_for_new_path());
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let file = tmp.path().join("missing").join("issues.jsonl");
        stage.cx.simulate_new_path_selection(move |_| Some(file));
        stage.until("the reason is there", || main.shows("issues-say"));
        assert!(!main.shows("Saved 3\u{a0}issues"), "nothing was saved");
        // It can be tried again.
        main.click("export-issues");
        stage.until("the dialog is open again", || stage.cx.did_prompt_for_new_path());
        stage.cx.simulate_new_path_selection(|_| None);
    }

    #[gpui::test]
    fn watching_is_turned_on_in_the_settings(cx: &mut TestAppContext) {
        let (stage, main) = page(cx, Vec::new());
        main.click("tab-programs");
        stage.until("the agent answered", || main.shows("forget-programs"));
        let off = dyno_core::unusual::UnusualOverview {
            enabled: false,
            ..programs(vec![super::program("tool")])
        };
        stage
            .cx
            .update(|cx| Asked::<Programs>::kept(cx).update(cx, |read, cx| read.answer(Ok(off), cx)));
        assert!(main.shows("programs-off") && !main.shows("row-0") && !main.shows("forget-programs"));
        main.click("open-programs-settings");
        let settings = stage.window("settings");
        stage.until("the section is there", || settings.shows("Watch for new programs"));
    }
}
