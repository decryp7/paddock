//! The dialog that adds a list: typed, from a file, or from an address on the internet.

use super::edit::{entries, waits, Sending, Sends};
use super::{edited, Status};
use crate::data::changing;
use crate::data::{self, Asked};
use crate::dialogs::{self, buttons, close, failed};
use crate::pages::parts::{column, note, row, said, Tone};
use dyno_core::intel_lists::{good_name, IntelEdit, NewSource};
use dyno_core::intel_sub::validate_url;
use dyno_core::protocol::Request;
use gpui::button::{Button, Kind};
use gpui::component::input::{InputState, TextareaState};
use gpui::field::{self, Choice, Chosen, Entry, Field};
use gpui::theme::Theme;
use gpui::{
    px, AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Styled, Subscription, Window,
};
use paddock_desktop::dialogs::{Confirm, OwnButtons};
use paddock_desktop::save::ask_file;

const TYPED: &str = "typed";
const FILE: &str = "file";
const ADDRESS: &str = "address";

/// Where the entries come from.
const KINDS: [(&str, &str); 3] = [
    (TYPED, "I type the entries"),
    (FILE, "A text file"),
    (ADDRESS, "An address on the internet"),
];

/// How often a list is fetched: hours, or empty for never by itself.
const OFTEN: [(&str, &str); 5] = [
    ("24", "Every day"),
    ("6", "Every 6 hours"),
    ("1", "Every hour (the shortest)"),
    ("168", "Every week"),
    ("", "Only when I ask"),
];

/// The kinds of file that a list can be.
const ENDINGS: &[&str] = &["txt", "csv", "list", "netset", "ipset"];

