//! The page in a window in memory: over a made-up disk, and once over a folder that a real agent scans.

use super::model::{Model, View};
use super::rings::What;
use super::tests::{done as scanned, outside};
use super::tests::{id, inside, page, says};
use super::view::DiskMap;
use crate::app::tests::Stage;
use crate::data::made::standing;
use dyno_core::disk::scan::DiskScanStatus;
use gpui::test_support::{self, Page};
use gpui::theme::{Accent, Look};
use gpui::{AppContext, Entity, TestAppContext, WindowOptions};
use std::cell::OnceCell;
use std::rc::Rc;

/// The page alone, without an agent.
struct Alone {
    page: Page,
    map: Entity<DiskMap>,
    cx: TestAppContext,
}

fn alone(cx: &TestAppContext, model: Model) -> Alone {
    let cx = test_support::start(cx, Look::new(Accent::MAGENTA), |_| {});
    let made = Rc::new(OnceCell::new());
    let to = made.clone();
    drop(cx.update(|cx| {
        paddock_desktop::windows::show("map", WindowOptions::default(), cx, move |window, cx| {
            to.get_or_init(|| {
                cx.new(|cx| {
                    let mut map = DiskMap::with(model, window, cx);
                    map.alone = standing(1);
                    map
                })
            })
            .clone()
        })
    }));
    cx.run_until_parked();
    let window = cx.read(|cx| paddock_desktop::windows::get("map", cx)).unwrap();
    let page = Page::new("map", window, &cx);
    page.resize(1100.0, 900.0);
    let map = made.get().unwrap().clone();
    Alone { page, map, cx }
}

impl Alone {
    /// What the rings say of the marked part.
    fn says(&self, text: &str) -> bool {
        self.page.shows(&text.replace('~', "\u{a0}"))
    }
}

#[gpui::test]
fn the_keys_walk_through_the_rings_and_say_each_part(cx: &mut TestAppContext) {
    let map = alone(cx, page(vec![scanned(1)]));
    assert!(map.says("14~items, newest change 1 Jan 1970"));
    // The middle chooses nothing at the top.
    map.page.click("rings");
    for (key, says) in [
        ("down", "Work: 4.31~KB, 59~% of Studio, 6~items"),
        ("right", "films: 3.9~KB, 91~% of Work, 2~items"),
        ("right", "raw.mov: 3~KB, 77~% of films, 1~item"),
        ("left", "films: 3.9~KB, 91~% of Work, 2~items"),
        ("m", "films: 3.9~KB, 91~% of Work, 2~items"),
        ("end", "Smaller things: 9~B, <~1~% of Work, 1~item"),
    ] {
        map.page.press(key);
        assert!(map.says(says), "{key}: {says}");
    }
}

#[gpui::test]
fn a_row_under_the_pointer_marks_its_part(cx: &mut TestAppContext) {
    let map = alone(cx, page(vec![scanned(1)]));
    let music = What::Node(id("Music"));
    map.page.point_at(&format!("thing-{music:?}"), 0.0, 0.0);
    assert!(map.says("Music: 2.2~KB, 30~% of Studio, 2~items"));
    assert_eq!(map.cx.read(|cx| map.map.read(cx).marked_in_list(cx)), Some(music));
    map.page.point_at("go-up", 0.0, 0.0);
    assert_eq!(map.cx.read(|cx| map.map.read(cx).marked_in_list(cx)), None);
    assert!(map.says("14~items, newest change 1 Jan 1970"));
}

#[gpui::test]
fn the_table_finds_a_name(cx: &mut TestAppContext) {
    let mut model = page(vec![scanned(1)]);
    let asks = model.set_view(View::Table);
    super::tests::read(&mut model, asks);
    let map = alone(cx, model);
    let row = |name| format!("thing-{:?}", What::Node(id(name)));
    assert!(map.page.shows(&row("Work")) && map.page.shows(&row("Music")));
    map.page.click("search").type_text("mus");
    assert!(!map.page.shows(&row("Work")) && map.page.shows(&row("Music")));
    map.page.press("secondary-a backspace").type_text("nobody");
    assert!(!map.page.shows(&row("Music")));
    assert!(map.page.shows("not-found") && map.page.shows("0 of 4\u{a0}rows"));
    // The agent has more rows of this folder than were read.
    let mut cx = map.cx.clone();
    map.map.update(&mut cx, |page, cx| {
        page.changes(cx, |model| model.seen.as_mut().unwrap().level.shown = 3000)
    });
    cx.run_until_parked();
    assert!(map.page.shows("0 of 3,000\u{a0}rows"));
}

