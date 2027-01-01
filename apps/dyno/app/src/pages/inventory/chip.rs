//! Memory that is part of the processor's package, or soldered beside it. Of an Apple chip the system tells the name, the number of cores
//! and the memory; how the die is cut follows the name, as a picture and not as a plan.

use super::art::{Art, Pen, Rect};
use dyno_core::inventory::MemoryKind;

/// How large an Apple chip is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tier {
    Base,
    Pro,
    Max,
    /// Two of the large ones joined.
    Ultra,
}

/// "Apple M4 Pro" is the fourth generation, `Pro`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Apple {
    pub generation: u32,
    pub tier: Tier,
}

/// Whether the name is one of an Apple chip, also of one that is newer than this table.
pub(super) fn is_apple(name: &str) -> bool {
    name.split(|c: char| !c.is_alphanumeric()).any(|w| w.eq_ignore_ascii_case("apple"))
}

pub(super) fn apple(name: &str) -> Option<Apple> {
    let words: Vec<String> = name.split_whitespace().map(str::to_lowercase).collect();
    let mut from = words.iter().skip_while(|w| *w != "apple").skip(1);
    let number = from.next()?.strip_prefix('m')?;
    if number.len() > 2 {
        return None;
    }
    let tier = match from.next().map(String::as_str) {
        Some("pro") => Tier::Pro,
        Some("max") => Tier::Max,
        Some("ultra") => Tier::Ultra,
        _ => Tier::Base,
    };
    // conformance: dropped-error — a name without a number is no chip that is known here
    let generation = number.parse().ok()?;
    Some(Apple { generation, tier })
}

/// How many of the cores are fast ones and how many are efficient ones. None when this isn't known, or doesn't fit the number of cores.
pub(super) fn split(chip: Option<Apple>, cores: u32) -> Option<(u32, u32)> {
    let Apple { generation, tier } = chip?;
    let efficient = match (tier, generation) {
        (Tier::Pro | Tier::Max, 1) => 2,
        (Tier::Base, 4..) | (Tier::Pro, 3) => 6,
        (Tier::Base | Tier::Pro | Tier::Max, _) | (Tier::Ultra, 1) => 4,
        (Tier::Ultra, _) => 8,
    };
    (cores > efficient).then(|| (cores - efficient, efficient))
}

/// What a line of the legend is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Processor,
    Graphics,
    Neural,
    Memory,
}

impl Part {
    /// Its colour in the drawing.
    pub fn color(self) -> u32 {
        match self {
            Self::Processor => 0x5b82b0,
            Self::Graphics => 0x4f9a8a,
            Self::Neural => 0x9a82b8,
            Self::Memory => 0x2c3037,
        }
    }
}

