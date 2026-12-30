//! What the dashboard shows of the readings.

use dyno_core::metrics::SystemSample;
use gpui::number::{Region, Thousand};

/// One number and what it means.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Figure {
    pub title: &'static str,
    pub value: String,
    pub note: String,
}

pub(super) fn figures(sample: &SystemSample, region: &Region) -> [Figure; 2] {
    let percent = |value: f32| format!("{} %", region.number(value.into(), 0));
    let size = |bytes| region.size(bytes, Thousand::Memory);
    [
        Figure {
            title: "Processor",
            value: percent(sample.cpu.total),
            note: "of all cores".into(),
        },
        Figure {
            title: "Memory",
            value: percent(sample.memory_percent()),
            note: format!("{} of {}", size(sample.memory.used), size(sample.memory.total)),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_figures_are_written_as_the_region_writes_them() {
        let mut sample = dyno_platform::fake::quiet_sample(dyno_core::time::Timestamp(1));
        sample.cpu.total = 34.4;
        (sample.memory.used, sample.memory.total) = (2 << 30, 8 << 30);
        let figures = figures(&sample, &Region::new("en-GB").unwrap());
        let seen: Vec<_> = figures.iter().map(|f| format!("{}: {}, {}", f.title, f.value, f.note)).collect();
        assert_eq!(seen, ["Processor: 34 %, of all cores", "Memory: 25 %, 2\u{a0}GB of 8\u{a0}GB"]);
    }
}
