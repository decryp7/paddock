use gpui::TestAppContext;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use jiff::civil::date;
use paddock_desktop::settings::store::{EnumOption, FieldKind, SectionOwner, SectionView, SettingField, Settings, SettingsSection};
use paddock_desktop::settings::{self, Elsewhere, Refused};
use paddock_desktop::state::{Reading, Trouble};
use paddock_desktop::{dialogs, windows};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// What the service has, and how it answers.
#[derive(Default)]
struct Service {
    values: RefCell<Value>,
    options: RefCell<Vec<&'static str>>,
    refuses: RefCell<Option<Refused>>,
    heard: RefCell<Vec<Value>>,
    asked_again: Cell<usize>,
}

impl Service {
    fn says(&self, known: Reading<()>) -> Elsewhere {
        let cores = FieldKind::Int {
            min: 1,
            max: 16,
            step: 1,
            unit: None,
        };
        let options = self
            .options
            .borrow()
            .iter()
            .map(|o| EnumOption::new(*o, format!("Pace {o}")))
            .collect();
        let measuring = SettingsSection::new("measuring", "Measuring", SectionOwner::App)
            .field(SettingField::new("on", "Measure", FieldKind::Bool, false))
            .field(SettingField::new("cores", "Cores", cores, 4))
            .field(SettingField::new("pace", "Pace", FieldKind::Enum { options }, "a"));
        let sound = SettingField::new("sound", "Measure the sound", FieldKind::Bool, false);
        let more = SettingsSection::new("more", "More", SectionOwner::App).field(sound);
        let sections = [(measuring, self.values.borrow().clone()), (more, json!({ "sound": true }))];
        let sections = sections.map(|(section, values)| SectionView { section, values });
        Elsewhere {
            sections: sections.into(),
            known,
        }
    }
}

struct App {
    cx: TestAppContext,
    service: Rc<Service>,
}

fn known() -> Reading<()> {
    let mut known = Reading::default();
    known.came((), date(2026, 12, 31).at(9, 21, 0, 0));
    known
}

impl App {
    fn new(cx: &TestAppContext, known: Reading<()>) -> Self {
        let service = Rc::new(Service {
            values: json!({ "on": false, "cores": 4, "pace": "a" }).into(),
            options: vec!["a", "b"].into(),
            ..Service::default()
        });
        let theirs = service.clone();
        let cx = start(cx, Look::new(Accent::GRAPHITE), move |cx| {
            let own = Arc::new(Settings::in_memory());
            own.register(Arc::new(settings::appearance())).unwrap();
            settings::start(own, |_| {}, cx);
            let again = theirs.clone();
            let change = theirs.clone();
            settings::add_elsewhere(
                theirs.says(known),
                move |section, values, cx| {
                    assert_eq!(section, "measuring");
                    let service = change.clone();
                    let answer = cx.background_executor().timer(Duration::from_millis(10));
                    cx.spawn(async move |cx| {
                        answer.await;
                        service.heard.borrow_mut().push(values.clone());
                        if let Some(why) = service.refuses.borrow().clone() {
                            return Err(why);
                        }
                        let new = values.as_object().unwrap().clone();
                        service.values.borrow_mut().as_object_mut().unwrap().extend(new);
                        let says = service.says(self::known());
                        cx.update(|cx| settings::tell(says, cx));
                        Ok(())
                    })
                },
                move |_| again.asked_again.set(again.asked_again.get() + 1),
                cx,
            );
        });
        Self { cx, service }
    }

    fn page(&self) -> Page {
        self.cx.update(|cx| drop(settings::show_at("measuring", cx)));
        self.cx.run_until_parked();
        let window = self.cx.read(|cx| windows::get("settings", cx)).unwrap();
        self.cx.update(|cx| window.update(cx, |_, w, _| w.activate_window())).unwrap();
        let page = Page::new("settings", window, &self.cx);
        page.resize(860.0, 1200.0);
        page
    }

    fn tell(&self, known: Reading<()>) {
        let says = self.service.says(known);
        self.cx.update(|cx| settings::tell(says, cx));
        self.cx.run_until_parked();
    }

    /// The service answers.
    fn answers(&self) {
        self.cx.executor().advance_clock(Duration::from_millis(10));
        self.cx.run_until_parked();
    }

    fn heard(&self) -> Vec<Value> {
        self.service.heard.borrow().clone()
    }
}

fn write(page: &Page, field: &str, text: &str) {
    page.click(field).press("secondary-a backspace").type_text(text);
}

