use super::art::{self, Art};
use super::chip::{apple_package, is_apple, soldered, Package, Part};
use super::model::{cell, drive, facts, hint_tone, maker, processor, slots, speed, tags, Drive, Slot, Slots};
use crate::data::{Asked, Came, Counts, From, How, Question};
use crate::pages::parts::{badge, card, column, heading, in_place, note, row, said, text, title, Tone};
use crate::pages::source::source;
use crate::pages::words::memory;
use dyno_core::inventory::{FormFactor, Hint, HintKind, MemoryArray, MemoryKind, MemoryLayout, SystemInventory};
use dyno_core::metrics::Reading;
use dyno_core::process::ListOrReason;
use dyno_core::protocol::{Reply, Request};
use gpui::button::{Button, Kind};
use gpui::component::{Icon, IconName};
use gpui::number::{Region, Thousand};
use gpui::table::{Column, Rows, Table, Width};
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, img, px, rgb, AnyElement, App, AppContext, Context, Div, Entity, FontWeight, Img, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled, StyledImage, Window,
};

/// What is installed. Drives come and go, and the agent tells nobody.
#[derive(Clone, PartialEq)]
struct Installed;

impl Question for Installed {
    type Answer = SystemInventory;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<SystemInventory> {
        let read = |reply| match reply {
            Reply::Inventory(x) => Some(*x),
            _ => None,
        };
        How::Ask(Request::Inventory, read)
    }

    fn words(&self, _: &Region) -> String {
        "this computer".into()
    }

    fn from(_: &SystemInventory) -> From {
        From::Asked
    }
}

/// What is installed in the computer.
pub struct Inventory {
    inventory: Entity<Asked<Installed>>,
    as_table: bool,
    /// The modules as a table, when the computer tells of its slots.
    modules: Option<Entity<Table<Modules>>>,
}

/// The slots, as rows of a table.
struct Modules(Slots);

impl Rows for Modules {
    type Key = usize;

    fn count(&self) -> u64 {
        self.0 .0.len() as u64
    }

    fn key(&self, place: u64) -> Option<usize> {
        let place = place as usize;
        (place < self.0 .0.len()).then_some(place)
    }

    fn place(&self, key: &usize) -> Option<u64> {
        Some(*key as u64)
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let slot = self.0 .0.get(place as usize);
        slot.map_or_else(SharedString::default, |slot| cell(slot, column, Region::get(cx)).text())
    }

    fn cell(&self, place: u64, column: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        cell(self.0 .0.get(place as usize)?, column, Region::get(cx)).cell(cx)
    }
}

fn columns() -> Vec<Column> {
    let wide = |share| Width::Share { share, least: 110.0 };
    vec![
        Column::new("slot", "Slot").always().width(wide(1.0)),
        Column::new("size", "Size").number().width(Width::Fixed(90.0)),
        Column::new("type", "Type").width(Width::Fixed(90.0)),
        Column::new("speed", "Speed").number().width(Width::Fixed(120.0)),
        Column::new("maker", "Maker").width(wide(1.0)).from_width(560.0),
        Column::new("part", "Part number").width(wide(1.4)).from_width(700.0),
    ]
}

/// A drawing that becomes smaller when the room does.
fn drawn(art: &Art, wide: f32, cx: &App) -> Img {
    let times = wide / art.width;
    img(art.picture(Theme::get(cx).look.scheme, times))
        .w(px(wide))
        .h(px(art.height * times))
        .min_w(px(0.0))
        .object_fit(ObjectFit::Contain)
}

