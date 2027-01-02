//! The page in a window in memory: over a made-up disk, and once over a folder that a real agent scans.

use super::model::{Ask, Model, View};
use super::rings::What;
use super::tests::{done as scanned, outside};
use super::tests::{id, inside, page, says};
use super::view::DiskMap;
use crate::app::tests::Stage;
use crate::data::made::standing;
use dyno_core::disk::scan::DiskScanStatus;
use gpui::test_support::{self, Page};
use gpui::theme::{Accent, Look};
use gpui::{point, px, AppContext, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, WindowOptions};
use std::cell::OnceCell;
use std::rc::Rc;

/// The page alone, without an agent.
struct Alone {
    page: Page,
    map: Entity<DiskMap>,
    cx: TestAppContext,
}

fn alone(cx: &TestAppContext, model: Model) -> Alone {
    in_a_window(test_support::start(cx, Look::new(Accent::MAGENTA), |_| {}), model)
}

fn in_a_window(cx: TestAppContext, model: Model) -> Alone {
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
    /// What was asked of the agent. The questions about folders get their answers.
    fn asked(&self) -> Vec<Ask> {
        let (mut cx, mut others) = (self.cx.clone(), Vec::new());
        self.map.update(&mut cx, |page, cx| {
            let asks = std::mem::take(&mut page.asked);
            page.changes(cx, |model| others = super::tests::read(model, asks));
        });
        cx.run_until_parked();
        others
    }

    /// The folders from the top to the one that is seen.
    fn way(&self) -> Vec<String> {
        assert_eq!(self.asked(), []);
        let (mut cx, mut way) = (self.cx.clone(), Vec::new());
        self.map.update(&mut cx, |page, cx| {
            page.changes(cx, |model| {
                way = model.seen.iter().flat_map(|s| &s.trail).map(|c| c.name.clone()).collect()
            });
        });
        way
    }

    /// The keyboard goes to the rings. In their corner is nothing to open.
    fn onto_rings(&self) -> &Page {
        let corner = self.page.bounds("rings").unwrap().origin;
        self.page.click_at(corner + point(px(4.0), px(4.0)))
    }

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

/// Nobody knows when the person chooses a folder. Until then every other page can be used. Without the mark at the question ([`asks_person`]
/// in commands.rs) the click would wait for the folder for ever.
#[gpui::test]
fn a_click_lands_while_a_folder_is_asked_for(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.resize(1100.0, 900.0);
    main.click("disk-map");
    stage.until("the page is ready", || main.shows("scan"));
    main.click("scan");
    stage.until("the system is asked for a folder", || stage.cx.did_prompt_for_paths());
    main.click("lists");
    stage.until("the lists are there", || main.shows("What goes online"));
    assert!(stage.cx.did_prompt_for_paths(), "the question is still open");
    stage.chooses(|cx| cx.simulate_path_prompt_response(|_| None));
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
    gpui::test_support::news::later(&map.cx, std::time::Duration::from_secs(5));
    assert!(!map.page.shows("copied"));
}

/// Used space that nobody counted yet is hatched in the bar and in the legend. With only another ground it looked free.
#[gpui::test]
fn what_is_not_counted_yet_does_not_look_free(cx: &mut TestAppContext) {
    let running = super::tests::scan(1, 9, Some(inside()), dyno_core::disk::scan::ScanState::Running);
    let hatched = |map: &Alone| ["not-counted-bar", "not-counted-legend"].map(|id| map.page.bounds(id).map(|at| f32::from(at.size.width)));
    let before = alone(cx, page(Vec::new()));
    let [Some(all), Some(square)] = hatched(&before) else {
        panic!("nothing is counted before the first scan")
    };
    before.page.vanish();
    let during = alone(cx, page(vec![running]));
    let [Some(rest), Some(_)] = hatched(&during) else {
        panic!("some of it is not counted")
    };
    assert!(square > 5.0 && all > 100.0 && rest < all, "{square}, {all} and {rest}");
    during.page.vanish();
    let done = alone(cx, page(vec![scanned(1)]));
    assert_eq!(hatched(&done), [None, None]);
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
        map.page.click_off("copy-path").click_off("reveal");
        assert_eq!(map.map.read_with(&map.cx, |page, _| page.acted), 0);
        map.page.vanish();
    }
}

