//! Runs: what lies between a start and a stop, as bands below the signs of a lane. Runs at the same time stand on rows of their own.

use super::rows::pack;
use super::view::{micros, Band, View};
use crate::order::AsRead;
use debrief_core::plugin::annotate::AnnotationDto;
use debrief_core::spans::{RunInfo, RunStatus};
use debrief_core::time_span::TimeSpan;
use debrief_plugin_api::units;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The least width of a band, in points.
pub const LEAST: f32 = 3.0;
/// So many rows a lane has for its runs. More share one.
pub const ROWS: usize = 6;
/// A stop without a start takes so much room, in points: a hand finds it.
const MOMENT: f32 = 24.0;
/// From this width on a band has its name in it.
const NAMED: f32 = 44.0;
/// From this width on there is room for its state besides.
const TOLD: f32 = 140.0;

/// What is wrong with a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anomaly {
    /// It stopped and nobody saw it start.
    NoStart,
    /// It started again, and nobody saw it stop.
    NoStop,
    /// It took longer than its rule allows.
    TooLong,
}

impl Anomaly {
    /// What is wrong, in a sentence.
    pub fn words(self) -> &'static str {
        match self {
            Self::NoStart => "A stop was logged without a start before it.",
            Self::NoStop => "Started again before a stop was logged. Probably a crash or a restart.",
            Self::TooLong => "Ran longer than the longest time of its rule.",
        }
    }
}

/// What is wrong with a run, the most telling first.
pub fn anomaly(run: &RunInfo) -> Option<Anomaly> {
    match run.status {
        RunStatus::NoStart => Some(Anomaly::NoStart),
        RunStatus::NoStop => Some(Anomaly::NoStop),
        RunStatus::Open | RunStatus::Closed => run.too_long.then_some(Anomaly::TooLong),
    }
}

/// How a run stands, in words.
pub fn state(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Closed => "Stopped",
        RunStatus::Open => "Still running",
        RunStatus::NoStop => "No stop seen",
        RunStatus::NoStart => "Stop without start",
    }
}

/// How long it took. A stop without a start has no length.
pub fn took(run: &RunInfo) -> String {
    match run.status {
        RunStatus::NoStart => units::NONE.into(),
        _ => units::duration_ms(run.duration_ms.max(0).unsigned_abs()),
    }
}

/// What a band is called: what it was paired by, such as the name of a job, or else its rule.
pub fn label<'a>(note: &'a AnnotationDto, run: &'a RunInfo) -> &'a str {
    let paired = run.group.as_ref().map_or("", |group| group.value.as_str());
    let names = [paired, &run.span_label, &note.label];
    names.into_iter().find(|name| !name.is_empty()).unwrap_or_default()
}

/// What has room in a band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Room {
    /// Nothing: the words stand under the pointer.
    None,
    /// Its name.
    Name,
    /// Its name and its state.
    State,
}

/// A run in the picture.
#[derive(Debug, Clone, Copy)]
pub struct Run<'a> {
    /// What the engine said.
    pub note: &'a AnnotationDto,
    /// What it said about the run.
    pub info: &'a RunInfo,
    /// Where it stands. A stop without a start is a moment.
    pub band: Band,
    /// On which row, from above.
    pub row: usize,
    /// What has room in it.
    pub room: Room,
}