/// The drawing, and what is in it.
pub(super) struct Package {
    pub art: Art,
    pub legend: Vec<(Part, &'static str, String)>,
}

struct Size {
    w: f32,
    h: f32,
    gpu: u32,
    gpu_share: f32,
    memory: usize,
}

fn size(tier: Tier) -> Size {
    let of = |w, h, gpu, gpu_share, memory| Size {
        w,
        h,
        gpu,
        gpu_share,
        memory,
    };
    match tier {
        Tier::Base => of(132.0, 100.0, 10, 0.5, 2),
        Tier::Pro => of(152.0, 112.0, 20, 0.56, 2),
        Tier::Max => of(184.0, 124.0, 32, 0.62, 4),
        Tier::Ultra => of(150.0, 124.0, 32, 0.62, 8),
    }
}

/// `count` cells in rows, as square as they can be.
pub(super) fn cells(r: Rect, count: u32) -> Vec<Rect> {
    const GAP: f32 = 2.0;
    let inner = r.inside(3.0);
    if count == 0 || inner.w <= 0.0 || inner.h <= 0.0 {
        return Vec::new();
    }
    let columns = (count as f32 * inner.w / inner.h).sqrt().round().clamp(1.0, count as f32) as u32;
    let rows = count.div_ceil(columns);
    let one = |room: f32, n: u32| (room - GAP * (n - 1) as f32) / n as f32;
    let (w, h) = (one(inner.w, columns), one(inner.h, rows));
    let cell = |n: u32| {
        let (column, row) = ((n % columns) as f32, (n / columns) as f32);
        Rect::new(inner.x + column * (w + GAP), inner.y + row * (h + GAP), w, h)
    };
    (0..count).map(cell).collect()
}

/// The processor cores above, a strip that joins all, and below the graphics, the neural engine and the rest.
fn die(pen: &mut Pen, at: Rect, tier: Tier, split: Option<(u32, u32)>, cores: u32) {
    const GAP: f32 = 4.0;
    const STRIP: f32 = 8.0;
    let size = size(tier);
    pen.made_of("die", "die", at, 4.0);
    let mut region = |name: &str, r: Rect, count: u32| {
        pen.rect(&format!("region-{name}"), r, 2.0);
        for cell in cells(r, count) {
            pen.rect(&format!("cell-{name}"), cell, 1.0);
        }
    };
    let inner = at.inside(6.0);
    let above = ((inner.h - STRIP - 2.0 * GAP) * 0.42).round();
    let below = inner.h - above - STRIP - 2.0 * GAP;
    let io = (inner.w * 0.14).round();
    let cpu = inner.w - io - 2.0 * GAP;
    let dies = if tier == Tier::Ultra { 2 } else { 1 };
    match split {
        Some((fast, efficient)) => {
            let (fast, efficient) = (fast.div_ceil(dies), efficient.div_ceil(dies));
            let w = (cpu * fast as f32 / (fast as f32 + efficient as f32 * 0.6)).round();
            region("cpu", Rect::new(inner.x, inner.y, w, above), fast);
            region("eff", Rect::new(inner.x + w + GAP, inner.y, cpu - w, above), efficient);
        }
        None => region("cpu", Rect::new(inner.x, inner.y, cpu + GAP, above), cores.div_ceil(dies).max(1)),
    }
    region("io", Rect::new(inner.x + cpu + 2.0 * GAP, inner.y, io, above), 0);
    region("fabric", Rect::new(inner.x, inner.y + above + GAP, inner.w, STRIP), 0);
    let y = inner.y + above + STRIP + 2.0 * GAP;
    let room = inner.w - 2.0 * GAP;
    let (gpu, npu) = ((room * size.gpu_share).round(), (room * 0.22).round());
    region("gpu", Rect::new(inner.x, y, gpu, below), size.gpu);
    region("npu", Rect::new(inner.x + gpu + GAP, y, npu, below), 16);
    region("io", Rect::new(inner.x + gpu + npu + 2.0 * GAP, y, room - gpu - npu, below), 0);
}

/// `count` parts below each other that fill `r`.
fn stack(r: Rect, count: usize, gap: f32) -> impl Iterator<Item = Rect> {
    let each = (r.h + gap) / count.max(1) as f32;
    (0..count).map(move |n| Rect::new(r.x, r.y + n as f32 * each, r.w, each - gap))
}

/// Tiny parts along the upper and the lower edge.
fn edge_parts(pen: &mut Pen, width: f32, height: f32, pad: f32, from_edge: f32) {
    for y in [from_edge, height - from_edge - 3.0] {
        for n in 0..((width - 2.0 * pad) / 14.0) as usize {
            pen.rect("passive", Rect::new(pad + 14.0 * n as f32, y, 6.0, 3.0), 0.75);
        }
    }
}

/// The die of an Apple chip with its memory beside it. `memory` is its size in words.
pub(super) fn apple_package(name: &str, cores: Option<u32>, memory: &str, kind: MemoryKind) -> Package {
    const PAD: f32 = 24.0;
    const BESIDE: f32 = 14.0;
    const MEMORY: f32 = 52.0;
    let chip = apple(name);
    let tier = chip.map_or(Tier::Base, |c| c.tier);
    let split = cores.and_then(|cores| split(chip, cores));
    let size = size(tier);
    let (dies, bridge) = if tier == Tier::Ultra { (2, 10.0) } else { (1, 0.0) };
    let block = size.w * dies as f32 + bridge;
    let sides = if matches!(tier, Tier::Max | Tier::Ultra) { 2 } else { 1 };
    let content = block + (BESIDE + MEMORY) * sides as f32;
    let (width, height) = (content + 2.0 * PAD, size.h + 2.0 * PAD);
    let first = PAD + if sides == 2 { MEMORY + BESIDE } else { 0.0 };

    let mut pen = Pen::default();
    pen.made_of("sub", "substrate", Rect::new(0.5, 0.5, width - 1.0, height - 1.0), 12.0);
    pen.rect("inset", Rect::new(4.5, 4.5, width - 9.0, height - 9.0), 9.0);
    edge_parts(&mut pen, width, height, PAD, 9.0);
    pen.rect("ring", Rect::new(PAD, PAD, content, size.h).inside(-8.0), 8.0);
    let each = size.memory / sides;
    let gap = if each > 2 { 5.0 } else { 8.0 };
    let beside = |x: f32, count: usize| stack(Rect::new(x, PAD, MEMORY, size.h), count, gap);
    let left = beside(PAD, if sides == 2 { each } else { 0 });
    for m in left.chain(beside(first + block + BESIDE, each)) {
        pen.rect("memsub", m.inside(-3.0), 6.0);
        pen.made_of("pkg", "chip", m, 4.0);
        pen.rect("memlid", m.inside(3.0), 2.5);
        pen.rect("mark", m.inside(7.0), 1.5);
        pen.circle("dot", m.x + 10.0, m.y + 10.0, 1.25);
    }
    for n in 0..dies {
        let at = Rect::new(first + n as f32 * (size.w + bridge), PAD, size.w, size.h);
        die(&mut pen, at, tier, split, cores.unwrap_or(1));
    }
    if dies == 2 {
        let middle = PAD + size.h / 2.0;
        pen.rect("bridge", Rect::new(first + size.w - 2.0, middle - 14.0, 14.0, 28.0), 2.0);
    }
    let cores = match (cores, split) {
        (Some(cores), Some((fast, efficient))) => format!("{cores} cores: {fast} performance, {efficient} efficiency"),
        (Some(cores), None) => format!("{cores} cores"),
        (None, _) => "The number of cores is not known".into(),
    };
    let memory = format!("{memory} {} in {} packages", kind.label(), size.memory);
    Package {
        art: pen.finish(width, height),
        legend: vec![
            (Part::Processor, "CPU", cores),
            (Part::Graphics, "GPU", "Graphics, on the same die".into()),
            (Part::Neural, "Neural Engine", "Machine-learning accelerator".into()),
            (Part::Memory, "Unified memory", memory),
        ],
    }
}

/// The processor of a laptop with the memory that is soldered beside it: one package for each 4 GB, between 2 and 8.
pub(super) fn soldered(bytes: u64, memory: &str, kind: MemoryKind) -> Package {
    const PAD: f32 = 28.0;
    const CHIP: f32 = 96.0;
    const HEIGHT: f32 = 188.0;
    const BETWEEN: f32 = 14.0;
    const PACKAGE: (f32, f32) = (56.0, 36.0);
    let count = (bytes.saturating_add(2 << 30) / (4 << 30)).clamp(2, 8) as usize;
    let columns = count.div_ceil(2);
    let width = 2.0 * PAD + CHIP + 20.0 + columns as f32 * (PACKAGE.0 + BETWEEN) - BETWEEN;
    let mut pen = Pen::default();
    pen.made_of("pcb", "pcb", Rect::new(0.5, 0.5, width - 1.0, HEIGHT - 1.0), 12.0);
    pen.rect("inset", Rect::new(4.5, 4.5, width - 9.0, HEIGHT - 9.0), 9.0);
    edge_parts(&mut pen, width, HEIGHT, PAD, 12.0);
    for column in 0..columns {
        let here = (count - 2 * column).min(2);
        let high = here as f32 * (PACKAGE.1 + BETWEEN) - BETWEEN;
        let x = PAD + CHIP + 20.0 + column as f32 * (PACKAGE.0 + BETWEEN);
        for m in stack(Rect::new(x, (HEIGHT - high) / 2.0, PACKAGE.0, high), here, BETWEEN) {
            pen.rect("silk", m.inside(-5.0), 3.0);
            pen.rect("balls", m.inside(-2.0), 4.0);
            pen.made_of("pkg", "chip", m, 3.0);
            pen.rect("mark", m.inside(5.0), 1.5);
            pen.circle("dot", m.x + 7.0, m.y + 7.0, 1.25);
        }
    }
    let chip = Rect::new(PAD, (HEIGHT - CHIP) / 2.0, CHIP, CHIP);
    pen.rect("silk", chip.inside(-6.0), 4.0);
    pen.rect("balls", chip.inside(-3.0), 6.0);
    pen.made_of("pkg", "chip", chip, 5.0);
    pen.made_of("metal", "lid", chip.inside(12.0), 4.0);
    pen.path("pin", None, &format!("M{} {}h8l-8 8z", chip.x + 3.0, chip.y + 3.0));
    let memory = format!("{memory} {} in {count} packages, soldered", kind.label());
    Package {
        art: pen.finish(width, HEIGHT),
        legend: vec![
            (Part::Processor, "Processor", "Soldered SoC package".into()),
            (Part::Memory, "Memory", memory),
        ],
    }
}
