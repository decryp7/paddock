//! The marker rules of a profile as somebody edits them: their order, switching one off, and each rule in words.

use debrief_core::condition::ConditionCfg;
use debrief_core::icons::IconCfg;
use debrief_core::profile::{is_badge, is_hex_color, DisabledMarkerCfg, MarkerCfg, Profile, MARKER_ICONS};
use std::collections::BTreeSet;

/// A rule in the list.
#[derive(Debug, Clone)]
pub struct Row {
    /// The rule.
    pub rule: MarkerCfg,
    /// Whether it is switched on.
    pub on: bool,
}

/// All rules in their order, the first match wins. A switched-off one stands where it stood before.
pub fn rows(profile: &Profile) -> Vec<Row> {
    let mut rows: Vec<Row> = profile
        .marker
        .iter()
        .map(|rule| Row {
            rule: rule.clone(),
            on: true,
        })
        .collect();
    let mut off: Vec<&DisabledMarkerCfg> = profile.debrief_disabled_markers.iter().collect();
    off.sort_by_key(|rule| rule.debrief_index.unwrap_or(usize::MAX));
    for rule in off {
        let at = rule.debrief_index.unwrap_or(usize::MAX).min(rows.len());
        rows.insert(
            at,
            Row {
                rule: rule.rule.clone(),
                on: false,
            },
        );
    }
    rows
}

/// Writes the rules back into the profile. Nothing else in it changes.
pub fn write(profile: &mut Profile, rows: &[Row]) {
    profile.marker = rows.iter().filter(|row| row.on).map(|row| row.rule.clone()).collect();
    let off = rows.iter().enumerate().filter(|(_, row)| !row.on);
    profile.debrief_disabled_markers = off
        .map(|(at, row)| DisabledMarkerCfg {
            rule: row.rule.clone(),
            debrief_index: Some(at),
        })
        .collect();
}

/// Moves a row to another place. Past an end it goes to that end.
pub fn shift<T>(rows: &mut Vec<T>, from: usize, to: usize) {
    if from < rows.len() {
        let row = rows.remove(from);
        rows.insert(to.min(rows.len()), row);
    }
}

/// The first letters that no rule has: 1 to 9, A to Z, 10 to 99. None when all are taken.
pub fn free_letters(rows: &[Row]) -> Option<String> {
    let taken: BTreeSet<String> = rows
        .iter()
        .filter_map(|row| row.rule.badge.as_ref())
        .map(|badge| badge.trim().to_lowercase())
        .collect();
    let numbers = |range: std::ops::RangeInclusive<u8>| range.map(|n| n.to_string());
    numbers(1..=9)
        .chain(('A'..='Z').map(|letter| letter.to_string()))
        .chain(numbers(10..=99))
        .find(|letters| !taken.contains(&letters.to_lowercase()))
}

/// The name, or the name with a number behind it, so that nobody has it yet.
fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut name = base.to_owned();
    let mut n = 2_u64;
    while taken(&name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

/// A name for a new kind that no other rule has. `own` is the one that is being edited.
pub fn free_kind(rows: &[Row], base: &str, own: Option<&str>) -> String {
    free_name(base, |name| own != Some(name) && rows.iter().any(|row| row.rule.kind == name))
}

/// A condition in words.
pub fn told(condition: &ConditionCfg) -> String {
    let field = match condition.field.as_str() {
        "@message" => "message",
        "@level" => "level",
        "@exception" => "exception",
        "@template" => "message template",
        "@source" => "source file",
        "@line" => "line number",
        other => other,
    };
    // The other spellings are those that `debrief-core` reads too.
    let (words, alone) = match condition.op.as_str() {
        "eq" | "=" | "==" => ("is", false),
        "ne" | "!=" => ("is not", false),
        "contains" | "~" => ("contains", false),
        "notContains" | "not_contains" | "!~" => ("does not contain", false),
        "matches" | "regex" => ("matches the pattern", false),
        "exists" => ("is there", true),
        "missing" => ("is missing", true),
        "gt" | ">" => ("is greater than", false),
        "lt" | "<" => ("is less than", false),
        "in" => ("is one of", false),
        other => (other, false),
    };
    match &condition.value {
        Some(debrief_core::condition::CondValue::List(values)) if !alone => format!("{field} {words} \"{}\"", values.join("\", \"")),
        Some(value) if !alone => format!("{field} {words} \"{}\"", value.text()),
        _ => format!("{field} {words}"),
    }
}

/// The conditions of a rule in words. All of them must be true.
pub fn all_told(when: &[ConditionCfg]) -> String {
    if when.is_empty() {
        return "every event".into();
    }
    when.iter().map(told).collect::<Vec<_>>().join(" and ")
}

/// Puts a picture into the profile, in place of one with the same name.
pub fn put_icon(profile: &mut Profile, icon: IconCfg) {
    profile.icon.retain(|other| other.name != icon.name);
    profile.icon.push(icon);
}

/// Takes the pictures out of the profile that no rule uses, a switched-off one and the look of a plugin's kind included.
pub fn drop_icons(profile: &mut Profile) {
    let used: BTreeSet<String> = (profile.marker.iter().map(|rule| &rule.icon))
        .chain(profile.debrief_disabled_markers.iter().map(|off| &off.rule.icon))
        .chain(profile.marker_override.iter().map(|other| &other.icon))
        .flatten()
        .cloned()
        .collect();
    profile.icon.retain(|icon| used.contains(&icon.name));
}

/// A name for the picture of a file, which neither Debrief nor the profile has: letters, digits, `-` and `_`.
pub fn icon_name(file: &str, profile: &Profile) -> String {
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let mut name = String::new();
    for c in stem.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            name.push(c);
        } else if !name.ends_with('-') {
            name.push('-');
        }
    }
    let name: String = name.trim_matches('-').chars().take(40).collect();
    let name = if name.is_empty() { "icon" } else { &name };
    free_name(name, |name| {
        MARKER_ICONS.contains(&name) || profile.icon.iter().any(|icon| icon.name == name)
    })
}

