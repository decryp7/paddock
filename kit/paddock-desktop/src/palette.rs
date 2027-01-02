//! The command palette of a main window: everything that stands in the menus, and the pages of its sidebar, found by typing a part of the
//! name. [`commands`] gives the two commands that open it, with their keys. The frame of the window draws it.

use crate::sidebar::Sidebar;
use crate::{layout, menus};
use gpui::base::FocusTrapElement;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::component::{Icon, IconName};
use gpui::first::First;
use gpui::focus::{self, Held};
use gpui::keys;
use gpui::menu;
use gpui::prelude::FluentBuilder;
use gpui::press::Clicks;
use gpui::text::t;
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, Global, HighlightStyle, InteractiveElement,
    IntoElement, Keystroke, ParentElement, Pixels, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, StyledText,
    Subscription, UnderlineStyle, WeakEntity, Window, WindowId, div, px,
};
use paddock_names::{Catalogue, Entry, How};
use serde_json::json;
use std::collections::HashMap;
use std::ops::Range;

/// Its part of the layout file.
const KEPT: &str = "palette";
/// How many commands are remembered as used lately, and how many rows are shown.
const MOST: (usize, usize) = (8, 50);
/// What stands before a command that is looked for from the pages.
const COMMANDS: char = '>';
const WIDTH: Pixels = px(600.0);
const ROW: Pixels = px(30.0);
/// How far Page up and Page down go.
const PAGE: isize = 10;

/// "All commands" and "Go to page", for a menu of the program, usually "View".
pub fn commands() -> [menus::Command; 2] {
    let one = |id: &str, label: SharedString, keys: &str, pages| menus::Command::new(id, label, move |cx| show(pages, cx)).keys(keys);
    [
        one(OWN[0], t("palette-all"), "Mod+Shift+P", false),
        one(OWN[1], t("palette-go"), "Mod+P", true),
    ]
}

/// Its own commands. They don't stand in the list that they open.
const OWN: [&str; 2] = ["palette.commands", "palette.pages"];

/// The palettes of the windows.
#[derive(Default)]
struct Palettes(HashMap<WindowId, WeakEntity<Palette>>);

impl Global for Palettes {}

fn show(pages: bool, cx: &mut App) {
    let Some(window) = cx.active_window() else { return };
    let palettes = cx.try_global::<Palettes>();
    let Some(palette) = palettes.and_then(|p| p.0.get(&window.window_id())?.upgrade()) else {
        return log::info!("the active window has no command palette");
    };
    // A window that closed just now needs none.
    gpui::if_there(window.update(cx, |_, window, cx| palette.update(cx, |p, cx| p.open(pages, window, cx))));
}

/// What a row does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Does {
    Command(String),
    Page(&'static str),
}

/// Something that can be found.
#[derive(Clone)]
struct Thing {
    does: Does,
    /// The menu it stands in.
    group: Option<String>,
    label: String,
    keys: String,
    checked: bool,
    off: bool,
    icon: Option<Icon>,
}

impl Thing {
    fn id(&self) -> &str {
        match &self.does {
            Does::Command(id) => id,
            Does::Page(id) => id,
        }
    }
}

/// Which things are shown, by their place in the list.
#[derive(Debug, Default, PartialEq, Eq)]
struct Found {
    places: First<usize>,
    /// How many of them, at the beginning, were used lately.
    lately: usize,
    /// None of them is what was typed; they are close to it.
    guessed: bool,
}

/// What fits to the text, best first. Without a text all of them, first the ones of `lately`.
fn find(things: &[Thing], asked: &str, lately: &[String]) -> Found {
    let place = |id: &str| things.iter().position(|t| t.id() == id);
    if asked.is_empty() {
        let mut places: Vec<_> = lately.iter().filter_map(|id| place(id)).collect();
        let lately = places.len();
        let others: Vec<_> = (0..things.len()).filter(|i| !places.contains(i)).collect();
        places.extend(others);
        return Found {
            places: First::of(places, MOST.1),
            lately,
            guessed: false,
        };
    }
    let entries = things.iter().map(|t| {
        let entry = Entry::new(t.id(), t.label.as_str());
        let entry = entry.weight(lately.iter().any(|id| id == t.id()).into());
        match &t.group {
            Some(group) => entry.fields(&[group.as_str()]),
            None => entry,
        }
    });
    let matches = match Catalogue::text(entries.collect()) {
        Ok(all) => all.search(asked, things.len()).matches,
        Err(e) => {
            log::error!("nothing can be found in the command palette: {e}");
            return Found::default();
        }
    };
    let mut guessed = !matches.is_empty() && matches.iter().all(|m| m.how == How::Typo);
    let mut places: Vec<_> = matches.iter().filter_map(|m| place(&m.id)).collect();
    // The search looks inside a word from three letters on. Some scripts put no space between words, and one letter can be a word there.
    if !asked.is_ascii() {
        let wanted = asked.to_lowercase();
        let inside: Vec<_> = (0..things.len())
            .filter(|i| things[*i].label.to_lowercase().contains(&wanted) && !places.contains(i))
            .collect();
        if guessed && !inside.is_empty() {
            (guessed, places) = (false, Vec::new());
        }
        places.extend(inside);
    }
    Found {
        places: First::of(places, MOST.1),
        lately: 0,
        guessed,
    }
}

