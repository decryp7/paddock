use gpui::component::input::{Input, InputState};
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AppContext, Context, Entity, IntoElement, OwnedMenu, OwnedMenuItem, ParentElement, Render, Styled, TestAppContext, Window, div,
};
use paddock_desktop::dialogs::{self, Choice, Question};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::menus::{self, Command, Entry, Menu, Refused};
use paddock_desktop::windows;
use std::cell::RefCell;
use std::rc::Rc;

struct Main(Entity<InputState>);

impl Render for Main {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = div().h_8().w_full().children(menus::bar(window, cx));
        Frame::new("Main").child(bar).child(Input::new(&self.0))
    }
}

/// What ran, in order.
type Ran = Rc<RefCell<Vec<&'static str>>>;

fn command(id: &'static str, ran: &Ran) -> Command {
    let ran = ran.clone();
    Command::new(id, id, move |_| ran.borrow_mut().push(id))
}

fn program(cx: &TestAppContext) -> (TestAppContext, Page, Ran) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let show = |window: &mut Window, cx: &mut gpui::App| {
        let field = cx.new(|cx| InputState::new(window, cx));
        cx.new(|_| Main(field))
    };
    cx.update(|cx| drop(windows::show("main", window_options(), cx, show)));
    cx.run_until_parked();
    let main = Page::new("main window", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
    cx.update(|cx| main.window().update(cx, |_, w, _| w.activate_window())).unwrap();
    (cx, main, Ran::default())
}

fn set(cx: &TestAppContext, commands: impl IntoIterator<Item = Command>) -> Result<(), Refused> {
    let file = Menu::new("file", "File", commands.into_iter().map(Entry::from));
    cx.update(|cx| menus::set("Sample", vec![file], cx))
}

fn taken(ran: &Ran) -> Vec<&'static str> {
    ran.borrow_mut().drain(..).collect()
}

#[gpui::test(iterations = 20)]
fn a_command_runs_from_its_keys_and_from_the_menu(cx: &mut TestAppContext) {
    let (cx, main, ran) = program(cx);
    set(&cx, [command("open", &ran).keys("Mod+Shift+O"), command("shut", &ran)]).unwrap();
    main.press("secondary-shift-o");
    assert_eq!(taken(&ran), ["open"]);
    main.click("File");
    main.click("shut");
    assert_eq!(taken(&ran), ["shut"]);
}

#[gpui::test]
fn a_key_with_two_names_acts_under_both(cx: &mut TestAppContext) {
    let (cx, main, ran) = program(cx);
    let two = [
        command("smaller", &ran).keys("Mod+Minus"),
        command("back", &ran).keys("Option+ArrowLeft"),
    ];
    set(&cx, two).unwrap();
    main.press("secondary-- alt-left");
    assert_eq!(taken(&ran), ["smaller", "back"]);
}

#[gpui::test]
fn a_command_that_is_off_or_changed_runs_no_longer(cx: &mut TestAppContext) {
    let (cx, main, ran) = program(cx);
    set(&cx, [command("open", &ran).keys("Mod+O")]).unwrap();
    main.press("secondary-o");
    assert_eq!(taken(&ran), ["open"]);
    set(&cx, [command("open", &ran).keys("Mod+O").off(true)]).unwrap();
    main.press("secondary-o");
    assert_eq!(taken(&ran), [""; 0]);
    // Its keys go to another one, and back.
    set(&cx, [command("open", &ran).keys("Mod+P"), command("other", &ran).keys("Mod+O")]).unwrap();
    main.press("secondary-o secondary-p");
    assert_eq!(taken(&ran), ["other", "open"]);
    set(&cx, [command("open", &ran).keys("Mod+P")]).unwrap();
    main.press("secondary-o secondary-p");
    assert_eq!(taken(&ran), ["open"]);
    // It stays, but its keys are gone.
    set(&cx, [command("open", &ran)]).unwrap();
    main.press("secondary-p");
    assert_eq!(taken(&ran), [""; 0]);
}

#[gpui::test]
fn no_command_runs_while_a_question_is_open(cx: &mut TestAppContext) {
    let (cx, main, ran) = program(cx);
    set(&cx, [command("open", &ran).keys("Mod+O")]).unwrap();
    let question = Question {
        title: "Close?".into(),
        message: "It is not saved.".into(),
        choices: vec![Choice::new("save", "Save file")],
    };
    let answer = cx.update(|cx| dialogs::ask(main.window(), question, cx));
    cx.run_until_parked();
    let dialog = cx.read(|cx| dialogs::blocking(main.window().window_id(), cx)).unwrap();
    let dialog = Page::new("dialog", dialog, &cx);
    cx.update(|cx| dialog.window().update(cx, |_, w, _| w.activate_window())).unwrap();
    dialog.press("secondary-o");
    assert_eq!(taken(&ran), [""; 0]);
    dialog.press("escape");
    drop(answer);
    main.press("secondary-o");
    assert_eq!(taken(&ran), ["open"]);
}