/// What is wrong with a look: its colour and its letters.
pub fn look_problems(colour: Option<&str>, badge: Option<&str>) -> Vec<&'static str> {
    let wrong = [
        (
            colour.is_some_and(|colour| !is_hex_color(colour)),
            "Write the colour as #RGB or #RRGGBB, for example #3987E5.",
        ),
        (
            badge.is_some_and(|badge| !is_badge(badge)),
            "Use one to three characters as letters, without spaces.",
        ),
    ];
    wrong.into_iter().filter(|(wrong, _)| *wrong).map(|(_, words)| words).collect()
}

/// What is wrong with a rule, to be said while somebody types. Debrief checks the whole profile again before it saves it.
pub fn problems(rule: &MarkerCfg) -> Vec<&'static str> {
    let mut out = Vec::new();
    if rule.kind.trim().is_empty() {
        out.push("Give the marker a name.");
    }
    out.extend(look_problems(rule.color.as_deref(), rule.badge.as_deref()));
    if rule.when.is_empty() {
        out.push("Add a condition. Without one the marker would stand at every event.");
    }
    out
}

/// A rule without its empty texts.
pub fn tidy(mut rule: MarkerCfg) -> MarkerCfg {
    for text in [
        &mut rule.label,
        &mut rule.description,
        &mut rule.icon,
        &mut rule.badge,
        &mut rule.shape,
        &mut rule.color,
    ] {
        text.take_if(|text| text.trim().is_empty());
    }
    rule
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use debrief_core::condition::CondValue;

    fn profile(toml: &str) -> Profile {
        let mut profile = Profile::from_toml(toml).unwrap();
        if !toml.contains("[[marker]]") {
            profile.marker.clear();
        }
        profile
    }

    fn rule(kind: &str) -> MarkerCfg {
        profile(&format!("[[marker]]\nkind='{kind}'")).marker.remove(0)
    }

    fn row(kind: &str, on: bool) -> Row {
        Row { rule: rule(kind), on }
    }

    fn with_letters(letters: impl IntoIterator<Item = String>) -> Vec<Row> {
        let row = |badge| Row {
            rule: MarkerCfg {
                badge: Some(badge),
                ..rule("k")
            },
            on: true,
        };
        letters.into_iter().map(row).collect()
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| format!("{}{}", row.rule.kind, if row.on { "" } else { " off" }))
            .collect()
    }

    #[test]
    fn a_switched_off_rule_comes_back_to_its_place() {
        let mut of = profile("name='x'\n[[marker]]\nkind='a'\n[[marker]]\nkind='c'");
        write(&mut of, &[row("a", true), row("b", false), row("c", true), row("d", false)]);
        assert_eq!(of.marker.iter().map(|rule| rule.kind.as_str()).collect::<Vec<_>>(), ["a", "c"]);
        let off = &of.debrief_disabled_markers;
        assert_eq!(
            off.iter()
                .map(|off| (off.rule.kind.as_str(), off.debrief_index))
                .collect::<Vec<_>>(),
            [("b", Some(1)), ("d", Some(3))]
        );
        assert_eq!(names(&rows(&of)), ["a", "b off", "c", "d off"]);
        // Written in another order, and one without a place.
        of.debrief_disabled_markers.swap(0, 1);
        of.debrief_disabled_markers[0].debrief_index = None;
        assert_eq!(names(&rows(&of)), ["a", "b off", "c", "d off"]);
        write(&mut of, &[row("a", true)]);
        assert_eq!((names(&rows(&of)), of.name.as_str()), (vec!["a".to_owned()], "x"));
    }

    #[test]
    fn a_rule_moves_up_and_down() {
        let cases = [(0, 2, [2, 3, 1]), (2, 0, [3, 1, 2]), (0, 99, [2, 3, 1]), (9, 0, [1, 2, 3])];
        for (from, to, want) in cases {
            let mut rows = vec![1, 2, 3];
            shift(&mut rows, from, to);
            assert_eq!(rows, want, "{from} to {to}");
        }
    }

    #[test]
    fn a_new_rule_gets_letters_and_a_name_that_nobody_has() {
        let free = |letters: Vec<String>| free_letters(&with_letters(letters));
        let digits = || (1..=9).map(|n: u8| n.to_string());
        let small = || ('a'..='z').map(|c| c.to_string());
        assert_eq!(free(vec![]).as_deref(), Some("1"));
        assert_eq!(free(vec!["1".into(), " 2 ".into()]).as_deref(), Some("3"));
        assert_eq!(free(digits().collect()).as_deref(), Some("A"));
        assert_eq!(free(digits().chain(["A".into(), "b".into()]).collect()).as_deref(), Some("C"));
        assert_eq!(free(digits().chain(small()).collect()).as_deref(), Some("10"));
        assert_eq!(
            free(digits().chain(small()).chain((10..=99).map(|n: u8| n.to_string())).collect()),
            None
        );
        let rows = [row("slow", true), row("slow-2", false)];
        assert_eq!(free_kind(&rows, "slow", None), "slow-3");
        assert_eq!(free_kind(&rows, "slow", Some("slow")), "slow");
        assert_eq!(free_kind(&rows, "fresh", None), "fresh");
    }

    #[test]
    fn a_rule_is_told_in_words() {
        let when = |field: &str, op: &str, value: Option<CondValue>| ConditionCfg {
            field: field.into(),
            op: op.into(),
            value,
        };
        let text = |text: &str| Some(CondValue::Text(text.into()));
        let cases = [
            (when("@level", "eq", text("Error")), "level is \"Error\""),
            (when("@exception", "exists", None), "exception is there"),
            (when("Foo", "matches", text("a+")), "Foo matches the pattern \"a+\""),
            (when("Foo", "missing", text("x")), "Foo is missing"),
            (when("Foo", "odd", text("x")), "Foo odd \"x\""),
            (when("Foo", "gt", None), "Foo is greater than"),
            (when("Foo", ">", Some(CondValue::Number(5.0))), "Foo is greater than \"5\""),
            (
                when("Id", "in", Some(CondValue::List(vec!["41".into(), "6008".into()]))),
                "Id is one of \"41\", \"6008\"",
            ),
        ];
        for (condition, want) in &cases {
            assert_eq!(told(condition), *want);
        }
        assert_eq!(
            all_told(&[cases[0].0.clone(), cases[1].0.clone()]),
            "level is \"Error\" and exception is there"
        );
        assert_eq!(all_told(&[]), "every event");
    }

    #[test]
    fn a_picture_stays_as_long_as_something_uses_it() {
        let svg = |name: &str, svg: &str| IconCfg {
            name: name.into(),
            svg: Some(svg.into()),
            png: None,
        };
        let mut of = profile("name='x'");
        for (name, text) in [("a", "1"), ("b", "2"), ("c", "3"), ("d", "4"), ("a", "5")] {
            put_icon(&mut of, svg(name, text));
        }
        let all = |of: &Profile| {
            of.icon
                .iter()
                .map(|icon| format!("{}{}", icon.name, icon.svg.as_deref().unwrap_or("")))
                .collect::<Vec<_>>()
        };
        assert_eq!(all(&of), ["b2", "c3", "d4", "a5"]);
        let uses = |icon: &str, on| Row {
            rule: MarkerCfg {
                icon: Some(icon.into()),
                ..rule("k")
            },
            on,
        };
        write(&mut of, &[uses("a", true), uses("b", false)]);
        of.marker_override = profile("[[marker_override]]\nkind='p/x'\nicon='c'").marker_override;
        drop_icons(&mut of);
        assert_eq!(all(&of), ["b2", "c3", "a5"]);
    }

    #[test]
    fn a_picture_is_called_like_its_file() {
        let mut of = profile("name='x'");
        for name in ["a", "a-2"] {
            put_icon(
                &mut of,
                IconCfg {
                    name: name.into(),
                    ..IconCfg::default()
                },
            );
        }
        let cases = [
            ("My Logo!.svg", "My-Logo"),
            ("a.svg", "a-3"),
            ("???.png", "icon"),
            ("bug.svg", "bug-2"),
            ("plain", "plain"),
        ];
        for (file, want) in cases {
            assert_eq!(icon_name(file, &of), want, "{file}");
        }
    }

    #[test]
    fn what_is_wrong_is_said_while_somebody_types() {
        let when = vec![ConditionCfg::new("f", "eq", CondValue::Text("1".into()))];
        let good = MarkerCfg { when, ..rule("k") };
        assert_eq!(problems(&good), [""; 0]);
        let bad = MarkerCfg {
            kind: " ".into(),
            color: Some("red".into()),
            badge: Some("ABCD".into()),
            ..rule("k")
        };
        assert_eq!(problems(&bad).len(), 4);
        let empty = MarkerCfg {
            badge: Some(String::new()),
            label: Some(" ".into()),
            color: Some("#fff".into()),
            lifecycle: true,
            ..good
        };
        assert_eq!(problems(&empty).len(), 1);
        let tidied = tidy(empty);
        assert_eq!(problems(&tidied), [""; 0]);
        assert_eq!(
            (tidied.badge, tidied.label, tidied.color.as_deref(), tidied.lifecycle),
            (None, None, Some("#fff"), true)
        );
    }
}
