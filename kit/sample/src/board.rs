//! The place with the board: widgets in every state, which the person arranges.

use crate::card::{column, hero, row, text};
use gpui::chart::Sparkline;
use gpui::component::IconName;
use gpui::component::input::{Input, InputState};
use gpui::number::{Region, Thousand};
use gpui::theme::Theme;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px,
};
use jiff::tz::TimeZone;
use paddock_desktop::board::{Board, Options, Tiles};
use paddock_desktop::dialogs::form;
use paddock_widgets::{
    Breakpoint, Catalogue, Cells, Edit, Kind, KindSpec, Placement, PlacementId, Preset, PresetId, Progress, Rect, Refresh, Size, SizeRule,
    Steps, Surface, Widget, WidgetAction, WidgetState,
};
use serde::{Deserialize, Serialize};

/// 28 December 2026, 08:00 in UTC.
const NOW: i64 = 1_798_444_800_000;

/// A widget with what the person chose for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Tile {
    /// The load of the processor.
    Processor,
    /// The memory in use.
    Memory,
    /// Files, more than there is room for.
    Files,
    /// The network, whose last reading is an old one.
    Network,
    /// Nothing to say, and that is good.
    Alerts,
    /// Something that is under way.
    Backup,
    /// A sensor that fails.
    Temperature,
    /// A value that never comes.
    Energy,
    /// A text by the person.
    Note {
        /// What it says.
        text: String,
    },
}

/// The kinds of [`Tile`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TileKind {
    Processor,
    Memory,
    Files,
    Network,
    Alerts,
    Backup,
    Temperature,
    Energy,
    Note,
}

impl Widget for Tile {
    type Kind = TileKind;

    fn kind(&self) -> TileKind {
        match self {
            Self::Processor => TileKind::Processor,
            Self::Memory => TileKind::Memory,
            Self::Files => TileKind::Files,
            Self::Network => TileKind::Network,
            Self::Alerts => TileKind::Alerts,
            Self::Backup => TileKind::Backup,
            Self::Temperature => TileKind::Temperature,
            Self::Energy => TileKind::Energy,
            Self::Note { .. } => TileKind::Note,
        }
    }

    fn validate(&self) -> Result<(), String> {
        match self {
            Self::Note { text } if text.chars().count() > 500 => Err("a note has at most 500 characters".into()),
            _ => Ok(()),
        }
    }
}

/// The one board of the sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OnlyOne {
    /// The one.
    Overview,
}

/// What can stand on the board, and how it is at the start.
pub struct Tileset;

const fn kind(kind: TileKind, title: &'static str, max_instances: u8) -> Kind<Tileset> {
    KindSpec {
        kind,
        title,
        summary: "",
        icon: "",
        size: SizeRule {
            widths: Steps::Range { min: 2, max: 12 },
            heights: Steps::Range { min: 3, max: 20 },
            default: Size { w: 4, h: 5 },
        },
        max_instances,
        refresh: Refresh::Live,
    }
}

const KINDS: &[Kind<Tileset>] = &[
    kind(TileKind::Processor, "Processor", 1),
    kind(TileKind::Memory, "Memory", 1),
    kind(TileKind::Files, "Largest files", 1),
    kind(TileKind::Network, "Network", 1),
    kind(TileKind::Alerts, "Alerts", 1),
    kind(TileKind::Backup, "Backup", 1),
    kind(TileKind::Temperature, "Temperature", 1),
    kind(TileKind::Energy, "Energy", 1),
    kind(TileKind::Note, "Note", 10),
];

/// A place and size in cells, in the order of the fields of [`Rect`].
#[expect(clippy::expect_used, reason = "the ids stand in this file, and each picture reads them")]
fn at(id: &str, [x, y, w, h]: [u8; 4], widget: Tile) -> Placement<Tile, Cells> {
    let rect = Rect { x, y: y.into(), w, h };
    Placement {
        id: PlacementId::new(id).expect("a word is an id"),
        place: Cells { rect },
        widget,
    }
}

impl Catalogue for Tileset {
    type SurfaceId = OnlyOne;
    type Widget = Tile;
    type Place = Cells;

    const BREAKPOINTS: &'static [Breakpoint] = &[Breakpoint { min: 840, columns: 12 }, Breakpoint { min: 0, columns: 1 }];
    const SURFACE_ID: OnlyOne = OnlyOne::Overview;
    const SURFACE: Surface = Surface {
        noun: "overview",
        schema_version: 1,
        columns: 12,
        max_placements: 30,
        min_placements: 0,
        max_user_presets: 5,
        max_preset_placements: 30,
        max_bytes: 64 * 1024,
    };

