//! The two lists in the settings window in memory, with a real agent.

use super::model::edit;
use super::*;
use crate::app::tests::Stage;
use crate::data::tests::tell;
use crate::dto::{AgentState, AgentStatus};
use crate::engine_settings::tests::page;
use crate::front::Push;
use dyno_core::tray_host::TrayAvailability;
use dyno_core::widgets::menu_bar::MenuBarKind;
use dyno_core::widgets::popover::{PopoverKind, PopoverWidget, VolumeChoice};
use dyno_core::widgets::{layout_view, MenuBarItem, Metric};
use gpui::test_support::Page;
use gpui::TestAppContext;
use paddock_desktop::windows;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

fn commands(stage: &Stage) -> Arc<Commands> {
    stage.cx.read(|cx| data::link(cx).read(cx).commands().clone())
}

fn at_the_agent<S: Shelf>(stage: &Stage) -> View<S> {
    view::<S>(commands(stage).layout(S::SURFACE).unwrap()).unwrap()
}

/// The names of what is there, in its order.
fn names<S: Shelf>(stage: &Stage) -> Vec<String> {
    let all = at_the_agent::<S>(stage).layout.placements;
    all.iter().map(|p| p.id.to_string()).collect()
}

/// The section, when its list is there. The rows push what is below them down, and a click would miss it.
fn list<S: Shelf>(stage: &Stage) -> Page {
    let page = page(stage, S::SECTION);
    page.resize(900.0, 3000.0);
    let last = format!("item-{}", names::<S>(stage).pop().unwrap());
    stage.until("the list is there", || page.shows(&last));
    page
}

/// What another program does: it asks the agent itself.
fn another_program<S: Shelf>(stage: &Stage, edit: Edit<S::Widget>) {
    let base_revision = None;
    let edit = S::edit(edit);
    stage.link().call(Request::EditWidgetLayout { edit, base_revision }).unwrap();
}

fn ring(metric: Metric) -> Edit<MenuBarItem> {
    let widget = MenuBarItem::Ring { metric };
    Edit::Add {
        widget,
        span: None,
        at: None,
    }
}

fn label(stage: &Stage, at: usize) -> String {
    match &at_the_agent::<MenuBar>(stage).layout.placements[at].widget {
        MenuBarItem::Number { label, .. } => label.clone(),
        other => panic!("{other:?}"),
    }
}

#[gpui::test]
fn an_edit_on_an_old_arrangement_is_made_once_more(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.main();
    let commands = commands(&stage);
    let times = Cell::new(0);
    let others = Cell::new(1);
    let change = |now: &View<MenuBar>| {
        times.set(times.get() + 1);
        if times.get() <= others.get() {
            another_program::<MenuBar>(&stage, ring(Metric::GpuLoad));
        }
        let last = now.layout.placements.last().unwrap().id.clone();
        Ok(Some(Edit::Remove { id: last }))
    };
    let (after, _) = change_with::<MenuBar>(&commands, change).unwrap();
    // The second time it was the ring of the other program that was the last one.
    assert_eq!((times.get(), after.layout.placements.len()), (2, 4));
    times.set(0);
    others.set(5);
    let refused = change_with::<MenuBar>(&commands, change).unwrap_err();
    assert_eq!((refused.code, times.get()), (ErrorCode::Stale, 2), "it ends");
}

