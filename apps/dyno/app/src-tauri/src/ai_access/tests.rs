use super::*;
use gpui::test_support::{self, news, Page as Window_};
use gpui::theme::{Accent, Look};
use gpui::TestAppContext;
use paddock_jobs::FakeClock;
use paddock_mcp::{AuditEntry, AuditLog, AuditSink, KeyStore, MemoryKeys, MemorySettings, Server, ToolDef, ToolOutput, MAX_KEYS};
use paddock_mcp::{KeyEntry, KeyListStore, KeysLoad};

const DYNO: &str = "/made/up/Dyno/dyno";

/// The settings at the page, over a real control whose files are in memory.
struct Stage {
    cx: TestAppContext,
    page: Window_,
    control: Arc<McpControl>,
    settings: Arc<MemorySettings>,
    keys: Arc<Keys>,
    /// Where the server writes down what was asked.
    asked: Arc<dyn AuditSink>,
}

/// The keys in memory, or with the reason why the saved ones can't be read.
#[derive(Default)]
struct Keys {
    readable: MemoryKeys,
    damaged: Option<String>,
}

impl KeyListStore for Keys {
    fn load(&self) -> KeysLoad {
        let read = self.readable.load();
        KeysLoad {
            problem: self.damaged.clone(),
            ..read
        }
    }
    fn save(&self, entries: &[KeyEntry]) -> Result<(), String> {
        self.readable.save(entries)
    }
}

impl Stage {
    fn new(cx: &TestAppContext) -> Self {
        Self::with(cx, Keys::default())
    }

    fn with(cx: &TestAppContext, keys: Keys) -> Self {
        Self::finding(cx, keys, Ok(Program::at(DYNO)))
    }

    fn finding(cx: &TestAppContext, keys: Keys, program: Result<Program, String>) -> Self {
        Self::after(cx, keys, program, 0)
    }

    /// The first `failures` tries end without an answer, as they do when no thread can start, and the person tries it again each time.
    fn after(cx: &TestAppContext, keys: Keys, program: Result<Program, String>, failures: usize) -> Self {
        // The answers come from other threads.
        cx.executor().allow_parking();
        let cx = test_support::start(cx, Look::new(Accent::MAGENTA), |cx| cx.set_global(news::Gate::default()));
        let (settings, keys) = (Arc::new(MemorySettings::default()), Arc::new(keys));
        let (tell, told) = std::sync::mpsc::channel();
        let (saved, list) = (settings.clone(), keys.clone());
        let left = Mutex::new(failures);
        cx.update(|cx| {
            let all = settings::open(cx);
            all.register(Arc::new(section())).unwrap();
            settings::start(Arc::new(all), |_| {}, cx);
            start(
                move || program.clone(),
                move |emit| {
                    let is_last = {
                        let mut left = left.lock().unwrap();
                        let was = *left;
                        *left = was.saturating_sub(1);
                        was == 0
                    };
                    assert!(is_last, "planted: this try gives no answer");
                    let (saved, list) = (saved.clone(), list.clone());
                    let log = Arc::new(AuditLog::new(10));
                    let asked = McpControl::announcing_sink(log.clone(), emit.clone());
                    let clock = Arc::new(FakeClock::at_wall_ms(1_700_000_000_000));
                    let server = Server::new("Dyno", "1", clock, asked.clone(), Arc::new(paddock_log::Redactor::new()));
                    let none = serde_json::json!({"type": "object", "additionalProperties": false});
                    let says = |_: &paddock_mcp::CallCtx, _: &serde_json::Value| Ok(ToolOutput::text("Yes"));
                    let ask = ToolDef::read_only("power_state", "Whether it stays awake.", none.clone(), says);
                    server.add_tool(ask.title("Power state")).unwrap();
                    let act = ToolDef::action("wake", "Wakes a computer.", none, says);
                    server.add_tool(act.title("Wake a computer")).unwrap();
                    let now = Arc::new(|| 1_700_000_000_000);
                    let control = McpControl::new(Arc::new(server), log, Arc::new(KeyStore::new()), saved, list, emit, now);
                    let control = Arc::new(control);
                    tell.send((control.clone(), asked)).unwrap();
                    control
                },
                cx,
            );
            drop(settings::show_at(SECTION, cx));
        });
        news::rests(&cx);
        let window = cx.read(|cx| paddock_desktop::windows::get("settings", cx)).unwrap();
        let page = Window_::new("settings", window, &cx);
        // Everything has room, so nothing has to be scrolled to.
        page.resize(1000.0, 1600.0);
        news::rests(&cx);
        for _ in 0..failures {
            assert!(
                page.shows("AI access could not start") && !page.shows("ai-waits"),
                "it says that it could not start"
            );
            assert!(told.try_recv().is_err());
            page.click("ai-again");
            news::rests(&cx);
        }
        let (control, asked) = told.try_recv().unwrap();
        Self {
            cx,
            page,
            control,
            settings,
            keys,
            asked,
        }
    }

