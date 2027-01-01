//! What the tab "Wake devices" says about the other computers and about this one.

use crate::pages::parts::Tone;
use crate::pages::words::ago;
use dyno_core::time::Timestamp;
use dyno_core::wol::wake::{SendResult, ROUNDS};
use dyno_core::wol::{ItemState, Neighbour, NeighbourState, ReadinessItem, ReadinessKind};
use dyno_core::wol::{SecureOnEdit, WolDevice, WolDeviceInput, WolOutcome};

/// When the system heard from a computer on the network.
pub(super) fn heard(state: NeighbourState) -> &'static str {
    match state {
        NeighbourState::Reachable => "Answered a moment ago",
        NeighbourState::Stale | NeighbourState::Unknown => "Seen on the network",
        NeighbourState::Probe => "Being checked",
        NeighbourState::Permanent => "Set by hand",
    }
}

/// How the last wake of a computer went, and when it was.
pub(super) fn last_wake(device: &WolDevice, now: Timestamp) -> String {
    match &device.last_wake {
        None => "Not woken yet".into(),
        Some(last) => format!("{}, {}", last.summary.trim_end_matches('.'), ago(last.at, now)),
    }
}

/// Whether a wake did what it was for. A test wants an answer; without a test all that can be known is that everything was sent.
pub(super) fn tone(outcome: &WolOutcome) -> Tone {
    let sent = !outcome.sent.is_empty() && outcome.sent.iter().all(|s| s.error.is_none() && s.sent > 0);
    match outcome {
        o if o.cancelled => Tone::Info,
        o if o.tested && o.answered.is_some() => Tone::Good,
        o if !o.tested && sent => Tone::Good,
        _ => Tone::Warning,
    }
}

/// "Through en0 to 192.0.2.255: 3 of 3 sent".
pub(super) fn sent(result: &SendResult) -> String {
    let error = result.error.as_ref().map(|e| format!(", {e}")).unwrap_or_default();
    format!(
        "Through {} to {}: {} of {ROUNDS} sent{error}",
        result.interface, result.dest, result.sent
    )
}

/// What Dyno found about waking this computer, for the page.
#[derive(Debug, PartialEq)]
pub(super) struct Finding {
    pub title: String,
    pub verdict: &'static str,
    pub tone: Tone,
    pub about: String,
    pub fix: Option<String>,
}

pub(super) fn finding(item: &ReadinessItem) -> Finding {
    let title = match item.kind {
        ReadinessKind::NicWake => "Network card",
        ReadinessKind::OsSetting => "Wake for network access",
        ReadinessKind::FastStartup => "Fast startup",
        ReadinessKind::SleepMode => "Kind of sleep",
        ReadinessKind::Firmware => "BIOS or UEFI setting",
    };
    let (verdict, tone, about, fix) = match &item.state {
        ItemState::Ok { note } => ("Fine", Tone::Good, note, None),
        ItemState::Problem { note, fix } => ("Needs a change", Tone::Warning, note, Some(fix.clone())),
        ItemState::CantTell { reason } => ("Not known", Tone::Info, reason, None),
    };
    Finding {
        title: item
            .subject
            .as_ref()
            .map_or_else(|| title.into(), |subject| format!("{title}: {subject}")),
        verdict,
        tone,
        about: about.clone(),
        fix,
    }
}

/// An empty form.
pub(super) fn nobody() -> WolDeviceInput {
    WolDeviceInput {
        id: None,
        name: String::new(),
        mac: String::new(),
        last_ip: None,
        interface: None,
        secure_on: SecureOnEdit::Keep,
    }
}

/// The form for a saved computer. Its password is not in it, because nobody gets it back from the agent.
pub(super) fn of_device(device: &WolDevice) -> WolDeviceInput {
    WolDeviceInput {
        id: Some(device.id),
        name: device.name.clone(),
        mac: device.mac.to_string(),
        last_ip: device.last_ip.clone(),
        interface: device.interface.clone(),
        ..nobody()
    }
}

/// The form for a computer that was seen on the network.
pub(super) fn of_neighbour(near: &Neighbour) -> WolDeviceInput {
    WolDeviceInput {
        name: near.name.value().cloned().flatten().unwrap_or_default(),
        mac: near.mac.to_string(),
        last_ip: Some(near.ip.clone()),
        interface: Some(near.interface.clone()),
        ..nobody()
    }
}