/// What was typed, short enough to be said again.
fn short(asked: &str) -> String {
    let mut short: String = asked.chars().take(40).collect();
    if short.len() < asked.len() {
        short.push('…');
    }
    short
}

/// The parts of the label that were typed: at the start of a word, else inside one.
fn marks(asked: &str, label: &str) -> Vec<Range<usize>> {
    // Letter by letter: some letters have another length in lower case.
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let letters: Vec<(usize, char)> = label.char_indices().map(|(at, c)| (at, lower(c))).collect();
    let mut on = vec![false; letters.len()];
    for word in asked.split_whitespace() {
        let word: Vec<char> = word.chars().map(lower).collect();
        let here = |at: &usize| letters[*at..].iter().map(|(_, c)| c).take(word.len()).eq(&word);
        let starts = |at: &usize| *at == 0 || !letters[*at - 1].1.is_alphanumeric();
        let places = 0..letters.len();
        if let Some(at) = places.clone().filter(starts).find(here).or_else(|| places.clone().find(here)) {
            on[at..at + word.len()].fill(true);
        }
    }
    let mut found: Vec<Range<usize>> = Vec::new();
    for ((at, _), _) in letters.iter().zip(&on).filter(|(_, on)| **on) {
        let end = at + label[*at..].chars().next().map_or(0, char::len_utf8);
        match found.last_mut() {
            Some(last) if last.end == *at => last.end = end,
            _ => found.push(*at..end),
        }
    }
    found
}

/// The palette of one window. It is there as long as the window, open or not.
pub(crate) struct Palette {
    input: Entity<InputState>,
    open: Option<Held>,
    pages: Option<WeakEntity<Sidebar>>,
    things: Vec<Thing>,
    found: Found,
    now: usize,
    lately: Vec<String>,
    trap: FocusHandle,
    scroll: ScrollHandle,
    _heard: [Subscription; 2],
}

