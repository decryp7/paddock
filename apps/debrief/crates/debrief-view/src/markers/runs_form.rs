//! The form in which somebody says what starts and what stops a run. `debrief-core` checks what it says and plans the change of the profile.

use crate::order::plain;
use debrief_core::profile::{MarkerCfg, Profile};
use debrief_core::spans::{SpanCfg, SpanDraft, SpanPlan, Trigger};

/// What starts or stops a run. The form keeps both answers, so nothing is lost when somebody looks at the other one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Side {
    /// A text in the message, not a marker.
    pub by_text: bool,
    /// The markers.
    pub markers: Vec<String>,
    /// The pattern of the text.
    pub text: String,
    /// Whether capitals count in it.
    pub capitals: bool,
}

impl Side {
    fn marker(kind: &str) -> Self {
        Self {
            markers: vec![kind.into()],
            ..Self::default()
        }
    }

    fn pattern(text: &str) -> Self {
        Self {
            by_text: true,
            text: text.into(),
            ..Self::default()
        }
    }

    fn trigger(&self) -> Trigger {
        if self.by_text {
            Trigger::Pattern {
                pattern: self.text.clone(),
                case_sensitive: self.capitals,
            }
        } else {
            Trigger::Markers {
                kinds: self.markers.clone(),
            }
        }
    }
}

/// The form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    /// What the runs are called.
    pub label: String,
    /// The name of the rule that is being edited. It stays. None: a new rule, which gets its name from its label.
    pub editing: Option<String>,
    /// What starts a run.
    pub start: Side,
    /// What stops it.
    pub stop: Side,
    /// The field whose values are told apart. Empty: a run belongs to its lane.
    pub field: String,
    /// The longest time that is normal, for example `12h`. Empty: any.
    pub longest: String,
    /// A start while one is running ends that one.
    pub restarts: bool,
    /// The colour. Empty: Debrief's own.
    pub colour: String,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            label: String::new(),
            editing: None,
            start: Side::marker("start"),
            stop: Side::marker("stop"),
            field: String::new(),
            longest: String::new(),
            restarts: true,
            colour: String::new(),
        }
    }
}

/// A beginning for the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    /// The start and stop markers of each lane.
    Service,
    /// Lines that say that a process started or ended, told apart by the process.
    Process,
}

const STARTED: &str = r"\b(process|application|service|worker)\b.{0,40}\b(started|starting|launched)\b";
const STOPPED: &str =
    r"\b(process|application|service|worker)\b.{0,40}\b(exited|exiting|stopped|stopping|terminated|shut ?down|shutting down)\b";

impl Form {
    /// The form with a beginning. A rule that is being edited keeps what it is called.
    #[must_use]
    pub fn with(self, preset: Preset) -> Self {
        let (label, start, stop, field) = match preset {
            Preset::Service => ("Service running", Side::marker("start"), Side::marker("stop"), ""),
            Preset::Process => ("Process", Side::pattern(STARTED), Side::pattern(STOPPED), "ProcessId"),
        };
        Self {
            label: if self.editing.is_some() { self.label } else { label.into() },
            start,
            stop,
            field: field.into(),
            ..self
        }
    }

    /// A rule of the profile in the form.
    pub fn read(rule: &SpanCfg) -> Self {
        let side = |kinds: Vec<String>| Side {
            markers: kinds,
            ..Side::default()
        };
        Self {
            label: rule.label.clone().unwrap_or_else(|| rule.kind.clone()),
            editing: Some(rule.kind.clone()),
            start: side(rule.start.list()),
            stop: side(rule.stop.list()),
            field: rule.per.strip_prefix("field:").unwrap_or("").trim().into(),
            longest: rule.max_duration.clone().unwrap_or_default(),
            restarts: rule.restart_on_start,
            colour: rule.color.clone().unwrap_or_default(),
        }
    }

    /// What the form says, for `debrief-core`.
    pub fn draft(&self) -> SpanDraft {
        let said = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        SpanDraft {
            kind: self.editing.clone().unwrap_or_else(|| name(&self.label)),
            label: self.label.trim().into(),
            start: self.start.trigger(),
            stop: self.stop.trigger(),
            per: said(&self.field).map_or_else(|| "instance".into(), |field| format!("field:{field}")),
            max_duration: said(&self.longest),
            restart_on_start: Some(self.restarts),
            color: said(&self.colour),
        }
    }
}