#[gpui::test]
fn an_item_moves_with_a_button_and_with_the_keys(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    let before = names::<MenuBar>(&stage);
    let swapped = vec![before[1].clone(), before[0].clone(), before[2].clone(), before[3].clone()];
    page.click(&format!("down-{}", before[0]));
    stage.until("it moved", || names::<MenuBar>(&stage) == swapped);
    page.click(&format!("up-{}", before[0]));
    stage.until("it moved back", || names::<MenuBar>(&stage) == before);
    page.click(&format!("label-{}", before[0])).press("alt-down");
    stage.until("it moved again", || names::<MenuBar>(&stage) == swapped);
    // From the label back over the style, the value and "Remove" to "Move down", which is off when the row has come to the end.
    page.click(&format!("label-{}", before[0]));
    for _ in 0..4 {
        page.press("shift-tab");
    }
    page.press("alt-up");
    stage.until("it moved back", || names::<MenuBar>(&stage) == before);
    page.press("alt-end");
    let last = || names::<MenuBar>(&stage).pop().unwrap();
    stage.until("it is the last one", || last() == before[0]);
    // The first one can't go up, and no other key moves it.
    page.press("alt-home");
    let up = format!("up-{}", before[0]);
    stage.until("it is the first one", || names::<MenuBar>(&stage) == before && !page.is_on(&up));
    let revision = || at_the_agent::<MenuBar>(&stage).revision;
    let seen = revision();
    page.press("down");
    page.press("alt-up");
    page.click_off(&up);
    stage.cx.run_until_parked();
    assert_eq!(revision(), seen);
}

#[gpui::test]
fn one_is_added_removed_and_brought_back(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<Popup>(&stage);
    let before = names::<Popup>(&stage);
    assert!(!page.shows("add-cpuMemory") && !page.shows("Undo: Remove"));
    page.click("add-network");
    stage.until("it is there", || page.shows("item-network"));
    assert_eq!(names::<Popup>(&stage).len(), before.len() + 1);
    // A widget of two widths has one more field.
    page.click("width-network");
    page.click("entry-2");
    let width = || at_the_agent::<Popup>(&stage).layout.placements.pop().unwrap().place.span;
    stage.until("it is as wide as the popup", || width() == 2);
    page.click("remove-network");
    stage.until("it is gone", || !page.shows("item-network"));
    page.click("undo-items");
    stage.until("it is back", || page.shows("item-network"));
    page.click("reset-items");
    stage.until("all is as at first", || {
        names::<Popup>(&stage) == before && !page.shows("item-network")
    });
}

#[gpui::test]
fn what_is_typed_is_saved_when_the_field_is_left(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    let ids = names::<MenuBar>(&stage);
    page.click(&format!("label-{}", ids[0])).type_text("Chip");
    page.click(&format!("unit-{}", ids[0])).type_text("pct");
    stage.until("the label is saved", || label(&stage, 0) == "Chip");
    // Too much stays in its field, with the reason, and isn't cut.
    page.click(&format!("label-{}", ids[1]))
        .type_text("A label that is much too long")
        .press("enter");
    let wrong = format!("label-{}-wrong", ids[1]);
    stage.until("it says why", || page.shows(&wrong));
    assert_eq!(label(&stage, 1), "");
    // The change of somebody else doesn't take it away.
    another_program::<MenuBar>(&stage, ring(Metric::Memory));
    stage.until("the new one shows", || page.shows("item-ring"));
    assert!(page.shows(&wrong));
    // Not even when it is a change of the same field.
    let mut theirs = at_the_agent::<MenuBar>(&stage).layout.placements.swap_remove(1);
    if let MenuBarItem::Number { label, .. } = &mut theirs.widget {
        label.push_str("Theirs");
    }
    let (id, widget) = (theirs.id, theirs.widget);
    another_program::<MenuBar>(&stage, Edit::Replace { id, widget });
    another_program::<MenuBar>(&stage, ring(Metric::GpuLoad));
    stage.until("the next one shows", || page.shows("item-ring-2"));
    assert!(page.shows(&wrong));
    // Nor is it lost without a question.
    let window = page.window().window_id();
    assert!(!page.click_close());
    stage.until("it asks", || stage.cx.read(|cx| dialogs::blocking(window, cx)).is_some());
    let asks = stage.cx.read(|cx| dialogs::blocking(window, cx)).unwrap();
    Page::new("dialog", asks, &stage.cx).click("discard-items");
    stage.until("it is closed", || stage.cx.read(|cx| windows::get("settings", cx)).is_none());
    let MenuBarItem::Number { unit, .. } = &at_the_agent::<MenuBar>(&stage).layout.placements[0].widget else {
        panic!("a number")
    };
    assert_eq!(unit, "pct");
}

