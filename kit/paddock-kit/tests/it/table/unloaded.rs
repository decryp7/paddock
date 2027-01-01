//! 50 million rows, of which one page is loaded: the keys, the choice and copying reach them all.

use super::*;
use gpui::Task;
use gpui::table::{Ask, COPY_AT_ONCE, Found, Lines, Origin, To};
use std::cmp::Ordering;
use std::ops::Range;
use std::time::Duration;

const PAGE: u64 = 500;

type Answer = Result<Lines<u64>, SharedString>;
/// How a question for texts is answered.
type Answers = fn(&Ask<u64>) -> Option<Answer>;
/// What a person does next, by its name, and the row that is selected then.
type Act = (&'static str, fn(&Page), Option<u64>);

/// Rows of which only some are here. A row's key is its place, and nobody has to look that up.
struct Paged {
    loaded: Range<u64>,
    /// Whether there is more than what is here.
    more: bool,
    went: Vec<To<u64>>,
    stopped: usize,
    seen: Vec<Range<u64>>,
    asked: RefCell<Vec<u64>>,
    questions: Vec<Ask<u64>>,
    /// How a question for texts is answered, each after this time.
    answers: Answers,
    takes: Duration,
}

impl Rows for Paged {
    type Key = u64;
    const MENU: bool = true;
    fn count(&self) -> u64 {
        MANY
    }
    fn key(&self, place: u64) -> Option<u64> {
        self.loaded.contains(&place).then_some(place)
    }
    fn place(&self, key: &u64) -> Option<u64> {
        self.key(*key)
    }
    fn text(&self, place: u64, column: &'static str, _: &App) -> SharedString {
        self.asked.borrow_mut().push(place);
        format!("{column} {place}").into()
    }
    fn menu(&self, key: &u64, _: &App) -> Vec<menu::Entry> {
        vec![menu::Entry::new(format!("menu-of-{key}"), |_, _| {})]
    }
    fn order(&self, a: &u64, b: &u64) -> Option<Ordering> {
        Some(a.cmp(b))
    }
    fn whole(&self) -> bool {
        false
    }
    fn seen(&mut self, places: Range<u64>, _: &mut Context<Table<Self>>) {
        self.seen.push(places);
    }
    fn go(&mut self, to: &To<u64>, _: &mut Context<Table<Self>>) -> bool {
        self.went.push(to.clone());
        self.more
    }
    fn stop(&mut self, _: &mut Context<Table<Self>>) {
        self.stopped += 1;
    }
    fn lines(&mut self, ask: Ask<u64>, cx: &mut Context<Table<Self>>) -> Option<Task<Answer>> {
        let (answer, takes) = ((self.answers)(&ask)?, self.takes);
        self.questions.push(ask);
        Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(takes).await;
            answer
        }))
    }
}

/// The chosen rows below the one of the question, as a store reads them.
fn from_the_store(ask: &Ask<u64>) -> Option<Answer> {
    let begin = ask.after.map_or(0, |after| after + 1);
    let inside = |n: &u64| ask.choice.has(n, |a, b| Some(a.cmp(b)));
    // A store would jump to the next chosen row; here the test's parts lie within these.
    let found: Vec<u64> = (begin..begin + 20_000).filter(inside).take(ask.most).collect();
    let line = |n: &u64| ask.columns.iter().map(|id| format!("{id}\n{n}").into()).collect();
    let more = (found.len() == ask.most).then(|| *found.last().unwrap());
    Some(Ok(Lines {
        rows: found.iter().map(line).collect(),
        more,
        gone: false,
    }))
}

struct Far {
    page: Page,
    table: Entity<Table<Paged>>,
    cx: TestAppContext,
}

impl Far {
    fn read<T>(&self, f: impl FnOnce(&Table<Paged>) -> T) -> T {
        self.cx.read(|cx| f(self.table.read(cx)))
    }
    fn update<T>(&self, f: impl FnOnce(&mut Table<Paged>, &mut Context<Table<Paged>>) -> T) -> T {
        let mut cx = self.cx.clone();
        let result = self.table.update(&mut cx, f);
        cx.run_until_parked();
        result
    }
    fn rows<T>(&self, f: impl FnOnce(&mut Paged) -> T) -> T {
        self.update(|t, cx| t.change(cx, f))
    }
    /// The page with this row comes, and the way began at it.
    fn arrives(&self, place: u64) {
        let first = place.saturating_sub(PAGE / 2).min(MANY - PAGE);
        self.update(|t, cx| {
            t.change(cx, |r| r.loaded = first..first + PAGE);
            t.arrive(place, cx);
        });
    }
    fn went(&self) -> Option<To<u64>> {
        self.read(|t| t.rows().went.last().cloned())
    }
    fn selected(&self) -> Option<u64> {
        self.read(|t| t.selected().copied())
    }
    fn later(&self, millis: u64) {
        self.cx.executor().advance_clock(Duration::from_millis(millis));
        self.cx.run_until_parked();
    }
    fn copied(&self) -> Option<String> {
        self.cx.read_from_clipboard().and_then(|c| c.text())
    }
}

