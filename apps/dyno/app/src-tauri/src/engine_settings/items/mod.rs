//! The two lists that the person arranges in the settings: the icons in the menu bar and the widgets in the popup. The agent keeps both,
//! and each change goes to it at once.

mod menu_bar;
mod model;
mod popup;

use crate::commands::Commands;
use crate::data::{self, all, Asked, Counts, From, How, Question};
use crate::dto::{CommandError, ErrorCode};
use crate::pages::parts::{badge, column, note, row, said, Tone};
use crate::pages::trouble::said as why;
use dyno_core::protocol::{Reply, Request};
use dyno_core::widgets::DynoSurface;
use futures::channel::oneshot;
use gpui::button::{Button, IconButton, Kind};
use gpui::component::input::{InputEvent, InputState};
use gpui::component::IconName;
use gpui::field::{self, Choice, Chosen};
use gpui::number::Region;
use gpui::press;
use gpui::text::t;
use gpui::theme::Theme;
use gpui::{
    div, px, App, AppContext, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    SharedString, Styled, Subscription, Task, Window,
};
use menu_bar::MenuBar;
use model::{Change, Face, Field, Room, Shelf, Step, View};
use paddock_desktop::dialogs::{self, Choice as Answer, Question as Asks};
use paddock_desktop::settings::{self, Part};
use paddock_widgets::{Edit, KindSize, Placement, PlacementId, Widget};
use popup::Popup;
use std::collections::{HashMap, VecDeque};
use std::marker::PhantomData;

/// So often a change is made on the arrangement of that moment, when somebody else changed it in between.
const TRIES: usize = 2;
/// The field for the width, which each list has whose widgets can be of different widths.
const WIDTH: &str = "width";

/// A line above the list that the person should know.
#[derive(Clone)]
struct Hint {
    id: &'static str,
    tone: Tone,
    words: String,
}

impl Hint {
    fn new(id: &'static str, tone: Tone, words: String) -> Self {
        Self { id, tone, words }
    }
}

/// What a list shows beside what every list has.
trait Look: Shelf {
    const ABOUT: &'static str;
    /// The words that the search of the settings finds it by.
    const SEARCH: &'static str;

    fn new(cx: &mut Context<Editor<Self>>) -> Self;

    fn fields(&self, widget: &Self::Widget, cx: &App) -> Vec<Field>;

    /// The title and the line below it, where they aren't those of the kind.
    fn named(&self, _: &Self::Widget) -> Option<(String, String)> {
        None
    }

    /// What tells it from another one of its kind, behind the title of the kind.
    fn which(&self, _: &Self::Widget) -> Option<String> {
        None
    }

    /// The button for one more of a kind that is there already.
    fn again(_: Self::Kind) -> &'static str {
        "Add another"
    }

    /// What the person gets from it, below the list.
    fn preview(&self, _: &View<Self>, _: &App) -> Option<Div> {
        None
    }

    /// `was_added`: the last change brought a new one.
    fn hints(&self, view: &View<Self>, was_added: bool, cx: &App) -> Vec<Hint>;
}

struct Arrangement<S>(PhantomData<S>);

impl<S> Clone for Arrangement<S> {
    fn clone(&self) -> Self {
        Self(PhantomData)
    }
}

impl<S> PartialEq for Arrangement<S> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<S: Shelf> Question for Arrangement<S> {
    type Answer = View<S>;
    const COUNTS: Counts = Counts::Told;

    fn how(&self) -> How<View<S>> {
        How::Ask(Request::WidgetLayout { surface: S::SURFACE }, view::<S>)
    }

    fn words(&self, _: &Region) -> String {
        "the list".into()
    }

    fn from(_: &View<S>) -> From {
        From::Asked
    }

    fn revision(view: &View<S>) -> Option<u64> {
        Some(view.revision)
    }
}

fn view<S: Shelf>(reply: Reply) -> Option<View<S>> {
    match reply {
        Reply::WidgetLayout(all) => S::view(*all),
        _ => None,
    }
}

