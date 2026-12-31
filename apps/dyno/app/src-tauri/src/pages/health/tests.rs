//! The page in a window in memory, with made-up answers and with a real agent on a made-up computer.

use super::model::tests::{all, starts};
use super::{LastDays, Now, Startup};
use crate::app::tests::Stage;
use crate::data::{Asked, Question};
use crate::dto::CommandError;
use crate::pages::earlier::tests::{failed, taken};
use crate::pages::earlier::Before;
use crate::pages::lines::answered;
use dyno_core::health::{Grade, HealthReason, HealthReport, NotChecked, NotCheckedKind, Severity};
use dyno_core::metrics::Reading;
use dyno_core::old_history::{OldHistory, SwitchedOff};
use dyno_core::ports::PlatformError;
use dyno_core::read_via::ReadVia;
use dyno_core::time::Timestamp;
use dyno_platform::fake::FakeOp;
use gpui::table::Rows;
use gpui::test_support::Page;
use gpui::{AppContext, TestAppContext};

/// The page of an agent that knows these start-up items. Each stands for one of the system when its name says so.
fn page(cx: &TestAppContext, items: &[&str]) -> (Stage, Page) {
    let stage = Stage::new(cx);
    let of_the_system = if cfg!(windows) { r"C:\Windows\x.exe" } else { "/usr/libexec/x" };
    let items: Vec<_> = items
        .iter()
        .map(|name| {
            let mut item = starts(name);
            item.exe = name.starts_with("system").then(|| of_the_system.into());
            item
        })
        .collect();
    stage.agent.fake.with(|fake| fake.startup = items);
    let main = stage.main();
    main.resize(1500.0, 900.0);
    main.click("health");
    stage.until("everything has been answered", || {
        !asks::<Now>(&stage) && !asks::<LastDays>(&stage) && !asks::<Startup>(&stage)
    });
    (stage, main)
}

fn asks<Q: Question>(stage: &Stage) -> bool {
    stage.cx.update(|cx| Asked::<Q>::kept(cx).read(cx).is_asking())
}

fn answers<Q: Question>(stage: &Stage, answer: Result<Q::Answer, CommandError>) {
    stage.cx.update(|cx| {
        let asked = Asked::<Q>::kept(cx);
        asked.update(cx, |asked, cx| asked.answer(answer, cx));
    });
    stage.cx.run_until_parked();
}

fn report(reasons: usize) -> HealthReport {
    let reason = |n: usize| HealthReason {
        id: format!("reason-{n}"),
        title: format!("Reason {n}"),
        detail: format!("Detail {n}"),
        impact: 5,
        severity: Severity::Warning,
        since: None,
    };
    HealthReport {
        at: Timestamp(0),
        facts_at: Timestamp(0),
        score: 61,
        grade: Grade::Fair,
        performance_score: 61,
        capped_by: None,
        reasons: (1..=reasons).map(reason).collect(),
        not_checked: vec![NotChecked {
            what: vec!["Pending updates".into()],
            why: "They did not answer.".into(),
            kind: NotCheckedKind::CouldNotRead,
        }],
    }
}

/// The dashboard shows three reasons, and this page shows all of them.
#[gpui::test]
fn the_number_has_all_its_reasons_and_says_what_was_not_checked(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, &[]);
    answers::<Now>(&stage, Ok(report(5)));
    for part in ["61", "Reason 1", "Reason 5", "Pending updates", "They did not answer."] {
        assert!(main.shows(part), "{part}");
    }
    // Without the last days the number stands all the same, and why nobody knows its change.
    answers::<LastDays>(&stage, Err(CommandError::internal("The history is locked.")));
    let words = "The change since last week is not known: The history is locked.";
    assert!(main.shows("Reason 5") && main.shows(words.trim_end_matches('.')));
}

/// It goes on in the next line. Before, it ran out of its column and was cut off in the middle of a word.
#[gpui::test]
fn a_long_reason_stands_whole_in_its_column(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, &[]);
    let long = "Battery: Replace in about 9 months (7 months to 11 months), and this name of it is longer than its column";
    let mut report = report(2);
    report.reasons[1].title = long.into();
    answers::<Now>(&stage, Ok(report));
    let place = |words: &str| main.bounds(words).expect("it is drawn");
    main.resize(1024.0, 768.0);
    assert!(place(long).right() < place("Start-up items").left(), "{:?}", place(long));
    // A short one stands beside its badge, as before.
    assert!(place("Reason 1").left() > place(long).left(), "{:?}", place("Reason 1"));
}

#[gpui::test]
fn a_long_reason_goes_on_in_the_next_line(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, &[]);
    let long = "Battery: Replace in about 9 months (7 months to 11 months), or a little later if you use it less";
    let mut all = report(2);
    all.reasons[0].title = long.into();
    answers::<Now>(&stage, Ok(all));
    let height = |words: &str| main.bounds(words).unwrap().size.height;
    assert!(height(long) > height("Reason 2"));
}

