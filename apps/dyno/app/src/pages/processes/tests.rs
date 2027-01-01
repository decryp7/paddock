//! What the list decides, over made-up processes.

use super::model::*;
use crate::pages::words::Short;
use dyno_core::others::OtherUsers;
use dyno_core::process::{Measured, Owner, ProcessRef, ProcessSample, RunState, UnavailableReason};
use dyno_core::protocol::LiveUpdate;
use dyno_core::read_via::ReadVia;
use dyno_core::time::Timestamp;
use dyno_platform::fake::process;
use gpui::table::{Order, Sort};

const LOCKED: UnavailableReason = UnavailableReason::NotPermitted;

pub(super) fn update(processes: Vec<ProcessSample>, others: Option<OtherUsers>) -> LiveUpdate {
    LiveUpdate {
        system: dyno_platform::fake::quiet_sample(Timestamp(1)),
        pressure: dyno_core::metrics::MemoryPressure::Normal,
        top_cpu: Vec::new(),
        top_memory: Vec::new(),
        overhead: Default::default(),
        groups: Some(dyno_core::grouping::group(&processes)),
        processes: Some(processes),
        other_users: others,
        via: Default::default(),
    }
}

fn below(parent: u32, pid: u32, name: &str, cpu: f32) -> ProcessSample {
    ProcessSample {
        parent: Some(parent),
        // In a folder of its own, else it belongs to the app of its parent.
        exe: Some(format!("C:\\Helpers\\{name}")),
        ..process(pid, name, cpu)
    }
}

/// An editor with two helpers, a player, and a process that says little.
fn some() -> Vec<ProcessSample> {
    let mut quiet = process(40, "quiet", 0.0);
    quiet.cpu = Measured::unavailable(LOCKED);
    quiet.user = Measured::unavailable(LOCKED);
    quiet.started = Measured::unavailable(LOCKED);
    vec![
        process(10, "editor", 5.0),
        below(10, 11, "helper", 30.0),
        below(11, 12, "helper", 1.0),
        process(20, "player", 20.0),
        quiet,
    ]
}

fn others() -> OtherUsers {
    OtherUsers {
        count: 7,
        cpu: Measured::Value(99.0),
        memory: Measured::unavailable(LOCKED),
        partial: true,
    }
}

fn model(processes: Vec<ProcessSample>, shape: Shape) -> Model {
    let mut model = Model::default();
    assert!(model.came(&update(processes, None)));
    model.show(shape);
    model
}

/// Each row with two blanks for each level, and a sign when others are below it.
fn seen(model: &Model) -> Vec<String> {
    let sign = |open| match open {
        Some(true) => "- ",
        Some(false) => "+ ",
        None => "",
    };
    let line = |r: &Row| format!("{}{}{}", "  ".repeat(r.level), sign(r.open), r.name);
    model.rows().iter().map(line).collect()
}

fn by(column: &'static str, order: Order) -> Sort {
    Sort { column, order }
}

fn key(pid: u32) -> Key {
    Key::Process(process(pid, "", 0.0).reference())
}

#[test]
fn a_folded_app_stays_folded_when_numbers_change() {
    let mut list = model(some(), Shape::Apps);
    let helper = list.rows().iter().find(|r| r.count == 2).unwrap().key.clone();
    assert_eq!(list.row(&helper).unwrap().open, Some(false), "apps begin folded");
    list.toggle(&helper);
    assert_eq!(seen(&list).iter().filter(|r| r.starts_with("  ")).count(), 2);
    let mut later = some();
    later[1].cpu = Measured::Value(0.1);
    list.came(&update(later.clone(), None));
    assert_eq!(list.row(&helper).unwrap().open, Some(true));
    list.toggle(&helper);
    later[1].cpu = Measured::Value(80.0);
    list.came(&update(later, None));
    assert_eq!(list.row(&helper).unwrap().open, Some(false));
}

#[test]
fn a_tree_opens_by_itself_only_at_the_top() {
    let mut list = model(some(), Shape::Tree);
    assert_eq!(seen(&list), ["player", "- editor", "  + helper", "quiet"]);
    list.toggle(&key(11));
    assert_eq!(seen(&list), ["player", "- editor", "  - helper", "    helper", "quiet"]);
    list.toggle(&key(10));
    list.came(&update(some(), None));
    assert_eq!(seen(&list), ["player", "+ editor", "quiet"]);
    list.open_all();
    assert_eq!(seen(&list).len(), 5);
    list.fold_all();
    assert_eq!(seen(&list), ["player", "+ editor", "quiet"]);
}

