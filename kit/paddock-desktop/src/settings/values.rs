//! How a setting's value is written for the person, read back from what was typed, and found by a search. Whether a value is allowed is
//! `paddock-settings`' decision alone.

use gpui::SharedString;
use gpui::text::t;
use paddock_settings::{FieldKind, SettingField, validate_field};
use serde_json::Value;

/// The unit a number is typed in, and how many of the stored ones it is.
pub(super) fn unit(kind: &FieldKind) -> Option<(u64, SharedString)> {
    match kind {
        FieldKind::Int { unit, .. } | FieldKind::Float { unit, .. } => Some((1, unit.clone()?.into())),
        _ => kind.measure().map(|measure| (measure.size, measure.name.into())),
    }
}

/// The value as it stands in its field.
pub(super) fn typed(kind: &FieldKind, value: &Value) -> String {
    match (value, unit(kind)) {
        (Value::Number(n), unit) if n.is_f64() || unit.as_ref().is_some_and(|u| u.0 > 1) => {
            let size = unit.map_or(1, |u| u.0) as f64;
            n.as_f64().map_or_else(|| n.to_string(), |n| (n / size).to_string())
        }
        (Value::String(text), _) => text.clone(),
        (Value::Array(items), _) => lines(items),
        _ => value.to_string(),
    }
}

fn lines(items: &[Value]) -> String {
    let texts: Vec<_> = items.iter().filter_map(Value::as_str).collect();
    texts.join("\n")
}

/// The value of what stands in a field. A text that is no number goes on as it is, and `paddock-settings` refuses it with its reason.
pub(super) fn read(kind: &FieldKind, text: &str) -> Value {
    match kind {
        FieldKind::Int { .. } | FieldKind::Float { .. } | FieldKind::Duration { .. } | FieldKind::Size { .. } => {
            let size = unit(kind).map_or(1, |(size, _)| size);
            let text = text.trim();
            match (text.parse::<i64>(), text.parse::<f64>()) {
                (Ok(whole), _) if size == 1 => whole.into(),
                (_, Ok(n)) if n.is_finite() => stored(n, size),
                _ => text.into(),
            }
        }
        FieldKind::StringList { .. } => text.lines().map(str::trim).filter(|l| !l.is_empty()).collect(),
        _ => text.into(),
    }
}

/// In the stored unit. 0.07 h are 252,000 ms, and not the 252,000.00000000003 that the computer counts.
fn stored(n: f64, size: u64) -> Value {
    let n = (n * size as f64 * 1e6).round() / 1e6;
    if n.fract() == 0.0 && n.abs() < 9e15 {
        return (n as i64).into();
    }
    n.into()
}

/// Whether a setting has the same value with both: 85 and 85.0 are one for a setting with fractions.
pub(super) fn same(field: &SettingField, a: &Value, b: &Value) -> bool {
    // conformance: dropped-error — a value that the setting refuses is never the same as one that it takes
    a == b || matches!((validate_field(field, a), validate_field(field, b)), (Ok(a), Ok(b)) if a == b)
}

/// The value in words, such as "Off" or "1 h".
pub fn words(kind: &FieldKind, value: &Value) -> SharedString {
    if let (Some(measure), Some(n)) = (kind.measure(), value.as_u64()) {
        let zero = kind.zero().filter(|_| n == 0 && !gpui::red(44));
        return zero.map_or_else(|| measure.amount(n).into(), |name| name.to_owned().into());
    }
    match (kind, value) {
        (_, Value::Bool(true)) => t("settings-on"),
        (_, Value::Bool(false)) => t("settings-off"),
        (FieldKind::Enum { options }, Value::String(v)) => {
            let known = options.iter().find(|o| o.value == *v);
            known.map_or(v, |o| &o.label).into()
        }
        (_, Value::Array(items)) if !items.is_empty() => lines(items).replace('\n', ", ").into(),
        (_, Value::Array(_)) => t("settings-none"),
        (_, Value::String(text)) if text.is_empty() => t("settings-not-set"),
        _ => match unit(kind) {
            Some((_, unit)) => format!("{} {unit}", typed(kind, value)).into(),
            None => typed(kind, value).into(),
        },
    }
}

/// What the field takes, such as "1 min to 24 h", and what 0 means there.
pub(super) fn limits(kind: &FieldKind) -> Option<String> {
    let limits = range(kind)?;
    Some(match kind.zero().filter(|_| !gpui::red(45)) {
        Some(name) => t("settings-zero").replace("{limits}", &limits).replace("{name}", name),
        None => limits,
    })
}

