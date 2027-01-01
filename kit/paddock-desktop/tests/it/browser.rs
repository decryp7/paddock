//! A web address that no browser takes. Nothing here opens one.

use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{AppContext, ClipboardItem, Empty, TestAppContext};
use paddock_desktop::{browser, dialogs, frame, windows};

#[gpui::test]
fn an_address_that_no_browser_takes_is_given_to_the_person(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
        drop(windows::show("main", frame::window_options(), cx, |_, cx| cx.new(|_| Empty)));
    });
    cx.run_until_parked();
    let main = cx.read(|cx| windows::get("main", cx)).unwrap();
    let said = |address: &str| {
        cx.clone().update(|cx| browser::open(address, cx)).detach();
        cx.run_until_parked();
        let dialog = cx.read(|cx| dialogs::blocking(main.window_id(), cx));
        dialog.map(|d| Page::new("dialog", d, &cx))
    };
    let address = "https://example.org/?q=made+up";

    let got = cx.clone().update(|cx| browser::pretend(None, cx));
    assert!(said(address).is_none(), "the browser has it");
    assert_eq!(*got.lock().unwrap(), [address]);

    cx.clone().update(|cx| browser::pretend(Some("no browser was found"), cx));
    let text = format!("Reason: no browser was found.\n\nOpen this address yourself:\n{address}");
    let dialog = said(address).unwrap();
    assert!(dialog.shows("The browser did not open") && dialog.shows(&text));
    dialog.click("copy-address");
    cx.run_until_parked();
    let copied = cx.read_from_clipboard().as_ref().and_then(ClipboardItem::text);
    assert_eq!(copied.as_deref(), Some(address));

    // What is no web address never reaches the browser.
    let dialog = said("file:///etc/passwd").unwrap();
    assert!(dialog.shows("Reason: this web address cannot be opened (only http and https addresses are opened).\n\nOpen this address yourself:\nfile:///etc/passwd"));
    dialog.press("escape");
    cx.run_until_parked();
    assert!(cx.read(|cx| dialogs::blocking(main.window_id(), cx)).is_none());
}

#[gpui::test]
fn a_folder_that_does_not_open_is_given_to_the_person(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
        drop(windows::show("main", frame::window_options(), cx, |_, cx| cx.new(|_| Empty)));
    });
    cx.run_until_parked();
    let main = cx.read(|cx| windows::get("main", cx)).unwrap();
    let folder = std::path::absolute("made up").unwrap();
    let place = folder.display().to_string();
    let open = |fails| {
        let got = cx.clone().update(|cx| browser::pretend(fails, cx));
        cx.clone().update(|cx| browser::open_folder(&folder, cx)).detach();
        cx.run_until_parked();
        assert_eq!(*got.lock().unwrap(), [place.as_str()]);
        cx.read(|cx| dialogs::blocking(main.window_id(), cx))
    };
    assert!(open(None).is_none(), "it is open");
    let dialog = Page::new("dialog", open(Some("this folder is not there")).unwrap(), &cx);
    assert!(dialog.shows("The folder did not open"));
    assert!(dialog.shows(&format!("Reason: this folder is not there.\n\nOpen this folder yourself:\n{place}")));
    dialog.click("copy-folder");
    cx.run_until_parked();
    let copied = cx.read_from_clipboard().as_ref().and_then(ClipboardItem::text);
    assert_eq!(copied.as_deref(), Some(&*place));
}

/// A program that isn't started by `app::run`, as in a test, opens no browser.
#[gpui::test]
fn no_test_reaches_the_real_browser(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
        drop(windows::show("main", frame::window_options(), cx, |_, cx| cx.new(|_| Empty)));
    });
    cx.run_until_parked();
    cx.clone().update(|cx| browser::open("https://example.org/", cx)).detach();
    cx.run_until_parked();
    let main = cx.read(|cx| windows::get("main", cx)).unwrap();
    let dialog = cx.read(|cx| dialogs::blocking(main.window_id(), cx));
    Page::new("dialog", dialog.expect("it is said"), &cx).press("escape");
    cx.run_until_parked();
}
