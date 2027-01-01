//! Each dialog over the real agent. Its programs, files and addresses are made up, and nothing opens a browser.

use crate::app::tests::{path, Stage};
use crate::data;
use dyno_core::jobs::{JobKind, JobSpec};
use dyno_core::ports::PlatformError;
use dyno_core::process::{Locker, ProcessRef};
use dyno_core::read_via::ReadVia;
use dyno_core::weblinks::HashSource;
use dyno_platform::fake::{process, FakeOp};
use gpui::test_support::Page;
use gpui::{SharedString, TestAppContext};
use paddock_desktop::{browser, dialogs};
use paddock_jobs::wire::WireState;

type Opens = fn(SharedString, ProcessRef, &mut gpui::Window, &mut gpui::App);

fn editor() -> ProcessRef {
    process(10, "editor", 1.0).reference()
}

fn open(stage: &Stage, what: Opens) -> Page {
    let main = stage.main().window();
    let mut cx = stage.cx.clone();
    main.update(&mut cx, |_, window, cx| what("editor".into(), editor(), window, cx))
        .unwrap();
    stage.until("the dialog is open", || dialog(stage).is_some());
    dialog(stage).unwrap()
}

fn dialog(stage: &Stage) -> Option<Page> {
    let main = stage.main().window().window_id();
    let window = stage.cx.read(|cx| dialogs::blocking(main, cx))?;
    Some(Page::new("dialog", window, &stage.cx))
}

#[gpui::test]
fn the_programs_that_hold_a_file_are_listed(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let fake = &stage.agent.fake;
    fake.with(|s| {
        let holds = Locker::new(editor(), "editor".into(), None);
        s.lockers.insert(path("made/up").into(), vec![holds]);
    });
    let page = open(&stage, |_, _, window, cx| super::find_lockers(window, cx));
    page.press("enter");
    assert!(!page.shows("lockers-found") && !page.shows("lockers-none"), "nothing was asked");
    page.type_text(&path("made/up")).press("enter");
    stage.until("the program is there", || page.shows("lockers-found"));
    assert!(page.shows("editor (PID 10)"));
    page.press("secondary-a").type_text(&path("other"));
    assert!(
        page.shows("lockers-found") && page.shows(&path("made/up")),
        "the answer says which path it is about"
    );
    page.click("lockers-find");
    stage.until("nothing holds it", || page.shows("lockers-none"));
    // Nothing found where Dyno may not look is not "nothing holds it": the answer from before is old, and the reason stands beside it.
    fake.with(|s| s.lockers_out_of_sight = 3);
    page.click("lockers-find");
    stage.until("the reason is there", || {
        page.shows("lockers-reason") && page.shows("lockers-above")
    });
    fake.with(|s| s.lockers_out_of_sight = 0);
    page.click("lockers-find");
    stage.until("every process was in sight", || {
        page.shows("lockers-none") && !page.shows("lockers-reason")
    });
    fake.fail(FakeOp::Lockers, PlatformError::Failed("The system did not answer.".into()));
    page.click("lockers-find");
    stage.until("the reason is there", || {
        page.shows("lockers-reason") && page.shows("lockers-above")
    });
    page.click("lockers-close");
    stage.until("it is closed", || dialog(&stage).is_none());
}

/// Who found the programs, with the way out that each reason has (610).
#[gpui::test]
fn the_line_about_the_helper_leads_to_what_helps(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let holds = |via| {
        let one = Locker::new(editor(), "editor".into(), None).with_via(via);
        stage.agent.fake.with(|s| s.lockers.insert(path("made/up").into(), vec![one]));
    };
    let page = open(&stage, |_, _, window, cx| super::find_lockers(window, cx));
    page.type_text(&path("made/up"));
    for (via, label) in [
        (ReadVia::needs_admin("Why"), "Turn on administrator readings"),
        (ReadVia::needs_update("Why"), "Update the helper"),
    ] {
        holds(via);
        page.click("lockers-find");
        stage.until("the reason is there", || page.shows(label));
        page.click("lockers-source-step");
        let settings = stage.window("settings");
        stage.until("its settings are there", || settings.shows("Not available here"));
        settings.vanish();
    }
    holds(ReadVia::retry("Why"));
    page.click("lockers-find");
    stage.until("it can be tried again", || page.shows("Try again"));
    holds(ReadVia::Helper);
    page.click("lockers-source-step");
    stage.until("the helper read it", || page.shows("lockers-source-helper"));
    assert!(page.shows("editor (PID 10)") && !page.shows("lockers-source-step"));
    page.click("lockers-close");
    stage.until("it is closed", || dialog(&stage).is_none());
}