impl Palette {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let id = window.window_handle().window_id();
        let open: Vec<_> = cx.windows().iter().map(|w| w.window_id()).collect();
        let this = cx.weak_entity();
        let palettes = &mut cx.default_global::<Palettes>().0;
        palettes.retain(|window, _| open.contains(window));
        palettes.insert(id, this);
        let input = cx.new(|cx| InputState::new(window, cx));
        let typed = cx.subscribe(&input, |palette, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                palette.look(cx);
            }
        });
        let pressed = keys::first(&input.focus_handle(cx), window, cx, Self::key);
        let lately = layout::get(KEPT, cx).and_then(|kept| {
            let ids = kept["lately"].as_array()?.iter();
            let mut lately: Vec<String> = Vec::new();
            for id in ids.filter_map(|id| id.as_str()) {
                if !lately.iter().any(|known| known == id) {
                    lately.push(id.to_owned());
                }
            }
            lately.truncate(MOST.0);
            Some(lately)
        });
        Self {
            input,
            open: None,
            pages: None,
            things: Vec::new(),
            found: Found::default(),
            now: 0,
            lately: lately.unwrap_or_default(),
            trap: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            _heard: [typed, pressed],
        }
    }

    fn open(&mut self, pages: bool, window: &mut Window, cx: &mut Context<Self>) {
        let pages = pages && self.has_pages();
        let (typed, says) = match (pages, self.has_pages()) {
            (true, _) => ("", t("palette-type-page")),
            (false, true) => (">", t("palette-type-page")),
            (false, false) => ("", t("palette-type")),
        };
        self.input.update(cx, |input, cx| {
            input.set_placeholder(says, window, cx);
            input.set_value(typed, window, cx);
        });
        let field = self.input.focus_handle(cx);
        self.open = Some(focus::enter(self.open.take(), &self.trap, &field, window, cx));
        self.look(cx);
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.open.take() {
            open.close(window, cx);
            self.things.clear();
            self.found = Found::default();
            cx.notify();
        }
    }

    fn has_pages(&self) -> bool {
        self.pages.as_ref().is_some_and(|pages| pages.upgrade().is_some())
    }

    /// Whether commands are looked for, and the text that is.
    fn asked(&self, cx: &App) -> (bool, String) {
        let typed = self.input.read(cx).value();
        match typed.trim_start().strip_prefix(COMMANDS) {
            Some(rest) => (true, rest.trim().to_owned()),
            None => (!self.has_pages(), typed.trim().to_owned()),
        }
    }

    /// Finds again what was typed.
    fn look(&mut self, cx: &mut Context<Self>) {
        if self.open.is_none() {
            return;
        }
        let (commands, asked) = self.asked(cx);
        self.things = if commands {
            let listed = menus::listed(cx).into_iter().filter(|c| !OWN.contains(&c.id.as_str()));
            let things = listed.map(|c| Thing {
                does: Does::Command(c.id),
                group: c.group,
                label: c.label,
                keys: c.keys,
                checked: c.checked,
                off: c.off,
                icon: None,
            });
            things.collect()
        } else {
            let bar = self.pages.as_ref().and_then(WeakEntity::upgrade);
            let pages = bar.iter().flat_map(|bar| bar.read(cx).entries());
            let things = pages.map(|page| Thing {
                does: Does::Page(page.id()),
                group: None,
                label: page.name().to_string(),
                keys: String::new(),
                checked: false,
                off: false,
                icon: Some(page.icon().clone()),
            });
            things.collect()
        };
        self.found = find(&self.things, &asked, if commands { &self.lately } else { &[] });
        self.now = 0;
        self.scroll.scroll_to_item(0);
        cx.notify();
    }

    /// The keys that walk through the list. The field gets the others.
    fn key(&mut self, pressed: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.open.is_none() || pressed.modifiers.modified() {
            return false;
        }
        match pressed.key.as_str() {
            "down" => self.go(1, true, cx),
            "up" => self.go(-1, true, cx),
            "pagedown" => self.go(PAGE, false, cx),
            "pageup" => self.go(-PAGE, false, cx),
            "enter" => self.accept(self.now, window, cx),
            "escape" => self.close(window, cx),
            _ => return false,
        }
        true
    }

    fn go(&mut self, by: isize, around: bool, cx: &mut Context<Self>) {
        let many = self.found.places.shown().len() as isize;
        if many > 0 {
            let to = self.now as isize + by;
            self.now = if around { to.rem_euclid(many) } else { to.clamp(0, many - 1) } as usize;
            self.scroll.scroll_to_item(self.now);
            cx.notify();
        }
    }

    fn accept(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let thing = self.found.places.shown().get(row).map(|i| &self.things[*i]).filter(|t| !t.off);
        let Some(does) = thing.map(|t| t.does.clone()) else { return };
        self.close(window, cx);
        match does {
            Does::Command(id) => {
                self.lately.retain(|other| *other != id);
                self.lately.insert(0, id.clone());
                self.lately.truncate(MOST.0);
                layout::store(KEPT, json!({ "lately": self.lately }), cx);
                menus::start(&id, cx);
            }
            Does::Page(id) => {
                if let Some(bar) = self.pages.as_ref().and_then(WeakEntity::upgrade) {
                    bar.update(cx, |bar, cx| bar.go(id, cx));
                }
            }
        }
    }

    fn row(&self, row: usize, asked: &str, cx: &Context<Self>) -> AnyElement {
        let look = Theme::get(cx);
        let (c, thing, now) = (look.colors, &self.things[self.found.places.shown()[row]], row == self.now);
        let quiet = if thing.off { c.text_subtle.opacity(0.75) } else { c.text_muted };
        let mark = HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            underline: Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(look.accent.text),
                wavy: false,
            }),
            ..HighlightStyle::default()
        };
        let marks = marks(asked, &thing.label).into_iter().map(|range| (range, mark));
        let label = StyledText::new(thing.label.clone()).with_highlights(marks);
        let (id, off) = (format!("palette-{}", thing.id()), thing.off);
        let icon = match &thing.icon {
            Some(icon) => Some(icon.clone()),
            None => thing.checked.then(|| Icon::new(IconName::Check)),
        };
        let accepts = cx.listener(move |palette: &mut Self, _: &gpui::ClickEvent, window, cx| palette.accept(row, window, cx));
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || menu::said(&id, off))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(look.space.s2)
            .h(ROW)
            .px(look.space.s3)
            .rounded(look.radius.control)
            .text_color(if thing.off { quiet } else { c.text })
            .when(now, |d| menu::chosen(d, look))
            // As in a menu: only a pointer that moves chooses, not one that lies where the list opens.
            .on_mouse_move(cx.listener(move |palette, _, _, cx| {
                if palette.now != row {
                    palette.now = row;
                    cx.notify();
                }
            }))
            .clicks(format!("{} {}", thing.label, thing.off), accepts)
            .child(
                div()
                    .w(px(20.0))
                    .flex_none()
                    .text_color(quiet)
                    .children(icon.map(|icon| icon.size(px(16.0)))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .children(
                        thing
                            .group
                            .as_ref()
                            .map(|g| div().flex_none().text_color(quiet).child(format!("{g}: "))),
                    )
                    .child(div().min_w(px(0.0)).truncate().child(label)),
            )
            .when(!thing.keys.is_empty(), |d| {
                d.child(div().flex_none().text_color(quiet).child(thing.keys.clone()))
            })
            .when(thing.off, |d| d.tooltip(tip(t("palette-off"))))
            .into_any_element()
    }

    fn draw(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let look = Theme::get(cx);
        let (c, room) = (look.colors, window.viewport_size());
        let (commands, asked) = self.asked(cx);
        let heading = |text: SharedString| {
            div()
                .px(look.space.s3)
                .pt(look.space.s2)
                .pb(look.space.s1)
                .text_size(look.text.label.size)
                .text_color(c.text_muted)
                .child(text)
        };
        let lately = self.found.lately;
        // One child for each row, so that scrolling to one finds it.
        let rows = (0..self.found.places.shown().len()).map(|row| {
            let above = match row {
                0 if lately > 0 => Some(t("palette-lately")),
                _ if row == lately && lately > 0 => Some(t("palette-others")),
                _ => None,
            };
            let place = div().flex().flex_col().flex_none().w_full().children(above.map(heading));
            place.child(self.row(row, &asked, cx))
        });
        let rows: Vec<_> = rows.collect();
        let says = match (rows.is_empty(), self.found.guessed, commands) {
            (true, _, true) => Some(t("palette-no-command")),
            (true, _, false) => Some(t("palette-no-page")),
            (false, true, _) => Some(t("palette-guess")),
            _ => None,
        };
        let says = says.map(|says| {
            div()
                .debug_selector(|| "palette-says".into())
                .px(look.space.s3)
                .py(look.space.s2)
                .text_color(c.text_muted)
                .child(SharedString::from(says.replace("{asked}", &short(&asked))))
        });
        let list = div()
            .id("palette-list")
            .flex()
            .flex_col()
            .max_h((room.height * 0.6).min(px(400.0)))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(rows);
        let field = div()
            .debug_selector(|| "palette-input".into())
            .flex()
            .items_center()
            .h(look.density.field_height)
            .px(look.space.s3)
            .rounded(look.radius.input)
            .border_1()
            .border_color(look.accent.text)
            .bg(c.surface_1)
            .child(Input::new(&self.input).appearance(false).p_0().text_size(look.text.body.size));
        let palette = div()
            .id("palette")
            .debug_selector(|| "palette".into())
            .w(WIDTH.min(room.width - look.space.s4 * 2.0).max(px(0.0)))
            .flex()
            .flex_col()
            .gap(look.space.s1)
            .p(look.space.s2)
            .rounded(look.radius.popover)
            .border_1()
            .border_color(c.border_strong)
            .bg(look.menu_fill())
            .shadow_lg()
            .overflow_hidden()
            .max_h(room.height - look.layout.title_bar_height - look.space.s4 * 2.0)
            .text_size(look.text.body.size)
            .line_height(look.text.body.line)
            .occlude()
            // A press beside the field leaves the keyboard in it.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            // By its keys, or in the system's menu bar.
            .on_action(cx.listener(|palette, run: &menus::Run, window, cx| {
                if !OWN.contains(&run.id.as_str()) {
                    palette.close(window, cx);
                }
                cx.propagate();
            }))
            .child(field)
            .children(says)
            .child(list)
            .children(self.found.places.below(cx))
            .focus_trap("palette-trap", &self.trap);
        div()
            .id("palette-scrim")
            .debug_selector(|| "palette-scrim".into())
            .absolute()
            .inset_0()
            .occlude()
            .bg(c.scrim)
            .flex()
            .justify_center()
            .items_start()
            .pt(look.layout.title_bar_height + look.space.s4)
            .clicks("close", cx.listener(|palette, _, window, cx| palette.close(window, cx)))
            // A click in the palette isn't one beside it.
            .child(div().id("palette-place").clicks("nothing", |_, _, _| {}).child(palette))
            .into_any_element()
    }
}

