use super::charted::{columns, Charts};
use super::model::{self, Charted, RANGES};
use crate::data::{self, Asker, Outcome};
use crate::dto::CommandError;
use crate::pages::asked::Asked;
use crate::pages::parts::{card, column, heading, note, row, said, text, title, Tone};
use crate::pages::{saved, trouble};
use dyno_core::counters::{
    CounterHistory, CounterHit, CounterObject, CounterObjectList, CounterReading, CounterSet, CounterSettings, CounterUnit, MAX_NAME,
    MAX_READ,
};
use dyno_core::protocol::{Reply, Request, TimelineEventKind};
use dyno_core::settings::Settings;
use dyno_core::widgets::{DashboardKind, DashboardWidget, DynoSurface, Metric, SurfaceEdit, SurfaceView};
use gpui::button::{Button, IconButton, Kind};
use gpui::chart::{Axis, Chart, Data, Line, Mark, MarkKind, Measure, Reading as Point, Scale};
use gpui::component::input::{InputEvent, InputState};
use gpui::component::IconName;
use gpui::field::{Choice, Chosen, Entry as Instance, Field};
use gpui::menu::{self, At, Entry};
use gpui::number::{Region, Thousand};
use gpui::table::Table;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, Global, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
};
use paddock_desktop::state::Instead;
use paddock_widgets::Edit;
use std::time::Duration;

/// The charted counters are read this often while the page is there. The agent reads the pinned ones all the time.
const AGAIN: Duration = Duration::from_secs(2);
/// A chart has a gap where nothing was read for so long.
const GAP: i64 = 60_000;
/// The search waits until the person stopped typing.
const TYPING: Duration = Duration::from_millis(200);
/// At most so many matches are asked for.
pub(super) const HITS: u32 = 100;
const CHART: f32 = 260.0;
const BROWSER: f32 = 320.0;

/// What is charted, for as long as the program runs.
struct Kept {
    charted: Charted,
    minutes: u32,
}

impl Global for Kept {}

/// What the page tells after the person did something.
struct Told {
    tone: Tone,
    words: SharedString,
    /// The set that was deleted, to bring it back.
    undo: Option<CounterSet>,
}

/// An open object and the instance whose counters are chosen.
pub(super) struct Opened {
    pub name: String,
    pub instance: Option<Entity<Choice>>,
    pub chosen: Option<String>,
    _hears: Option<Subscription>,
}

/// Every counter of the system.
pub struct Counters {
    asker: Asker,
    pub(super) objects: Asked<CounterObjectList>,
    pub(super) opened: Option<Opened>,
    pub(super) inside: Asked<CounterObject>,
    search: Entity<InputState>,
    pub(super) hits: Asked<Vec<CounterHit>>,
    /// The words that `hits` answers.
    looked_for: String,
    typing: Option<Task<()>>,
    kept: Asked<Settings>,
    name: Entity<InputState>,
    naming: bool,
    menu: menu::Open,
    pub(super) charted: Charted,
    minutes: u32,
    values: Asked<Vec<CounterReading>>,
    history: Asked<CounterHistory>,
    axis: Entity<Axis>,
    charts: Vec<(CounterUnit, Entity<Chart>)>,
    left_out: usize,
    table: Entity<Table<Charts>>,
    told: Option<Told>,
    _again: Task<()>,
    _hears: [Subscription; 2],
}

fn kinds() -> Vec<MarkKind> {
    let kind = |name: &'static str, color| MarkKind { name: name.into(), color };
    vec![
        kind("Alert", |c| c.warning),
        kind("Restart", |c| c.danger),
        kind("Network", |c| c.info),
    ]
}

fn place_of(kind: TimelineEventKind) -> usize {
    match kind {
        TimelineEventKind::Alert => 0,
        TimelineEventKind::Boot => 1,
        TimelineEventKind::Network => 2,
    }
}

fn measure(unit: CounterUnit) -> Measure {
    match unit {
        CounterUnit::Percent => Measure::percent(),
        CounterUnit::Bytes => Measure::bytes(Thousand::Memory, ""),
        CounterUnit::BytesPerSec => Measure::bytes(Thousand::Memory, "/s"),
        CounterUnit::PerSec | CounterUnit::Count | CounterUnit::Milliseconds | CounterUnit::Seconds | CounterUnit::Number => {
            Measure::new(move |v, region| model::value(v, unit, region).into())
        }
    }
}

