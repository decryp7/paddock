//! The page in a window in memory, with made-up answers and with a real agent on a made-up computer.

use super::model::tests::report;
use super::Week;
use crate::app::tests::Stage;
use crate::data::Asked;
use crate::dto::CommandError;
use dyno_core::issues::Counted;
use dyno_core::metrics::Reading;
use dyno_core::report::WeeklyReport;
use gpui::test_support::Page;
use gpui::TestAppContext;

fn page(cx: &TestAppContext) -> (Stage, Page) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.resize(1200.0, 1800.0);
    main.click("reports");
    stage.until("the week is read", || main.shows("report-time") && !asks(&stage));
    (stage, main)
}

fn asks(stage: &Stage) -> bool {
    stage.cx.update(|cx| Asked::<Week>::kept(cx).read(cx).is_asking())
}

fn chosen(stage: &Stage) -> Option<Week> {
    stage.cx.update(|cx| Asked::<Week>::kept(cx).read(cx).chosen().copied())
}

fn answers(stage: &Stage, answer: Result<WeeklyReport, CommandError>) {
    stage.cx.update(|cx| {
        let asked = Asked::<Week>::kept(cx);
        asked.update(cx, |asked, cx| asked.answer(answer, cx));
    });
    stage.cx.run_until_parked();
}

#[gpui::test]
fn every_part_of_the_week_is_there(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    answers(&stage, Ok(report()));
    for part in [
        "Health score",
        "82",
        "+3 against the week before",
        "Studio was the busiest app.",
        "Health score over the week",
        "Busiest apps",
        "Only of the end.",
        "Drives",
        "Warning",
        "1 of 25\u{a0}alarms are listed, the newest first.",
        "The processor was slowed down for 4 minutes.",
    ] {
        assert!(main.shows(part), "{part}");
    }
    let calm = WeeklyReport {
        hardware: vec![],
        newest_alarms: vec![],
        alarms: Reading::Available(Counted::all(0)),
        score_trend: vec![],
        score: Reading::unavailable("No score."),
        ..report()
    };
    answers(&stage, Ok(calm.clone()));
    assert!(main.shows("No alarm was raised this week.") && main.shows("Not known") && main.shows("No score."));
    let unread = WeeklyReport {
        newest_alarms: vec![],
        alarms: Reading::unavailable("Not kept so long."),
        ..report()
    };
    answers(&stage, Ok(unread));
    assert!(main.shows("Whether there were alarms is not known. Not kept so long.") && !main.shows("No alarm was raised this week."));
    answers(&stage, Ok(calm));
    assert!(!main.shows("Hardware") && !main.shows("Health score over the week"));
}

/// The rows, as a person copies them.
#[gpui::test]
fn the_apps_and_the_drives_stand_in_their_own_tables(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    let only = |disks: bool| {
        let mut week = report();
        week.newest_alarms.clear();
        if disks {
            week.top_apps.clear();
        } else {
            week.disks.clear();
        }
        answers(&stage, Ok(week));
        main.click("row-0").press("secondary-c");
        let copied = stage.cx.read(|cx| cx.read_from_clipboard()).and_then(|c| c.text());
        copied.unwrap().replace('\u{a0}', " ")
    };
    assert_eq!(only(false), "Studio\t7.5 %\t2 GB");
    assert_eq!(only(true), "/Volumes/Archive\t640 GB of 4 TB\tFull in about 12 days");
}

/// The columns stay where they are and inside the page, whatever the length of a path.
#[gpui::test]
fn a_long_path_moves_no_column(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    let mut long = report();
    long.disks[0].disk = format!("/Volumes/{}/Archive", "a long name ".repeat(30));
    for width in [900.0, 1200.0] {
        main.resize(width, 1800.0);
        let places = |week: WeeklyReport| {
            answers(&stage, Ok(week));
            ["title-free", "title-forecast"].map(|name| main.bounds(name).unwrap())
        };
        let (short, long) = (places(report()), places(long.clone()));
        assert_eq!(short, long);
        assert!(long[1].right() <= gpui::px(width), "{long:?}");
    }
}

#[gpui::test]
fn an_empty_week_is_a_report_and_can_be_exported(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    let empty = WeeklyReport {
        nothing_to_report: true,
        hardware: vec![],
        crashes: Reading::unavailable("No log."),
        alarms: Reading::unavailable("Not kept so long."),
        ..report()
    };
    answers(&stage, Ok(empty));
    assert!(
        main.shows("nothing-to-report")
            && main.shows("crashes-not-known")
            && main.shows("alarms-not-known")
            && !main.shows("Memory in use")
    );
    main.click("export");
    assert!(main.shows("Markdown…"), "the button works");
}

