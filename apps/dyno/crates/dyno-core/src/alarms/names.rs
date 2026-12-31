//! What the rules are called.

use super::custom::CustomAlertRule;
use super::feed::Source;

/// Written in capitals wherever they stand in a rule's name.
const SHORT_FORMS: [&str; 8] = ["cpu", "gpu", "ssd", "ram", "tcp", "udp", "dns", "ip"];

/// The name of a rule: what the person called it, or in words what Dyno calls it.
pub fn of_rule(rule: &str, own: &[CustomAlertRule]) -> String {
    let id = Source::Threshold.name_in(rule);
    let own = own.iter().find(|own| Some(own.id.as_str()) == id);
    own.map_or_else(|| of_key(rule), |own| own.name.clone())
}

/// The words of a rule's key: "threshold:gpu-load" is "GPU load", "alert:longHighCpu" is "Long high CPU".
pub fn of_key(key: &str) -> String {
    let name = key.split_once(':').map_or(key, |(_, name)| name);
    let mut words: Vec<String> = Vec::new();
    let mut begins = true;
    let mut before_was_small = false;
    for c in name.chars() {
        if matches!(c, '-' | '_') || c.is_whitespace() {
            begins = true;
            continue;
        }
        if begins || (c.is_uppercase() && before_was_small) {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut() {
            word.extend(c.to_lowercase());
        }
        (begins, before_was_small) = (false, c.is_lowercase());
    }
    for word in &mut words {
        if SHORT_FORMS.contains(&word.as_str()) {
            *word = word.to_uppercase();
        }
    }
    let name = words.join(" ");
    let mut letters = name.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => key.into(),
    }
}
