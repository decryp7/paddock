use super::asks::{Adapters, Compared, Drives, Measured, IDLE};
use super::card::small;
use super::choice::{Name, No, Picked, Start};
use super::form::change_hint;
use super::results::featured;
use super::tables::{delta_columns, run_columns, Deltas, Runs};
use crate::commands::Export;
use crate::data::changing;
use crate::data::{self, Answer, Asked, Came, Outcome, Question, Shows};
use crate::dto::{CommandError, ErrorCode};
use crate::pages::parts::{card, column, heading, in_place, note, row, said, title, Tone};
use crate::pages::trouble;
use dyno_core::bench::export::ExportFormat;
use dyno_core::bench::gpu::GpuAdapter;
use dyno_core::bench::{BenchOverview, BenchProgress, BenchRun, Comparison, KindResult, MetricDelta};
use dyno_core::disk::volume::Volume;
use dyno_core::process::ListOrReason;
use dyno_core::protocol::{Reply, Request};
use gpui::button::{Button, IconButton, Kind};
use gpui::component::input::{InputEvent, InputState};
use gpui::component::IconName;
use gpui::number::{Region, Thousand};
use gpui::table::Table;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, AppContext, Context, Div, Entity, Global, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
};
use std::collections::BTreeSet;
use std::time::Duration;

/// So often a run in progress is looked at.
const AGAIN: Duration = Duration::from_secs(1);
/// The tables are no higher than this, however many runs there are.
const TABLE: f32 = 420.0;
/// What a start changes: whether something is measured.
const RUN: &str = "run";

/// The run that this program began last, by its id and with all that was chosen for it: "Retry" starts it again.
struct Last {
    run: String,
    start: Start,
}

impl Global for Last {}

/// What the page tells after the person did something.
struct Told {
    tone: Tone,
    words: SharedString,
    /// The run that goes when the person says so.
    delete: Option<String>,
}

/// What was measured, and what to measure next.
pub struct Benchmarks {
    overview: Entity<Asked<Measured>>,
    /// The answer that is on its way may be from before something that was done.
    looks_again: bool,
    drives: Entity<Asked<Drives>>,
    graphics: Entity<Asked<Adapters>>,
    pub(super) picked: Picked,
    pub(super) label: Entity<InputState>,
    pub(super) change: Entity<InputState>,
    /// A run that the agent starts only after a yes, and its question.
    pub(super) asks_first: Option<(Start, SharedString)>,
    /// The newest result against the one before it.
    last_two: Entity<Asked<Compared>>,
    /// The two runs that the person compares.
    comparison: Option<Entity<Asked<Compared>>>,
    deltas: Entity<Table<Deltas>>,
    runs: Entity<Table<Runs>>,
    /// The results whose details are open.
    pub(super) opened: BTreeSet<usize>,
    told: Option<Told>,
    _again: Task<()>,
    _hears: [Subscription; 3],
}

/// Draws the page with each change of `asked`, and does `then` when a question ended.
fn heard<Q: Question>(cx: &mut Context<Benchmarks>, asked: &Entity<Asked<Q>>, then: fn(&mut Benchmarks, &mut Context<Benchmarks>)) {
    cx.observe(asked, |_, _, cx| cx.notify()).detach();
    cx.subscribe(asked, move |page, _, _: &Came, cx| then(page, cx)).detach();
}

fn asks<Q: Question>(cx: &mut Context<Benchmarks>, question: Q, then: fn(&mut Benchmarks, &mut Context<Benchmarks>)) -> Entity<Asked<Q>> {
    let asked = cx.new(Asked::new);
    heard(cx, &asked, then);
    asked.update(cx, |asked, cx| asked.ask(question, cx));
    asked
}

