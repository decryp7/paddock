//! What the page says about the processor's speed.

use crate::pages::lines::{marked, number, number_or, Line};
use crate::pages::parts::Tone;
use crate::pages::words::{count, duration, moment, percent};
use dyno_core::hardware::Confidence;
use dyno_core::metrics::Reading;
use dyno_core::throttle::{PastEpisodes, Tells, ThrottleCause, ThrottleEpisode, ThrottleOverview, ThrottleReading, Verdict};
use dyno_core::time::Timestamp;
use gpui::number::Region;
use jiff::tz::TimeZone;

/// The icon and the colour beside the headline: a warning only while the processor is slowed down.
pub(super) fn tone(verdict: Verdict) -> Tone {
    match verdict {
        Verdict::Throttled { .. } => Tone::Warning,
        Verdict::Fine => Tone::Good,
        Verdict::NotBusy | Verdict::CannotTell => Tone::Info,
    }
}

/// Heat and what nobody can explain are worth a look. A power limit or a saving mode is the system doing what it was told.
fn worth_a_look(cause: ThrottleCause) -> Tone {
    match cause {
        ThrottleCause::Thermal | ThrottleCause::Unexplained => Tone::Warning,
        ThrottleCause::Power | ThrottleCause::BatterySaver => Tone::Info,
    }
}

/// How sure the engine is. `None`: it says that it can't tell, and there is nothing to be sure of.
pub(super) fn sure(reading: &ThrottleReading) -> Option<String> {
    let word = |sure: Confidence| format!("Confidence: {}", sure.word());
    (reading.verdict != Verdict::CannotTell).then(|| word(reading.confidence))
}

/// Since when the processor is slowed down. `at` is when the agent looked.
pub(super) fn running(episode: &ThrottleEpisode, at: Timestamp, since: &str) -> String {
    format!("Slowed for {}, since {since}.", duration(seconds(episode, at)))
}

fn seconds(episode: &ThrottleEpisode, at: Timestamp) -> u64 {
    // A time never runs backwards here, so this is not negative.
    episode.duration_ms(at).unsigned_abs() / 1000
}

/// A row of the table. Its time is known as `now` is, for the words of today.
pub(super) fn line(episode: &ThrottleEpisode, now: Timestamp, zone: &TimeZone, region: &Region) -> Line {
    let started = moment(episode.start, now, zone, region);
    vec![
        number(episode.start.millis() as f64, |_| started),
        number(seconds(episode, now) as f64, |s| duration(s as u64)),
        marked(episode.cause.label(), worth_a_look(episode.cause)),
        number(episode.avg_lost_percent.into(), |lost| percent(lost, region)),
        number_or(
            episode.peak_temperature_c.map(Into::into),
            "This computer reported no temperature during it.",
            |t| format!("{}\u{a0}°C", region.number(t, 0)),
        ),
    ]
}

/// What stands below "Last 30 days".
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Past {
    /// How long it was slowed down in all, and how much of it the list leaves out.
    Some(String, Option<String>),
    /// It never was.
    Never,
    /// It has no episode, and would not have noticed one.
    WouldNotTell,
    /// It has no episode, and Dyno has not asked yet whether it would have noticed one.
    NotLookedYet,
    /// The store can't be read, and why.
    NotKnown(String),
}