    fn click(&self, name: &str) {
        self.page.click(name);
        news::rests(&self.cx);
    }

    /// Makes a key and gives it as the window shows it.
    fn make_key(&self, client: &str) {
        self.click("ai-key-client");
        self.page.type_text(client);
        self.click("ai-key-make");
    }

    fn copied(&self) -> String {
        self.cx.read_from_clipboard().and_then(|c| c.text()).unwrap()
    }

    fn dialog(&self) -> Window_ {
        let window = self.page.window().window_id();
        let dialog = self.cx.read(|cx| dialogs::blocking(window, cx)).expect("a question");
        Window_::new("question", dialog, &self.cx)
    }
}

#[gpui::test]
fn it_is_off_until_the_person_turns_it_on(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    assert!(stage.page.shows("AI access is off"));
    assert!(!stage.control.get().settings.enabled);
    stage.click("ai-switch");
    assert!(stage.page.shows("AI access is on"));
    assert!(stage.control.get().settings.enabled);
    stage.click("ai-switch");
    assert!(stage.page.shows("AI access is off"));
    assert!(!stage.control.get().settings.enabled);
}

/// Without an answer the page would wait for ever, and nobody could do anything about it.
#[gpui::test]
fn a_start_without_an_answer_is_told_and_can_be_tried_again(cx: &mut TestAppContext) {
    let stage = Stage::after(cx, Keys::default(), Ok(Program::at(DYNO)), 2);
    assert!(stage.page.shows("AI access is off") && !stage.page.shows("ai-failed"));
    stage.click("ai-switch");
    assert!(stage.control.get().settings.enabled);
}

/// It has started then, so the page doesn't say that it hasn't.
#[gpui::test]
fn what_cannot_be_read_is_not_called_a_failed_start(cx: &mut TestAppContext) {
    let mut stage = Stage::new(cx);
    let window = stage.cx.add_window(Page::new);
    news::rests(&stage.cx);
    let unread = |page: &mut Page, _: &mut Window, cx: &mut Context<Page>| {
        (page.seen, page.wrong) = (None, Some("The computer has no room for one more task.".into()));
        cx.notify();
    };
    window.update(&mut stage.cx, unread).unwrap();
    let page = Window_::new("page", window.into(), &stage.cx);
    page.resize(1000.0, 1600.0);
    assert!(page.shows("AI access could not be read") && !page.shows("AI access could not start"));
    page.click("ai-again");
    news::rests(&stage.cx);
    assert!(page.shows("AI access is off"));
}

/// "Not known" is no "there is none".
#[gpui::test]
fn keys_that_cannot_be_read_are_not_called_none(cx: &mut TestAppContext) {
    const NONE: &str = "There is no key yet. Without one, no program can connect.";
    assert!(Stage::new(cx).page.shows(NONE));
    let damaged = Some("The file is damaged.".into());
    let stage = Stage::with(
        cx,
        Keys {
            damaged,
            ..Keys::default()
        },
    );
    assert!(stage.page.shows("The saved keys are not in use, so no program can connect."));
    assert!(stage.page.shows("The file is damaged.") && !stage.page.shows(NONE));
}

