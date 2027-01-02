//! Notes: what a plugin found in the events, such as a time without power. A note stands in its lane, in every lane of its machine, or over all.

use super::view::{micros, Band, View};
use crate::order::AsRead;
use debrief_core::api::Severity;
use debrief_core::plugin::annotate::{AnnotationDto, FieldMatch};
use debrief_core::query::GROUP_SEPARATOR;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The least width of a band, in points.
pub const LEAST: f32 = 4.0;

/// A note in the picture.
#[derive(Debug, Clone, Copy)]
pub struct Note<'a> {
    /// What the engine said.
    pub note: &'a AnnotationDto,
    /// Where it stands.
    pub band: Band,
}

/// The notes in the picture.
#[derive(Debug, Clone, Default)]
pub struct Notes<'a> {
    /// Those of each lane, in the order of the lanes.
    pub lanes: Vec<Vec<Note<'a>>>,
    /// Those over the whole height: nobody can say in which lane they belong.
    pub all: Vec<Note<'a>>,
}

/// Whether the lane belongs to this machine, or whatever the field names. None: the name of the lane doesn't say it.
pub fn lane_matches(lane: &str, fields: &[String], on: &FieldMatch) -> Option<bool> {
    let place = fields.iter().position(|field| *field == on.field)?;
    let mut parts = lane.split(GROUP_SEPARATOR);
    let value = parts.clone().nth(place)?;
    (parts.by_ref().count() == fields.len()).then_some(value == on.value)
}

/// The notes of these lanes, whose names are made of these fields. What is out of view, hidden, or in another lane is left out, and so are runs,
/// which stand below.
pub fn layout<'a>(
    notes: &'a [AnnotationDto],
    lanes: &[&str],
    fields: &[String],
    view: &View,
    width: f32,
    hidden: &HashSet<String>,
) -> Notes<'a> {
    let places: HashMap<&str, usize> = lanes.iter().copied().zip(0..).collect();
    // Many notes speak of one machine. Each machine is looked up in the lanes once.
    let mut machines: HashMap<(&str, &str), Option<Vec<usize>>> = HashMap::new();
    let mut out = Notes {
        lanes: vec![Vec::new(); lanes.len()],
        all: Vec::new(),
    };
    for note in notes.iter().filter(|note| note.run.is_none() && !hidden.contains(&note.kind)) {
        let Some(band) = view.band(micros(note.span.from()), micros(note.span.last()), width, LEAST) else {
            continue;
        };
        let note = Note { note, band };
        match (&note.note.instance, &note.note.on) {
            (Some(name), _) => {
                if let Some(lane) = places.get(name.as_str()) {
                    out.lanes[*lane].push(note);
                }
            }
            (None, Some(on)) => {
                let found = machines.entry((&on.field, &on.value)).or_insert_with(|| {
                    let of = lanes.iter().zip(0..).map(|(lane, n)| Some((n, lane_matches(lane, fields, on)?)));
                    let of: Option<Vec<(usize, bool)>> = of.collect();
                    Some(of?.into_iter().filter_map(|(n, is)| is.then_some(n)).collect())
                });
                match found {
                    Some(lanes) => lanes.iter().for_each(|lane| out.lanes[*lane].push(note)),
                    None => out.all.push(note),
                }
            }
            (None, None) => out.all.push(note),
        }
    }
    out
}

/// The notes of one kind, for the legend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kind {
    /// Which kind.
    pub kind: String,
    /// What it is called.
    pub label: String,
    /// The plugin that found them.
    pub owner: String,
    /// How many there are.
    pub count: usize,
    /// The most serious of them.
    pub severity: Severity,
}

/// The kinds that there are, by name. `name` knows what a kind is called; the others are called by their own word.
pub fn kinds<'a>(notes: &[AnnotationDto], name: impl Fn(&str) -> Option<&'a str>) -> Vec<Kind> {
    let mut by: BTreeMap<&str, Kind> = BTreeMap::new();
    for note in notes.iter().filter(|note| note.run.is_none()) {
        let kind = by.entry(&note.kind).or_insert_with(|| {
            let word = note.kind.rsplit('/').next().unwrap_or_default();
            Kind {
                kind: note.kind.clone(),
                label: name(&note.kind).map_or_else(|| word.replace(['-', '_'], " "), Into::into),
                owner: note.owner.clone(),
                count: 0,
                severity: note.severity,
            }
        });
        kind.count += 1;
        // The most serious one is the least.
        kind.severity = kind.severity.min(note.severity);
    }
    let mut kinds: Vec<Kind> = by.into_values().collect();
    kinds.sort_by_cached_key(|kind| AsRead::new(&kind.label));
    kinds
}