/// The agent refuses a path that isn't a whole one, and the dialog says what to type.
#[gpui::test]
fn a_part_of_a_path_is_refused_with_what_to_do(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = open(&stage, |_, _, window, cx| super::find_lockers(window, cx));
    page.type_text("made/up").press("enter");
    stage.until("the refusal is there", || page.shows("Give the full path of the file."));
    assert!(!page.shows("lockers-found") && !page.shows("lockers-none"));
    page.press("secondary-a").type_text(&path("made/up")).press("enter");
    stage.until("the whole path is looked for", || page.shows("lockers-none"));
    assert!(!page.shows("Give the full path of the file."));
    page.click("lockers-close");
    stage.until("it is closed", || dialog(&stage).is_none());
}

#[gpui::test]
fn who_holds_a_file_is_old_without_the_agent_and_the_next_one_looks_again(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = open(&stage, |_, _, window, cx| super::find_lockers(window, cx));
    page.type_text(&path("made/up")).press("enter");
    stage.until("nothing holds it", || page.shows("lockers-none"));
    stage.agent.fake.with(|s| {
        let holds = Locker::new(editor(), "editor".into(), None);
        s.lockers.insert(path("made/up").into(), vec![holds]);
    });
    stage.agent_goes();
    assert!(page.shows("lockers-above") && page.shows("lockers-none"));
    stage.next_agent();
    stage.until("the next agent looked", || {
        page.shows("lockers-found") && !page.shows("lockers-above")
    });
    assert!(page.shows("editor (PID 10)"));
    page.click("lockers-close");
    stage.until("it is closed", || dialog(&stage).is_none());
}

/// What the program would open. Only a click may add to it.
fn sent(stage: &Stage) -> Option<String> {
    stage.opened()
}

#[gpui::test]
fn nothing_goes_out_before_the_click(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = open(&stage, |name, _, window, cx| super::search_the_web(name, window, cx));
    page.press("escape");
    stage.until("it is closed", || dialog(&stage).is_none());
    assert_eq!(sent(&stage), None);
    let page = open(&stage, |_, _, window, cx| {
        super::search_the_web("editor 123e4567-e89b-12d3-a456-426614174000".into(), window, cx);
    });
    stage.until("the agent cleaned it", || page.shows("search-for"));
    page.click("search-go");
    stage.until("it is closed", || dialog(&stage).is_none());
    let url = sent(&stage).unwrap();
    assert!(url.contains("editor") && !url.contains("123e4567"), "{url}");

    let page = open(&stage, |name, _, window, cx| super::search_the_web(name, window, cx));
    let before = sent(&stage);
    stage.until("the field takes text", || page.shows("search-for"));
    page.press("secondary-a backspace enter");
    assert!(dialog(&stage).is_some() && sent(&stage) == before, "nothing to search for");
    page.type_text("made up words").click("search-go");
    stage.until("it is closed", || dialog(&stage).is_none());
    let url = sent(&stage).unwrap();
    assert!(url.starts_with("https://") && url.contains("made+up+words"), "{url}");
}

/// The real desk, with a browser that is made up: the person gets the address, and then the dialog has done its work.
#[gpui::test]
fn a_browser_that_does_not_open_gives_the_person_the_address(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let file = tmp.path().join("editor");
    std::fs::write(&file, "abc").unwrap();
    runs(&stage, &file);
    stage.cx.update(|cx| {
        let desk = crate::desk::Windows::start(|_| unreachable!("no window is asked for"), cx);
        data::link(cx).clone().update(cx, |link, _| link.has_desk(desk));
    });
    let cases: [(Opens, &str, &str); 2] = [
        (
            |name, _, window, cx| super::search_the_web(name, window, cx),
            "search-for",
            "search-go",
        ),
        (super::search_the_hash, "hash-copy", "hash-open"),
    ];
    for (what, ready, go) in cases {
        let got = stage.cx.update(|cx| browser::pretend(Some("no browser was found"), cx));
        let page = open(&stage, what);
        stage.until("it is ready", || page.shows(ready));
        page.click(go);
        let over = || stage.cx.read(|cx| dialogs::blocking(page.window().window_id(), cx));
        stage.until("the person is told", || over().is_some());
        let told = Page::new("told", over().unwrap(), &stage.cx);
        let tried = got.lock().unwrap().clone();
        let [url] = &tried[..] else { panic!("{go}: {tried:?}") };
        let why = format!("Reason: no browser was found.\n\nOpen this address yourself:\n{url}");
        assert!(told.shows(&why) && page.shows(ready), "{go}: {why}");
        told.click("copy-address");
        stage.until("both are closed", || dialog(&stage).is_none());
        let copied = stage.cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.as_ref(), Some(url), "{go}");

        let got = stage.cx.update(|cx| browser::pretend(None, cx));
        let page = open(&stage, what);
        stage.until("it is ready again", || page.shows(ready));
        page.click(go);
        stage.until("it is closed", || dialog(&stage).is_none());
        assert_eq!(*got.lock().unwrap(), std::slice::from_ref(url), "{go}");
    }
}