/// The switch shows what is in force, and why it isn't what the person wanted.
#[gpui::test]
fn a_change_that_was_not_saved_says_why_and_changes_nothing(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    *stage.settings.fail.lock().unwrap() = Some("The disk is full.".into());
    stage.click("ai-switch");
    assert!(stage.page.shows("The disk is full."));
    assert!(stage.page.shows("AI access is off"));
    *stage.settings.fail.lock().unwrap() = None;
    stage.click("ai-switch");
    assert!(!stage.page.shows("The disk is full."));
    assert!(stage.page.shows("AI access is on"));
}

/// Questions are all on, actions all off, and each is changed alone.
#[gpui::test]
fn each_tool_is_switched_by_itself(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let exposed = || {
        let on = stage.control.get().tools.into_iter().filter(|t| t.exposed);
        on.map(|t| t.name).collect::<Vec<_>>()
    };
    stage.click("ai-switch");
    assert_eq!(exposed(), ["power_state"]);
    assert!(
        stage.page.shows("Whether Dyno keeps the computer awake."),
        "the sentence for the person"
    );
    assert!(!stage.page.shows("Whether it stays awake."), "the one for programs stays with them");
    stage.click("action-wake");
    assert_eq!(exposed(), ["power_state", "wake"]);
    stage.click("tool-power_state");
    assert_eq!(exposed(), ["wake"]);
    stage.click("action-wake");
    stage.click("tool-power_state");
    assert_eq!(exposed(), ["power_state"]);
}

#[gpui::test]
fn a_key_is_shown_once(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    assert!(stage.page.shows("There is no key yet. Without one, no program can connect."));
    stage.make_key("Claude");
    assert!(stage.page.shows("The key of \u{201c}Claude\u{201d}"));
    stage.click("ai-key-copy");
    let copied = stage.cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert!(copied.starts_with(paddock_mcp::KEY_PREFIX));
    assert!(stage.page.shows(&copied), "the window shows the key that it copies");
    assert!(stage.page.shows("Copied"));
    stage.click("ai-key-done");
    assert!(!stage.page.shows(&copied));
    assert_eq!(stage.control.get().keys.len(), 1);
    // The next one begins with an empty name, so nothing is made by a second click.
    stage.page.click_off("ai-key-make");
    assert_eq!(stage.control.get().keys.len(), 1);
    assert!(stage.page.shows("ai-key-revoke-1"));
}

/// A key that can't be stored doesn't work, so it is not shown.
#[gpui::test]
fn a_key_that_was_not_saved_is_not_shown(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    *stage.keys.readable.fail.lock().unwrap() = Some("the disk is full".into());
    stage.make_key("Claude");
    assert!(!stage.page.shows("ai-key-copy"));
    assert!(stage.page.shows("ai-key-client-wrong"));
    assert!(stage.control.get().keys.is_empty());
}

#[gpui::test]
fn no_key_without_a_name_and_none_beyond_the_most(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.page.click_off("ai-key-make");
    assert!(stage.control.get().keys.is_empty());
    for _ in 0..MAX_KEYS {
        stage.control.issue_key("Claude").unwrap();
    }
    // The page hears of nothing that it didn't do itself, so it is asked to look.
    stage.click("ai-switch");
    stage.click("ai-key-client");
    stage.page.type_text("One more").click_off("ai-key-make");
    assert_eq!(stage.control.get().keys.len(), MAX_KEYS);
}

/// "Keep" keeps it.
#[gpui::test]
fn a_key_is_revoked_only_after_the_question(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.make_key("Claude");
    stage.click("ai-key-done");
    let revoked = || stage.control.get().keys[0].revoked;
    stage.click("ai-key-revoke-1");
    stage.dialog().press("escape");
    news::rests(&stage.cx);
    assert!(!revoked());
    stage.click("ai-key-revoke-1");
    stage.dialog().click("Revoke key");
    news::rests(&stage.cx);
    assert!(revoked());
    assert!(stage.page.shows("Revoked"));
    assert!(!stage.page.shows("ai-key-revoke-1"));
}

