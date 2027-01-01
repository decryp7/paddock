//! Markers of a plugin. Their rules belong to the plugin; a profile can only switch such a kind off or give it another look.

use debrief_core::api::MarkerKind;
use debrief_core::condition::ConditionCfg;
use debrief_core::profile::{MarkerOverrideCfg, Profile};

/// The plugin of a kind. None for the kinds of the profile and of Debrief itself.
pub fn plugin(kind: &MarkerKind) -> Option<&str> {
    Some(kind.owner.as_str()).filter(|owner| !matches!(*owner, "profile" | "builtin"))
}

/// The plugin that a kind's name says: `<plugin>/<kind>`.
fn named(kind: &str) -> Option<&str> {
    kind.rsplit_once('/').map(|(plugin, _)| plugin).filter(|plugin| !plugin.is_empty())
}

/// A plugin's kind in the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Its name.
    pub kind: String,
    /// Its plugin.
    pub plugin: String,
    /// What it is called.
    pub label: String,
    /// The plugin's rule. None when the kind is switched off: then Debrief doesn't know it.
    pub when: Option<Vec<ConditionCfg>>,
    /// Whether the profile gives it another look.
    pub restyled: bool,
}

/// Whether an entry changes the look.
fn restyles(entry: &MarkerOverrideCfg) -> bool {
    let bare = MarkerOverrideCfg {
        kind: entry.kind.clone(),
        enabled: entry.enabled,
        ..MarkerOverrideCfg::default()
    };
    *entry != bare
}

/// The kinds of plugins in the order of Debrief, then those that are switched off, so that somebody can switch them on again.
pub fn rows(kinds: &[MarkerKind], profile: &Profile) -> Vec<Row> {
    let restyled = |kind: &str| profile.marker_override.iter().any(|entry| entry.kind == kind && restyles(entry));
    let mut rows: Vec<Row> = kinds
        .iter()
        .filter_map(|kind| {
            Some(Row {
                kind: kind.kind.clone(),
                plugin: plugin(kind)?.into(),
                label: kind.label.clone(),
                when: Some(kind.when.clone()),
                restyled: restyled(&kind.kind),
            })
        })
        .collect();
    for entry in profile.marker_override.iter().filter(|entry| entry.enabled == Some(false)) {
        if let Some(plugin) = named(&entry.kind).filter(|_| !rows.iter().any(|row| row.kind == entry.kind)) {
            rows.push(Row {
                kind: entry.kind.clone(),
                plugin: plugin.into(),
                label: entry.label.clone().unwrap_or_else(|| entry.kind.clone()),
                when: None,
                restyled: restyled(&entry.kind),
            });
        }
    }
    rows
}

/// Changes the entry of a kind. An entry that says nothing any more goes.
fn change(profile: &mut Profile, kind: &str, how: impl FnOnce(&mut MarkerOverrideCfg)) {
    let all = &mut profile.marker_override;
    let at = all.iter().position(|entry| entry.kind == kind).unwrap_or_else(|| {
        all.push(MarkerOverrideCfg {
            kind: kind.into(),
            ..MarkerOverrideCfg::default()
        });
        all.len() - 1
    });
    how(&mut all[at]);
    if all[at].enabled.is_none() && !restyles(&all[at]) {
        all.remove(at);
    }
}

/// Switches a kind on or off. Its look stays.
pub fn switch(profile: &mut Profile, kind: &str, on: bool) {
    change(profile, kind, |entry| entry.enabled = (!on).then_some(false));
}

/// Gives a kind another look: what `look` says, and nothing of what was said before. An empty text says nothing. Whether the kind is on stays.
pub fn restyle(profile: &mut Profile, kind: &str, look: &MarkerOverrideCfg) {
    let said = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
    change(profile, kind, |entry| {
        *entry = MarkerOverrideCfg {
            kind: kind.into(),
            enabled: entry.enabled,
            label: said(&look.label),
            color: said(&look.color),
            icon: said(&look.icon),
            badge: said(&look.badge),
            shape: said(&look.shape),
            description: said(&look.description),
        };
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use debrief_core::condition::CondValue;

    fn profile(toml: &str) -> Profile {
        Profile::from_toml(toml).unwrap()
    }

    fn kind(name: &str, owner: &str, label: &str) -> MarkerKind {
        MarkerKind {
            kind: name.into(),
            owner: owner.into(),
            role: None,
            label: label.into(),
            lifecycle: false,
            color: None,
            icon: None,
            badge: None,
            shape: None,
            description: None,
            when: vec![ConditionCfg::new("@level", "eq", CondValue::Text("Fatal".into()))],
        }
    }

    fn look(toml: &str) -> MarkerOverrideCfg {
        profile(&format!("[[marker_override]]\nkind='x'\n{toml}")).marker_override.remove(0)
    }

    #[test]
    fn the_kinds_of_plugins_are_listed_and_those_switched_off_behind_them() {
        let kinds = [
            kind("mine", "profile", "Mine"),
            kind("error", "builtin", "Error"),
            kind("p/crash", "p", "Crash"),
        ];
        let of = profile(
            "[[marker_override]]\nkind='p/crash'\ncolor='#123'\n\
             [[marker_override]]\nkind='p/stop'\nenabled=false\nlabel='Stopped'\n\
             [[marker_override]]\nkind='p/go'\nenabled=false\n\
             [[marker_override]]\nkind='p/quiet'\nlabel='not switched off'\n\
             [[marker_override]]\nkind='no plugin'\nenabled=false",
        );
        let rows = rows(&kinds, &of);
        let told: Vec<_> = rows
            .iter()
            .map(|row| {
                format!(
                    "{} of {}: {}, {}, {}",
                    row.kind,
                    row.plugin,
                    row.label,
                    row.when.is_some(),
                    row.restyled
                )
            })
            .collect();
        assert_eq!(
            told,
            [
                "p/crash of p: Crash, true, true",
                "p/stop of p: Stopped, false, true",
                "p/go of p: p/go, false, false"
            ]
        );
        assert_eq!(rows[0].when, Some(kinds[2].when.clone()));
    }

    #[test]
    fn a_kind_is_switched_off_and_gets_another_look() {
        let mut of = profile("name='x'");
        switch(&mut of, "p/a", false);
        restyle(&mut of, "p/a", &look("color='#fff'\nbadge='X'\nlabel=' '"));
        restyle(&mut of, "p/b", &look("label='B'"));
        let want = profile(
            "[[marker_override]]\nkind='p/a'\nenabled=false\ncolor='#fff'\nbadge='X'\n\
             [[marker_override]]\nkind='p/b'\nlabel='B'",
        );
        assert_eq!(of.marker_override, want.marker_override);
        // A new look replaces the whole old one, and the kind stays switched off.
        restyle(&mut of, "p/a", &look("shape='square'"));
        assert_eq!(
            (of.marker_override[0].color.as_deref(), of.marker_override[0].enabled),
            (None, Some(false))
        );
        // On again, it keeps its look; without a look too, nothing is left.
        switch(&mut of, "p/a", true);
        assert_eq!(
            (of.marker_override[0].shape.as_deref(), of.marker_override[0].enabled),
            (Some("square"), None)
        );
        restyle(&mut of, "p/a", &look(""));
        restyle(&mut of, "p/b", &look("label=''"));
        assert_eq!(of.marker_override, []);
    }
}