/// The list of the menu bar in a window without the rest of the settings.
fn editor(stage: &Stage) -> Entity<Editor<MenuBar>> {
    stage.main();
    let made = Rc::new(RefCell::new(None));
    let keeps = made.clone();
    let build = move |window: &mut Window, cx: &mut App| {
        let editor = cx.new(|cx| Editor::<MenuBar>::new(window, cx));
        *keeps.borrow_mut() = Some(editor.clone());
        editor
    };
    drop(
        stage
            .cx
            .update(|cx| windows::show("list", gpui::WindowOptions::default(), cx, build)),
    );
    stage.until("the window is there", || made.borrow().is_some());
    made.take().unwrap()
}

/// The line about a new icon stands until the next change.
#[gpui::test]
fn a_new_one_is_known_until_the_next_change(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let editor = editor(&stage);
    let does = |change| stage.cx.update(|cx| editor.update(cx, |editor, cx| editor.does(change, cx)));
    let was_added = || stage.cx.read(|cx| editor.read(cx).was_added);
    does(Change::Edit(ring(Metric::Memory)));
    stage.until("it is added", was_added);
    let last = at_the_agent::<MenuBar>(&stage).layout.placements.pop().unwrap();
    does(Change::Move(last.id, -1));
    assert!(!was_added());
    stage.until("it moved", || stage.cx.read(|cx| editor.read(cx).works.is_none()));
    assert!(!was_added());
}

/// The answer to an own change was on its way for longer than somebody else's change and the reading of it.
#[gpui::test]
fn an_older_answer_does_not_take_the_place_of_a_newer_list(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let editor = editor(&stage);
    let count = || {
        stage
            .cx
            .read(|cx| editor.read(cx).seen(cx).map_or(0, |view| view.layout.placements.len()))
    };
    stage.until("the list is there", || count() == 4);
    let old = at_the_agent::<MenuBar>(&stage);
    let change = Change::Set(old.layout.placements[0].id.clone(), "label", "Chip".into());
    let (work, answer) = (change.clone(), Rc::new(RefCell::new(None)));
    let keeps = answer.clone();
    stage.cx.update(|cx| {
        let done = data::command(cx, move |commands| {
            change_with::<MenuBar>(commands, |now| edit::<MenuBar>(&work, now))
        });
        cx.spawn(async move |_| *keeps.borrow_mut() = Some(done.await)).detach();
    });
    stage.until("it is answered", || answer.borrow().is_some());
    another_program::<MenuBar>(&stage, ring(Metric::Memory));
    stage.until("the new one shows", || count() == 5);
    let late = answer.take().unwrap();
    stage
        .cx
        .update(|cx| editor.update(cx, |editor, cx| editor.ended(&change, late, cx)));
    assert_eq!(count(), 5);
    // Nor does an older answer to the question itself.
    let asked = stage.cx.read(|cx| editor.read(cx).asked.clone());
    stage.cx.update(|cx| asked.update(cx, |asked, cx| asked.answer(Ok(old), cx)));
    assert_eq!(count(), 5);
}

/// The press takes the keyboard from the field, and what was typed is saved or refused then. The button stays under the pointer.
#[gpui::test]
fn the_click_that_leaves_a_field_arrives(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    let id = names::<MenuBar>(&stage).remove(0);
    let (field, wrong) = (format!("label-{id}"), format!("label-{id}-wrong"));
    page.click(&field).type_text("A label that is much too long");
    let at = page.bounds("add-ring");
    page.hold("add-ring", 0.0, 0.0);
    assert_eq!(page.bounds("add-ring"), at);
    page.release();
    stage.until("the click arrived", || page.shows("item-ring"));
    assert!(page.shows(&wrong));
}

/// The click stores the text first. That is the person's own change, so "Undo" takes it back.
#[gpui::test]
fn undo_takes_back_what_was_typed_just_before(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    let (id, before) = (names::<MenuBar>(&stage).remove(0), label(&stage, 0));
    page.click("add-ring");
    stage.until("it is there", || page.shows("item-ring"));
    let there = at_the_agent::<MenuBar>(&stage).revision;
    page.click(&format!("label-{id}")).press("secondary-a").type_text("Mine");
    page.click("undo-items");
    stage.until("both are done", || at_the_agent::<MenuBar>(&stage).revision == there + 2);
    assert_eq!(label(&stage, 0), before);
    assert!(page.shows("item-ring"));
}