/// The name of a rule from what it is called: small letters, digits and dashes, without accents.
pub fn name(label: &str) -> String {
    let mut name = String::new();
    for c in plain(label).chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c.to_ascii_lowercase());
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    name.truncate(64);
    let name = name.trim_end_matches('-');
    if name.is_empty() { "run" } else { name }.into()
}

/// Writes what `debrief-core` planned into the profile. Nothing is written when a part of the plan can't be read.
pub fn write(profile: &mut Profile, plan: &SpanPlan) -> Result<(), serde_json::Error> {
    let spans: Vec<SpanCfg> = plan
        .spans
        .iter()
        .map(|span| serde_json::from_value(span.clone()))
        .collect::<Result<_, _>>()?;
    let markers: Vec<MarkerCfg> = plan
        .markers
        .iter()
        .map(|rule| serde_json::from_value(rule.clone()))
        .collect::<Result<_, _>>()?;
    profile.span = spans;
    for rule in markers {
        match profile.marker.iter_mut().find(|other| other.kind == rule.kind) {
            Some(other) => *other = rule,
            None => profile.marker.push(rule),
        }
    }
    Ok(())
}

/// Switches a rule on or off.
pub fn switch(profile: &mut Profile, kind: &str, on: bool) {
    for rule in profile.span.iter_mut().filter(|rule| rule.kind == kind) {
        rule.enabled = on;
    }
}

