//! The drawings of memory modules, processors and drives, as SVG. The materials are physical (a green board, graphite packages, gold
//! contacts) and stay recognisable in the dark and in the light. Only numbers and words of our own go into a drawing.

use super::model::Drive;
use dyno_core::inventory::MemoryKind;
use gpui::theme::Scheme;
use gpui::{Image, ImageFormat};
use std::fmt::Write;
use std::sync::Arc;

/// A drawing and its size.
#[derive(Debug, Clone)]
pub(in crate::pages) struct Art {
    pub width: f32,
    pub height: f32,
    /// What is inside of the picture.
    pub inside: String,
}

impl Art {
    /// The picture for this scheme, sharp up to this many times its size.
    pub fn picture(&self, scheme: Scheme, times: f32) -> Arc<Image> {
        Arc::new(Image::from_bytes(ImageFormat::Svg, self.svg(scheme, times).into_bytes()))
    }

    pub fn svg(&self, scheme: Scheme, times: f32) -> String {
        let (w, h) = (self.width, self.height);
        let mut style = STYLE.to_owned();
        for (name, light, dark) in COLORS {
            let color = if scheme == Scheme::Dark { dark } else { light };
            style = style.replace(&format!("${name};"), &format!("{color};"));
        }
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {w} {h}\"><style>{style}</style>{DEFS}{}</svg>",
            w * times,
            h * times,
            self.inside
        )
    }
}

/// Each colour in the light and in the dark.
pub(super) const COLORS: [(&str, &str, &str); 42] = [
    ("pcb-a", "#21705a", "#1f614c"),
    ("pcb-b", "#175040", "#14463a"),
    ("pcb-edge", "#37977a", "#2f8068"),
    ("pcb-inner", "#2d8168", "#286e58"),
    ("pcb-trace", "#52b093", "#49a083"),
    ("pcb-pad", "#8fd1b8", "#6fb89c"),
    ("pkg-a", "#2c3037", "#2c3037"),
    ("pkg-b", "#1a1c20", "#1a1c20"),
    ("pkg-edge", "#4a515c", "#4a515c"),
    ("pkg-mark", "#7d8593", "#7d8593"),
    ("passive", "#b9bfc9", "#b9bfc9"),
    ("gold-a", "#ecd28a", "#ecd28a"),
    ("gold-b", "#b88d33", "#b88d33"),
    ("gold-gap", "#6e5420", "#6e5420"),
    ("socket-a", "#d3d8e1", "#343a44"),
    ("socket-b", "#b4bbc7", "#22262d"),
    ("socket-edge", "#9ea6b4", "#4a515d"),
    ("groove", "#6f7787", "#0a0b0d"),
    ("latch", "#eef0f4", "#4a515d"),
    ("latch-edge", "#8f98a8", "#6a7280"),
    ("ghost", "#aab1bf", "#3a414c"),
    ("ghost-fill", "#e5e8ee", "#14171b"),
    ("hole", "#f8f9fb", "#07080a"),
    ("hole-ring", "#b9bfca", "#2b3038"),
    ("substrate-a", "#3d4f4b", "#2a3836"),
    ("substrate-b", "#2b3a37", "#1b2624"),
    ("substrate-edge", "#5d726c", "#435651"),
    ("lid-ring", "#7d918b", "#566b65"),
    ("die-a", "#4b5666", "#404a59"),
    ("die-b", "#363f4c", "#2d3541"),
    ("die-edge", "#7c8798", "#7c8798"),
    ("cpu", "#5b82b0", "#5b82b0"),
    ("eff", "#7d9fc6", "#7d9fc6"),
    ("gpu", "#4f9a8a", "#4f9a8a"),
    ("npu", "#9a82b8", "#9a82b8"),
    ("fabric", "#556072", "#556072"),
    ("io", "#485160", "#485160"),
    ("metal-a", "#dfe3ea", "#dfe3ea"),
    ("metal-b", "#a9b0bc", "#a9b0bc"),
    ("metal-edge", "#8a92a0", "#8a92a0"),
    ("label", "#f2f4f7", "#f2f4f7"),
    ("label-ink", "#5b6372", "#5b6372"),
];