#[gpui::test]
fn what_starts_stands_there_by_its_name(cx: &mut TestAppContext) {
    let (stage, _main) = page(cx, &["Notes", "Cloud", "Music"]);
    let names = stage.cx.update(|cx| {
        let entries = cx.new(super::Health::new).read(cx).entries.clone();
        let lines = entries.read(cx).rows();
        [0, 1, 2].map(|place| lines.text(place, "program", cx).to_string())
    });
    assert_eq!(names, ["Cloud", "Music", "Notes"]);
}

/// The agent hides them, the choice stays for the next visit, and no answer moves the switch.
#[gpui::test]
fn the_systems_own_are_hidden_and_the_choice_stays(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, &["system-a", "system-b", "Music"]);
    assert!(main.shows("row-2") && main.shows("Hide system entries (2)"));
    let switch = main.bounds("hide-system").unwrap();
    main.click("hide-system");
    stage.until("the shorter list is there", || !main.shows("row-1"));
    assert!(main.shows("row-0") && main.shows("Showing 1 of 3\u{a0}entries. 2 hidden."));
    main.click("dashboard").click("health");
    stage.until("it is read again", || !asks::<Startup>(&stage));
    assert!(main.shows("row-0") && !main.shows("row-1"));
    answers::<Now>(&stage, Ok(report(9)));
    assert_eq!(main.bounds("hide-system").unwrap(), switch, "it stays under the pointer");
    main.click("hide-system");
    stage.until("the whole list is there", || main.shows("row-2"));
}

#[gpui::test]
fn an_empty_list_says_whether_something_is_hidden(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, &[]);
    assert!(main.shows("nothing-starts"));
    answers::<Startup>(&stage, Ok(all(vec![], 3)));
    assert!(main.shows("all-hidden") && !main.shows("nothing-starts"));
}

/// The number and the list are read apart: one that failed leaves the other as it is.
#[gpui::test]
fn a_list_that_failed_says_why_and_is_asked_again(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, &["Music"]);
    answers::<Now>(&stage, Ok(report(1)));
    answers::<Startup>(&stage, Err(CommandError::internal("The registry is locked.")));
    assert!(main.shows("The registry is locked.") && main.shows("Reason 1"));
    main.click("read-startup");
    stage.until("it is read", || !main.shows("The registry is locked.") && main.shows("row-0"));
    assert!(
        stage.agent.fake.with(|fake| fake.startup_refreshes) > 0,
        "the system was asked anew"
    );
    answers::<Now>(&stage, Err(CommandError::internal("No measurement.")));
    assert!(main.shows("No measurement.") && main.shows("row-0"));
}

/// The page stays open, and an alarm lowers the number: the change beside it is the one to this number, not to the one of the last week's answer.
#[gpui::test]
fn the_change_belongs_to_the_number_that_stands_there(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, &[]);
    // The answer of the real agent, with other numbers.
    let mut week = stage.cx.update(|cx| {
        let days = Asked::<LastDays>::kept(cx);
        answered(&days, cx).cloned().unwrap()
    });
    (week.score, week.score_change) = (Reading::Available(88), Reading::Available(3));
    answers::<LastDays>(&stage, Ok(week));
    answers::<Now>(&stage, Ok(report(1)));
    assert!(main.shows("\u{2212}24 vs last week"));
}

/// 1.1.0 had a neutral note for it: nothing went wrong, and asking again brings the same.
#[gpui::test]
fn a_list_that_dyno_does_not_read_here_is_no_failure(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let fails = |e| stage.agent.fake.fail(FakeOp::StartupList, e);
    fails(PlatformError::Unsupported("Dyno does not read start-up items here.".into()));
    let main = stage.main();
    main.click("health");
    stage.until("it is said", || main.shows("Dyno does not read start-up items here."));
    assert!(!main.shows("startup-shows-again") && !main.shows("nothing-starts") && !main.shows("row-0"));
    // The same with a button when it failed.
    fails(PlatformError::Failed("The registry is locked.".into()));
    main.click("read-startup");
    stage.until("it can be asked again", || main.shows("startup-shows-again"));
}

/// Without the helper the reason stands once, with the button to turn it on. What else is missing stands below.
#[gpui::test]
fn what_could_not_be_read_is_said_once_with_what_helps(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, &[]);
    let mut part = all(vec![starts("Music")], 0);
    part.btm_via = ReadVia::needs_admin("login items need rights");
    let ReadVia::NeedsHelper { reason, .. } = &part.btm_via else {
        panic!()
    };
    part.unavailable = vec![reason.clone()];
    part.coverage = Some("Run keys and Startup folders.".into());
    answers::<Startup>(&stage, Ok(part.clone()));
    assert!(main.shows(reason) && main.shows("startup-step") && !main.shows("not-shown"));
    assert!(main.shows("Run keys and Startup folders."));
    part.unavailable.push("The tasks could not be read.".into());
    part.btm_via = ReadVia::Helper;
    answers::<Startup>(&stage, Ok(part));
    assert!(main.shows("not-shown") && main.shows("startup-helper") && !main.shows("startup-step"));
}