/// The runs of each of these lanes, in the order of the lanes, and in each lane by time. What is out of view, hidden, or in another lane is left
/// out, and so is what isn't a run.
pub fn layout<'a>(notes: &'a [AnnotationDto], lanes: &[&str], view: &View, width: f32, hidden: &HashSet<String>) -> Vec<Vec<Run<'a>>> {
    let places: HashMap<&str, usize> = lanes.iter().copied().zip(0..).collect();
    let mut out: Vec<Vec<Run>> = vec![Vec::new(); lanes.len()];
    for note in notes {
        let Some(info) = note.run.as_ref().filter(|_| !hidden.contains(&note.kind)) else {
            continue;
        };
        let Some(lane) = note.instance.as_deref().and_then(|name| places.get(name)) else {
            continue;
        };
        // A stop without a start is a moment, whatever its times say.
        let from = note.span.from();
        let to = match info.status {
            RunStatus::NoStart => from,
            _ => note.span.last().max(from.saturating_add(1)),
        };
        let Some(band) = view.band(micros(from), micros(to), width, LEAST) else {
            continue;
        };
        let room = match band.wide() {
            wide if wide >= TOLD => Room::State,
            wide if wide >= NAMED => Room::Name,
            _ => Room::None,
        };
        out[*lane].push(Run {
            note,
            info,
            band,
            row: 0,
            room,
        });
    }
    for runs in &mut out {
        runs.sort_by_key(|run| run.note.span.from());
        let things: Vec<(f32, f32)> = runs
            .iter()
            .map(|run| match run.band.is_moment() {
                true => (run.band.from - MOMENT / 2.0, run.band.to + MOMENT / 2.0),
                false => (run.band.from, run.band.to),
            })
            .collect();
        for (run, row) in runs.iter_mut().zip(pack(&things, 0.0, ROWS).of) {
            run.row = row;
        }
    }
    out
}

/// So many rows the runs of a lane take.
pub fn rows(runs: &[Run<'_>]) -> usize {
    runs.iter().map(|run| run.row + 1).max().unwrap_or(0)
}

/// The runs of one rule, for the legend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kind {
    /// Which rule.
    pub kind: String,
    /// What it is called.
    pub label: String,
    /// How many runs there are.
    pub count: usize,
    /// With how many of them something is wrong.
    pub anomalies: usize,
}

/// The rules that have runs, by name.
pub fn kinds(notes: &[AnnotationDto]) -> Vec<Kind> {
    let mut by: BTreeMap<&str, Kind> = BTreeMap::new();
    for (note, run) in notes.iter().filter_map(|note| Some((note, note.run.as_ref()?))) {
        let kind = by.entry(&note.kind).or_insert_with(|| Kind {
            kind: note.kind.clone(),
            label: if run.span_label.is_empty() { &note.kind } else { &run.span_label }.clone(),
            count: 0,
            anomalies: 0,
        });
        kind.count += 1;
        kind.anomalies += usize::from(anomaly(run).is_some());
    }
    let mut kinds: Vec<Kind> = by.into_values().collect();
    kinds.sort_by_cached_key(|kind| AsRead::new(&kind.label));
    kinds
}