const STYLE: &str = "\
.pcb-a{stop-color:$pcb-a;} .pcb-b{stop-color:$pcb-b;} .pkg-a{stop-color:$pkg-a;} .pkg-b{stop-color:$pkg-b;} \
.gold-a{stop-color:$gold-a;} .gold-b{stop-color:$gold-b;} .socket-a{stop-color:$socket-a;} .socket-b{stop-color:$socket-b;} \
.sub-a{stop-color:$substrate-a;} .sub-b{stop-color:$substrate-b;} .die-a{stop-color:$die-a;} .die-b{stop-color:$die-b;} \
.metal-a{stop-color:$metal-a;} .metal-b{stop-color:$metal-b;} .gap{fill:$gold-gap;fill-opacity:0.55;} \
.pcb{stroke:$pcb-edge;} .inner{fill:none;stroke:$pcb-inner;stroke-opacity:0.55;} .trace{fill:none;stroke:$pcb-trace;stroke-opacity:0.4;} \
.passive{fill:$passive;fill-opacity:0.7;} .chip{stroke:$pkg-edge;} .mark{fill:none;stroke:$pkg-mark;stroke-opacity:0.35;} \
.dot{fill:$pkg-mark;fill-opacity:0.7;} .inductor{fill:$pkg-b;stroke:$pkg-edge;} .gold{stroke:$gold-b;stroke-width:0.5;} \
.socket{stroke:$socket-edge;} .groove{fill:$groove;} .rib{fill:$socket-b;stroke:$socket-edge;} \
.arm{fill:$latch;stroke:$latch-edge;} .shine{fill:#fff;fill-opacity:0.5;} .open{opacity:0.5;} \
.ghost{fill:$ghost-fill;fill-opacity:0.5;stroke:$ghost;stroke-opacity:0.8;} .plus{fill:none;stroke:$ghost;} \
.cross{fill:none;stroke:$ghost;stroke-width:1.5;stroke-linecap:round;} \
.substrate{stroke:$substrate-edge;} .inset{fill:none;stroke:$lid-ring;stroke-opacity:0.25;} .ring{fill:none;stroke:$lid-ring;stroke-opacity:0.7;} \
.pin{fill:$gold-a;fill-opacity:0.9;} .memsub{fill:$substrate-a;fill-opacity:0.75;stroke:$substrate-edge;stroke-opacity:0.8;} \
.memlid{fill:$metal-b;fill-opacity:0.14;stroke:$metal-edge;stroke-opacity:0.45;} .die{stroke:$die-edge;stroke-opacity:0.6;} \
.region-cpu{fill:$cpu;fill-opacity:0.3;} .region-eff{fill:$eff;fill-opacity:0.25;} .region-gpu{fill:$gpu;fill-opacity:0.3;} \
.region-npu{fill:$npu;fill-opacity:0.3;} .region-fabric{fill:$fabric;fill-opacity:0.55;} .region-io{fill:$io;fill-opacity:0.7;} \
.cell-cpu{fill:$cpu;} .cell-eff{fill:$eff;} .cell-gpu{fill:$gpu;} .cell-npu{fill:$npu;} \
.bridge{fill:$io;stroke:$die-edge;stroke-opacity:0.5;} .silk{fill:none;stroke:$pcb-pad;stroke-opacity:0.5;} \
.balls{fill:none;stroke:$pcb-pad;stroke-opacity:0.7;stroke-width:2;stroke-dasharray:0.1 4;stroke-linecap:round;} \
.dark-balls{fill:none;stroke:$pkg-mark;stroke-opacity:0.8;stroke-width:2;stroke-dasharray:0.1 4;stroke-linecap:round;} \
.lid{stroke:$metal-edge;} .lid-inner{fill:none;stroke:$metal-edge;stroke-opacity:0.6;} \
.etch{fill:none;stroke:$metal-edge;stroke-opacity:0.7;} .etch-dark{fill:none;stroke:$label-ink;stroke-opacity:0.35;} \
.hole{fill:$hole;stroke:$hole-ring;} .plate{fill:$label;stroke:$metal-edge;stroke-opacity:0.6;} .screw{fill:$metal-b;stroke:$metal-edge;} \
.housing{fill:$pkg-b;stroke:$pkg-edge;} .goldpin{fill:$gold-a;} .body-inner{fill:none;stroke:$pkg-edge;stroke-opacity:0.6;}";