/// Makes one change on the arrangement that the agent has at that moment, and once more when somebody else was faster. The answer is what the
/// agent has afterwards.
fn change_with<S: Shelf>(
    commands: &Commands,
    edit: impl Fn(&View<S>) -> Result<Option<Edit<S::Widget>>, String>,
) -> Result<(View<S>, Step), CommandError> {
    let read = |reply| view::<S>(reply).ok_or_else(|| CommandError::internal("The agent gave another list. Restart Dyno."));
    let mut tries = 0;
    loop {
        // per-item: again only when somebody else changed it in between, and twice at most
        let now = read(commands.layout(S::SURFACE)?)?;
        let Some(edit) = edit(&now).map_err(CommandError::bad)? else {
            let (before, after) = (now.revision, now.revision);
            return Ok((now, Step { before, after }));
        };
        tries += 1;
        match commands.edit_layout(S::edit(edit), Some(now.revision)) {
            Err(e) if e.code == ErrorCode::Stale && tries < TRIES => {}
            done => {
                let after = read(done?)?;
                let step = Step {
                    before: now.revision,
                    after: after.revision,
                };
                return Ok((after, step));
            }
        }
    }
}

/// A field of a row, as long as its widget has it.
enum Control {
    Choice(Entity<Choice>, Vec<field::Entry>, Subscription),
    Text(Typed),
}

/// A field that is typed into.
struct Typed {
    state: Entity<InputState>,
    /// What the agent has.
    holds: String,
    /// What is on its way to the agent.
    sent: Option<String>,
    wrong: Option<SharedString>,
    /// Somebody else changed it while the person typed. Only Enter saves over it, because then they have read it.
    is_another: bool,
    _hears: Subscription,
}

impl Typed {
    fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    /// Takes over what the agent has. What the person is typing stays, and they read that it is another one now.
    fn follows(&mut self, now: String, window: &mut Window, cx: &mut App) {
        let text = self.text(cx);
        if text == now {
            (self.wrong, self.is_another) = (None, false);
        } else if self.holds != now {
            if text == self.holds {
                self.state.update(cx, |state, cx| state.set_value(now.clone(), window, cx));
            } else if self.sent.as_ref() != Some(&now) {
                let words = t("settings-changed-meanwhile").replace("{value}", &model::in_words(&now));
                (self.wrong, self.is_another) = (Some(words.into()), true);
            }
        }
        self.holds = now;
    }
}