/// The real desk hands the page of the Windows settings on, and its reason comes back.
#[gpui::test]
fn the_desk_opens_a_page_of_the_settings_or_says_why_not(cx: &mut TestAppContext) {
    use crate::front::Desk;
    cx.executor().allow_parking();
    let desk = cx.update(|cx| crate::desk::Windows::start(|_| unreachable!("no window is asked for"), cx));
    for (fails, says) in [(None, Ok(())), (Some("no such page"), Err("no such page".to_owned()))] {
        let got = cx.update(|cx| browser::pretend(fails, cx));
        let desk = desk.clone();
        let asked = std::thread::spawn(move || desk.open_settings("ms-settings:made-up"));
        paddock_testkit::wait::wait_until("it answered", || {
            cx.run_until_parked();
            asked.is_finished()
        });
        assert_eq!(asked.join().unwrap(), says);
        assert_eq!(*got.lock().unwrap(), ["ms-settings:made-up"]);
    }
}

/// Without the agent "Try again" asks for a connection. The next agent does by itself what was asked for.
#[gpui::test]
fn try_again_brings_the_agent(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let file = tmp.path().join("editor");
    std::fs::write(&file, "abc").unwrap();
    runs(&stage, &file);
    let comes = || stage.agent.refuses.store(false, std::sync::atomic::Ordering::SeqCst);

    stage.agent_goes();
    let page = open(&stage, |name, _, window, cx| super::search_the_web(name, window, cx));
    stage.until("nobody cleans it", || page.shows("dialog-failed") && page.shows("search-again"));
    comes();
    page.click("search-again");
    stage.until("the next agent cleaned it", || {
        page.shows("search-for") && !page.shows("dialog-failed")
    });
    page.click("search-cancel");
    stage.until("it is closed", || dialog(&stage).is_none());

    stage.agent_goes();
    let page = open(&stage, |name, process, window, cx| {
        super::search_the_hash(name, process, window, cx)
    });
    stage.until("nobody reads the file", || page.shows("hash-file-again"));
    comes();
    page.click("hash-file-again");
    stage.until("the hash is there", || page.shows("hash-copy"));
    page.click("hash-close");
}

/// The field comes while the mouse button is down on Cancel, which stands below it.
#[gpui::test]
fn a_click_on_cancel_arrives_while_the_text_comes(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.agent_goes();
    let page = open(&stage, |name, _, window, cx| super::search_the_web(name, window, cx));
    stage.until("nobody cleans it", || page.shows("search-again"));
    let before = page.bounds("search-cancel");
    let held = page.hold("search-cancel", 0.0, 0.0);
    stage.next_agent();
    stage.until("the text is there", || page.shows("search-for"));
    assert_eq!(page.bounds("search-cancel"), before);
    held.release();
    stage.until("it is closed", || dialog(&stage).is_none());
}

/// Has the agent see the made-up editor, whose program is this file.
fn runs(stage: &Stage, file: &std::path::Path) {
    let mut editor = process(10, "editor", 1.0);
    editor.exe = Some(file.to_str().unwrap().into());
    stage.agent.fake.with(|s| s.processes = vec![editor]);
    stage.main().click("processes");
    stage.until("the agent knows it", || stage.main().shows("cpu Editor: 1\u{a0}%"));
}

/// No file is read before the test says so. So the reading can't be over before the dialog closes, however fast the computer is.
#[gpui::test]
fn who_closes_the_dialog_or_quits_ends_the_reading(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let file = tmp.path().join("editor");
    std::fs::write(&file, "abc").unwrap();
    runs(&stage, &file);
    let shared = stage.agent.shared();
    let goes = || {
        let all = shared.jobs.statuses();
        let mut goes = all
            .into_iter()
            .filter(|j| j.kind == JobKind::FileHash.slug() && matches!(j.state, WireState::Queued | WireState::Running(_)));
        goes.next().map(|j| j.id)
    };
    let opens = || {
        open(&stage, |name, process, window, cx| {
            super::search_the_hash(name, process, window, cx)
        })
    };
    let held = shared.hasher.holds();
    let page = opens();
    stage.until("the agent reads", || goes().is_some());
    let first = goes().unwrap();
    page.click("hash-close");
    // The agent begins another one for the same file only when the first is cancelled.
    let source = HashSource::Process(editor());
    let begins = || shared.jobs.start(&shared, JobSpec::FileHash { source: source.clone() }).unwrap().id;
    stage.until("the first one is cancelled", || begins() != first);
    drop(held);
    stage.until("both ended", || goes().is_none());

    // The dialog is still open when Dyno quits.
    std::fs::write(&file, "abcd").unwrap();
    let held = shared.hasher.holds();
    let page = opens();
    stage.until("the agent reads again", || goes().is_some());
    // The file is not let go before Dyno has quit, so a quit that waits for the reading would never end.
    let link = stage.link();
    let quits = std::thread::spawn(move || link.quit());
    stage.until("Dyno has quit, whatever is still being read", || quits.is_finished());
    assert!(!stage.agent.runs());
    drop(held);
    page.click("hash-close");
}

