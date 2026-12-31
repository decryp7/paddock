//! What the tests of the tabs share, and the page in a window in memory with a real agent on a made-up computer.

use super::lines::{Group, Line};
use crate::app::tests::Stage;
use crate::testrig::Tools;

use dyno_core::disk::settings::RefreshOnOpen;
use dyno_core::extras::maintenance::{Weekday, Window as Hours};
use gpui::number::Region;
use gpui::test_support::Page;
use gpui::TestAppContext;

pub(super) fn british() -> Region {
    Region::new("en-GB").unwrap()
}

/// With ordinary spaces.
pub(super) fn plain(text: &str) -> String {
    text.replace(['\u{a0}', '\u{202f}'], " ")
}

pub(super) fn line(line: &Line) -> String {
    let cells: Vec<_> = line.iter().map(|c| plain(c.says())).collect();
    cells.join(" | ")
}

/// The headings and the rows, as a person reads them.
pub(super) fn said_by(groups: &[Group]) -> Vec<String> {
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
const SAYS: [(&str, &str); 4] = [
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
fn extras(cx: &TestAppContext) -> (Stage, Page) {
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
        ("tab-sleep", &["row-0", "read-sleep"][..]),
        ("tab-boot", &["row-0", "read-boot"]),
        ("tab-apps", &["no-energy", "read-apps"]),
        ("tab-gpu", &["row-0", "read-gpu", "From nvidia-smi pmon."]),
        ("tab-files", &["no-folder", "choose-folder"]),
        ("tab-inventory", &["row-0", "3\u{a0}programs"]),
        ("tab-maintenance", &["windows-now", "only-in-windows"]),
    ] {
        main.click(tab);
        stage.until(tab, || parts.iter().all(|part| main.shows(part)));
    }
}

/// Without its program a tab says why, and what is there is shown.
#[gpui::test]
fn a_tab_whose_program_is_missing_says_why(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    stage.agent.tools("linux", Tools::new([]));
    for (tab, part) in [
        ("tab-sleep", "no-blockers"),
        ("tab-gpu", "no-gpu"),
        ("tab-inventory", "no-software"),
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
    stage.agent.tools("linux", Tools::new([]));
    main.click("dashboard").click("extras").click("tab-inventory");
    stage.cx.run_until_parked();
    assert!(main.shows("3\u{a0}programs"));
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
    stage.cx.simulate_new_path_selection(|_| None);
    stage.until("nothing was saved", || main.shows("Export report…"));
    assert!(!main.shows("report-saved") && !main.shows("report-refused"));

    let tmp = paddock_testkit::private_tempdir().unwrap();
    let wanted = tmp.path().join("software.md");
    main.click("export").click("Markdown (readable)");
    stage.until("the system is asked again", || stage.cx.did_prompt_for_new_path());
    stage.cx.simulate_new_path_selection(|_| Some(wanted.clone()));
    stage.until("it is said where it is", || main.shows("report-saved"));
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
    stage.cx.update(crate::data::again);
    let ask = || stage.link().call(dyno_core::protocol::Request::Maintenance);
    stage.until("the agent is there again", || stage.link().connection() != before && ask().is_ok());
    stage.cx.run_until_parked();
    // The agent answers in the order it was asked, so a job begun by now is in its list.
    ask().unwrap();
    assert_eq!(begun(), 1);
}

#[gpui::test]
fn files_are_looked_for_in_the_chosen_folder_only(cx: &mut TestAppContext) {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let folder = tmp.path().join("made-up");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("note.txt"), "small").unwrap();
    let (stage, main) = extras(cx);
    main.click("tab-files").click("1 GB").click("Copies");
    assert!(main.shows("no-folder"), "nothing is looked for without a folder");
    main.click("choose-folder");
    stage.until("the system is asked for a folder", || stage.cx.did_prompt_for_paths());
    stage.cx.simulate_path_prompt_response(|_| None);
    stage.cx.run_until_parked();
    assert!(main.shows("no-folder"));
    main.click("choose-folder");
    stage.until("the system is asked again", || stage.cx.did_prompt_for_paths());
    stage.cx.simulate_path_prompt_response(|_| Some(vec![folder.clone()]));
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
    main.click("from-0").press("secondary-a backspace").type_text("25:00");
    assert!(main.shows("windows-wrong"));
    main.click("save-windows");
    stage.cx.run_until_parked();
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
    // Another connection asks for everything again, and what the person is editing stays.
    let before = stage.link().connection();
    stage.cx.update(crate::data::again);
    let ask = || stage.link().call(dyno_core::protocol::Request::Settings);
    stage.until("the agent is there again", || stage.link().connection() != before && ask().is_ok());
    stage.cx.run_until_parked();
    assert!(main.shows("from-0"));
    main.click("save-windows");
    stage.until("they are saved", || saved().maintenance.enabled);
    let windows = saved().maintenance.windows;
    assert_eq!((windows.len(), windows[0].start_minute), (1, 21 * 60 + 30), "what the person made");
    assert_eq!(
        saved().disk.saved_maps.refresh_on_open,
        RefreshOnOpen::OlderThanDay,
        "the other change stays"
    );
}

/// Only a folder that the person chose is searched. When that was before Dyno was started again, the page says so.
#[gpui::test]
fn a_search_that_does_not_begin_says_why(cx: &mut TestAppContext) {
    let (stage, main) = extras(cx);
    stage.cx.update(|cx| {
        super::read::kept::<super::files::Wanted>(cx).update(cx, |wanted, _| wanted.folder = Some("/made/up".into()));
    });
    main.click("tab-files").click("Copies");
    stage.until("it is refused", || main.shows("Try again"));
    assert!(!main.shows("Cancel") && !main.shows("no-files"));
}