type Name = (PlacementId, &'static str);

struct Editor<S: Look> {
    look: S,
    asked: Entity<Asked<Arrangement<S>>>,
    controls: HashMap<Name, Control>,
    /// One goes after the other, each on the arrangement that the one before left.
    waits: VecDeque<Change<S::Widget>>,
    works: Option<Task<()>>,
    /// Whoever waits until all are done.
    until_done: Vec<oneshot::Sender<()>>,
    trouble: Option<SharedString>,
    was_added: bool,
    /// It was changed while it was being read, so that answer may be an old one.
    reads_again: bool,
    _hears: [Subscription; 2],
}

pub(super) fn start(cx: &mut App) {
    menu_bar::start(cx);
    add::<MenuBar>(cx);
    add::<Popup>(cx);
}

fn add<S: Look>(cx: &mut App) {
    settings::add_part(S::SECTION, S::SEARCH, cx, |window, cx| cx.new(|cx| Editor::<S>::new(window, cx)));
}

impl<S: Look> Editor<S> {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let asked = cx.new(Asked::new);
        asked.update(cx, |asked, cx| asked.ask(Arrangement(PhantomData), cx));
        let link = data::link(cx).clone();
        let hears = [
            cx.observe_in(&asked, window, |editor, _, window, cx| {
                editor.reads_once_more(cx);
                editor.looks_again(window, cx);
            }),
            cx.subscribe(&link, |editor, _, surface: &DynoSurface, cx| {
                if *surface == S::SURFACE {
                    editor.reads_again = true;
                    editor.reads_once_more(cx);
                }
            }),
        ];
        let mut editor = Self {
            look: S::new(cx),
            asked,
            controls: HashMap::new(),
            waits: VecDeque::new(),
            works: None,
            until_done: Vec::new(),
            trouble: None,
            was_added: false,
            reads_again: false,
            _hears: hears,
        };
        editor.looks_again(window, cx);
        editor
    }

    fn reads_once_more(&mut self, cx: &mut Context<Self>) {
        if self.reads_again && !self.asked.read(cx).is_asking() {
            self.reads_again = false;
            self.asked.update(cx, Asked::again_quietly);
        }
    }

    /// The arrangement as the window shows it.
    fn seen(&self, cx: &App) -> Option<View<S>> {
        all(self.asked.read(cx)).reading(Clone::clone, cx).last().cloned()
    }

    fn does(&mut self, change: Change<S::Widget>, cx: &mut Context<Self>) {
        (self.trouble, self.was_added) = (None, false);
        self.waits.push_back(change);
        if self.works.is_none() {
            self.next(cx);
        }
        cx.notify();
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        let Some(change) = self.waits.pop_front() else {
            self.works = None;
            for waits in self.until_done.drain(..) {
                // conformance: dropped-error — nobody waits any more
                let _ = waits.send(());
            }
            return cx.notify();
        };
        let work = change.clone();
        let done = data::command(cx, move |commands| change_with::<S>(commands, |now| model::edit::<S>(&work, now)));
        self.works = Some(cx.spawn(async move |editor, cx| {
            let done = done.await;
            gpui::if_there(editor.update(cx, |editor, cx| editor.ended(&change, done, cx)));
        }));
    }

    fn ended(&mut self, change: &Change<S::Widget>, done: data::Outcome<(View<S>, Step)>, cx: &mut Context<Self>) {
        if let Change::Type { id, field, value, .. } = change {
            if let Some(Control::Text(typed)) = self.controls.get_mut(&(id.clone(), *field)) {
                typed.sent.take_if(|sent| sent == value);
                if done.problem().is_none() {
                    typed.holds.clone_from(value);
                }
            }
        }
        if let Some(e) = done.problem() {
            self.trouble = Some(match e.code {
                ErrorCode::BadRequest => e.message.clone().into(),
                _ => why(e).into(),
            });
            // It may be done, and only the answer is missing.
            self.reads_again = true;
            self.reads_once_more(cx);
        } else {
            self.was_added = matches!(change, Change::Edit(Edit::Add { .. }));
            let (done, step) = done.apart();
            if let Some(step) = step {
                self.waits.iter_mut().for_each(|change| change.follows_own(step));
            }
            let taken = self.asked.update(cx, |asked, cx| {
                cx.notify();
                asked.takes_whole(done)
            });
            self.reads_again |= taken.is_none();
            self.reads_once_more(cx);
        }
        self.next(cx);
    }

    /// The fields take over what the agent has. What the person is typing stays.
    fn looks_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.seen(cx) else { return };
        let mut old = std::mem::take(&mut self.controls);
        for placement in &view.layout.placements {
            for field in self.fields(&view, placement, cx) {
                let name = (placement.id.clone(), field.id);
                let control = match (field.face, old.remove(&name)) {
                    (Face::Fixed(_), _) => continue,
                    (Face::Choice { entries, now }, Some(Control::Choice(state, had, hears))) if had == entries => {
                        state.update(cx, |state, cx| state.set(&now, cx));
                        Control::Choice(state, had, hears)
                    }
                    (Face::Choice { entries, now }, _) => self.choice(&name, entries, &now, cx),
                    (Face::Text(now), Some(Control::Text(mut typed))) => {
                        typed.follows(now, window, cx);
                        Control::Text(typed)
                    }
                    (Face::Text(now), _) => self.text(&name, now, window, cx),
                };
                self.controls.insert(name, control);
            }
        }
        cx.notify();
    }

    fn choice(&self, name: &Name, entries: Vec<field::Entry>, now: &str, cx: &mut Context<Self>) -> Control {
        let state = cx.new(|cx| Choice::new(entries.clone(), now, cx));
        let (id, field) = name.clone();
        let hears = cx.subscribe(&state, move |editor, _, Chosen(value): &Chosen, cx| {
            let id = id.clone();
            let change = match (field, value.parse()) {
                (WIDTH, Ok(span)) => Change::Edit(Edit::Resize { id, span }),
                _ => Change::Set(id, field, value.clone()),
            };
            editor.does(change, cx);
        });
        Control::Choice(state, entries, hears)
    }

    fn text(&self, name: &Name, holds: String, window: &mut Window, cx: &mut Context<Self>) -> Control {
        let state = cx.new(|cx| InputState::new(window, cx).default_value(holds.clone()));
        let name = name.clone();
        let hears = cx.subscribe_in(&state, window, move |editor, _, e: &InputEvent, window, cx| match e {
            InputEvent::PressEnter { .. } => {
                if let Some(Control::Text(typed)) = editor.controls.get_mut(&name) {
                    typed.is_another = false;
                }
                editor.stores(&name, window, cx);
            }
            // The press on something else took the keyboard. A reason must not move that away before the release.
            InputEvent::Blur => {
                let name = name.clone();
                press::after(editor, window, cx, move |editor, window, cx| editor.stores(&name, window, cx));
            }
            _ => {}
        });
        Control::Text(Typed {
            state,
            holds,
            sent: None,
            wrong: None,
            is_another: false,
            _hears: hears,
        })
    }

    /// Saves what was typed, when it may be so. Else the field keeps it and says why.
    fn stores(&mut self, name: &Name, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.seen(cx);
        let widget = view.and_then(|v| v.layout.placements.into_iter().find(|p| p.id == name.0));
        let Some((Control::Text(typed), placement)) = self.controls.get_mut(name).zip(widget) else {
            return;
        };
        // The agent keeps it without the spaces at its ends.
        let (text, was) = (typed.text(cx).trim().to_owned(), typed.text(cx));
        if text != was {
            typed.state.update(cx, |state, cx| state.set_value(text.clone(), window, cx));
        }
        if typed.is_another && text != typed.holds {
            return;
        }
        let set = S::set(&placement.widget, name.1, &text);
        (typed.wrong, typed.is_another) = (set.as_ref().err().map(|why| why.clone().into()), false);
        let seen = typed.sent.as_ref().unwrap_or(&typed.holds).clone();
        if text != seen && set.is_ok() {
            typed.sent = Some(text.clone());
            let (id, field) = name.clone();
            let change = Change::Type {
                id,
                field,
                seen,
                value: text,
            };
            self.does(change, cx);
        }
        cx.notify();
    }

    /// The fields whose text the agent doesn't have.
    fn unsaved(&self, cx: &App) -> Vec<Name> {
        let is_typed = |control: &Control| matches!(control, Control::Text(typed) if typed.text(cx) != typed.holds);
        let typed = self.controls.iter().filter(|(_, c)| is_typed(c));
        typed.map(|(name, _)| name.clone()).collect()
    }

    fn fields(&self, view: &View<S>, placement: &Placement<S::Widget>, cx: &App) -> Vec<Field> {
        let kind = view.catalogue.kinds.iter().find(|k| k.kind == placement.widget.kind());
        let spans = match kind.map(|k| &k.size) {
            Some(KindSize::Spans { spans }) if spans.len() > 1 => spans.as_slice(),
            _ => &[],
        };
        let columns = view.catalogue.surface.columns;
        let label = |span: u8| match span {
            span if span == columns => "Full width".to_owned(),
            1 if columns == 2 => "Half width".into(),
            span => format!("{span} of {columns}"),
        };
        let entries: Vec<_> = spans.iter().map(|s| model::entry(s.to_string(), label(*s))).collect();
        let width = (!entries.is_empty()).then(|| Field {
            id: WIDTH,
            label: "Width",
            face: Face::Choice {
                entries,
                now: placement.place.span.to_string(),
            },
        });
        self.look.fields(&placement.widget, cx).into_iter().chain(width).collect()
    }

    /// The keys for the row that has the keyboard: the same as in lists of other programs.
    fn key(&mut self, id: &PlacementId, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let held = e.keystroke.modifiers;
        if !held.alt || held.control || held.platform || held.shift {
            return;
        }
        let by = match e.keystroke.key.as_str() {
            "up" => -1,
            "down" => 1,
            "home" => i32::MIN,
            "end" => i32::MAX,
            _ => return,
        };
        cx.stop_propagation();
        self.does(Change::Move(id.clone(), by), cx);
    }

    fn row(&self, view: &View<S>, at: usize, is_on: bool, cx: &Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let placement = &view.layout.placements[at];
        let count = view.layout.placements.len();
        let kind = view.catalogue.kinds.iter().find(|k| k.kind == placement.widget.kind());
        let named = self.look.named(&placement.widget);
        let (title, about) = named
            .or_else(|| {
                let kind = kind?;
                let title = match self.look.which(&placement.widget) {
                    Some(which) => format!("{}: {which}", kind.title),
                    None => kind.title.clone(),
                };
                Some((title, kind.summary.clone()))
            })
            .unwrap_or_default();
        let id = placement.id.clone();
        let button = |does: &str, icon, name: &str, off: bool, change: Change<S::Widget>| {
            IconButton::new(SharedString::from(format!("{does}-{id}")), icon, format!("{name}: {title}"))
                .off(off || !is_on)
                .on_click(cx.listener(move |editor, _, _, cx| editor.does(change.clone(), cx)))
        };
        let least = usize::from(view.catalogue.surface.min_placements);
        let remove = Change::Edit(Edit::Remove { id: id.clone() });
        let buttons = row(t.space.s1)
            .flex_none()
            .child(button("up", IconName::ArrowUp, "Move up", at == 0, Change::Move(id.clone(), -1)))
            .child(button(
                "down",
                IconName::ArrowDown,
                "Move down",
                at + 1 == count,
                Change::Move(id.clone(), 1),
            ))
            .child(button("remove", IconName::Close, "Remove", count <= least, remove));
        let words = column(t.space.s0)
            .flex_1()
            .min_w(px(0.0))
            .child(said(t.text.body, title.clone()).font_weight(FontWeight::MEDIUM))
            .child(said(t.text.label, about).text_color(t.colors.text_muted));
        let fields = self.fields(view, placement, cx);
        let fields: Vec<_> = fields
            .into_iter()
            .map(|field| self.field(&placement.id, field, is_on, cx))
            .collect();
        let (name, key) = (format!("item-{id}"), id.clone());
        column(t.space.s3)
            .id(SharedString::from(name.clone()))
            .debug_selector(move || name)
            .on_key_down(cx.listener(move |editor, e: &KeyDownEvent, _, cx| {
                if is_on {
                    editor.key(&key, e, cx);
                }
            }))
            .p(t.space.s3)
            .rounded(t.radius.card)
            .border_1()
            .border_color(t.colors.hairline)
            .bg(t.colors.surface_1)
            .child(row(t.space.s2).child(words).child(buttons))
            .children((!fields.is_empty()).then(|| div().flex().flex_wrap().items_start().gap(t.space.s3).children(fields)))
    }

    fn field(&self, id: &PlacementId, field: Field, is_on: bool, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let name = SharedString::from(format!("{}-{id}", field.id));
        let wide = matches!(field.face, Face::Choice { .. });
        let place = div().flex_1().min_w(px(if wide { 180.0 } else { 90.0 }));
        let words = |words: SharedString| {
            column(t.space.s0)
                .child(said(t.text.label, field.label).text_color(t.colors.text_muted))
                .child(said(t.text.body, words))
        };
        let control = self.controls.get(&(id.clone(), field.id));
        match (&field.face, control) {
            (Face::Choice { .. }, Some(Control::Choice(state, ..))) if is_on => {
                place.child(field::Field::choice(name, field.label, state, cx).on(t.colors.surface_1))
            }
            (Face::Text(_), Some(Control::Text(typed))) if is_on => place.child(
                field::Field::text(name, field.label, &typed.state, cx)
                    .on(t.colors.surface_1)
                    .wrong(typed.wrong.clone()),
            ),
            (Face::Choice { entries, now }, _) => {
                let label = entries.iter().find(|e| e.value == *now).map(|e| e.label.clone());
                place.child(words(label.unwrap_or_default()))
            }
            (Face::Text(now) | Face::Fixed(now), _) => place.child(words(now.clone().into())),
        }
    }

    /// The kinds that can be added.
    fn more(&self, view: &View<S>, is_on: bool, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let surface = &view.catalogue.surface;
        let all = &view.layout.placements;
        let is_full = all.len() >= usize::from(surface.max_placements);
        let full = is_full.then(|| {
            let words = format!(
                "The {} holds {} at most. Remove one to add another.",
                surface.noun, surface.max_placements
            );
            note("items-full", Tone::Info, words, cx)
        });
        let kinds = view.catalogue.kinds.iter().map(|kind| {
            let room = model::room(kind, all);
            let words = column(t.space.s0)
                .flex_1()
                .min_w(px(0.0))
                .child(said(t.text.body, kind.title.clone()))
                .child(said(t.text.label, kind.summary.clone()).text_color(t.colors.text_muted));
            let (kind, name) = (kind.kind, model::name(kind.kind));
            let label = match room {
                Room::First => "Add",
                Room::Another => S::again(kind),
                Room::Enough => return row(t.space.s3).child(words).child(badge("Added", Tone::Good, cx)),
            };
            let adds = cx.listener(move |editor, _, _, cx| {
                if let Some(widget) = S::new_one(kind) {
                    editor.does(
                        Change::Edit(Edit::Add {
                            widget,
                            span: None,
                            at: None,
                        }),
                        cx,
                    );
                }
            });
            let button = Button::new(SharedString::from(format!("add-{name}")), Kind::Ordinary, label);
            row(t.space.s3).child(words).child(button.off(is_full || !is_on).on_click(adds))
        });
        column(t.space.s3)
            .child(said(t.text.subtitle, "Add").font_weight(FontWeight::SEMIBOLD))
            .children(full)
            .children(kinds)
    }

    /// `lines`: what is said above the list.
    fn known(&self, view: &View<S>, lines: &[Hint], cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let is_on = data::standing(cx).away().is_none() && view.editable;
        let all = &view.layout.placements;
        let count = format!("{} of {}", all.len(), view.catalogue.surface.max_placements);
        let does = |id: &'static str, label: &'static str, off: bool, change: Change<S::Widget>| {
            Button::new(id, Kind::Quiet, label)
                .off(off || !is_on)
                .on_click(cx.listener(move |editor, _, _, cx| editor.does(change.clone(), cx)))
        };
        let undo = Change::Undo { seen: view.revision };
        let top = row(t.space.s2)
            .child(said(t.text.label, count).flex_1().text_color(t.colors.text_muted))
            .child(does("undo-items", "Undo", !view.can_undo || self.works.is_some(), undo))
            .child(does("reset-items", "Back to default", false, Change::Edit(Edit::ResetToDefaults)));
        let lines = lines.iter().map(|h| note(h.id, h.tone, h.words.clone(), cx));
        let empty = all
            .is_empty()
            .then(|| said(t.text.body, "Nothing is shown here. Add something below."));
        column(t.space.s3)
            .child(said(t.text.body, S::ABOUT).text_color(t.colors.text_muted))
            .children(lines)
            .child(top)
            .children(empty)
            .children((0..all.len()).map(|at| self.row(view, at, is_on, cx)))
            .children(self.look.preview(view, cx))
            .child(self.more(view, is_on, cx).pt(t.space.s3))
    }
}

