//! The board's menus: for one widget, to add one, and for the whole board.

use super::words::{MOVES, Move, with};
use super::{Board, OpenMenu, Options, Tiles};
use crate::dialogs::{Choice, Question, ask, form};
use gpui::component::input::{Input, InputState};
use gpui::component::menu::{PopupMenu, PopupMenuItem};
use gpui::text::t;
use gpui::theme::Theme;
use gpui::{
    AppContext, ClickEvent, Context, DismissEvent, Entity, Focusable, IntoElement, ParentElement, Pixels, Point, Render, SharedString,
    Styled, WeakEntity, Window, anchored, deferred, div,
};
use paddock_widgets::{Dir, Edit, PlacementId, Preset, PresetId, Widget};

/// An open menu, over everything else.
pub(super) fn over(open: &OpenMenu, theme: &Theme) -> impl IntoElement + use<> {
    let menu = anchored()
        .position(open.at)
        .snap_to_window_with_margin(theme.space.s2)
        .child(open.menu.clone());
    deferred(menu).with_priority(1)
}

/// An entry that does something with the board.
fn entry<T: Tiles>(
    board: &WeakEntity<Board<T>>,
    label: impl Into<SharedString>,
    does: impl Fn(&mut Board<T>, &mut Window, &mut Context<Board<T>>) + 'static,
) -> PopupMenuItem {
    let board = board.clone();
    PopupMenuItem::new(label).on_click(move |_: &ClickEvent, window, cx| {
        if let Some(board) = board.upgrade() {
            board.update(cx, |board, cx| does(board, window, cx));
        }
    })
}

impl<T: Tiles> Board<T> {
    fn open(&mut self, menu: Entity<PopupMenu>, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // It gives the focus back itself when it closes.
        menu.focus_handle(cx).focus(window, cx);
        let closed = cx.subscribe_in(&menu, window, move |board, _, _: &DismissEvent, _, cx| {
            board.menu = None;
            cx.notify();
        });
        self.menu = Some(OpenMenu { menu, at, _closed: closed });
        cx.notify();
    }

    pub(super) fn open_widget_menu(&mut self, id: &PlacementId, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self.widget(id).map(Widget::kind) else { return };
        let (board, title, options) = (cx.weak_entity(), self.title(id), self.tiles.has_options(kind));
        let works = MOVES.map(|does| self.works(does, id));
        let id = id.clone();
        let menu = PopupMenu::build(window, cx, move |mut menu, _, _| {
            for (does, works) in MOVES.into_iter().zip(works) {
                let id = id.clone();
                menu = menu.item(entry(&board, does.label(), move |b, _, cx| b.go(does, id.clone(), cx)).disabled(!works));
                if matches!(does, Move::Nudge(Dir::Down) | Move::Last | Move::Grow(Dir::Up)) {
                    menu = menu.separator();
                }
            }
            if options {
                let id = id.clone();
                menu = menu.item(entry(&board, with(&t("board-options"), &title), move |_, _, cx| {
                    cx.emit(Options(id.clone()))
                }));
            }
            menu.item(entry(&board, with(&t("board-remove"), &title), move |b, _, cx| {
                b.edit(Edit::Remove { id: id.clone() }, cx);
            }))
        });
        self.open(menu, at, window, cx);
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
            (k.kind, label, !there && !full)
        });
        let kinds: Vec<_> = kinds.collect();
        let menu = PopupMenu::build(window, cx, move |menu, _, _| {
            let menu = if full { menu.label(t("board-full")) } else { menu };
            kinds.into_iter().fold(menu.scrollable(true), |menu, (kind, label, can)| {
                let add = move |b: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    if !b.editing {
                        b.set_editing(true, window, cx);
                    }
                    let widget = b.tiles.fresh(kind);
                    b.edit(
                        Edit::Add {
                            widget,
                            span: None,
                            at: None,
                        },
                        cx,
                    );
                };
                menu.item(entry(&board, label, add).disabled(!can))
            })
        });
        self.open(menu, at, window, cx);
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
        let menu = PopupMenu::build(window, cx, move |mut menu, window, cx| {
            if !(built_in.is_empty() && own.is_empty()) {
                menu = menu.label(t("board-presets"));
            }
            for (id, name) in built_in.iter().chain(&own).cloned() {
                menu = menu.item(entry(&board, name, move |b, _, cx| {
                    b.edit(Edit::ApplyPreset { id: id.clone() }, cx)
                }));
            }
            if most > 0 {
                let save = entry(&board, t("board-save"), Self::save_preset).disabled(own.len() >= most);
                menu = menu.separator().item(save);
            }
            if !own.is_empty() {
                let board = board.clone();
                menu = menu.submenu(t("board-delete"), window, cx, move |menu, _, _| {
                    own.iter().cloned().fold(menu, |menu, (id, name)| {
                        let label = name.clone();
                        menu.item(entry(&board, label, move |b, window, cx| {
                            b.delete_preset(id.clone(), &name, window, cx)
                        }))
                    })
                });
            }
            menu.separator()
                .item(entry(&board, t("board-reset"), |b, _, cx| b.edit(Edit::ResetToDefaults, cx)))
        });
        self.open(menu, at, window, cx);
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
