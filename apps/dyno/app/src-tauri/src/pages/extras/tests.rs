//! What the tests of the tabs share, and the page in a window in memory with a real agent on a made-up computer.

use crate::app::tests::Stage;
use crate::data::{self, Asked};
use crate::pages::lines::{Group, Line};
use crate::testrig::Tools;
use dyno_core::disk::settings::RefreshOnOpen;
use dyno_core::extras::maintenance::{Weekday, Window as Hours};
use gpui::number::Region;
use gpui::test_support::Page;
use gpui::TestAppContext;

pub(in crate::pages) fn british() -> Region {
    Region::new("en-GB").unwrap()
}

/// With ordinary spaces.
pub(in crate::pages) fn plain(text: &str) -> String {
    text.replace(['\u{a0}', '\u{202f}'], " ")
}

pub(in crate::pages) fn line(line: &Line) -> String {
    let cells: Vec<_> = line.iter().map(|c| plain(c.says())).collect();
    cells.join(" | ")
}

/// The headings and the rows, as a person reads them.
pub(in crate::pages) fn said_by(groups: &[Group]) -> Vec<String> {
    let of = |g: &Group| {
        g.heading
            .iter()
            .map(|h| plain(h))
            .chain(g.lines.iter().map(line))
            .collect::<Vec<_>>()
    };
    groups.iter().flat_map(of).collect()
}

/// What the made-up programs of a made-up Linux computer say.
pub(super) const SAYS: [(&str, &str); 4] = [
    (
        "systemd-inhibit",
        "WHO UID USER PID COMM WHAT WHY MODE\nPlayer 1000 sam 2210 player sleep Playing audio block\n",
    ),
    (
        "systemd-analyze",
        "Startup finished in 3.2s (firmware) + 2.1s (loader) + 1.5s (kernel) + 9.7s (userspace) = 16.5s\n5.1s network.service\n",
    ),
    ("nvidia-smi", "# gpu pid type sm mem enc dec fb command\n0 7 G 10 2 - - 50 player\n"),
    ("dpkg-query", "bash\t5.2-1\nplayer\t1.0\nplotter\t2.4\n"),
];

/// The page on a computer where nothing of this one is asked.
pub(super) fn extras(cx: &TestAppContext) -> (Stage, Page) {
    let stage = Stage::new(cx);
    stage.agent.tools("linux", Tools::new(SAYS));
    let main = stage.main();
    main.resize(1200.0, 1000.0);
    main.click("extras");
    (stage, main)
}

#[gpui::test]
fn each_tab_shows_what_the_agent_found(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    stage.until("the changes are read", || main.shows("no-changes"));
    for (tab, parts) in [
        // What is read once says from when it is.
        ("tab-sleep", &["row-0", "read-sleep", "sleep-time"][..]),
        ("tab-boot", &["row-0", "read-boot", "boot-time"]),
        ("tab-apps", &["no-energy", "read-apps", "apps-time"]),
        ("tab-gpu", &["row-0", "read-gpu", "From nvidia-smi pmon.", "gpu-time"]),
        ("tab-files", &["no-folder", "choose-folder"]),
        ("tab-inventory", &["row-0", "3\u{a0}programs", "software-time"]),
        ("tab-maintenance", &["windows-now", "only-in-windows"]),
    ] {
        main.click(tab);
        stage.until(tab, || parts.iter().all(|part| main.shows(part)));
    }
}

/// The page doesn't jump when the person changes the tab.
#[gpui::test]
fn the_tables_are_as_wide_on_every_tab(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.resize(1920.0, 1080.0);
    let widths = ["tab-sleep", "tab-boot", "tab-gpu", "tab-inventory"].map(|tab| {
        main.click(tab);
        stage.until(tab, || main.shows("row-0") && !main.shows("table-loading"));
        f32::from(main.bounds("table").unwrap().size.width)
    });
    assert!(widths.iter().all(|width| (width - widths[0]).abs() < 1.0), "{widths:?}");
}