const DEFS: &str = "<defs>\
<linearGradient id=\"pcb\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"0\" class=\"pcb-a\"/><stop offset=\"1\" class=\"pcb-b\"/></linearGradient>\
<linearGradient id=\"pkg\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"0\" class=\"pkg-a\"/><stop offset=\"1\" class=\"pkg-b\"/></linearGradient>\
<linearGradient id=\"gold\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"0\" class=\"gold-a\"/><stop offset=\"1\" class=\"gold-b\"/></linearGradient>\
<linearGradient id=\"socket\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"0\" class=\"socket-a\"/><stop offset=\"1\" class=\"socket-b\"/></linearGradient>\
<linearGradient id=\"sub\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"0\" class=\"sub-a\"/><stop offset=\"1\" class=\"sub-b\"/></linearGradient>\
<linearGradient id=\"die\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\"><stop offset=\"0\" class=\"die-a\"/><stop offset=\"1\" class=\"die-b\"/></linearGradient>\
<linearGradient id=\"metal\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\"><stop offset=\"0\" class=\"metal-a\"/><stop offset=\"1\" class=\"metal-b\"/></linearGradient>\
<pattern id=\"fingers\" width=\"3\" height=\"8\" patternUnits=\"userSpaceOnUse\"><rect x=\"2\" width=\"1\" height=\"8\" class=\"gap\"/></pattern>\
<pattern id=\"rows\" width=\"8\" height=\"3\" patternUnits=\"userSpaceOnUse\"><rect y=\"2\" width=\"8\" height=\"1\" class=\"gap\"/></pattern>\
</defs>";

/// Where something stands in a drawing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::pages) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Smaller on each side, or larger with a number below 0.
    pub fn inside(self, by: f32) -> Self {
        Self::new(self.x + by, self.y + by, self.w - 2.0 * by, self.h - 2.0 * by)
    }
}

/// Puts one shape after the other.
#[derive(Default)]
pub(in crate::pages) struct Pen(String);

impl Pen {
    fn put(&mut self, shape: std::fmt::Arguments<'_>) {
        // Writing to a text never fails.
        let _ = self.0.write_fmt(shape);
    }

    /// A rectangle in the look of its class, with round corners.
    pub fn rect(&mut self, class: &str, r: Rect, round: f32) {
        let Rect { x, y, w, h } = r;
        self.put(format_args!(
            "<rect class=\"{class}\" x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"{round}\"/>"
        ));
    }

    /// The same, filled with one of the materials.
    pub fn made_of(&mut self, material: &str, class: &str, r: Rect, round: f32) {
        let Rect { x, y, w, h } = r;
        self.put(format_args!(
            "<rect class=\"{class}\" fill=\"url(#{material})\" x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"{round}\"/>"
        ));
    }

    pub fn circle(&mut self, class: &str, x: f32, y: f32, r: f32) {
        self.put(format_args!("<circle class=\"{class}\" cx=\"{x}\" cy=\"{y}\" r=\"{r}\"/>"));
    }

    pub fn path(&mut self, class: &str, fill: Option<&str>, d: &str) {
        let fill = fill.map(|m| format!(" fill=\"url(#{m})\"")).unwrap_or_default();
        self.put(format_args!("<path class=\"{class}\"{fill} d=\"{d}\"/>"));
    }

    /// What `draw` draws, moved and turned.
    fn moved(&mut self, how: &str, class: &str, draw: impl FnOnce(&mut Pen)) {
        self.put(format_args!("<g class=\"{class}\" transform=\"{how}\">"));
        draw(self);
        self.0.push_str("</g>");
    }

    pub fn finish(self, width: f32, height: f32) -> Art {
        Art {
            width,
            height,
            inside: self.0,
        }
    }
}

/// A part of a module, from the left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Span {
    pub x: f32,
    pub w: f32,
}

/// A module as it is drawn, from its upper left corner. The 133 mm of a DIMM are 400 wide, the 68 mm of a SO-DIMM 204.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Module {
    pub width: f32,
    /// The key in the contacts. Its place tells the generations apart.
    pub notch: Span,
    pub chips: Vec<Span>,
    chip_height: f32,
    pub spd: Span,
    /// The power chip that DDR5 has.
    pub pmic: Option<Span>,
    pub passives: Vec<f32>,
}

const MODULE_HEIGHT: f32 = 72.0;
const NOTCH_DEPTH: f32 = 7.0;
const CONTACTS: f32 = 8.0;
const MARGIN: f32 = 8.0;
const CHIPS_AT: f32 = 14.0;
/// The room for the latches on both sides, and above.
const LATCH: f32 = 24.0;
const TOP: f32 = 8.0;
const ROW: f32 = 92.0;

