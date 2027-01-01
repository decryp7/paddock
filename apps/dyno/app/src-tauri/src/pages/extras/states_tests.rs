//! What a tab shows for each state of an answer, and what its buttons do, in a window in memory. The answers are made up here where no
//! made-up tool can give them.

use super::apps::Usage;
use super::boot::Starts;
use super::files::Find;
use super::gpu::OnGpu;
use super::inventory::Installed;
use super::sleep::Awake;
use super::tests::{extras, SAYS};
use crate::app::tests::Stage;
use crate::data::{Asked, Question};
use crate::testrig::Tools;
use dyno_core::extras::boot::{BootReport, BootRow, BootStep};
use dyno_core::extras::changes::{Change, ChangeKind};
use dyno_core::extras::gpu::GpuReport;
use dyno_core::extras::maintenance::Weekday;
use dyno_core::extras::sleep::{SleepReport, WakeLog};
use dyno_core::extras::usage::{AppUsageRow, UsageReport};
use dyno_core::jobs::JobKind;
use dyno_core::metrics::Reading;
use dyno_core::process::ListOrReason;
use dyno_core::read_via::{NextStep, ReadVia};
use dyno_core::time::{Timestamp, DAY};
use gpui::test_support::Page;
use gpui::{px, TestAppContext};

/// Puts this answer where the agent's one was.
fn answers<Q: Question>(stage: &Stage, answer: Q::Answer) {
    stage.cx.update(|cx| {
        Asked::<Q>::kept(cx).update(cx, |read, cx| read.answer(Ok(answer), cx));
    });
    stage.cx.run_until_parked();
}

fn jobs(stage: &Stage, kind: JobKind) -> usize {
    stage
        .agent
        .shared()
        .jobs
        .statuses()
        .iter()
        .filter(|j| j.kind == kind.slug())
        .count()
}

/// Waits until nobody reads any more: a job that still runs would outlive the test.
fn ends(stage: &Stage) {
    stage.until("every reading has ended", || {
        stage.cx.update(|cx| {
            ![
                Asked::<Awake>::kept(cx).read(cx).is_asking(),
                Asked::<Starts>::kept(cx).read(cx).is_asking(),
                Asked::<Usage>::kept(cx).read(cx).is_asking(),
                Asked::<OnGpu>::kept(cx).read(cx).is_asking(),
                Asked::<Installed>::kept(cx).read(cx).is_asking(),
                Asked::<Find>::kept(cx).read(cx).is_asking(),
            ]
            .contains(&true)
        })
    });
}

fn now() -> Timestamp {
    Timestamp(jiff::Timestamp::now().as_millisecond())
}

/// Some of these run a program of the system, so none does before the person wants to see it (613).
#[gpui::test]
fn no_tab_reads_before_it_is_opened(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    stage.until("the changes are read", || main.shows("no-changes"));
    let asked = || {
        stage.cx.update(|cx| {
            [
                Asked::<Awake>::kept(cx).read(cx).chosen().is_some(),
                Asked::<Starts>::kept(cx).read(cx).chosen().is_some(),
                Asked::<Usage>::kept(cx).read(cx).chosen().is_some(),
                Asked::<OnGpu>::kept(cx).read(cx).chosen().is_some(),
                Asked::<Installed>::kept(cx).read(cx).chosen().is_some(),
                Asked::<Find>::kept(cx).read(cx).chosen().is_some(),
            ]
        })
    };
    assert_eq!(asked(), [false; 6]);
    for (n, tab) in ["tab-sleep", "tab-boot", "tab-apps", "tab-gpu", "tab-inventory"]
        .into_iter()
        .enumerate()
    {
        main.click(tab);
        let so_far: [bool; 6] = std::array::from_fn(|i| i <= n);
        assert_eq!(asked(), so_far, "{tab}");
    }
    main.click("tab-files");
    assert!(!asked()[5], "a search needs a folder");
    ends(&stage);
}

/// 24 hours, 3 days or 7 days, and "Read again" (613, 637).
#[gpui::test]
fn the_changes_go_as_far_back_as_the_person_wants(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    stage.until("the changes are read", || main.shows("no-changes"));
    let change = |back: i64| Change {
        at: Timestamp(now().millis() - back),
        kind: ChangeKind::Installed,
        title: format!("Installed {back}"),
        detail: String::new(),
    };
    let puts = |changes: &[Change]| {
        let shared = stage.agent.shared();
        shared.core.lock().unwrap().store.put_changes(changes, now()).unwrap();
    };
    puts(&[change(60_000), change(2 * DAY), change(5 * DAY)]);
    main.click("read-changes");
    // Each day has a heading of its own.
    stage.until("two of them are there", || main.shows("row-3") && !main.shows("row-4"));
    main.click("7 days");
    stage.until("all are there", || main.shows("row-5"));
    main.click("24 hours");
    stage.until("only the newest is there", || main.shows("row-1") && !main.shows("row-2"));
}