/// So does a line above the list, which may come at any moment.
#[gpui::test]
fn a_line_above_the_list_takes_no_click_away(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    let at = page.bounds("add-ring");
    page.hold("add-ring", 0.0, 0.0);
    tell(&stage, Push::Tray(TrayAvailability::no_host()));
    assert_eq!(page.bounds("add-ring"), at);
    page.release();
    assert!(page.shows("no-place"));
    stage.until("the click arrived", || page.shows("item-ring"));
}

/// The agent keeps a text without the spaces at its ends.
#[gpui::test]
fn a_space_at_the_end_is_no_unsaved_change(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    page.click(&format!("label-{}", names::<MenuBar>(&stage)[0]))
        .type_text("Chip ")
        .press("tab");
    stage.until("it is saved", || label(&stage, 0) == "Chip");
    let window = page.window().window_id();
    page.click_close();
    let is_closed = || stage.cx.read(|cx| windows::get("settings", cx)).is_none();
    stage.until("it closes or asks", || {
        is_closed() || stage.cx.read(|cx| dialogs::blocking(window, cx)).is_some()
    });
    assert!(is_closed(), "it asks about what is saved");
}

/// The news of the person's own change may come before its answer.
#[gpui::test]
fn an_own_text_with_a_space_is_not_taken_for_the_change_of_somebody_else(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let editor = editor(&stage);
    stage.until("the list is there", || stage.cx.read(|cx| !editor.read(cx).controls.is_empty()));
    let mut new = at_the_agent::<MenuBar>(&stage);
    new.revision += 1;
    if let MenuBarItem::Number { label, .. } = &mut new.layout.placements[0].widget {
        *label = "Chip".into();
    }
    let name = (new.layout.placements[0].id.clone(), "label");
    let window = stage.cx.read(|cx| windows::get("list", cx)).unwrap();
    let mut cx = stage.cx.clone();
    // In one step, so that the list is there before the answer to the change.
    let there = window.update(&mut cx, |_, window, cx| {
        editor.update(cx, |editor, cx| {
            let Some(Control::Text(typed)) = editor.controls.get(&name) else {
                panic!("no field for the label");
            };
            typed.state.clone().update(cx, |state, cx| state.set_value("Chip ", window, cx));
            editor.stores(&name, window, cx);
            editor.asked.clone().update(cx, |asked, cx| asked.answer(Ok(new), cx));
        });
    });
    there.unwrap();
    stage.cx.read(|cx| {
        let editor = editor.read(cx);
        let Some(Control::Text(typed)) = editor.controls.get(&name) else {
            panic!("no field for the label");
        };
        assert!(editor.works.is_some(), "its answer is still on its way");
        assert_eq!(
            (typed.text(cx), typed.wrong.clone(), typed.is_another),
            ("Chip".into(), None, false)
        );
    });
    stage.until("it is saved", || label(&stage, 0) == "Chip");
}

/// As in the other settings: whoever types reads that another program was faster, and only Enter saves over it.
#[gpui::test]
fn what_another_program_wrote_is_not_overwritten_unseen(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    let id = names::<MenuBar>(&stage).remove(0);
    page.click(&format!("label-{id}")).type_text("Mine");
    let mut theirs = at_the_agent::<MenuBar>(&stage).layout.placements.swap_remove(0);
    if let MenuBarItem::Number { label, .. } = &mut theirs.widget {
        label.push_str("Theirs");
    }
    let (theirs, widget) = (theirs.id, theirs.widget);
    another_program::<MenuBar>(&stage, Edit::Replace { id: theirs, widget });
    stage.until("it is said", || page.shows(&format!("label-{id}-wrong")));
    let revision = at_the_agent::<MenuBar>(&stage).revision;
    page.press("tab");
    // A change that comes after it is there, so nothing else is on its way.
    page.click("add-ring");
    stage.until("there is a ring", || page.shows("item-ring"));
    assert_eq!(
        (label(&stage, 0), at_the_agent::<MenuBar>(&stage).revision),
        ("Theirs".into(), revision + 1)
    );
    page.click(&format!("label-{id}")).press("enter");
    stage.until("the person's is saved", || label(&stage, 0) == "Mine");
    stage.until("nothing is said any more", || !page.shows(&format!("label-{id}-wrong")));
}

