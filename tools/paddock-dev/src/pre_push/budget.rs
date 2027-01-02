//! The push gate's timing vocabulary: how long a row waited and ran, and when `run` ends one that hangs. A row is bounded by its own cap
//! ([`crate::run_step::ROW_CAP`]); no total is shared by the rows of a push (2026-11-21, ADR 0102 amendment). Pure.

use std::time::Duration;

/// How long one step waited and ran.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Timing {
    /// Seconds it waited for a build folder that another run of this checkout used.
    pub queued: f64,
    /// Seconds the command ran.
    pub ran: f64,
}

/// The longest quiet gap of a passed step, in seconds, per long row kind, over every passed step on record (one Mac, 2026-11-14 to
/// 2026-11-27: clippy 844 steps, clippy-windows 352, conformance-tests 592, member-audits 201, tests 123). It is the longest time
/// between two progress events, so an upper bound of the time with no output and no CPU that `run --stall` counts. Measured in November
/// from a file that is gone since 2156; the numbers stay until somebody measures again. The limit of each kind is [`HANG_LIMITS`].
pub const HANG_MEASURED_GAP_SECS: [(&str, f64); 5] = [
    ("clippy", 230.1),
    ("clippy-windows", 291.0),
    ("conformance-tests", 294.8),
    ("member-audits", 113.1),
    ("tests", 291.5),
];

/// The time a long row may show no output and use no CPU before `run --stall` ends it (exit 81). A hang detector, never a speed
/// limit (ER-12): at least three times the longest gap measured for the kind ([`HANG_MEASURED_GAP_SECS`]), in whole 5-minute steps, so
/// a healthy row never gets near it, and a hung one (the local sccache server, 2026-11-27) costs 10 to 15 minutes, not the 60-minute row cap.
pub const HANG_LIMITS: [(&str, Duration); 6] = [
    ("clippy", Duration::from_secs(900)),
    // Not measured by itself: it is the kit's `clippy` once more, with fewer features.
    ("clippy-default", Duration::from_secs(900)),
    ("clippy-windows", Duration::from_secs(900)),
    ("conformance-tests", Duration::from_secs(900)),
    ("member-audits", Duration::from_secs(600)),
    ("tests", Duration::from_secs(900)),
];

/// The hang limit of a row kind (the first word of its id), or `None` for a short row or one with no measured gap.
pub fn hang_limit(kind: &str) -> Option<Duration> {
    HANG_LIMITS.iter().find(|(k, _)| *k == kind).map(|(_, d)| *d)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every long heavy row kind has a hang limit that is a wide multiple of the longest quiet gap measured for it; a short row has none.
    #[test]
    fn the_long_rows_have_a_hang_limit_wider_than_their_measured_gap() {
        for (kind, longest) in HANG_MEASURED_GAP_SECS {
            let limit = hang_limit(kind).unwrap_or_else(|| panic!("{kind} has no hang limit"));
            assert!(
                limit.as_secs_f64() >= 3.0 * longest,
                "{kind}: {limit:?} is not a wide margin over {longest} s"
            );
        }
        for kind in [
            "tests",
            "clippy",
            "clippy-default",
            "clippy-windows",
            "conformance-tests",
            "member-audits",
        ] {
            assert!(hang_limit(kind).is_some(), "{kind}");
        }
        for kind in ["fmt", "lockfile", "commit-lint", "gates-register", "doctest"] {
            assert_eq!(hang_limit(kind), None, "{kind} is short or has no measured gap: no hang limit");
        }
    }
}