impl Counters {
    /// It asks which counters there are, and reads the charted ones as long as it is there.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (charted, minutes) = match cx.try_global::<Kept>() {
            Some(kept) => (kept.charted.clone(), kept.minutes),
            None => (Charted::default(), RANGES[0].0),
        };
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search counters, for example disk queue"));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name this set"));
        let hears = [
            cx.subscribe(&search, |page: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    page.typed(cx);
                }
            }),
            cx.subscribe(&name, |page: &mut Self, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } => page.save_set(cx),
                _ => cx.notify(),
            }),
        ];
        let page = cx.weak_entity();
        let table = cx.new(|cx| Table::new(Charts::new(page), columns(), cx));
        let again = cx.spawn(async move |page, cx| loop {
            cx.background_executor().timer(AGAIN).await;
            // The page is gone.
            if page.update(cx, |page: &mut Self, cx| page.read(false, cx)).is_err() {
                return;
            }
        });
        let asker = Asker::new(cx, |page: &mut Self, cx| {
            page.list(cx);
            page.settings(cx);
            page.look_inside(cx);
            page.find(cx);
            page.read(true, cx);
        });
        let mut page = Self {
            asker,
            objects: Asked::default(),
            opened: None,
            inside: Asked::default(),
            search,
            hits: Asked::default(),
            looked_for: String::new(),
            typing: None,
            kept: Asked::default(),
            name,
            naming: false,
            menu: None,
            charted,
            minutes,
            values: Asked::default(),
            history: Asked::default(),
            axis: cx.new(|_| Axis::new(0, 1)),
            charts: Vec::new(),
            left_out: 0,
            table,
            told: None,
            _again: again,
            _hears: hears,
        };
        page.list(cx);
        page.settings(cx);
        page.show_table(cx);
        page.read(true, cx);
        page
    }

    pub(super) fn list(&mut self, cx: &mut Context<Self>) {
        let read = |reply| match reply {
            Reply::CounterObjects(x) => Some(*x),
            _ => None,
        };
        self.objects.waits().ask(
            &self.asker,
            (Request::CounterObjects, read),
            |page: &mut Self| &mut page.objects,
            |_, _| (),
            cx,
        );
    }

    pub(super) fn open(&mut self, name: String, cx: &mut Context<Self>) {
        self.inside.forget();
        self.opened = Some(Opened {
            name,
            instance: None,
            chosen: None,
            _hears: None,
        });
        self.look_inside(cx);
    }

    pub(super) fn look_inside(&mut self, cx: &mut Context<Self>) {
        let Some(opened) = &self.opened else {
            return;
        };
        let read = |reply| match reply {
            Reply::CounterObject(x) => Some(*x),
            _ => None,
        };
        let request = Request::CounterObject { name: opened.name.clone() };
        self.inside.waits().ask(
            &self.asker,
            (request, read),
            |page: &mut Self| &mut page.inside,
            Self::instances,
            cx,
        );
    }

    /// The choice among the instances of the open object.
    fn instances(&mut self, cx: &mut Context<Self>) {
        let (Some(opened), Some(inside)) = (&mut self.opened, self.inside.last()) else {
            return;
        };
        // The person's choice stays when the object is read again.
        let chosen = opened.chosen.take().filter(|c| inside.instances.contains(c));
        let Some(first) = chosen.or_else(|| model::first_instance(&inside.instances).cloned()) else {
            (opened.instance, opened._hears) = (None, None);
            return;
        };
        let entry = |i: &String| Instance {
            value: i.clone(),
            label: i.clone().into(),
        };
        let entries = inside.instances.iter().map(entry).collect();
        let choice = cx.new(|cx| Choice::new(entries, &first, cx));
        opened._hears = Some(cx.subscribe(&choice, |page: &mut Self, _, Chosen(instance), cx| {
            if let Some(opened) = &mut page.opened {
                opened.chosen = Some(instance.clone());
                cx.notify();
            }
        }));
        opened.instance = Some(choice);
        opened.chosen = Some(first);
    }

    pub(super) fn shut(&mut self, cx: &mut Context<Self>) {
        self.opened = None;
        self.inside.forget();
        cx.notify();
    }

    /// The words that are looked for.
    pub(super) fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_string()
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        self.typing = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(TYPING).await;
            // A page that was left looks for nothing.
            gpui::if_there(page.update(cx, Self::find));
        }));
        cx.notify();
    }

    pub(super) fn find(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        if query != self.looked_for {
            // What was found for other words is no answer to these.
            self.hits.forget();
            self.looked_for.clone_from(&query);
        }
        if query.is_empty() {
            cx.notify();
            return;
        }
        let read = |reply| match reply {
            Reply::CounterHits(x) => Some(x),
            _ => None,
        };
        let request = Request::CounterSearch { query, limit: HITS };
        self.hits
            .waits()
            .ask(&self.asker, (request, read), |page: &mut Self| &mut page.hits, |_, _| (), cx);
    }

    /// Reads the charted counters, then what is known of them over time. `waits`: the person waits for it.
    fn read(&mut self, waits: bool, cx: &mut Context<Self>) {
        if self.charted.paths().is_empty() || (!waits && (self.values.waiting() || self.history.waiting())) {
            return;
        }
        // One counter more is no reason to say of the others that they are old.
        if waits && !self.values.is_good() {
            self.values.waits();
            self.history.waits();
        }
        let read = |reply| match reply {
            Reply::CounterValues(x) => Some(x),
            _ => None,
        };
        let paths = self.charted.paths().to_vec();
        let then = |page: &mut Self, cx: &mut Context<Self>| {
            page.show_table(cx);
            page.ask_past(cx);
        };
        self.values.ask(
            &self.asker,
            (Request::CounterValues { paths }, read),
            |page: &mut Self| &mut page.values,
            then,
            cx,
        );
    }

    fn ask_past(&mut self, cx: &mut Context<Self>) {
        let read = |reply| match reply {
            Reply::CounterHistory(x) => Some(*x),
            _ => None,
        };
        let request = Request::CounterHistory {
            paths: self.charted.paths().to_vec(),
            minutes: self.minutes,
        };
        self.history.ask(
            &self.asker,
            (request, read),
            |page: &mut Self| &mut page.history,
            Self::show_past,
            cx,
        );
    }

    fn show_table(&mut self, cx: &mut Context<Self>) {
        let pinned = self.kept.last().map(|k| k.counters.pinned.as_slice()).unwrap_or_default();
        let (paths, read) = (self.charted.paths(), self.values.last());
        let reading = |path: &str| read?.iter().find(|r| r.path == path).cloned();
        self.table
            .update(cx, |table, cx| table.change(cx, |rows| rows.show(paths, pinned, reading)));
    }

    /// One chart for each unit, all over the same time.
    fn show_past(&mut self, cx: &mut Context<Self>) {
        let Some(history) = self.history.last() else {
            return;
        };
        let (groups, left_out) = model::drawn(&history.series);
        self.left_out = left_out;
        self.axis.update(cx, |axis, cx| {
            axis.set_whole(history.from.millis(), history.to.millis());
            cx.notify();
        });
        let marks: Vec<Mark> = history
            .events
            .iter()
            .map(|e| Mark {
                at: e.at.millis(),
                kind: place_of(e.kind),
                name: e.label.clone().into(),
            })
            .collect();
        let paths = self.charted.paths();
        let names = model::names(paths);
        let colors = Theme::get(cx).colors.chart();
        let mut charts = Vec::new();
        for (unit, series) in groups {
            let lines = series.into_iter().filter_map(|s| {
                let n = paths.iter().position(|p| *p == s.path)?;
                let points = s.points.iter().map(|p| Point::new(p.at.millis(), p.value)).collect();
                Some(Line::new(names[n].clone(), points).gap_after(GAP).color(colors[n % colors.len()]))
            });
            let lines = Data::Lines(lines.collect());
            let same = self.charts.iter().find(|(u, _)| *u == unit).map(|(_, chart)| chart.clone());
            let chart = same.unwrap_or_else(|| {
                let full = (unit == CounterUnit::Percent).then_some(100.0);
                cx.new(|cx| {
                    Chart::new(model::unit_word(unit), self.axis.clone(), cx)
                        .scale(Scale::Zero(full))
                        .measure(measure(unit))
                        .kinds(kinds())
                })
            });
            chart.update(cx, |chart, cx| {
                chart.set(lines, cx);
                chart.set_marks(marks.clone(), cx);
            });
            charts.push((unit, chart));
        }
        self.charts = charts;
    }

    /// What is charted changed, or the time.
    fn chart(&mut self, cx: &mut Context<Self>) {
        cx.set_global(Kept {
            charted: self.charted.clone(),
            minutes: self.minutes,
        });
        if self.charted.paths().is_empty() {
            self.values.forget();
            self.history.forget();
            self.charts.clear();
        }
        self.show_table(cx);
        self.read(true, cx);
        cx.notify();
    }

    /// Charts a counter, or takes it off the chart.
    pub(super) fn turn(&mut self, path: &str, cx: &mut Context<Self>) {
        match self.charted.turn(path) {
            Ok(()) => self.chart(cx),
            Err(why) => self.tell(Tone::Warning, why, cx),
        }
    }

    fn show_range(&mut self, minutes: u32, cx: &mut Context<Self>) {
        if self.minutes != minutes {
            self.minutes = minutes;
            // The other range is another question: its answer doesn't stand for this one.
            self.history.forget();
            self.chart(cx);
        }
    }

    fn tell(&mut self, tone: Tone, words: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.told = Some(Told {
            tone,
            words: words.into(),
            undo: None,
        });
        cx.notify();
    }

    fn settings(&mut self, cx: &mut Context<Self>) {
        let read = |reply| match reply {
            Reply::Settings(x) => Some(*x),
            _ => None,
        };
        self.kept.waits().ask(
            &self.asker,
            (Request::Settings, read),
            |page: &mut Self| &mut page.kept,
            Self::show_table,
            cx,
        );
    }

    /// Does something for the person beside the window. It is heard whatever they do next.
    fn does<T: 'static>(
        &mut self,
        work: Task<Outcome<T>>,
        done: Told,
        then: impl FnOnce(&mut Self, Outcome<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |page, cx| {
            let outcome = work.await;
            // What was done is done. A page that was left has nothing to say about it.
            gpui::if_there(page.update(cx, |page, cx| {
                match outcome.problem() {
                    Some(e) => {
                        let why = trouble::said(e);
                        page.tell(Tone::Danger, why, cx);
                    }
                    None => page.told = Some(done),
                }
                then(page, outcome, cx);
                cx.notify();
            }));
        })
        .detach();
    }

    fn change(&mut self, done: Told, change: impl Fn(&mut CounterSettings) -> Result<(), String> + Send + 'static, cx: &mut Context<Self>) {
        let work = saved::change(move |s: &mut Settings| change(&mut s.counters), cx);
        let then = |page: &mut Self, outcome: Outcome<Settings>, cx: &mut Context<Self>| {
            let newest = |kept: &mut Settings, new: Settings| {
                // Two changes may be heard in another order than they were made.
                if new.revision > kept.revision {
                    *kept = new;
                }
            };
            if !page.kept.takes(outcome, newest) {
                page.settings(cx);
            }
            page.show_table(cx);
        };
        self.does(work, done, then, cx);
    }

    pub(super) fn is_pinned(&self, path: &str) -> bool {
        self.kept.last().is_some_and(|k| k.counters.pinned.iter().any(|p| p == path))
    }

    pub(super) fn turn_pin(&mut self, path: &str, cx: &mut Context<Self>) {
        let done = Told {
            tone: Tone::Good,
            words: if self.is_pinned(path) {
                "Counter unpinned"
            } else {
                "Counter pinned"
            }
            .into(),
            undo: None,
        };
        let (path, on) = (path.to_owned(), !self.is_pinned(path));
        self.change(done, move |kept| model::pin(kept, &path, on), cx);
    }

    fn save_set(&mut self, cx: &mut Context<Self>) {
        let (name, paths) = (self.name.read(cx).value().trim().to_string(), self.charted.paths().to_vec());
        // What can't be kept is said at once, and the name stays to be changed.
        let mut tried = self.kept.last().map(|k| k.counters.clone()).unwrap_or_default();
        if let Err(why) = model::save_set(&mut tried, &name, &paths) {
            self.tell(Tone::Warning, why, cx);
            return;
        }
        self.naming = false;
        let done = Told {
            tone: Tone::Good,
            words: format!("Saved the set “{name}”").into(),
            undo: None,
        };
        self.change(done, move |kept| model::save_set(kept, &name, &paths), cx);
    }

    fn delete_set(&mut self, set: CounterSet, cx: &mut Context<Self>) {
        let name = set.name.clone();
        let done = Told {
            tone: Tone::Good,
            words: format!("Deleted the set “{name}”").into(),
            undo: Some(set),
        };
        let delete = move |kept: &mut CounterSettings| {
            kept.sets.retain(|s| s.name != name);
            Ok(())
        };
        self.change(done, delete, cx);
    }

    fn restore(&mut self, set: CounterSet, cx: &mut Context<Self>) {
        let done = Told {
            tone: Tone::Good,
            words: format!("Restored the set “{}”", set.name).into(),
            undo: None,
        };
        self.change(done, move |kept| model::save_set(kept, &set.name, &set.paths), cx);
    }

    fn show_set(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.charted = Charted::of(paths);
        self.history.forget();
        self.chart(cx);
    }

    pub(super) fn add_to_dashboard(&mut self, path: &str, cx: &mut Context<Self>) {
        let widget = DashboardWidget::new(DashboardKind::Graph, Metric::PerfCounter(path.to_owned()));
        let answer = data::command(cx, move |commands| {
            let Reply::WidgetLayout(view) = commands.layout(DynoSurface::Dashboard)? else {
                return Err(CommandError::internal("The agent gave no dashboard. Restart Dyno."));
            };
            let SurfaceView::Dashboard(view) = *view else {
                return Err(CommandError::internal(
                    "The agent gave another layout than the dashboard's. Restart Dyno.",
                ));
            };
            let add = Edit::Add {
                widget,
                span: None,
                at: None,
            };
            commands.edit_layout(SurfaceEdit::Dashboard(add), Some(view.revision)).map(drop)
        });
        let done = Told {
            tone: Tone::Good,
            words: "Added to the dashboard".into(),
            undo: None,
        };
        self.does(answer, done, |_, _, _| (), cx);
    }

    fn name_set(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.naming = true;
        self.name.update(cx, |name, cx| {
            name.set_value("", window, cx);
            name.focus(window, cx);
        });
        cx.notify();
    }

    fn opens_sets(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.weak_entity();
        let does = |label: String, does: fn(&mut Self, CounterSet, &mut Context<Self>), set: &CounterSet| {
            let (page, set) = (page.clone(), set.clone());
            // A page that was left has no sets any more.
            Entry::new(label, move |_, cx| {
                gpui::if_there(page.update(cx, |page, cx| does(page, set.clone(), cx)))
            })
        };
        let sets = self.kept.last().map(|k| k.counters.sets.as_slice()).unwrap_or_default();
        let region = Region::get(cx);
        let mut entries: Vec<Entry> = sets
            .iter()
            .map(|s| {
                let label = format!("{} ({})", s.name, region.number(s.paths.len() as f64, 0));
                does(label, |page, set, cx| page.show_set(set.paths, cx), s)
            })
            .collect();
        if entries.is_empty() {
            entries.push(Entry::caption(if self.kept.last().is_some() {
                "No saved sets yet"
            } else {
                "The saved sets are not known yet"
            }));
        }
        if let Some(why) = self.kept.why_not(cx) {
            entries.push(Entry::caption(why));
            let page = page.clone();
            entries.push(Entry::new("Read the saved sets again", move |_, cx| {
                gpui::if_there(page.update(cx, Self::settings));
            }));
        }
        entries.push(Entry::line());
        let names = page.clone();
        entries.push(
            Entry::new("Save charted counters as a set…", move |window, cx| {
                gpui::if_there(names.update(cx, |page, cx| page.name_set(window, cx)));
            })
            .off(self.charted.paths().is_empty()),
        );
        entries.extend(sets.iter().map(|s| does(format!("Delete “{}”", s.name), Self::delete_set, s)));
        menu::open(
            entries,
            At::Point(event.position()),
            None,
            |page: &mut Self| &mut page.menu,
            self,
            window,
            cx,
        );
    }

    fn bar(&self, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let ranges = RANGES.map(|(minutes, label)| {
            Button::new(label, Kind::Ordinary, label)
                .chosen(self.minutes == minutes)
                .on_click(cx.listener(move |page, _, _, cx| page.show_range(minutes, cx)))
        });
        let sets = self.kept.now(cx).map_or(0, |k| k.counters.sets.len());
        let sets = if sets > 0 {
            format!("Sets ({}) ▾", Region::get(cx).number(sets as f64, 0))
        } else {
            "Sets ▾".into()
        };
        let clear = cx.listener(|page, _, window, cx| {
            page.search.update(cx, |s, cx| s.set_value("", window, cx));
            page.typed(cx);
        });
        let clear = IconButton::new("clear-search", IconName::Close, "Clear search").on_click(clear);
        let field = Field::text("counter-search", "", &self.search, cx);
        let field = if self.query(cx).is_empty() { field } else { field.end(clear) };
        row(t.space.s3)
            .flex_none()
            .flex_wrap()
            .child(div().flex_1().min_w(px(240.0)).child(field))
            .child(Button::new("counter-sets", Kind::Ordinary, sets).on_click(cx.listener(Self::opens_sets)))
            .child(row(t.space.s1).children(ranges))
    }

    fn name_bar(&self, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let name = self.name.read(cx).value();
        let long = name.trim().chars().count() > MAX_NAME;
        let wrong = long.then(|| format!("The name of a set has up to {MAX_NAME} characters."));
        let field = Field::text("set-name", "Set name", &self.name, cx).wrong(wrong);
        let stop = cx.listener(|page, _, _, cx| {
            page.naming = false;
            cx.notify();
        });
        let leaves = cx.listener(|page, key: &KeyDownEvent, _, cx| {
            if key.keystroke.key == "escape" {
                page.naming = false;
                cx.notify();
            }
        });
        row(t.space.s2)
            .flex_none()
            .on_key_down(leaves)
            .child(div().w(px(280.0)).child(field))
            .child(
                Button::new("save-set", Kind::Main, "Save set")
                    .off(name.trim().is_empty() || long)
                    .on_click(cx.listener(|page, _, _, cx| page.save_set(cx))),
            )
            .child(Button::new("no-set", Kind::Quiet, "Cancel").on_click(stop))
    }

    fn told(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let told = self.told.as_ref()?;
        let undo = told
            .undo
            .clone()
            .map(|set| Button::new("undo", Kind::Quiet, "Undo").on_click(cx.listener(move |page, _, _, cx| page.restore(set.clone(), cx))));
        let gone = cx.listener(|page, _, _, cx| {
            page.told = None;
            cx.notify();
        });
        let gone = IconButton::new("dismiss", IconName::Close, "Dismiss").on_click(gone);
        Some(note("counters-say", told.tone, told.words.clone(), cx).children(undo).child(gone))
    }

    fn chart_card(&self, cx: &Context<Self>) -> Div {
        if self.charted.paths().is_empty() {
            let more = "Search for a counter or open an object, then choose + to chart it. Rates need a second reading, so lines start a \
                        moment later.";
            let nothing = Instead::nothing("nothing-charted", "Nothing charted yet", more);
            return card(cx).child(div().h(px(CHART)).child(nothing));
        }
        let t = *Theme::get(cx);
        let region = Region::get(cx);
        let small = |words: String| said(t.text.label, words).text_color(t.colors.text_muted);
        let draw = |history: &CounterHistory| {
            let charts = self.charts.iter().map(|(unit, chart)| {
                column(px(0.0)).child(small(model::unit_word(*unit).into())).child(
                    div()
                        .w_full()
                        .h(px(if self.charts.len() > 1 { CHART * 0.7 } else { CHART }))
                        .child(chart.clone()),
                )
            });
            column(t.space.s2)
                .children(charts)
                .children(model::left_out(self.left_out, region).map(small))
                .child(small(model::events(&history.events, region)))
        };
        let again = cx.listener(|page, _, _, cx| page.read(true, cx));
        // As high as one chart with the words above and below it, so that nothing moves under the pointer when they come.
        let high = px(CHART) + t.text.label.line * 2.0 + t.space.s2;
        card(cx).child(self.history.draw("counters-chart", high, again, draw, cx))
    }

    fn table_card(&self, cx: &Context<Self>) -> Option<Div> {
        let n = self.charted.paths().len();
        if n == 0 {
            return None;
        }
        let t = *Theme::get(cx);
        let of = format!("{n} of {MAX_READ}");
        let head = row(t.space.s2)
            .child(title("Charted", cx).flex_1())
            .child(said(t.text.label, of).text_color(t.colors.text_muted))
            .child(Button::new("as-set", Kind::Quiet, "Save as set").on_click(cx.listener(|page, _, window, cx| page.name_set(window, cx))))
            .child(Button::new("chart-none", Kind::Quiet, "Clear").on_click(cx.listener(|page, _, _, cx| page.show_set(Vec::new(), cx))));
        let high = self.table.read(cx).whole_height(cx);
        let again = cx.listener(|page, _, _, cx| page.read(true, cx));
        let table = |_: &Vec<_>| div().h(high).child(self.table.clone());
        Some(
            card(cx)
                .child(head)
                .child(self.values.draw("counters-values", high, again, table, cx)),
        )
    }

    fn pinned(&self, cx: &Context<Self>) -> Option<Div> {
        let t = *Theme::get(cx);
        let kept = &self.kept.last()?.counters;
        let outside: Vec<_> = kept.pinned.iter().filter(|p| !self.charted.has(p)).collect();
        if outside.is_empty() {
            return None;
        }
        let line = |path: &String| {
            let (chart, unpin) = (path.clone(), path.clone());
            let name = model::title(path);
            row(t.space.s2)
                .h(px(28.0))
                .child(said(t.text.body, name.clone()).flex_1().min_w(px(0.0)).truncate())
                .child(text(t.text.label).text_color(t.colors.text_muted).child(model::object(path)))
                .child(
                    IconButton::new(SharedString::from(format!("chart {path}")), IconName::Plus, format!("Chart {name}"))
                        .on_click(cx.listener(move |page, _, _, cx| page.turn(&chart, cx))),
                )
                .child(
                    IconButton::new(
                        SharedString::from(format!("unpin {path}")),
                        IconName::Close,
                        format!("Unpin {name}"),
                    )
                    .on_click(cx.listener(move |page, _, _, cx| page.turn_pin(&unpin, cx))),
                )
        };
        let count = Region::get(cx).number(kept.pinned.len() as f64, 0);
        let head = row(t.space.s2)
            .child(title("Pinned", cx).flex_1())
            .child(text(t.text.label).text_color(t.colors.text_muted).child(count));
        let lines = |_: &Settings| div().children(outside.into_iter().map(line));
        let again = cx.listener(|page, _, _, cx| page.settings(cx));
        Some(
            card(cx)
                .child(head)
                .child(self.kept.draw("counters-pinned", px(96.0), again, lines, cx)),
        )
    }
}

impl Render for Counters {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let browser: AnyElement = self.browser(cx).into_any_element();
        let cx = &*cx;
        let t = *Theme::get(cx);
        let about =
            "The raw performance counters that this computer offers. Chart any of them next to what Dyno saw, and pin the ones you want \
                     to keep.";
        let charts = column(t.density.card_gap)
            .child(self.chart_card(cx))
            .children(self.table_card(cx))
            .children(self.pinned(cx));
        let charts = div()
            .id("counters-charts")
            .flex_1()
            .min_w(px(0.0))
            .overflow_y_scroll()
            .child(charts);
        column(t.space.s4)
            .id("counters-page")
            .size_full()
            .p(t.space.s6)
            .child(heading("Counters", about, cx).flex_none())
            .child(self.bar(cx))
            .children(self.naming.then(|| self.name_bar(cx)))
            .children(self.told(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .gap(t.density.card_gap)
                    .child(div().w(px(BROWSER)).flex_none().h_full().child(browser))
                    .child(charts),
            )
            .children(menu::shown(&self.menu))
    }
}