#[test]
fn nothing_hides_from_a_tree() {
    // The parent of the first is gone; the other three are each other's parents.
    let odd = vec![
        below(99, 1, "orphan", 9.0),
        below(4, 2, "ring", 3.0),
        below(2, 3, "ring", 2.0),
        below(3, 4, "ring", 1.0),
        below(5, 5, "own", 0.0),
    ];
    let mut list = model(odd, Shape::Tree);
    assert_eq!(seen(&list), ["orphan", "+ ring", "own"]);
    list.open_all();
    assert_eq!(seen(&list), ["orphan", "- ring", "  - ring", "    - ring", "own"]);
    // A chain that is as long as a system allows.
    let long = (1..40_000).map(|pid| below(pid - 1, pid, "link", 0.0)).collect();
    let mut list = model(long, Shape::Tree);
    list.open_all();
    assert_eq!(list.rows().last().unwrap().level, 39_998);
}

#[test]
fn what_is_not_known_stands_last_in_both_orders() {
    let mut list = model(some(), Shape::All);
    let names = |list: &Model| seen(list).join(" ");
    assert_eq!(names(&list), "helper player editor helper quiet");
    list.sort(by("cpu", Order::Up));
    assert_eq!(names(&list), "helper editor player helper quiet");
    list.sort(by("name", Order::Down));
    assert_eq!(names(&list), "quiet player helper helper editor");
    let pids: Vec<_> = list.rows().iter().map(|r| r.pid.unwrap()).collect();
    assert_eq!(pids, [40, 20, 11, 12, 10], "the same names stand by their numbers");
    list.sort(by("pid", Order::Down));
    assert_eq!(names(&list), "quiet player helper helper editor");
    let mut mixed = model(["Zebra", "apple", "Mango"].map(|n| process(1, n, 1.0)).into(), Shape::All);
    mixed.sort(by("name", Order::Up));
    assert_eq!(names(&mixed), "apple Mango Zebra", "a capital changes no order");
    for order in [Order::Up, Order::Down] {
        list.sort(by("user", order));
        assert_eq!(list.rows().last().unwrap().name, "quiet", "whose account is not known");
    }
}

#[test]
fn what_was_not_read_is_never_a_zero() {
    let list = model(some(), Shape::All);
    let quiet = list.rows().last().unwrap();
    assert_eq!(quiet.cpu, Err("The system does not let Dyno read this process"));
    assert_eq!(quiet.user, Short::NotKnown("The system does not let Dyno read this process".into()));
    let mut half = process(1, "half", 0.0);
    half.disk_read_bps = Measured::Value(3.0);
    half.disk_write_bps = Measured::Value(5.0);
    let both = model(vec![half.clone()], Shape::All);
    assert_eq!(
        (both.rows()[0].disk, both.rows()[0].partial.disk),
        (Ok(8.0), false),
        "read and written"
    );
    half.disk_read_bps = Measured::unavailable(LOCKED);
    let half = model(vec![half], Shape::All);
    let half = &half.rows()[0];
    assert_eq!(half.disk, Ok(5.0));
    assert!(half.partial.disk && !half.partial.cpu && !half.partial.memory);
}

#[test]
fn an_app_stands_for_its_processes() {
    let mut all = some();
    all[2].user = Measured::Value("somebody".into());
    let app = |all: &[ProcessSample]| {
        let list = model(all.to_vec(), Shape::Apps);
        let app = list.rows().iter().find(|r| r.count == 2).unwrap();
        (app.user.text(), app.pid, app.suspended)
    };
    assert_eq!(app(&all), ("Several".into(), None, false));
    all[1].state = RunState::Suspended;
    assert!(!app(&all).2);
    all[2].state = RunState::Suspended;
    all[2].user = Measured::Value("tester".into());
    assert_eq!(app(&all), ("tester".into(), None, true));
    // Whichever of them it is.
    for unread in [1, 2] {
        let mut all = all.clone();
        all[unread].user = Measured::unavailable(LOCKED);
        assert_eq!(app(&all).0, "not known", "it could be another one");
    }
    let list = model(all, Shape::Apps);
    let player = list.rows().iter().find(|r| r.name.to_lowercase() == "player").unwrap();
    assert_eq!((player.pid, player.open), (Some(20), None));
}

#[test]
fn the_largest_memory_is_that_of_the_rows_in_the_list() {
    let sized = |pid, name, memory| ProcessSample {
        memory: Measured::Value(memory),
        ..below(1, pid, name, 1.0)
    };
    let mut unread = sized(30, "locked", 0);
    unread.memory = Measured::unavailable(LOCKED);
    let mut list = model(vec![sized(10, "studio", 5_000), sized(20, "mail", 800), unread], Shape::All);
    assert_eq!(list.most_memory(), 5_000.0);
    list.search("mail");
    assert_eq!(list.most_memory(), 800.0);
    list.search("nobody");
    assert_eq!(list.most_memory(), 0.0);
}