#[gpui::test]
fn the_hash_is_computed_here_and_only_a_click_opens_the_page(cx: &mut TestAppContext) {
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let stage = Stage::new(cx);
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let file = tmp.path().join("editor");
    runs(&stage, &file);
    let page = open(&stage, |name, process, window, cx| {
        super::search_the_hash(name, process, window, cx)
    });
    stage.until("there is no such file", || page.shows("hash-file-again"));
    std::fs::write(&file, "abc").unwrap();
    page.click("hash-file-again");
    stage.until("the hash is there", || page.shows("hash-copy"));
    page.click("hash-copy");
    let copied = stage.cx.read(|cx| cx.read_from_clipboard()).and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some(ABC));
    // Without the agent, and with another one, it is the hash from before.
    stage.agent_goes();
    assert!(page.shows("hash-file-above") && page.shows("hash-copy"));
    page.click_off("hash-open");
    assert!(!page.shows("dialog-failed"), "the button is off without the agent");
    stage.next_agent();
    assert!(page.shows("hash-file-above"));
    page.click_off("hash-open");
    assert!(!page.shows("dialog-failed"), "the button is off for the hash of another agent");
    page.click("hash-file-again");
    stage.until("it was read again", || page.shows("hash-copy") && !page.shows("hash-file-above"));
    assert_eq!(sent(&stage), None);
    page.click("hash-open");
    stage.until("it is closed", || dialog(&stage).is_none());
    assert!(sent(&stage).unwrap().ends_with(ABC));
}

/// The buttons in the text of a dialog, and what they are for.
const INSIDE: [(&str, &str, &str); 8] = [
    ("dialogs/lockers.rs", "\"lockers-find\"", "It looks for what the field above names."),
    ("dialogs/web_search.rs", "\"search-again\"", "It reads what is missing in the text."),
    ("pages/alarms/rule_window.rs", "id", "It is a choice."),
    ("pages/alarms/rule_window.rs", "id", "It changes the number beside it."),
    ("pages/lists/add.rs", "\"add-file\"", "It fills the field beside it."),
    (
        "pages/lists/edit.rs",
        "\"duplicates-again\"",
        "It reads what is missing in the text.",
    ),
    ("pages/power/schedule_form.rs", "(\"day\", i)", "It is a choice."),
    ("pages/power/schedule_form.rs", "\"workdays\"", "It makes the choices beside it."),
];

/// The buttons that a file with dialogs makes outside `buttons`.
fn inside(source: &str) -> Vec<&str> {
    let own = source.split("\nmod tests {").next().unwrap();
    let behind = |part| str::split_once(part, "\n    }\n").expect("the function ends").1;
    let mut parts = own.split("\n    fn buttons(");
    let texts = parts.next().into_iter().chain(parts.map(behind));
    let made = |text| {
        let named = |makes| {
            str::split(text, makes).skip(1).map(|rest| {
                let line = rest.lines().next().unwrap();
                let (id, _) = line.split_once(", Kind::").or_else(|| line.split_once(',')).unwrap_or((line, ""));
                id
            })
        };
        named("Button::new(").chain(named("(close(")).collect::<Vec<_>>()
    };
    texts.flat_map(made).collect()
}

/// A button that answers stands in the last row, which is always in view and doesn't move under a press. In the text a person would have
/// to scroll to it on a low display.
#[test]
fn no_button_that_answers_a_dialog_stands_in_its_text() {
    let made =
        "impl OwnButtons for A {\n    fn inside() {\n        Button::new(\"b\", Kind::Main, \"B\");\n    }\n\n    fn buttons() {\n        \
        Button::new(\"c\", Kind::Main, \"C\");\n    }\n}\n\nfn helps() {\n    buttons(cx).child(close(\"d\", \"D\"));\n}\n";
    assert_eq!(inside(made), ["\"b\"", "\"d\""], "it sees them");
    let mut all = Vec::new();
    data::words_of_now::sources(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), "", &mut all);
    all.retain(|(_, source)| source.contains("OwnButtons for "));
    all.sort();
    assert!(all.len() >= 8, "{} files", all.len());
    let found: Vec<_> = all
        .iter()
        .flat_map(|(name, source)| inside(source).into_iter().map(move |button| (name.as_str(), button)))
        .collect();
    let known: Vec<_> = INSIDE.iter().map(|(file, button, _)| (*file, *button)).collect();
    assert_eq!(found, known, "put it into `buttons`, or write here what it is for");
}