/// The numbers of a map are used again by the next one, for other files.
#[gpui::test]
fn a_menu_of_an_earlier_map_does_nothing(cx: &mut TestAppContext) {
    for entry in ["menu-path", "menu-open", "menu-reveal"] {
        let map = alone(cx, page(vec![scanned(1)]));
        map.page.click("rings").press("down shift-f10");
        assert!(map.page.shows(entry), "{entry}");
        let mut cx = map.cx.clone();
        map.map.update(&mut cx, |page, cx| {
            page.changes(cx, |model| {
                let asks = model.hears(says(Ok(DiskScanStatus {
                    replaces: Some(1),
                    ..scanned(2)
                })));
                super::tests::read(model, asks);
            })
        });
        cx.run_until_parked();
        map.page.click(entry);
        assert!(map.page.shows("trouble"), "{entry}");
        assert!(!map.page.shows("crumb-0"), "{entry}");
        map.page.vanish();
    }
}

#[gpui::test]
fn it_is_said_that_something_was_copied(cx: &mut TestAppContext) {
    let map = alone(cx, page(vec![scanned(1)]));
    map.page.click("rings").press("down shift-f10").click("Copy size");
    assert!(map.page.shows("copied"));
    assert_eq!(map.cx.read_from_clipboard().and_then(|c| c.text()).unwrap(), "4.31\u{a0}KB");
    map.cx.executor().advance_clock(std::time::Duration::from_secs(5));
    map.cx.run_until_parked();
    assert!(!map.page.shows("copied"));
}

/// Hidden space is the volume's, so it stands beside its folders and nowhere else.
#[gpui::test]
fn hidden_space_stands_only_at_the_top(cx: &mut TestAppContext) {
    let at = |step: &str, small: bool| {
        let mut status = scanned(1);
        status.hidden_bytes = Some(500);
        let mut model = page(vec![status]);
        let mut asks = model.set_view(View::Table);
        if !step.is_empty() {
            asks.extend(model.open(id(step)));
        }
        if small {
            let top = model.seen.as_ref().unwrap().level.node.id;
            asks.extend(model.small_ones(top, [id("Work")].into()));
        }
        super::tests::read(&mut model, asks);
        model
    };
    let row = |what: What| format!("thing-{what:?}");
    for (step, small, hidden, shown) in [
        ("", false, true, "Work"),
        ("Work", false, false, "films"),
        ("", true, false, "Music"),
    ] {
        let map = alone(cx, at(step, small));
        assert!(map.page.shows(&row(What::Node(id(shown)))), "{shown}");
        assert_eq!(map.page.shows(&row(What::Hidden)), hidden, "{step} {small}");
        map.page.vanish();
    }
}

