//! The board's menus: for one widget, to add one, and for the whole board.

use super::words::{MOVES, Move, with};
use super::{Board, Options, Tiles};
use crate::dialogs::{Choice, Question, ask, form};
use gpui::component::input::{Input, InputState};
use gpui::menu::{self, At, Entry};
use gpui::text::t;
use gpui::theme::Theme;
use gpui::{AppContext, Context, Entity, IntoElement, ParentElement, Pixels, Point, Render, SharedString, Styled, WeakEntity, Window, div};
use paddock_widgets::{Dir, Edit, PlacementId, Preset, PresetId, Widget};

/// An entry that does something with the board.
fn entry<T: Tiles>(
    board: &WeakEntity<Board<T>>,
    label: impl Into<SharedString>,
    does: impl Fn(&mut Board<T>, &mut Window, &mut Context<Board<T>>) + 'static,
) -> Entry {
    let board = board.clone();
    Entry::new(label, move |window, cx| {
        if let Some(board) = board.upgrade() {
            board.update(cx, |board, cx| does(board, window, cx));
        }
    })
}

impl<T: Tiles> Board<T> {
    fn open(&mut self, entries: Vec<Entry>, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        menu::open(entries, At::Point(at), None, |board: &mut Self| &mut board.menu, self, window, cx);
    }

    pub(super) fn open_widget_menu(&mut self, id: &PlacementId, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self.widget(id).map(Widget::kind) else { return };
        let (board, title, options) = (cx.weak_entity(), self.title(id), self.tiles.has_options(kind));
        let mut entries = Vec::new();
        for does in MOVES {
            let of = id.clone();
            entries.push(entry(&board, does.label(), move |b, _, cx| b.go(does, of.clone(), cx)).off(!self.works(does, id)));
            if matches!(does, Move::Nudge(Dir::Down) | Move::Last | Move::Grow(Dir::Up)) {
                entries.push(Entry::line());
            }
        }
        if options {
            let of = id.clone();
            let emit = move |_: &mut Self, _: &mut Window, cx: &mut Context<Self>| cx.emit(Options(of.clone()));
            entries.push(entry(&board, with(&t("board-options"), &title), emit));
        }
        let of = id.clone();
        entries.push(entry(&board, with(&t("board-remove"), &title), move |b, _, cx| {
            b.edit(Edit::Remove { id: of.clone() }, cx);
        }));
        // The keyboard goes back to the widget that the menu was about.
        if let Some(part) = self.parts.get(id) {
            part.focus.focus(window, cx);
        }
        self.open(entries, at, window, cx);
    }

    pub(super) fn open_add_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(view), board) = (&self.view, cx.weak_entity()) else {
            return;
        };
        let placed = &view.layout.placements;
        let full = placed.len() >= view.catalogue.surface.max_placements.into();
        let kinds = view.catalogue.kinds.iter().map(|k| {
            let there = placed.iter().filter(|p| p.widget.kind() == k.kind).count() >= k.max_instances.into();
            let label = if there {
                with(&t("board-there"), &k.title)
            } else {
                k.title.clone().into()
            };
            let kind = k.kind;
            let add = move |b: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                if !b.editing {
                    b.set_editing(true, window, cx);
                }
                let (widget, span, at) = (b.tiles.fresh(kind), None, None);
                b.edit(Edit::Add { widget, span, at }, cx);
            };
            entry(&board, label, add).off(there || full)
        });
        let entries = full.then(|| Entry::caption(t("board-full"))).into_iter().chain(kinds).collect();
        self.open(entries, at, window, cx);
    }

    pub(super) fn open_more_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(view), board) = (&self.view, cx.weak_entity()) else {
            return;
        };
        let names = |presets: &[Preset<_, _>]| {
            presets
                .iter()
                .map(|p| (p.id.clone(), SharedString::from(p.name.clone())))
                .collect::<Vec<_>>()
        };
        let (built_in, own) = (names(&view.builtin_presets), names(&view.layout.presets));
        let most = usize::from(view.catalogue.surface.max_user_presets);
        let mut entries = Vec::new();
        if !(built_in.is_empty() && own.is_empty()) {
            entries.push(Entry::caption(t("board-presets")));
        }
        for (id, name) in built_in.iter().chain(&own).cloned() {
            let apply = move |b: &mut Self, _: &mut Window, cx: &mut Context<Self>| b.edit(Edit::ApplyPreset { id: id.clone() }, cx);
            entries.push(entry(&board, name, apply));
        }
        if most > 0 {
            entries.push(Entry::line());
            entries.push(entry(&board, t("board-save"), Self::save_preset).off(own.len() >= most));
        }
        if !own.is_empty() {
            let delete = own.into_iter().map(|(id, name)| {
                let label = name.clone();
                entry(&board, label, move |b, window, cx| b.delete_preset(id.clone(), &name, window, cx))
            });
            entries.push(Entry::submenu(t("board-delete"), delete));
        }
        entries.push(Entry::line());
        entries.push(entry(&board, t("board-reset"), |b, _, cx| b.edit(Edit::ResetToDefaults, cx)));
        self.open(entries, at, window, cx);
    }

    fn save_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let named = form(
            window.window_handle(),
            t("board-save-title"),
            t("board-save-do"),
            cx,
            |window, cx| {
                let field = cx.new(|cx| InputState::new(window, cx).placeholder(t("board-save-name")));
                field.update(cx, |field, cx| field.focus(window, cx));
                cx.new(|_| Name(field))
            },
        );
        self.once(named, cx, |board, name, cx| {
            let name = name.read(cx).0.read(cx).value().to_string();
            board.edit(Edit::SavePreset { name }, cx);
        });
    }

    fn delete_preset(&mut self, id: PresetId, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let question = Question {
            title: with(&t("board-delete-title"), name),
            message: t("board-delete-message"),
            choices: vec![Choice::new("delete", t("board-delete-do")).destroys()],
        };
        let sure = ask(window.window_handle(), question, cx);
        self.once(sure, cx, move |board, _, cx| board.edit(Edit::DeletePreset { id }, cx));
    }

    /// Goes on when the person has answered with yes.
    fn once<A: 'static>(
        &mut self,
        asked: gpui::Task<Result<Option<A>, crate::dialogs::NotAsked>>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, A, &mut Context<Self>) + 'static,
    ) {
        cx.spawn(async move |board, cx| {
            let answer = asked.await;
            let told = board.update(cx, |board, cx| {
                match answer {
                    Ok(Some(yes)) => then(board, yes, cx),
                    Ok(None) => {}
                    Err(e) => board.say(e.to_string().into(), true),
                }
                cx.notify();
            });
            if told.is_err() {
                log::debug!("the board went before its question was answered");
            }
        })
        .detach();
    }
}

struct Name(Entity<InputState>);

impl Render for Name {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        div().child(Styled::h(Input::new(&self.0), t.density.control_height).bg(t.colors.surface_1))
    }
}