/// Waits for the rings of the whole folder. The page says that the scan has ended while it still shows what it read before that, where a
/// folder can have no part yet: a click on its place would do nothing.
fn until_scanned(stage: &Stage, main: &Page) {
    stage.until("the folder is scanned and its rings are drawn", || {
        main.shows("scan-again") && main.shows("newest-rings")
    });
}

/// The scan ends while the page reads the folder: the end is said at once, and the rings are the newest after one more read.
#[gpui::test]
fn the_rings_are_the_newest_once_the_folder_was_read_after_the_scan(cx: &mut TestAppContext) {
    use dyno_core::disk::scan::ScanState;
    let status = |seq, state| says(Ok(super::tests::scan(1, seq, Some(inside()), state)));
    let mut map = alone(cx, page(vec![super::tests::scan(1, 1, Some(inside()), ScanState::Running)]));
    assert!(map.page.shows("newest-rings") && !map.page.shows("scan-again"));
    let mut asks = Vec::new();
    map.map.update(&mut map.cx, |page, cx| {
        page.changes(cx, |model| {
            asks = model.hears(status(2, ScanState::Running));
            assert_eq!(model.hears(status(3, ScanState::Done)), [], "one read at a time");
        });
    });
    assert!(map.page.shows("scan-again") && map.page.shows("rings"));
    assert!(!map.page.shows("newest-rings"));
    map.map.update(&mut map.cx, |page, cx| {
        page.changes(cx, |model| assert_eq!(super::tests::read(model, asks), []));
    });
    assert!(map.page.shows("newest-rings"));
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
    stage.chooses(|cx| cx.simulate_path_prompt_response(|_| Some(vec![disk.clone()])));
    until_scanned(&stage, &main);

    main.click_at(main.bounds("rings").unwrap().center() + gpui::point(gpui::px(70.0), gpui::px(0.0)));
    stage.until("the page is in the largest folder", || main.shows("crumb-0"));
    main.click("go-up");
    stage.until("the page is at the top again", || {
        !main.shows("crumb-0") && !main.shows("going") && main.shows("rings")
    });

    main.click("copy-path");
    let copied = || stage.cx.read_from_clipboard().and_then(|item| item.text());
    stage.until("the path is copied", || copied().is_some());
    assert_eq!(copied().unwrap(), std::fs::canonicalize(&disk).unwrap().to_string_lossy());

    main.click("rings");
    main.press("down end enter");
    stage.until("only the small things are there", || {
        main.shows("only-small") && main.shows("search")
    });
    main.click("show-all");
    stage.rests();
    assert!(!main.shows("only-small"));
    main.click("as-rings");
    stage.until("the rings are there", || main.shows("rings"));

    main.click("as-table");
    stage.until("the table is there", || main.shows("search") && !main.shows("rings"));
    main.click("dashboard");
    stage.rests();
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
        stage.chooses(|cx| cx.simulate_path_prompt_response(|_| Some(vec![folder.clone()])));
        stage.until("it is scanned", || {
            main.shows("scan-again") && saved().iter().any(|n| n.contains(name))
        });
    }
    // A map is saved after its scan has ended.
    let on_disk = || stage.agent.shared().disk.cache().map_or(0, |cache| cache.list().unwrap().len());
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

/// The largest folder at the top is right of the middle.
fn beside_the_middle(page: &Page) -> gpui::Point<gpui::Pixels> {
    let rings = page.bounds("rings").unwrap();
    // The hole goes to a third of the way out, and the first ring to a half.
    let out = rings.size.width.min(rings.size.height) / 2.0 - px(4.0);
    rings.center() + point(out * 0.42, px(0.0))
}

