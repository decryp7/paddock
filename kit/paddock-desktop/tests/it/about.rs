use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{ClipboardItem, TestAppContext};
use paddock_desktop::about::{self, About};
use paddock_desktop::app::Spec;
use paddock_desktop::menus::{self, Entry, Menu};
use paddock_desktop::updates::Published;
use paddock_desktop::{browser, windows};

const RELEASE: &str = "https://example.org/we/ours/releases/tag/kit-test-v1.2.0";

fn facts() -> About {
    let licence: String = (1..=5000).map(|i| format!("line {i}\n")).collect();
    About::new("Kit test", "1.2.0")
        .build(Some("0123abcd"), Some("2026-12-30"))
        .legal("mit", "MIT licence", licence)
        .unwrap()
}

fn app(cx: &TestAppContext, facts: About) -> TestAppContext {
    start(cx, Look::new(Accent::GRAPHITE), |cx| about::start(facts, cx).unwrap())
}

fn page(name: &str, cx: &TestAppContext) -> Page {
    cx.run_until_parked();
    Page::new(name, cx.read(|cx| windows::get(name, cx)).unwrap(), cx)
}

#[gpui::test]
fn about_shows_the_facts_and_copies_them(cx: &mut TestAppContext) {
    let cx = app(cx, facts());
    cx.update(|cx| drop(about::show(cx)));
    let page = page("about", &cx);
    for fact in ["1.2.0", "0123abcd", "30 Dec 2026", "Updates are not available in this build"] {
        assert!(page.shows(fact), "{fact}");
    }
    page.click("copy-facts");
    let copied = cx.read_from_clipboard().as_ref().and_then(ClipboardItem::text).unwrap();
    assert!(copied.starts_with("Kit test\nVersion: 1.2.0\nCommit: 0123abcd\n"), "{copied}");
    // This build names no page of its own, and no release's.
    assert!(!page.shows("homepage") && !page.shows("news"));
}

#[gpui::test]
fn a_licence_opens_scrolls_and_closes(cx: &mut TestAppContext) {
    let cx = app(cx, facts());
    cx.update(|cx| drop(about::show(cx)));
    let page = page("about", &cx);
    assert!(!page.shows("line 1"));
    page.click("mit");
    assert!(page.shows("line 1") && !page.shows("line 5000"));
    page.scroll("line 1", 0.0, -1_000_000.0);
    assert!(page.shows("line 5000"));
    page.click("mit");
    assert!(!page.shows("line 5000"));
    // The kit brings the licences of its fonts by itself.
    page.click("ibm-plex-sans");
    assert!(page.shows("This Font Software is licensed under the SIL Open Font License, Version 1.1."));
}

#[gpui::test]
fn a_long_line_of_a_licence_goes_on_in_the_next_one(cx: &mut TestAppContext) {
    let words = ["WARRANTY"; 100].join(" ");
    let cx = app(cx, facts().legal("long", "Long", words).unwrap());
    cx.update(|cx| drop(about::show(cx)));
    let page = page("about", &cx);
    page.click("long");
    for width in [520.0, 900.0] {
        page.resize(width, 700.0);
        let lines = (2..100).filter_map(|n| page.bounds(&["WARRANTY"; 100][..n].join(" ")));
        let right = lines.map(|l| f32::from(l.right())).fold(0.0, f32::max);
        assert!((width - 130.0..=width - 36.0).contains(&right), "{right} of {width}");
    }
}

/// "What's new" is the page of the running version's release, from About and from the menu. No window of the program shows it.
#[gpui::test]
fn what_is_new_opens_in_the_browser(cx: &mut TestAppContext) {
    let cx = app(cx, facts().release_page(Some(RELEASE.into())));
    let opened = cx.clone().update(|cx| browser::pretend(None, cx));
    cx.update(|cx| drop(about::show(cx)));
    let page = page("about", &cx);
    page.click("news");
    cx.run_until_parked();
    assert_eq!(*opened.lock().unwrap(), [RELEASE]);
    let list = "https://example.org/we/ours/releases/download/paddock-kit-test-latest/latest.json";
    let spec = Spec {
        id: "kit-test",
        name: "Kit test",
        version: "1.2.0",
        accent: Accent::GRAPHITE,
        schemes: &[],
        updates: Published::new("net.example.kit-test", Some("a key"), list),
    };
    let news = about::news(&spec).unwrap().keys("Mod+J");
    cx.update(|cx| menus::set("Kit test", vec![Menu::new("app", "Kit test", [Entry::from(news)])], cx))
        .unwrap();
    cx.update(|cx| page.window().update(cx, |_, w, _| w.activate_window())).unwrap();
    page.press("secondary-j");
    cx.run_until_parked();
    assert_eq!(*opened.lock().unwrap(), [RELEASE, RELEASE]);
    assert_eq!(cx.windows().len(), 1, "only the About window is open");
}

#[gpui::test]
fn without_facts_nothing_opens(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    assert!(cx.update(|cx| about::show(cx).is_none()));
}