/// Not known and none are two answers, and neither looks like the other (614).
#[gpui::test]
fn sleep_tells_none_from_not_known(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-sleep");
    stage.until("it is read", || main.shows("row-0"));
    let items = ListOrReason::Items {
        items: Vec::new(),
        truncated: false,
    };
    let none = SleepReport {
        at: now(),
        blockers: items,
        wakes: Reading::Available(WakeLog {
            events: Vec::new(),
            since: Some(now()),
        }),
        blockers_via: ReadVia::Local,
    };
    let seen = || ["no-blockers", "blockers-not-known", "no-wakes", "wakes-not-known"].map(|id| main.shows(id));
    answers::<Awake>(&stage, none.clone());
    assert_eq!(seen(), [true, false, true, false]);
    let unread = SleepReport {
        blockers: ListOrReason::Unavailable("The tool gave no answer.".into()),
        wakes: Reading::unavailable("The log is closed."),
        ..none
    };
    answers::<Awake>(&stage, unread);
    assert_eq!(seen(), [false, true, false, true]);
}

#[gpui::test]
fn the_start_up_says_what_is_missing(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-boot");
    stage.until("it is read", || main.shows("row-0"));
    let quick = BootReport {
        boots: vec![BootRow {
            at: now(),
            boot_secs: Some(14.0),
            ready_secs: None,
        }],
        slowest: Vec::new(),
        system: None,
        verdict: None,
        steps_unavailable: None,
    };
    let seen = || ["no-boots", "no-steps", "nothing-slow", "row-0"].map(|id| main.shows(id));
    answers::<Starts>(&stage, quick.clone());
    assert_eq!(seen(), [false, false, true, false]);
    let why = Some("Only an administrator sees the steps.".to_owned());
    let unread = BootReport {
        steps_unavailable: why.clone(),
        ..quick.clone()
    };
    answers::<Starts>(&stage, unread);
    assert_eq!(seen(), [false, true, false, false]);
    let slow = BootReport {
        slowest: vec![BootStep {
            name: "network".into(),
            secs: 9.0,
        }],
        ..quick.clone()
    };
    answers::<Starts>(&stage, slow);
    assert_eq!(seen(), [false, false, false, true]);
    let nothing = BootReport {
        boots: Vec::new(),
        steps_unavailable: why,
        ..quick
    };
    answers::<Starts>(&stage, nothing);
    assert_eq!(seen(), [true, false, false, false]);
}

#[gpui::test]
fn the_apps_say_what_could_not_be_measured(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-apps");
    stage.until("it is read", || main.shows("apps-time"));
    let app = AppUsageRow {
        app: "Player".into(),
        bytes_in: None,
        bytes_out: None,
        energy_impact: Some(3.0),
    };
    let no = |why: &str| Some(why.to_owned());
    let energy = UsageReport {
        apps: vec![app],
        network_unavailable: no("The tool gave no answer."),
        ..UsageReport::default()
    };
    let seen = || ["no-network", "no-energy", "no-apps", "row-0", "title-received", "title-energy"].map(|id| main.shows(id));
    answers::<Usage>(&stage, energy.clone());
    assert_eq!(seen(), [true, false, false, true, false, true]);
    answers::<Usage>(&stage, UsageReport::default());
    assert_eq!(
        seen(),
        [false, false, true, false, false, false],
        "measured, and nobody used anything"
    );
    let neither = UsageReport {
        apps: Vec::new(),
        energy_unavailable: no("This computer has no such number."),
        ..energy
    };
    answers::<Usage>(&stage, neither);
    assert_eq!(seen(), [true, true, false, false, false, false], "not known is not none");
}

#[gpui::test]
fn a_graphics_chip_that_nobody_uses_is_not_one_that_nobody_could_read(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-gpu");
    stage.until("it is read", || main.shows("row-0"));
    let idle = GpuReport {
        processes: Vec::new(),
        left_out: 0,
        source: Some("nvidia-smi pmon".into()),
        unavailable: None,
    };
    let seen = || ["no-gpu", "gpu-not-known", "row-0"].map(|id| main.shows(id));
    answers::<OnGpu>(&stage, idle.clone());
    assert_eq!(seen(), [true, false, false]);
    assert!(!main.shows("gpu-left-out"));
    let odd = GpuReport {
        left_out: 1,
        ..idle.clone()
    };
    answers::<OnGpu>(&stage, odd);
    assert!(main.shows("gpu-left-out") && !main.shows("no-gpu"));
    let unread = GpuReport {
        unavailable: Some("The tool gave no answer.".into()),
        ..idle
    };
    answers::<OnGpu>(&stage, unread);
    assert_eq!(seen(), [false, true, false]);
}