#[gpui::test]
fn closing_the_window_saves_what_was_typed(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    let ids = names::<MenuBar>(&stage);
    page.click(&format!("label-{}", ids[0])).type_text("Chip");
    page.click_close();
    stage.until("it is closed", || stage.cx.read(|cx| windows::get("settings", cx)).is_none());
    assert_eq!(label(&stage, 0), "Chip");
}

#[gpui::test]
fn the_order_is_kept_when_the_agent_starts_anew(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<Popup>(&stage);
    page.click("up-cpu-memory");
    let moved = ["active-alarms", "cpu-memory", "disk-space"];
    stage.until("it moved", || names::<Popup>(&stage) == moved);
    stage.agent_goes();
    stage.next_agent();
    assert_eq!(names::<Popup>(&stage), moved);
}

/// In a narrow window the fields go to the next line. None lies over another or reaches out of its row.
#[gpui::test]
fn the_fields_of_a_row_have_room_in_a_narrow_window(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let editor = editor(&stage);
    let page = stage.window("list");
    page.resize(980.0, 3000.0);
    let last = format!("item-{}", names::<MenuBar>(&stage).pop().unwrap());
    stage.until("the list is there", || page.shows(&last));
    for kind in ["add-ring", "add-lineGraph", "add-horizontalMeter"] {
        let before = names::<MenuBar>(&stage).len();
        page.click(kind);
        stage.until("it is there", || {
            let now = names::<MenuBar>(&stage);
            now.len() > before && page.shows(&format!("item-{}", now.last().unwrap()))
        });
    }
    let mut fields: Vec<_> = stage.cx.read(|cx| {
        let fields = editor.read(cx).controls.keys();
        fields.map(|(id, field)| (id.to_string(), (*field).to_owned())).collect()
    });
    assert!(fields.len() >= 14, "{fields:?}");
    for id in names::<MenuBar>(&stage) {
        fields.extend(["up", "down", "remove"].map(|does| (id.clone(), does.to_owned())));
    }
    let mut lines = Vec::new();
    for width in [980.0, 640.0, 420.0] {
        page.resize(width, 3000.0);
        stage.cx.run_until_parked();
        let place = |name: &str| page.bounds(name).unwrap_or_else(|| panic!("{name} at {width}"));
        let all: Vec<_> = fields.iter().map(|(id, f)| (id, f, place(&format!("{f}-{id}")))).collect();
        for (n, (id, field, at)) in all.iter().enumerate() {
            let row = place(&format!("item-{id}"));
            let inside = at.left() >= row.left() && at.right() <= row.right() && at.bottom() <= row.bottom();
            assert!(inside, "{field} of {id} at {width}: {at:?} in {row:?}");
            for (other_id, other, over) in &all[n + 1..] {
                assert!(!at.intersects(over), "{field} of {id} and {other} of {other_id} at {width}");
            }
        }
        let rows = names::<MenuBar>(&stage);
        lines.push(
            rows.iter()
                .map(|id| f32::from(place(&format!("item-{id}")).size.height))
                .sum::<f32>(),
        );
    }
    assert!(lines[2] > lines[0], "the fields go on in another line: {lines:?}");
}