fn far(cx: &mut TestAppContext) -> Far {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let rows = Paged {
        loaded: 0..PAGE,
        more: true,
        went: Vec::new(),
        stopped: 0,
        seen: Vec::new(),
        asked: RefCell::default(),
        questions: Vec::new(),
        answers: from_the_store,
        takes: Duration::ZERO,
    };
    let window = open(&cx, |cx| Table::new(rows, columns(), cx).ranges());
    let table = cx.update(|cx| window.entity(cx)).unwrap();
    let page = Page::new("far", window.into(), &cx);
    page.resize(600.0, 28.0 + 320.0);
    cx.run_until_parked();
    Far { page, table, cx }
}

fn way(from: Origin<u64>, by: i64) -> To<u64> {
    To { from, by }
}

#[gpui::test]
fn the_keys_reach_rows_that_are_not_loaded(cx: &mut TestAppContext) {
    let s = far(cx);
    s.page.click("row-3").press("end");
    assert_eq!(s.went(), Some(way(Origin::End, 0)));
    assert_eq!(s.selected(), Some(3), "nothing changes before the row is here");
    assert!(!s.page.shows("table-said"), "a short wait needs no word");
    s.later(400);
    assert!(s.page.shows("table-cancel"));
    s.arrives(MANY - 1);
    assert_eq!(s.selected(), Some(MANY - 1));
    assert!(s.page.shows(&format!("row-{}", MANY - 1)) && !s.page.shows("table-said"));
    // These are loaded, so nobody is asked.
    s.rows(|r| r.went.clear());
    s.page.press("up up pageup pagedown");
    assert_eq!((s.selected(), s.went()), (Some(MANY - 3), None));
    s.page.press("home");
    assert_eq!(s.went(), Some(way(Origin::Start, 0)));
    s.arrives(0);
    assert_eq!(s.selected(), Some(0));
    assert!(s.page.shows("row-0"));
    // The first row is here, and only the program knows whether newer ones stand before it by now.
    s.rows(|r| r.went.clear());
    s.page.press("down home");
    assert_eq!(s.went(), Some(way(Origin::Start, 0)));
}

#[gpui::test]
fn steps_add_up_while_a_row_is_on_its_way(cx: &mut TestAppContext) {
    let s = far(cx);
    s.update(|t, cx| t.select(Some(PAGE - 1), cx));
    s.page.click(&format!("row-{}", PAGE - 1)).press("down down pagedown up");
    // Ten rows are in view, and a page is one less.
    assert_eq!(s.went(), Some(way(Origin::Row(PAGE - 1), 10)));
    s.arrives(PAGE - 1);
    assert_eq!(s.selected(), Some(PAGE + 9));
    assert!(s.page.shows(&format!("row-{}", PAGE + 9)));
    // The row with the focus is far away: the wheel moved the view, and another page is here.
    s.rows(|r| r.loaded = 4_000_000..4_000_000 + PAGE);
    s.page.press("down");
    assert_eq!(s.went(), Some(way(Origin::Row(PAGE + 9), 1)));
    s.arrives(PAGE + 9);
    assert_eq!(s.selected(), Some(PAGE + 10));
    // More steps than rows came with it: it goes on.
    s.page.press("end");
    for _ in 0..40 {
        s.page.press("pageup");
    }
    assert_eq!(s.went(), Some(way(Origin::End, -360)));
    s.update(|t, cx| {
        t.change(cx, |r| r.loaded = MANY - 250..MANY);
        t.arrive(MANY - 1, cx);
    });
    assert_eq!(s.went(), Some(way(Origin::Place(MANY - 361), 0)));
    s.arrives(MANY - 361);
    assert_eq!(s.selected(), Some(MANY - 361));
}