/// Each reason has its own way out (610).
#[gpui::test]
fn the_line_about_the_helper_leads_to_its_settings_or_reads_again(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-sleep");
    stage.until("it is read", || main.shows("row-0"));
    let real = || jobs(&stage, JobKind::SleepBlockers);
    let report = |via| SleepReport {
        at: now(),
        blockers: ListOrReason::Unavailable("Only an administrator sees it.".into()),
        wakes: Reading::unavailable("Why."),
        blockers_via: via,
    };
    let repair = ReadVia::Unavailable {
        reason: "The helper gave no answer.".into(),
        next: Some(NextStep::OpenSettings("helper".into())),
    };
    for (via, label) in [
        (
            ReadVia::needs_admin("Only an administrator sees it"),
            "Turn on administrator readings",
        ),
        (ReadVia::needs_update("The helper is too old"), "Update the helper"),
        (repair, "Open helper settings"),
    ] {
        answers::<Awake>(&stage, report(via));
        let before = real();
        main.click(label);
        stage.rests();
        let settings = stage.window("settings");
        stage.until("its settings are there", || settings.shows("Not available here"));
        assert_eq!(real(), before, "{label} reads nothing");
        settings.vanish();
    }
    answers::<Awake>(&stage, report(ReadVia::retry("The helper gave no answer")));
    main.click("sleep-source-step");
    stage.until("it is read again", || main.shows("row-0") && !main.shows("sleep-source-step"));
    answers::<Awake>(&stage, report(ReadVia::Helper));
    assert!(main.shows("sleep-source-helper"));
}

/// The button reads once more in each tab (637).
#[gpui::test]
fn read_again_works_in_each_tab(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    let tools = Tools::new(SAYS);
    stage.agent.tools("linux", tools.clone());
    main.click("tab-sleep");
    stage.until("it is read", || main.shows("row-0"));
    let two = "WHO UID USER PID COMM WHAT WHY MODE\nPlayer 1000 sam 2210 player sleep Playing audio block\nCopy 1000 sam 2211 copy sleep \
               Copying files block\n";
    tools.says_now("systemd-inhibit", two);
    main.click("read-sleep");
    stage.until("the second one is there", || main.shows("2\u{a0}programs"));

    main.click("tab-gpu");
    stage.until("it is read", || main.shows("row-0"));
    let two = "# gpu pid type sm mem enc dec fb command\n0 7 G 10 2 - - 50 player\n0 8 G 5 2 - - 50 plotter\n";
    tools.says_now("nvidia-smi", two);
    main.click("read-gpu");
    stage.until("the second one is there", || main.shows("row-1"));

    main.click("tab-apps");
    stage.until("it is read", || main.shows("apps-time"));
    let before = jobs(&stage, JobKind::AppUsage);
    main.click("read-apps");
    stage.until("it was read again", || jobs(&stage, JobKind::AppUsage) == before + 1);
    ends(&stage);
}

/// The report as JSON, one at a time, and a refusal is said (615).
#[gpui::test]
fn the_report_is_saved_as_json_or_says_why_not(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-inventory");
    stage.until("the list is read", || main.shows("3\u{a0}programs"));
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let saves = |to: std::path::PathBuf| {
        main.click("export").click("JSON (for other tools)");
        stage.until("the system is asked where", || stage.cx.did_prompt_for_new_path());
        main.click_off("export");
        assert!(!main.shows("JSON (for other tools)"), "one is being saved");
        stage.chooses(|cx| cx.simulate_new_path_selection(|_| Some(to)));
    };
    saves(tmp.path().join("no-such-folder").join("software.json"));
    stage.until("it is said why not", || main.shows("file-refused"));
    assert!(!main.shows("file-saved") && main.shows("Export report…"));
    let wanted = tmp.path().join("software.json");
    saves(wanted.clone());
    stage.until("it is said where it is", || main.shows("file-saved"));
    assert!(!main.shows("file-refused"));
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(wanted).unwrap()).unwrap();
    assert!(saved.to_string().contains("plotter"), "{saved}");
}

