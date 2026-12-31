//! The page as it is drawn: what the person does goes to the [`Model`], and what that wants to know is asked of the agent.

use super::draw;
use super::list::{columns, entries, things, Things, LARGEST_FIRST};
use super::model::{Ask, Model, Seen, View, PAGE, SMALL};
use super::rings::{Beside, Rings, Spot, What, MIN_SHARE, MOST, RINGS};
use super::words;
use crate::data::{self, done, Answer, Asker, Of, Outcome, Standing};
use crate::dto::{CommandError, ErrorCode};
use crate::pages::trouble;
use dyno_core::disk::scan::DiskScanStatus;
use dyno_core::disk::volume::{Volume, VolumeLocation};
use dyno_core::process::ListOrReason;
use dyno_core::protocol::{Reply, Request};
use gpui::component::input::{InputEvent, InputState};
use gpui::menu::{self, At, Entry};
use gpui::number::Region;
use gpui::table::{self, Rows, Table};
use gpui::{
    keys, App, AppContext, Bounds, ClickEvent, ClipboardItem, Context, Entity, FocusHandle, Global, Keystroke, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, Subscription, Task, Window,
};
use jiff::tz::TimeZone;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

mod layout;

/// What a button does to the model.
type Does = fn(&mut Model) -> Vec<Ask>;
/// What a line of the menu does to it.
type Chooses = Rc<dyn Fn(&mut Model) -> Vec<Ask>>;
/// Volumes that stand together in the menu.
type Group = (&'static str, fn(&VolumeLocation) -> bool);

/// How long the page says that something was copied.
const COPIED: Duration = Duration::from_secs(4);

/// The disk map.
pub struct DiskMap {
    model: Model,
    menu: menu::Open,
    /// Where the button that chooses a volume stands.
    picker: Rc<Cell<Bounds<Pixels>>>,
    /// The part of the rings that the keyboard is on.
    chosen: Option<What>,
    /// The one that the pointer is on, in the rings or in the list.
    pointed: Option<What>,
    rings: Option<Rc<Rings>>,
    /// Where the rings are drawn.
    area: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    rings_focus: FocusHandle,
    /// Beside the rings.
    list: Entity<Table<Things>>,
    table: Entity<Table<Things>>,
    search: Entity<InputState>,
    /// What was copied just now, and the time after which that goes away.
    copied: Option<(&'static str, Task<()>)>,
    /// Asks everything again when another agent came. `None` in a test without an agent.
    asker: Option<Asker>,
    #[cfg(test)]
    pub(super) alone: Standing,
    /// What a page without an agent would have asked.
    #[cfg(test)]
    pub(super) asked: Vec<Ask>,
    /// How often its buttons and menus did something with a folder or a file.
    #[cfg(test)]
    pub(super) acted: usize,
    _hears: Vec<Subscription>,
}

/// Where the person was when they left the page.
struct Left(Model);

impl Global for Left {}

impl DiskMap {
    /// The page as it was left, with what the agent knows now.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = if cx.has_global::<Left>() {
            cx.remove_global::<Left>().0
        } else {
            Model::default()
        };
        let mut page = Self::with(model, window, cx);
        page._hears.extend([
            data::news(cx, |page, status: Answer<DiskScanStatus>, cx| {
                let asks = page.model.hears(status);
                page.does(asks, cx);
            }),
            data::news(cx, |page, volumes: Answer<ListOrReason<Volume>>, cx| {
                let asks = page.model.volumes_came(volumes.and_then(listed));
                page.does(asks, cx);
            }),
        ]);
        page.asker = Some(Asker::new(cx, |page: &mut Self, cx| {
            let asks = page.model.begins();
            page.does(asks, cx);
        }));
        cx.on_release(|page, cx| {
            let mut model = std::mem::take(&mut page.model);
            model.leaves();
            cx.set_global(Left(model));
        })
        .detach();
        let asks = page.model.begins();
        page.does(asks, cx);
        page
    }

    /// The page without an agent.
    pub(super) fn with(model: Model, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut table = |beside_rings: bool| {
            let page = cx.weak_entity();
            let table = cx.new(|cx| Table::new(Things::new(!beside_rings, page), columns(beside_rings), cx).sorted(LARGEST_FIRST));
            let hears = cx.subscribe(&table, |page: &mut Self, _, event: &table::Event<What>, cx| match event {
                table::Event::Opened(what) => page.opens(*what, cx),
                table::Event::Selected(what) => {
                    page.chosen = Some(*what);
                    page.marks(cx);
                }
                _ => {}
            });
            (table, hears)
        };
        let ((list, hears_list), (table, hears_table)) = (table(true), table(false));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Part of a name"));
        let searches = cx.subscribe(&search, |page: &mut Self, search, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = search.read(cx).value().to_string();
                page.table.update(cx, |table, cx| table.change(cx, |rows| rows.search(&text)));
                cx.notify();
            }
        });
        let (focus, rings_focus) = (cx.focus_handle(), cx.focus_handle());
        let hears_keys = keys::first(&focus, window, cx, Self::key);
        let mut page = Self {
            model,
            menu: None,
            picker: Rc::default(),
            chosen: None,
            pointed: None,
            rings: None,
            area: Rc::default(),
            focus,
            rings_focus,
            list,
            table,
            search,
            copied: None,
            asker: None,
            #[cfg(test)]
            alone: data::made::standing(1),
            #[cfg(test)]
            asked: Vec::new(),
            #[cfg(test)]
            acted: 0,
            _hears: vec![hears_list, hears_table, searches, hears_keys],
        };
        page.sees(cx);
        page
    }

    /// How the agent stands now.
    fn standing(&self, cx: &App) -> Standing {
        #[cfg(test)]
        if self.asker.is_none() {
            return self.alone.clone();
        }
        data::standing(cx)
    }

    /// Asks what the model wants to know, and shows what it knows.
    fn does(&mut self, asks: Vec<Ask>, cx: &mut Context<Self>) {
        // per-item: at most the list and the rings of one folder, or the volumes and the maps
        for ask in asks {
            self.ask(ask, cx);
        }
        self.sees(cx);
    }

    fn ask(&mut self, ask: Ask, cx: &mut Context<Self>) {
        #[cfg(test)]
        if self.asker.is_none() {
            self.asked.push(ask);
            return;
        }
        match ask {
            Ask::Volumes => {
                let came = |model: &mut Model, answer: Answer<_>| model.volumes_came(answer.and_then(listed));
                self.put(Request::DiskVolumes, volumes, came, cx);
            }
            Ask::Scans => self.put(Request::DiskScans, scans, Model::scans_came, cx),
            Ask::RefreshOnOpen => {
                let read = |reply| match reply {
                    Reply::Settings(settings) => Some(settings.disk.saved_maps.refresh_on_open),
                    _ => None,
                };
                let now = self.standing(cx).time();
                let then = move |model: &mut Model, answer: Answer<_>| {
                    if let Some(why) = answer.problem() {
                        log::warn!("the disk map isn't scanned again by itself: {}", why.message);
                    }
                    model.refresh_came(answer, now)
                };
                self.put(Request::Settings, read, then, cx);
            }
            Ask::Folder => self.waits(data::command(cx, |commands| commands.pick_folder()), Model::folder_came, cx),
            Ask::Start { target, replaces } => {
                let starts = data::act(Request::StartDiskScan { target, replaces }, scan, cx);
                self.waits(starts, Model::started, cx);
            }
            Ask::Retry(map) => {
                let starts = data::act_on(map, |scan| Request::RetryDiskScan { scan }, scan, cx);
                self.waits(starts, Model::started, cx);
            }
            Ask::Cancel(map) => {
                let cancels = data::act_on(map, |scan| Request::CancelDiskScan { scan }, done, cx);
                self.waits(cancels, only_said, cx);
            }
            Ask::Forget(number, map) => {
                let forgets = data::act_on(map, |scan| Request::ForgetSavedDiskMap { scan }, done, cx);
                self.waits(forgets, move |model, outcome| model.forgotten(number, outcome), cx);
            }
            Ask::Level { read, offset } => {
                let (node, min_fraction) = (read.node, if read.all { 0.0 } else { SMALL });
                let request = move |scan| Request::DiskChildren {
                    scan,
                    node,
                    offset,
                    limit: PAGE,
                    min_fraction,
                };
                let level = |reply| match reply {
                    Reply::DiskChildren(level) => Some(*level),
                    _ => None,
                };
                self.about(
                    read.scan.clone(),
                    request,
                    level,
                    move |model, answer| model.level_came(read, answer),
                    cx,
                );
            }
            Ask::Rings(read) => {
                let node = read.node;
                let request = move |scan| Request::DiskRings {
                    scan,
                    node,
                    rings: RINGS,
                    min_share: MIN_SHARE,
                    max_nodes: MOST,
                };
                let rings = |reply| match reply {
                    Reply::DiskRings(rings) => Some(*rings),
                    _ => None,
                };
                self.about(
                    read.scan.clone(),
                    request,
                    rings,
                    move |model, answer| model.rings_came(read, answer),
                    cx,
                );
            }
        }
    }

    /// Puts a question to the agent; `then` tells the answer to the model.
    fn put<T: Send + 'static>(
        &self,
        request: Request,
        read: fn(Reply) -> Option<T>,
        then: impl FnOnce(&mut Model, Answer<T>) -> Vec<Ask> + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Some(asker) = &self.asker {
            self.waits(asker.ask(request, read, cx), then, cx);
        }
    }

    /// The same about a part of a map.
    fn about<T: Send + 'static>(
        &self,
        map: Of<u64>,
        request: impl FnOnce(u64) -> Request,
        read: fn(Reply) -> Option<T>,
        then: impl FnOnce(&mut Model, Answer<T>) -> Vec<Ask> + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Some(asker) = &self.asker {
            self.waits(asker.ask_about(map, request, read, cx), then, cx);
        }
    }

    fn waits<A: 'static>(&self, answer: Task<A>, then: impl FnOnce(&mut Model, A) -> Vec<Ask> + 'static, cx: &mut Context<Self>) {
        cx.spawn(async move |page, cx| {
            let answer = answer.await;
            // conformance: dropped-error — the person left the page, and nobody waits for the answer
            let _ = page.update(cx, |page, cx| {
                let asks = then(&mut page.model, answer);
                page.does(asks, cx);
            });
        })
        .detach();
    }

    /// Makes the rings and the rows of what the model knows now.
    fn sees(&mut self, cx: &mut Context<Self>) {
        let (mut rows, mut whole) = (Vec::new(), 0);
        self.rings = None;
        if let Some(seen) = &self.model.seen {
            let beside = self.beside(seen);
            self.rings = seen.rings.as_ref().map(|r| Rc::new(Rings::new(&r.root, beside)));
            whole = seen.level.node.bytes.saturating_add(beside.hidden).saturating_add(beside.pending);
            rows = things(seen, beside, self.rings.as_deref(), &self.model.leaves_out, Region::get(cx));
        }
        let map = self.model.map();
        let shown = if self.model.view == View::Rings { &self.list } else { &self.table };
        shown.update(cx, |table, cx| table.change(cx, |things| things.set(map, rows, whole)));
        let there =
            |what: &What| self.rings.as_ref().is_some_and(|r| r.find(*what).is_some()) || shown.read(cx).rows().find(*what).is_some();
        (self.chosen, self.pointed) = (self.chosen.filter(there), self.pointed.filter(there));
        self.marks(cx);
    }

    /// What a whole volume uses beside its folders. It stands at the top of the map.
    fn beside(&self, seen: &Seen) -> Beside {
        // Neither is what the rings leave out, so it isn't there when only that is shown.
        let top = seen.trail.len() == 1 && self.model.leaves_out.is_empty();
        let volume = self.model.volume().filter(|v| v.whole_volume && top);
        words::space(volume, self.model.shown()).map_or_else(Beside::default, |space| Beside {
            hidden: space.hidden,
            pending: space.pending,
        })
    }

    /// Marks the same part in the rings and in the list.
    fn marks(&mut self, cx: &mut Context<Self>) {
        let marked = self.pointed.or(self.chosen);
        self.list.update(cx, |list, cx| {
            if list.rows().marked != marked {
                list.change(cx, |things| things.marked = marked);
            }
        });
        cx.notify();
    }

    #[cfg(test)]
    pub(super) fn changes(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Model)) {
        change(&mut self.model);
        self.sees(cx);
    }

    #[cfg(test)]
    pub(super) fn marked_in_list(&self, cx: &App) -> Option<What> {
        self.list.read(cx).rows().marked
    }

    /// The pointer came over it in the list, or left it.
    pub(super) fn points_at(&mut self, what: What, on: bool, cx: &mut Context<Self>) {
        let now = if on { Some(what) } else { self.pointed.filter(|p| *p != what) };
        if now != self.pointed {
            self.pointed = now;
            self.marks(cx);
        }
    }

    /// Does it with a part of this map. A menu can be open for longer than its map is shown.
    pub(super) fn does_in(
        &mut self,
        map: Option<&Of<u64>>,
        what: What,
        does: fn(&mut Self, What, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        if map.is_some() && self.model.map().as_ref() == map {
            does(self, what, cx);
        } else {
            let why = "Another map came while the menu was open, so nothing was done. Open the menu again.";
            self.model.done(Some(why.into()));
            cx.notify();
        }
    }

    pub(super) fn copies(&mut self, text: String, says: &'static str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let ends = cx.spawn(async move |page, cx| {
            cx.background_executor().timer(COPIED).await;
            // conformance: dropped-error — the words went with the page
            let _ = page.update(cx, |page, cx| {
                page.copied = None;
                cx.notify();
            });
        });
        self.copied = Some((says, ends));
        cx.notify();
    }

    /// Goes into a folder, or shows the small things that the rings leave out.
    pub(super) fn opens(&mut self, what: What, cx: &mut Context<Self>) {
        let asks = match what {
            What::Node(node) => self.model.open(node),
            What::Small(folder) => {
                let drawn = self.rings.as_ref().map(|r| r.drawn_in(r.find(What::Node(folder))));
                self.model.small_ones(folder, drawn.unwrap_or_default())
            }
            What::Loose(_) | What::Hidden | What::Pending => return,
        };
        self.does(asks, cx);
    }

    fn node(&mut self, what: What) -> Option<(Of<u64>, u32)> {
        #[cfg(test)]
        {
            self.acted += 1;
        }
        match (what, self.model.map()) {
            (What::Node(node), Some(map)) => Some((map, node)),
            _ => None,
        }
    }

    /// Shows it in the system's own window.
    pub(super) fn reveals(&mut self, what: What, cx: &mut Context<Self>) {
        if let Some((map, node)) = self.node(what) {
            let shows = data::act_on(map, |scan| Request::DiskReveal { scan, node }, done, cx);
            self.waits(shows, only_said, cx);
        }
    }

    pub(super) fn copies_path(&mut self, what: What, cx: &mut Context<Self>) {
        let Some((map, node)) = self.node(what) else { return };
        let path = |reply| match reply {
            Reply::DiskPath(path) => Some(path),
            _ => None,
        };
        let answer = data::act_on(map, |scan| Request::DiskPath { scan, node }, path, cx);
        cx.spawn(async move |page, cx| {
            // at once: it goes to the clipboard.
            let answer = answer.await.into_result();
            // conformance: dropped-error — the person left the page, and nobody waits for the path
            let _ = page.update(cx, |page, cx| {
                let copied = answer.map(|path| page.copies(path, "Path copied", cx));
                page.model.done(copied.err().map(|e| trouble::said(&e)));
                cx.notify();
            });
        })
        .detach();
    }

    /// Keys of the page; those of a part, such as the text field, are left to it.
    fn key(&mut self, stroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.is_some() {
            return false;
        }
        let m = stroke.modifiers;
        let types = gpui::Focusable::focus_handle(self.search.read(cx), cx).is_focused(window);
        let to_top = if cfg!(target_os = "macos") {
            m.platform && m.shift && stroke.key == "up"
        } else {
            m.control && stroke.key == "home"
        };
        let up = (m.secondary(cx) || (m.alt && !m.control)) && !m.shift && stroke.key == "up"
            || m.alt && !m.secondary(cx) && !m.shift && stroke.key == "left"
            || cfg!(target_os = "macos") && m.platform && stroke.key == "[";
        if (to_top || up) && !types {
            let asks = if to_top { self.model.go_to(0) } else { self.model.up() };
            self.does(asks, cx);
            return true;
        }
        if m.modified() && stroke.key != "f10" || !self.rings_focus.is_focused(window) {
            return false;
        }
        self.key_in_rings(stroke, window, cx)
    }

    fn key_in_rings(&mut self, stroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(rings) = self.rings.clone() else { return false };
        let now = self.chosen.and_then(|what| rings.find(what));
        match stroke.key.as_str() {
            "enter" | "space" => {
                if let Some(what) = self.chosen {
                    self.opens(what, cx);
                }
            }
            "backspace" => {
                let asks = self.model.up();
                self.does(asks, cx);
            }
            "f10" if stroke.modifiers.shift => {
                if let Some(now) = now {
                    let (middle, _) = draw::circle(self.area.get());
                    self.opens_menu(&rings, now, middle, window, cx);
                }
            }
            key => {
                let key = if stroke.modifiers.shift {
                    stroke.key_char.as_deref().unwrap_or(key)
                } else {
                    key
                };
                let Some(to) = rings.next(now, key) else {
                    // The arrows move nothing else while the rings have the keyboard.
                    return matches!(key, "up" | "down" | "left" | "right" | "home" | "end");
                };
                self.chosen = Some(rings.parts[to].what);
                self.pointed = None;
                self.marks(cx);
            }
        }
        true
    }

    fn opens_menu(&mut self, rings: &Rings, part: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let part = &rings.parts[part];
        let opens = part.opens || matches!(part.what, What::Small(_));
        let size = words::size(part.bytes, Region::get(cx));
        let entries = entries(self.model.map(), part.what, opens, Some(size), &cx.weak_entity());
        menu::open(entries, At::Point(at), None, |page: &mut Self| &mut page.menu, self, window, cx);
    }

    fn spot(&self, at: Point<Pixels>) -> Spot {
        let (middle, radii) = draw::circle(self.area.get());
        let from = at - middle;
        self.rings
            .as_ref()
            .map_or(Spot::Nothing, |r| r.at(&radii, from.x.into(), from.y.into()))
    }

    fn part_at(&self, at: Point<Pixels>) -> Option<usize> {
        match self.spot(at) {
            Spot::Part(part) => Some(part),
            Spot::Middle | Spot::Nothing => None,
        }
    }

    fn moves(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let part = self.part_at(event.position);
        let what = part.and_then(|i| self.rings.as_ref().map(|r| r.parts[i].what));
        if what != self.pointed {
            self.pointed = what;
            self.marks(cx);
        }
    }

    /// A click opens what can be opened, and chooses anything else. The middle leads up.
    fn clicks(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.rings_focus, cx);
        let Some(rings) = self.rings.clone() else { return };
        match self.spot(event.position) {
            Spot::Nothing => {}
            Spot::Middle => {
                let asks = self.model.up();
                self.does(asks, cx);
            }
            Spot::Part(part) => {
                let part = &rings.parts[part];
                self.chosen = Some(part.what);
                if part.opens || matches!(part.what, What::Small(_)) {
                    self.opens(part.what, cx);
                } else {
                    self.marks(cx);
                }
            }
        }
    }

    fn clicks_other(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(rings), Some(part)) = (self.rings.clone(), self.part_at(event.position)) {
            self.chosen = Some(rings.parts[part].what);
            self.marks(cx);
            self.opens_menu(&rings, part, event.position, window, cx);
        }
    }

    fn opens_picker(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (region, zone) = (Region::get(cx), TimeZone::system());
        let groups: [Group; 3] = [
            ("Internal", |at| *at == VolumeLocation::Internal),
            ("External", |at| matches!(at, VolumeLocation::External { .. })),
            ("Network: slower to scan, and a dropped link stops the scan", |at| {
                matches!(at, VolumeLocation::Network { .. })
            }),
        ];
        let page = cx.weak_entity();
        let entry = |label: String, chosen, does: Chooses| {
            let page = page.clone();
            let entry = Entry::new(label, move |_, cx| {
                // conformance: dropped-error — the menu closes with its page
                let _ = page.update(cx, |page, cx| {
                    let asks = does(&mut page.model);
                    page.does(asks, cx);
                });
            });
            entry.checked(chosen)
        };
        let mut entries = Vec::new();
        for (name, belongs) in groups {
            let mut volumes = self.model.volumes().iter().filter(|v| belongs(&v.location)).peekable();
            if volumes.peek().is_some() {
                entries.push(Entry::caption(name));
            }
            entries.extend(volumes.map(|v| {
                let id = v.id.clone();
                let label = format!("{} ({}), {}", v.name, words::about(v), words::free(v, &zone, region));
                let chosen = self.model.chosen.as_ref() == Some(&id);
                entry(label, chosen, Rc::new(move |model| model.choose_volume(&id)))
            }));
        }
        let folders: Vec<_> = self.model.folders().map(|f| (f.scan, f.name.clone())).collect();
        if !folders.is_empty() {
            entries.push(Entry::caption("Folders"));
        }
        let now = self.model.shown().map(|s| s.scan);
        entries.extend(
            folders
                .into_iter()
                .map(|(scan, name)| entry(name, now == Some(scan), Rc::new(move |model| model.choose_map(scan)))),
        );
        entries.push(Entry::line());
        entries.push(entry("Choose a folder…".into(), false, Rc::new(Model::choose_folder)));
        let at = At::Under(self.picker.get());
        menu::open(entries, at, None, |page: &mut Self| &mut page.menu, self, window, cx);
    }
}

/// The volumes, or why the system gives no list of them.
fn listed(volumes: ListOrReason<Volume>) -> Result<Vec<Volume>, CommandError> {
    match volumes {
        ListOrReason::Items { items, .. } => Ok(items),
        ListOrReason::Unavailable(why) => Err(CommandError::new(ErrorCode::Internal, why)),
    }
}

fn volumes(reply: Reply) -> Option<ListOrReason<Volume>> {
    match reply {
        Reply::DiskVolumes(volumes) => Some(volumes),
        _ => None,
    }
}

fn scans(reply: Reply) -> Option<Vec<DiskScanStatus>> {
    match reply {
        Reply::DiskScans(scans) => Some(scans),
        _ => None,
    }
}

fn scan(reply: Reply) -> Option<DiskScanStatus> {
    match reply {
        Reply::DiskScan(status) => Some(*status),
        _ => None,
    }
}

/// Nothing follows from it but why it didn't happen.
fn only_said(model: &mut Model, outcome: Outcome<()>) -> Vec<Ask> {
    model.done(outcome.problem().map(trouble::said));
    Vec::new()
}