    fn kinds() -> &'static [Kind<Self>] {
        KINDS
    }

    fn defaults() -> Vec<Placement<Tile, Cells>> {
        let text = "Everything here is invented.".to_owned();
        vec![
            at("processor", [0, 0, 5, 5], Tile::Processor),
            at("memory", [5, 0, 3, 5], Tile::Memory),
            at("files", [8, 0, 4, 5], Tile::Files),
            at("backup", [0, 5, 4, 4], Tile::Backup),
            at("temperature", [4, 5, 4, 4], Tile::Temperature),
            at("alerts", [8, 5, 4, 4], Tile::Alerts),
            at("network", [0, 9, 5, 5], Tile::Network),
            at("energy", [5, 9, 3, 5], Tile::Energy),
            at("note", [8, 9, 4, 5], Tile::Note { text }),
        ]
    }

    fn presets() -> Vec<Preset<Tile, Cells>> {
        let placements = vec![
            at("processor", [0, 0, 12, 6], Tile::Processor),
            at("network", [0, 6, 12, 6], Tile::Network),
        ];
        // conformance: dropped-error — an id that isn't one would be a fault of this file, and the board then has no such arrangement
        let id = PresetId::new("lines").ok();
        id.into_iter()
            .map(|id| Preset {
                id,
                name: "Only the lines".into(),
                builtin: true,
                placements: placements.clone(),
            })
            .collect()
    }
}

/// What a widget shows when all is well.
#[derive(Clone)]
pub enum Value {
    /// A number with its unit, and its line of the last minute.
    Line(f64, &'static str, Vec<Option<f64>>),
    /// Bytes in use, and of how many.
    Bytes(u64, u64),
    /// Names with their sizes.
    Files(Vec<(String, u64)>),
    /// The person's text.
    Text(SharedString),
}

/// What a button in a widget does.
#[derive(Clone, Copy)]
pub enum Action {
    /// Stops the backup.
    Stop,
    /// Asks the sensor again.
    Again,
}

/// The widgets of the sample; all values are invented and never change.
pub struct Sample {
    stopped: bool,
}

fn wave(slow: f64) -> Vec<Option<f64>> {
    // Four seconds without a reading.
    (0..60)
        .map(|n| (!(30..34).contains(&n)).then(|| (f64::from(n) / slow).sin().abs() * 40.0 + 20.0))
        .collect()
}

impl Tiles for Sample {
    type Catalogue = Tileset;
    type Value = Value;
    type Action = Action;

    fn icon(&self, kind: TileKind) -> IconName {
        match kind {
            TileKind::Processor => IconName::Cpu,
            TileKind::Memory => IconName::MemoryStick,
            TileKind::Files => IconName::File,
            TileKind::Network => IconName::Network,
            TileKind::Alerts => IconName::Bell,
            TileKind::Backup => IconName::HardDrive,
            TileKind::Temperature | TileKind::Energy => IconName::ChartPie,
            TileKind::Note => IconName::BookOpen,
        }
    }

    fn state(&self, _: &PlacementId, widget: &Tile, _: &App) -> Option<WidgetState<Value, Action>> {
        let ready = |value| WidgetState::Ready {
            value,
            as_of: NOW,
            stale_since: None,
        };
        let file = |n: u64| (format!("recordings/2026-12-{:02}.trace", 28 - n), 9_400_000_000 / (n + 1));
        Some(match widget {
            Tile::Processor => ready(Value::Line(42.0, "%", wave(6.0))),
            Tile::Memory => ready(Value::Bytes(17_100_000_000, 32_000_000_000)),
            Tile::Files => ready(Value::Files((0..20).map(file).collect())),
            Tile::Note { text } => ready(Value::Text(text.clone().into())),
            Tile::Network => WidgetState::Ready {
                value: Value::Line(12.4, "MB/s", wave(4.0)),
                as_of: NOW - 5 * 60_000,
                stale_since: Some(NOW - 4 * 60_000),
            },
            Tile::Alerts => WidgetState::Empty {
                title: "No alerts".into(),
                detail: "Nothing was out of order in the last 24 hours.".into(),
                next: None,
                calm: true,
            },
            Tile::Backup if self.stopped => WidgetState::Empty {
                title: "No backup is running".into(),
                detail: "The last one was stopped.".into(),
                next: None,
                calm: false,
            },
            Tile::Backup => WidgetState::Working {
                title: "Backing up".into(),
                phase: "Copying".into(),
                progress: Progress::Fraction {
                    done: 1240,
                    total: 3100,
                    unit: "files".into(),
                },
                last: None,
                cancel: Some(WidgetAction {
                    label: "Stop backup".into(),
                    action: Action::Stop,
                }),
            },
            Tile::Temperature => WidgetState::Error {
                title: "No reading".into(),
                cause: Some("The sensor does not answer.".into()),
                next: Some(WidgetAction {
                    label: "Ask again".into(),
                    action: Action::Again,
                }),
            },
            Tile::Energy => return None,
        })
    }

