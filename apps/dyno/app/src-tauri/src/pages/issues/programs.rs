//! The programs that are new on this computer, and why some may be worth a look. Nothing here acts on a program.

use super::asks::{programs, Programs};
use super::list;
use super::log::{beside, fact, panel, BESIDE};
use super::model;
use crate::data::{self, Asked};
use crate::pages::lines::{answered, hears};
use crate::pages::parts::{column, note, row, said, text, Tone};
use crate::pages::told::Does;
use crate::pages::words::{ago, count, moment};
use dyno_core::protocol::Request;
use dyno_core::unusual::{UnusualItem, UnusualOverview};
use gpui::button::{Button, IconButton, Kind};
use gpui::component::IconName;
use gpui::number::Region;
use gpui::select::selectable;
use gpui::table::{Event, Table};
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, AppContext, ClipboardItem, Context, Entity, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, Styled, Subscription, Window,
};
use jiff::tz::TimeZone;
use paddock_desktop::dialogs::{self, Choice, Question};
use paddock_desktop::settings;
use paddock_desktop::state::Instead;

/// The tab.
pub(super) struct Unusual {
    read: Entity<Asked<Programs>>,
    pub(super) table: Entity<Table<list::Programs>>,
    /// The program whose details are open.
    shown: Option<String>,
    forgets: Does,
    says: Option<(Tone, SharedString)>,
    _hears: Subscription,
    _sees: [Subscription; 2],
}

