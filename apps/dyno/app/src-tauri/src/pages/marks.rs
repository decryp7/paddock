//! What happened, as marks in a chart over time. Every page names and colours it the same way.

use dyno_core::protocol::TimelineEventKind;
use gpui::chart::MarkKind;

/// In the order of the chart's.
const KINDS: [TimelineEventKind; 3] = [TimelineEventKind::Alert, TimelineEventKind::Boot, TimelineEventKind::Network];

/// The kinds of marks, for a chart.
pub(crate) fn kinds() -> Vec<MarkKind> {
    let kind = |kind| match kind {
        TimelineEventKind::Alert => MarkKind {
            name: "Alert".into(),
            color: |c| c.danger,
        },
        TimelineEventKind::Boot => MarkKind {
            name: "Restart".into(),
            color: |c| c.chart_4,
        },
        TimelineEventKind::Network => MarkKind {
            name: "Network change".into(),
            color: |c| c.chart_7,
        },
    };
    KINDS.map(kind).into()
}

/// Which of [`kinds`] this is.
pub(crate) fn place(kind: TimelineEventKind) -> usize {
    match kind {
        TimelineEventKind::Alert => 0,
        TimelineEventKind::Boot => 1,
        TimelineEventKind::Network => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_mark_has_its_own_kind() {
        assert_eq!(KINDS.map(place), [0, 1, 2]);
        assert_eq!(
            kinds().iter().map(|k| &*k.name).collect::<Vec<_>>(),
            ["Alert", "Restart", "Network change"]
        );
    }
}