#[gpui::test]
fn wrong_menus_are_refused_and_the_old_ones_stay(cx: &mut TestAppContext) {
    let (cx, main, ran) = program(cx);
    set(&cx, [command("open", &ran).keys("Mod+O")]).unwrap();
    let keys = |keys: &str| set(&cx, [command("new", &ran).keys(keys)]);
    assert_eq!(keys("Mod+Nothing"), Err(Refused::Keys("new".into(), "Mod+Nothing".into())));
    let same = set(&cx, [command("b", &ran).keys("Mod+S"), command("a", &ran).keys("mod+s")]);
    assert_eq!(same, Err(Refused::SameKeys("a".into(), "b".into())));
    // Mod is Ctrl on Windows and Linux, and Command on macOS.
    for keys in ["Ctrl+S", "Cmd+S"] {
        let same = set(&cx, [command("a", &ran).keys("Mod+S"), command("b", &ran).keys(keys)]);
        assert_eq!(same, Err(Refused::SameKeys("a".into(), "b".into())), "{keys}");
    }
    let twice = set(&cx, [command("a", &ran), command("a", &ran)]);
    assert!(matches!(twice, Err(Refused::Menus(_))), "{twice:?}");
    main.press("secondary-o");
    assert_eq!(taken(&ran), ["open"]);
}

/// As in every menu bar: while one menu is open, the pointer and the arrow keys go on to the others.
#[gpui::test]
fn an_open_menu_bar_goes_from_menu_to_menu(cx: &mut TestAppContext) {
    let (cx, main, ran) = program(cx);
    let menu = |name: &str, of: Command| Menu::new(name, name, [Entry::from(of)]);
    let find = Entry::Submenu("Find".into(), vec![command("next", &ran).into()]);
    let menus = vec![
        menu("File", command("open", &ran)),
        Menu::new("Search", "Search", [find]),
        menu("Help", command("about", &ran)),
    ];
    cx.update(|cx| menus::set("Sample", menus, cx)).unwrap();
    main.point_at("Search", 0.0, 0.0);
    assert!(!main.shows("menu-0"), "nothing opens before a click");
    main.click("File").point_at("Search", 0.0, 0.0);
    assert!(main.shows("Find") && !main.shows("open"));
    main.point_at("Help", 0.0, 0.0);
    assert!(main.shows("about") && !main.shows("Find"));
    main.press("right");
    assert!(main.shows("open"));
    main.press("left");
    assert!(main.shows("about"));
    // To the left again, then into the submenu, and on from there.
    main.press("left down right");
    assert!(main.shows("next"));
    main.press("right");
    assert!(main.shows("about"));
    main.press("down enter");
    assert_eq!(taken(&ran), ["about"]);
    // A click on the title closes it again.
    main.click("File");
    assert!(main.shows("open"));
    main.click("File");
    assert!(!main.shows("menu-0"));
    // What the menus say changes while the bar is there.
    cx.update(|cx| menus::set("Sample", vec![menu("Other", command("new", &ran))], cx))
        .unwrap();
    cx.run_until_parked();
    main.click("Other").click("new");
    assert_eq!(taken(&ran), ["new"]);
}

fn names(menu: &OwnedMenu) -> Vec<&str> {
    let name = |item: &OwnedMenuItem| match item {
        OwnedMenuItem::Separator => "-",
        OwnedMenuItem::Submenu(menu) => menu.name.as_str().to_owned().leak(),
        OwnedMenuItem::SystemMenu(menu) => menu.name.as_str().to_owned().leak(),
        OwnedMenuItem::Action { name, .. } => name.clone().leak(),
    };
    menu.items.iter().map(name).collect()
}