/// Without its program a tab says why, and what is there is shown.
#[gpui::test]
fn a_tab_whose_program_is_missing_says_why(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    stage.agent.tools("linux", Tools::new([]));
    for (tab, part) in [
        ("tab-sleep", "blockers-not-known"),
        ("tab-gpu", "gpu-not-known"),
        ("tab-inventory", "software-again"),
    ] {
        main.click(tab);
        stage.until(tab, || main.shows(part));
    }
}

#[gpui::test]
fn a_read_can_be_cancelled_and_asked_for_again(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    let (held, goes_on) = Tools::held(SAYS);
    stage.agent.tools("linux", held);
    main.click("tab-sleep");
    stage.until("the job is shown", || main.shows("Cancel"));
    let shared = stage.agent.shared();
    let job = || shared.jobs.start(&shared, dyno_core::jobs::JobSpec::SleepBlockers).unwrap().id;
    let first = job();
    main.click("Cancel");
    // A cancelled job is not joined any more.
    stage.until("the agent has heard of it", || job() != first);
    // A tool that runs is not ended: the agent stops as soon as it has answered.
    drop(goes_on);
    stage.until("it has ended", || main.shows("Try again"));
    assert!(!main.shows("Cancel") && !main.shows("row-0"));
    stage.agent.tools("linux", Tools::new(SAYS));
    main.click("Try again");
    stage.until("it is read", || main.shows("row-0"));
}

/// Another page in between, or another tab, starts nothing again.
#[gpui::test]
fn what_was_read_is_there_when_the_person_comes_back(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-inventory");
    stage.until("the list is read", || main.shows("3\u{a0}programs"));
    let is_read = || {
        stage
            .cx
            .update(|cx| Asked::<super::inventory::Installed>::kept(cx).read(cx).is_asking())
    };
    // From here on a reading takes until it is let go, so that a quick one can't hide.
    let (held, goes_on) = Tools::held(SAYS);
    stage.agent.tools("linux", held);
    main.click("dashboard").click("extras").click("tab-inventory");
    assert!(main.shows("3\u{a0}programs") && !is_read());
    main.click("read-software");
    assert!(is_read(), "so a reading is seen here");
    drop(goes_on);
    // With other tools the agent begins anew: it gives its saved list, and the page asks once more for the one of now.
    stage.until_later(std::time::Duration::from_secs(2), "it has ended", || !is_read());
}

/// Somebody removes a program and wants to see it gone (381). The agent keeps a list for ten minutes, but not for this question.
#[gpui::test]
fn read_again_reads_the_system_again(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    let tools = Tools::new(SAYS);
    stage.agent.tools("linux", tools.clone());
    main.click("tab-inventory");
    stage.until("the list is read", || main.shows("3\u{a0}programs"));
    tools.says_now("dpkg-query", "bash\t5.2-1\nplotter\t2.4\n");
    main.click("read-software");
    stage.until("one is gone", || main.shows("2\u{a0}programs"));
}

/// The agent that has just begun gives the list of its last run, and reads the system meanwhile. The page waits for that one.
#[gpui::test]
fn a_saved_list_gives_way_to_the_one_of_now(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-inventory");
    stage.until("the list is read", || main.shows("3\u{a0}programs"));
    stage.agent_goes();
    stage.next_agent();
    let (held, goes_on) = Tools::held([("dpkg-query", "bash\t5.2-1\nplayer\t1.0\n")]);
    stage.agent.tools("linux", held.clone());
    main.click("Try again");
    let is_old = || {
        stage.cx.update(|cx| {
            matches!(
                data::all(Asked::<super::inventory::Installed>::kept(cx).read(cx)).shows(&data::standing(cx)),
                data::Shows::Renews(..)
            )
        })
    };
    stage.until("the system is read", || {
        held.have_begun() && main.shows("3\u{a0}programs") && is_old()
    });
    drop(goes_on);
    stage.until_later(std::time::Duration::from_secs(2), "the new list is there", || {
        main.shows("2\u{a0}programs")
    });
    assert!(!is_old() && main.shows("software-time"));
}

