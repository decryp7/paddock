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
use std::cell::Cell;
use std::sync::Arc;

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
    let after = change_with::<MenuBar>(&commands, change).unwrap();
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
    stage.until("it is the first one", || names::<MenuBar>(&stage) == before);
    let revision = || at_the_agent::<MenuBar>(&stage).revision;
    let seen = revision();
    page.press("down");
    page.press("alt-up");
    page.click(&format!("up-{}", before[0]));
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
fn no_more_than_the_catalogue_allows(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = list::<MenuBar>(&stage);
    let most = usize::from(at_the_agent::<MenuBar>(&stage).catalogue.surface.max_placements);
    assert!(!page.shows("many-items") && !page.shows("items-full"));
    page.click("add-ring");
    stage.until("there are five", || page.shows("many-items"));
    for _ in names::<MenuBar>(&stage).len()..most {
        // per-item: one edit adds one
        another_program::<MenuBar>(&stage, ring(Metric::Memory));
    }
    stage.until("it is full", || page.shows("items-full"));
    page.resize(900.0, 9000.0);
    page.click("add-ring");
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
    page.click(&format!("remove-{}", ids[0]));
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

#[test]
fn an_undo_takes_back_only_what_the_person_sees() {
    let now: View<MenuBar> = MenuBar::view(layout_view(&Default::default(), DynoSurface::MenuBar)).unwrap();
    let undo = |seen| edit::<MenuBar>(&Change::Undo { seen }, &now);
    assert_eq!(undo(now.revision), Ok(Some(Edit::Undo)));
    assert!(undo(now.revision + 1).unwrap_err().contains("nothing was undone"));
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