#[gpui::test]
fn a_change_goes_to_the_service_and_shows_what_holds_then(cx: &mut TestAppContext) {
    let app = App::new(cx, known());
    let page = app.page();
    page.click("measuring.on");
    write(&page, "measuring.cores", "9");
    page.press("enter");
    app.answers();
    // The next one waits for the answer to the one before.
    assert_eq!(app.heard(), [json!({ "on": true })]);
    app.answers();
    assert_eq!(app.heard(), [json!({ "on": true }), json!({ "cores": 9 })]);
    assert!(page.shows("Cores saved.") && !page.shows("unsaved-measuring"));
    page.click("reset-measuring.cores");
    app.answers();
    assert_eq!(app.heard().last(), Some(&json!({ "cores": 4 })));
}

#[gpui::test]
fn a_value_that_is_not_allowed_is_never_sent(cx: &mut TestAppContext) {
    let app = App::new(cx, known());
    let page = app.page();
    write(&page, "measuring.cores", "17");
    page.press("enter");
    app.answers();
    assert!(page.shows("measuring.cores-wrong") && page.shows("unsaved-measuring"));
    assert!(!page.shows("again-measuring.cores"), "the same value again is refused again");
    assert_eq!(app.heard(), [] as [Value; 0]);
    // The service knows a reason that the window doesn't.
    app.service.refuses.replace(Some(Refused::Value("Not with 2 disks.".into())));
    write(&page, "measuring.cores", "3");
    page.press("enter");
    app.answers();
    assert!(page.shows("measuring.cores-wrong") && !page.shows("again-measuring.cores"));
}

#[gpui::test]
fn what_the_service_refuses_can_be_tried_again(cx: &mut TestAppContext) {
    let app = App::new(cx, known());
    let page = app.page();
    app.service.refuses.replace(Some(Refused::Now("The disk is full.".into())));
    page.click("measuring.on");
    app.answers();
    // It shows what holds.
    assert!(page.shows("again-measuring.on") && !page.shows("reset-measuring.on"));
    app.service.refuses.replace(None);
    page.click("again-measuring.on");
    app.answers();
    assert!(page.shows("reset-measuring.on") && !page.shows("again-measuring.on"));

    app.service.refuses.replace(Some(Refused::Now("The disk is full.".into())));
    write(&page, "measuring.cores", "9");
    page.press("enter");
    app.answers();
    // What was typed stays.
    assert!(page.shows("measuring.cores-wrong") && page.shows("unsaved-measuring") && page.shows("again-measuring.cores"));
    app.service.refuses.replace(None);
    page.click("again-measuring.cores");
    app.answers();
    assert_eq!(app.service.values.borrow()["cores"], json!(9));
    assert!(!page.shows("again-measuring.cores") && !page.shows("unsaved-measuring"));
}

#[gpui::test]
fn no_row_shows_before_the_values_are_known(cx: &mut TestAppContext) {
    let mut reading = Reading::default();
    reading.asks();
    let app = App::new(cx, reading.clone());
    let page = app.page();
    assert!(page.shows("elsewhere") && !page.shows("measuring.on"));
    reading.troubled(Trouble::Failed("The file is damaged.".into()));
    app.tell(reading);
    assert!(!page.shows("measuring.on") && !page.shows("seen-measuring.on"));
    page.click("elsewhere-again");
    assert_eq!(app.service.asked_again.get(), 1);
    app.tell(known());
    assert!(page.shows("measuring.on") && !page.shows("elsewhere"));
    // The program's own settings have nothing to do with it.
    app.tell(Reading::default());
    page.click("pd.appearance");
    assert!(page.shows("pd.appearance.theme"));
}

#[gpui::test]
fn an_old_value_is_seen_and_cannot_be_changed(cx: &mut TestAppContext) {
    let app = App::new(cx, known());
    let page = app.page();
    let mut old = known();
    old.troubled(Trouble::Away("The service is away.".into()));
    app.tell(old);
    assert!(page.shows("elsewhere-above") && page.shows("seen-measuring.on") && page.shows("elsewhere-again"));
    assert!(!page.shows("measuring.on") && !page.shows("reset-measuring.on"));
    // Both sections have such a setting.
    page.click("search").type_text("measure");
    assert!(page.shows("elsewhere-above") && page.shows("seen-measuring.on") && page.shows("seen-more.sound"));
    // The reason stands there once, above the first of them. Of two, the page would find the last one.
    let top = |what: &str| page.bounds(what).unwrap().top();
    assert!(top("elsewhere-above") < top("seen-measuring.on"));
    assert!(top("seen-measuring.on") < top("seen-more.sound"));
}