fn slot(n: usize, slot: &Slot, like: (MemoryKind, bool), cx: &App) -> impl IntoElement + use<> {
    let t = *Theme::get(cx);
    let (muted, subtle, region) = (t.colors.text_muted, t.colors.text_subtle, Region::get(cx));
    let (kind, small, bytes) = match &slot.module {
        Some(m) => (m.kind, m.form_factor == FormFactor::SoDimm, m.capacity_bytes),
        // A free socket is keyed as the modules beside it.
        None => (like.0, like.1, 0),
    };
    let art = art::socket(&art::module(kind, small, bytes), slot.module.is_some());
    let bold = |words: Div| words.font_weight(FontWeight::SEMIBOLD);
    let about = column(px(0.0))
        .flex_1()
        .min_w(px(180.0))
        .items_start()
        .child(said(t.text.caption, slot.name.clone()).text_color(subtle));
    let about = match &slot.module {
        Some(m) => {
            let size = row(t.space.s2)
                .child(bold(said(t.text.title, memory(m.capacity_bytes, region))))
                .child(bold(said(t.text.label, m.kind.label())).text_color(muted));
            let slower = matches!((m.speed_mts, m.configured_speed_mts), (Some(a), Some(b)) if a != b);
            let speed = speed(m).map(|words| {
                let words = said(t.text.body, words);
                if slower {
                    words.text_color(t.colors.warning)
                } else {
                    words
                }
            });
            about
                .child(size)
                .children(speed)
                .child(said(t.text.label, maker(m)).max_w_full().truncate().text_color(subtle))
        }
        None => about.child(said(t.text.body, "Free slot").text_color(muted)),
    };
    let tags = tags(slot);
    let tags = (!tags.is_empty()).then(|| {
        let tags = tags.into_iter().map(|(words, tone)| badge(words, tone, cx));
        row(t.space.s1).flex_wrap().pt(t.space.s0).children(tags)
    });
    let name = slot.name.clone();
    row(t.space.s4)
        .id(("inventory-slot", n))
        .debug_selector(move || format!("slot {name}"))
        .w_full()
        .py(t.space.s1)
        .child(drawn(&art, art.width, cx))
        .child(about.children(tags))
        .tooltip(tip(facts(slot, region)))
}

fn board(slots: &Slots, cx: &App) -> Div {
    let t = *Theme::get(cx);
    let first = slots.0.iter().find_map(|s| s.module.as_ref());
    let like = first.map_or((MemoryKind::Ddr4, false), |m| (m.kind, m.form_factor == FormFactor::SoDimm));
    let mut n = 0;
    let groups = slots.groups().map(|group| {
        let name = group[0].channel.map(|c| {
            row(t.space.s2)
                .child(said(t.text.caption, format!("Channel {c}")).text_color(t.colors.text_subtle))
                .child(div().flex_1().h(px(1.0)).bg(t.colors.hairline))
        });
        let rows: Vec<_> = group
            .iter()
            .map(|s| {
                n += 1;
                slot(n, s, like, cx)
            })
            .collect();
        column(px(0.0)).children(name).children(rows)
    });
    column(t.space.s2)
        .px(t.space.s6)
        .py(t.space.s4)
        .rounded(t.radius.card)
        .border_1()
        .border_color(t.colors.border_strong)
        .bg(t.colors.surface_2)
        .children(groups)
}

fn numbers(array: &MemoryArray, slots: &Slots, cx: &App) -> Div {
    let t = *Theme::get(cx);
    let region = Region::get(cx);
    let whole = |n: usize| region.number(n as f64, 0);
    let most = array.max_capacity_bytes.filter(|n| *n > 0);
    let facts = [
        ("Installed", memory(array.installed_bytes(), region)),
        ("Slots in use", format!("{} of {}", whole(slots.filled()), whole(slots.0.len()))),
        ("Free slots", whole(slots.free())),
        ("Board maximum", most.map_or_else(|| "Not reported".into(), |n| memory(n, region))),
    ];
    let facts = facts.map(|(name, value)| {
        let named = SharedString::from(format!("{name}: {value}"));
        column(px(0.0))
            .debug_selector(move || named.to_string())
            .flex_1()
            .min_w(px(130.0))
            .child(text(t.text.label).text_color(t.colors.text_muted).child(name))
            .child(text(t.text.display).font_weight(FontWeight::SEMIBOLD).child(value))
    });
    div().flex().flex_wrap().gap(t.space.s3).children(facts)
}

fn chip(name: SharedString, what: &Package, cx: &App) -> Div {
    let t = *Theme::get(cx);
    let legend = what.legend.iter().map(|(part, name, about)| {
        let swatch = div().flex_none().mt(px(4.0)).size(px(12.0)).rounded(px(3.0)).bg(rgb(part.color()));
        let swatch = if *part == Part::Memory {
            swatch.border_1().border_color(t.colors.border_strong)
        } else {
            swatch
        };
        let words = column(px(0.0))
            .min_w(px(0.0))
            .child(said(t.text.body, *name).font_weight(FontWeight::MEDIUM))
            .child(said(t.text.label, about.clone()).text_color(t.colors.text_muted));
        div().flex().gap(t.space.s3).child(swatch).child(words)
    });
    row(t.space.s6).flex_wrap().child(drawn(&what.art, what.art.width * 1.5, cx)).child(
        column(t.space.s3)
            .flex_1()
            .min_w(px(220.0))
            .child(title(name, cx))
            .child(column(t.space.s2).children(legend)),
    )
}