fn click_other_at(page: &Page, cx: &TestAppContext, at: gpui::Point<gpui::Pixels>) {
    let mut cx = VisualTestContext::from_window(page.window(), cx);
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.update(gpui::test::TestWindowExt::render_frame);
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
}

/// The page two folders deep.
fn in_films(view: View) -> Model {
    let mut model = page(vec![scanned(1)]);
    let mut asks = model.set_view(view);
    for folder in ["Work", "films"] {
        super::tests::read(&mut model, asks);
        asks = model.open(id(folder));
    }
    super::tests::read(&mut model, asks);
    model
}

/// A long scan can be stopped, and each button is about its own map.
#[gpui::test]
fn each_button_asks_for_its_own_map(cx: &mut TestAppContext) {
    use super::tests::{of, scan};
    use dyno_core::disk::scan::{DiskTarget, ScanState};
    let running = || scan(1, 9, Some(inside()), ScanState::Running);
    let again = || DiskScanStatus {
        replaces: Some(1),
        ..scan(2, 9, Some(inside()), ScanState::Running)
    };
    let unread = |no_access: bool| {
        let mut status = scanned(1);
        status.progress.unreadable = 2;
        if no_access {
            (status.needs_full_disk_access, status.progress.bytes) = (true, 0);
        }
        vec![status]
    };
    let studio = Ask::Start {
        target: DiskTarget::Volume { id: "Studio".into() },
        replaces: None,
    };
    for (scans, button, wanted) in [
        (vec![running()], "cancel", Ask::Cancel(of(1, 1))),
        (vec![scanned(1), again()], "cancel", Ask::Cancel(of(1, 2))),
        (unread(false), "read-again", Ask::Retry(of(1, 1))),
        (unread(true), "read-again", Ask::Retry(of(1, 1))),
        (vec![], "scan", studio),
        (vec![], "scan-folder", Ask::Folder),
    ] {
        let map = alone(cx, page(scans));
        map.page.click(button);
        assert_eq!(map.asked(), [wanted], "{button}");
        map.page.vanish();
    }
    let map = alone(cx, page(vec![scanned(1), again()]));
    map.page.click("watch");
    assert_eq!(map.asked(), []);
    assert!(
        map.page.shows("progress") && !map.page.shows("watch"),
        "the new map is seen as it grows"
    );
}

#[gpui::test]
fn the_keys_and_the_middle_lead_up_and_to_the_top(cx: &mut TestAppContext) {
    let deep = ["Studio", "Work", "films"];
    let to_top = if cfg!(target_os = "macos") { "cmd-shift-up" } else { "ctrl-home" };
    let mut keys = vec![("secondary-up", 2), ("alt-up", 2), ("alt-left", 2), (to_top, 1)];
    if cfg!(target_os = "macos") {
        keys.push(("cmd-[", 2));
    }
    for view in [View::Rings, View::Table] {
        for (key, left) in &keys {
            let map = alone(cx, in_films(view));
            // The keyboard is on this page, and in no part that has keys of its own.
            map.page.click(if view == View::Rings { "as-rings" } else { "as-table" });
            assert_eq!(map.way(), deep);
            map.page.press(key);
            assert_eq!(map.way(), deep[..*left], "{view:?} {key}");
            map.page.vanish();
        }
    }
    let map = alone(cx, in_films(View::Table));
    map.page.click("search");
    for (key, _) in &keys {
        map.page.press(key);
        assert_eq!(map.way(), deep, "{key} belongs to the text");
    }
    map.page.vanish();
    let map = alone(cx, in_films(View::Rings));
    map.page.click("rings");
    assert_eq!(map.way(), deep[..2], "the middle");
    map.onto_rings().press("backspace");
    assert_eq!(map.way(), deep[..1]);
    map.page.press("down space");
    assert_eq!(map.way(), deep[..2], "Space opens as Enter does");
}

