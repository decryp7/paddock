//! The saved runs, and two runs side by side.

use super::choice::side;
use super::results::{change, devices, measured, methods, verdict, with_unit};
use super::view::Benchmarks;
use crate::data;
use crate::pages::parts::{badge, row, Tone};
use crate::pages::words::{moment, percent};
use dyno_core::bench::{BenchPhase, BenchRun, MetricDelta};
use dyno_core::time::Timestamp;
use gpui::component::checkbox::Checkbox;
use gpui::menu::Entry;
use gpui::number::Region;
use gpui::table::{Column, Rows, Width};
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, WeakEntity,
    Window,
};
use jiff::tz::TimeZone;

struct Line {
    id: String,
    label: String,
    side: Option<BenchPhase>,
    at: Timestamp,
    load: f32,
    measured: String,
    devices: String,
    methods: String,
}

pub(super) struct Runs {
    lines: Vec<Line>,
    /// The two at most that are chosen, the one chosen last at the end.
    ticked: Vec<String>,
    page: WeakEntity<Benchmarks>,
}

fn share(share: f32, least: f32) -> Width {
    Width::Share { share, least }
}

pub(super) fn run_columns() -> Vec<Column> {
    vec![
        Column::new("run", "Run").always().width(share(2.0, 180.0)),
        Column::new("when", "When").width(Width::Fixed(150.0)),
        Column::new("load", "CPU load").number().width(Width::Fixed(90.0)).from_width(560.0),
        Column::new("measured", "Measured").width(share(1.0, 120.0)).from_width(680.0),
        Column::new("device", "Device").width(share(1.0, 120.0)).from_width(820.0),
        Column::new("method", "Method").width(Width::Fixed(110.0)).from_width(940.0),
    ]
}

impl Runs {
    pub fn new(page: WeakEntity<Benchmarks>) -> Self {
        Self {
            lines: Vec::new(),
            ticked: Vec::new(),
            page,
        }
    }

    /// Shows these runs. What was chosen and is gone is no longer chosen.
    pub fn show(&mut self, runs: &[BenchRun]) {
        let line = |r: &BenchRun| Line {
            id: r.id.clone(),
            label: r.label.clone(),
            side: r.phase,
            at: r.started_at,
            load: r.load.cpu_percent,
            measured: measured(r),
            devices: devices(r),
            methods: methods(r),
        };
        self.lines = runs.iter().map(line).collect();
        self.ticked.retain(|id| runs.iter().any(|r| r.id == *id));
    }

    /// Whether these are the runs that are shown. A saved run never changes.
    pub fn has(&self, runs: &[BenchRun]) -> bool {
        self.lines.len() == runs.len() && self.lines.iter().zip(runs).all(|(l, r)| l.id == r.id)
    }

    /// A third one takes the place of the one that was chosen first.
    pub fn turn(&mut self, id: &str) {
        if self.ticked.iter().any(|t| t == id) {
            self.ticked.retain(|t| t != id);
            return;
        }
        if self.ticked.len() == 2 {
            self.ticked.remove(0);
        }
        self.ticked.push(id.to_owned());
    }

    pub fn ticked(&self) -> &[String] {
        &self.ticked
    }

    /// The two chosen runs, the earlier one first.
    pub fn pair(&self) -> Option<(String, String)> {
        let mut two: Vec<&Line> = self.lines.iter().filter(|l| self.ticked.contains(&l.id)).collect();
        two.sort_by_key(|l| l.at);
        match two[..] {
            [before, after] => Some((before.id.clone(), after.id.clone())),
            _ => None,
        }
    }

    fn at(&self, place: u64) -> Option<&Line> {
        self.lines.get(place as usize)
    }
}

impl Rows for Runs {
    type Key = String;
    const MENU: bool = true;

    fn count(&self) -> u64 {
        self.lines.len() as u64
    }

    fn key(&self, place: u64) -> Option<String> {
        self.at(place).map(|l| l.id.clone())
    }

    fn place(&self, key: &String) -> Option<u64> {
        self.lines.iter().position(|l| l.id == *key).map(|n| n as u64)
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let Some(line) = self.at(place) else {
            return SharedString::default();
        };
        let region = Region::get(cx);
        match column {
            "run" => line.label.clone(),
            "when" => moment(line.at, data::standing(cx).time(), &TimeZone::system(), region),
            "load" => percent(line.load.into(), region),
            "measured" => line.measured.clone(),
            "device" => line.devices.clone(),
            _ => line.methods.clone(),
        }
        .into()
    }

    fn cell(&self, place: u64, column: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let line = self.at(place).filter(|_| column == "run")?;
        let t = Theme::get(cx);
        let (page, id) = (self.page.clone(), line.id.clone());
        let tick = Checkbox::new(SharedString::from(format!("tick {}", line.id)))
            .checked(self.ticked.contains(&line.id))
            // A page that was left has no runs any more.
            .on_change(move |_, _, cx| gpui::if_there(page.update(cx, |page, cx| page.tick(&id, cx))));
        let name = div()
            .id(("run-label", place as usize))
            .min_w(px(0.0))
            .truncate()
            .child(SharedString::from(line.label.clone()))
            .tooltip(tip(line.label.clone()));
        let side = line.side.map(|s| badge(side(s), Tone::Info, cx));
        Some(
            row(t.space.s2)
                .min_w(px(0.0))
                .child(tick)
                .children(side)
                .child(name)
                .into_any_element(),
        )
    }

    fn menu(&self, key: &String, _: &App) -> Vec<Entry> {
        let Some(line) = self.lines.iter().find(|l| l.id == *key) else {
            return Vec::new();
        };
        let (page, id, label) = (self.page.clone(), line.id.clone(), line.label.clone());
        vec![Entry::new("Delete…", move |_, cx| {
            // A page that was left has no runs any more.
            gpui::if_there(page.update(cx, |page, cx| page.ask_to_delete(&id, &label, cx)));
        })]
    }
}

/// What changed from one run to another.
#[derive(Default)]
pub(super) struct Deltas(pub Vec<MetricDelta>);

pub(super) fn delta_columns() -> Vec<Column> {
    vec![
        Column::new("label", "Measurement").always().width(share(2.0, 200.0)),
        Column::new("before", "Before").number().width(Width::Fixed(130.0)),
        Column::new("after", "After").number().width(Width::Fixed(130.0)),
        Column::new("change", "Change").number().width(Width::Fixed(100.0)),
        Column::new("verdict", "Verdict").always().width(Width::Fixed(130.0)),
    ]
}

impl Rows for Deltas {
    type Key = String;

    fn count(&self) -> u64 {
        self.0.len() as u64
    }

    fn key(&self, place: u64) -> Option<String> {
        self.0.get(place as usize).map(|d| format!("{} {}", d.kind.name(), d.id))
    }

    fn place(&self, key: &String) -> Option<u64> {
        (0..self.count()).find(|n| self.key(*n).as_ref() == Some(key))
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let Some(d) = self.0.get(place as usize) else {
            return SharedString::default();
        };
        let region = Region::get(cx);
        match column {
            "label" => format!("{} ({})", d.label, d.kind.title()),
            "before" => with_unit(d.before, &d.unit, region),
            "after" => with_unit(d.after, &d.unit, region),
            "change" => change(d, region),
            _ => verdict(d.verdict).0.into(),
        }
        .into()
    }

    fn cell(&self, place: u64, column: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let d = self.0.get(place as usize).filter(|_| column == "verdict")?;
        let (word, tone) = verdict(d.verdict);
        Some(badge(word, tone, cx).into_any_element())
    }
}
