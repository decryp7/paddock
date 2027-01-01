//! More timelines beside the main one: what each shows, how that is saved, and the question that it asks.

use super::view::Span;
use debrief_core::query::Query;
use serde_json::{json, Value};

/// So many timelines there are at most beside the main one. Each asks for itself at every change.
pub const MOST: usize = 12;
/// So many letters a title has at most, and so many a query.
const LETTERS: (usize, usize) = (80, 4_000);
/// So many lanes or kinds of marks a saved timeline names at most.
const NAMES: usize = 200;
/// What the name of its page begins with. The main timeline is "timeline" alone.
const PAGE: &str = "timeline#";

/// What a timeline shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shows {
    /// What the filters of the window let through.
    Window,
    /// The answer to a query of its own. An empty one: all events.
    Own(String),
}

/// What makes a lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaneBy {
    /// An instance, as everywhere in the window.
    Instance,
    /// A file or another source.
    Source,
    /// A level.
    Level,
    /// The values of this field. As long as it has no name, as `Instance`.
    Field(String),
}

/// A timeline beside the main one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extra {
    /// Its number, from 1. The first one gets 2, because the main one is the first.
    pub number: u32,
    /// What its tab says.
    pub title: String,
    /// What it shows.
    pub shows: Shows,
    /// What makes its lanes.
    pub lane_by: LaneBy,
    /// Only these kinds of marks. None: those of the window, or all with a query of its own.
    pub marks: Option<Vec<String>>,
    /// Only these lanes. Empty: all.
    pub lanes: Vec<String>,
    /// Whether it shows the same time as the main one.
    pub in_step: bool,
}

/// The number in the name of a page such as `timeline#3`. None: it is another page.
pub fn number(page: &str) -> Option<u32> {
    let digits = page.strip_prefix(PAGE)?;
    let plain = digits.bytes().all(|b| b.is_ascii_digit()) && !digits.starts_with('0');
    digits.parse().ok().filter(|_| plain)
}

/// The first number that no open page has.
pub fn free<'a>(pages: impl IntoIterator<Item = &'a str>) -> u32 {
    let taken: std::collections::BTreeSet<u32> = pages.into_iter().filter_map(number).collect();
    (2..).find(|n| !taken.contains(n)).unwrap_or(u32::MAX)
}

/// The beginning of a text.
fn cut(text: &str, letters: usize) -> String {
    text.chars().take(letters).collect()
}

/// The names in a saved list, each once. None: it is no list.
fn names(saved: &Value) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for name in saved.as_array()?.iter().filter_map(Value::as_str).filter(|name| !name.is_empty()) {
        if out.len() < NAMES && !out.iter().any(|known| known == name) {
            out.push(name.into());
        }
    }
    Some(out)
}

impl Extra {
    /// A new one: it shows what the window shows, in step with the main timeline.
    pub fn new(number: u32) -> Self {
        Self {
            number,
            title: format!("Timeline {number}"),
            shows: Shows::Window,
            lane_by: LaneBy::Instance,
            marks: None,
            lanes: Vec::new(),
            in_step: true,
        }
    }

    /// The name of its page.
    pub fn page(&self) -> String {
        format!("{PAGE}{}", self.number)
    }

    /// Reads a saved one. Whatever makes no sense gets its standard value. None: it isn't one at all.
    pub fn read(saved: &Value) -> Option<Self> {
        let number = number(saved.get("id")?.as_str()?)?;
        let text = |name: &str, letters| cut(saved[name].as_str().unwrap_or_default(), letters);
        let title = cut(saved["title"].as_str().unwrap_or_default().trim(), LETTERS.0);
        let standard = Self::new(number);
        Some(Self {
            number,
            title: if title.is_empty() { standard.title } else { title },
            shows: match saved["scope"].as_str() {
                Some("own") => Shows::Own(text("ql", LETTERS.1)),
                _ => Shows::Window,
            },
            lane_by: match saved["lanes"].as_str() {
                Some("source") => LaneBy::Source,
                Some("level") => LaneBy::Level,
                Some("field") => LaneBy::Field(text("laneField", LETTERS.0)),
                _ => LaneBy::Instance,
            },
            marks: names(&saved["markers"]),
            lanes: names(&saved["groups"]).unwrap_or_default(),
            in_step: saved["sync"] != json!(false),
        })
    }

