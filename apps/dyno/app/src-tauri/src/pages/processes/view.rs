use super::details::{Details, Wants};
use super::list::{columns, Kept, List};
use super::model::{Fate, Key, Shape};
use crate::data::{self, Live, Shows};
use crate::pages::parts::{column, heading, note, row, Tone};
use crate::pages::source::source;
use crate::pages::trouble::said;
use crate::pages::{self, words, Go};
use dyno_core::process::{Pid, ProcessRef};
use dyno_core::protocol::{LiveDetail, LiveUpdate, Request};
use dyno_core::read_via::ReadVia;
use gpui::button::{Button, IconButton, Kind};
use gpui::component::input::InputState;
use gpui::component::IconName;
use gpui::field::Field;
use gpui::number::Region;
use gpui::table::{Event, Table};
use gpui::theme::Theme;
use gpui::{
    div, px, App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    SharedString, Styled, Subscription, Window,
};

const ID: &str = "processes";
/// From this width of the window on the details stand beside the list, below that under it.
const BESIDE: f32 = 1_100.0;
const DETAILS: f32 = 400.0;

/// Shows the processes that this finds.
pub fn find(search: &str, cx: &mut App) {
    cx.default_global::<Kept>().0.search = search.to_owned();
    pages::go(ID, cx);
}

/// What the page says around the list, and the reading that the list is made of.
#[derive(Debug, Clone)]
struct Around {
    update: LiveUpdate,
    count: usize,
    cores: usize,
    /// Percent of the processor, and bytes of memory in use.
    uses: (f32, u64),
    /// How many processes other accounts have, and whether the helper counted them.
    others: Option<(u32, bool)>,
    via: ReadVia,
    hint: Option<String>,
}

fn around(update: &LiveUpdate) -> Option<Around> {
    Some(Around {
        update: update.clone(),
        count: update.processes.as_ref()?.len(),
        cores: update.system.cpu.per_core.len(),
        uses: (update.system.cpu.total, update.system.memory.used),
        others: update.other_users.as_ref().map(|o| (o.count, update.via.others == ReadVia::Helper)),
        via: update.via.processes.clone(),
        hint: update.via.processes_hint.clone(),
    })
}

/// The line below the title. Old numbers stand only where their time and the reason are.
fn summary(shows: Shows<&Around>, region: &Region) -> String {
    let now = match shows {
        Shows::Now(now) => now,
        Shows::Unasked | Shows::Waiting => return "Reading processes...".into(),
        _ => return String::new(),
    };
    let count = words::count(now.count as u64, "process", "processes", region);
    let cpu = words::percent(now.uses.0.into(), region);
    let memory = words::memory(now.uses.1, region);
    format!("{count}, {cpu} CPU, {memory} memory in use")
}

fn about_others((count, helper): (u32, bool), region: &Region) -> String {
    let what = match count {
        1 => "the 1 process".into(),
        n => format!("the {} processes", region.number(n.into(), 0)),
    };
    let how = if helper {
        "It is counted by the administrator helper."
    } else {
        "It adds up only the values Dyno can read."
    };
    format!("“Other users” is one row for {what} of other accounts on this computer. {how}")
}

/// The processes.
pub struct Processes {
    now: Live<Around>,
    /// How many cores the computer has: that doesn't get old. 0: not known.
    cores: usize,
    table: Entity<Table<List>>,
    details: Entity<Details>,
    search: Entity<InputState>,
    /// What went wrong with something that the person asked for, or what they should know.
    says: Option<(Tone, SharedString)>,
    _hears: [Subscription; 4],
}

impl Processes {
    /// It watches the processes as long as it is there.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let look = cx.default_global::<Kept>().0.clone();
        let sort = look.sort;
        let typed = look.search.clone();
        let page = cx.weak_entity();
        let table = cx.new(|cx| {
            Table::new(List::new(look, page), columns(), cx)
                .sorted(sort)
                .empty("No process matches the filter.")
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Name, account or PID").default_value(typed));
        let details = cx.new(Details::new);
        let link = data::link(cx).clone();
        let _hears = [
            cx.subscribe_in(&link, window, |page, _, Go(place), window, cx| {
                if place.id == ID {
                    let wanted = cx.default_global::<Kept>().0.search.clone();
                    page.search.update(cx, |s, cx| s.set_value(wanted, window, cx));
                }
            }),
            cx.subscribe(&table, Self::chose),
            cx.subscribe_in(&details, window, |page, _, wants: &Wants, window, cx| {
                match wants {
                    Wants::Close => page.close(cx),
                    Wants::Starter(pid, child) => page.show_starter(*pid, *child, cx),
                }
                // The button that was clicked may be gone, and the keyboard with it.
                page.table.focus_handle(cx).focus(window, cx);
            }),
            // Also when the program itself changes it, which is no event of the field.
            cx.observe(&search, |page, input, cx| {
                let text = input.read(cx).value();
                if text != page.table.read(cx).rows().model.look().search {
                    page.look(cx, |m| m.search(&text));
                }
            }),
        ];
        Self {
            now: Live::new(LiveDetail::Processes, cx, |page: &mut Self| &mut page.now, around, Self::came),
            cores: 0,
            table,
            details,
            search,
            says: None,
            _hears,
        }
    }

    fn look(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut super::model::Model)) {
        let look = self.table.update(cx, |table, cx| {
            table.change(cx, |rows| {
                change(&mut rows.model);
                rows.model.look().clone()
            })
        });
        cx.set_global(Kept(look));
        cx.notify();
    }