fn range(kind: &FieldKind) -> Option<String> {
    let to = |least: String, most: String| Some(t("settings-from-to").replace("{least}", &least).replace("{most}", &most));
    let count = |text: SharedString, most: &usize| Some(text.replace("{most}", &most.to_string()));
    let with = |unit: &Option<String>| unit.as_ref().map_or(String::new(), |u| format!(" {u}"));
    match kind {
        FieldKind::Int { min, max, unit, .. } => to(min.to_string(), format!("{max}{}", with(unit))),
        FieldKind::Float { min, max, unit, .. } => to(min.to_string(), format!("{max}{}", with(unit))),
        FieldKind::Duration {
            min_ms: least,
            max_ms: most,
            ..
        }
        | FieldKind::Size {
            min_bytes: least,
            max_bytes: most,
        } => {
            let measure = kind.measure()?;
            to(measure.amount(*least), measure.amount(*most))
        }
        FieldKind::Text { max_len, .. } => count(t("settings-most-characters"), max_len),
        FieldKind::StringList { max_items } => count(t("settings-most-lines"), max_items),
        FieldKind::Bool | FieldKind::Enum { .. } | FieldKind::Path { .. } => None,
    }
}

/// Everything that a search finds the setting by.
pub(super) fn text_of(section: &str, field: &SettingField) -> String {
    let more = match &field.kind {
        FieldKind::Enum { options } => options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>().join(" "),
        FieldKind::Int { unit, .. } | FieldKind::Float { unit, .. } => unit.clone().unwrap_or_default(),
        other => other.zero().unwrap_or_default().to_owned(),
    };
    format!("{} {} {} {more} {section}", field.label, field.description, field.key)
}

/// Whether every word of `asked` is in the text, however either is written: "logfolder", "log folder" and "logFolder" are the same, and a
/// word of four letters or more may have one slip.
pub(super) fn finds(text: &str, asked: &str) -> bool {
    let asked = split(asked);
    let joined: Vec<char> = split(text).concat();
    !asked.is_empty() && asked.iter().all(|word| is_in(&joined, word))
}

/// The words of a text: `logFolder`, `log_folder` and "Log folder" have the same two.
fn split(text: &str) -> Vec<Vec<char>> {
    let mut words: Vec<Vec<char>> = vec![Vec::new()];
    let mut before = ' ';
    for c in text.chars() {
        let hump = c.is_uppercase() && (before.is_lowercase() || before.is_numeric());
        if hump || !c.is_alphanumeric() {
            words.push(Vec::new());
        }
        if let Some(word) = words.last_mut().filter(|_| c.is_alphanumeric()) {
            word.extend(c.to_lowercase());
        }
        before = c;
    }
    words.retain(|w| !w.is_empty());
    words
}

fn is_in(text: &[char], word: &[char]) -> bool {
    let near = |length: usize| text.windows(length).any(|part| one_slip(part, word));
    text.windows(word.len()).any(|part| part == word) || (word.len() >= 4 && (word.len() - 1..=word.len() + 1).any(near))
}

