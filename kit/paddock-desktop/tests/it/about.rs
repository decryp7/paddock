use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{ClipboardItem, TestAppContext};
use paddock_desktop::about::{self, About, RecordStore};
use paddock_desktop::{browser, windows};
use std::path::Path;
use std::sync::Arc;

const CHANGES: &str =
    "# Changelog\n\n## [1.2.0] - 2026-12-30\n\n### Added\n\n- A new page\n\n## [1.1.0] - 2026-11-01\n\n### Fixed\n\n- An old fault\n";

fn facts(version: &str, records: Option<&Path>) -> About {
    let licence: String = (1..=5000).map(|i| format!("line {i}\n")).collect();
    About::new("Kit test", version, Arc::new(RecordStore::new(records)))
        .build(Some("0123abcd"), Some("2026-12-30"))
        .releases_page("https://example.org/releases")
        .legal("mit", "MIT licence", licence)
        .unwrap()
        .changelog(CHANGES)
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
    let cx = app(cx, facts("1.2.0", None));
    cx.update(|cx| drop(about::show(cx)));
    let page = page("about", &cx);
    for fact in ["1.2.0", "0123abcd", "30 Dec 2026", "Updates are not available in this build"] {
        assert!(page.shows(fact), "{fact}");
    }
    page.click("copy-facts");
    let copied = cx.read_from_clipboard().as_ref().and_then(ClipboardItem::text).unwrap();
    assert!(copied.starts_with("Kit test\nVersion: 1.2.0\nCommit: 0123abcd\n"), "{copied}");
    let opened = cx.clone().update(|cx| browser::pretend(None, cx));
    page.click("releases");
    cx.run_until_parked();
    assert_eq!(*opened.lock().unwrap(), ["https://example.org/releases"]);
    // This build names no page of its own.
    assert!(!page.shows("homepage"));
}

#[gpui::test]
fn a_licence_opens_scrolls_and_closes(cx: &mut TestAppContext) {
    let cx = app(cx, facts("1.2.0", None));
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
    let cx = app(cx, facts("1.2.0", None).legal("long", "Long", words).unwrap());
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

#[gpui::test]
fn the_news_are_of_this_version_only(cx: &mut TestAppContext) {
    let known = app(cx, facts("1.2.0", None));
    known.update(|cx| drop(about::show_news(cx)));
    let news = page("news", &known);
    assert!(news.shows("A new page") && !news.shows("An old fault"));
    let other = app(cx, facts("1.3.0", None));
    other.update(|cx| drop(about::show_news(cx)));
    assert!(page("news", &other).shows("There are no notes for version 1.3.0."));
}

#[gpui::test]
fn the_news_come_by_themselves_once_after_an_update(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let comes = |version: &str| {
        let cx = app(cx, facts(version, Some(folder.path())));
        let shown = cx.update(|cx| about::news_after_update(cx).is_some());
        cx.run_until_parked();
        shown
    };
    assert!(!comes("1.1.0"), "the first run is no update");
    assert!(comes("1.2.0"));
    assert!(!comes("1.2.0"));
}

#[gpui::test]
fn without_facts_nothing_opens(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    assert!(cx.update(|cx| about::show(cx).is_none() && about::show_news(cx).is_none()));
}