    /// Hands the new reading to the list and to the details.
    fn came(&mut self, cx: &mut Context<Self>) {
        let Shows::Now(now) = data::all(&self.now).shows(&data::standing(cx)) else {
            return;
        };
        let cores = now.cores;
        self.cores = cores;
        self.table
            .update(cx, |table, cx| table.change(cx, |rows| rows.model.came(&now.update)));
        let Some((of, name)) = self.details.read(cx).of() else {
            return;
        };
        let model = &self.table.read(cx).rows().model;
        let says = match model.fate(of, self.details.read(cx).newest()) {
            Fate::Runs => {
                let live = model.now(of).cloned();
                return self.details.update(cx, |d, cx| d.hears(live, cores, cx));
            }
            Fate::Ended => format!("{name} (PID {}) has ended.", of.pid),
            Fate::Hidden => format!(
                "{name} (PID {}) is of another account, and Dyno doesn't get the processes of other accounts one by one. It may still \
                 run.",
                of.pid
            ),
        };
        self.close(cx);
        self.says = Some((Tone::Info, says.into()));
        cx.notify();
    }

    fn chose(&mut self, _: Entity<Table<List>>, event: &Event<Key>, cx: &mut Context<Self>) {
        match event {
            Event::Selected(key) | Event::Opened(key) => {
                let row = self.table.read(cx).rows().model.row(key);
                let process = row.and_then(|r| Some((r.process?, r.name.clone())));
                match (process, event) {
                    // Also when it was closed: the row is still selected.
                    (Some((process, name)), _) => self.show(process, name.into(), cx),
                    (None, Event::Opened(_)) => self.look(cx, |m| m.toggle(key)),
                    (None, _) => {}
                }
            }
            Event::Chosen | Event::Sorted(_) | Event::Columns | Event::Remove(_) | Event::Save | Event::Retry => {}
        }
    }

    /// Shows the details of this process.
    pub(super) fn show(&mut self, of: ProcessRef, name: SharedString, cx: &mut Context<Self>) {
        self.says = None;
        let live = self.table.read(cx).rows().model.now(of).cloned();
        let cores = self.cores;
        self.details.update(cx, |d, cx| {
            d.show(Some((of, name)), cx);
            d.hears(live, cores, cx);
        });
        cx.notify();
    }