fn hints(hints: &[Hint], cx: &App) -> Option<Div> {
    let t = *Theme::get(cx);
    if hints.is_empty() {
        return None;
    }
    let edge = if hints.iter().any(|h| hint_tone(h.kind) == Tone::Warning) {
        t.colors.warning
    } else {
        t.colors.border_strong
    };
    let lines = hints.iter().map(|h| {
        let (icon, color) = match (hint_tone(h.kind), h.kind) {
            (Tone::Warning | Tone::Danger, _) => (IconName::TriangleAlert, t.colors.warning),
            (Tone::Good, _) => (IconName::Check, t.colors.success),
            (Tone::Info, HintKind::FreeSlots) => (IconName::Plus, t.accent.text),
            (Tone::Info, _) => (IconName::Info, t.colors.text_muted),
        };
        row(t.space.s3)
            .items_start()
            .px(t.space.s3)
            .py(t.space.s2)
            .child(Icon::new(icon).flex_none().mt(px(2.0)).size(px(16.0)).text_color(color))
            .child(said(t.text.body, h.message.clone()).flex_1().min_w(px(0.0)))
    });
    let hints = column(px(0.0)).flex_1().min_w(px(0.0)).children(lines);
    let edge = div().flex_none().w(px(3.0)).bg(edge);
    let frame = div().flex().rounded(t.radius.control).overflow_hidden().bg(t.colors.surface_2);
    Some(frame.child(edge).child(hints))
}

fn device(art: &Art, wide: f32, kind: &'static str, name: &str, about: String, cx: &App) -> Div {
    let t = *Theme::get(cx);
    let picture = div().flex().flex_none().w(px(144.0)).justify_center().child(drawn(art, wide, cx));
    let words = column(px(0.0))
        .flex_1()
        .min_w(px(0.0))
        .child(text(t.text.caption).text_color(t.colors.text_subtle).child(kind))
        .child(said(t.text.body, name.to_owned()).font_weight(FontWeight::SEMIBOLD))
        .child(said(t.text.label, about).text_color(t.colors.text_muted));
    row(t.space.s4)
        .flex_1()
        .min_w(px(320.0))
        .p(t.space.s3)
        .rounded(t.radius.control)
        .bg(t.colors.surface_2)
        .child(picture)
        .child(words)
}

fn known<T>(reading: &Reading<T>) -> Result<&T, &str> {
    match reading {
        Reading::Available(value) => Ok(value),
        Reading::Unavailable(why) => Err(why),
    }
}

fn devices(inventory: &SystemInventory, cx: &App) -> Div {
    let t = *Theme::get(cx);
    let region = Region::get(cx);
    let (name, about) = processor(&inventory.cpu, region);
    let processor = device(&art::processor(), 72.0, "Processor", &name, about, cx);
    let unknown = match &inventory.disks {
        ListOrReason::Items { .. } => None,
        ListOrReason::Unavailable(why) => Some(note(
            "inventory-drives-unknown",
            Tone::Info,
            format!("The drives are not known. {why}"),
            cx,
        )),
    };
    let drives = inventory.disks.items().unwrap_or_default().iter().map(|d| {
        let kind = drive(&d.name, d.removable);
        let wide = match kind {
            Drive::Nvme => 144.0,
            Drive::Sata => 88.0,
            Drive::Soldered | Drive::Removable => 112.0,
        };
        let size = region.size(d.total_bytes, Thousand::Storage);
        let about = if d.removable { format!("{size} · removable") } else { size };
        device(&art::drive(kind, d.total_bytes), wide, "Drive", &d.name, about, cx)
    });
    let all = div().flex().flex_wrap().gap(t.space.s3).child(processor).children(drives);
    card(cx).child(title("Processor and storage", cx)).child(all).children(unknown)
}