#[test]
fn a_search_opens_what_it_finds() {
    let mut list = model(some(), Shape::Tree);
    list.fold_all();
    list.search(" HELPER ");
    assert_eq!(
        seen(&list),
        ["- helper", "  helper"],
        "its parent was not found, so it stands at the top"
    );
    list.toggle(&key(11));
    assert_eq!(seen(&list), ["+ helper"]);
    list.search("");
    assert_eq!(seen(&list), ["player", "+ editor", "quiet"], "the search changed nothing of it");
    list.show(Shape::All);
    for (search, finds) in [
        ("2", vec![]),
        ("20", vec!["player"]),
        ("fake\\ed", vec!["editor"]),
        ("nobody", vec![]),
    ] {
        list.search(search);
        assert_eq!(seen(&list), finds, "{search:?}");
    }
    list.search("tester");
    assert_eq!(seen(&list).len(), 4);
}

#[test]
fn a_search_among_apps_opens_them_and_keeps_only_what_it_finds() {
    let mut list = model(some(), Shape::Apps);
    let seen = |list: &Model| seen(list).join("\n").to_lowercase();
    assert_eq!(seen(&list).lines().count(), 4, "each app is folded");
    list.search("HELPER");
    assert_eq!(seen(&list), "- helper\n  helper\n  helper");
    list.search("12");
    assert_eq!(seen(&list), "- helper\n  helper", "one of its two processes");
    assert_eq!(list.rows()[1].pid, Some(12));
    list.search("");
    assert_eq!(seen(&list).lines().count(), 4, "the search opened nothing for good");
}

#[test]
fn all_apps_are_opened_and_folded_at_once() {
    let mut list = model(some(), Shape::Apps);
    list.open_all();
    assert_eq!(list.rows().len(), 6, "the two processes of one app");
    assert_eq!(list.rows().iter().filter(|r| r.open == Some(true)).count(), 1);
    list.fold_all();
    assert_eq!(list.rows().len(), 4);
}

#[test]
fn other_users_are_one_row_at_the_end() {
    let mut list = Model::default();
    list.came(&update(some(), Some(others())));
    for shape in [Shape::Apps, Shape::Tree, Shape::All] {
        list.show(shape);
        let last = list.rows().last().unwrap();
        assert_eq!((&last.key, last.count, last.open), (&Key::Others, 7, None));
        assert!(last.memory.is_err() && last.disk.is_err());
    }
    list.search("other");
    assert_eq!(seen(&list), [OTHERS]);
    assert!(!list.searches_past_others());
    list.search("editor");
    assert!(!seen(&list).contains(&OTHERS.to_string()));
    assert!(list.searches_past_others(), "an account's process with this name is not found");
    list.search(" ");
    assert!(!list.searches_past_others());
}

#[test]
fn a_process_is_gone_when_its_number_has_another_start() {
    let list = model(some(), Shape::All);
    let was = process(10, "was", 0.0);
    let of = |pid, started: Option<i64>| {
        let process = ProcessRef {
            pid,
            started: started.map(Timestamp),
        };
        list.fate(process, Some(&was))
    };
    assert_eq!((of(10, Some(10_000)), of(10, Some(9_999))), (Fate::Runs, Fate::Ended));
    assert_eq!(of(99, None), Fate::Ended);
    assert_eq!((of(10, None), of(40, Some(1))), (Fate::Runs, Fate::Runs), "nobody can say it");
}

/// The processes of other people are in the list only while the helper reads them.
#[test]
fn a_process_that_left_the_list_has_ended_only_when_the_list_would_have_it() {
    let was = |owner| ProcessSample {
        owner,
        ..process(99, "backupd", 1.0)
    };
    let fate = |helper: bool, folded: bool, was: Option<&ProcessSample>| {
        let mut update = update(some(), folded.then(others));
        if helper {
            update.via.processes = ReadVia::Helper;
        }
        let mut list = Model::default();
        list.came(&update);
        list.fate(process(99, "backupd", 1.0).reference(), was)
    };
    for (helper, folded, owner, expected) in [
        (true, false, Owner::Other, Fate::Ended),
        (true, true, Owner::Other, Fate::Hidden),
        (false, true, Owner::Other, Fate::Hidden),
        (false, false, Owner::Other, Fate::Hidden),
        (false, true, Owner::Own, Fate::Ended),
        (false, true, Owner::System, Fate::Ended),
        (false, true, Owner::Unknown, Fate::Ended),
    ] {
        assert_eq!(
            fate(helper, folded, Some(&was(owner))),
            expected,
            "helper {helper}, folded {folded}, {owner:?}"
        );
    }
    assert_eq!(fate(false, true, None), Fate::Hidden, "nobody knows whose it was");
}

/// The number of a process that ended may belong to a later one.
#[test]
fn what_started_a_process_is_older_than_it() {
    let list = model(some(), Shape::All);
    let child = |started: Option<i64>| ProcessRef {
        pid: 77,
        started: started.map(Timestamp),
    };
    let found = |pid, started| list.starter(pid, child(started)).map(|p| p.pid);
    assert_eq!(found(10, Some(10_000)), Some(10));
    assert_eq!(found(10, Some(9_999)), None);
    assert_eq!((found(10, None), found(99, None)), (Some(10), None));
}