// clock: data — the windows' clock stands still until the test moves it
/// Below the list stands the popup with the values of now. Its buttons do nothing, and the popup doesn't open for it.
#[gpui::test]
fn the_popup_is_shown_below_its_list(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<Popup>(&stage);
    stage.until("its values are there", || {
        stage.later(Duration::from_secs(1));
        page.shows("half-CPU") && !page.shows("disk-space-waits") && !page.shows("active-alarms-waits")
    });
    let place = |name: &str| page.bounds(name).unwrap();
    assert!(place("popup-preview").top() >= place("item-cpu-memory").bottom());
    let tops = || ["active-alarms", "disk-space", "cpu-memory"].map(|id| f32::from(place(&format!("popup-{id}")).top()));
    let before = tops();
    assert!(before[0] < before[1] && before[1] < before[2], "{before:?}");
    page.click("up-cpu-memory");
    stage.until("it follows the list", || tops()[2] < tops()[1]);
    page.click("add-network");
    stage.until("the new one has values", || {
        stage.later(Duration::from_secs(1));
        page.shows("popup-network") && !page.shows("network-waits")
    });
    assert!(!stage.shell().popover_wants_values());
}

#[gpui::test]
fn a_style_is_chosen_for_one_item(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    let ids = names::<MenuBar>(&stage);
    page.click(&format!("style-{}", ids[0]));
    page.click("entry-Ring");
    let kind = |at: usize| at_the_agent::<MenuBar>(&stage).layout.placements[at].widget.kind();
    stage.until("it is a ring", || kind(0) == MenuBarKind::Ring);
    assert_eq!(
        (names::<MenuBar>(&stage), kind(1)),
        (ids.clone(), MenuBarKind::Number),
        "its name stays"
    );
    stage.until("a ring has no label", || !page.shows(&format!("label-{}", ids[0])));
}

#[gpui::test]
fn a_value_is_chosen_for_one_item(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    let ids = names::<MenuBar>(&stage);
    let metric = |at: usize| at_the_agent::<MenuBar>(&stage).layout.placements[at].widget.metric().clone();
    let (first, second) = (metric(0), metric(1));
    assert_ne!(first, Metric::Swap);
    page.click(&format!("metric-{}", ids[0]));
    page.click(&format!("entry-{}", Metric::Swap.title()));
    stage.until("it shows the other one", || metric(0) == Metric::Swap);
    // Of several numbers the row says which one it is.
    stage.until("its row says so", || page.shows("Number: Swap"));
    assert_eq!((names::<MenuBar>(&stage), metric(1)), (ids, second));
}

#[gpui::test]
fn a_volume_is_chosen_for_the_popup(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<Popup>(&stage);
    let disk = || {
        let all = at_the_agent::<Popup>(&stage).layout.placements;
        all.into_iter().find(|p| p.widget.kind() == PopoverKind::DiskSpace).unwrap()
    };
    let id = disk().id;
    for (entry, volume) in [("system", VolumeChoice::System), ("all", VolumeChoice::All)] {
        page.click(&format!("volume-{id}"));
        page.click(&format!("entry-{entry}"));
        stage.until("it shows the other one", || disk().widget == PopoverWidget::disk(volume.clone()));
    }
}

#[gpui::test]
fn no_more_than_the_catalogue_allows(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    let most = usize::from(at_the_agent::<MenuBar>(&stage).catalogue.surface.max_placements);
    assert!(!page.shows("many-items") && !page.shows("items-full"));
    assert!(page.shows(&format!("4 of {most}")));
    // These two draw one picture, and it names their rows.
    assert!(page.shows("Download") && page.shows("Rate with an arrow"));
    page.click("add-ring");
    stage.until("there are five", || page.shows("many-items"));
    for _ in names::<MenuBar>(&stage).len()..most {
        // per-item: one edit adds one
        another_program::<MenuBar>(&stage, ring(Metric::Memory));
    }
    stage.until("it is full", || page.shows("items-full"));
    page.resize(900.0, 9000.0);
    page.click_off("add-ring");
    stage.cx.run_until_parked();
    assert_eq!(names::<MenuBar>(&stage).len(), most);
    assert!(!page.shows("items-trouble"), "the button is off");
}