impl<S: Look> Part for Editor<S> {
    /// What was typed is saved before the window closes. When that doesn't work the person is asked.
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Task<bool>> {
        self.take_over(window, cx);
        if self.works.is_none() && self.unsaved(cx).is_empty() {
            return None;
        }
        let (ended, ends) = oneshot::channel();
        if self.works.is_some() {
            self.until_done.push(ended);
        }
        Some(cx.spawn_in(window, async move |editor, cx| {
            // conformance: dropped-error — nothing was on its way
            let _ = ends.await;
            let asked = editor.update_in(cx, |editor, window, cx| {
                (!editor.unsaved(cx).is_empty()).then(|| {
                    let question = Asks {
                        title: "Close without saving?".into(),
                        message: "Some of what you typed in the list could not be saved. The reason stands beside it.".into(),
                        choices: vec![Answer::new("discard-items", "Close without saving").destroys()],
                    };
                    dialogs::ask(window.window_handle(), question, cx)
                })
            });
            match asked {
                // conformance: dropped-error — without an answer nobody agreed
                Ok(Some(answer)) => matches!(answer.await, Ok(Some(_))),
                Ok(None) => true,
                // conformance: dropped-error — the window is closed
                Err(_) => true,
            }
        }))
    }

    fn take_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for name in self.unsaved(cx) {
            self.stores(&name, window, cx);
        }
    }
}

impl<S: Look> Render for Editor<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut lines = Vec::new();
        if let Some(view) = self.seen(cx) {
            lines = self.look.hints(&view, self.was_added, cx);
            let notes = view.notes.into_iter();
            lines.extend(notes.map(|n| Hint::new("items-note", Tone::Info, n.message)));
        }
        let trouble = self.trouble.clone();
        lines.extend(trouble.map(|words| Hint::new("items-trouble", Tone::Danger, words.to_string())));
        let lines = press::steady("items-lines", lines, window, cx);
        all(self.asked.read(cx)).draw("items", |view| self.known(view, &lines, cx), cx)
    }
}

#[cfg(test)]
mod tests;