/// Whoever leaves the page finds the tab again that was open.
#[gpui::test]
fn the_open_tab_is_remembered(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-maintenance").click("dashboard");
    assert!(!main.shows("tab-maintenance"));
    main.click("extras");
    stage.until("the tab is open", || main.shows("only-in-windows"));
}

#[gpui::test]
fn the_software_is_searched_and_its_report_is_saved_only_where_the_person_says(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-inventory");
    stage.until("the list is read", || main.shows("3\u{a0}programs"));
    main.click("search-software").type_text("pl");
    assert!(main.shows("2 of 3\u{a0}programs"));
    main.type_text("xyz");
    assert!(main.shows("0 of 3\u{a0}programs") && !main.shows("row-0"));

    main.click("export").click("Markdown (readable)");
    stage.until("the system is asked where", || stage.cx.did_prompt_for_new_path());
    assert!(main.shows("Saving…"));
    stage.chooses(|cx| cx.simulate_new_path_selection(|_| None));
    stage.until("nothing was saved", || main.shows("Export report…"));
    assert!(!main.shows("file-saved") && !main.shows("file-refused"));

    let tmp = paddock_testkit::private_tempdir().unwrap();
    let wanted = tmp.path().join("software.md");
    main.click("export").click("Markdown (readable)");
    stage.until("the system is asked again", || stage.cx.did_prompt_for_new_path());
    stage.chooses(|cx| cx.simulate_new_path_selection(|_| Some(wanted.clone())));
    stage.until("it is said where it is", || main.shows("file-saved"));
    assert!(std::fs::read_to_string(&wanted).unwrap().contains("plotter"));
    let there: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(there, [wanted], "nothing else is written");
}

/// A job runs a program of the system, and another connection is no reason for that. A question is asked again.
#[gpui::test]
fn another_connection_begins_no_job_again(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-sleep");
    stage.until("it is read", || main.shows("row-0"));
    let ours = dyno_core::jobs::JobKind::SleepBlockers.slug();
    let begun = || stage.agent.shared().jobs.statuses().iter().filter(|j| j.kind == ours).count();
    assert_eq!(begun(), 1);
    let before = stage.link().connection();
    crate::link::driver::news::holds();
    stage.cx.update(crate::data::again);
    stage.another_connection(before);
    let ask = || stage.link().call(dyno_core::protocol::Request::Maintenance);
    stage.rests();
    // The agent answers in the order it was asked, so a job begun by now is in its list.
    ask().unwrap();
    assert_eq!(begun(), 1);
}

/// A job runs a program of the system, and another connection is no reason for that. A question is asked again.
#[gpui::test]
fn another_connection_seen_too_early_hides_the_job(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-sleep");
    stage.until("it is read", || main.shows("row-0"));
    let ours = dyno_core::jobs::JobKind::SleepBlockers.slug();
    let begun = || stage.agent.shared().jobs.statuses().iter().filter(|j| j.kind == ours).count();
    assert_eq!(begun(), 1);
    let before = stage.link().connection();
    crate::link::driver::news::holds();
    stage.cx.update(crate::data::again);
    let ask = || stage.link().call(dyno_core::protocol::Request::Maintenance);
    stage.until("the agent is there again", || stage.link().connection() != before && ask().is_ok());
    stage.rests();
    // The agent answers in the order it was asked, so a job begun by now is in its list.
    ask().unwrap();
    assert_eq!(begun(), 1);
    crate::link::driver::news::goes();
}