#[gpui::test]
fn each_folder_of_the_path_leads_to_itself(cx: &mut TestAppContext) {
    let deep = ["Studio", "Work", "films"];
    for step in [0, 1] {
        let map = alone(cx, in_films(View::Rings));
        map.page.click(&format!("crumb-{step}"));
        assert_eq!(map.way(), deep[..=step]);
        map.page.vanish();
    }
}

/// The path above the rings names the new folder at once, while the rings are still those of the folder that is left.
#[gpui::test]
fn the_buttons_of_a_folder_that_is_left_do_nothing(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    // The map is of another agent, so whatever is asked about it is refused in words.
    let map = in_a_window(stage.cx.clone(), in_films(View::Rings));
    map.page.click("go-up").click_off("copy-path").click_off("reveal");
    assert!(map.page.shows("going"));
    let acted = || map.map.read_with(&map.cx, |page, _| page.acted);
    assert_eq!(acted(), 0, "a button did something with the folder that is left");
    for (button, times) in [("copy-path", 1), ("reveal", 2)] {
        assert_eq!(map.way(), ["Studio", "Work"]);
        assert!(!map.page.shows("going"));
        map.page.click(button);
        assert_eq!(acted(), times, "{button}");
        stage.until("the button says why not", || map.page.shows("trouble"));
        map.page.click("dismiss");
    }
}

#[gpui::test]
fn a_right_click_on_the_rings_is_about_the_part_below_it(cx: &mut TestAppContext) {
    let map = alone(cx, page(vec![scanned(1)]));
    click_other_at(&map.page, &map.cx, map.page.bounds("rings").unwrap().center());
    assert!(!map.page.shows("menu-open"), "the middle has no menu");
    click_other_at(&map.page, &map.cx, beside_the_middle(&map.page));
    map.page.click("menu-open");
    assert_eq!(map.way(), ["Studio", "Work"]);
}

/// The rest of a long folder, and a note that the person has read.
#[gpui::test]
fn show_more_reads_on_and_dismiss_takes_the_note_away(cx: &mut TestAppContext) {
    let mut model = page(vec![scanned(1)]);
    let long = |model: &mut Model, asks: Vec<Ask>| {
        let [Ask::Level { read, offset: 0 }] = &asks[..] else {
            panic!("{asks:?}")
        };
        model.level_came(read.clone(), says(Ok(super::tests::level(1..257, Some(256)))))
    };
    let asks = model.set_view(View::Table);
    assert_eq!(long(&mut model, asks), []);
    model.done(Some("No.".into()));
    let map = alone(cx, model);
    map.page.click("dismiss");
    assert!(!map.page.shows("trouble"));
    map.page.click("more");
    let (mut cx, mut next) = (map.cx.clone(), Vec::new());
    map.map.update(&mut cx, |page, cx| {
        let asks = std::mem::take(&mut page.asked);
        page.changes(cx, |model| next = long(model, asks));
    });
    assert!(
        matches!(next[..], [Ask::Level { offset: 256, .. }]),
        "the rows after them: {next:?}"
    );
}

/// Without the rings the list is there, and either can be asked for again.
#[gpui::test]
fn a_folder_that_could_not_be_read_can_be_read_again(cx: &mut TestAppContext) {
    for (no_rings, part) in [(true, "no-rings"), (false, "no-map")] {
        let mut model = page(vec![scanned(1)]);
        for ask in model.open(id("Work")) {
            match ask {
                Ask::Level { read, .. } if !no_rings => model.level_came(read, says(Err("No folder."))),
                Ask::Rings(read) if no_rings => model.rings_came(read, says(Err("No rings."))),
                other => super::tests::read(&mut model, vec![other]),
            };
        }
        let map = alone(cx, model);
        assert!(map.page.shows(part) && !map.page.shows("rings"), "{part}");
        assert_eq!(map.page.shows(&format!("thing-{:?}", What::Node(id("films")))), no_rings, "{part}");
        map.page.click("again");
        assert_eq!(map.way(), ["Studio", "Work"]);
        assert!(!map.page.shows(part) && map.page.shows("rings"), "{part}");
        map.page.vanish();
    }
}