#[gpui::test]
fn a_place_that_somebody_types_stands_in_the_middle(cx: &mut TestAppContext) {
    let s = far(cx);
    assert_eq!(s.update(|t, cx| t.go(way(Origin::Place(40_000_123), 0), cx)), Found::OnItsWay);
    s.arrives(40_000_123);
    let (row, rows) = (s.page.bounds("row-40000123").unwrap(), s.page.bounds("table-rows").unwrap());
    assert!((row.center().y - rows.center().y).abs() <= px(1.0), "{row:?} in {rows:?}");
}

/// The person did something else, so a late answer moves nothing.
#[gpui::test]
fn whatever_the_person_does_next_ends_the_wait(cx: &mut TestAppContext) {
    let s = far(cx);
    let acts: [Act; 5] = [
        ("a click", |p| _ = p.click("row-5"), Some(5)),
        ("the wheel", |p| _ = p.scroll("table-rows", 0.0, -32.0), Some(3)),
        ("Escape", |p| _ = p.press("escape"), Some(3)),
        ("Cancel", |p| _ = p.click("table-cancel"), Some(3)),
        ("all", |p| _ = p.press("secondary-a"), Some(3)),
    ];
    for (name, act, selected) in acts {
        s.update(|t, cx| t.select(Some(3), cx));
        s.rows(|r| r.stopped = 0);
        s.page.click("row-3").press("end");
        s.later(400);
        assert!(s.page.shows("table-cancel"), "{name}");
        act(&s.page);
        assert_eq!(s.read(|t| t.rows().stopped), 1, "{name}: the program hears it");
        assert!(!s.page.shows("table-said"), "{name}");
        let shown = s.page.bounds("row-5");
        s.update(|t, cx| t.arrive(PAGE - 1, cx));
        s.update(|t, cx| t.miss("late", cx));
        assert_eq!((s.selected(), s.page.bounds("row-5")), (selected, shown), "{name}");
        assert!(!s.page.shows("table-said"), "{name}");
    }
}

#[gpui::test]
fn it_says_why_a_row_could_not_be_had(cx: &mut TestAppContext) {
    let s = far(cx);
    s.page.click("row-3").press("end");
    s.update(|t, cx| t.miss("The project was closed.", cx));
    assert!(s.page.shows("table-said") && !s.page.shows("table-cancel"));
    assert_eq!(s.selected(), Some(3));
    // What was brought for a place hasn't got it: it says so, and doesn't ask for ever.
    assert_eq!(s.update(|t, cx| t.go(way(Origin::Place(9_000), 0), cx)), Found::OnItsWay);
    let asked = s.read(|t| t.rows().went.len());
    s.update(|t, cx| t.arrive(9_000, cx));
    assert!(s.page.shows("table-said"));
    assert_eq!(s.read(|t| t.rows().went.len()), asked);
}

#[gpui::test]
fn a_program_that_has_all_there_is_ends_the_way_at_the_edge(cx: &mut TestAppContext) {
    let s = far(cx);
    s.rows(|r| (r.more, r.loaded) = (false, MANY - PAGE..MANY));
    s.update(|t, cx| t.select(Some(MANY - 9), cx));
    s.page.click(&format!("row-{}", MANY - 9)).press("end");
    assert_eq!(s.selected(), Some(MANY - 1));
    s.page.press("down");
    assert_eq!(s.selected(), Some(MANY - 1));
    assert!(!s.page.shows("table-said"), "the edge is no fault");
}

#[gpui::test]
fn a_choice_covers_rows_that_are_not_loaded(cx: &mut TestAppContext) {
    let s = far(cx);
    s.page.click("row-3").press("shift-end");
    s.arrives(MANY - 1);
    assert_eq!(s.read(Table::choice).parts, [Part::Between(3, MANY - 1)]);
    assert_eq!(s.update(|t, cx| t.go(way(Origin::Place(25_000_000), 0), cx)), Found::OnItsWay);
    s.arrives(25_000_000);
    s.page
        .press("secondary-a")
        .click_with("row-25000001", s.cx.read(Modifiers::secondary_key));
    let want = Choice {
        parts: vec![Part::All],
        without: vec![25_000_001],
    };
    assert_eq!(s.read(Table::choice), want);
    assert!(s.read(|t| t.is_chosen(&3) && t.is_chosen(&(MANY - 1)) && !t.is_chosen(&25_000_001)));
    // Shift with a click on a row that isn't here yet.
    s.page.click("row-25000000");
    s.rows(|r| r.loaded = 0..PAGE);
    s.page.click_with("row-25000002", Modifiers::shift());
    assert_eq!(s.went(), Some(way(Origin::Place(25_000_002), 0)));
    s.arrives(25_000_002);
    assert_eq!(s.read(Table::choice).parts, [Part::Between(25_000_000, 25_000_002)]);
    // Ctrl or Cmd with such a click adds it to what was chosen with much work.
    s.rows(|r| r.loaded = 0..PAGE);
    s.page.click_with("row-25000004", s.cx.read(Modifiers::secondary_key));
    s.arrives(25_000_004);
    let parts = [Part::Between(25_000_000, 25_000_002), Part::Row(25_000_004)];
    assert_eq!(s.read(Table::choice).parts, parts);
}

