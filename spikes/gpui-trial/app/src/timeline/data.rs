//! Made-up runs of 500 instances over twelve hours, the same on every start, and what the timeline asks of them.

/// 22 Oct 2026, 06:00 UTC.
pub const FROM: f64 = 1_792_648_800_000.0;
pub const TO: f64 = FROM + 12.0 * 3_600_000.0;
pub const LANES: usize = 500;
pub const SERIES: [&str; 8] = [
    "CPU",
    "Memory",
    "Disk queue",
    "Requests",
    "Errors",
    "Threads",
    "GC pauses",
    "Network",
];
pub const BUCKETS: usize = 2000;

/// What a marker stands for, the least important first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mark {
    Warning,
    Error,
    Exception,
    Crash,
}

impl Mark {
    pub const ALL: [Mark; 4] = [Mark::Warning, Mark::Error, Mark::Exception, Mark::Crash];
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Event {
    pub at: f64,
    pub mark: Mark,
}

pub struct Lane {
    pub name: String,
    /// When its process ran.
    pub from: f64,
    pub to: f64,
    /// The times of all log lines.
    pub lines: Vec<f64>,
    /// What gets a marker, in the order of time.
    pub events: Vec<Event>,
}

pub struct Data {
    pub lanes: Vec<Lane>,
    /// All lines without a marker, then the marked ones by kind; each in the order of time.
    pub all: [Vec<f64>; 5],
    /// 0 to 1, one value per bucket.
    pub series: Vec<Vec<f32>>,
}

/// SplitMix64: enough for made-up data, and the same everywhere.
pub struct Dice(pub u64);

impl Dice {
    pub fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// 0 to 1.
    pub fn part(&mut self) -> f64 {
        (self.roll() >> 11) as f64 / (1u64 << 53) as f64
    }
}

impl Data {
    pub fn new() -> Self {
        let mut dice = Dice(20_261_022);
        let services = ["OrderService", "Gateway", "InventorySync", "Billing", "Search", "Mailer", "Reports"];
        let lanes: Vec<Lane> = (0..LANES)
            .map(|i| {
                let from = if i % 3 == 0 { FROM } else { FROM + dice.part() * 3.0 * 3_600_000.0 };
                let to = if i % 4 == 0 { TO - dice.part() * 4.0 * 3_600_000.0 } else { TO };
                let mut lines: Vec<f64> = (0..240).map(|_| from + dice.part() * (to - from)).collect();
                lines.sort_by(f64::total_cmp);
                let mut events: Vec<Event> = (0..60)
                    .map(|_| {
                        // Half of them come close together, as after a fault.
                        let near = if dice.roll().is_multiple_of(2) { 0.05 } else { 1.0 };
                        let at = from + (0.6 + (dice.part() - 0.6) * near) * (to - from);
                        let mark = match dice.roll() % 20 {
                            0..=11 => Mark::Warning,
                            12..=16 => Mark::Error,
                            _ => Mark::Exception,
                        };
                        Event { at, mark }
                    })
                    .collect();
                if to < TO {
                    events.push(Event { at: to, mark: Mark::Crash });
                }
                events.sort_by(|a, b| a.at.total_cmp(&b.at));
                let name = format!("{} · WEB{:02} · {}", services[i % services.len()], i % 24 + 1, 1000 + i * 37 % 9000);
                Lane {
                    name,
                    from,
                    to,
                    lines,
                    events,
                }
            })
            .collect();
        let mut all: [Vec<f64>; 5] = Default::default();
        for lane in &lanes {
            all[0].extend(&lane.lines);
            for e in &lane.events {
                all[1 + e.mark as usize].push(e.at);
            }
        }
        all.iter_mut().for_each(|t| t.sort_by(f64::total_cmp));
        let series = (0..SERIES.len())
            .map(|s| {
                let mut v = 0.2 + 0.08 * s as f64;
                (0..BUCKETS)
                    .map(|i| {
                        let wave = 0.15 * (i as f64 / (90.0 + 40.0 * s as f64)).sin();
                        v = (v + (dice.part() - 0.5) * 0.06).clamp(0.05, 0.8);
                        (v + wave).clamp(0.0, 1.0) as f32
                    })
                    .collect()
            })
            .collect();
        Self { lanes, all, series }
    }

    /// The middle of a bucket of the series.
    pub fn bucket_time(i: usize) -> f64 {
        FROM + (i as f64 + 0.5) * (TO - FROM) / BUCKETS as f64
    }

    /// The bucket a time is in.
    pub fn bucket_at(at: f64) -> usize {
        (((at - FROM) / (TO - FROM) * BUCKETS as f64).max(0.0) as usize).min(BUCKETS - 1)
    }
}

impl Default for Data {
    fn default() -> Self {
        Self::new()
    }
}

/// How many of the sorted `times` are from `from` up to, without, `to`.
pub fn count(times: &[f64], from: f64, to: f64) -> usize {
    times.partition_point(|t| *t < to) - times.partition_point(|t| *t < from)
}