    /// What is saved of it.
    pub fn saved(&self) -> Value {
        let (scope, ql) = match &self.shows {
            Shows::Window => ("global", ""),
            Shows::Own(ql) => ("own", ql.as_str()),
        };
        let (lanes, field) = match &self.lane_by {
            LaneBy::Instance => ("instance", ""),
            LaneBy::Source => ("source", ""),
            LaneBy::Level => ("level", ""),
            LaneBy::Field(field) => ("field", field.as_str()),
        };
        json!({
            "id": self.page(),
            "title": self.title,
            "scope": scope,
            "ql": ql,
            "lanes": lanes,
            "laneField": field,
            "markers": self.marks,
            "groups": self.lanes,
            "sync": self.in_step,
        })
    }

    /// The fields that make the lanes. `window` are those of the window.
    fn group_by(&self, window: &[String]) -> Vec<String> {
        match &self.lane_by {
            LaneBy::Source => vec!["@source".into()],
            LaneBy::Level => vec!["@level".into()],
            LaneBy::Field(field) if !field.is_empty() => vec![field.clone()],
            LaneBy::Instance | LaneBy::Field(_) => window.to_vec(),
        }
    }

    /// The question that it asks. `window` is the question of the window, and `group_by` are the fields that make the window's lanes. `time` is its
    /// own time, for when it isn't in step; none: all of it.
    pub fn question(&self, window: &Query, group_by: &[String], time: Option<Span>) -> Query {
        let own_groups = self.group_by(group_by);
        let mut out = match &self.shows {
            Shows::Window => window.clone(),
            Shows::Own(ql) => Query {
                ql: ql.trim().into(),
                ..Query::default()
            },
        };
        if !self.lanes.is_empty() {
            out.groups.clone_from(&self.lanes);
        } else if own_groups != group_by {
            // The names of the window's lanes mean nothing here.
            out.groups.clear();
        }
        out.group_by = own_groups;
        if let Some(marks) = &self.marks {
            out.markers.clone_from(marks);
        }
        (out.from, out.to, out.window) = if self.in_step {
            (window.from, window.to, window.window)
        } else {
            // The engine counts milliseconds and takes the last one too.
            let time = time.map(|time| (time.from().div_euclid(1_000), (time.to() - 1).div_euclid(1_000)));
            (time.map(|t| t.0), time.map(|t| t.1), None)
        };
        out
    }
}