#[gpui::test]
fn the_menu_bar_has_the_items_of_macos(cx: &mut TestAppContext) {
    let (cx, _, ran) = program(cx);
    let app = [Command::quit("Quit Sample", |_| {}), command("about", &ran)].map(Entry::from);
    let file = [Entry::from(command("open", &ran).checked(true)), Entry::Separator];
    let menus = vec![Menu::new("app", "Sample", app), Menu::new("file", "File", file)];
    cx.update(|cx| menus::set("Sample", menus, cx)).unwrap();
    let bar = cx.read(|cx| cx.get_menus()).unwrap();
    assert_eq!(
        bar.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        ["Sample", "File", "Edit", "Window"]
    );
    let own = ["about", "-", "Services", "-", "Hide", "Hide Others", "Show All", "-", "Quit Sample"];
    assert_eq!(names(&bar[0]), own);
    assert_eq!(names(&bar[1]), ["open", "-"]);
    assert!(matches!(
        &bar[1].items[0],
        OwnedMenuItem::Action {
            checked: true,
            disabled: false,
            ..
        }
    ));
    assert_eq!(names(&bar[2]), ["Undo", "Redo", "-", "Cut", "Copy", "Paste", "Select All"]);
}

#[cfg(feature = "leak-detection")]
#[gpui::test]
fn no_menu_bar_is_left_after_20_windows(cx: &mut TestAppContext) {
    let (cx, main, ran) = program(cx);
    set(&cx, [command("open", &ran)]).unwrap();
    gpui::test_support::leaks::assert_nothing_stays(&cx, 20, || {
        let show = |window: &mut Window, cx: &mut gpui::App| {
            let field = cx.new(|cx| InputState::new(window, cx));
            cx.new(|_| Main(field))
        };
        cx.update(|cx| drop(windows::show("other", window_options(), cx, show)));
        cx.run_until_parked();
        let other = Page::new("other window", cx.read(|cx| windows::get("other", cx)).unwrap(), &cx);
        other.click("File");
        assert!(other.shows("open"));
        other.vanish();
    });
    // The bar of the window that stays still has its menus.
    main.click("File");
    main.click("open");
    assert_eq!(taken(&ran), ["open"]);
}

#[gpui::test]
fn a_bare_key_of_a_command_waits_while_a_menu_is_open(cx: &mut TestAppContext) {
    let (cx, main, ran) = program(cx);
    set(&cx, [command("reload", &ran).keys("F5"), command("remove", &ran).keys("Delete")]).unwrap();
    main.click("File");
    assert!(main.shows("menu-0"));
    main.press("delete");
    assert_eq!((taken(&ran), main.shows("menu-0")), (vec![], true), "delete");
}

#[gpui::test]
fn a_shortcut_closes_an_open_menu(cx: &mut TestAppContext) {
    let (cx, main, ran) = program(cx);
    set(&cx, [command("save", &ran).keys("Mod+S")]).unwrap();
    main.click("File").press("secondary-s");
    assert_eq!((taken(&ran), main.shows("menu-0")), (vec!["save"], false));
}

#[gpui::test]
fn a_menu_without_entries_in_the_bar_is_passed_over(cx: &mut TestAppContext) {
    let (cx, main, ran) = program(cx);
    let menus = vec![
        Menu::new("File", "File", [Entry::from(command("open", &ran))]),
        Menu::new("Tools", "Tools", []),
        Menu::new("Help", "Help", [Entry::from(command("about", &ran))]),
    ];
    let set = cx.update(|cx| menus::set("Sample", menus, cx));
    assert_eq!(set, Ok(()));
    main.click("File").point_at("Tools", 0.0, 0.0);
    // The menu of File and its title stay together.
    assert!(main.shows("open"));
    main.press("left");
    assert!(main.shows("about"), "File is the one that is open, and Help stands before it");
    main.press("left");
    assert!(main.shows("open"));
    main.press("escape").click("Tools");
    assert!(!main.shows("menu-0"));
}

#[gpui::test]
fn the_keyboard_is_back_after_a_walk_through_the_bar(cx: &mut TestAppContext) {
    let (cx, main, ran) = program(cx);
    let menu = |name: &str, of: Command| Menu::new(name, name, [Entry::from(of)]);
    let menus = vec![menu("File", command("open", &ran)), menu("Help", command("about", &ran))];
    cx.update(|cx| menus::set("Sample", menus, cx)).unwrap();
    // The text field, which is what Tab comes to last.
    main.press("shift-tab");
    let field = cx
        .update(|cx| main.window().update(cx, |_, window, cx| window.focused(cx)))
        .unwrap();
    let field = field.expect("the field has the keyboard");
    main.click("File").press("right");
    assert!(main.shows("about"));
    main.press("escape");
    let back = cx
        .update(|cx| main.window().update(cx, |_, window, _| field.is_focused(window)))
        .unwrap();
    assert!(back, "the keyboard is not where it was");
}