#[gpui::test]
fn the_keys_act_when_the_row_with_the_focus_is_not_loaded(cx: &mut TestAppContext) {
    let s = far(cx);
    let opened = Rc::new(RefCell::new(Vec::new()));
    let heard = opened.clone();
    s.cx.clone().update(|cx| {
        let hears = cx.subscribe(&s.table, move |_, e: &Event<u64>, _| {
            if let Event::Opened(key) = e {
                heard.borrow_mut().push(*key);
            }
        });
        hears.detach();
    });
    s.page.click("row-3");
    s.rows(|r| r.loaded = 4_000_000..4_000_000 + PAGE);
    s.page.press("enter");
    assert_eq!(opened.borrow()[..], [3]);
    s.page.press("shift-f10");
    assert!(s.page.shows("menu-of-3"));
    // That row is gone, and the program has no other ones: the keys begin at what is in view, when that is here.
    s.page.press("escape");
    s.rows(|r| r.more = false);
    s.page.press("down");
    assert!(s.page.shows("table-said"), "nobody waits for a row that nobody brings");
    s.rows(|r| r.loaded = 0..1);
    s.page.press("down");
    assert_eq!(s.selected(), Some(0));
}

/// Such as from a finding to its line, which a filter hides.
#[gpui::test]
fn a_program_that_goes_to_a_row_hears_whether_it_is_there(cx: &mut TestAppContext) {
    let s = far(cx);
    let goes = |place| s.update(|t, cx| t.go(way(Origin::Row(place), 0), cx));
    assert_eq!((goes(7), s.selected()), (Found::Here, Some(7)));
    assert_eq!((goes(PAGE + 5), s.selected()), (Found::OnItsWay, Some(7)));
    s.rows(|r| r.more = false);
    assert_eq!((goes(PAGE + 5), s.selected()), (Found::NotInList, Some(7)));
    assert!(
        !s.page.shows("table-said") && !s.page.shows("table-cancel"),
        "the program says it in its own words"
    );
}

#[gpui::test]
fn a_program_hears_that_a_loaded_row_took_the_place_of_the_awaited_one(cx: &mut TestAppContext) {
    let s = far(cx);
    s.page.click("row-3").press("end");
    s.rows(|r| r.stopped = 0);
    assert_eq!(s.update(|t, cx| t.go(way(Origin::Row(5), 0), cx)), Found::Here);
    assert_eq!((s.selected(), s.read(|t| t.rows().stopped)), (Some(5), 1));
}

#[gpui::test]
fn grey_bars_stand_for_rows_that_are_not_here(cx: &mut TestAppContext) {
    let s = far(cx);
    s.rows(|r| r.seen.clear());
    s.page.drag("table-thumb", 0.0, 140.0);
    let places = s
        .read(|t| t.rows().seen.last().cloned())
        .expect("the program hears what is in view");
    assert!(places.start > PAGE && places.end - places.start >= 10, "{places:?}");
    assert!(s.page.shows(&format!("row-{}", places.start)));
    let asked = s.read(|t| t.rows().asked.borrow().iter().copied().max());
    assert!(asked < Some(PAGE), "nobody is asked for a text that isn't here: {asked:?}");
}