#[cfg(test)]
mod tests {
    use super::super::runs::tests::note;
    use super::*;
    use crate::timeline::view::Span;

    const LANES: [&str; 3] = ["WEB01 · 1", "WEB01 · 2", "WEB02 · 3"];

    fn fields() -> Vec<String> {
        vec!["MachineName".into(), "ProcessId".into()]
    }

    fn on(field: &str, value: &str) -> FieldMatch {
        FieldMatch {
            field: field.into(),
            value: value.into(),
        }
    }

    fn in_lane(name: &str, from: i64, to: i64) -> AnnotationDto {
        AnnotationDto {
            instance: Some(name.into()),
            ..note(from, to)
        }
    }

    fn of(on: Option<FieldMatch>) -> AnnotationDto {
        AnnotationDto {
            instance: None,
            on,
            ..note(500, 600)
        }
    }

    /// A millisecond is a point.
    fn laid(notes: &[AnnotationDto]) -> Notes<'_> {
        let view = View::new(Span::new(0, 1_000_000));
        layout(notes, &LANES, &fields(), &view, 1_000.0, &HashSet::from(["p/hidden".to_owned()]))
    }

    fn counts(notes: &Notes<'_>) -> ([usize; 3], usize) {
        ([0, 1, 2].map(|n| notes.lanes[n].len()), notes.all.len())
    }

    #[test]
    fn the_name_of_a_lane_says_its_machine_or_that_it_does_not() {
        let one = ["ProcessId".to_owned()];
        let cases: [(&str, &[String], Option<bool>); 5] = [
            ("WEB01 · 1", &fields(), Some(true)),
            ("WEB02 · 3", &fields(), Some(false)),
            ("WEB01 · 1", &one, None),
            ("odd key", &fields(), None),
            ("WEB01 · 1 · more", &fields(), None),
        ];
        for (lane, fields, want) in cases {
            assert_eq!(lane_matches(lane, fields, &on("MachineName", "WEB01")), want, "{lane} {fields:?}");
        }
    }

    #[test]
    fn a_note_stands_in_its_lane_in_those_of_its_machine_or_over_all() {
        let cases = [
            ("its lane", in_lane("WEB02 · 3", 100, 200), ([0, 0, 1], 0)),
            ("a lane that isn't shown", in_lane("gone", 100, 200), ([0, 0, 0], 0)),
            ("a machine", of(Some(on("MachineName", "WEB01"))), ([1, 1, 0], 0)),
            ("a machine without a lane", of(Some(on("MachineName", "WEB09"))), ([0, 0, 0], 0)),
            ("a field that no lane names", of(Some(on("Computer", "X"))), ([0, 0, 0], 1)),
            ("everything", of(None), ([0, 0, 0], 1)),
        ];
        for (name, note, want) in cases {
            assert_eq!(counts(&laid(&[note])), want, "{name}");
        }
    }

    #[test]
    fn a_moment_is_a_moment_and_a_short_time_can_be_seen() {
        let hidden = AnnotationDto {
            kind: "p/hidden".into(),
            ..in_lane(LANES[0], 1, 2)
        };
        let notes = [
            in_lane(LANES[0], 300, 300),
            in_lane(LANES[0], 999, 1_000),
            hidden,
            in_lane(LANES[0], 2_000, 3_000),
            in_lane(LANES[0], -500, -100),
        ];
        let laid = laid(&notes);
        let bands: Vec<(f32, f32)> = laid.lanes[0].iter().map(|note| (note.band.from, note.band.to)).collect();
        assert_eq!(bands, [(300.0, 300.0), (996.0, 1_000.0)]);
        assert!(laid.lanes[0][0].band.is_moment());
    }

    #[test]
    fn the_legend_has_each_kind_once_with_its_most_serious_note() {
        let of = |kind: &str, severity| AnnotationDto {
            kind: kind.into(),
            severity,
            ..note(0, 1)
        };
        let notes = [
            of("p/power_down-time", Severity::Warning),
            of("p/power_down-time", Severity::Critical),
            of("p/power_down-time", Severity::Info),
            of("p/app-crash", Severity::Info),
        ];
        let kind = |kind: &str, label: &str, count, severity| Kind {
            kind: kind.into(),
            label: label.into(),
            owner: "p".into(),
            count,
            severity,
        };
        let names = |kind: &str| (kind == "p/app-crash").then_some("Application crash");
        let want = [
            kind("p/app-crash", "Application crash", 1, Severity::Info),
            kind("p/power_down-time", "power down time", 3, Severity::Critical),
        ];
        assert_eq!(kinds(&notes, names), want);
    }
}
