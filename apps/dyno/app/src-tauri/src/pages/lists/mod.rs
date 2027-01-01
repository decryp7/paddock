//! The lists of addresses that the person distrusts, and what Dyno fetches from the internet for them and for the map.

mod add;
mod edit;
mod model;
#[cfg(test)]
mod tests;

use crate::commands::Commands;
use crate::data::changing;
use crate::data::{self, Asked, Counts, From, How, Question};
use crate::dto::CommandError;
use crate::pages::lines::{answered, hears};
use crate::pages::parts::{badge, card, column, heading, note, row, said, title, Tone};
use crate::pages::trouble;
use dyno_core::intel_lists::{EditOutcome, IntelEdit, IntelStatus, ListStatus, NetSwitches};
use dyno_core::jobs::{JobKind, JobOutput, JobSpec};
use dyno_core::protocol::{Reply, Request};
use gpui::button::{Button, IconButton, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::component::{Disableable, IconName};
use gpui::font::MONO;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::toggle::Switch;
use gpui::{
    div, px, AnyElement, App, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Task, Window,
};
use jiff::tz::TimeZone;
use model::Reader;
use paddock_desktop::dialogs::{ask, Choice};
use paddock_jobs::JobSnapshot;
use std::collections::HashSet;
use std::time::Duration;

/// So often the page asks while it is open. For an answer the agent reads each typed list anew, and the end of its work is told anyway.
const EACH: Duration = Duration::from_secs(60);

/// The lists and what belongs to them.
#[derive(Debug, Clone, PartialEq)]
struct Status;

impl Question for Status {
    type Answer = IntelStatus;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<IntelStatus> {
        How::Ask(Request::IntelStatus, status_of)
    }

    fn words(&self, _: &Region) -> String {
        "your IP lists".into()
    }

    fn from(_: &IntelStatus) -> From {
        From::Asked
    }
}

fn status_of(reply: Reply) -> Option<IntelStatus> {
    match reply {
        Reply::Intel(status) => Some(*status),
        _ => None,
    }
}

fn edited(reply: Reply) -> Option<EditOutcome> {
    match reply {
        Reply::IntelEdited(outcome) => Some(*outcome),
        _ => None,
    }
}

/// What a change is of, when it is not of one list: then it is the id of the list.
const ALLOW: &str = "allow";
const ONLINE: &str = "online";

/// What the two switches are about.
#[derive(Debug, Clone, Copy)]
enum Online {
    Databases,
    OwnPlace,
}

/// The switches with this one changed.
fn turned(mut switches: NetSwitches, which: Online, on: bool) -> NetSwitches {
    match which {
        Online::Databases => switches.location_databases = on,
        Online::OwnPlace => switches.own_location = on,
    }
    // Whoever uses a switch has seen the text above it.
    switches.first_run_note_seen = true;
    switches
}

/// The page.
pub struct Lists {
    read: Entity<Asked<Status>>,
    /// The lists that this page has the agent fetch.
    updating: HashSet<String>,
    says: Option<SharedString>,
    _asks: Task<()>,
    _news: Subscription,
    _hears: [Subscription; 2],
}

impl Lists {
    /// Asks each time the page is opened; what was read last stands there until then.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let read = Asked::<Status>::kept(cx);
        read.update(cx, |read, cx| {
            read.again_quietly(cx);
            read.first(Status, cx);
        });
        let asks = cx.spawn(async move |page, cx| loop {
            cx.background_executor().timer(EACH).await;
            if page.update(cx, |page: &mut Self, cx| page.asks_quietly(cx)).is_err() {
                // The page is closed.
                return;
            }
        });
        Self {
            _asks: asks,
            _news: data::news(cx, |page: &mut Self, job: data::Answer<JobSnapshot>, cx| page.hears_of(job, cx)),
            _hears: hears(&read, |_, cx| cx.notify(), cx),
            read,
            updating: HashSet::new(),
            says: None,
        }
    }

    fn asks_quietly(&self, cx: &mut Context<Self>) {
        self.read.update(cx, Asked::again_quietly);
    }

    /// Some work on the lists or on the location databases has ended, whoever began it.
    fn hears_of(&mut self, job: data::Answer<JobSnapshot>, cx: &mut Context<Self>) {
        let mut ended = false;
        let looked = job.and_then(|job| {
            let ours = [JobKind::UpdateList, JobKind::UpdateGeo, JobKind::RebuildIntel];
            ended = job.state.is_terminal() && JobKind::from_slug(&job.kind.0).is_some_and(|kind| ours.contains(&kind));
            Ok(())
        });
        if let Some(why) = looked.problem() {
            log::warn!("the page of the IP lists got no news of a job: {}", why.message);
        }
        if ended {
            self.read.update(cx, Asked::after_news);
        }
    }

    /// A change was sent. The page shows it when the agent says so, and says what went wrong.
    fn waits_for<T: 'static>(&mut self, change: Task<data::Outcome<T>>, cx: &mut Context<Self>) {
        self.says = None;
        cx.spawn(async move |page, cx| {
            let done = change.await;
            gpui::if_there(page.update(cx, |page, cx| {
                if let Some(why) = done.problem() {
                    page.says = Some(trouble::said(why).into());
                }
                cx.notify();
            }));
        })
        .detach();
        cx.notify();
    }

    fn turns(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        let edit = IntelEdit::SetEnabled {
            id: id.to_owned(),
            enabled: on,
        };
        let change = |cx: &App| data::act(Request::IntelEdit { edit }, edited, cx);
        if let Some(change) = changing::turns(&self.read, id.to_owned(), change, cx) {
            self.waits_for(change, cx);
        }
    }

    /// Changes one switch in the state that the agent has at that moment.
    fn turns_online(&mut self, which: Online, on: bool, cx: &mut Context<Self>) {
        let change = move |commands: &Commands| {
            let status = edit::status(commands)?;
            let switches = turned(status.geo.switches, which, on);
            edit::send(commands, IntelEdit::SetSwitches { switches })
        };
        // Both switches go to the agent together, so the second one waits for the first.
        if let Some(change) = changing::turns(&self.read, ONLINE, |cx| data::command(cx, change), cx) {
            self.waits_for(change, cx);
        }
    }

    fn updates(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.updating.insert(id.clone()) {
            return;
        }
        self.says = None;
        let read = |output| matches!(output, JobOutput::Intel(_)).then_some(());
        let begun = data::job::run(JobSpec::UpdateList { id: id.clone() }, read, data::job::Told::HowItEnded, cx);
        cx.spawn(async move |page, cx| {
            let failed: Option<CommandError> = match begun.await {
                Ok(begun) => {
                    // It goes on when the page is closed. Why it failed stands at the list.
                    drop(begun.ends.await);
                    None
                }
                Err(e) => Some(e),
            };
            gpui::if_there(page.update(cx, |page, cx| {
                page.updating.remove(&id);
                if let Some(e) = &failed {
                    page.says = Some(trouble::said(e).into());
                }
                page.read.update(cx, Asked::after_news);
                cx.notify();
            }));
        })
        .detach();
        cx.notify();
    }

    /// Asks, and removes the list that the question was about.
    fn removes(&mut self, of: &ListStatus, window: &Window, cx: &mut Context<Self>) {
        let (id, name) = (of.id.clone(), SharedString::from(of.id.clone()));
        let Some(list) = self.read.read(cx).of(|s| s.lists.iter().any(|l| l.id == id).then_some(id)) else {
            return;
        };
        let question = paddock_desktop::dialogs::Question {
            title: format!("Remove the list {}?", of.name).into(),
            message: model::goes(of).into(),
            choices: vec![Choice::new("remove", "Remove").destroys()],
        };
        let answer = ask(window.window_handle(), question, cx);
        cx.spawn(async move |page, cx| {
            let answer = answer.await;
            gpui::if_there(page.update(cx, |page, cx| match answer {
                Ok(None) => {}
                Ok(Some(_)) => {
                    let remove = |id| Request::IntelEdit {
                        edit: IntelEdit::RemoveList { id },
                    };
                    let change = data::act_on(list, remove, edited, cx);
                    page.waits_for(changing::sends(&page.read, vec![name], change, cx), cx);
                }
                Err(why) => {
                    page.says = Some(why.to_string().into());
                    cx.notify();
                }
            }));
        })
        .detach();
    }

    /// Whether nobody can change this now: it is being changed, or the agent is away.
    fn is_off(&self, name: &str, cx: &App) -> bool {
        !self.read.read(cx).is_at_rest(name) || data::standing(cx).away().is_some()
    }

    fn list(&self, of: &ListStatus, by: &Reader, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = Theme::get(cx);
        let off = self.is_off(&of.id, cx);
        let named = |what: &str| SharedString::from(format!("{what}-{}", of.id));
        let button = |what: &str, label: &'static str| Button::new(named(what), Kind::Ordinary, label).off(off);
        let quiet = |words: String| said(t.text.body, words).text_color(t.colors.text_muted);
        let id = of.id.clone();
        let on = Switch::new(named("on"))
            .checked(of.enabled)
            .disabled(off)
            .accessibility_label(format!("Use the list {}", of.name))
            .on_change(cx.listener(move |page, on: &bool, _, cx| page.turns(&id, *on, cx)));
        let head = row(t.space.s3)
            .child(title(of.name.clone(), cx).min_w(px(0.0)).truncate())
            .children((!of.enabled).then(|| badge("Off", Tone::Info, cx)))
            .child(div().flex_1())
            .child(on);
        let counts = said(t.text.body, model::counts(&of.counts, by.region));
        let mut words = vec![quiet(model::source(&of.source)), counts];
        let mut actions = Vec::new();
        if model::is_fetched(of) {
            let is_updating = self.updating.contains(&of.id);
            let waits = model::waits(of, by).filter(|_| !is_updating);
            let id = of.id.clone();
            // now: the button begins the update.
            let update = button("update", if is_updating { "Updating..." } else { "Update now" })
                .off(off || is_updating || waits.is_some())
                .on_click(cx.listener(move |page, _, _, cx| page.updates(id.clone(), cx)));
            words.extend(model::updated(&of.counts, by).into_iter().chain(waits).map(quiet));
            actions.push(update);
        } else {
            if of.text.is_none() {
                let long = "This list is too long to edit here. Import it again from its file, or remove its duplicates.";
                words.push(quiet(long.into()));
            }
            let (id, name) = (of.id.clone(), of.name.clone());
            let what = edit::What::List { id, name };
            let read = self.read.clone();
            actions.extend(of.text.clone().map(|text| {
                button("text", "Edit text").on_click(move |_, window, cx| edit::text(what.clone(), text.clone(), read.clone(), window, cx))
            }));
            let (read, id, name) = (self.read.clone(), of.id.clone(), of.name.clone());
            let duplicates = move |window: &mut Window, cx: &mut App| edit::duplicates(id.clone(), &name, read.clone(), window, cx);
            actions.push(button("duplicates", "Remove duplicates").on_click(move |_, window, cx| duplicates(window, cx)));
        }
        let (read, id, name) = (self.read.clone(), of.id.clone(), of.name.clone());
        let rename = move |window: &mut Window, cx: &mut App| edit::rename(id.clone(), name.clone(), read.clone(), window, cx);
        actions.push(button("rename", "Rename").on_click(move |_, window, cx| rename(window, cx)));
        let gone = of.clone();
        actions.push(button("remove", "Remove").on_click(cx.listener(move |page, _, window, cx| page.removes(&gone, window, cx))));
        card(cx)
            .flex_none()
            .child(head)
            .child(column(t.space.s1).children(words))
            .child(row(t.space.s2).flex_wrap().children(actions))
    }

    fn allow(&self, status: &IntelStatus, by: &Reader, cx: &App) -> impl IntoElement + use<> {
        let t = Theme::get(cx);
        let about =
            "Addresses and ranges here are never flagged, whatever a list says. A host name here only cancels host names in your own \
                     lists: a name is set by whoever owns the address, so it never clears an address.";
        let (lines, more) = model::first_lines(&status.allow, by.region);
        let (read, text) = (self.read.clone(), status.allow.clone());
        let edit = Button::new("edit-allow", Kind::Ordinary, "Edit allow list")
            .off(self.is_off(ALLOW, cx))
            .on_click(move |_, window, cx| edit::text(edit::What::Allow, text.clone(), read.clone(), window, cx));
        let empty = lines.is_empty().then(|| said(t.text.body, "The allow list is empty."));
        let lines = lines.into_iter().map(|line| said(t.text.body, line).font_family(MONO));
        let more = more.map(|more| said(t.text.body, more));
        card(cx)
            .flex_none()
            .child(title("Allow list", cx))
            .child(said(t.text.body, about).text_color(t.colors.text_muted))
            .child(column(t.space.s1).children(empty).children(lines).children(more))
            .child(row(t.space.s2).child(edit))
    }

    fn online(&self, status: &IntelStatus, by: &Reader, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = Theme::get(cx);
        let off = self.is_off(ONLINE, cx);
        let on = status.geo.switches;
        let quiet = |words: String| said(t.text.body, words).text_color(t.colors.text_muted);
        let switch = |id: &'static str, label: &'static str, which: Online, on: bool| {
            let switch = Switch::new(id)
                .checked(on)
                .disabled(off)
                .accessibility_label(label)
                .on_change(cx.listener(move |page, on: &bool, _, cx| page.turns_online(which, *on, cx)));
            let label = said(t.text.body, label).flex_1().min_w(px(0.0));
            row(t.space.s3).child(switch).child(label)
        };
        let databases = "Download the location databases from DB-IP once a month";
        let place = "Find my place on the map from my public IP address (asks Cloudflare, or ipify)";
        card(cx)
            .flex_none()
            .child(title("What goes online", cx))
            .child(quiet(status.first_run_note.clone()))
            .child(switch("online-databases", databases, Online::Databases, on.location_databases))
            .child(switch("online-place", place, Online::OwnPlace, on.own_location))
            .child(column(t.space.s1).children(model::places(&status.geo, by).into_iter().map(quiet)))
            .child(quiet(status.geo.attribution.clone()))
    }

    fn body(&self, status: &IntelStatus, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let zone = TimeZone::system();
        let by = Reader {
            time: data::standing(cx).time(),
            zone: &zone,
            region: Region::get(cx),
        };
        let lost = status.lists_error.clone().map(|why| note("lists-lost", Tone::Danger, why, cx));
        let index = status.index_error.clone().map(|why| note("lists-index", Tone::Danger, why, cx));
        let none = status.lists.is_empty().then(|| {
            let words = "You have no lists yet. Add one: type addresses, import a text file, or give the address of a list.";
            card(cx).flex_none().child(said(t.text.body, words))
        });
        let ranges = said(t.text.body, model::index(status, by.region)).flex_none();
        let inside = column(t.space.s3)
            .children(lost)
            .children(index)
            .children(none)
            .children(status.lists.iter().map(|of| self.list(of, &by, cx)))
            .child(self.allow(status, &by, cx))
            .child(self.online(status, &by, cx))
            .child(ranges.text_color(t.colors.text_muted));
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }
}