fn spread(from: f32, to: f32, count: usize, widest: f32) -> impl Iterator<Item = Span> {
    let pitch = (to - from) / count.max(1) as f32;
    let w = widest.min((pitch - 6.0).floor());
    (0..count).map(move |n| Span {
        x: (from + pitch * n as f32 + (pitch - w) / 2.0).round(),
        w,
    })
}

/// The parts of a module of this kind and size. How many chips it has isn't known, so it is a usual number.
pub(super) fn module(kind: MemoryKind, small: bool, bytes: u64) -> Module {
    let width: f32 = if small { 204.0 } else { 400.0 };
    let (place, place_small) = match kind {
        MemoryKind::Ddr2 => (0.53, 0.5),
        MemoryKind::Ddr3 | MemoryKind::Lpddr3 => (0.4, 0.42),
        MemoryKind::Ddr4 | MemoryKind::Lpddr4 | MemoryKind::Other | MemoryKind::Unknown => (0.46, 0.37),
        MemoryKind::Ddr5 | MemoryKind::Lpddr5 => (0.35, 0.3),
    };
    let notch = Span {
        x: (width * if small { place_small } else { place }).round(),
        w: if small { 6.0 } else { 8.0 },
    };
    let has_pmic = matches!(kind, MemoryKind::Ddr5 | MemoryKind::Lpddr5);
    let strip = match (has_pmic, small) {
        (true, false) => 60.0,
        (true, true) => 44.0,
        (false, false) => 40.0,
        (false, true) => 30.0,
    };
    let (left, right) = (notch.x - strip / 2.0, notch.x + strip / 2.0);
    let count = if small && bytes < 32 << 30 { 4 } else { 8 };
    let (room_left, room_right) = (left - MARGIN, width - MARGIN - right);
    let on_left = ((count as f32 * room_left / (room_left + room_right)).round() as usize).min(count);
    let widest = if small { 24.0 } else { 36.0 };
    let passives = (0..)
        .map(|n| MARGIN + 6.0 + 14.0 * n as f32)
        .take_while(|x| *x < width - MARGIN - 4.0)
        .filter(|x| (x - notch.x).abs() > notch.w + 4.0)
        .collect();
    Module {
        width,
        chips: spread(MARGIN, left, on_left, widest)
            .chain(spread(right, width - MARGIN, count - on_left, widest))
            .collect(),
        chip_height: if small { 26.0 } else { 28.0 },
        spd: Span {
            x: (notch.x + if has_pmic { 8.0 } else { -7.0 }).round(),
            w: 14.0,
        },
        pmic: has_pmic.then(|| Span {
            x: (notch.x - 24.0).round(),
            w: 24.0,
        }),
        passives,
        notch,
    }
}

fn draw_module(pen: &mut Pen, m: &Module) {
    let (w, h) = (m.width, MODULE_HEIGHT);
    let (x1, x2) = (m.notch.x - m.notch.w / 2.0, m.notch.x + m.notch.w / 2.0);
    let (cut1, cut2, up) = (h - 22.0, h - 14.0, h - NOTCH_DEPTH);
    let face = format!(
        "M3 0H{}A3 3 0 0 1 {w} 3V{cut1}A4 4 0 0 0 {w} {cut2}V{h}H{x2}V{up}H{x1}V{h}H0V{cut2}A4 4 0 0 0 0 {cut1}V3A3 3 0 0 1 3 0Z",
        w - 3.0
    );
    pen.path("pcb", Some("pcb"), &face);
    pen.rect("inner", Rect::new(6.5, 3.5, w - 13.0, h - CONTACTS - 10.0), 2.5);
    for x in &m.passives {
        pen.rect("passive", Rect::new(*x, h - CONTACTS - 8.0, 4.0, 2.0), 0.5);
    }
    for c in &m.chips {
        let (middle, below, end) = (c.x + c.w / 2.0, CHIPS_AT + m.chip_height, h - CONTACTS - 9.0);
        let (one, two) = (middle - 3.5, middle + 3.5);
        pen.path("trace", None, &format!("M{one} {below}V{end}M{two} {below}V{end}"));
        let chip = Rect::new(c.x, CHIPS_AT, c.w, m.chip_height);
        pen.made_of("pkg", "chip", chip, 2.5);
        pen.rect("mark", chip.inside(4.5), 1.0);
        pen.circle("dot", c.x + 4.0, CHIPS_AT + 4.0, 1.0);
    }
    pen.made_of("pkg", "chip", Rect::new(m.spd.x, CHIPS_AT + 6.0, m.spd.w, 10.0), 1.5);
    if let Some(p) = m.pmic {
        pen.made_of("pkg", "chip", Rect::new(p.x, CHIPS_AT + 2.0, p.w, 18.0), 2.0);
        pen.rect("mark", Rect::new(p.x + 4.0, CHIPS_AT + 6.0, p.w - 8.0, 10.0), 1.0);
        for x in [3.0, 14.0] {
            pen.rect("inductor", Rect::new(p.x + x, CHIPS_AT + 24.0, 8.0, 5.0), 1.0);
        }
    }
    for (from, to) in [(2.0, x1), (x2, w - 2.0)] {
        let contacts = Rect::new(from, h - CONTACTS, to - from, CONTACTS);
        pen.made_of("gold", "gold", contacts, 0.0);
        pen.made_of("fingers", "", contacts, 0.0);
    }
}