/// `taken` are the names of the lists that are there; `terms` is what the person has to know before an address is fetched.
pub(super) fn open(taken: Vec<String>, terms: String, read: Entity<Asked<Status>>, window: &mut Window, cx: &mut App) {
    dialogs::open("Add a list".into(), window, cx, move |window, cx| {
        let [name, address] = [(); 2].map(|()| cx.new(|cx| InputState::new(window, cx)));
        name.update(cx, |name, cx| name.focus(window, cx));
        let text = field::lines("", window, cx);
        let mut choice = |of: &[(&str, &'static str)]| {
            let entry = |(value, label): &(&str, &'static str)| Entry {
                value: (*value).into(),
                label: (*label).into(),
            };
            cx.new(|cx| Choice::new(of.iter().map(entry).collect(), of[0].0, cx))
        };
        let (kind, often) = (choice(&KINDS), choice(&OFTEN));
        cx.new(|cx| Add {
            _hears: [
                cx.observe(&name, |_, _, cx| cx.notify()),
                cx.observe(&address, |_, _, cx| cx.notify()),
                cx.subscribe(&kind, |view: &mut Add, _, chosen: &Chosen, cx| {
                    view.from.clone_from(&chosen.0);
                    view.sending.why = None;
                    cx.notify();
                }),
                cx.subscribe(&often, |view: &mut Add, _, chosen: &Chosen, _| {
                    // conformance: dropped-error — the entry without a number is "Only when I ask"
                    view.every_hours = chosen.0.parse().ok();
                }),
            ],
            taken,
            terms,
            read,
            name,
            address,
            text,
            kind,
            often,
            from: TYPED.into(),
            every_hours: Some(24),
            file: None,
            sending: Sending::default(),
        })
    });
}

struct Add {
    taken: Vec<String>,
    terms: String,
    read: Entity<Asked<Status>>,
    name: Entity<InputState>,
    address: Entity<InputState>,
    text: Entity<TextareaState>,
    kind: Entity<Choice>,
    often: Entity<Choice>,
    /// The chosen one of [`KINDS`].
    from: String,
    every_hours: Option<u32>,
    /// The whole path of the chosen file.
    file: Option<String>,
    sending: Sending,
    _hears: [Subscription; 4],
}

impl Sends for Add {
    fn sending(&mut self) -> &mut Sending {
        &mut self.sending
    }
}

/// What is typed in the field, or `None` when nothing is.
fn typed(field: &Entity<InputState>, cx: &App) -> Option<String> {
    Some(field.read(cx).value().to_string()).filter(|typed| !typed.trim().is_empty())
}

impl Add {
    /// `None`: nothing is typed yet.
    fn name(&self, cx: &App) -> Option<Result<String, String>> {
        let name = typed(&self.name, cx)?;
        Some(good_name(&name, self.taken.iter().map(String::as_str)).map_err(|e| e.to_string()))
    }

    /// The same for the address. It is checked here before the agent hears of it, and there once more.
    fn address(&self, cx: &App) -> Option<Result<String, String>> {
        Some(validate_url(&typed(&self.address, cx)?).map_err(|e| e.to_string()))
    }

    /// The request, when everything for it is there.
    fn wanted(&self, cx: &App) -> Option<Request> {
        // conformance: dropped-error — what is wrong stands at the field
        let name = self.name(cx)?.ok()?;
        let source = match self.from.as_str() {
            FILE => {
                let path = self.file.clone()?;
                return Some(Request::ImportList { name, path });
            }
            ADDRESS => NewSource::Url {
                // conformance: dropped-error — as above
                url: self.address(cx)?.ok()?,
                every_hours: self.every_hours,
            },
            _ => NewSource::Manual {
                text: self.text.read(cx).value().to_string(),
            },
        };
        let edit = IntelEdit::AddList { name, source };
        Some(Request::IntelEdit { edit })
    }

    /// A new address is fetched by the agent itself, so nothing begins that here.
    fn add(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.sending.is_busy() {
            return;
        }
        if let Some(request) = self.wanted(cx) {
            let sent = data::act(request, edited, cx);
            // No row waits for it: the list is new.
            let sent = changing::sends(&self.read, Vec::new(), sent, cx);
            waits(self, sent, |_, _, window, _| window.remove_window(), window, cx);
        }
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let chosen = ask_file("Choose", ENDINGS, cx);
        cx.spawn(async move |view, cx| {
            let chosen = chosen.await;
            // A dialog that was closed needs no file.
            gpui::if_there(view.update(cx, |view, cx| {
                match chosen.map(|path| path.map(|path| path.to_str().map(str::to_owned))) {
                    Ok(None) => return,
                    Ok(Some(Some(path))) => {
                        view.file = Some(path);
                        view.sending.why = None;
                    }
                    Ok(Some(None)) => {
                        let why = "Dyno can't read the name of this file. Rename the file, and choose it again.";
                        view.sending.why = Some(why.into());
                    }
                    Err(why) => view.sending.why = Some(why.to_string()),
                }
                cx.notify();
            }));
        })
        .detach();
    }

    fn source(&self, cx: &Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        match self.from.as_str() {
            FILE => {
                let chosen = self.file.clone().unwrap_or_else(|| "No file is chosen.".into());
                let button = Button::new("add-file", Kind::Ordinary, "Choose file")
                    .off(self.sending.is_busy())
                    .on_click(cx.listener(|view, _, _, cx| view.choose(cx)));
                let chosen = said(t.text.body, chosen).flex_1().min_w(px(0.0)).truncate();
                let about = "One entry in each line, at most 16 MB. Dyno reads the file once and keeps its text.";
                column(t.space.s2)
                    .child(row(t.space.s3).child(button).child(chosen))
                    .child(dialogs::quiet(about, cx))
                    .into_any_element()
            }
            ADDRESS => {
                let address = Field::text("add-address", "Address", &self.address, cx)
                    .about("Such as https://example.com/list.txt")
                    .wrong(self.address(cx).and_then(Result::err))
                    .on(t.colors.bg);
                column(t.space.s3)
                    .child(address)
                    .child(Field::choice("add-often", "Update", &self.often, cx).on(t.colors.bg))
                    .child(note("add-terms", Tone::Info, self.terms.clone(), cx))
                    .into_any_element()
            }
            _ => entries("add-entries", &self.text, cx).into_any_element(),
        }
    }
}

impl OwnButtons for Add {
    fn inside(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = *Theme::get(cx);
        let name = Field::text("add-name", "Name", &self.name, cx)
            .wrong(self.name(cx).and_then(Result::err))
            .on(t.colors.bg);
        column(t.space.s3)
            .on_action(cx.listener(|view, _: &Confirm, window, cx| view.add(window, cx)))
            .children(self.sending.why.clone().map(|why| failed(why.into(), cx)))
            .child(name)
            .child(Field::choice("add-kind", "Where the entries come from", &self.kind, cx).on(t.colors.bg))
            .child(self.source(cx))
    }

    fn buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let add = Button::new("add-go", Kind::Main, "Add")
            .off(self.sending.is_busy() || self.wanted(cx).is_none())
            .on_click(cx.listener(|view, _, window, cx| view.add(window, cx)));
        buttons(cx).child(close("add-cancel", "Cancel")).child(add)
    }
}