fn asked(tool: &str, at_ms: i64) -> AuditEntry {
    AuditEntry {
        at_ms,
        client: "Claude".into(),
        tool: tool.into(),
        arguments: serde_json::json!({}),
        result_bytes: 3,
        duration_ms: 2,
        outcome: Outcome::Refused,
    }
}

/// The person sees at once that something was asked, also without doing anything.
#[gpui::test]
fn every_question_is_listed_until_the_list_is_cleared(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    assert!(stage.page.shows("table-message"));
    stage.asked.record(asked("power_state", 1_700_000_000_000));
    stage.asked.record(asked("wake", 1_700_000_000_000));
    news::rests(&stage.cx);
    assert!(stage.page.shows("row-1") && !stage.page.shows("row-2"));
    stage.click("ai-calls-clear");
    assert!(stage.page.shows("table-message"));
    assert!(stage.control.audit().is_empty());
}

/// Two questions of one moment are two rows, and a row keeps its key when newer ones come.
#[test]
fn a_question_is_known_by_its_moment() {
    let row = |tool: &str, at_ms| AuditRow {
        at_ms,
        client: "Claude".into(),
        tool: tool.into(),
        arguments: serde_json::Value::Null,
        result_bytes: 0,
        duration_ms: 0,
        outcome: Outcome::Ok,
    };
    let two = Calls(vec![row("second", 5), row("first", 5)]);
    assert_eq!((two.key(0), two.key(1), two.key(2)), (Some((5, 1)), Some((5, 0)), None));
    let three = Calls(vec![row("third", 5), row("second", 5), row("first", 5)]);
    assert_eq!(three.place(&(5, 1)), Some(1));
    assert_eq!(three.place(&(4, 0)), None);
}

#[test]
fn the_connection_says_what_is_missing() {
    let failed = ListenerView::Failed {
        message: "No port.".into(),
    };
    assert_eq!(connection(&failed), ("Dyno does not listen: No port.".into(), true));
    assert!(connection(&ListenerView::Unavailable).1);
    assert!(!connection(&ListenerView::Off).1 && !connection(&ListenerView::NoKey).1);
}

/// A program that asks Dyno needs the whole path of `dyno`, and the key while it can be seen.
#[gpui::test]
fn what_connects_a_program_can_be_copied_ready_for_use(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let line = Program::at(DYNO).line();
    assert!(stage.page.shows(&line));
    stage.click("ai-command-copy");
    assert_eq!(stage.copied(), line);
    let key_in = |settings: &str| {
        let all: serde_json::Value = serde_json::from_str(settings).unwrap();
        let entry = &all["mcpServers"]["dyno"];
        assert_eq!((&entry["command"], &entry["args"][0]), (&DYNO.into(), &"mcp".into()));
        entry["env"]["DYNO_MCP_KEY"].as_str().unwrap().to_owned()
    };
    stage.click("ai-settings-copy");
    assert_eq!(key_in(&stage.copied()), program::NO_KEY);
    stage.make_key("Claude");
    stage.click("ai-settings-copy");
    let key = key_in(&stage.copied());
    assert!(key.starts_with(paddock_mcp::KEY_PREFIX) && stage.page.shows(&key));
    // Nobody can see it any more, so nobody can copy it.
    stage.click("ai-key-done");
    stage.click("ai-settings-copy");
    assert_eq!(key_in(&stage.copied()), program::NO_KEY);
}

#[gpui::test]
fn without_the_program_the_page_says_why(cx: &mut TestAppContext) {
    let stage = Stage::finding(cx, Keys::default(), Err("It is missing.".into()));
    assert!(stage.page.shows("It is missing.") && !stage.page.shows("ai-command-copy"));
}