    fn show_starter(&mut self, pid: Pid, child: ProcessRef, cx: &mut Context<Self>) {
        let found = self
            .table
            .read(cx)
            .rows()
            .model
            .starter(pid, child)
            .map(|p| (p.reference(), p.name.clone()));
        let Some((of, name)) = found else {
            self.says = Some((
                Tone::Info,
                format!("The process with the PID {pid} that started this one is not in the list.").into(),
            ));
            return cx.notify();
        };
        self.table.update(cx, |t, cx| {
            let key = Key::Process(of);
            let key = t.rows().model.row(&key).map(|r| r.key.clone());
            t.select(key, cx);
        });
        self.show(of, name.into(), cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.details.update(cx, |d, cx| d.show(None, cx));
        cx.notify();
    }

    pub(super) fn open_location(&mut self, target: ProcessRef, cx: &mut Context<Self>) {
        self.says = None;
        let answer = data::act(Request::OpenLocation { target }, data::done, cx);
        cx.spawn(async move |page, cx| {
            if let Some(e) = answer.await.problem() {
                // A page that was left has no place for it.
                let _ = page.update(cx, |page, cx| {
                    page.says = Some((Tone::Danger, said(e).into()));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn head(&self, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let shape = self.table.read(cx).rows().model.look().shape;
        let shapes = [(Shape::Apps, "Apps"), (Shape::Tree, "Tree"), (Shape::All, "All")].map(|(to, label)| {
            Button::new(label, Kind::Ordinary, label)
                .chosen(shape == to)
                .on_click(cx.listener(move |page, _, _, cx| page.look(cx, |m| m.show(to))))
        });
        let clear = cx.listener(|page, _, window, cx| page.clear(window, cx));
        let clear = IconButton::new("clear-filter", IconName::Close, "Clear filter").on_click(clear);
        let is_empty = self.search.read(cx).value().is_empty();
        let field = Field::text("filter", "", &self.search, cx);
        let field = if is_empty { field } else { field.end(clear) };
        let folds = shape != Shape::All;
        let open = IconButton::new("open-all", IconName::ChevronsUpDown, "Expand all processes").off(!folds);
        let fold = IconButton::new("fold-all", IconName::Minus, "Collapse all processes").off(!folds);
        row(t.space.s3)
            .flex_none()
            .flex_wrap()
            .child(
                heading(
                    "Processes",
                    summary(data::all(&self.now).shows(&data::standing(cx)), Region::get(cx)),
                    cx,
                )
                // The buttons go to the next line before this one wraps.
                .flex_auto(),
            )
            .child(row(t.space.s1).children(shapes))
            .child(div().w(px(220.0)).child(field))
            .child(
                row(px(0.0))
                    .child(open.on_click(cx.listener(|page, _, _, cx| page.look(cx, |m| m.open_all()))))
                    .child(fold.on_click(cx.listener(|page, _, _, cx| page.look(cx, |m| m.fold_all())))),
            )
            .child(
                Button::new("lockers", Kind::Ordinary, "What is locking this file?")
                    .on_click(|_, window, cx| crate::dialogs::find_lockers(window, cx)),
            )
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
    }

    fn body(&self, now: &Around, window_width: f32, cx: &App) -> Div {
        let t = *Theme::get(cx);
        let others = now
            .others
            .map(|o| note("other-users", Tone::Info, about_others(o, Region::get(cx)), cx));
        let unsearched = self.table.read(cx).rows().model.searches_past_others().then(|| {
            let words = "The filter does not look into the processes of other accounts.";
            note("others-unsearched", Tone::Info, words, cx)
        });
        let from = source(
            "processes-source",
            &now.via,
            now.hint.as_deref(),
            |cx| data::ask_helper_again(cx),
            cx,
        );
        let table = div()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .rounded(t.radius.card)
            .overflow_hidden()
            .border_1()
            .border_color(t.colors.hairline)
            .bg(t.colors.surface_1)
            .child(self.table.clone());
        let details = self
            .details
            .read(cx)
            .of()
            .is_some()
            .then(|| div().flex_none().child(self.details.clone()));
        let both = div().flex().flex_1().min_h(px(0.0)).gap(t.space.s3).child(table);
        let both = if window_width >= BESIDE {
            both.children(details.map(|d| d.w(px(DETAILS)).h_full()))
        } else {
            both.flex_col().children(details.map(|d| d.w_full().h(gpui::relative(0.45))))
        };
        column(t.space.s3)
            .size_full()
            .children(others)
            .children(unsearched)
            .children(from)
            .child(both)
    }
}

impl Render for Processes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        let cx = &*cx;
        let t = *Theme::get(cx);
        let says = self.says.clone().map(|(tone, words)| {
            let gone = cx.listener(|page, _, _, cx| {
                page.says = None;
                cx.notify();
            });
            note("processes-says", tone, words, cx).child(IconButton::new("dismiss", IconName::Close, "Dismiss").on_click(gone))
        });
        let body = self.now.draw("processes", |now| self.body(now, width, cx), cx);
        column(t.space.s3)
            .size_full()
            .p(t.space.s6)
            .on_key_down(cx.listener(|page, e: &KeyDownEvent, window, cx| {
                // The first Escape ends the details, and the keyboard goes back to the row.
                if e.keystroke.key == "escape" && page.details.read(cx).of().is_some() {
                    page.close(cx);
                    page.table.focus_handle(cx).focus(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.head(cx))
            .children(says)
            .child(div().flex_1().min_h(px(0.0)).child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_counted_the_others_is_said() {
        let region = Region::new("en-GB").unwrap();
        assert_eq!(
            about_others((1, true), &region),
            "“Other users” is one row for the 1 process of other accounts on this computer. It is counted by the administrator helper."
        );
        assert_eq!(
            about_others((1_200, false), &region),
            "“Other users” is one row for the 1,200 processes of other accounts on this computer. It adds up only the values Dyno can read."
        );
    }

    #[test]
    fn before_the_first_reading_it_says_that_it_reads() {
        let region = Region::new("en-GB").unwrap();
        assert_eq!(summary(Shows::Waiting, &region), "Reading processes...");
    }
}