/// A socket on the board: with its module, or free, keyed as `m` is.
pub(super) fn socket(m: &Module, filled: bool) -> Art {
    let mut pen = Pen::default();
    let width = m.width + 2.0 * LATCH;
    for (x, side) in [(LATCH - 9.0, 1.0), (width - LATCH + 9.0, -1.0)] {
        let turned = if filled { 0.0 } else { -20.0 * side };
        let how = format!("translate({x} {}) rotate({turned})", TOP + 78.0);
        pen.moved(&how, if filled { "" } else { "open" }, |pen| {
            pen.rect("arm", Rect::new(-5.0, -60.0, 10.0, 64.0), 4.0);
            pen.rect("shine", Rect::new(-3.0, -52.0, 6.0, 1.0), 0.0);
            pen.circle("arm", 7.0 * side, -26.0, 3.5);
        });
    }
    pen.moved(&format!("translate({LATCH} {TOP})"), "", |pen| {
        if filled {
            draw_module(pen, m);
            return;
        }
        pen.rect("ghost", Rect::new(0.5, 0.5, m.width - 1.0, MODULE_HEIGHT - 4.0), 4.0);
        let (x, y) = (m.width / 2.0, MODULE_HEIGHT / 2.0 - 4.0);
        pen.circle("plus", x, y, 11.0);
        pen.path("cross", None, &format!("M{} {y}h9M{x} {}v9", x - 4.5, y - 4.5));
    });
    let rib = Rect::new(
        LATCH + m.notch.x - m.notch.w / 2.0 + 1.0,
        TOP + 75.0 - NOTCH_DEPTH,
        m.notch.w - 2.0,
        NOTCH_DEPTH + 1.0,
    );
    pen.made_of("socket", "socket", Rect::new(LATCH - 10.0, TOP + 69.0, m.width + 20.0, 14.0), 3.0);
    pen.rect("groove", Rect::new(LATCH - 4.0, TOP + 72.0, m.width + 8.0, 4.0), 1.5);
    pen.rect("rib", rib, 1.0);
    pen.finish(width, ROW)
}

/// The processor below its lid.
pub(in crate::pages) fn processor() -> Art {
    let mut pen = Pen::default();
    pen.made_of("pcb", "pcb", Rect::new(0.5, 0.5, 119.0, 119.0), 7.0);
    pen.path("pin", None, "M8 8 L22 8 L8 22 Z");
    for n in 0..7 {
        let at = 14.0 + 12.0 * n as f32;
        pen.rect("passive", Rect::new(at + 12.0, 8.0, 6.0, 3.0), 0.5);
        pen.rect("passive", Rect::new(at, 109.0, 6.0, 3.0), 0.5);
        pen.rect("passive", Rect::new(8.0, at + 16.0, 3.0, 6.0), 0.5);
        pen.rect("passive", Rect::new(109.0, at, 3.0, 6.0), 0.5);
    }
    pen.made_of("metal", "lid", Rect::new(20.5, 20.5, 79.0, 79.0), 6.0);
    pen.rect("lid-inner", Rect::new(28.5, 28.5, 63.0, 63.0), 3.0);
    pen.path("etch", None, "M38 52H82M38 60H82M38 68H66");
    pen.path("etch", None, "M20.5 34 L34 20.5");
    pen.finish(120.0, 120.0)
}