/// Takes a rule out of the profile. The markers it was made from stay.
pub fn remove(profile: &mut Profile, kind: &str) {
    profile.span.retain(|rule| rule.kind != kind);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use debrief_core::profile::CompiledProfile;
    use serde_json::json;

    fn profile(toml: &str) -> Profile {
        Profile::from_toml(toml).unwrap()
    }

    #[test]
    fn a_rule_gets_its_name_from_what_it_is_called() {
        let cases = [
            ("Service running", "service-running"),
            ("  Ünïcode / job #2 ", "unicode-job-2"),
            ("!!!", "run"),
        ];
        for (label, want) in cases {
            assert_eq!(name(label), want, "{label}");
        }
        assert_eq!(name(&"x".repeat(100)).len(), 64);
        assert_eq!(name(&format!("{} y", "x".repeat(63))), "x".repeat(63));
    }

    #[test]
    fn the_form_says_what_debrief_checks() {
        let form = Form {
            label: "Batch job".into(),
            field: "ProcessId".into(),
            longest: " 12h ".into(),
            colour: "#abc".into(),
            ..Form::default()
        };
        let markers = |kinds: &[&str]| Trigger::Markers {
            kinds: kinds.iter().map(|kind| (*kind).to_owned()).collect(),
        };
        let want = SpanDraft {
            kind: "batch-job".into(),
            label: "Batch job".into(),
            start: markers(&["start"]),
            stop: markers(&["stop"]),
            per: "field:ProcessId".into(),
            max_duration: Some("12h".into()),
            restart_on_start: Some(true),
            color: Some("#abc".into()),
        };
        assert_eq!(form.draft(), want);
        let bare = Form {
            start: Side {
                capitals: true,
                ..Side::pattern("up")
            },
            stop: Side::default(),
            ..Form::default()
        }
        .draft();
        let pattern = Trigger::Pattern {
            pattern: "up".into(),
            case_sensitive: true,
        };
        assert_eq!((bare.start, bare.stop), (pattern, markers(&[])));
        assert_eq!((bare.per.as_str(), bare.max_duration, bare.color), ("instance", None, None));
    }

    #[test]
    fn a_beginning_fills_the_form_and_keeps_an_old_name() {
        let service = Form::default().with(Preset::Process).with(Preset::Service);
        assert_eq!(
            service,
            Form {
                label: "Service running".into(),
                ..Form::default()
            }
        );
        let editing = Form {
            label: "Mine".into(),
            editing: Some("old-name".into()),
            longest: "1h".into(),
            ..Form::default()
        };
        let process = editing.with(Preset::Process);
        assert_eq!((process.label.as_str(), process.longest.as_str()), ("Mine", "1h"));
        assert_eq!(process.draft().kind, "old-name");
        // Debrief accepts what the beginning says, and finds its lines.
        let compiled = CompiledProfile::compile(Profile::default_profile()).unwrap();
        let (errors, _, checked) = debrief_core::spans::draft::check(&process.draft(), &compiled.profile, &compiled.markers);
        assert!(errors.is_empty(), "{errors:?}");
        let classifier = checked.unwrap().classifier;
        let edge = |message: &str| {
            let mut record = debrief_core::model::Record::new(1);
            record.message = message.into();
            format!("{:?}", classifier.edge(&record))
        };
        assert_eq!(edge("The process 7 was started."), "Start");
        assert_eq!(edge("Service W3SVC is shutting down"), "Stop");
        assert_eq!(edge("nothing happened"), "Other");
    }

    #[test]
    fn a_rule_comes_into_the_form_and_out_again_as_it_was() {
        let of = profile(
            "[[marker]]\nkind='a'\n[[marker]]\nkind='b'\n[[marker]]\nkind='c'\n\
             [[span]]\nkind='svc'\nstart=['a','b']\nstop='c'\nper='field: Worker'\nmax_duration='1h'\nrestart_on_start=false\ncolor='#fff'\nenabled=false\n\
             [[span]]\nkind='x'\nlabel='X'\nstart='a'\nstop='c'",
        );
        let form = Form::read(&of.span[0]);
        // All markers of the rule: with only the first one, saving would throw the others away.
        assert_eq!(form.start.markers, ["a", "b"]);
        assert_eq!((form.label.as_str(), form.field.as_str(), form.restarts), ("svc", "Worker", false));
        let plain = Form::read(&of.span[1]);
        assert_eq!((plain.label.as_str(), plain.field.as_str(), plain.longest.as_str()), ("X", "", ""));
        let compiled = CompiledProfile::compile(of).unwrap();
        let (_, _, checked) = debrief_core::spans::draft::check(&form.draft(), &compiled.profile, &compiled.markers);
        let mut of = compiled.profile.clone();
        write(&mut of, &checked.unwrap().plan).unwrap();
        assert_eq!(of.span.len(), 2);
        let back = Form::read(of.span.iter().find(|rule| rule.kind == "svc").unwrap());
        assert_eq!(back, form);
        assert!(
            of.span.iter().any(|rule| rule.kind == "svc" && !rule.enabled),
            "nobody switched it on"
        );
    }

    #[test]
    fn the_planned_rules_are_written_whole_or_not_at_all() {
        let mut of = profile("[[marker]]\nkind='svc-start'\n[[marker]]\nkind='other'");
        let plan = |spans: serde_json::Value| SpanPlan {
            span: json!({}),
            spans: spans.as_array().unwrap().clone(),
            markers: vec![
                json!({ "kind": "svc-start", "lifecycle": true }),
                json!({ "kind": "svc-stop", "lifecycle": true }),
            ],
        };
        assert!(write(&mut of, &plan(json!([{ "kind": "no start" }]))).is_err());
        assert_eq!((of.marker.len(), of.marker[0].lifecycle), (2, false));
        write(
            &mut of,
            &plan(json!([{ "kind": "run", "start": "a", "stop": "b" }, { "kind": "svc", "start": "svc-start", "stop": "svc-stop" }])),
        )
        .unwrap();
        let markers: Vec<_> = of.marker.iter().map(|rule| (rule.kind.as_str(), rule.lifecycle)).collect();
        assert_eq!(markers, [("svc-start", true), ("other", false), ("svc-stop", true)]);
        switch(&mut of, "svc", false);
        assert_eq!(of.span.iter().map(|rule| rule.enabled).collect::<Vec<_>>(), [true, false]);
        remove(&mut of, "run");
        assert_eq!(of.span.iter().map(|rule| rule.kind.as_str()).collect::<Vec<_>>(), ["svc"]);
    }
}