impl Unusual {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let read = Asked::<Programs>::kept(cx);
        let page = cx.weak_entity();
        let table = cx.new(|cx| Table::new(list::Programs::new(page), list::program_columns(), cx));
        let mut tab = Self {
            _hears: cx.subscribe(&table, |tab, _, event: &Event<String>, cx| {
                if let Event::Selected(key) | Event::Opened(key) = event {
                    tab.shows(key, cx);
                }
            }),
            _sees: hears(&read, Self::sees, cx),
            read,
            table,
            shown: None,
            forgets: Does::default(),
            says: None,
        };
        tab.sees(cx);
        tab
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let Some(read) = answered(&self.read, cx).cloned() else { return };
        let gone = self.shown.take_if(|key| !read.items.iter().any(|i| i.key == *key));
        if let Some(key) = gone.filter(|_| read.enabled) {
            let rows = self.table.read(cx).rows();
            let name = rows.item(&key).map_or("The program", |item| &item.name);
            self.says = Some((Tone::Info, format!("{name} is no longer in the list.").into()));
        }
        self.table.update(cx, |table, cx| table.change(cx, |rows| rows.holds(read.items)));
        cx.notify();
    }

    pub(super) fn shows(&mut self, key: &str, cx: &mut Context<Self>) {
        self.shown = Some(key.to_owned());
        cx.notify();
    }

    fn closes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = None;
        self.table.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Asks first: what Dyno has learned can't be brought back.
    fn forgets(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Ok(read) = self.read.read(cx).current(cx) else { return };
        let region = Region::get(cx);
        let message = format!(
            "Dyno forgets the {} it learned, then learns again for {} before it lists anything new.",
            count(read.known.into(), "program", "programs", region),
            count(read.learning_days.into(), "day", "days", region)
        );
        let question = Question {
            title: "Forget the programs Dyno knows?".into(),
            message: message.into(),
            choices: vec![Choice::new("forget", "Forget").destroys()],
        };
        let asked = dialogs::ask(window.window_handle(), question, cx);
        cx.spawn(async move |tab, cx| {
            let answer = asked.await;
            // It fails when the page was left.
            gpui::if_there(tab.update(cx, |tab: &mut Self, cx| match answer {
                Ok(Some(_)) => tab.forgets_them(cx),
                Ok(None) => {}
                Err(e) => {
                    tab.forgets.problem = Some(e.to_string());
                    cx.notify();
                }
            }));
        })
        .detach();
    }

    fn forgets_them(&mut self, cx: &mut Context<Self>) {
        if !self.forgets.begins() {
            return;
        }
        self.says = None;
        let then = |tab: &mut Self, outcome, cx: &mut Context<Self>| {
            if tab.read.update(cx, |read, _| read.takes_whole(outcome)).is_some() {
                tab.sees(cx);
                let words = "Dyno forgot the programs it knew and starts learning again.";
                tab.says = Some((Tone::Good, words.into()));
            }
        };
        let begun = data::act(Request::ForgetBaseline, programs, cx);
        Does::waits(begun, |tab: &mut Self| &mut tab.forgets, then, cx);
    }

    fn view(&self, read: &UnusualOverview, wide: bool, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        if !read.enabled {
            let (id, title, more) = model::no_programs(read);
            let open = Button::new("open-programs-settings", Kind::Ordinary, "Open settings")
                .on_click(|_, _, cx| drop(settings::show_at("new-programs", cx)));
            return Instead::nothing(id, title, more).button(open).into_any_element();
        }
        let learns = said(t.text.body, model::learns(read, &TimeZone::system(), Region::get(cx)));
        let forget = Button::new("forget-programs", Kind::Quiet, "Forget the programs Dyno knows…")
            .off(self.forgets.now || self.read.read(cx).current(cx).is_err())
            .on_click(cx.listener(|tab, _, window, cx| tab.forgets(window, cx)));
        let inside = if read.items.is_empty() {
            let (id, title, more) = model::no_programs(read);
            Instead::nothing(id, title, more).into_any_element()
        } else {
            self.table.clone().into_any_element()
        };
        let shown = self.shown.as_ref().and_then(|key| read.items.iter().find(|i| i.key == *key));
        let details = shown.map(|item| Self::details(item, cx));
        column(t.space.s3)
            .size_full()
            .child(row(t.space.s3).flex_none().flex_wrap().child(learns.flex_1()).child(forget))
            .child(beside(inside, details, wide, cx))
            .into_any_element()
    }

    fn details(item: &UnusualItem, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let (now, zone, region) = (data::standing(cx).time(), TimeZone::system(), Region::get(cx));
        let last = match item.last_seen {
            _ if item.running => "Running".to_owned(),
            Some(at) => format!("{}. It has not run since.", moment(at, now, &zone, region)),
            None => "Dyno has not seen it run. It starts at login.".to_owned(),
        };
        let first = format!("{}, {}", moment(item.first_seen, now, &zone, region), ago(item.first_seen, now));
        let path = match item.exe.clone() {
            Some(path) => text(t.text.body).child(selectable("program-path", path)),
            None => said(
                t.text.body,
                "Its path is not known: the system doesn't let Dyno read it, or it has none.",
            ),
        };
        let copy = item.exe.clone().map(|path| {
            Button::new("copy-shown-path", Kind::Ordinary, "Copy path")
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone())))
        });
        let about = SharedString::from(item.name.clone());
        let name = about.clone();
        let web = Button::new("search-shown-program", Kind::Quiet, "Search the web…")
            .on_click(move |_, window, cx| crate::dialogs::search_the_web(about.clone(), window, cx));
        let hash = item.exe.clone().map(|path| {
            Button::new("hash-shown-program", Kind::Quiet, "Search file hash on VirusTotal…")
                .on_click(move |_, window, cx| crate::dialogs::search_the_hash_of(name.clone(), path.clone(), window, cx))
        });
        let promise = "Dyno never ends or removes a program because of what is shown here.";
        let reasons = model::reasons(item).into_iter().map(|reason| said(t.text.body, reason));
        panel(
            None,
            item.name.clone(),
            cx.listener(|tab, _, window, cx| tab.closes(window, cx)),
            column(t.space.s3)
                .child(column(t.space.s1).children(reasons))
                .child(path)
                .child(
                    column(t.space.s1)
                        .child(fact("Publisher", model::publisher(&item.signing), cx))
                        .child(fact("First seen", first, cx))
                        .child(fact("Last seen", last, cx)),
                )
                .child(row(t.space.s2).flex_wrap().children(copy).child(web).children(hash))
                .child(said(t.text.label, promise).text_color(t.colors.text_muted)),
            cx,
        )
    }
}

impl Render for Unusual {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wide = f32::from(window.viewport_size().width) >= BESIDE;
        let t = *Theme::get(cx);
        let problem = self.forgets.problem.clone().map(|why| (Tone::Danger, why.into()));
        let says = problem.or_else(|| self.says.clone()).map(|(tone, words)| {
            let gone = cx.listener(|tab: &mut Self, _, _, cx| {
                (tab.says, tab.forgets.problem) = (None, None);
                cx.notify();
            });
            let close = IconButton::new("dismiss-programs", IconName::Close, "Dismiss").on_click(gone);
            note("programs-say", tone, words, cx).child(close)
        });
        let escape = cx.listener(|tab: &mut Self, e: &KeyDownEvent, window, cx| {
            // The first Escape ends the details, and the keyboard goes back to the row.
            if e.keystroke.key == "escape" && tab.shown.is_some() {
                tab.closes(window, cx);
                cx.stop_propagation();
            }
        });
        let drawn = self.read.read(cx).draw("programs", |read| self.view(read, wide, cx), cx);
        column(t.space.s3)
            .size_full()
            .on_key_down(escape)
            .children(says)
            .child(div().flex_1().min_h(px(0.0)).child(drawn))
    }
}