impl Benchmarks {
    /// It asks what was measured and which drives there are. Nothing is measured until the person asks for it.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let label = cx.new(|cx| InputState::new(window, cx).placeholder("Baseline"));
        let change = cx.new(|cx| InputState::new(window, cx).placeholder(change_hint()));
        let [label_typed, change_typed] = [&label, &change].map(|field| cx.subscribe(field, |_, _, _: &InputEvent, cx| cx.notify()));
        let again = cx.spawn(async move |page, cx| {
            for second in 1_u64.. {
                cx.background_executor().timer(AGAIN).await;
                let looks = |page: &mut Self, cx: &mut Context<Self>| {
                    if page.running(cx).is_some() || second % IDLE.as_secs() == 0 {
                        page.overview.update(cx, Asked::again_quietly);
                    }
                };
                // The page is gone. The run goes on.
                if page.update(cx, looks).is_err() {
                    return;
                }
            }
        });
        let runs = Runs::new(cx.weak_entity());
        let overview = asks(cx, Measured, Self::looked);
        let drives = asks(cx, Drives, |page, cx| {
            if let Some(volumes) = page.drives.read(cx).last_known().and_then(ListOrReason::items) {
                page.picked.volumes_came(volumes);
            }
        });
        // Another list of drives is news. An answer that is on its way may be from before it, so that one isn't waited for.
        let come = data::news(cx, |page: &mut Self, _: Answer<ListOrReason<Volume>>, cx| {
            page.drives.update(cx, |drives, cx| drives.ask(Drives, cx))
        });
        let graphics = cx.new(Asked::new);
        heard(cx, &graphics, |page, cx| {
            if let Some(adapters) = page.graphics.read(cx).last_known() {
                page.picked.adapters_came(adapters);
            }
        });
        let last_two = cx.new(Asked::new);
        heard(cx, &last_two, |_, _| ());
        Self {
            overview,
            looks_again: false,
            drives,
            graphics,
            picked: Picked::default(),
            label,
            change,
            asks_first: None,
            last_two,
            comparison: None,
            deltas: cx.new(|cx| Table::new(Deltas::default(), delta_columns(), cx)),
            runs: cx.new(|cx| Table::new(runs, run_columns(), cx)),
            opened: BTreeSet::new(),
            told: None,
            _again: again,
            _hears: [label_typed, change_typed, come],
        }
    }

    /// Something was done, so what is on its way may be from before that.
    fn look(&mut self, cx: &mut Context<Self>) {
        self.looks_again = self.overview.read(cx).is_asking();
        self.overview.update(cx, Asked::again_quietly);
    }

    fn looked(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.looks_again) {
            self.overview.update(cx, Asked::again_quietly);
        }
        let Some(o) = self.overview.read(cx).last_known() else {
            return;
        };
        let at = featured(&o.runs).filter(|_| o.running.is_none());
        let two = at.and_then(|at| {
            Some(Compared {
                before: o.runs.get(at + 1)?.id.clone(),
                after: o.runs[at].id.clone(),
            })
        });
        let news = (!self.runs.read(cx).rows().has(&o.runs)).then(|| o.runs.clone());
        if let Some(runs) = news {
            self.opened.clear();
            self.runs.update(cx, |table, cx| table.change(cx, |rows| rows.show(&runs)));
        }
        if let Some(two) = two {
            self.last_two.update(cx, |last, cx| {
                if last.chosen() != Some(&two) {
                    last.ask(two, cx);
                }
            });
        }
    }

    /// What changed from `before` to `run`, when the agent found something to compare.
    pub(super) fn against<'a>(&self, run: &BenchRun, before: Option<&BenchRun>, cx: &'a App) -> Option<&'a [MetricDelta]> {
        // Two runs that have ended don't change, so what is between them has no age.
        let c = self
            .last_two
            .read(cx)
            .last_known()
            .filter(|c| c.after == run.id && !c.deltas.is_empty())?;
        let before = before.filter(|b| b.id == c.before)?;
        (!run.old_way && !before.old_way).then_some(&c.deltas)
    }

    pub(super) fn compares_again(&mut self, cx: &mut Context<Self>) {
        self.last_two.update(cx, Asked::again);
    }

    /// Why nobody knows what changed since the run before.
    pub(super) fn against_unknown(&self, cx: &App) -> Option<String> {
        let why = match data::all(self.last_two.read(cx)).shows(&data::standing(cx)) {
            Shows::Unknown(why) => why,
            Shows::Earlier(_, earlier) => earlier.why?,
            _ => return None,
        };
        Some(format!(
            "This run could not be compared with the one before. {}",
            data::reason(&why)
        ))
    }

    pub(super) fn running<'a>(&self, cx: &'a App) -> Option<&'a BenchProgress> {
        self.overview.read(cx).last_known()?.running.as_ref()
    }

    /// The drives that are there now, when the agent told them.
    pub(super) fn volumes<'a>(&self, cx: &'a App) -> Option<&'a [Volume]> {
        self.drives.read(cx).current(cx).ok().and_then(ListOrReason::items)
    }

    pub(super) fn turn_network(&mut self, cx: &App) {
        // The box stands below this list.
        if let Some(volumes) = self.drives.read(cx).last_known().and_then(ListOrReason::items) {
            self.picked.turn_network(volumes);
        }
    }

    /// The drives as `draw` draws them, or why they are not known.
    pub(super) fn drives_drawn(&self, high: Pixels, draw: impl FnOnce(&[Volume]) -> Div, cx: &Context<Self>) -> AnyElement {
        let drives = self.drives.read(cx);
        let draw = |list: &ListOrReason<Volume>| match list {
            ListOrReason::Items { items, .. } => draw(items),
            ListOrReason::Unavailable(why) => column(Theme::get(cx).space.s2)
                .items_start()
                .child(note(
                    "drives-unknown",
                    Tone::Warning,
                    format!("The drives are not known. {why}"),
                    cx,
                ))
                .child(drives.refresh("drives-again")),
        };
        in_place(drives.last_known().is_some(), high, drives.draw("bench-drives", draw, cx))
    }

    /// The graphics adapters as `draw` draws them, when there is one to choose; or why they are not known.
    pub(super) fn adapters_drawn(&self, draw: impl FnOnce(&Vec<GpuAdapter>) -> Div, cx: &App) -> Result<Option<AnyElement>, SharedString> {
        let graphics = self.graphics.read(cx);
        match graphics.current(cx) {
            Ok(adapters) if adapters.len() > 1 => Ok(Some(graphics.draw("bench-adapters", draw, cx))),
            Ok(_) => Ok(None),
            Err(_) if graphics.is_asking() || graphics.chosen().is_none() => Ok(None),
            Err(why) => Err(why),
        }
    }

    /// Whether a run can start now: the agent answers, none is measuring, none is asked for or has just begun, and no question is open.
    pub(super) fn can_start(&self, cx: &App) -> bool {
        let answers = data::standing(cx).away().is_none();
        answers && self.has_settled(cx) && self.asks_first.is_none() && self.running(cx).is_none()
    }

    /// Whether the page knows what came of the last start.
    pub(super) fn has_settled(&self, cx: &App) -> bool {
        self.overview.read(cx).is_at_rest(RUN)
    }

    /// Something else is chosen. The adapters are asked for when they are needed, because the agent starts a program for it.
    pub(super) fn picked_anew(&mut self, cx: &mut Context<Self>) {
        if self.picked.picks_adapter() {
            self.look_for_adapters(cx);
        }
        cx.notify();
    }

    fn look_for_adapters(&mut self, cx: &mut Context<Self>) {
        self.graphics.update(cx, |graphics, cx| {
            graphics.first(Adapters, cx);
            if graphics.current(cx).is_err() {
                graphics.again(cx);
            }
        });
    }

    pub(super) fn picked_start(&self, name: Name, o: &BenchOverview, cx: &App) -> Start {
        self.picked.start(name, &o.estimates, self.volumes(cx))
    }

    pub(super) fn start_picked(&mut self, name: Name, cx: &mut Context<Self>) {
        if let Some(o) = self.overview.read(cx).last_known() {
            let start = self.picked_start(name, o, cx);
            self.start(start, cx);
        }
    }

    /// What the agent is asked for, or why nothing may start.
    pub(super) fn request(&self, start: &Start, cx: &App) -> Result<Request, No> {
        let adapters = self.graphics.read(cx).current(cx).ok().map(Vec::as_slice);
        let unknown = No::Unknown("Which graphics adapters are there is not known.");
        start.request(self.volumes(cx), adapters.ok_or(unknown))
    }

    /// Nothing starts, and the page says why. What is not known is asked for again.
    fn cannot_start(&mut self, why: No, cx: &mut Context<Self>) {
        self.tell(Tone::Warning, why.asked_again());
        self.drives.update(cx, Asked::again);
        if self.graphics.read(cx).chosen().is_some() {
            self.look_for_adapters(cx);
        }
        cx.notify();
    }

    /// Does something beside the window and hears how it went.
    fn does<T: Send + 'static>(
        &mut self,
        work: Task<Outcome<T>>,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |page, cx| {
            // at once: a thing that was done and its refusal have no age.
            let answer = work.await.into_result();
            // What was done is done. A page that was left has nothing to say about it.
            gpui::if_there(page.update(cx, |page, cx| {
                match answer {
                    Ok(answer) => then(page, answer, cx),
                    Err(e) => page.tell(Tone::Danger, trouble::said(&e)),
                }
                cx.notify();
            }));
        })
        .detach();
    }

    /// Asks the agent to do something that answers with nothing but "done", and looks how it stands then.
    fn asks(&mut self, request: Request, cx: &mut Context<Self>) {
        let work = data::act(request, |_| Some(()), cx);
        self.does(work, |page, (), cx| page.look(cx), cx);
    }

    fn start(&mut self, start: Start, cx: &mut Context<Self>) {
        if !self.can_start(cx) {
            return;
        }
        let request = match self.request(&start, cx) {
            Ok(request) => request,
            Err(why) => return self.cannot_start(why, cx),
        };
        self.told = None;
        self.comparison = None;
        let work = data::command(cx, move |commands| Ok(commands.ask(request)));
        let work = changing::sends(&self.overview, vec![RUN.into()], work, cx);
        let answered = |page: &mut Self, answer: Result<Reply, CommandError>, cx: &mut Context<Self>| {
            match answer {
                Ok(reply) => {
                    // The yes was for this run.
                    if let Some(write) = &mut page.picked.long_write {
                        write.yes = None;
                    }
                    let run = match reply {
                        Reply::Benchmarks(o) => o.running.map(|r| r.run_id),
                        _ => None,
                    };
                    // Without its id "Retry" goes by what the result says.
                    if let Some(run) = run {
                        cx.set_global(Last { run, start });
                    }
                }
                Err(e) if e.code == ErrorCode::NeedsConsent => page.asks_first = Some((start, e.message.into())),
                Err(e) => page.tell(Tone::Danger, trouble::said(&e)),
            }
        };
        self.does(work, answered, cx);
        cx.notify();
    }

    pub(super) fn run_on_battery(&mut self, cx: &mut Context<Self>) {
        if !self.has_settled(cx) {
            return;
        }
        if let Some((mut start, _)) = self.asks_first.take() {
            start.on_battery = true;
            self.start(start, cx);
        }
    }

    /// The run that is started again for this result.
    fn again(&self, run: &BenchRun, result: &KindResult, cx: &App) -> Result<Start, No> {
        let last = cx.try_global::<Last>().filter(|last| last.run == run.id);
        Start::again(last.map(|last| &last.start), run, result, self.volumes(cx))
    }

    pub(super) fn retry(&mut self, run: &BenchRun, result: &KindResult, cx: &mut Context<Self>) {
        match self.again(run, result, cx) {
            Ok(start) => self.start(start.retried(), cx),
            Err(why) => self.cannot_start(why, cx),
        }
    }

    /// The person chooses a folder on a drive whose top nobody may write to.
    pub(super) fn run_in_a_folder(&mut self, run: &BenchRun, result: &KindResult, cx: &mut Context<Self>) {
        let start = match self.again(run, result, cx) {
            Ok(start) => start,
            Err(why) => return self.cannot_start(why, cx),
        };
        let picks = data::command(cx, |commands| commands.pick_folder());
        let picked = move |page: &mut Self, folder: Option<String>, cx: &mut Context<Self>| {
            // None: the person closed the dialog.
            if let Some(folder) = folder {
                page.start(start.in_folder(folder), cx);
            }
        };
        self.does(picks, picked, cx);
    }

    pub(super) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.asks(Request::CancelBenchmark, cx);
    }

    fn tell(&mut self, tone: Tone, words: impl Into<SharedString>) {
        self.told = Some(Told {
            tone,
            words: words.into(),
            delete: None,
        });
    }

    pub(super) fn tick(&mut self, id: &str, cx: &mut Context<Self>) {
        self.runs.update(cx, |table, cx| table.change(cx, |rows| rows.turn(id)));
        cx.notify();
    }

    /// A deleted run can't come back, so the person is asked.
    pub(super) fn ask_to_delete(&mut self, id: &str, label: &str, cx: &mut Context<Self>) {
        self.told = Some(Told {
            tone: Tone::Warning,
            words: format!("Delete the run “{label}”? It can't be brought back.").into(),
            delete: Some(id.to_owned()),
        });
        cx.notify();
    }

    fn delete(&mut self, id: String, cx: &mut Context<Self>) {
        self.told = None;
        let of_it = |c: &Compared| c.before == id || c.after == id;
        if self.comparison.as_ref().is_some_and(|c| c.read(cx).chosen().is_some_and(of_it)) {
            self.comparison = None;
        }
        self.asks(Request::DeleteBenchmark { id }, cx);
        cx.notify();
    }

    fn compare(&mut self, cx: &mut Context<Self>) {
        let Some((before, after)) = self.runs.read(cx).rows().pair() else {
            return;
        };
        let comparison = asks(cx, Compared { before, after }, |page, cx| {
            let compared = page.comparison.as_ref().and_then(|c| c.read(cx).last_known());
            let deltas = compared.map(|c| c.deltas.clone()).unwrap_or_default();
            page.deltas.update(cx, |table, cx| table.change(cx, |rows| rows.0 = deltas));
        });
        self.comparison = Some(comparison);
        cx.notify();
    }

    /// Saves the chosen runs in a file, or all of them.
    fn export(&mut self, format: ExportFormat, cx: &mut Context<Self>) {
        let mut ids = self.runs.read(cx).rows().ticked().to_vec();
        if ids.is_empty() {
            let runs = self.overview.read(cx).last_known().map(|o| o.runs.as_slice()).unwrap_or_default();
            ids.extend(runs.iter().map(|r| r.id.clone()));
        }
        let saves = data::command(cx, move |commands| commands.export(Export::Benchmarks { format, ids }));
        let saved = |page: &mut Self, answer: Option<Reply>, cx: &mut Context<Self>| match answer {
            Some(Reply::ReportSaved(file)) => {
                let size = Region::get(cx).size(file.bytes, Thousand::Storage);
                page.tell(Tone::Good, format!("Saved {size} to {}", file.path));
            }
            // The person closed the dialog.
            None => {}
            Some(_) => page.tell(Tone::Danger, "The agent didn't say whether it saved the file. Look in the folder."),
        };
        self.does(saves, saved, cx);
    }

    fn told(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let told = self.told.as_ref()?;
        let delete = told.delete.clone().map(|id| {
            Button::new("delete-run", Kind::Danger, "Delete run").on_click(cx.listener(move |page, _, _, cx| page.delete(id.clone(), cx)))
        });
        let gone = cx.listener(|page, _, _, cx| {
            page.told = None;
            cx.notify();
        });
        let gone = IconButton::new("dismiss", IconName::Close, "Dismiss").on_click(gone);
        Some(
            note("benchmarks-say", told.tone, told.words.clone(), cx)
                .children(delete)
                .child(gone),
        )
    }

    fn comparison_card(&self, cx: &Context<Self>) -> Option<Div> {
        let comparison = self.comparison.as_ref()?.read(cx);
        let t = *Theme::get(cx);
        let close = cx.listener(|page, _, _, cx| {
            page.comparison = None;
            cx.notify();
        });
        let head = row(t.space.s2)
            .child(title("Comparison", cx).flex_1())
            .child(Button::new("close-comparison", Kind::Quiet, "Close").on_click(close));
        let high = self.deltas.read(cx).whole_height(cx).min(px(TABLE));
        let draw = |c: &Comparison| {
            let warnings = (!c.warnings.is_empty()).then(|| note("comparison-warns", Tone::Warning, c.warnings.join(" "), cx));
            let body = if c.deltas.is_empty() {
                said(t.text.body, "The two runs share no finished measurements.")
            } else {
                div().h(high).child(self.deltas.clone())
            };
            column(t.space.s2).children(warnings).child(body)
        };
        let is_there = comparison.last_known().is_some();
        let drawn = in_place(is_there, px(120.0), comparison.draw("comparison", draw, cx));
        Some(card(cx).child(head).child(drawn))
    }

    fn history_card(&self, o: &BenchOverview, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let table = self.runs.read(cx);
        let (none, pair) = (o.runs.is_empty(), table.rows().pair().is_some());
        let export = |id: &'static str, label: &'static str, format: ExportFormat| {
            Button::new(id, Kind::Ordinary, label)
                .off(none)
                .on_click(cx.listener(move |page, _, _, cx| page.export(format, cx)))
        };
        let compare = Button::new("compare", Kind::Ordinary, "Compare")
            .off(!pair)
            .on_click(cx.listener(|page, _, _, cx| page.compare(cx)));
        let hint = (!pair && o.runs.len() > 1).then(|| small("Tick two runs to compare them.", cx));
        let head = row(t.space.s2)
            .flex_wrap()
            .child(title("History", cx).flex_1())
            .children(hint)
            .child(export("export-csv", "Export CSV", ExportFormat::Csv))
            .child(export("export-json", "Export JSON", ExportFormat::Json))
            .child(compare);
        let body = if none {
            small("No runs yet. Choose what to measure above, then click Run benchmarks.", cx)
        } else {
            div().h(table.whole_height(cx).min(px(TABLE))).child(self.runs.clone())
        };
        card(cx).child(head).child(body)
    }
}

impl Render for Benchmarks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = *Theme::get(cx);
        let about =
            "Measure the processor, the memory, the drives and the graphics when you ask for it, and compare before and after a change. \
                     Nothing runs until you click, and it all stays on this computer.";
        let draw = |o: &BenchOverview| {
            let result = featured(&o.runs).map(|at| self.result_card(&o.runs, at, cx));
            column(t.density.card_gap)
                .child(self.run_card(o, cx))
                .children(result)
                .children(self.comparison_card(cx))
                .child(self.history_card(o, cx))
        };
        let overview = self.overview.read(cx);
        let is_there = overview.last_known().is_some();
        let drawn = in_place(is_there, px(400.0), overview.draw("benchmarks-page", draw, cx));
        let whole = column(t.space.s4)
            .p(t.space.s6)
            .child(heading("Benchmarks", about, cx))
            .children(self.told(cx))
            .child(drawn);
        div().id("benchmarks-scroll").size_full().overflow_y_scroll().child(whole)
    }
}