/// The system tells the start only sometimes.
#[test]
fn a_start_that_was_read_once_is_kept() {
    let mut list = model(some(), Shape::All);
    let mut later = some();
    later[0].started = Measured::unavailable(LOCKED);
    list.came(&update(later.clone(), None));
    assert!(list.row(&key(10)).is_some());
    // Another program that got the number is another process.
    later[0].name = "newcomer".into();
    list.came(&update(later, None));
    assert!(list.row(&key(10)).is_none());
}

#[test]
fn what_ended_is_forgotten() {
    let mut list = model(some(), Shape::Tree);
    list.toggle(&key(10));
    list.came(&update(vec![process(20, "player", 1.0)], None));
    list.came(&update(some(), None));
    assert_eq!(list.row(&key(10)).unwrap().open, Some(true));
}

#[test]
fn readings_without_processes_change_nothing() {
    let mut list = model(some(), Shape::All);
    let mut without = update(Vec::new(), None);
    without.processes = None;
    assert!(!list.came(&without));
    assert_eq!(list.rows().len(), 5);
}

mod page {
    use super::super::details::OFTEN;
    use super::*;
    use crate::app::tests::Stage;
    use crate::data::tests::{shut, tell};
    use crate::front::Push;
    use crate::pages::sizes;
    use dyno_core::network::{Proto, SocketRow, SocketState};
    use dyno_core::ports::PlatformError;
    use dyno_core::process::{ListOrReason, ParentLink, SignatureInfo};
    use dyno_platform::fake::{details_of, FakeOp};
    use gpui::test_support::Page;
    use gpui::{px, TestAppContext};

    fn stage(cx: &TestAppContext, processes: Vec<ProcessSample>) -> (Stage, Page) {
        let stage = Stage::new(cx);
        stage.agent.fake.with(|s| s.processes = processes);
        let main = stage.main();
        main.click("processes");
        (stage, main)
    }

    fn row(name: &str, cpu: &str) -> String {
        format!("cpu {name}: {cpu}\u{a0}%")
    }