#[gpui::test]
fn a_volume_is_chosen_in_the_menu_and_one_without_an_answer_is_not_scanned(cx: &mut TestAppContext) {
    use dyno_core::disk::scan::DiskTarget;
    use dyno_core::disk::volume::VolumeLocation;
    let unknown = super::tests::volume("Old", VolumeLocation::External { bus: None });
    let mut silent = super::tests::volume("Silent", VolumeLocation::External { bus: Some("USB".into()) });
    silent.reachable = false;
    let mut model = page(Vec::new());
    model.volumes_came(says(Ok(vec![inside(), outside(), unknown, silent])));
    let map = alone(cx, model);
    assert!(map.page.shows("Scan Studio"));
    let free = "12~KB free".replace('~', "\u{a0}");
    for (label, scan, does) in [
        (format!("Archive (APFS, USB), {free}"), "Scan Archive", Some("Archive")),
        (format!("Old (APFS, external), {free}"), "Scan Old", Some("Old")),
        ("Silent (APFS, USB), Not answering".into(), "Scan Silent", None),
    ] {
        map.page.click("pick-volume").click(&label);
        assert!(map.page.shows(scan), "{label}");
        match does {
            Some(_) => map.page.click("scan"),
            None => map.page.click_off("scan"),
        };
        let wanted = does.map(|id| Ask::Start {
            target: DiskTarget::Volume { id: id.into() },
            replaces: None,
        });
        assert_eq!(map.asked(), Vec::from_iter(wanted), "{label}");
        let mut cx = map.cx.clone();
        map.map.update(&mut cx, |page, cx| page.changes(cx, |model| model.starting = false));
    }
}

/// In a small window the page scrolls, and nothing is cut at its side.
#[gpui::test]
fn the_last_row_is_reached_in_a_small_window(cx: &mut TestAppContext) {
    const LOW: f32 = 440.0;
    for view in [View::Rings, View::Table] {
        let mut status = scanned(1);
        (status.progress.unreadable, status.truncated) = (2, true);
        let mut model = page(vec![status]);
        let asks = model.set_view(view);
        super::tests::read(&mut model, asks);
        let map = alone(cx, model);
        map.page.resize(900.0, LOW);
        for part in ["scan-again", "as-table", "read-again"] {
            assert!(map.page.bounds(part).unwrap().right() <= px(900.0), "{view:?} {part}");
        }
        let last = format!("thing-{:?}", What::Node(id("Photos")));
        // Nothing shows that the page scrolls when it all fits.
        let hidden = map.page.bounds(&last).is_none_or(|row| row.bottom() > px(LOW));
        assert!(hidden, "{view:?}: it fits");
        map.page.scroll("pick-volume", 0.0, -5000.0);
        let row = map.page.bounds(&last).unwrap();
        assert!(
            row.top() >= px(0.0) && row.bottom() <= px(LOW) && row.right() <= px(900.0),
            "{view:?} {row:?}"
        );
        map.page.vanish();
    }
}

/// A folder that the agent of the window has scanned to its end.
fn scanned_folder(cx: &TestAppContext, disk: &std::path::Path) -> (Stage, Page) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.resize(1100.0, 900.0);
    main.click("disk-map");
    stage.until("the page is ready", || main.shows("scan"));
    main.click("scan");
    stage.until("the system is asked for a folder", || stage.cx.did_prompt_for_paths());
    stage.chooses(|cx| cx.simulate_path_prompt_response(|_| Some(vec![disk.to_path_buf()])));
    until_scanned(&stage, &main);
    (stage, main)
}