fn package(pen: &mut Pen, r: Rect) {
    pen.made_of("pkg", "chip", r, 3.0);
    pen.rect("mark", r.inside(5.0), 1.0);
}

/// How many flash chips a stick of this size shows. The system doesn't say it.
pub(super) fn flash_chips(bytes: u64) -> usize {
    match bytes >> 30 {
        0..=280 => 1,
        281..=1100 => 2,
        _ => 3,
    }
}

/// A drive, in the look of its kind.
pub(in crate::pages) fn drive(kind: Drive, bytes: u64) -> Art {
    let mut pen = Pen::default();
    let (width, height) = match kind {
        Drive::Nvme => {
            let face = "M6 8H282A4 4 0 0 1 286 12V34A4 4 0 0 0 286 42V64A4 4 0 0 1 282 68H6A4 4 0 0 1 2 64V47H10V41H2V12A4 4 0 0 1 6 8Z";
            pen.path("pcb", Some("pcb"), face);
            for contacts in [Rect::new(2.5, 12.0, 12.0, 29.0), Rect::new(2.5, 47.0, 12.0, 17.0)] {
                pen.made_of("gold", "gold", contacts, 0.0);
                pen.made_of("rows", "", contacts, 0.0);
            }
            package(&mut pen, Rect::new(40.0, 20.0, 40.0, 36.0));
            pen.made_of("pkg", "chip", Rect::new(94.0, 26.0, 26.0, 24.0), 2.5);
            for n in 0..flash_chips(bytes) {
                let x = 130.0 + 50.0 * n as f32;
                package(&mut pen, Rect::new(x, 18.0, 44.0, 40.0));
                pen.circle("dot", x + 5.0, 23.0, 1.2);
            }
            for n in 0..7 {
                pen.rect("passive", Rect::new(22.0 + 5.0 * n as f32, 14.0, 3.0, 2.0), 0.0);
            }
            pen.circle("hole", 286.0, 38.0, 3.0);
            (288.0, 76.0)
        }
        Drive::Sata => {
            pen.made_of("metal", "lid", Rect::new(0.5, 0.5, 239.0, 159.0), 9.0);
            pen.rect("plate", Rect::new(14.5, 14.5, 150.0, 131.0), 5.0);
            pen.path("etch-dark", None, "M30 40H148M30 54H148M30 68H112");
            for (x, y) in [(8.0, 24.0), (224.0, 24.0), (8.0, 136.0), (232.0, 152.0)] {
                pen.circle("screw", x, y, 2.5);
            }
            pen.rect("housing", Rect::new(176.0, 118.0, 58.0, 28.0), 3.0);
            pen.rect("housing", Rect::new(176.0, 84.0, 24.0, 26.0), 3.0);
            for n in 0..7 {
                pen.rect("goldpin", Rect::new(180.0 + 7.0 * n as f32, 124.0, 3.0, 16.0), 0.0);
                pen.rect("goldpin", Rect::new(178.0 + 3.0 * n as f32, 89.0, 2.0, 16.0), 0.0);
            }
            (240.0, 160.0)
        }
        Drive::Soldered => {
            pen.made_of("sub", "substrate", Rect::new(0.5, 0.5, 199.0, 99.0), 8.0);
            pen.rect("ring", Rect::new(10.5, 10.5, 179.0, 79.0), 5.0);
            for (x, w) in [(24.0, 48.0), (88.0, 38.0), (138.0, 38.0)] {
                let chip = Rect::new(x, 24.0, w, 52.0);
                package(&mut pen, chip);
                pen.rect("dark-balls", chip.inside(-3.0), 5.0);
            }
            (200.0, 100.0)
        }
        Drive::Removable => {
            pen.rect("housing", Rect::new(0.5, 12.5, 64.0, 39.0), 3.0);
            pen.made_of("metal", "lid", Rect::new(8.5, 18.5, 52.0, 27.0), 1.5);
            for x in [22.0, 40.0] {
                pen.rect("hole", Rect::new(x, 28.0, 6.0, 8.0), 1.0);
            }
            pen.made_of("pkg", "chip", Rect::new(64.5, 2.5, 120.0, 59.0), 12.0);
            pen.rect("body-inner", Rect::new(72.5, 8.5, 96.0, 47.0), 8.0);
            pen.circle("hole", 176.0, 32.0, 4.0);
            (186.0, 64.0)
        }
    };
    pen.finish(width, height)
}