/// The palette over a window, for its frame; `None` while it is closed. `pages` is the sidebar of the window.
pub(crate) fn draw(pages: Option<&Entity<Sidebar>>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let palette = window.use_keyed_state("palette", cx, Palette::new);
    palette.update(cx, |palette, cx| {
        palette.pages = pages.map(Entity::downgrade);
        palette.open.is_some().then(|| palette.draw(window, cx))
    })
}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn things() -> Vec<Thing> {
        let thing = |id: &str, group: Option<&str>, label: &str| Thing {
            does: Does::Command(id.into()),
            group: group.map(Into::into),
            label: label.into(),
            keys: String::new(),
            checked: false,
            off: false,
            icon: None,
        };
        vec![
            thing("settings", None, "Settings..."),
            thing("report", Some("File"), "Export report..."),
            thing("dark", Some("View"), "Dark theme"),
            thing("compact", Some("Density"), "Compact"),
            thing("overview", Some("Window"), "Overview"),
            thing("open", None, "打开设置"),
        ]
    }

    fn found(asked: &str, lately: &[&str]) -> (Vec<String>, bool) {
        let (things, lately) = (things(), lately.iter().map(|&id| id.into()).collect::<Vec<String>>());
        let found = find(&things, asked, &lately);
        (found.places.shown().iter().map(|i| things[*i].id().into()).collect(), found.guessed)
    }

    #[test]
    fn a_command_is_found_by_a_part_of_its_name() {
        for (asked, first) in [
            ("dark", "dark"),
            ("theme dark", "dark"),
            ("DA", "dark"),
            ("rep", "report"),
            ("exp rep", "report"),
            ("set", "settings"),
            // By its menu too, but a name counts for more.
            ("density", "compact"),
            ("view", "overview"),
        ] {
            let (ids, guessed) = found(asked, &[]);
            assert_eq!((ids.first().map(String::as_str), guessed), (Some(first), false), "{asked}: {ids:?}");
        }
        assert_eq!(found("setings", &[]), (vec!["settings".into()], true));
        // Without spaces between the words.
        for asked in ["设置", "设", "打"] {
            assert_eq!(found(asked, &[]), (vec!["open".into()], false), "{asked}");
        }
        assert_eq!(found("something else", &[]), (vec![], false));
    }

    #[test]
    fn without_a_text_the_ones_used_lately_come_first() {
        let (ids, _) = found("", &["compact", "gone in this version", "report"]);
        assert_eq!(ids, ["compact", "report", "settings", "dark", "overview", "open"]);
        assert_eq!(find(&things(), "", &["dark".into()]).lately, 1);
    }

    /// By the search, by a part of a word in a script without spaces, by both, and without a text.
    #[test]
    fn what_was_cut_is_counted() {
        let thing = |n: usize| Thing {
            does: Does::Command(format!("id{n}")),
            group: None,
            label: if n < 60 {
                format!("设置 {n}")
            } else {
                format!("打开设置{n} report")
            },
            keys: String::new(),
            checked: false,
            off: false,
            icon: None,
        };
        let things: Vec<_> = (0..312).map(thing).collect();
        for (asked, all) in [("", 312), ("report", 252), ("设置", 312), ("id", 0)] {
            let found = find(&things, asked, &[]).places;
            assert_eq!((found.shown().len(), found.all()), (all.min(MOST.1), all), "{asked}");
        }
    }

    #[test]
    fn what_was_typed_is_marked() {
        let marked = |asked: &str, label: &str| marks(asked, label).into_iter().map(|r| label[r].to_owned()).collect::<Vec<_>>();
        assert_eq!(marked("rep ex", "Export report"), ["Ex", "rep"]);
        assert_eq!(marked("port", "Export report"), ["port"]);
        // A letter that is longer in lower case, and letters of more than one byte.
        assert_eq!(marked("öff", "İ Öffnen"), ["Öff"]);
        assert_eq!(marked("no", "Export"), [""; 0]);
        assert_eq!(marked("", "Export"), [""; 0]);
    }
}