    fn draw(&self, id: &PlacementId, _: &Tile, value: &Value, _: &mut Window, cx: &mut App) -> AnyElement {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let muted = |s: SharedString| text(t.text.label).text_color(t.colors.text_muted).child(s);
        match value {
            Value::Line(now, unit, line) => {
                let line = Sparkline::new(SharedString::from(format!("line-{id}")), "The last minute", line.clone(), 60).area();
                column(t.space.s2)
                    .size_full()
                    .child(hero(region.number(*now, 0), unit, cx))
                    .child(div().flex_1().min_h(px(24.0)).child(line))
                    .into_any_element()
            }
            Value::Bytes(used, all) => {
                let size = |bytes| region.size(bytes, Thousand::Storage);
                let of = format!("of {}", size(*all));
                column(t.space.s1)
                    .child(text(t.text.display).font_weight(FontWeight::SEMIBOLD).child(size(*used)))
                    .child(muted(of.into()))
                    .into_any_element()
            }
            Value::Files(files) => {
                let one = |(name, bytes): &(String, u64)| {
                    row(t.space.s2)
                        .child(div().flex_1().min_w(px(0.0)).truncate().child(name.clone()))
                        .child(muted(region.size(*bytes, Thousand::Storage).into()))
                };
                column(t.space.s1).children(files.iter().map(one)).into_any_element()
            }
            Value::Text(words) => div().child(words.clone()).into_any_element(),
        }
    }

    fn act(&mut self, action: Action, _: &mut Window, _: &mut Context<Board<Self>>) {
        // The sensor doesn't answer the next time either.
        self.stopped |= matches!(action, Action::Stop);
    }

    fn fresh(&self, kind: TileKind) -> Tile {
        match kind {
            TileKind::Processor => Tile::Processor,
            TileKind::Memory => Tile::Memory,
            TileKind::Files => Tile::Files,
            TileKind::Network => Tile::Network,
            TileKind::Alerts => Tile::Alerts,
            TileKind::Backup => Tile::Backup,
            TileKind::Temperature => Tile::Temperature,
            TileKind::Energy => Tile::Energy,
            TileKind::Note => Tile::Note { text: "A new note".into() },
        }
    }

    fn has_options(&self, kind: TileKind) -> bool {
        kind == TileKind::Note
    }
}

/// The board, and the question for the text of a note.
pub struct Overview {
    /// The widgets.
    pub board: Entity<Board<Sample>>,
}

impl Overview {
    /// The board as the person left it, with times in this zone.
    pub fn new(zone: TimeZone, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let board = cx.new(|cx| Board::kept("overview", Sample { stopped: false }, cx).in_zone(zone));
        cx.subscribe_in(&board, window, |_, board, Options(id): &Options, window, cx| {
            Self::ask(board.clone(), id.clone(), window, cx);
        })
        .detach();
        Self { board }
    }

    fn ask(board: Entity<Board<Sample>>, id: PlacementId, window: &mut Window, cx: &mut Context<Self>) {
        let now = match board.read(cx).widget(&id) {
            Some(Tile::Note { text }) => text.clone(),
            _ => return,
        };
        let asked = form(window.window_handle(), "Text of the note", "Change note", cx, |window, cx| {
            let field = cx.new(|cx| InputState::new(window, cx).default_value(now));
            field.update(cx, |field, cx| field.focus(window, cx));
            cx.new(|_| Field(field))
        });
        cx.spawn(async move |_, cx| match asked.await {
            Ok(Some(view)) => cx.update(|cx| {
                let text = view.read(cx).0.read(cx).value().to_string();
                let widget = Tile::Note { text };
                board.update(cx, |board, cx| board.edit(Edit::Replace { id, widget }, cx));
            }),
            Ok(None) => {}
            Err(e) => log::warn!("nobody could be asked for the text of a note: {e}"),
        })
        .detach();
    }
}

impl Render for Overview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        div().size_full().p(t.space.s6).bg(t.colors.bg).child(self.board.clone())
    }
}

/// A form with one field.
struct Field(Entity<InputState>);

impl Render for Field {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        div().child(Styled::h(Input::new(&self.0), t.density.control_height).bg(t.colors.surface_1))
    }
}