/// The time that a click on a run filters to. Its last event is in it, and so a run that is only a moment has one too.
pub fn range(note: &AnnotationDto) -> TimeSpan {
    note.evidence_query.time.shown(Some(note.span)).unwrap_or(note.span)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
pub(super) mod tests {
    use super::*;
    use crate::timeline::view::Span;
    use debrief_core::api::Severity;
    use debrief_core::plugin::annotate::FieldMatch;
    use debrief_core::query::Query;

    /// A note of a plugin, over the whole lane "A".
    pub(in crate::timeline) fn note(from: i64, to: i64) -> AnnotationDto {
        AnnotationDto {
            annotator: "a".into(),
            owner: "p".into(),
            kind: "p/span".into(),
            span: TimeSpan::holding(from, to),
            instance: Some("A".into()),
            on: None,
            label: "Note".into(),
            severity: Severity::Info,
            evidence_query: Query::default(),
            run: None,
        }
    }

    fn run(status: RunStatus, from: i64, to: i64) -> AnnotationDto {
        AnnotationDto {
            kind: "run".into(),
            run: Some(RunInfo {
                span: "run".into(),
                span_label: "Running".into(),
                status,
                start: None,
                stop: None,
                duration_ms: to - from,
                too_long: false,
                group: None,
                color: None,
            }),
            ..note(from, to)
        }
    }

    fn with(mut note: AnnotationDto, change: impl FnOnce(&mut RunInfo)) -> AnnotationDto {
        change(note.run.as_mut().unwrap());
        note
    }

    fn of_job(name: &str, from: i64, to: i64) -> AnnotationDto {
        let group = FieldMatch {
            field: "Job".into(),
            value: name.into(),
        };
        with(run(RunStatus::Closed, from, to), |run| run.group = Some(group))
    }

    /// 1,000 points for the first 1,000 milliseconds: a millisecond is a point.
    fn lanes(notes: &[AnnotationDto]) -> Vec<Vec<Run<'_>>> {
        let view = View::new(Span::new(0, 1_000_000));
        layout(notes, &["A", "B"], &view, 1_000.0, &HashSet::from(["hidden".to_owned()]))
    }

    use RunStatus::{Closed, NoStart, NoStop, Open};

    #[test]
    fn a_run_stands_where_its_time_is() {
        let band = |from, to, cut| Band { from, to, cut };
        let inside = (false, false);
        let cases = [
            ("a tenth", run(Closed, 100, 200), band(100.0, 200.0, inside)),
            (
                "longer than the picture",
                run(Closed, -500, 2_000),
                band(0.0, 1_000.0, (true, true)),
            ),
            (
                "a short one at the right edge",
                run(Closed, 999, 1_000),
                band(997.0, 1_000.0, inside),
            ),
            ("a short one", run(Closed, 300, 301), band(300.0, 303.0, inside)),
            ("no length, and still no moment", run(Open, 300, 300), band(300.0, 303.0, inside)),
            ("a stop without a start", run(NoStart, 500, 500), band(500.0, 500.0, inside)),
        ];
        for (name, note, want) in cases {
            let notes = [note];
            let lanes = lanes(&notes);
            assert_eq!(lanes[0][0].band, want, "{name}");
            assert_eq!(
                lanes[0][0].band.is_moment(),
                notes[0].run.as_ref().unwrap().status == NoStart,
                "{name}"
            );
        }
    }

    #[test]
    fn each_run_is_in_its_lane_by_time_and_what_is_no_run_or_hidden_or_elsewhere_is_left_out() {
        let of = |instance: Option<&str>, kind: &str| AnnotationDto {
            instance: instance.map(Into::into),
            kind: kind.into(),
            ..run(Closed, 1, 2)
        };
        let notes = [
            run(Closed, 300, 400),
            run(Closed, 100, 200),
            run(Closed, 2_000, 3_000),
            run(Closed, -20, -10),
            of(Some("Z"), "run"),
            of(None, "run"),
            of(Some("A"), "hidden"),
            note(1, 2),
            of(Some("B"), "run"),
        ];
        let lanes = lanes(&notes);
        let from = |lane: usize| lanes[lane].iter().map(|run| run.note.span.from()).collect::<Vec<_>>();
        assert_eq!((from(0), from(1)), (vec![100, 300], vec![1]));
    }

    #[test]
    fn runs_at_the_same_time_stand_on_rows_of_their_own() {
        let many: Vec<AnnotationDto> = (0..9).map(|n| run(Closed, 0, 900 + n)).collect();
        let cases = [
            (
                "jobs that begin and end at different times",
                vec![
                    of_job("a", 0, 500),
                    of_job("b", 100, 200),
                    of_job("c", 150, 600),
                    of_job("d", 250, 300),
                ],
                vec![0, 1, 2, 1],
                3,
            ),
            (
                "a stop without a start beside the end of another run",
                vec![run(Closed, 0, 100), run(Closed, 200, 300), run(NoStart, 300, 300)],
                vec![0, 0, 1],
                2,
            ),
            ("a restart", vec![run(NoStop, 0, 100), run(Closed, 100, 200)], vec![0, 0], 1),
            ("more than there are rows", many, vec![0, 1, 2, 3, 4, 5, 0, 1, 2], ROWS),
            ("none", vec![], vec![], 0),
        ];
        for (name, notes, want, count) in cases {
            let lanes = lanes(&notes);
            assert_eq!(lanes[0].iter().map(|run| run.row).collect::<Vec<_>>(), want, "{name}");
            assert_eq!(rows(&lanes[0]), count, "{name}");
        }
    }

    #[test]
    fn a_band_has_the_words_that_it_has_room_for() {
        let cases = [
            (300, Room::State),
            (140, Room::State),
            (139, Room::Name),
            (44, Room::Name),
            (43, Room::None),
        ];
        for (long, room) in cases {
            assert_eq!(lanes(&[run(Closed, 0, long)])[0][0].room, room, "{long}");
        }
        assert_eq!(lanes(&[run(NoStart, 600, 600)])[0][0].room, Room::None);
    }

    #[test]
    fn a_band_is_called_by_what_it_was_paired_by_or_else_its_rule() {
        let cases = [
            (of_job("nightly", 0, 1), "nightly"),
            (of_job("", 0, 1), "Running"),
            (with(run(Closed, 0, 1), |run| run.span_label.clear()), "Note"),
        ];
        for (note, want) in cases {
            assert_eq!(label(&note, note.run.as_ref().unwrap()), want);
        }
    }

    #[test]
    fn what_is_wrong_and_how_it_stands_in_words() {
        let late = |run: &mut RunInfo| run.too_long = true;
        let cases = [
            (run(Closed, 0, 90_000), "Stopped", "1 min 30 s", None),
            (run(Open, 0, 1), "Still running", "1 ms", None),
            (with(run(Open, 0, 1), late), "Still running", "1 ms", Some("Ran longer")),
            (with(run(NoStop, 0, 1), late), "No stop seen", "1 ms", Some("Started again")),
            (run(NoStart, 0, 0), "Stop without start", "—", Some("without a start")),
        ];
        for (note, how, long, wrong) in cases {
            let run = note.run.unwrap();
            assert_eq!((state(run.status), took(&run).as_str()), (how, long));
            let words = anomaly(&run).map(Anomaly::words);
            assert_eq!(words.is_some(), wrong.is_some(), "{how}: {words:?}");
            assert!(words.unwrap_or_default().contains(wrong.unwrap_or_default()), "{how}: {words:?}");
        }
    }

    #[test]
    fn the_legend_counts_the_runs_of_each_rule_by_name() {
        let batch = |label: &str| AnnotationDto {
            kind: "batch".into(),
            ..with(run(Closed, 0, 1), |run| run.span_label = label.into())
        };
        let kind = |kind: &str, label: &str, count, anomalies| Kind {
            kind: kind.into(),
            label: label.into(),
            count,
            anomalies,
        };
        let running = kind("run", "Running", 2, 1);
        let notes = |label| [run(Closed, 0, 1), run(NoStop, 0, 1), batch(label), note(0, 1)];
        assert_eq!(kinds(&notes("a batch")), [kind("batch", "a batch", 1, 0), running.clone()]);
        assert_eq!(kinds(&notes("")), [kind("batch", "batch", 1, 0), running.clone()], "without a name");
        assert_eq!(kinds(&notes("Zip")), [running, kind("batch", "Zip", 1, 0)], "by name, not by rule");
    }

    #[test]
    fn a_click_never_filters_to_nothing() {
        let mut told = run(Closed, 10, 20);
        told.evidence_query.during(TimeSpan::holding(5, 30));
        let mut open = run(Closed, 10, 20);
        open.evidence_query.during(TimeSpan::since(5));
        for (note, first, last) in [
            (run(NoStart, 5, 5), 5, 5),
            (run(Closed, 10, 20), 10, 20),
            (told, 5, 30),
            (open, 5, 20),
        ] {
            assert_eq!(range(&note), TimeSpan::holding(first, last));
        }
    }
}
