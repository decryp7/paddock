//! Fifty million made-up log rows. Nothing is stored: a row is made from its number, the same one every time.

use crate::dyno::format::date;
use crate::timeline::data::Dice;
use std::fmt::Write;

/// The rows there are before the live ones come.
pub const STORED: u64 = 50_000_000;
/// New rows each second while the page is live.
pub const PER_SECOND: u64 = 1_000;
/// 22 Oct 2026, 14:30 UTC: the first live row.
const LIVE_FROM: i64 = 1_792_679_400_000;
/// The time between two stored rows, ms.
const APART: i64 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warning,
    Error,
}

const INSTANCES: [&str; 6] = [
    "OrderService · WEB01 · 3312",
    "OrderService · WEB02 · 4120",
    "OrderService.Worker · WORKER01 · 2208",
    "Gateway · GATEWAY · 1880",
    "InventorySync · SYNC01 · 900",
    "Billing · WEB02 · 5016",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub number: u64,
    pub at: i64,
    pub level: Level,
    pub instance: &'static str,
    dice: u64,
}

pub fn row(number: u64) -> Row {
    let dice = Dice(number).roll();
    let at = if number < STORED {
        LIVE_FROM - (STORED - number) as i64 * APART + (dice % APART as u64) as i64
    } else {
        LIVE_FROM + ((number - STORED) * 1000 / PER_SECOND) as i64
    };
    Row {
        number,
        at,
        level: match (dice >> 8) % 100 {
            0..=11 => Level::Debug,
            12..=95 => Level::Info,
            96..=98 => Level::Warning,
            _ => Level::Error,
        },
        instance: INSTANCES[(dice >> 16) as usize % INSTANCES.len()],
        dice,
    }
}

impl Row {
    /// Adds the row's message to `out`.
    pub fn write_message(&self, out: &mut String) {
        let (order, ms) = (80_000 + (self.dice >> 24) % 20_000, 1 + (self.dice >> 40) % 900);
        // Writing to a String cannot fail.
        let _ = match (self.level, (self.dice >> 52) % 3) {
            (Level::Debug, _) => write!(out, "Cache miss for order:{order}"),
            (Level::Info, 0) => write!(out, "HTTP GET /api/orders/{order} responded 200 in {ms} ms"),
            (Level::Info, 1) => write!(out, "HTTP POST /api/orders/{order} responded 201 in {ms} ms"),
            (Level::Info, _) => write!(out, "Outbox dispatched {} messages in {ms} ms", order % 50),
            (Level::Warning, _) => write!(out, "Slow query on orders took {} ms for order:{order}", ms + 900),
            (Level::Error, _) => write!(out, "Payment for order:{order} timed out after {} ms", ms + 5000),
        };
    }

    pub fn message(&self) -> String {
        let mut s = String::new();
        self.write_message(&mut s);
        s
    }

    /// `22 Oct 14:30:00.250`.
    pub fn time(&self) -> String {
        format!("{} {}", date(self.at), crate::dyno::format::clock_fine(self.at, 1))
    }

    /// One line of a compact JSON log (CLEF), so that another program can show the same rows.
    pub fn clef(&self) -> String {
        let level = match self.level {
            Level::Debug => ",\"@l\":\"Debug\"",
            Level::Info => "",
            Level::Warning => ",\"@l\":\"Warning\"",
            Level::Error => ",\"@l\":\"Error\"",
        };
        let day = self.at.div_euclid(86_400_000) * 86_400_000;
        // The rows span about two weeks of one month: 8 to 22 October 2026.
        let days = 22 - (1_792_627_200_000 - day) / 86_400_000;
        let clock = crate::dyno::format::clock_fine(self.at, 1);
        format!(
            "{{\"@t\":\"2026-10-{days:02}T{clock}Z\",\"@m\":\"{}\"{level},\"Instance\":\"{}\",\"Row\":{}}}",
            self.message(),
            self.instance,
            self.number
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_in_the_order_of_time_and_always_the_same() {
        for from in [0, 25_000_000, STORED - 500] {
            for n in from..from + 1000 {
                assert!(row(n).at <= row(n + 1).at, "{n}");
                assert_eq!(row(n), row(n));
            }
        }
        assert_eq!(row(STORED).time(), "22 Oct 14:30:00.000");
        assert!(row(0).clef().starts_with("{\"@t\":\"2026-10-08T"), "{}", row(0).clef());
    }
}