/// The answer shows that each button sent its own question, and a refusal is said (602, 627).
#[gpui::test]
fn each_button_sends_its_own_question_and_a_refusal_is_said(cx: &mut TestAppContext) {
    use crate::link::Sink;
    use dyno_core::disk::scan::ScanState;
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let disk = std::fs::canonicalize(tmp.path()).unwrap().join("made-up");
    std::fs::create_dir(&disk).unwrap();
    std::fs::write(disk.join("cut.mov"), vec![7; 4096]).unwrap();
    let (stage, main) = scanned_folder(cx, &disk);
    let real = stage.agent.shared().disk.scans().pop().unwrap();
    let news = |later: u64, state: ScanState, no_access: bool, bytes: u64| {
        let mut status = real.clone();
        (status.seq, status.state) = (real.seq + later, state);
        (status.needs_full_disk_access, status.progress.bytes, status.progress.unreadable) = (no_access, bytes, 2);
        stage.shell().disk_scan(status);
    };
    let settings = "This agent has no system to ask.";
    let nothing = "Every folder of that scan was read; there is nothing to read again.";
    // The settings can be opened where nothing was read, and beside the folders that were left out.
    for (later, bytes, place) in [(100, 0, "no-map"), (101, 10, "unreadable")] {
        news(later, ScanState::Done, true, bytes);
        stage.until("the way to the settings is there", || {
            main.shows(place) && main.shows("full-disk-access")
        });
        main.click("full-disk-access");
        stage.until("the agent refused the settings", || main.shows(settings));
        main.click("dismiss").click("read-again");
        stage.until("the agent has nothing to read again", || main.shows(nothing));
        main.click("dismiss");
        assert!(!main.shows("trouble"));
    }
    // To stop a scan that has ended is no fault: the answer takes the earlier trouble away.
    main.click("read-again");
    stage.until("there is trouble", || main.shows(nothing));
    news(102, ScanState::Running, false, 10);
    stage.until("it can be stopped", || main.shows("cancel"));
    assert!(main.shows("trouble"));
    main.click("cancel");
    stage.until("the agent stopped it", || !main.shows("trouble"));
}

/// "Show in Finder" and "Copy path" are about the folder that is meant, and a folder that is gone is said.
#[gpui::test]
fn a_folder_is_shown_by_the_system_and_its_path_is_copied(cx: &mut TestAppContext) {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let disk = std::fs::canonicalize(tmp.path()).unwrap().join("made-up");
    std::fs::create_dir_all(disk.join("films")).unwrap();
    std::fs::write(disk.join("films").join("cut.mov"), vec![7; 4096]).unwrap();
    let (stage, main) = scanned_folder(cx, &disk);
    let shown = || {
        let log = crate::testrig::noted(&stage.agent.log);
        log.iter()
            .filter_map(|l| l.strip_prefix("shows ").map(str::to_string))
            .collect::<Vec<_>>()
    };
    let (whole, films) = (
        disk.to_string_lossy().into_owned(),
        disk.join("films").to_string_lossy().into_owned(),
    );
    main.click("reveal");
    stage.until("the system shows it", || shown() == [whole.clone()]);
    click_other_at(&main, &stage.cx, beside_the_middle(&main));
    main.click("menu-reveal");
    stage.until("the system shows the other", || shown() == [whole.clone(), films.clone()]);
    click_other_at(&main, &stage.cx, beside_the_middle(&main));
    main.click("menu-path");
    let copied = || stage.cx.read_from_clipboard().and_then(|item| item.text());
    stage.until("the path is copied", || copied().is_some());
    assert_eq!(copied().unwrap(), films);
    std::fs::remove_file(disk.join("films").join("cut.mov")).unwrap();
    std::fs::remove_dir(disk.join("films")).unwrap();
    std::fs::remove_dir(&disk).unwrap();
    assert!(!main.shows("trouble"));
    main.click("reveal");
    stage.until("it is said", || main.shows("trouble"));
}