    /// The whole way: from the computer through the agent into the page and its details, and back.
    #[gpui::test]
    fn the_list_and_the_details_show_what_the_agent_reads(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![process(10, "editor", 30.0), process(5, "player", 5.0)]);
        stage.until("the list is there", || main.shows(&row("Editor", "30")));
        assert!(main.shows("2\u{a0}processes, 5\u{a0}% CPU, 4\u{a0}GB memory in use"));
        stage.agent.fake.with(|s| {
            let mut d = details_of(process(10, "editor", 30.0));
            d.command_line = ListOrReason::capped(vec!["editor".into(), "x".repeat(200)]);
            d.signature = SignatureInfo::Unsigned;
            d.parents = ListOrReason::capped(vec![ParentLink {
                pid: 5,
                name: "player".into(),
            }]);
            s.details.insert(d.process.reference(), d);
            s.sockets = vec![SocketRow {
                pid: Some(10),
                ..socket(443)
            }];
        });
        main.click("row-0");
        assert!(main.shows("details-name"));
        stage.until("the details are there", || main.shows("Not signed"));
        assert!(main.shows("PID 10, tester") && main.shows("command-more"));
        main.click("command-more");
        assert!(main.shows("command-more"));
        main.click("command-copy");
        let copied = stage.cx.read(|cx| cx.read_from_clipboard()).and_then(|c| c.text()).unwrap();
        assert_eq!(copied, format!("editor {}", "x".repeat(200)));
        main.click("tab-network");
        // The agent keeps its newest look at the sockets for a moment, and the page asks again with the next reading.
        stage.until("its network is there", || main.shows("Listening"));
        main.click("tab-files");
        assert!(main.shows("Fake"), "the reason why there is no list");
        main.click("tab-parents").click("parent-5");
        stage.until("the parent shows", || main.shows("PID 5, tester"));
        main.press("escape");
        assert!(!main.shows("details-name") && main.has_keyboard());
    }

    /// The row stays selected when Escape closes the details, so its keys work on.
    #[gpui::test]
    fn the_details_come_back_with_the_keyboard(cx: &mut TestAppContext) {
        let (stage, main) = stage(
            cx,
            vec![process(10, "editor", 30.0), process(11, "editor", 1.0), process(20, "player", 5.0)],
        );
        stage.until("the list is there", || main.shows(&row("Player", "5")));
        main.click("row-1");
        for key in ["enter", "space"] {
            main.press("escape");
            assert!(!main.shows("details-name"), "{key}");
            main.press(key);
            assert!(main.shows("details-name"), "{key}");
        }
        main.press("escape").click("row-1");
        assert!(main.shows("details-name"), "a click");
        // An app of several processes is none itself.
        main.press("escape").click("row-0").press("enter");
        assert!(main.shows("row-3") && !main.shows("details-name"));
        main.press("space");
        assert!(!main.shows("row-3") && !main.shows("details-name"));
    }

    #[gpui::test]
    fn the_buttons_above_the_list_do_what_they_say(cx: &mut TestAppContext) {
        let all = vec![
            process(10, "editor", 30.0),
            below(10, 11, "helper", 2.0),
            below(11, 12, "helper", 1.0),
        ];
        let (stage, main) = stage(cx, all);
        stage.until("the list is there", || main.shows(&row("Editor", "30")));
        assert!(main.shows("row-1") && !main.shows("row-2"), "two apps");
        main.click("open-all");
        assert!(main.shows("row-3") && !main.shows("row-4"), "and the two processes of one");
        main.click("fold-all");
        assert!(!main.shows("row-2"));
        main.click("Tree");
        assert!(
            main.shows(&row("editor", "30")) && main.shows("row-1") && !main.shows("row-2"),
            "open at the top"
        );
        main.click("open-all");
        assert!(main.shows("row-2"));
        main.click("fold-all");
        assert!(!main.shows("row-1"));
        main.click("All");
        assert!(main.shows("row-2"), "nothing to fold");
        main.click_off("fold-all");
        assert!(main.shows("row-2"), "the button is off");
        main.click("lockers");
        let of = main.window().window_id();
        let dialog = || stage.cx.read(|cx| paddock_desktop::dialogs::blocking(of, cx));
        stage.until("the dialog is open", || dialog().is_some());
        let page = Page::new("dialog", dialog().unwrap(), &stage.cx);
        assert!(page.shows("lockers-path"));
        page.click("lockers-close");
        stage.until("it is closed", || dialog().is_none());
    }

    #[gpui::test]
    fn the_network_of_a_process_shows_its_traffic_and_leads_to_the_page(cx: &mut TestAppContext) {
        use dyno_core::network_traffic::TrafficCounter;
        let (stage, main) = stage(cx, vec![process(10, "editor", 30.0)]);
        stage.until("the list is there", || main.shows(&row("Editor", "30")));
        let moves = || {
            stage.agent.fake.with(|s| {
                let before = s.traffic.as_ref().map_or(0, |all| all[0].bytes_in);
                s.traffic = Some(vec![TrafficCounter {
                    pid: 10,
                    name: "editor".into(),
                    bytes_in: before + 1_000_000,
                    bytes_out: before + 1_000_000,
                }]);
            });
        };
        moves();
        main.click("row-0").click("tab-network");
        stage.until("its traffic is there", || {
            moves();
            main.shows("process-traffic")
        });
        main.click("open-network");
        assert!(main.shows("page-network"));
    }

    /// What each tab says of a program with files, libraries and connections.
    #[gpui::test]
    fn the_tabs_list_what_the_process_has_open(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![process(10, "editor", 30.0)]);
        stage.until("the list is there", || main.shows(&row("Editor", "30")));
        stage.agent.fake.with(|s| {
            let mut d = details_of(process(10, "editor", 30.0));
            d.open_files = ListOrReason::capped(vec!["/made/up/notes.txt".into()]);
            d.modules = ListOrReason::Items {
                items: vec!["libmade.so".into()],
                truncated: true,
            };
            s.details.insert(d.process.reference(), d);
            s.sockets = vec![SocketRow {
                pid: Some(10),
                remote: Some(("192.0.2.7".parse().unwrap(), 443)),
                state: SocketState::Established,
                ..socket(50_000)
            }];
        });
        main.click("row-0");
        stage.until("the details are there", || main.shows("details-inside"));
        main.click("tab-files");
        stage.until("its files are there", || main.shows("/made/up/notes.txt"));
        main.click("tab-libraries");
        assert!(main.shows("libmade.so") && main.shows("Only the first entries are shown."));
        main.click("tab-network");
        stage.until("its connection is there", || {
            main.shows("Connections") && main.shows("TCP 192.0.2.7:443, ESTABLISHED")
        });
        assert!(!main.shows("Listening"));
        sizes::fits_everywhere(&main);
        main.click("details-close");
        assert!(!main.shows("details-name"));
    }

    #[gpui::test]
    fn the_line_below_the_title_stays_one_line(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![process(10, "editor", 30.0)]);
        stage.until("the list is there", || main.shows("row-0"));
        main.resize(1920.0, 800.0);
        let high = || main.bounds("page-about").unwrap().size.height;
        let one = high();
        assert!((10.0..30.0).contains(&f32::from(one)), "it says something, in one line: {one:?}");
        for width in [1280.0, 1024.0] {
            main.resize(width, 800.0);
            assert_eq!(high(), one, "at {width}");
        }
    }

    #[gpui::test]
    fn the_bar_of_the_memory_is_as_long_as_its_part_of_the_largest(cx: &mut TestAppContext) {
        let sized = |pid, name, cpu, memory| ProcessSample {
            memory: Measured::Value(memory),
            ..process(pid, name, cpu)
        };
        let (stage, main) = stage(
            cx,
            vec![sized(10, "editor", 30.0, 8_000_000_000), sized(11, "player", 20.0, 4_000_000_000)],
        );
        let long = |row| main.bounds(&format!("bar-memory-{row}")).map(|bar| f32::from(bar.size.width));
        stage.until("the list is there", || long(0).is_some() && long(1).is_some());
        let part = long(1).unwrap() / long(0).unwrap();
        assert!((0.45..0.55).contains(&part), "{part}");
    }

    /// An app of several processes is none itself, and "Other users" has nothing to choose.
    #[gpui::test]
    fn the_menu_offers_only_what_can_be_done(cx: &mut TestAppContext) {
        const WEB: &str = "Search the web...";
        const OF_ONE: [&str; 3] = ["Details", "Open file location", "Search file hash on VirusTotal..."];
        let others = ProcessSample {
            owner: Owner::Other,
            ..process(50, "backupd", 7.0)
        };
        let (stage, main) = stage(cx, vec![process(10, "editor", 30.0), process(11, "editor", 1.0), others]);
        stage.until("the list is there", || main.shows("other-users") && main.shows("row-1"));
        assert!(!main.shows("row-2"), "one app and the others");
        main.click("more-0");
        assert!(main.shows(WEB) && !OF_ONE.iter().any(|entry| main.shows(entry)));
        main.press("escape").click("All").click("more-0");
        assert!(main.shows(WEB) && OF_ONE.iter().all(|entry| main.shows(entry)));
        main.press("escape").click("more-2");
        assert!(!main.shows(WEB), "nothing can be done with the others together");
        let dialog = || {
            let of = main.window().window_id();
            let window = stage.cx.read(|cx| paddock_desktop::dialogs::blocking(of, cx))?;
            Some(Page::new("dialog", window, &stage.cx))
        };
        for (entry, inside) in [(WEB, "search-cancel"), (OF_ONE[2], "hash-close")] {
            main.click("more-0").click(entry);
            stage.until(entry, || dialog().is_some_and(|d| d.shows(inside)));
            dialog().unwrap().click(inside);
            stage.until("it is closed", || dialog().is_none());
        }
    }

    /// The agent of a test opens no file manager.
    #[gpui::test]
    fn the_menu_of_a_row_says_what_did_not_work(cx: &mut TestAppContext) {
        let mut nowhere = process(10, "editor", 30.0);
        nowhere.exe = None;
        let (stage, main) = stage(cx, vec![nowhere]);
        stage.until("the list is there", || main.shows("row-0"));
        main.click("more-0").click("Open file location");
        stage.until("the reason is there", || main.shows("processes-says"));
        main.click("dismiss");
        assert!(!main.shows("processes-says"));
        main.click("more-0").click("Details");
        assert!(main.shows("details-name"));
    }

    fn socket(port: u16) -> SocketRow {
        SocketRow {
            proto: Proto::Tcp,
            local: "0.0.0.0".parse().unwrap(),
            local_port: port,
            remote: None,
            inode: None,
            state: SocketState::Listen,
            pid: None,
        }
    }

    #[gpui::test]
    fn unavailable_shows_its_reason_never_zero(cx: &mut TestAppContext) {
        let mut hidden = process(10, "hidden", 0.0);
        hidden.cpu = Measured::unavailable(LOCKED);
        hidden.user = Measured::unavailable(LOCKED);
        let (stage, main) = stage(cx, vec![hidden]);
        stage.until("the list is there", || main.shows("cpu Hidden: not known"));
        assert!(main.shows("not-known"), "the sign that has the reason under the pointer");
        assert!(!main.shows(&row("Hidden", "0")) && main.shows("memory Hidden: 100\u{a0}MB"));
    }

    /// What Dyno can't read or doesn't look into is said on the page.
    #[gpui::test]
    fn what_other_accounts_run_is_one_row_with_its_notes(cx: &mut TestAppContext) {
        let of_others = |pid, name| ProcessSample {
            owner: Owner::Other,
            ..process(pid, name, 7.0)
        };
        let mut locked = of_others(51, "locked");
        locked.memory = Measured::unavailable(LOCKED);
        let (stage, main) = stage(cx, vec![process(10, "editor", 30.0), of_others(50, "backupd"), locked]);
        stage.until("the list is there", || main.shows(&row("Editor", "30")));
        assert!(main.shows("other-users") && !main.shows("others-unsearched"));
        assert!(main.shows("memory Other users: \u{2265} 100\u{a0}MB"), "a part is not the sum");
        main.click("filter").type_text("backupd");
        assert!(main.shows("others-unsearched"), "nothing found is not nothing there");
        main.click("clear-filter");
        assert!(!main.shows("others-unsearched"));
        // One socket whose program nobody could name.
        stage.agent.fake.with(|s| s.sockets = vec![socket(443)]);
        main.click("row-0").click("tab-network");
        stage.until("its network is there", || {
            main.shows("Dyno sees nothing that is listening or connected.")
        });
        assert!(!main.shows("Nothing is listening or connected."));
    }

    /// Another process with the same number is another one.
    #[gpui::test]
    fn the_details_close_when_the_process_is_gone_and_say_so(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![process(10, "editor", 30.0)]);
        stage.until("the list is there", || main.shows(&row("Editor", "30")));
        main.click("row-0");
        assert!(main.shows("details-name"));
        stage.agent.fake.with(|s| s.processes[0].started = Measured::Value(Timestamp(77)));
        stage.until("the page says it", || main.shows("Editor (PID 10) has ended."));
        assert!(!main.shows("details-name"));
        main.click("dismiss");
        assert!(!main.shows("processes-says"));
    }

    #[gpui::test]
    fn details_that_failed_can_be_asked_for_again(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![process(10, "editor", 30.0)]);
        stage.until("the list is there", || main.shows(&row("Editor", "30")));
        stage
            .agent
            .fake
            .fail(FakeOp::Details, PlatformError::AccessDenied("No right.".into()));
        main.click("row-0");
        stage.until("the reason is there", || main.shows("process-details-again"));
        stage.agent.fake.clear_failures();
        main.click("process-details-again");
        stage.until("the details are there", || main.shows("Fake"));
    }

    /// The person goes on to the next process before the agent has answered for the first one.
    #[gpui::test]
    fn details_that_come_late_are_not_shown_for_another_process(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![process(10, "editor", 30.0), process(20, "player", 5.0)]);
        stage.until("the list is there", || main.shows(&row("Player", "5")));
        stage.agent.fake.with(|s| {
            let mut d = details_of(process(20, "player", 5.0));
            d.signature = SignatureInfo::Unsigned;
            s.details.insert(d.process.reference(), d);
            // The computer answers nobody until this ends.
            main.click("row-0").click("row-1");
        });
        stage.until("the second one's details are there", || {
            main.shows("PID 20, tester") && main.shows("Not signed")
        });
    }

    /// What the panel shows is read again while it is open. When that fails, the reading from before says that it is old.
    #[gpui::test]
    fn the_details_are_read_again_while_they_are_open(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![process(10, "editor", 30.0)]);
        stage.until("the list is there", || main.shows(&row("Editor", "30")));
        main.click("row-0");
        stage.until("the details are there", || {
            main.shows("details-inside") && !main.shows("Not signed")
        });
        stage.agent.fake.with(|s| {
            let mut d = details_of(process(10, "editor", 30.0));
            d.signature = SignatureInfo::Unsigned;
            s.details.insert(d.process.reference(), d);
        });
        stage.cx.executor().advance_clock(OFTEN);
        stage.until("they are read again", || main.shows("Not signed"));
        assert!(!main.shows("process-details-above"));
        stage
            .agent
            .fake
            .fail(FakeOp::Details, PlatformError::Failed("The system did not answer.".into()));
        stage.cx.executor().advance_clock(OFTEN);
        stage.until("it says that it is old", || {
            main.shows("process-details-above") && main.shows("process-details-reason")
        });
        stage.agent.fake.clear_failures();
        stage.cx.executor().advance_clock(OFTEN);
        stage.until("it is of now again", || !main.shows("process-details-above"));
    }

    /// Old numbers stand only where their time and the reason are, and another agent is asked for all of it without a click.
    #[gpui::test]
    fn without_the_agent_the_page_is_old_and_the_next_one_fills_it(cx: &mut TestAppContext) {
        const SUMMARY: &str = "1\u{a0}process, 5\u{a0}% CPU, 4\u{a0}GB memory in use";
        let (stage, main) = stage(cx, vec![process(10, "editor", 30.0)]);
        stage.until("the list is there", || main.shows(&row("Editor", "30")) && main.shows(SUMMARY));
        main.click("row-0");
        stage.until("the details are there", || {
            main.shows("PID 10, tester") && !main.shows("Not signed")
        });
        main.click("tab-network");
        stage.until("its network is there", || main.shows("Nothing is listening or connected."));
        main.click("tab-overview");
        stage.agent_goes();
        assert!(main.shows("processes-above") && main.shows("process-details-above"));
        assert!(main.shows(&row("Editor", "30")) && !main.shows(SUMMARY));
        stage.agent.fake.with(|s| {
            let mut d = details_of(process(10, "editor", 30.0));
            d.signature = SignatureInfo::Unsigned;
            s.details.insert(d.process.reference(), d);
        });
        stage.next_agent();
        stage.until("the next agent's details are there", || {
            main.shows("Not signed") && !main.shows("process-details-above")
        });
        stage.until("the list is of now", || !main.shows("processes-above") && main.shows(SUMMARY));
    }

    /// What the person chose stays for as long as the program runs.
    #[gpui::test]
    fn the_page_keeps_how_the_person_looked_at_it(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![process(10, "editor", 30.0), process(20, "player", 5.0)]);
        stage.until("the list is there", || main.shows(&row("Editor", "30")));
        main.click("All").click("title-pid");
        assert!(main.shows(&row("editor", "30")), "each process has its own name");
        main.click("filter").type_text("play");
        assert!(!main.shows(&row("editor", "30")) && main.shows(&row("player", "5")));
        main.click("dashboard").click("processes");
        stage.until("the list is there again", || main.shows(&row("player", "5")));
        assert!(!main.shows(&row("editor", "30")));
        main.click("clear-filter");
        assert!(main.shows(&row("editor", "30")));
        stage.cx.update(|cx| crate::pages::processes::find("20", cx));
        stage.cx.run_until_parked();
        assert!(!main.shows(&row("editor", "30")) && main.shows(&row("player", "5")));
    }

    /// Who read the list, with the way out that each reason has (610).
    #[gpui::test]
    fn the_line_about_the_helper_leads_to_what_helps(cx: &mut TestAppContext) {
        let all = vec![process(10, "editor", 30.0)];
        let (stage, main) = stage(cx, all.clone());
        stage.until("the list is there", || main.shows("row-0"));
        shut(&stage);
        let read_by = |via: ReadVia, hint: Option<&str>| {
            let mut now = update(all.clone(), None);
            (now.via.processes, now.via.processes_hint) = (via, hint.map(String::from));
            tell(&stage, Push::Live(Box::new(now)));
        };
        for (via, label) in [
            (ReadVia::needs_admin("Why"), "Turn on administrator readings"),
            (ReadVia::needs_update("Why"), "Update the helper"),
        ] {
            read_by(via, None);
            assert!(main.shows(label));
            main.click("processes-source-step");
            let settings = stage.window("settings");
            stage.until("its settings are there", || settings.shows("Not available here"));
            settings.vanish();
        }
        // Nobody else takes the wish: the agent measures nothing meanwhile.
        let hold = stage.agent.fake.hold_samples();
        assert!(hold.wait_parked(paddock_testkit::HANG_GUARD));
        let is_asked = || stage.agent.shared().take_processes_asked();
        is_asked();
        read_by(ReadVia::retry("Why"), None);
        main.click("processes-source-step");
        stage.until("the helper is asked again", is_asked);
        drop(hold);
        read_by(ReadVia::Helper, None);
        assert!(main.shows("processes-source-helper") && !main.shows("processes-source-step"));
        read_by(ReadVia::Local, Some("The helper reads more."));
        assert!(main.shows("The helper reads more.") && !main.shows("processes-source-step"));
        read_by(ReadVia::Local, None);
        assert!(!main.shows("The helper reads more."));
    }

    /// The last of many is reached in a small window, and no button is cut, with the details and without them (606).
    #[gpui::test]
    fn a_long_list_fits_a_small_window(cx: &mut TestAppContext) {
        let many = (1..=200).map(|n| process(n, &format!("p{n:03}"), 1.0)).collect();
        let (stage, main) = stage(cx, many);
        main.resize(900.0, 600.0);
        main.click("All");
        stage.until("the list is there", || main.shows("row-1"));
        let inside = |name: &str| {
            let at = main.bounds(name).unwrap_or_else(|| panic!("{name} is missing"));
            assert!(at.right() <= px(900.0) && at.bottom() <= px(600.0), "{name}: {at:?}");
        };
        for button in ["Apps", "Tree", "All", "filter", "lockers"] {
            inside(button);
        }
        assert!(!main.shows("row-199"));
        main.click("row-0").press("end");
        inside("row-199");
        inside("details-name");
        main.press("escape");
        assert!(!main.shows("details-name"));
        inside("row-199");
    }

    /// At many places from the top to the end, with a list as long as a large server has.
    #[gpui::test]
    fn ten_thousand_processes_scroll_without_a_gap(cx: &mut TestAppContext) {
        const ALL: usize = 10_000;
        let many = (1..=ALL as u32).map(|n| process(n, &format!("p{n:05}"), 1.0)).collect();
        let (stage, main) = stage(cx, many);
        main.resize(1280.0, 900.0);
        stage.until("the list is there", || main.shows("row-9"));
        main.click("All").point_at("row-0", 0.0, 0.0);
        let _hold = stage.agent.fake.hold_samples();
        let row = |n: usize| main.bounds(&format!("row-{n}"));
        let height = f32::from(row(1).unwrap().top() - row(0).unwrap().top());
        let (step, stops) = (250, ALL / 250);
        for stop in 0..=stops {
            // At the end the last row is at the bottom.
            let first = if stop < stops { stop * step } else { ALL - 1 };
            let mut last = row(first).unwrap_or_else(|| panic!("row {first} is missing"));
            for n in (first + 1..ALL).take(12) {
                let next = row(n).unwrap_or_else(|| panic!("row {n} is missing"));
                assert_eq!(next.top(), last.bottom(), "row {n}");
                last = next;
            }
            main.scroll_here(0.0, -height * step as f32, gpui::Modifiers::none());
        }
    }
}