#[gpui::test]
fn files_are_looked_for_in_the_chosen_folder_only(cx: &mut TestAppContext) {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let folder = tmp.path().join("made-up");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("note.txt"), "small").unwrap();
    let (stage, main) = extras(cx);
    let looks = || {
        stage
            .cx
            .update(|cx| Asked::<super::files::Find>::kept(cx).read(cx).chosen().is_some())
    };
    main.click("tab-files").click("1 GB").click("Copies");
    assert!(main.shows("no-folder") && !looks(), "nothing is looked for without a folder");
    main.click("choose-folder");
    stage.until("the system is asked for a folder", || stage.cx.did_prompt_for_paths());
    stage.chooses(|cx| cx.simulate_path_prompt_response(|_| None));
    stage.rests();
    assert!(main.shows("no-folder") && !looks());
    main.click("choose-folder");
    stage.until("the system is asked again", || stage.cx.did_prompt_for_paths());
    stage.chooses(|cx| cx.simulate_path_prompt_response(|_| Some(vec![folder.clone()])));
    stage.until("it looked", || main.shows("no-files"));
    // A file without a content on the disk is large at once.
    let large = std::fs::File::create(folder.join("large.bin")).unwrap();
    large.set_len(1_500_000_000).unwrap();
    main.click("Large files");
    stage.until("the file is found", || main.shows("row-1"));
    main.click("fold-all");
    assert!(main.shows("row-0") && !main.shows("row-1"));
    main.click("open-all");
    assert!(main.shows("row-1"));
    // The page is as it was.
    main.click("dashboard").click("extras").click("tab-files");
    stage.until("the file is still there", || main.shows("row-1") && main.shows("folder"));
}

#[gpui::test]
fn maintenance_windows_are_saved_into_the_settings_of_now(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    let saved = || dyno_core::settings::Settings::clone(&stage.agent.shared().core.lock().unwrap().settings);
    main.click("tab-maintenance");
    stage.until("the windows are read", || main.shows("only-in-windows"));
    main.click("only-in-windows");
    assert!(main.shows("from-0") && main.shows("remove-window-0"));
    main.click("discard");
    assert!(!main.shows("from-0"));

    main.click("only-in-windows");
    main.click("from-1").press("secondary-a backspace").type_text("25:00");
    assert!(main.shows("windows-wrong"));
    main.click_off("save-windows");
    stage.rests();
    assert!(!saved().maintenance.enabled, "a wrong time is not saved");

    main.press("secondary-a backspace").type_text("21:30");
    assert!(!main.shows("windows-wrong"));
    // Somebody else changes this and another setting meanwhile.
    let mut other = saved();
    other.disk.saved_maps.refresh_on_open = RefreshOnOpen::OlderThanDay;
    other.maintenance.windows = vec![Hours {
        days: vec![Weekday::Sun],
        start_minute: 60,
        end_minute: 120,
    }];
    let base_revision = Some(other.revision);
    let request = dyno_core::protocol::Request::SaveSettings {
        settings: Box::new(other),
        base_revision,
    };
    stage.link().call(request).unwrap();
    // Nobody has seen those windows yet, so they aren't overwritten, and what the person is editing stays.
    main.click("save-windows");
    stage.until("the page says so", || main.shows("changed-elsewhere"));
    assert_eq!(saved().maintenance.windows[0].start_minute, 60, "theirs are still there");
    assert!(!saved().maintenance.enabled && main.shows("from-1"));
    // Now the person knows, and wants their own.
    main.click("save-windows");
    stage.until("they are saved", || saved().maintenance.enabled);
    stage.until("the page has them", || {
        main.shows("Save windows") && !main.shows("changed-elsewhere")
    });
    let windows = saved().maintenance.windows;
    assert_eq!((windows.len(), windows[0].start_minute), (1, 21 * 60 + 30), "what the person made");
    assert_eq!(
        saved().disk.saved_maps.refresh_on_open,
        RefreshOnOpen::OlderThanDay,
        "the other change stays"
    );
}