pub(super) fn past(overview: &ThrottleOverview, region: &Region) -> Past {
    let past = match &overview.past {
        Reading::Available(past) => past,
        Reading::Unavailable(why) => return Past::NotKnown(why.clone()),
    };
    if past.count == 0 && overview.current.is_none() {
        return match overview.tells {
            Tells::Yes => Past::Never,
            Tells::No => Past::WouldNotTell,
            Tells::NotLookedYet => Past::NotLookedYet,
        };
    }
    let PastEpisodes {
        newest,
        count: all,
        total_ms,
    } = past;
    let sum = duration(total_ms.unsigned_abs() / 1000);
    let cut = (*all as usize > newest.len()).then(|| {
        let of = count(u64::from(*all), "slowdown", "slowdowns", region);
        format!("The newest {} of {of} are listed.", newest.len())
    });
    Past::Some(format!("The processor was slowed down for {sum} in all."), cut)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use dyno_core::anomaly::Evidence;
    use dyno_core::throttle::InputStatus;
    use dyno_core::time::{HOUR, MINUTE, SECOND};

    fn british() -> Region {
        Region::new("en-GB").unwrap()
    }

    fn plain(text: &str) -> String {
        text.replace(['\u{a0}', '\u{202f}'], " ")
    }

    pub const NOW: Timestamp = Timestamp(1_700_000_000_000);

    /// It began so many minutes ago and lasted 90 seconds.
    pub fn episode(minutes_ago: i64, cause: ThrottleCause) -> ThrottleEpisode {
        let start = NOW.minus(minutes_ago * MINUTE);
        ThrottleEpisode {
            id: ThrottleEpisode::id_for(start),
            start,
            end: Some(start.plus(90 * SECOND)),
            cause,
            avg_lost_percent: 34.4,
            peak_lost_percent: 50.0,
            peak_temperature_c: Some(97.6),
        }
    }

    pub fn overview(verdict: Verdict, ended: Vec<ThrottleEpisode>, current: Option<ThrottleEpisode>) -> ThrottleOverview {
        ThrottleOverview {
            at: NOW,
            reading: ThrottleReading {
                verdict,
                confidence: Confidence::High,
                headline: "What it found".into(),
                explanation: "What it means.".into(),
                evidence: vec![Evidence::new("Load", "93%")],
            },
            past: Reading::Available(PastEpisodes::of(ended, current.as_ref(), NOW)),
            current,
            tells: Tells::Yes,
            inputs: vec![InputStatus {
                label: "Temperature".into(),
                available: false,
                detail: "Nothing reports it.".into(),
            }],
        }
    }

    #[test]
    fn only_a_slowed_processor_is_a_warning_and_the_confidence_is_in_words() {
        let slowed = Verdict::Throttled {
            cause: ThrottleCause::Power,
            lost_percent: 30.0,
        };
        let all = [slowed, Verdict::Fine, Verdict::NotBusy, Verdict::CannotTell];
        assert_eq!(all.map(tone), [Tone::Warning, Tone::Good, Tone::Info, Tone::Info]);
        let says = |verdict| sure(&overview(verdict, vec![], None).reading);
        assert_eq!(says(Verdict::Fine).as_deref(), Some("Confidence: high"));
        assert_eq!(says(Verdict::CannotTell), None);
    }

    #[test]
    fn each_cause_has_a_word_and_only_two_stand_out() {
        use ThrottleCause::{BatterySaver, Power, Thermal, Unexplained};
        let marks = [Thermal, Power, BatterySaver, Unexplained].map(|c| (c.label(), worth_a_look(c)));
        let saver = dyno_core::throttle::POWER_SAVING_LABEL;
        assert_eq!(
            marks,
            [
                ("Heat", Tone::Warning),
                ("Power limit", Tone::Info),
                (saver, Tone::Info),
                ("Unknown cause", Tone::Warning)
            ]
        );
    }

    #[test]
    fn a_row_says_when_how_long_why_and_how_much() {
        let says = |episode: &ThrottleEpisode| {
            let line = line(episode, NOW, &TimeZone::UTC, &british());
            line.iter().map(|c| plain(c.says())).collect::<Vec<_>>().join(" | ")
        };
        let mut hot = episode(60, ThrottleCause::Thermal);
        assert_eq!(says(&hot), "21:13 | 1 min 30 s | Heat | 34 % | 98 °C");
        hot.peak_temperature_c = None;
        assert!(says(&hot).ends_with("| not known"));
    }

    #[test]
    fn the_running_one_lasts_until_the_agent_looked() {
        let mut now = episode(4, ThrottleCause::Thermal);
        now.end = None;
        assert_eq!(plain(&running(&now, NOW, "22:09")), "Slowed for 4 min, since 22:09.");
        // A clock that was set back.
        assert_eq!(plain(&running(&now, NOW.minus(HOUR), "22:09")), "Slowed for 0 s, since 22:09.");
    }

    /// 1.1.0 said "the processor kept up its speed" also where it could not have seen anything else.
    #[test]
    fn no_slowdown_is_said_only_where_one_would_be_seen() {
        let says = |o: &ThrottleOverview| past(o, &british());
        let mut none = overview(Verdict::NotBusy, vec![], None);
        assert_eq!(says(&none), Past::Never);
        none.tells = Tells::No;
        assert_eq!(says(&none), Past::WouldNotTell);
        none.tells = Tells::NotLookedYet;
        assert_eq!(says(&none), Past::NotLookedYet);
        none.past = Reading::unavailable("It is locked.");
        assert_eq!(says(&none), Past::NotKnown("It is locked.".into()));
    }

    #[test]
    fn the_sum_is_of_all_and_a_cut_list_says_so() {
        let says = |ended, current| match past(&overview(Verdict::Fine, ended, current), &british()) {
            Past::Some(sum, cut) => (plain(&sum), cut.map(|c| plain(&c))),
            other => panic!("{other:?}"),
        };
        let some = |n: i64| (1..=n).map(|i| episode(i * 10, ThrottleCause::Power)).collect::<Vec<_>>();
        let sum = |time: &str| format!("The processor was slowed down for {time} in all.");
        assert_eq!(says(some(2), None), (sum("3 min"), None));
        let mut now = episode(2, ThrottleCause::Power);
        now.end = None;
        assert_eq!(says(vec![], Some(now)), (sum("2 min"), None));
        let cut = Some("The newest 100 of 120 slowdowns are listed.".into());
        assert_eq!(says(some(120), None), (sum("3 h"), cut));
    }
}