/// Each state stands in the page with what can be done.
#[gpui::test]
fn every_state_has_its_words_and_its_way_on(cx: &mut TestAppContext) {
    use dyno_core::disk::scan::ScanState;
    let mut stopped = scanned(1);
    stopped.state = ScanState::Cancelled;
    stopped.progress.unreadable = 2;
    let mut again = super::tests::scan(2, 9, Some(inside()), ScanState::Running);
    again.replaces = Some(1);
    let mut trouble = page(vec![scanned(1)]);
    trouble.done(Some("No.".into()));
    let mut failed = super::tests::scan(1, 9, Some(inside()), super::tests::failed());
    failed.truncated = true;
    let mut away = outside();
    away.reachable = false;
    let mut silent = page(Vec::new());
    silent.volumes_came(says(Ok(vec![away])));
    let mut waits = Model::default();
    waits.begins();
    let mut unknown = Model::default();
    unknown.begins();
    unknown.volumes_came(says(Err("The agent is away.")));
    unknown.scans_came(says(Err("The agent is away.")));
    let mut only_maps = Model::default();
    only_maps.begins();
    only_maps.volumes_came(says(Err("No volumes.")));
    only_maps.scans_came(says(Ok(vec![scanned(1)])));
    for (name, model, shows, not) in [
        (
            "done",
            page(vec![scanned(1)]),
            &["space", "scan-again", "rings", "reveal"][..],
            &["progress", "ended"][..],
        ),
        (
            "stopped",
            page(vec![stopped]),
            &["ended", "unreadable", "read-again", "rings"],
            &["full-disk-access"],
        ),
        (
            "again",
            page(vec![scanned(1), again]),
            &["progress", "watch", "cancel", "rings"],
            &["ended"],
        ),
        (
            "running",
            page(vec![super::tests::scan(1, 9, Some(inside()), ScanState::Running)]),
            &["progress", "cancel"],
            &["watch", "scan-again"],
        ),
        ("failed", page(vec![failed]), &["ended", "truncated"], &["progress"]),
        ("trouble", trouble, &["trouble", "dismiss", "rings"], &[]),
        (
            "not scanned",
            page(Vec::new()),
            &["scan", "scan-folder", "pick-volume"],
            &["rings", "scan-again", "not-answering"],
        ),
        ("not answering", silent, &["not-answering", "scan", "scan-folder"], &["rings"]),
        ("waits", waits, &["map-waits"], &["again"]),
        ("unknown", unknown, &["again"], &["rings"]),
        ("only its maps", only_maps, &["no-map", "again"], &["map-waits", "rings"]),
    ] {
        let map = alone(cx, model);
        for part in shows {
            assert!(map.page.shows(part), "{name}: {part}");
        }
        for part in not {
            assert!(!map.page.shows(part), "{name}: not {part}");
        }
        map.page.vanish();
    }
}

/// The agent went during a scan: the map stays, and nothing says that the scan goes on.
#[gpui::test]
fn an_old_map_says_so_and_offers_nothing_that_needs_the_agent(cx: &mut TestAppContext) {
    let mut again = super::tests::scan(2, 9, Some(inside()), dyno_core::disk::scan::ScanState::Running);
    again.replaces = Some(1);
    let running = super::tests::scan(1, 9, Some(inside()), dyno_core::disk::scan::ScanState::Running);
    for scans in [vec![scanned(1), again], vec![running]] {
        let map = alone(cx, page(scans));
        assert!(map.page.shows("progress") && !map.page.shows("stale"));
        assert!(map.page.shows("space"));
        let mut cx = map.cx.clone();
        map.map.update(&mut cx, |page, cx| {
            page.alone = crate::data::made::away(1, "The agent is away.");
            cx.notify();
        });
        cx.run_until_parked();
        assert!(
            map.page.shows("space-last-known") && !map.page.shows("space"),
            "these numbers are not of now"
        );
        assert!(map.page.shows("stale") && map.page.shows("again") && map.page.shows("rings"));
        assert!(!map.page.shows("progress") && !map.page.shows("cancel"));
        map.page.click("copy-path").click("reveal");
        assert!(!map.page.shows("trouble") && !map.page.shows("copied"));
        map.page.vanish();
    }
}