impl Render for Lists {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = Theme::get(cx);
        let about =
            "Flag connections to addresses you distrust. Dyno comes with no list. A flag is a hint and no proof, and nothing is blocked.";
        let says = self.says.clone().map(|words| {
            let gone = cx.listener(|page, _, _, cx| {
                page.says = None;
                cx.notify();
            });
            note("lists-says", Tone::Danger, words, cx).child(IconButton::new("dismiss", IconName::Close, "Dismiss").on_click(gone))
        });
        let known = answered(&self.read, cx);
        let taken: Vec<_> = known.iter().flat_map(|s| s.lists.iter().map(|l| l.name.clone())).collect();
        let terms = known.map(|s| s.terms_notice.clone()).unwrap_or_default();
        let of = self.read.clone();
        let add = Button::new("add-list", Kind::Main, "Add a list")
            .off(data::standing(cx).away().is_some() || known.is_none())
            .on_click(move |_, window, cx| add::open(taken.clone(), terms.clone(), of.clone(), window, cx));
        let read = self.read.read(cx);
        let head = row(t.space.s3)
            .flex_none()
            .child(div().flex_1().min_w(px(0.0)).child(heading("IP lists", about, cx)))
            .child(read.refresh("read-lists"))
            .child(add);
        let body = read.draw("lists", |status| self.body(status, cx), cx);
        column(t.space.s3)
            .size_full()
            .p(t.space.s4)
            .child(head)
            .children(says)
            .child(div().flex_1().min_h(px(0.0)).child(body))
    }
}