/// Lets the agent answer this, as if it had found it at its start, and asks it.
fn found(stage: &Stage, history: OldHistory) {
    stage.agent.shared().core.lock().unwrap().old_history = history;
    reads(stage);
}

fn reads(stage: &Stage) {
    stage.cx.update(|cx| Asked::<Before>::kept(cx).update(cx, Asked::again));
    stage.until("it is read", || !asks::<Before>(stage));
}

/// Who had planned wakes and devices learns that they are off or stayed behind, once.
#[gpui::test]
fn what_came_from_the_earlier_dyno_is_told_until_it_is_closed(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, &["Music"]);
    assert!(!main.shows("earlier-dyno"), "there was none");
    found(&stage, taken());
    assert!(main.shows("earlier-dyno"));
    for line in taken().to_tell() {
        assert!(main.shows(&format!("• {}", line.what)), "{line:?}");
    }
    // Who never opens this page learns of it on the dashboard.
    main.click("dashboard");
    let line = "Some things from the earlier Dyno are switched off or stayed behind.";
    assert!(main.shows(line) && !main.shows("earlier-dyno"));
    main.click("show-earlier").click("close-earlier");
    stage.until("it is gone", || !main.shows("earlier-dyno"));
    main.click("dashboard");
    assert!(!main.shows("earlier-line"));
    main.click("health");
    // The agent has noted it, also for its next start.
    assert!(stage.agent.shared().core.lock().unwrap().old_history.to_tell().is_empty());
    reads(&stage);
    assert!(!main.shows("earlier-dyno") && main.shows("row-0"));
}

/// A copy that failed says why and what to do. The agent tries again at each start and keeps no mark, so the program does until it ends.
#[gpui::test]
fn a_history_that_was_not_copied_says_why(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, &[]);
    found(&stage, failed());
    let next = "• Start the earlier Dyno once and quit it. Then start this one again.";
    assert!(main.shows("earlier-dyno") && main.shows(next));
    main.click("close-earlier");
    assert!(!main.shows("earlier-dyno"));
    main.click("dashboard");
    assert!(!main.shows("earlier-line"));
    main.click("health");
    stage.until("it is asked again", || !asks::<Before>(&stage));
    assert!(!main.shows("earlier-dyno"));
    // Another reason is news.
    found(
        &stage,
        OldHistory::NotKnown {
            why: "The folder is locked.".into(),
        },
    );
    assert!(main.shows("earlier-dyno"));
}

#[gpui::test]
fn what_nobody_knows_of_the_earlier_dyno_is_said(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    let shared = stage.agent.shared();
    // No answer comes before the test has one of its own.
    let held = shared.core.lock().unwrap();
    // The dashboard has asked already.
    stage
        .cx
        .update(|cx| Asked::<Before>::kept(cx).update(cx, |asked, cx| *asked = Asked::new(cx)));
    main.click("health");
    answers::<Before>(&stage, Err(CommandError::internal("The note is locked.")));
    assert!(main.shows("earlier-not-known") && !main.shows("earlier-dyno"));
    drop(held);
    main.click("earlier-again");
    stage.until("it is known", || !main.shows("earlier-not-known"));
}

/// Each button leads to the place that it names.
#[gpui::test]
fn what_is_set_again_has_a_button_to_its_place(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, &[]);
    let OldHistory::TakenOver(mut all) = taken() else { panic!() };
    all.files.switched_off = vec![SwitchedOff::StartAtLogin, SwitchedOff::SleepWhenIdle];
    all.files.lists_without_key = 1;
    found(&stage, OldHistory::TakenOver(all));
    let pages = [
        (
            "Power > Wake devices",
            "Wake computers on your network that are asleep or off, by sending them a Wake-on-LAN packet.",
        ),
        (
            "Power > Schedule",
            "Wake this computer at a time you choose, and then stay awake, wake other computers or run a job.",
        ),
        (
            "Power > Sleep and shut down",
            "Sleep, hibernate or shut down when you are away, with a warning and a Cancel first. Off until you turn it on.",
        ),
        ("IP lists", "add-list"),
        ("Alarms > Rules", "add-rule"),
    ];
    // Not by its words: the sidebar has an entry with the same ones.
    let goes = |name| {
        let button = format!("again-{name}");
        if !main.shows(&button) {
            main.scroll("again-Power > Wake devices", 0.0, -400.0);
        }
        main.click(&button);
    };
    for (name, there) in pages {
        goes(name);
        stage.until(name, || main.shows(there) && !main.shows("earlier-dyno"));
        main.click("health");
    }
    for (name, there) in [
        ("Settings > Start at login", "login-switch"),
        ("Settings > AI access", "ai-key-make"),
    ] {
        goes(name);
        let settings = stage.window("settings");
        stage.until(name, || settings.shows(there));
        settings.vanish();
    }
}
