//! What a forecast looks like.

use crate::pages::parts::Tone;
use crate::pages::words::{moment, percent};
use dyno_core::hardware::Confidence;
use dyno_core::lifespan::{human_days, LifeForecast, LifeOutcome, LifeSubject};
use dyno_core::time::Timestamp;
use gpui::number::Region;
use jiff::tz::TimeZone;

/// How the outcome is drawn below the headline.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Picture {
    /// The range from the soonest to the latest day, as parts of the way to the latest one, with its words.
    Range {
        soonest: f32,
        expected: f32,
        says: [String; 3],
    },
    /// How much of the history is there that a forecast needs.
    History {
        part: f32,
        says: String,
    },
    /// It cannot be forecast, and why.
    Never(String),
    None,
}

/// Only a limit that is passed is a warning.
pub(super) fn tone(outcome: &LifeOutcome) -> Tone {
    match outcome {
        LifeOutcome::AlreadyPastLimit => Tone::Warning,
        LifeOutcome::NoWearDetected | LifeOutcome::BeyondHorizon => Tone::Good,
        LifeOutcome::Remaining { .. } | LifeOutcome::TooLittleHistory { .. } | LifeOutcome::Unavailable { .. } => Tone::Info,
    }
}

pub(super) fn confidence(confidence: Confidence) -> &'static str {
    match confidence {
        Confidence::Low => "Confidence: low (a rough guide)",
        Confidence::Medium => "Confidence: medium",
        Confidence::High => "Confidence: high",
    }
}

pub(super) fn picture(outcome: &LifeOutcome, region: &Region) -> Picture {
    match outcome {
        LifeOutcome::Remaining {
            low_days,
            mid_days,
            high_days,
        } => {
            let end = high_days.max(1.0);
            let part = |days: f32| (days / end).clamp(0.0, 1.0);
            let says = [("Soonest", low_days), ("Expected", mid_days), ("Latest", high_days)];
            Picture::Range {
                soonest: part(*low_days),
                expected: part(*mid_days),
                says: says.map(|(name, days)| format!("{name} {}", human_days((*days).into()))),
            }
        }
        LifeOutcome::TooLittleHistory { have_days, need_days } => {
            let part = if *need_days <= 0.0 {
                1.0
            } else {
                (have_days / need_days).clamp(0.0, 1.0)
            };
            let whole = |days: f32| region.number(days.max(0.0).round().into(), 0);
            Picture::History {
                part,
                says: format!(
                    "{} of {} days of readings ({})",
                    whole(*have_days),
                    whole(*need_days),
                    percent((part * 100.0).into(), region)
                ),
            }
        }
        LifeOutcome::Unavailable { reason } => Picture::Never(reason.clone()),
        LifeOutcome::BeyondHorizon | LifeOutcome::NoWearDetected | LifeOutcome::AlreadyPastLimit => Picture::None,
    }
}

/// What the forecast means. The reason of one that can't be made stands in its picture already.
pub(super) fn explanation(f: &LifeForecast) -> Option<&str> {
    let told = matches!(&f.outcome, LifeOutcome::Unavailable { reason } if *reason == f.explanation);
    (!told && !f.explanation.is_empty()).then_some(f.explanation.as_str())
}

/// Older readings belong to another part.
pub(super) fn restarted(f: &LifeForecast, now: Timestamp, zone: &TimeZone, region: &Region) -> Option<String> {
    let what = match f.subject {
        LifeSubject::Ssd => "disk",
        LifeSubject::Battery => "battery",
    };
    let when = moment(f.restarted_at?, now, zone, region);
    Some(format!(
        "A different {what} was detected ({when}); only readings since then are used."
    ))
}
