//! What is said of a part of the program that can fail.

use gpui::SharedString;
use gpui::text::t;
use paddock_health::{RepairAction, ServiceHealth, ServiceState};

/// The short words of the program's own causes, by their [`paddock_health::Cause::code`].
pub type Words = fn(&str) -> Option<SharedString>;

/// How it stands: "Stopped".
pub(super) fn state(service: &ServiceHealth, words: Option<Words>) -> SharedString {
    let own = || words?(service.cause.as_ref()?.code.as_deref()?);
    match service.state {
        ServiceState::Ok => t("health-ok"),
        ServiceState::Starting => t("health-starting"),
        ServiceState::Repairing => t("health-repairing"),
        ServiceState::Quarantined => t("health-off"),
        ServiceState::Degraded => own().unwrap_or_else(|| t("health-limited")),
        ServiceState::Down => own().unwrap_or_else(|| t("health-stopped")),
    }
}

/// The name at the start of a sentence: "the log store" becomes "Log store". A name keeps its letters.
pub(super) fn name(label: &str) -> String {
    let bare = label.strip_prefix("the ").or_else(|| label.strip_prefix("The "));
    let Some(bare) = bare else { return label.to_owned() };
    let word = bare.split(' ').next().unwrap_or_default();
    let mut letters = bare.chars();
    match letters.next() {
        // "the iPhone link" and "the S3 bucket" stay as they are.
        Some(first) if !word.chars().any(char::is_uppercase) => first.to_uppercase().chain(letters).collect(),
        _ => bare.to_owned(),
    }
}

/// What the button does that brings it back: "Restart log store".
pub(super) fn repair(action: RepairAction, label: &str) -> SharedString {
    let of = |text: SharedString| {
        let bare = label.strip_prefix("the ").unwrap_or(label);
        text.replace("{name}", bare).into()
    };
    match action {
        RepairAction::Restart => of(t("health-restart")),
        RepairAction::Reset => of(t("health-reset")),
        RepairAction::Install => of(t("health-install")),
        RepairAction::LiftQuarantine => of(t("health-allow")),
        RepairAction::Retry => t("health-retry"),
        RepairAction::OpenSettings => t("health-settings"),
        RepairAction::UseFallback => t("health-fallback"),
        RepairAction::OpenLoginItems => t("health-login-items"),
    }
}

/// The faults in one line, "Log store: Stopped" or how many there are, and their number. What is being repaired needs nobody, so it counts only
/// when there is nothing else.
pub(super) fn line<'a>(faults: impl Iterator<Item = &'a ServiceHealth> + Clone, words: Option<Words>) -> Option<(usize, String)> {
    let repairs = |s: &&ServiceHealth| s.state == ServiceState::Repairing;
    let open: Vec<_> = faults.clone().filter(|s| !repairs(s)).collect();
    let (many, those) = if open.is_empty() {
        (t("health-many-repairing"), faults.collect())
    } else {
        (t("health-many"), open)
    };
    let count = those.len();
    let line = match those.first()? {
        first if count == 1 => format!("{}: {}", name(&first.label), state(first, words)),
        _ => many.replace("{count}", &count.to_string()),
    };
    Some((count, line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_health::Cause;

    fn service(label: &str, state: ServiceState, code: Option<&str>) -> ServiceHealth {
        ServiceHealth {
            service: "store".into(),
            label: label.into(),
            state,
            cause: Some(code.map_or_else(|| Cause::new("It failed."), |code| Cause::new("It failed.").code(code))),
            repair: None,
        }
    }

    #[test]
    fn each_state_has_its_word_and_a_cause_may_have_a_better_one() {
        let own: Words = |code| (code == "agent.paused").then(|| "Paused".into());
        let of = |state_, code| state(&service("the agent", state_, code), Some(own)).to_string();
        use ServiceState::{Degraded, Down, Ok, Quarantined, Repairing, Starting};
        let plain = [Ok, Starting, Degraded, Down, Quarantined, Repairing].map(|s| of(s, Some("agent.other")));
        assert_eq!(
            plain,
            ["Working", "Starting", "Limited", "Stopped", "Switched off", "Being repaired"]
        );
        let known = [Ok, Starting, Degraded, Down, Quarantined, Repairing].map(|s| of(s, Some("agent.paused")));
        assert_eq!(known, ["Working", "Starting", "Paused", "Paused", "Switched off", "Being repaired"]);
        assert_eq!(of(Down, None), "Stopped");
    }

    #[test]
    fn a_name_begins_a_sentence_and_keeps_its_own_letters() {
        let of = [
            "the log store",
            "The log store",
            "the iPhone link",
            "the S3 bucket",
            "llama.cpp server",
            "Sample itself",
        ]
        .map(name);
        assert_eq!(
            of,
            [
                "Log store",
                "Log store",
                "iPhone link",
                "S3 bucket",
                "llama.cpp server",
                "Sample itself"
            ]
        );
        assert_eq!(repair(RepairAction::Restart, "the log store"), "Restart log store");
    }

    #[test]
    fn the_line_names_one_fault_and_counts_several() {
        let fault = service("the log store", ServiceState::Down, None);
        let repairs = service("the agent", ServiceState::Repairing, None);
        let line = |all: &[&ServiceHealth]| line(all.iter().copied(), None).map(|(count, line)| format!("{count} {line}"));
        assert_eq!(line(&[]), None);
        assert_eq!(line(&[&fault]).as_deref(), Some("1 Log store: Stopped"));
        assert_eq!(line(&[&fault, &fault]).as_deref(), Some("2 2 parts need you"));
        // Nobody has to do anything for one that is being repaired.
        assert_eq!(line(&[&repairs, &fault]).as_deref(), Some("1 Log store: Stopped"));
        assert_eq!(line(&[&repairs]).as_deref(), Some("1 Agent: Being repaired"));
        assert_eq!(line(&[&repairs, &repairs]).as_deref(), Some("2 2 parts are being repaired"));
    }
}