impl Inventory {
    /// It asks when it is opened. Only the drives change while the computer runs.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let inventory = cx.new(Asked::new);
        cx.observe(&inventory, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&inventory, |page: &mut Self, _, _: &Came, cx| page.came(cx)).detach();
        inventory.update(cx, |inventory, cx| inventory.ask(Installed, cx));
        Self {
            inventory,
            as_table: false,
            modules: None,
        }
    }

    fn came(&mut self, cx: &mut Context<Self>) {
        let rows = self.inventory.read(cx).last_known().and_then(|x| match x.memory.value()? {
            MemoryLayout::Slots(array) => Some(Modules(slots(array, &x.hints))),
            MemoryLayout::Unified { .. } | MemoryLayout::TotalOnly { .. } => None,
        });
        self.modules = rows.map(|rows| cx.new(|cx| Table::new(rows, columns(), cx).empty("No memory slots were reported.")));
    }

    fn views(&self, cx: &Context<Self>) -> Div {
        let views = [("inventory-slots", "Slots", false), ("inventory-table", "Table", true)];
        row(Theme::get(cx).space.s1).children(views.map(|(id, label, as_table)| {
            Button::new(id, Kind::Ordinary, label)
                .chosen(self.as_table == as_table)
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.as_table = as_table;
                    cx.notify();
                }))
        }))
    }

    fn memory(&self, x: &SystemInventory, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let region = Region::get(cx);
        let asked = self.inventory.clone();
        let again = move |cx: &mut App| asked.update(cx, Asked::again);
        let (views, body): (_, AnyElement) = match (known(&x.memory), &self.modules) {
            (Err(why), _) => {
                let why = format!("The memory is not known. {why}");
                (None, note("inventory-memory-unknown", Tone::Info, why, cx).into_any_element())
            }
            (Ok(MemoryLayout::Slots(array)), Some(table)) => {
                let slots = &table.read(cx).rows().0;
                let body = if self.as_table {
                    let high: Pixels = table.read(cx).whole_height(cx).min(px(420.0));
                    div().h(high).child(table.clone())
                } else {
                    board(slots, cx)
                };
                let body = column(t.space.s3).child(numbers(array, slots, cx)).child(body);
                (Some(self.views(cx)), body.into_any_element())
            }
            // The rows are made as soon as the answer is there.
            (Ok(MemoryLayout::Slots(_)), None) => (None, div().into_any_element()),
            (Ok(MemoryLayout::Unified { total, kind, .. }), _) => {
                let size = memory(*total, region);
                let (name, package) = match x.cpu.value().filter(|cpu| is_apple(&cpu.name)) {
                    Some(cpu) => (cpu.name.clone(), apple_package(&cpu.name, cpu.physical_cores, &size, *kind)),
                    None => ("Memory soldered to the mainboard".into(), soldered(*total, &size, *kind)),
                };
                (None, chip(name.into(), &package, cx).into_any_element())
            }
            (Ok(MemoryLayout::TotalOnly { total, reason }), _) => {
                let why = format!("Dyno could not read the individual modules: {}", reason.reason);
                let size = title(format!("{} installed", memory(*total, region)), cx);
                let body = column(t.space.s2).child(size);
                let body = body.child(note("inventory-total-only", Tone::Info, why, cx));
                (None, body.into_any_element())
            }
        };
        card(cx)
            .child(row(t.space.s2).child(title("Memory", cx).flex_1()).children(views))
            .children(source("inventory-source", &x.memory_via, None, again, cx))
            .child(body)
            .children(hints(&x.hints, cx))
    }
}

impl Render for Inventory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = *Theme::get(cx);
        let about = "What is installed in this computer, and what could be upgraded. Dyno only reads it.";
        let all = |x: &SystemInventory| column(t.density.card_gap).child(self.memory(x, cx)).child(devices(x, cx));
        let is_there = self.inventory.read(cx).last_known().is_some();
        let inventory = self.inventory.read(cx).draw("inventory", all, cx);
        div().id("inventory-page").size_full().overflow_y_scroll().child(
            column(t.space.s4)
                .p(t.space.s6)
                .child(heading("Inventory", about, cx).flex_none())
                .child(in_place(is_there, px(240.0), inventory)),
        )
    }
}