/// The person takes the windows that somebody else made meanwhile.
#[gpui::test]
fn windows_that_were_changed_elsewhere_can_be_taken(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-maintenance");
    stage.until("the windows are read", || main.shows("only-in-windows"));
    main.click("only-in-windows").click("add-window");
    assert!(main.shows("from-1"));
    let saved = || dyno_core::settings::Settings::clone(&stage.agent.shared().core.lock().unwrap().settings);
    let mut other = saved();
    let hours = |start_minute, end_minute| Hours {
        days: vec![Weekday::Sun],
        start_minute,
        end_minute,
    };
    (other.maintenance.enabled, other.maintenance.windows) = (true, vec![hours(60, 120)]);
    let request = dyno_core::protocol::Request::SaveSettings {
        base_revision: Some(other.revision),
        settings: Box::new(other),
    };
    stage.link().call(request).unwrap();
    // Nobody tells the page; it asks each minute.
    stage.later(super::maintenance::EACH);
    stage.until("the page says so", || main.shows("changed-elsewhere"));
    assert!(main.shows("from-1"), "what the person made stays");
    main.click("discard");
    assert!(main.shows("from-2") && !main.shows("from-1") && !main.shows("changed-elsewhere"));
    assert_eq!(saved().maintenance.windows, [hours(60, 120)]);
}

/// Other windows come between the press on "Remove window" and the release. The pressed one is gone, and none of theirs goes.
#[gpui::test]
fn a_press_on_a_window_that_went_removes_no_other(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    let changes = |hours: [u16; 2]| {
        let mut other = dyno_core::settings::Settings::clone(&stage.agent.shared().core.lock().unwrap().settings);
        let window = |hour| Hours {
            days: vec![Weekday::Sun],
            start_minute: hour * 60,
            end_minute: hour * 60 + 30,
        };
        other.maintenance.windows = hours.map(window).into();
        let request = dyno_core::protocol::Request::SaveSettings {
            base_revision: Some(other.revision),
            settings: Box::new(other),
        };
        stage.link().call(request).unwrap();
    };
    changes([1, 2]);
    main.click("tab-maintenance");
    let there = |hour: u16| main.shows(&format!("Sun, {hour:02}:00 to {hour:02}:30"));
    stage.until("the windows are read", || there(1) && there(2));
    main.hold("remove-window-1", 0.0, 0.0);
    changes([3, 4]);
    stage.later(super::maintenance::EACH);
    stage.until("the others are there", || there(3) && there(4));
    main.release();
    assert!(there(3) && there(4));
}

/// The agent refuses the settings.
#[gpui::test]
fn a_save_that_did_not_work_says_why(cx: &mut TestAppContext) {
    use dyno_core::power::idle::IdleAction;
    use dyno_core::power::timed::{Repeat, TimedAction};
    let (stage, main) = extras(cx);
    main.click("tab-maintenance");
    stage.until("the windows are read", || main.shows("only-in-windows"));
    let no_such_time = TimedAction::new(1, IdleAction::Sleep, 1500, Repeat::Daily);
    let shared = stage.agent.shared();
    shared.core.lock().unwrap().settings.power.timed.entries.push(no_such_time);
    main.click("only-in-windows").click("save-windows");
    stage.until("it is said", || main.shows("windows-wrong"));
    assert!(main.shows("Pick a time of day between 00:00 and 23:59."));
    assert!(main.shows("from-0") && main.shows("Save windows"), "what the person made stays");
    assert!(!shared.core.lock().unwrap().settings.maintenance.enabled);
}

/// A folder whose name Dyno can't use.
#[cfg(unix)]
#[gpui::test]
fn a_folder_that_dyno_can_not_use_says_why(cx: &mut TestAppContext) {
    use std::os::unix::ffi::OsStringExt;
    let (stage, main) = extras(cx);
    main.click("tab-files").click("choose-folder");
    stage.until("the system is asked for a folder", || stage.cx.did_prompt_for_paths());
    let folder = std::ffi::OsString::from_vec(b"/made/\xff".to_vec());
    stage.chooses(|cx| cx.simulate_path_prompt_response(|_| Some(vec![folder.into()])));
    stage.until("it is said", || main.shows("folder-refused"));
    assert!(main.shows("no-folder"));
}

