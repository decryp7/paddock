//! The words of a diagnosis, and where it leads to. The engine did the reasoning.

use crate::pages::causes::{leads_to, sure};
use dyno_core::diagnosis::{Cause, CauseKind, Diagnosis};
use gpui::number::Region;
use std::collections::VecDeque;
use std::sync::Arc;

/// So many results are kept. They end with the program.
pub(super) const KEPT: usize = 10;

/// The pages that show more of a cause, but none that a hint leads to already.
pub(super) fn closer(cause: &Cause) -> Vec<&'static str> {
    let pages: &[_] = match cause.kind {
        CauseKind::NothingWrong => &["recorder"],
        CauseKind::CpuHog | CauseKind::DiskQueue | CauseKind::MemoryPressure | CauseKind::GpuBusy => &["processes", "recorder"],
        CauseKind::OsUpdate | CauseKind::AntivirusScan | CauseKind::Indexing => &["processes", "network", "health"],
        CauseKind::ThermalThrottling => &["recorder", "processes"],
        CauseKind::LowDiskSpace => &["health"],
    };
    let hinted = |page: &&str| cause.hints.iter().any(|h| leads_to(h) == Some(*page));
    pages.iter().copied().filter(|page| !hinted(page)).collect()
}

/// The time that was looked at.
pub(super) fn window(d: &Diagnosis) -> String {
    match d.window_secs {
        0 => "Measured at one moment".into(),
        secs @ 1..90 => format!("Measured over the last {secs} seconds"),
        secs => format!("Measured over the last {} minutes", (secs + 30) / 60),
    }
}

/// One line for an earlier result.
pub(super) fn line(d: &Diagnosis) -> String {
    match d.causes.len() {
        0 | 1 => d.headline.clone(),
        n => format!("{} (+{} more)", d.headline, n - 1),
    }
}

/// All of it as text. `when` is the time of the check in words.
pub(super) fn text(d: &Diagnosis, when: &str, region: &Region) -> String {
    let mut lines = vec![d.headline.clone(), format!("{}, checked {when}.", window(d))];
    for (i, cause) in d.causes.iter().enumerate() {
        lines.push(String::new());
        lines.push(format!("{}. {} ({} confident)", i + 1, cause.title, sure(cause, region)));
        lines.push(format!("   {}", cause.explanation));
        lines.extend(cause.evidence.iter().map(|e| format!("   - {}: {}", e.label, e.value)));
        if !cause.involved.is_empty() {
            let apps: Vec<_> = cause.involved.iter().map(|a| format!("{} ({})", a.name, a.share)).collect();
            lines.push(format!("   Apps involved: {}", apps.join(", ")));
        }
    }
    lines.join("\n")
}

/// The results since the program started, the newest first. There is at least one.
#[derive(Clone)]
pub(super) struct Results {
    newest: Arc<Diagnosis>,
    before: VecDeque<Arc<Diagnosis>>,
}

impl Results {
    /// The earlier results and this one.
    pub fn and(earlier: Option<Self>, d: Diagnosis) -> Self {
        let before = earlier.map_or_else(VecDeque::new, |Self { newest, mut before }| {
            before.push_front(newest);
            before.truncate(KEPT - 1);
            before
        });
        Self {
            newest: Arc::new(d),
            before,
        }
    }

    pub fn newest(&self) -> &Arc<Diagnosis> {
        &self.newest
    }

    pub fn all(&self) -> impl Iterator<Item = &Arc<Diagnosis>> {
        std::iter::once(&self.newest).chain(&self.before)
    }
}

/// The earlier result that the person looks at, if they chose one.
#[derive(Default)]
pub(super) struct Chosen(Option<Arc<Diagnosis>>);

impl Chosen {
    /// Shows this one. The newest is no choice: a newer one replaces it.
    pub fn choose(&mut self, d: &Arc<Diagnosis>, all: &Results) {
        self.0 = (!Arc::ptr_eq(all.newest(), d)).then(|| d.clone());
    }

    pub fn newest(&mut self) {
        self.0 = None;
    }

    pub fn of<'a>(&'a self, all: &'a Results) -> &'a Arc<Diagnosis> {
        self.0.as_ref().unwrap_or_else(|| all.newest())
    }

    pub fn is_earlier(&self) -> bool {
        self.0.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::anomaly::Evidence;
    use dyno_core::diagnosis::{Hint, HintLink, Involved};
    use dyno_core::time::Timestamp;

    fn result(headline: &str, window_secs: u32, causes: usize) -> Diagnosis {
        let cause = Cause {
            kind: CauseKind::CpuHog,
            title: "An app uses the processor".into(),
            explanation: "One app keeps it busy.".into(),
            confidence: 0.87,
            evidence: vec![Evidence {
                label: "CPU".into(),
                value: "92 %".into(),
            }],
            hints: Vec::new(),
            involved: vec![Involved {
                id: "a".into(),
                name: "Example".into(),
                share: "80 %".into(),
            }],
        };
        Diagnosis {
            at: Timestamp(1),
            window_secs,
            headline: headline.into(),
            causes: vec![cause; causes],
        }
    }

    #[test]
    fn a_result_says_the_time_it_looked_at() {
        for (secs, wanted) in [
            (0, "Measured at one moment"),
            (60, "Measured over the last 60 seconds"),
            (89, "Measured over the last 89 seconds"),
            (90, "Measured over the last 2 minutes"),
            (600, "Measured over the last 10 minutes"),
        ] {
            assert_eq!(window(&result("x", secs, 1)), wanted);
        }
    }

    #[test]
    fn as_text_it_has_the_numbers() {
        let region = Region::new("en-GB").unwrap();
        let text = text(&result("Busy", 60, 1), "at 10:00", &region).replace('\u{a0}', " ");
        let wanted = "Busy\nMeasured over the last 60 seconds, checked at 10:00.\n\n1. An app uses the processor (87 % confident)\n   \
                      One app keeps it busy.\n   - CPU: 92 %\n   Apps involved: Example (80 %)";
        assert_eq!(text, wanted);
        assert_eq!(line(&result("Busy", 60, 3)), "Busy (+2 more)");
        assert_eq!(line(&result("Busy", 60, 1)), "Busy");
    }

    #[test]
    fn no_page_is_named_twice() {
        let mut cause = result("x", 1, 1).causes.remove(0);
        assert_eq!(closer(&cause), ["processes", "recorder"]);
        cause.hints.push(Hint {
            text: "See the processes".into(),
            link: Some(HintLink::TaskManager),
        });
        assert_eq!(closer(&cause), ["recorder"]);
        cause.kind = CauseKind::LowDiskSpace;
        assert_eq!(closer(&cause), ["health"]);
    }

    #[test]
    fn only_the_newest_results_are_kept_and_a_new_one_shows() {
        let and = |all, n: &str| Results::and(all, result(n, 1, 1));
        let mut all = and(None, "0");
        for n in 1..KEPT + 3 {
            all = and(Some(all), &n.to_string());
        }
        assert_eq!(all.all().count(), KEPT);
        let mut chosen = Chosen::default();
        assert_eq!(chosen.of(&all).headline, "12");
        let oldest = all.all().last().unwrap().clone();
        chosen.choose(&oldest, &all);
        assert_eq!((chosen.of(&all).headline.as_str(), chosen.is_earlier()), ("3", true));
        chosen.choose(&all.newest().clone(), &all);
        assert!(!chosen.is_earlier());
        let all = and(Some(all), "new");
        assert_eq!(chosen.of(&all).headline, "new", "the newest was no choice");
    }
}