#[gpui::test]
fn a_choice_that_gets_another_value_offers_it(cx: &mut TestAppContext) {
    let app = App::new(cx, known());
    let page = app.page();
    app.service.options.replace(vec!["a", "b", "from a file"]);
    app.service
        .values
        .replace(json!({ "on": false, "cores": 4, "pace": "from a file" }));
    app.tell(known());
    page.click("measuring.pace");
    assert!(page.shows("entry-from a file"));
}

#[gpui::test]
fn the_end_waits_for_the_service(cx: &mut TestAppContext) {
    let app = App::new(cx, known());
    let ended = Rc::new(Cell::new(false));
    let end = ended.clone();
    app.cx.update(|cx| {
        drop(settings::change("measuring", json!({ "on": true }), cx));
        windows::end(cx, move |_| end.set(true));
    });
    app.cx.run_until_parked();
    assert!(!ended.get());
    app.answers();
    assert!(ended.get());
    assert_eq!(app.heard(), [json!({ "on": true })]);
}

#[gpui::test]
fn whoever_types_reads_that_the_value_was_changed_elsewhere(cx: &mut TestAppContext) {
    let app = App::new(cx, known());
    let page = app.page();
    write(&page, "measuring.cores", "9");
    app.service.values.borrow_mut()["cores"] = json!(6);
    app.tell(known());
    assert!(page.shows("measuring.cores-wrong") && page.shows("again-measuring.cores"));
    // Whoever only goes on hasn't agreed.
    page.click("measuring.on");
    app.answers();
    app.answers();
    assert_eq!(app.heard(), [json!({ "on": true })]);
    page.click("measuring.cores").press("enter");
    app.answers();
    assert_eq!(app.heard(), [json!({ "on": true }), json!({ "cores": 9 })]);
    assert!(!page.shows("measuring.cores-wrong") && !page.shows("unsaved-measuring"));
    // The person's own value that comes back, here before the answer, is no change of somebody else.
    write(&page, "measuring.cores", "3");
    page.press("enter");
    write(&page, "measuring.cores", "5");
    app.service.values.borrow_mut()["cores"] = json!(3);
    app.tell(known());
    assert!(!page.shows("measuring.cores-wrong"));
    app.answers();
    assert_eq!(app.service.values.borrow()["cores"], json!(3));
    assert!(page.shows("unsaved-measuring") && !page.shows("measuring.cores-wrong"));
}

#[gpui::test]
fn a_value_that_the_person_keeps_after_a_question_is_there_again(cx: &mut TestAppContext) {
    let app = App::new(cx, known());
    let page = app.page();
    app.service.refuses.replace(Some(Refused::Kept));
    write(&page, "measuring.cores", "2");
    page.press("enter");
    app.answers();
    assert!(!page.shows("measuring.cores-wrong") && !page.shows("unsaved-measuring") && !page.shows("Cores saved."));
}

/// The service was slow to answer, and has the value.
#[gpui::test]
fn a_failure_goes_when_the_value_holds_after_all(cx: &mut TestAppContext) {
    let app = App::new(cx, known());
    let page = app.page();
    app.service.refuses.replace(Some(Refused::Now("No answer.".into())));
    page.click("measuring.on");
    write(&page, "measuring.cores", "9");
    page.press("enter");
    app.answers();
    app.answers();
    assert!(page.shows("again-measuring.on") && page.shows("again-measuring.cores"));
    app.service.values.replace(json!({ "on": true, "cores": 9, "pace": "a" }));
    app.tell(known());
    assert!(!page.shows("again-measuring.on") && !page.shows("again-measuring.cores"));
    assert!(!page.shows("measuring.cores-wrong") && !page.shows("unsaved-measuring"));
}

#[gpui::test]
fn a_refused_value_is_not_stored_by_going_on(cx: &mut TestAppContext) {
    let app = App::new(cx, known());
    let page = app.page();
    app.service.refuses.replace(Some(Refused::Now("Changed elsewhere.".into())));
    write(&page, "measuring.cores", "9");
    page.press("enter");
    app.answers();
    app.service.refuses.replace(None);
    let sent = app.heard().len();
    page.click("search");
    app.answers();
    let window = page.window();
    page.click_close();
    app.answers();
    assert_eq!(app.heard().len(), sent, "neither by leaving the field nor by closing the window");
    let asks = app.cx.read(|cx| dialogs::blocking(window.window_id(), cx));
    Page::new("dialog", asks.expect("it asks"), &app.cx).press("escape");
    app.answers();
    page.click("again-measuring.cores");
    app.answers();
    assert_eq!(app.service.values.borrow()["cores"], json!(9));
}