/// The agent does one search at a time, so the second one begins when the first has heard its cancel.
#[gpui::test]
fn another_search_takes_the_place_of_the_one_that_waits(cx: &mut TestAppContext) {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    for (name, bytes) in [("clip.bin", 200_000_000), ("film.bin", 1_500_000_000)] {
        std::fs::File::create(tmp.path().join(name)).unwrap().set_len(bytes).unwrap();
    }
    // The agent does one job after the other, and the first one takes until the tool answers.
    let stage = Stage::with_settings(cx, &serde_json::json!({ "jobs": { "workers": { "fixed": 1 } } }));
    let (held, goes_on) = Tools::held(SAYS);
    stage.agent.tools("linux", held);
    let shared = stage.agent.shared();
    shared.jobs.start(&shared, dyno_core::jobs::JobSpec::SleepBlockers).unwrap();
    let main = stage.main();
    main.resize(1200.0, 1000.0);
    main.click("extras").click("tab-files").click("Large files").click("choose-folder");
    stage.until("the system is asked for a folder", || stage.cx.did_prompt_for_paths());
    stage.chooses(|cx| cx.simulate_path_prompt_response(|_| Some(vec![tmp.path().to_path_buf()])));
    let searches = || {
        let all = shared.jobs.statuses();
        let ours = dyno_core::jobs::JobKind::FindFiles.slug();
        all.into_iter().filter(|j| j.kind == ours).collect::<Vec<_>>()
    };
    stage.until("the first search waits", || main.shows("Cancel") && searches().len() == 1);
    main.click("1 GB");
    // The agent takes the second one only when it has heard that the first one is cancelled.
    stage.until("the second search waits", || searches().len() == 2);
    drop(goes_on);
    stage.until("the second one has ended", || {
        main.shows("row-1") && !main.shows("Cancel") && searches().len() == 2
    });
    assert!(!main.shows("row-2"), "the smaller file belongs to the first search");
    // The next one waits again, and the earlier result says what it was looked for.
    let (held, goes_on) = Tools::held(SAYS);
    stage.agent.tools("linux", held);
    shared.jobs.start(&shared, dyno_core::jobs::JobSpec::SleepBlockers).unwrap();
    main.click("Copies");
    let about = stage.cx.update(|cx| {
        let search = Asked::<super::files::Find>::kept(cx);
        match data::all(search.read(cx)).shows(&data::standing(cx)) {
            data::Shows::Earlier(_, earlier) => plain(&earlier.about),
            other => panic!("{other:?}"),
        }
    });
    assert!(about.ends_with(", large files, at least 1 GB"), "{about}");
    assert!(main.shows("row-1") && main.shows("files-time"));
    drop(goes_on);
    stage.until("the third one has ended", || main.shows("no-files") && !main.shows("Cancel"));
    let first = format!("{:?}", searches()[0].state);
    assert!(first.contains("Cancelled"), "{first}");
}

/// What the agent answers at once is asked again when a new connection is there.
#[gpui::test]
fn another_connection_asks_a_question_again(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    stage.until("the changes are read", || main.shows("no-changes"));
    let now = dyno_core::time::Timestamp(jiff::Timestamp::now().as_millisecond());
    let change = dyno_core::extras::changes::Change {
        at: now,
        kind: dyno_core::extras::changes::ChangeKind::Installed,
        title: "Installed Plotter".into(),
        detail: "Version 2.4".into(),
    };
    stage.agent.shared().core.lock().unwrap().store.put_changes(&[change], now).unwrap();
    stage.cx.update(crate::data::again);
    stage.until("the change is there", || main.shows("row-0") && !main.shows("no-changes"));
}