/// Reads the saved list: each number once, and at most [`MOST`].
pub fn read(saved: &Value) -> Vec<Extra> {
    let mut out: Vec<Extra> = Vec::new();
    for extra in saved.as_array().into_iter().flatten().filter_map(Extra::read) {
        if out.len() < MOST && !out.iter().any(|other| other.number == extra.number) {
            out.push(extra);
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use debrief_core::model::Level;
    use debrief_core::query::TimeWindow;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).into()).collect()
    }

    #[test]
    fn a_page_has_a_number_and_a_new_one_gets_the_first_that_is_free() {
        for (page, want) in [
            ("timeline#2", Some(2)),
            ("timeline#17", Some(17)),
            ("timeline", None),
            ("timeline#", None),
            ("events#2", None),
            ("timeline#abc", None),
            ("timeline#0", None),
            ("timeline#02", None),
            ("timeline#+2", None),
            ("timeline#99999999999", None),
        ] {
            assert_eq!(number(page), want, "{page}");
        }
        for (open, want) in [
            (&[][..], 2),
            (&["timeline", "timeline#2", "timeline#4", "events"], 3),
            (&["timeline#2", "timeline#3", "timeline#x"], 4),
        ] {
            assert_eq!(free(open.iter().copied()), want, "{open:?}");
        }
        assert_eq!(Extra::new(7).title, "Timeline 7");
        assert_eq!(Extra::new(7).page(), "timeline#7");
    }

    #[test]
    fn what_was_saved_is_read_again() {
        let all = [
            Extra::new(3),
            Extra {
                title: "Errors WEB01".into(),
                shows: Shows::Own("level >= error".into()),
                lane_by: LaneBy::Field("MachineName".into()),
                marks: Some(strings(&["fatal"])),
                lanes: strings(&["a"]),
                in_step: false,
                ..Extra::new(2)
            },
            Extra {
                lane_by: LaneBy::Source,
                marks: Some(vec![]),
                ..Extra::new(4)
            },
            Extra {
                lane_by: LaneBy::Level,
                ..Extra::new(5)
            },
        ];
        assert_eq!(read(&all.iter().map(Extra::saved).collect()), all);
        // The names stay as they always were: saved workspaces hold them.
        assert_eq!(
            all[1].saved(),
            json!({"id": "timeline#2", "title": "Errors WEB01", "scope": "own", "ql": "level >= error", "lanes": "field",
                "laneField": "MachineName", "markers": ["fatal"], "groups": ["a"], "sync": false})
        );
    }

    #[test]
    fn what_makes_no_sense_gets_its_standard_value() {
        let nonsense = json!({"id": "timeline#2", "title": "  ", "scope": "x", "ql": 5, "lanes": "nope", "laneField": 1, "markers": "fatal",
            "groups": [1, "a", "a", ""], "sync": "yes"});
        let want = Extra {
            lanes: strings(&["a"]),
            ..Extra::new(2)
        };
        assert_eq!(Extra::read(&nonsense), Some(want));
        assert_eq!(Extra::read(&json!({"id": "timeline#2"})), Some(Extra::new(2)));
        let marks = Extra::read(&json!({"id": "timeline#2", "markers": [3, "error"]})).unwrap().marks;
        assert_eq!(marks, Some(strings(&["error"])));
        for other in [
            json!(null),
            json!("x"),
            json!([]),
            json!({}),
            json!({"id": "timeline"}),
            json!({"id": "events#2"}),
            json!({"id": 2}),
        ] {
            assert_eq!(Extra::read(&other), None, "{other}");
        }
    }

    #[test]
    fn nothing_saved_is_too_long() {
        let many: Vec<String> = (0..500).map(|n| n.to_string()).collect();
        let long = json!({"id": "timeline#2", "scope": "own", "lanes": "field", "title": "ü".repeat(200), "ql": "y".repeat(5_000),
            "laneField": "f".repeat(100), "markers": many, "groups": many});
        let read_one = Extra::read(&long).unwrap();
        assert_eq!(read_one.title, "ü".repeat(80));
        assert_eq!(read_one.shows, Shows::Own("y".repeat(4_000)));
        assert_eq!(read_one.lane_by, LaneBy::Field("f".repeat(80)));
        assert_eq!((read_one.marks.unwrap().len(), read_one.lanes.len()), (200, 200));
        let ids = |list: &Value| read(list).iter().map(|extra| extra.number).collect::<Vec<_>>();
        assert_eq!(
            ids(&json!([{"id": "timeline#2"}, {"id": "timeline#2", "title": "twice"}, 7, {"id": "timeline#3"}])),
            [2, 3]
        );
        assert!(read(&json!("nope")).is_empty());
        let many = (0..20).map(|n| json!({"id": format!("timeline#{}", n + 2)})).collect();
        assert_eq!(ids(&many), (2..14).collect::<Vec<_>>());
    }

    fn window() -> Query {
        Query {
            from: Some(10),
            to: Some(20),
            levels: vec![Level::Error],
            text: "boom".into(),
            ql: "MachineName = WEB01".into(),
            groups: strings(&["WEB01 · 100"]),
            markers: strings(&["fatal"]),
            sources: vec![3],
            ..Query::default()
        }
    }

    /// The question for these settings as it is sent, without what is empty.
    fn asked(change: impl FnOnce(&mut Extra), window: &Query, time: Option<Span>) -> Value {
        let mut extra = Extra::new(2);
        change(&mut extra);
        let question = extra.question(window, &strings(&["MachineName", "ProcessId"]), time);
        let mut sent = serde_json::to_value(question).unwrap();
        let empty = [json!(null), json!(""), json!([]), json!(false)];
        sent.as_object_mut().unwrap().retain(|_, value| !empty.contains(value));
        sent
    }

    #[test]
    fn each_timeline_asks_its_own_question() {
        let same = json!({"from": 10, "to": 20, "levels": ["Error"], "text": "boom", "ql": "MachineName = WEB01",
            "groupBy": ["MachineName", "ProcessId"], "groups": ["WEB01 · 100"], "markers": ["fatal"], "sources": [3]});
        let but = |change: Value| {
            let mut out = same.clone();
            for (name, value) in change.as_object().unwrap() {
                match value {
                    Value::Null => out.as_object_mut().unwrap().remove(name),
                    value => out.as_object_mut().unwrap().insert(name.clone(), value.clone()),
                };
            }
            out
        };
        let own = |ql: &str| Shows::Own(ql.into());
        let live = Query {
            window: Some(TimeWindow::Live { last_ms: 60_000 }),
            ..Query::default()
        };
        let time = Some(Span::new(1_000, 5_000));
        let (window, groups) = (&window(), json!(["MachineName", "ProcessId"]));
        let sent = |name: &str, got: Value, want: Value| assert_eq!(got, want, "{name}");
        sent("as the window", asked(|_| {}, window, None), same.clone());
        sent(
            "a query of its own, at the same time",
            asked(|e| e.shows = own("  level >= error  "), window, None),
            json!({"from": 10, "to": 20, "ql": "level >= error", "groupBy": groups}),
        );
        sent(
            "other lanes: the names of the window's mean nothing",
            asked(|e| e.lane_by = LaneBy::Level, window, None),
            but(json!({"groupBy": ["@level"], "groups": null})),
        );
        sent(
            "lanes of its own choice",
            asked(|e| (e.lane_by, e.lanes) = (LaneBy::Source, strings(&["a.log"])), window, None),
            but(json!({"groupBy": ["@source"], "groups": ["a.log"]})),
        );
        sent(
            "a field",
            asked(|e| e.lane_by = LaneBy::Field("User".into()), window, None),
            but(json!({"groupBy": ["User"], "groups": null})),
        );
        sent(
            "a field that nobody has chosen yet",
            asked(|e| e.lane_by = LaneBy::Field(String::new()), window, None),
            same.clone(),
        );
        sent(
            "marks of its own choice",
            asked(|e| e.marks = Some(strings(&["error"])), window, None),
            but(json!({"markers": ["error"]})),
        );
        sent(
            "marks with a query of its own",
            asked(|e| (e.shows, e.marks) = (own(""), Some(strings(&["warning"]))), window, None),
            json!({"from": 10, "to": 20, "groupBy": groups, "markers": ["warning"]}),
        );
        sent(
            "in step with new rows",
            asked(|_| {}, &live, None),
            json!({"groupBy": groups, "window": {"kind": "live", "lastMs": 60_000}}),
        );
        sent(
            "its own time: the last millisecond is in it, and the next one isn't",
            asked(|e| e.in_step = false, &live, time),
            json!({"from": 1, "to": 4, "groupBy": groups}),
        );
        sent(
            "its own time, all of it",
            asked(|e| e.in_step = false, window, None),
            but(json!({"from": null, "to": null})),
        );
    }
}