#[gpui::test]
fn the_software_is_found_by_its_publisher_and_its_version(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    let list = "bash\t5.2-1\tShell People\nplayer\t1.0\tMade-up Studio\nplotter\t2.4\tMade-up Studio\n";
    stage.agent.tools("linux", Tools::new([("dpkg-query", list)]));
    main.click("tab-inventory");
    stage.until("the list is read", || main.shows("3\u{a0}programs"));
    for (words, found) in [("studio", "2 of 3\u{a0}programs"), ("5.2", "1 of 3\u{a0}programs")] {
        main.click("search-software").press("secondary-a backspace").type_text(words);
        assert!(main.shows(found), "{words}");
    }
}

/// The last of many programs is reached in a small window, and no button is cut (606).
#[gpui::test]
fn a_long_list_fits_a_small_window(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    let many: String = (0..200).map(|n| format!("program-{n:03}\t1.{n}\n")).collect();
    stage.agent.tools("linux", Tools::new([("dpkg-query", many.as_str())]));
    main.resize(900.0, 600.0);
    main.click("tab-inventory");
    stage.until("the list is read", || main.shows("200\u{a0}programs"));
    let inside = |main: &Page, name: &str| {
        let at = main.bounds(name).unwrap();
        assert!(at.right() <= px(900.0) && at.bottom() <= px(600.0), "{name}: {at:?}");
    };
    for button in ["tab-maintenance", "read-software", "export"] {
        inside(&main, button);
    }
    assert!(!main.shows("row-199"));
    main.click("row-0").press("end");
    inside(&main, "row-199");
}

/// Choosing what is chosen already is no reason to read a whole folder once more (616).
#[gpui::test]
fn the_same_choice_searches_nothing_again(cx: &mut TestAppContext) {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let (stage, main) = extras(cx);
    main.click("tab-files").click("choose-folder");
    stage.until("the system is asked for a folder", || stage.cx.did_prompt_for_paths());
    stage.chooses(|cx| cx.simulate_path_prompt_response(|_| Some(vec![tmp.path().to_path_buf()])));
    stage.until("it looked", || main.shows("no-files"));
    let is_asking = || stage.cx.update(|cx| Asked::<Find>::kept(cx).read(cx).is_asking());
    for same in ["Both", "100 MB"] {
        main.click(same);
        assert!(!is_asking(), "{same}");
    }
    assert_eq!(jobs(&stage, JobKind::FindFiles), 1);
    main.click("Copies");
    stage.until("another search began", || jobs(&stage, JobKind::FindFiles) == 2);
    ends(&stage);
}

/// Days, both times and a second window, compared with all that is saved (616, 637).
#[gpui::test]
fn each_part_of_a_window_is_saved(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    let saved = || stage.agent.shared().core.lock().unwrap().settings.maintenance.clone();
    main.click("tab-maintenance");
    stage.until("the windows are read", || main.shows("only-in-windows"));
    main.click("only-in-windows").click("add-window");
    main.click("Mon-0").click("Sun-0");
    main.click("to-0").press("secondary-a backspace").type_text("4:45");
    main.click("from-1").press("secondary-a backspace").type_text("23:15");
    main.click("save-windows");
    stage.until("they are saved", || saved().enabled);
    let windows = saved().windows;
    use Weekday::{Fri, Mon, Sun, Thu, Tue, Wed};
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].days, [Tue, Wed, Thu, Fri, Sun]);
    assert_eq!((windows[0].start_minute, windows[0].end_minute), (22 * 60, 4 * 60 + 45));
    assert_eq!(windows[1].days, [Mon, Tue, Wed, Thu, Fri]);
    assert_eq!((windows[1].start_minute, windows[1].end_minute), (23 * 60 + 15, 2 * 60));
    // The other one stays, with its own times in the fields. The times came back in full ("04:45"), so these are new
    // windows with numbers of their own.
    stage.until("the page has them", || main.shows("remove-window-2"));
    main.click("remove-window-2").click("save-windows");
    stage.until("one is gone", || saved().windows.len() == 1);
    assert_eq!(saved().windows[0], windows[1]);
    assert!(saved().enabled && main.shows("from-3") && !main.shows("from-2"));
}

/// Windows that nobody could read are not "no windows": there is nothing to change or to save (616).
#[gpui::test]
fn without_the_settings_there_are_no_windows_to_change(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    stage.until("the changes are read", || main.shows("no-changes"));
    stage.agent_goes();
    main.click("tab-maintenance");
    stage.until("the tab says why, with a way out", || main.shows("Try again"));
    assert!(!main.shows("only-in-windows") && !main.shows("save-windows"));
    stage.next_agent();
    stage.until("the windows are read", || main.shows("only-in-windows"));
}