#[gpui::test]
fn nothing_can_be_changed_while_the_agent_is_away(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    let ids = names::<MenuBar>(&stage);
    let field = format!("label-{}", ids[0]);
    assert!(page.shows(&field));
    tell(&stage, Push::Agent(AgentStatus::new(AgentState::Restarting, None)));
    assert!(page.shows(&format!("item-{}", ids[0])) && !page.shows(&field));
    page.click_off(&format!("remove-{}", ids[0]));
    stage.cx.run_until_parked();
    assert_eq!(names::<MenuBar>(&stage), ids);
}

#[gpui::test]
fn a_desktop_without_a_place_for_icons_is_named(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.main();
    // It is told before anybody opens the settings.
    tell(&stage, Push::Tray(TrayAvailability::no_host()));
    let page = list::<MenuBar>(&stage);
    assert!(page.shows("no-place"));
    tell(&stage, Push::Tray(TrayAvailability::Shown));
    assert!(!page.shows("no-place"));
}

/// The agent has another text than the person saw, also when the window did not hear of it yet.
#[test]
fn a_typed_text_replaces_only_what_the_person_saw() {
    let mut now: View<MenuBar> = MenuBar::view(layout_view(&Default::default(), DynoSurface::MenuBar)).unwrap();
    if let MenuBarItem::Number { label, .. } = &mut now.layout.placements[0].widget {
        label.push_str("Theirs");
    }
    let first = &now.layout.placements[0];
    let types = |field, seen: &str, value: &str| {
        let (id, seen, value) = (first.id.clone(), seen.into(), value.into());
        edit::<MenuBar>(&Change::Type { id, field, seen, value }, &now)
    };
    assert!(matches!(types("label", "Theirs", "Mine"), Ok(Some(Edit::Replace { .. }))));
    assert_eq!(types("label", "CPU", "Theirs"), Ok(None), "it is so already");
    let why = types("label", "CPU", "Mine").unwrap_err();
    assert_eq!(
        why,
        "Another program changed this to \u{201c}Theirs\u{201d} meanwhile, so yours was not saved."
    );
    assert!(types("unit", "%", "pct").unwrap_err().contains("changed this to nothing"));
}

#[test]
fn an_undo_takes_back_only_what_the_person_sees() {
    let now: View<MenuBar> = MenuBar::view(layout_view(&Default::default(), DynoSurface::MenuBar)).unwrap();
    let undo = |seen| edit::<MenuBar>(&Change::Undo { seen }, &now);
    assert_eq!(undo(now.revision), Ok(Some(Edit::Undo)));
    assert!(undo(now.revision + 1).unwrap_err().contains("nothing was put back"));
    // One that waited behind an own change means that one, but not when somebody else had been faster than that.
    let waited = |seen| {
        let mut undo = Change::<MenuBarItem>::Undo { seen };
        undo.follows_own(Step { before: 5, after: 6 });
        undo
    };
    assert_eq!(waited(5), Change::Undo { seen: 6 });
    assert_eq!(waited(4), Change::Undo { seen: 4 });
}

#[test]
fn a_change_of_what_is_gone_says_so_and_one_that_is_so_already_does_nothing() {
    let now: View<Popup> = Popup::view(layout_view(&Default::default(), DynoSurface::Popover)).unwrap();
    let disk = now
        .layout
        .placements
        .iter()
        .find(|p| p.widget.kind() == PopoverKind::DiskSpace)
        .unwrap();
    let set = |id: &PlacementId, value: &str| edit::<Popup>(&Change::Set(id.clone(), "volume", value.into()), &now);
    assert_eq!(set(&disk.id, "all"), Ok(None));
    let one = PopoverWidget::disk(VolumeChoice::Mount("/Volumes/Backup".into()));
    assert_eq!(
        set(&disk.id, "volume:/Volumes/Backup"),
        Ok(Some(Edit::Replace {
            id: disk.id.clone(),
            widget: one
        }))
    );
    let gone = PlacementId::new("gone").unwrap();
    assert!(set(&gone, "system").unwrap_err().contains("removed meanwhile"));
    let first = &now.layout.placements[0].id;
    assert_eq!(edit::<Popup>(&Change::Move(first.clone(), -1), &now), Ok(None));
}
