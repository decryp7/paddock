//! What was measured, as a picture, in the materials of the Inventory.

use crate::pages::inventory::art::{drive, processor, Art, Pen, Rect};
use crate::pages::inventory::Drive;
use dyno_core::bench::BenchKind;

pub(super) fn picture(kind: BenchKind) -> Art {
    match kind {
        BenchKind::Cpu => processor(),
        BenchKind::Disk => drive(Drive::Nvme, 0),
        BenchKind::Memory => memory(),
        BenchKind::Gpu => graphics(),
    }
}

fn contacts(pen: &mut Pen, y: f32, from: f32, count: usize, key: std::ops::Range<usize>) {
    for n in (0..count).filter(|n| !key.contains(n)) {
        pen.made_of("gold", "gold", Rect::new(from + 6.0 * n as f32, y, 3.4, 11.0), 0.5);
    }
}

fn memory() -> Art {
    let mut pen = Pen::default();
    pen.made_of("pcb", "pcb", Rect::new(0.5, 0.5, 239.0, 56.0), 4.0);
    for n in 0..4 {
        let x = 14.0 + 54.0 * n as f32;
        pen.made_of("pkg", "chip", Rect::new(x, 10.0, 44.0, 30.0), 2.0);
        pen.path("mark", None, &format!("M{} 20h32M{} 28h24", x + 6.0, x + 6.0));
    }
    contacts(&mut pen, 57.0, 4.0, 39, 18..21);
    pen.finish(240.0, 70.0)
}

fn graphics() -> Art {
    let mut pen = Pen::default();
    pen.made_of("pcb", "pcb", Rect::new(0.5, 0.5, 239.0, 70.0), 5.0);
    pen.made_of("metal", "lid", Rect::new(22.5, 8.5, 150.0, 54.0), 4.0);
    for n in 0..14 {
        pen.path("etch", None, &format!("M{} 14v42", 34 + 10 * n));
    }
    pen.circle("housing", 206.0, 35.0, 24.0);
    pen.path("ring", None, "M206 11V29M206 59V41M182 35H200M230 35H212");
    pen.circle("screw", 206.0, 35.0, 6.0);
    contacts(&mut pen, 71.0, 12.0, 28, 9..11);
    pen.finish(240.0, 84.0)
}