/// Whether one letter more, less or other, or two neighbours the wrong way round, make one of the other.
fn one_slip(a: &[char], b: &[char]) -> bool {
    let same = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[same..], &b[same..]);
    match (a, b) {
        ([], rest) | (rest, []) => rest.len() <= 1,
        ([a1, a2, a_rest @ ..], [b1, b2, b_rest @ ..]) if a1 == b2 && a2 == b1 && a_rest == b_rest => true,
        ([_, a_rest @ ..], [_, b_rest @ ..]) => a_rest == b_rest || a_rest == b || a == b_rest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HOURS: FieldKind = FieldKind::Duration {
        min_ms: 3_600_000,
        max_ms: 86_400_000,
        zero: None,
    };
    const SIZE: FieldKind = FieldKind::Size {
        min_bytes: 1 << 20,
        max_bytes: 1 << 30,
    };
    const LIST: FieldKind = FieldKind::StringList { max_items: 3 };
    const NUMBER: FieldKind = FieldKind::Float {
        min: 0.0,
        max: 9.0,
        step: 0.5,
        unit: None,
    };

    fn int(unit: Option<&str>) -> FieldKind {
        FieldKind::Int {
            min: 1,
            max: 10,
            step: 1,
            unit: unit.map(Into::into),
        }
    }

    fn pause(max_ms: u64, zero: Option<&str>) -> FieldKind {
        FieldKind::Duration {
            min_ms: 0,
            max_ms,
            zero: zero.map(Into::into),
        }
    }

    #[test]
    fn a_value_is_typed_in_its_unit_and_read_back() {
        let [milliseconds, seconds] = [1500, 30_000].map(|max_ms| pause(max_ms, None));
        for (kind, value, text) in [
            (int(None), json!(7), "7"),
            (NUMBER, json!(1.5), "1.5"),
            (NUMBER, json!(85), "85"),
            (HOURS, json!(5_400_000), "1.5"),
            (HOURS, json!(252_000), "0.07"),
            (milliseconds, json!(250), "250"),
            (seconds.clone(), json!(0), "0"),
            (seconds, json!(250), "0.25"),
            (SIZE, json!(10 << 20), "10"),
            (LIST, json!(["a b", "c"]), "a b\nc"),
            (LIST, json!([]), ""),
            (FieldKind::Path { dir: true }, json!("/tmp"), "/tmp"),
        ] {
            assert_eq!(typed(&kind, &value), text);
            assert_eq!(read(&kind, text), value, "{text}");
        }
        assert_eq!(typed(&NUMBER, &json!(85.0)), "85");
        assert_eq!(read(&LIST, " a \r\n\n b"), json!(["a", "b"]));
        // What is no number is not guessed at.
        for text in ["", "1,5", "ten", "inf", "NaN", "1 h"] {
            assert_eq!(read(&HOURS, text), json!(text));
        }
        // Not a whole number: `paddock-settings` says so.
        assert_eq!(read(&int(None), " 2.5 "), json!(2.5));
    }

    #[test]
    fn a_whole_number_is_the_same_with_a_fraction_of_nothing() {
        let field = SettingField::new("limit", "Limit", NUMBER, 5);
        assert!(same(&field, &json!(5), &json!(5.0)) && !same(&field, &json!(5), &json!(5.5)));
        // One that isn't allowed is never another's.
        assert!(!same(&field, &json!(99), &json!(5)));
    }

    #[test]
    fn values_and_limits_in_words() {
        let choice = FieldKind::Enum {
            options: vec![paddock_settings::EnumOption::new("a", "First")],
        };
        for (kind, value, text) in [
            (FieldKind::Bool, json!(false), "Off"),
            (FieldKind::Bool, json!(true), "On"),
            (SIZE, json!(10 << 20), "10 MB"),
            (int(None), json!(7), "7"),
            (HOURS, json!(5_400_000), "90 min"),
            (pause(30_000, None), json!(0), "0 s"),
            (pause(30_000, Some("No pause")), json!(0), "No pause"),
            (pause(30_000, Some("No pause")), json!(2000), "2 s"),
            (choice.clone(), json!("a"), "First"),
            (choice, json!("gone"), "gone"),
            (LIST, json!(["a", "b"]), "a, b"),
            (LIST, json!([]), "None"),
            (FieldKind::Path { dir: true }, json!(""), "Not set"),
            (int(Some("lines")), json!(3), "3 lines"),
        ] {
            assert_eq!(words(&kind, &value), text);
        }
        let limits = |kind| limits(&kind).unwrap_or_default();
        assert_eq!(limits(HOURS), "1 h to 24 h");
        assert_eq!(limits(pause(30_000, None)), "0 s to 30 s");
        assert_eq!(limits(pause(30_000, Some("No pause"))), "0 s to 30 s; 0 means “No pause”");
        assert_eq!(limits(int(Some("lines"))), "1 to 10 lines");
        assert_eq!(limits(LIST), "at most 3, one per line");
        assert_eq!(limits(SIZE), "1 MB to 1 GB");
        assert_eq!(limits(FieldKind::Bool), "");
    }

    #[test]
    fn a_search_forgives_one_slip() {
        let text = "Folder of the log logFolder Diagnostics";
        for asked in [
            "log",
            "logfolder",
            "log-folder",
            "LOG folder",
            "logFolder",
            "diagnsotics",
            "foldr",
            "foolder",
            "folter",
            "ostics",
        ] {
            assert!(finds(text, asked), "{asked}");
        }
        for asked in ["", " - ", "lgo", "fodlre", "log colour"] {
            assert!(!finds(text, asked), "{asked}");
        }
    }
}
