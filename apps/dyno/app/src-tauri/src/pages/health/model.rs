//! What the page says of the start-up items.

use crate::pages::lines::{marked, number_or, ranked, words, Line};
use crate::pages::parts::Tone;
use crate::pages::words::{ago, count, memory};
use dyno_core::health::HealthReport;
use dyno_core::read_via::ReadVia;
use dyno_core::startup::{ImpactRating, StartupEntry, StartupOverview, StartupState};
use dyno_core::time::Timestamp;
use gpui::number::Region;

const NEVER: &str = "Not measured yet. Dyno has not seen it start.";

/// A row of the table.
pub(super) fn entry(entry: &StartupEntry, region: &Region) -> Line {
    let (word, tone) = match entry.impact.rating {
        ImpactRating::NotMeasured => ("Not measured", Tone::Info),
        ImpactRating::Low => ("Low", Tone::Good),
        ImpactRating::Medium => ("Medium", Tone::Warning),
        ImpactRating::High => ("High", Tone::Danger),
    };
    let measured = |value: f64| (entry.impact.rating != ImpactRating::NotMeasured).then_some(value);
    vec![
        words(entry.name.clone()),
        ranked(entry.impact.rating as i32, marked(word, tone)),
        number_or(measured(entry.impact.cpu_secs.into()), NEVER, |s| {
            format!("{}\u{a0}s", region.number(s, 1))
        }),
        number_or(measured(entry.impact.disk_bytes as f64), NEVER, |_| {
            memory(entry.impact.disk_bytes, region)
        }),
        words(entry.location.label()),
        words(match entry.state {
            StartupState::Enabled => "On",
            StartupState::Disabled => "Off",
        }),
    ]
}

/// Why the table is empty: its id, title and words. `None`: it has rows.
pub(super) fn empty(all: &StartupOverview) -> Option<(&'static str, &'static str, &'static str)> {
    let part = !all.unavailable.is_empty() || !matches!(all.btm_via, ReadVia::Local | ReadVia::Helper);
    match (all.entries.is_empty(), all.total) {
        (false, _) => None,
        (true, 1..) => Some((
            "all-hidden",
            "Every entry is hidden",
            "Only the system's own entries start. Turn off \"Hide system entries\" to see them.",
        )),
        // Something could not be read, so nobody knows that there is nothing.
        (true, 0) if part => Some((
            "none-found",
            "Nothing found",
            "Not everything could be read. What is missing stands below.",
        )),
        (true, 0) => Some(("nothing-starts", "No start-up items", "Nothing is set to start when you sign in.")),
    }
}

/// How many of them are shown.
pub(super) fn shown(all: &StartupOverview, region: &Region) -> String {
    let (here, total) = (all.entries.len() as u64, u64::from(all.total));
    let hidden = total.saturating_sub(here);
    let of = format!(
        "Showing {} of {}",
        region.number(here as f64, 0),
        count(total, "entry", "entries", region)
    );
    if hidden == 0 {
        format!("{of}.")
    } else {
        format!("{of}. {} hidden.", region.number(hidden as f64, 0))
    }
}

/// What could not be read. The reason of the login items has a line of its own, with its button.
pub(super) fn left_out(all: &StartupOverview) -> Option<String> {
    let told = match &all.btm_via {
        ReadVia::NeedsHelper { reason, .. } | ReadVia::Unavailable { reason, .. } => Some(reason),
        ReadVia::Local | ReadVia::Helper => None,
    };
    let rest: Vec<_> = all
        .unavailable
        .iter()
        .filter(|why| Some(*why) != told)
        .map(String::as_str)
        .collect();
    (!rest.is_empty()).then(|| format!("Not shown: {}", rest.join(" ")))
}

/// The login items are kept for a while, longer than the rest of the list.
pub(super) fn login_items(all: &StartupOverview, now: Timestamp) -> Option<String> {
    let at = all.btm_at?;
    Some(format!("Login items and background items read {}.", ago(at, now)))
}

/// The slower part of the number.
pub(super) fn facts(report: &HealthReport, now: Timestamp) -> String {
    format!("Drives, updates and a needed restart read {}.", ago(report.facts_at, now))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use dyno_core::startup::{StartupImpact, StartupLocation};

    fn british() -> Region {
        Region::new("en-GB").unwrap()
    }

    fn plain(text: &str) -> String {
        text.replace(['\u{a0}', '\u{202f}'], " ")
    }

    pub fn starts(name: &str, rating: ImpactRating) -> StartupEntry {
        StartupEntry {
            id: name.into(),
            name: name.into(),
            command: name.into(),
            exe: None,
            location: StartupLocation::UserLaunchAgent,
            state: StartupState::Enabled,
            impact: StartupImpact {
                cpu_secs: 1.94,
                disk_bytes: 40 << 20,
                rating,
            },
        }
    }

    pub fn all(entries: Vec<StartupEntry>, system: u32) -> StartupOverview {
        StartupOverview {
            total: entries.len() as u32 + system,
            os_count: system,
            entries,
            unavailable: vec![],
            btm_via: ReadVia::Local,
            btm_at: None,
            coverage: None,
        }
    }

    #[test]
    fn a_row_says_what_starts_and_what_it_cost() {
        let says = |e: &StartupEntry| entry(e, &british()).iter().map(|c| plain(c.says())).collect::<Vec<_>>().join(" | ");
        let mut music = starts("Music", ImpactRating::High);
        assert_eq!(says(&music), "Music | High | 1.9 s | 40 MB | Launch agent (this user) | On");
        (music.state, music.impact.rating) = (StartupState::Disabled, ImpactRating::NotMeasured);
        assert_eq!(
            says(&music),
            "Music | Not measured | not known | not known | Launch agent (this user) | Off"
        );
    }

    #[test]
    fn everything_hidden_is_not_nothing_there_and_neither_is_not_read() {
        let id = |all: &StartupOverview| empty(all).map(|(id, ..)| id);
        assert_eq!(id(&all(vec![starts("Music", ImpactRating::Low)], 0)), None);
        assert_eq!(id(&all(vec![], 3)), Some("all-hidden"));
        assert_eq!(id(&all(vec![], 0)), Some("nothing-starts"));
        let mut part = all(vec![], 0);
        part.unavailable = vec!["The folder could not be read.".into()];
        assert_eq!(id(&part), Some("none-found"));
        let mut part = all(vec![], 0);
        part.btm_via = ReadVia::needs_admin("login items need rights");
        assert_eq!(id(&part), Some("none-found"));
    }

    #[test]
    fn the_counts_and_each_reason_stand_once() {
        let mut some = all(vec![starts("Music", ImpactRating::Low)], 1_200);
        assert_eq!(plain(&shown(&some, &british())), "Showing 1 of 1,201 entries. 1,200 hidden.");
        (some.total, some.btm_via) = (1, ReadVia::needs_admin("login items need rights"));
        assert_eq!(plain(&shown(&some, &british())), "Showing 1 of 1 entry.");
        let ReadVia::NeedsHelper { reason, .. } = &some.btm_via else {
            panic!()
        };
        some.unavailable = vec![reason.clone()];
        assert_eq!(left_out(&some), None, "it stands beside its button");
        some.unavailable.push("The folder could not be read.".into());
        assert_eq!(left_out(&some).unwrap(), "Not shown: The folder could not be read.");
        assert_eq!(login_items(&some, Timestamp(200_000)), None);
        some.btm_at = Some(Timestamp(20_000));
        assert_eq!(
            plain(&login_items(&some, Timestamp(200_000)).unwrap()),
            "Login items and background items read 3 minutes ago."
        );
    }
}