/// The page and the week stay as they were, and an earlier answer never stands under another week.
#[gpui::test]
fn another_week_is_chosen_and_stays_chosen(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    assert!(main.shows("chosen-0"));
    main.click("week").click("entry-2");
    assert_eq!(chosen(&stage), Some(Week(2)));
    stage.until("it is read", || !asks(&stage));
    // The agent of this test has nothing from then.
    assert!(main.shows("nothing-to-report"));
    main.click("dashboard").click("reports");
    assert_eq!(chosen(&stage), Some(Week(2)));
    assert!(main.shows("chosen-2"), "the choice names the same week");
    assert!(main.shows("nothing-to-report"), "it stands there until the new answer comes");
    stage.until("it is read again", || !asks(&stage));
    main.click("week").click("entry-2");
    assert!(!asks(&stage), "it is the same week");
    let held = stage.agent.shared();
    let holds = held.core.lock().unwrap();
    main.click("read-report");
    assert!(asks(&stage), "so a reading is seen here");
    drop(holds);
    stage.until("it is read", || !asks(&stage));
}

/// The person has gone on to another week before the first one came.
#[gpui::test]
fn a_slow_answer_does_not_take_the_place_of_the_chosen_week(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    let choose = |ago: u32| {
        stage.cx.update(|cx| {
            let asked = Asked::<Week>::kept(cx);
            asked.update(cx, |asked, cx| asked.ask(Week(ago), cx));
        });
    };
    let held = stage.agent.shared();
    let holds = held.core.lock().unwrap();
    choose(3);
    choose(4);
    stage.cx.run_until_parked();
    assert!(main.shows("Export…") && asks(&stage));
    stage.meanwhile(&holds, || main.click_off("export"));
    assert!(!main.shows("Markdown…"), "what is there is of another week");
    drop(holds);
    stage.until("the week is read", || !asks(&stage));
    let to = stage.cx.update(|cx| {
        let asked = Asked::<Week>::kept(cx);
        let report = crate::pages::lines::answered(&asked, cx).unwrap();
        (dyno_agent::agent::now().since(report.to) + 1_000 * 3_600) / (7 * 24 * 3_600_000)
    });
    assert_eq!((chosen(&stage), to), (Some(Week(4)), 4));
}

#[gpui::test]
fn a_week_that_did_not_come_says_why_and_is_asked_again(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    answers(&stage, Err(CommandError::internal("The history is locked.")));
    assert!(main.shows("The history is locked."));
    main.click_off("export");
    assert!(!main.shows("Markdown…"), "nothing is exported that is not there");
    main.click("report-again");
    stage.until("it is read", || !main.shows("The history is locked."));
}

#[gpui::test]
fn the_week_is_saved_only_where_the_person_says(cx: &mut TestAppContext) {
    let (stage, main) = page(cx);
    main.click("export").click("Markdown…");
    stage.until("the system is asked where", || stage.cx.did_prompt_for_new_path());
    assert!(main.shows("Saving…"));
    main.click_off("export");
    assert!(!main.shows("Markdown…"), "one after the other");
    stage.chooses(|cx| cx.simulate_new_path_selection(|_| None));
    stage.until("nothing was saved", || main.shows("Export…"));
    assert!(!main.shows("file-saved") && !main.shows("file-refused"));

    let tmp = paddock_testkit::private_tempdir().unwrap();
    for (format, name, has) in [("Markdown…", "week.md", "# "), ("Web page…", "week.html", "<!doctype html>")] {
        let wanted = tmp.path().join(name);
        main.click("export").click(format);
        stage.until("the system is asked again", || stage.cx.did_prompt_for_new_path());
        stage.chooses(|cx| cx.simulate_new_path_selection(|_| Some(wanted.clone())));
        stage.until("it is said where it is", || main.shows("file-saved"));
        assert!(std::fs::read_to_string(&wanted).unwrap().contains(has), "{name}");
    }
    // The week that is saved is the one that is read.
    main.click("week").click("entry-2");
    stage.until("another week is read", || !asks(&stage));
    let earlier = tmp.path().join("earlier.md");
    main.click("export").click("Markdown…");
    stage.until("the system is asked again", || stage.cx.did_prompt_for_new_path());
    stage.chooses(|cx| cx.simulate_new_path_selection(|_| Some(earlier.clone())));
    stage.until("it is there", || main.shows("Export…") && earlier.exists());
    let days = |name| {
        let text = std::fs::read_to_string(tmp.path().join(name)).unwrap();
        text.lines().find(|line| line.contains(" to ")).unwrap().to_owned()
    };
    assert_ne!(days("earlier.md"), days("week.md"));

    main.click("export").click("Markdown…");
    stage.until("the system is asked again", || stage.cx.did_prompt_for_new_path());
    let nowhere = tmp.path().join("no-folder").join("week.md");
    stage.chooses(|cx| cx.simulate_new_path_selection(|_| Some(nowhere)));
    stage.until("it is said why not", || main.shows("file-refused"));
    let names: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names.len(), 3, "nothing else is written: {names:?}");
}