#[gpui::test]
fn chosen_rows_that_are_not_loaded_are_copied_page_by_page(cx: &mut TestAppContext) {
    let s = far(cx);
    s.rows(|r| r.takes = Duration::from_secs(1));
    s.page.click("row-3").press("shift-end");
    s.arrives(1_202);
    assert_eq!(s.read(Table::choice).parts, [Part::Between(3, 1_202)]);
    s.page.press("secondary-c");
    s.later(400);
    assert!(s.page.shows("table-cancel"), "it says that it goes on");
    for _ in 0..3 {
        assert_eq!(s.copied(), None, "nothing half");
        s.later(1_000);
    }
    let copied = s.copied().unwrap();
    let lines: Vec<&str> = copied.lines().collect();
    assert_eq!(
        (lines.len(), lines[0], lines[1_199]),
        (1_200, "name 3\tsize 3", "name 1202\tsize 1202")
    );
    let questions = s.read(|t| t.rows().questions.iter().map(|q| (q.after, q.most)).collect::<Vec<_>>());
    assert_eq!(
        questions,
        [(None, COPY_AT_ONCE), (Some(502), COPY_AT_ONCE), (Some(1_002), COPY_AT_ONCE)]
    );
    assert!(
        s.page.shows("table-said") && !s.page.shows("table-cancel"),
        "who waited hears that it is done"
    );
}

/// The next question would begin below a row that now stands somewhere else.
#[gpui::test]
fn another_order_ends_the_copying(cx: &mut TestAppContext) {
    let s = far(cx);
    s.cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
    s.rows(|r| r.takes = Duration::from_secs(1));
    s.page.click("row-3").press("shift-end");
    s.arrives(1_202);
    s.page.press("secondary-c");
    s.later(1_400);
    assert_eq!(s.read(|t| t.rows().questions.len()), 2, "the first answer is here");
    s.page.click("title-name");
    s.later(9_000);
    assert_eq!(s.read(|t| t.rows().questions.len()), 2);
    assert_eq!(s.copied().as_deref(), Some("before"));
    assert!(!s.page.shows("table-said"));
}

#[gpui::test]
fn as_many_rows_as_can_be_copied_are_copied_and_one_more_is_too_many(cx: &mut TestAppContext) {
    let s = far(cx);
    for (last, want) in [(COPY_MOST - 1, Some(COPY_MOST as usize)), (COPY_MOST, None)] {
        s.cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
        s.rows(|r| r.loaded = 0..PAGE);
        s.update(|t, cx| t.select(Some(0), cx));
        s.page.click("row-0").press("shift-end");
        s.arrives(last);
        s.page.press("secondary-c");
        for _ in 0..COPY_MOST / 500 + 2 {
            s.later(1);
        }
        let lines = s.copied().unwrap_or_default().lines().count();
        assert_eq!(lines, want.unwrap_or(0), "up to row {last}");
        assert_eq!(s.page.shows("table-said"), want.is_none());
    }
}

#[gpui::test]
fn copying_ends_in_all_or_nothing(cx: &mut TestAppContext) {
    let s = far(cx);
    let set = |answers: Answers| {
        s.cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
        s.rows(|r| (r.answers, r.takes) = (answers, Duration::from_secs(1)));
        s.page.press("escape secondary-c");
        s.later(400);
    };
    s.page.click("row-3").click_with("row-6", Modifiers::shift());
    set(from_the_store);
    s.page.click("table-cancel");
    s.later(5_000);
    assert_eq!(s.copied().as_deref(), Some("before"), "Cancel");
    assert!(!s.page.shows("table-said"));
    let faults: [(&str, Answers); 4] = [
        ("a failure", |_| Some(Err("The project was closed.".into()))),
        ("a program without texts", |_| None),
        ("rows that are gone", |_| {
            Some(Ok(Lines {
                rows: Vec::new(),
                more: None,
                gone: true,
            }))
        }),
        ("more than can be copied", |ask| {
            let row = || vec!["x".into()];
            Some(Ok(Lines {
                rows: std::iter::repeat_with(row).take(ask.most).collect(),
                more: Some(ask.after.unwrap_or(0) + 500),
                gone: false,
            }))
        }),
    ];
    for (name, fault) in faults {
        set(fault);
        for _ in 0..COPY_MOST / 500 + 2 {
            s.later(1_000);
        }
        assert_eq!(s.copied().as_deref(), Some("before"), "{name}");
        assert!(s.page.shows("table-said") && !s.page.shows("table-cancel"), "{name}");
    }
    // All of them are known to be too many, so nobody is asked.
    s.rows(|r| r.questions.clear());
    s.page.press("secondary-a secondary-c");
    assert!(s.page.shows("table-said") && s.read(|t| t.rows().questions.is_empty()));
}