/// From the button to the rings, into a folder, out again, away from the page and back.
#[gpui::test]
fn a_chosen_folder_is_scanned_by_the_agent_and_drawn(cx: &mut TestAppContext) {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let disk = tmp.path().join("made-up");
    for (folder, file, kib) in [("films", "cut.mov", 900), ("music", "live.flac", 400), ("tiny", "note.txt", 1)] {
        std::fs::create_dir_all(disk.join(folder)).unwrap();
        std::fs::write(disk.join(folder).join(file), vec![7; kib << 10]).unwrap();
    }
    let stage = Stage::new(cx);
    let main = stage.main();
    main.resize(1100.0, 900.0);
    main.click("disk-map");
    stage.until("the page is ready", || main.shows("scan"));
    main.click("scan");
    stage.until("the system is asked for a folder", || stage.cx.did_prompt_for_paths());
    stage.cx.simulate_path_prompt_response(|_| Some(vec![disk.clone()]));
    stage.until("the folder is scanned", || main.shows("scan-again") && main.shows("rings"));

    main.click_at(main.bounds("rings").unwrap().center() + gpui::point(gpui::px(70.0), gpui::px(0.0)));
    stage.until("the page is in the largest folder", || main.shows("crumb-0"));
    main.click("go-up");
    stage.until("the page is at the top again", || !main.shows("crumb-0") && main.shows("rings"));

    // Until the answer is there, the rings are still those of the folder below, and so is the path.
    let copied = || stage.cx.read_from_clipboard().and_then(|item| item.text());
    let path = std::fs::canonicalize(&disk).unwrap().to_string_lossy().into_owned();
    stage.until("the path is copied", || {
        main.click("copy-path");
        stage.cx.run_until_parked();
        copied().as_ref() == Some(&path)
    });

    main.click("rings");
    main.press("down end enter");
    stage.until("only the small things are there", || {
        main.shows("only-small") && main.shows("search")
    });
    main.click("show-all");
    stage.cx.run_until_parked();
    assert!(!main.shows("only-small"));
    main.click("as-rings");
    stage.until("the rings are there", || main.shows("rings"));

    main.click("as-table");
    stage.until("the table is there", || main.shows("search") && !main.shows("rings"));
    main.click("dashboard");
    stage.cx.run_until_parked();
    assert!(!main.shows("search"));
    main.click("disk-map");
    stage.until("the page is as it was", || main.shows("search") && main.shows("scan-again"));

    main.click("scan-again");
    stage.until("the folder is scanned again", || {
        main.shows("scan-again") && !main.shows("progress")
    });
}

/// Of two maps that the agent has saved, "Forget this map" takes the one that is shown.
#[gpui::test]
fn only_the_map_that_is_shown_is_forgotten(cx: &mut TestAppContext) {
    use dyno_core::protocol::{Reply, Request};
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let stage = Stage::new(cx);
    let main = stage.main();
    main.resize(1100.0, 900.0);
    main.click("disk-map");
    stage.until("the page is ready", || main.shows("scan"));
    let saved = || {
        let Ok(Reply::DiskScans(scans)) = stage.link().call(Request::DiskScans) else {
            panic!("the maps")
        };
        let saved = scans.into_iter().filter(|s| s.scanned_at.is_some());
        let mut names: Vec<_> = saved.map(|s| s.name).collect();
        names.sort();
        names
    };
    for name in ["films", "music"] {
        let folder = tmp.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("a.bin"), vec![7; 4096]).unwrap();
        // Without a map the button has the same words as the entry.
        if main.shows("scan") {
            main.click("scan");
        } else {
            main.click("pick-volume").click("Choose a folder…");
        }
        stage.until("the system is asked for a folder", || stage.cx.did_prompt_for_paths());
        stage.cx.simulate_path_prompt_response(|_| Some(vec![folder.clone()]));
        stage.until("it is scanned", || {
            main.shows("scan-again") && saved().iter().any(|n| n.contains(name))
        });
    }
    // A map is saved after its scan has ended.
    let on_disk = || stage.agent.shared().disk.cache().map_or(0, |cache| cache.list().len());
    stage.until("both are saved", || on_disk() == 2);
    // Only a map that an earlier agent has saved offers it.
    stage.agent_goes();
    stage.next_agent();
    stage.until("the next agent has both", || saved().len() == 2);
    let films = saved()[0].clone();
    main.click("pick-volume").click(&films);
    stage.until("the saved map is shown", || main.shows("saved") && main.shows("rings"));
    main.click("forget");
    stage.until("one is gone", || saved().len() == 1);
    assert!(saved()[0].contains("music"), "{:?}", saved());
    stage.until("the page has another one", || !main.shows(&films));
}