/// What happens to the saved password: a typed one takes its place, and else it stays or goes.
pub(super) fn password(typed: &str, removes: bool) -> SecureOnEdit {
    match (typed.trim(), removes) {
        ("", true) => SecureOnEdit::Clear,
        ("", false) => SecureOnEdit::Keep,
        (typed, _) => SecureOnEdit::Set { password: typed.into() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::time::MINUTE;
    use dyno_core::wol::{Answer, AnswerHow, LastWake, Mac};

    fn outcome(tested: bool, error: Option<&str>) -> WolOutcome {
        WolOutcome {
            sent: vec![SendResult {
                interface: "en0".into(),
                dest: "192.0.2.255".into(),
                bytes: 102,
                sent: if error.is_some() { 1 } else { 3 },
                error: error.map(Into::into),
            }],
            answered: None,
            tested,
            elapsed_secs: 3,
            timed_out: false,
            cancelled: false,
            unseen: None,
            message: String::new(),
        }
    }

    #[test]
    fn a_wake_is_judged_by_what_it_was_for() {
        assert_eq!(tone(&outcome(false, None)), Tone::Good);
        assert_eq!(tone(&outcome(false, Some("no route"))), Tone::Warning);
        let mut nothing_sent = outcome(false, None);
        nothing_sent.sent.clear();
        assert_eq!(tone(&nothing_sent), Tone::Warning);
        let mut tested = outcome(true, None);
        assert_eq!(tone(&tested), Tone::Warning, "nobody answered");
        tested.answered = Some(Answer {
            how: AnswerHow::Ping,
            after_secs: 12,
            new_ip: None,
        });
        assert_eq!(tone(&tested), Tone::Good);
        tested.cancelled = true;
        assert_eq!(tone(&tested), Tone::Info);

        let sent = |error| sent(&outcome(false, error).sent[0]);
        assert_eq!(sent(None), "Through en0 to 192.0.2.255: 3 of 3 sent");
        assert_eq!(sent(Some("no route")), "Through en0 to 192.0.2.255: 1 of 3 sent, no route");
    }

    #[test]
    fn the_last_wake_is_said_with_its_age() {
        let mut device = WolDevice::default();
        assert_eq!(last_wake(&device, Timestamp(0)), "Not woken yet");
        device.last_wake = Some(LastWake {
            at: Timestamp(0),
            ok: true,
            tested: true,
            summary: "It answered.".into(),
        });
        assert_eq!(last_wake(&device, Timestamp(5 * MINUTE)), "It answered, 5 minutes ago");
    }

    #[test]
    fn each_finding_has_its_verdict_in_words() {
        let of = |kind, subject: Option<&str>, state| {
            finding(&ReadinessItem {
                kind,
                subject: subject.map(Into::into),
                state,
            })
        };
        let on = || ItemState::Ok { note: "On.".into() };
        let fine = of(ReadinessKind::NicWake, Some("en0"), on());
        assert_eq!((fine.title.as_str(), fine.verdict, fine.fix), ("Network card: en0", "Fine", None));
        let state = ItemState::Problem {
            note: "It is on.".into(),
            fix: "Turn it off.".into(),
        };
        let problem = of(ReadinessKind::FastStartup, None, state);
        assert_eq!((problem.verdict, problem.fix.as_deref()), ("Needs a change", Some("Turn it off.")));
        let state = ItemState::CantTell { reason: "Hidden.".into() };
        let hidden = of(ReadinessKind::Firmware, None, state);
        assert_eq!((hidden.verdict, hidden.about.as_str()), ("Not known", "Hidden."));
        assert_eq!(of(ReadinessKind::OsSetting, None, on()).title, "Wake for network access");
        assert_eq!(of(ReadinessKind::SleepMode, None, on()).title, "Kind of sleep");
    }

    #[test]
    fn a_form_begins_with_what_is_known_and_never_with_a_password() {
        let mac = Mac([0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
        let saved = WolDevice {
            id: 7,
            name: "Attic".into(),
            mac,
            secure_on: true,
            ..WolDevice::default()
        };
        let form = of_device(&saved);
        assert_eq!(
            (form.id, form.name.as_str(), form.secure_on),
            (Some(7), "Attic", SecureOnEdit::Keep)
        );
        assert_eq!(Mac::parse(&form.mac).ok(), Some(mac));
        let near = Neighbour {
            mac,
            ip: "192.0.2.7".into(),
            interface: "en0".into(),
            state: NeighbourState::Stale,
            name: dyno_core::metrics::Reading::Available(None),
        };
        let form = of_neighbour(&near);
        assert_eq!(
            (form.id, form.name.as_str(), form.last_ip.as_deref()),
            (None, "", Some("192.0.2.7"))
        );
        assert_eq!(nobody().secure_on, SecureOnEdit::Keep);
        let words = [
            NeighbourState::Reachable,
            NeighbourState::Stale,
            NeighbourState::Probe,
            NeighbourState::Permanent,
            NeighbourState::Unknown,
        ]
        .map(heard);
        assert_eq!(
            words,
            [
                "Answered a moment ago",
                "Seen on the network",
                "Being checked",
                "Set by hand",
                "Seen on the network"
            ]
        );
    }

    #[test]
    fn a_password_that_nobody_touches_stays() {
        assert_eq!(password("", false), SecureOnEdit::Keep);
        assert_eq!(password(" ", true), SecureOnEdit::Clear);
        let new = SecureOnEdit::Set {
            password: "01:02:03:04".into(),
        };
        assert_eq!([password("01:02:03:04", false), password("01:02:03:04 ", true)], [new.clone(), new]);
    }
}