/// Only a folder that the person chose is searched. When that was before Dyno was started again, the page says so.
#[gpui::test]
fn a_search_that_does_not_begin_says_why(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    stage.cx.update(|cx| {
        super::kept::<super::files::Wanted>(cx).update(cx, |wanted, _| wanted.folder = Some("/made/up".into()));
    });
    main.click("tab-files").click("Copies");
    stage.until("it is refused", || main.shows("Try again"));
    assert!(!main.shows("Cancel") && !main.shows("no-files"));
}

/// "Today" stands in rows that are made when an answer comes. Past midnight they are made again, though nobody asked.
#[gpui::test]
fn on_another_day_the_rows_are_made_again(cx: &mut TestAppContext) {
    let (stage, _) = extras(cx);
    let mut cx = stage.cx.clone();
    let (changes, _) = cx.add_window_view(|_, cx| super::changes::Changes::new(cx));
    let (files, _) = cx.add_window_view(|_, cx| super::files::Files::new(cx));
    let days = |cx: &mut TestAppContext| (changes.read_with(cx, |tab, _| tab.today), files.read_with(cx, |tab, _| tab.today));
    let today = days(&mut cx);
    assert!(today.0.is_some() && today.0 == today.1);
    let yesterday = today.0.and_then(|day| day.yesterday().ok());
    changes.update(&mut cx, |tab, cx| {
        tab.today = yesterday;
        cx.notify();
    });
    files.update(&mut cx, |tab, cx| {
        tab.today = yesterday;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(days(&mut cx), today);
}

/// After an update of the system its list can't be read any more (382).
#[gpui::test]
fn a_saved_list_that_can_not_be_read_again_says_why(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-inventory");
    stage.until("the list is read", || main.shows("3\u{a0}programs"));
    stage.agent_goes();
    stage.next_agent();
    stage.agent.tools("linux", Tools::new([]));
    main.click("Try again");
    stage.until_later(std::time::Duration::from_secs(2), "it says so", || main.shows("software-reason"));
    assert!(main.shows("3\u{a0}programs") && main.shows("software-above"));
}

/// On the first day there is only what the system says (403).
#[gpui::test]
fn before_the_first_recorded_start_up_the_page_says_so(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    main.click("tab-boot");
    stage.until("it is read", || main.shows("row-0"));
    assert!(main.shows(super::boot::NOTHING_RECORDED) && !main.shows("Last recorded start-up"));
    let boot = dyno_core::protocol::BootRecord {
        at: dyno_core::time::Timestamp(jiff::Timestamp::now().as_millisecond() - 60_000),
        boot_secs: Some(30.0),
        ready_secs: None,
    };
    stage.agent.shared().core.lock().unwrap().store.put_boot(&boot).unwrap();
    main.click("read-boot");
    stage.until("it is there", || !main.shows(super::boot::NOTHING_RECORDED));
}

/// The table shows the whole text of a cell itself, so no page can forget it.
#[gpui::test]
fn a_version_that_is_cut_shows_itself_whole(cx: &mut TestAppContext) {
    if cfg!(windows) {
        paddock_testkit::not_measured!(
            "GPUI measures no text in memory on Windows",
            "the runs on macOS and Linux measure it"
        );
    }
    let (stage, main) = extras(cx);
    let long = format!("player\t1.0-{}\tMade-up Studio\n", "0ubuntu22.04.1+".repeat(8));
    stage.agent.tools("linux", Tools::new([("dpkg-query", long.as_str())]));
    main.click("tab-inventory");
    stage.until("the list is read", || main.shows("row-0"));
    let whole = |away: f32| {
        let row = main.bounds("row-0").unwrap();
        main.point_at("row-0", f32::from(row.size.width) * away, 0.0);
        stage.later(std::time::Duration::from_secs(2));
        main.shows("whole-text")
    };
    assert!(!whole(-0.45), "the name has room");
    assert!(whole(0.0), "the version has not");
}
