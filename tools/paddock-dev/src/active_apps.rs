//! The active apps of train and branch CI: the one accessor of `docs/ci-active-apps.toml` (ER-42).
//!
//! The user decided on 2026-11-24 to run the foundation only (the shared crates, the ui packages, paddock-dev, conformance, icons,
//! eslint and the workflow and gates checks) and to bring the apps back one at a time: train and branch CI plan the foundation plus
//! the apps the set names, and no job of another app is dispatched. Since decision 892 of 2026-12-22 the nightly reads the set too: it plans
//! the foundation and the apps the set names, and the demo (reference) apps beside them while the file's `nightly_demos` is on (it is off since
//! decision 907 of 2026-12-22); every app runs once a week (`weekly-apps.yml`, one call of ci.yml per app, which asks for the app by name)
//! and a failure there is a fix item, never a red nightly.
//!
//! Its readers: `./dev plan --ci` (an inactive app gets no leg, a `::notice::inactive: ...` line, a line in the job summary, and the
//! `inactive` list of the declared scope, [`crate::run_scope`]), `./dev plan --ci --app` (an app's own workflow: `false` and
//! `inactive=true` for an inactive app), `./dev ci scope` (an app workflow's scope line) and `./dev ci verdict --tag --app` (a tag rests
//! only on a run that covered the app, ER-15). An app made active is planned in full by the run whose base did not have it active
//! ([`resume`]), so activating an app is one line in the file plus that first full run. docs/ci-schedules.md, "Active apps", is the
//! how-to.

use paddock_approvals::{Approver, Claim, Verdict};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The file, relative to the repository root.
pub const FILE: &str = "docs/ci-active-apps.toml";

/// The set, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveApps {
    /// The apps train and branch CI plan beside the foundation.
    pub active: BTreeSet<String>,
    /// Whether the nightly plans the demo apps beside the active ones (decision 907 of 2026-12-22). Missing in the file: yes.
    pub nightly_demos: bool,
    /// The day of the decision (`YYYY-MM-DD`).
    pub decided: String,
    /// Who decided (the user).
    pub by: String,
    /// Why.
    pub reason: String,
    /// The order in which the inactive apps are planned to come back (data for people; the planner reads only `active`).
    pub next: Vec<String>,
}

fn is_day(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter()
            .enumerate()
            .all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
}

fn names(t: &toml::Table, key: &str) -> Result<Vec<String>, String> {
    let list = t
        .get(key)
        .and_then(toml::Value::as_array)
        .ok_or_else(|| format!("{FILE}: `{key}` is missing or not a list of app names"))?;
    let mut out = Vec::new();
    for v in list {
        let name = v
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("{FILE}: `{key}` holds {v:?}, not an app name"))?;
        if out.iter().any(|n| n == name) {
            return Err(format!("{FILE}: `{key}` names {name} twice"));
        }
        out.push(name.to_string());
    }
    Ok(out)
}

impl ActiveApps {
    /// The set from the file's text; an unknown key, a missing field or a malformed name is an error, never "no app" (ER-33).
    pub fn parse(text: &str) -> Result<ActiveApps, String> {
        let t: toml::Table = text.parse().map_err(|e| format!("{FILE} is not TOML: {e}"))?;
        if let Some(k) = t
            .keys()
            .find(|k| !["active", "nightly_demos", "decided", "by", "reason", "next"].contains(&k.as_str()))
        {
            return Err(format!(
                "{FILE}: unknown key {k:?} (keys: active, nightly_demos, decided, by, reason, next)"
            ));
        }
        let text_of = |k: &str| -> Result<String, String> {
            t.get(k)
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .ok_or_else(|| format!("{FILE}: `{k}` is missing or empty"))
        };
        let decided = text_of("decided")?;
        // Which apps run is the user's decision, and the one judge of an approval is `paddock_approvals` (user decision 125).
        match Claim::from_word(t.get("by").and_then(toml::Value::as_str)).verdict("by", Approver::User, "by = \"user\"") {
            Verdict::Approved => {}
            Verdict::Missing { line_to_add } => return Err(format!("{FILE}: `by` is missing: the user records {line_to_add}")),
            Verdict::Mismatch { why } | Verdict::Stale { why } => return Err(format!("{FILE}: {why}")),
        }
        if !is_day(&decided) {
            return Err(format!("{FILE}: `decided` {decided:?} is not a day (YYYY-MM-DD)"));
        }
        let nightly_demos = match t.get("nightly_demos") {
            None => true,
            Some(toml::Value::Boolean(b)) => *b,
            Some(v) => return Err(format!("{FILE}: `nightly_demos` holds {v:?}, not true or false")),
        };
        Ok(ActiveApps {
            active: names(&t, "active")?.into_iter().collect(),
            nightly_demos,
            decided,
            by: text_of("by")?,
            reason: text_of("reason")?,
            next: names(&t, "next")?,
        })
    }

    /// The set of the checkout at `root`.
    pub fn load(root: &Path) -> Result<ActiveApps, String> {
        let text = std::fs::read_to_string(root.join(FILE)).map_err(|e| format!("{FILE} cannot be read ({e})"))?;
        ActiveApps::parse(&text)
    }

    /// `Err` when `active` or `next` names an app the tree does not have (`apps/<app>/paddock.ci.json`): a typo must not turn an
    /// app off or claim one on.
    pub fn check_known(&self, apps: &BTreeSet<String>) -> Result<(), String> {
        match self.active.iter().chain(&self.next).find(|a| !apps.contains(*a)) {
            Some(a) => Err(format!("{FILE} names {a}, which is not an app (no apps/{a}/paddock.ci.json)")),
            None => Ok(()),
        }
    }
}

/// The apps active at a revision, read through `file_at`: without the file every app (before the set existed every app ran); with a
/// file that cannot be read none (fail closed: [`resume`] then plans the head's active apps in full).
pub fn active_at(apps: &BTreeSet<String>, file_at: &dyn Fn(&str) -> Result<Option<String>, String>) -> Result<BTreeSet<String>, String> {
    Ok(match file_at(FILE)? {
        None => apps.clone(),
        Some(text) => ActiveApps::parse(&text).map(|a| a.active).unwrap_or_default(),
    })
}

/// The apps main's runs of a revision answer for (the green-main guard): the active ones and, while that revision's `nightly_demos` is on,
/// `demos`. A revision from before the file or the key, and a file that cannot be read, counts the demos (fail closed).
pub fn answered_at(
    apps: &BTreeSet<String>,
    demos: &BTreeSet<String>,
    file_at: &dyn Fn(&str) -> Result<Option<String>, String>,
) -> Result<BTreeSet<String>, String> {
    Ok(match file_at(FILE)? {
        None => apps.clone(),
        Some(text) => match ActiveApps::parse(&text) {
            Ok(set) if !set.nightly_demos => set.active,
            Ok(set) => &set.active | demos,
            Err(_) => demos.clone(),
        },
    })
}

/// Whether this run is a full check, the nightly's kind: a `schedule` event, or the `os_full` input of the nightly's call of ci.yml
/// (which also marks its manual dispatch and a manual ask for the full check).
pub fn full_check(env: &dyn Fn(&str) -> Option<String>) -> bool {
    env("GITHUB_EVENT_NAME").as_deref() == Some("schedule") || env("PLAN_FULL_OS").is_some_and(|v| v == "true" || v == "1")
}

/// The apps a run plans beside the active ones: a full check plans the demo (reference) apps, `demos`
/// ([`crate::plan_ci::bundle_capable`], the one definition of a demo, whether docs/ci-rule54.toml sets a phase or not), while the set's
/// `nightly_demos` is on (decisions 892 and 907 of 2026-12-22). Any other run plans none beside the set. An inactive app that is not here
/// is not planned and not green.
pub fn planned_beside_active(set: &ActiveApps, env: &dyn Fn(&str) -> Option<String>, demos: BTreeSet<String>) -> BTreeSet<String> {
    if set.nightly_demos && full_check(env) {
        demos
    } else {
        BTreeSet::new()
    }
}

/// The scheduled run that tests the inactive apps: weekly-apps.yml (every app leg of ci.yml, the demos too), and debrief.yml's own schedule.
pub const WEEKLY_RUN: &str = "the weekly run";

/// Which run tests an app the set does not name, by its contract (`apps/<app>/paddock.ci.json`): the one phrase of every text that says so.
/// A leg of ci.yml (`cargo`, the demos too) or an app with its own workflow is the weekly run's, and an app whose contract declares
/// neither has no CI at all. `None`: the text knows only the app's name, so it says the condition.
pub fn tested_by(contract: Option<&Value>) -> &'static str {
    let Some(c) = contract else {
        return "the weekly run (unless its paddock.ci.json declares no CI)";
    };
    if c.get("cargo").is_some() || c["workflow"].as_str().is_some_and(|w| !w.is_empty()) {
        WEEKLY_RUN
    } else {
        "no CI (its paddock.ci.json declares none)"
    }
}

/// [`tested_by`] for a list of apps, grouped: `dyno, pitwall by the weekly run; pacenotes by no CI (...)`. `contracts` are the graph's.
pub fn tested_by_each(apps: &BTreeSet<String>, contracts: &BTreeMap<String, Value>) -> String {
    let mut groups: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for app in apps {
        groups
            .entry(tested_by(Some(contracts.get(app).unwrap_or(&Value::Null))))
            .or_default()
            .push(app);
    }
    groups
        .iter()
        .map(|(by, apps)| format!("{} by {by}", apps.join(", ")))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Whether an app's own workflow plans the app whatever the set says: its scheduled run (the weekly full run of an inactive app,
/// debrief.yml) and the manual full check. The nightly's plan of ci.yml does not ask this, it asks [`planned_beside_active`].
pub fn own_full_run(env: &dyn Fn(&str) -> Option<String>) -> bool {
    full_check(env)
}

/// The inactive apps of a run: the apps the set does not name, less `beside` (what a full check plans beside the set,
/// [`planned_beside_active`]) and the ones the run asks for by name (`also`: an app's own gates, `PLAN_APP`, a tag of it or a weekly
/// call of ci.yml).
pub fn inactive(set: &ActiveApps, apps: &BTreeSet<String>, beside: &BTreeSet<String>, also: &[&str]) -> BTreeSet<String> {
    apps.iter()
        .filter(|a| !set.active.contains(*a) && !beside.contains(*a) && !also.contains(&a.as_str()))
        .cloned()
        .collect()
}

/// Takes the apps a full check does not plan out of the ones whose installers it would build; the reason, when that leaves none to build.
pub fn take_unplanned(wanted: &mut BTreeSet<String>, inactive: &BTreeSet<String>) -> Option<String> {
    let off: Vec<String> = wanted.intersection(inactive).cloned().collect();
    wanted.retain(|a| !inactive.contains(a));
    (!off.is_empty() && wanted.is_empty()).then(|| {
        format!(
            "a full check (the nightly) builds installers only for the apps it plans, and {FILE} leaves out {}: the landing run that reaches one builds its installers",
            off.join(", ")
        )
    })
}

/// Takes the inactive apps out of a plan (`apps`, `kinds`, the graph's selection and `cargoOnly`) and lists them as the plan's
/// `inactive`, so nothing downstream (the matrix, the declared scope) plans them and the output names them. A plan
/// with none is left as it is.
pub fn apply(plan: &mut Value, inactive: &BTreeSet<String>) {
    if inactive.is_empty() {
        return;
    }
    let off = |a: &str| inactive.contains(a);
    if let Some(apps) = plan["apps"].as_array_mut() {
        apps.retain(|a| !a.as_str().is_some_and(off));
    }
    if let Some(kinds) = plan["kinds"].as_object_mut() {
        kinds.retain(|a, _| !off(a));
    }
    if let Some(graph) = plan["graph"].as_object_mut() {
        graph.retain(|id, _| !id.strip_prefix("app:").is_some_and(off));
    }
    if let Some(only) = plan["cargoOnly"].as_array_mut() {
        only.retain(|p| !p.as_str().and_then(|p| p.strip_prefix("app:")).is_some_and(off));
    }
    plan["inactive"] = json!(inactive);
}

/// The apps active here and not at the run's base (made active by the change): each is planned in full, every leg and both halves,
/// whatever the change reached, so the activating commit's run is the app's first full run. Returns them.
pub fn resume(plan: &mut Value, base_active: &BTreeSet<String>, head_inactive: &BTreeSet<String>, apps: &BTreeSet<String>) -> Vec<String> {
    let resumed: Vec<String> = apps
        .iter()
        .filter(|a| !base_active.contains(*a) && !head_inactive.contains(*a))
        .cloned()
        .collect();
    for app in &resumed {
        if !plan["apps"].is_array() {
            plan["apps"] = json!([]);
        }
        if let Some(a) = plan["apps"].as_array_mut()
            && !a.iter().any(|x| x == app.as_str())
        {
            a.push(json!(app));
        }
        if !plan["kinds"].is_object() {
            plan["kinds"] = json!({});
        }
        plan["kinds"][app.as_str()] = json!(["rust", "ui"]);
        if let Some(graph) = plan["graph"].as_object_mut() {
            graph.remove(&format!("app:{app}"));
        }
        if let Some(only) = plan["cargoOnly"].as_array_mut() {
            only.retain(|p| p.as_str() != Some(&format!("app:{app}")));
        }
    }
    if !resumed.is_empty()
        && let Some(a) = plan["apps"].as_array_mut()
    {
        let mut names: Vec<String> = a.iter().filter_map(Value::as_str).map(str::to_string).collect();
        names.sort();
        names.dedup();
        *a = names.into_iter().map(Value::String).collect();
    }
    resumed
}

/// The line a plan prints for its inactive apps (log, notice and job summary); `None` when every app is planned.
pub fn line(inactive: &BTreeSet<String>, contracts: &BTreeMap<String, Value>) -> Option<String> {
    (!inactive.is_empty()).then(|| {
        format!(
            "inactive: {} ({FILE} does not name them: no job of theirs runs here, nothing of theirs is green; tested: {})",
            inactive.iter().cloned().collect::<Vec<_>>().join(", "),
            tested_by_each(inactive, contracts)
        )
    })
}

/// What a red nightly means (the green-main rule of 2026-11-24): failures in the foundation or an app the nightly plans stop the
/// next train; failures in another inactive app are that app's fix items (they block its tag, never a train).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NightlyRed {
    /// The failed jobs that stop the next train, as `workflow: job`.
    pub blocking: Vec<String>,
    /// The failed jobs of each inactive app, as `workflow: job`: its fix items.
    pub fix_items: BTreeMap<String, Vec<String>>,
}

/// The app a failed job of a nightly belongs to, `None` for the foundation: an app's own workflow (`debrief.yml`, `<app>-*.yml`),
/// a job whose entry in the run's scope line (`expected`, also under a caller's `<job> / ` prefix) has an `app` leg, or a nightly
/// installers job (`installers (<App>, ...)`, a name the planner does not write: registered in docs/known-copies.toml).
pub fn app_of_job(workflow: &str, job: &str, apps: &BTreeSet<String>, expected: &crate::run_scope::ExpectedMap) -> Option<String> {
    if let Some(a) = crate::plan::app_of_workflow(&format!(".gitea/workflows/{workflow}"), apps) {
        return Some(a.to_string());
    }
    if let Some(a) = crate::run_scope::lookup_entry(expected, job)
        .and_then(|e| e.leg.get("app"))
        .filter(|a| apps.contains(*a))
    {
        return Some(a.clone());
    }
    let lower = crate::run_scope::strip_caller(job).to_ascii_lowercase();
    apps.iter()
        .find(|a| lower.starts_with(&format!("installers ({}", a.to_ascii_lowercase())))
        .cloned()
}

/// Sorts a nightly's failed jobs (`(workflow file, job name)`) by [`NightlyRed`]. `nightly_apps` are the apps the nightly answers for
/// ([`answered_at`] its commit).
pub fn classify_nightly(
    failed: &[(String, String)],
    nightly_apps: &BTreeSet<String>,
    apps: &BTreeSet<String>,
    expected: &crate::run_scope::ExpectedMap,
) -> NightlyRed {
    let mut red = NightlyRed::default();
    for (workflow, job) in failed {
        let what = format!("{workflow}: {job}");
        match app_of_job(workflow, job, apps, expected) {
            Some(app) if !nightly_apps.contains(&app) => red.fix_items.entry(app).or_default().push(what),
            _ => red.blocking.push(what),
        }
    }
    red
}

/// A registry for tests that need one: no app active, the usual `next` list. Tests read this, never the repository's live
/// `docs/ci-active-apps.toml`, which a trial or the user changes (the activated trial of run 9891 failed four tests that read it).
#[cfg(test)]
pub const TEST_FIXTURE: &str = "decided = \"2026-11-24\"\nby = \"user\"\nreason = \"a fixture registry\"\nactive = []\nnext = [\"dyno\", \"pitwall\", \"debrief\", \"pitcrew\"]\n";

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str =
        "decided = \"2026-11-24\"\nby = \"user\"\nreason = \"foundation first\"\nactive = []\nnext = [\"dyno\", \"pitwall\"]\n";

    fn apps() -> BTreeSet<String> {
        ["debrief", "dyno", "pitwall", "shell-demo"].map(String::from).into()
    }

    #[test]
    fn the_set_is_read_strictly_and_names_only_known_apps() {
        let set = ActiveApps::parse(TEXT).unwrap();
        assert!(set.active.is_empty());
        assert_eq!(set.next, ["dyno", "pitwall"]);
        assert_eq!(set.check_known(&apps()), Ok(()));
        for bad in [
            TEXT.replace("active = []", "active = [\"dyno\", \"dyno\"]"),
            TEXT.replace("active = []", "active = \"dyno\""),
            TEXT.replace("active = []\n", ""),
            TEXT.replace("2026-11-24", "24.11.2026"),
            format!("{TEXT}actve = []\n"),
            format!("{TEXT}nightly_demos = \"no\"\n"),
        ] {
            assert!(ActiveApps::parse(&bad).is_err(), "{bad}");
        }
        let typo = ActiveApps::parse(&TEXT.replace("active = []", "active = [\"dyon\"]")).unwrap();
        assert!(typo.check_known(&apps()).unwrap_err().contains("dyon"));
    }

    #[test]
    fn the_decision_is_the_users_and_no_other_approver_or_word_counts() {
        assert!(ActiveApps::parse(TEXT).is_ok());
        for (who, want) in [("coordinator", "needs the user"), ("an agent", "must be"), ("", "`by`")] {
            let e = ActiveApps::parse(&TEXT.replace("by = \"user\"", &format!("by = \"{who}\""))).unwrap_err();
            assert!(e.contains(want), "{who:?}: {e}");
        }
        assert!(
            ActiveApps::parse(&TEXT.replace("by = \"user\"\n", ""))
                .unwrap_err()
                .contains("`by`")
        );
    }

    fn env_of(event: &str, full_os: bool) -> impl Fn(&str) -> Option<String> {
        let event = event.to_string();
        move |k: &str| match k {
            "GITHUB_EVENT_NAME" => Some(event.clone()),
            "PLAN_FULL_OS" if full_os => Some("true".to_string()),
            _ => None,
        }
    }

    fn demos() -> BTreeSet<String> {
        ["shell-demo".to_string()].into()
    }

    /// Decision 892 of 2026-12-22: the nightly plans the active apps and the demos, never the other apps; the inactive ones are named
    /// and are not green (ER-33). Mutating `inactive` to count an app that is neither active nor a demo as planned fails this.
    #[test]
    fn the_nightly_plans_the_active_apps_and_the_demos_and_names_every_other_app_inactive() {
        let mut set = ActiveApps::parse(TEXT).unwrap();
        let nightly = env_of("schedule", true);
        assert!(set.nightly_demos, "a file without the key: the nightly plans the demos");
        let beside = planned_beside_active(&set, &nightly, demos());
        assert_eq!(beside, demos());
        let off = inactive(&set, &apps(), &beside, &[]);
        assert_eq!(
            off,
            ["debrief", "dyno", "pitwall"].map(String::from).into(),
            "only the demo is planned: {off:?}"
        );
        // A manual full check (os_full) is the nightly's kind; a train, a branch and a push plan nothing beside the set.
        assert_eq!(planned_beside_active(&set, &env_of("workflow_dispatch", true), demos()), demos());
        for event in ["push", "workflow_dispatch", "pull_request"] {
            let none = planned_beside_active(&set, &env_of(event, false), demos());
            assert!(none.is_empty(), "{event}");
            assert_eq!(
                inactive(&set, &apps(), &none, &[]),
                apps(),
                "{event}: the demo is inactive there too"
            );
        }
        // Making an app active is one line, and the nightly then plans it.
        set.active.insert("dyno".into());
        assert!(!inactive(&set, &apps(), &beside, &[]).contains("dyno"));
        // An app's own gates, a tag and a weekly call of ci.yml ask for the app by name.
        assert!(!inactive(&set, &apps(), &BTreeSet::new(), &["pitwall"]).contains("pitwall"));
        // An app's own workflow plans its app on a scheduled run (debrief.yml's weekly run) and on a manual full check.
        assert!(own_full_run(&env_of("schedule", false)) && own_full_run(&env_of("workflow_dispatch", true)));
        assert!(!own_full_run(&env_of("push", false)));
    }

    /// Decision 907 of 2026-12-22: with `nightly_demos = false` a full check plans nothing beside the active apps, and the runs of that commit
    /// answer for no demo. Mutating either reader to ignore the setting fails this.
    #[test]
    fn with_the_demos_switched_off_the_nightly_plans_and_answers_for_the_active_apps_only() {
        let text = |on: bool| TEXT.replace("active = []", &format!("active = [\"dyno\"]\nnightly_demos = {on}"));
        let dyno: BTreeSet<String> = ["dyno".to_string()].into();
        for full in [env_of("schedule", true), env_of("workflow_dispatch", true)] {
            let off = ActiveApps::parse(&text(false)).unwrap();
            let beside = planned_beside_active(&off, &full, demos());
            assert!(beside.is_empty(), "{beside:?}");
            assert!(inactive(&off, &apps(), &beside, &[]).contains("shell-demo"));
            assert_eq!(
                planned_beside_active(&ActiveApps::parse(&text(true)).unwrap(), &full, demos()),
                demos()
            );
        }
        let answered = |file: Option<String>| answered_at(&apps(), &demos(), &|_| Ok(file.clone())).unwrap();
        assert_eq!(answered(Some(text(false))), dyno);
        assert_eq!(answered(Some(text(true))), &dyno | &demos());
        // A commit from before the key, one from before the file, and a file that cannot be read: the demos count (fail closed).
        assert_eq!(answered(Some(TEXT.to_string())), demos());
        assert_eq!(answered(None), apps());
        assert_eq!(answered(Some("not toml [".into())), demos());
    }

    /// Every text that says who tests an inactive app says it from the app's contract: a product is never promised the nightly, and an app
    /// that declares no CI (Pacenotes and Sighter today) is never promised a run.
    #[test]
    fn who_tests_an_inactive_app_is_read_from_its_contract() {
        let contracts: BTreeMap<String, Value> = [
            ("demo", json!({"cargo": ["x"], "bundle": {}})),
            ("leg", json!({"cargo": ["x"]})),
            ("own", json!({"workflow": "own.yml"})),
            ("bare", json!({"$comment": "no CI yet"})),
        ]
        .map(|(a, c)| (a.to_string(), c))
        .into();
        let all: BTreeSet<String> = contracts.keys().cloned().collect();
        assert_eq!(
            tested_by_each(&all, &contracts),
            "bare by no CI (its paddock.ci.json declares none); demo, leg, own by the weekly run"
        );
        let printed = line(&all, &contracts).unwrap();
        assert!(
            printed.contains("tested: bare by no CI") && printed.starts_with("inactive: bare, demo, leg, own ("),
            "{printed}"
        );
        assert_eq!(line(&BTreeSet::new(), &contracts), None);
        // A text that knows only the name says the condition too: an app that declares no CI has no weekly run.
        assert!(
            tested_by(None).contains(WEEKLY_RUN) && tested_by(None).contains("unless"),
            "{}",
            tested_by(None)
        );
    }

    #[test]
    fn apply_takes_the_inactive_apps_out_and_lists_them() {
        let mut plan = json!({"apps": ["a", "b"], "kinds": {"a": ["rust"], "b": ["ui"]}, "graph": {"app:a": {}, "crates": {}},
                              "cargoOnly": ["app:a", "crates"]});
        apply(&mut plan, &["a".to_string()].into());
        assert_eq!(plan["apps"], json!(["b"]));
        assert!(plan["kinds"].get("a").is_none() && plan["graph"].get("app:a").is_none());
        assert_eq!(plan["cargoOnly"], json!(["crates"]));
        assert_eq!(plan["inactive"], json!(["a"]));
        // Positive control: with none inactive the plan is untouched.
        let before = json!({"apps": ["a"]});
        let mut same = before.clone();
        apply(&mut same, &BTreeSet::new());
        assert_eq!(same, before);
    }

    #[test]
    fn an_app_made_active_since_the_base_is_planned_in_full() {
        let apps: BTreeSet<String> = ["a", "b"].map(String::from).into();
        let mut plan = json!({"apps": [], "kinds": {}, "graph": {"app:a": {"modes": ["smoke"]}}, "cargoOnly": ["app:a"]});
        // `a` is active here (not inactive) and was not at the base; `b` is inactive here.
        assert_eq!(resume(&mut plan, &BTreeSet::new(), &["b".to_string()].into(), &apps), ["a"]);
        assert_eq!(plan["apps"], json!(["a"]));
        assert_eq!(plan["kinds"]["a"], json!(["rust", "ui"]));
        assert!(plan["graph"].get("app:a").is_none() && plan["cargoOnly"] == json!([]));
        // Positive control: an app active at the base too is left to the change's own plan.
        let mut same = json!({"apps": []});
        assert!(resume(&mut same, &apps, &["b".to_string()].into(), &apps).is_empty());
        assert_eq!(same["apps"], json!([]));
    }

    #[test]
    fn the_set_at_a_base_without_the_file_is_every_app_and_an_unreadable_one_is_none() {
        assert_eq!(active_at(&apps(), &|_| Ok(None)).unwrap(), apps());
        assert!(active_at(&apps(), &|_| Ok(Some("not toml [".into()))).unwrap().is_empty());
        let one = TEXT.replace("active = []", "active = [\"dyno\"]");
        assert_eq!(active_at(&apps(), &|_| Ok(Some(one.clone()))).unwrap(), ["dyno".to_string()].into());
    }

    #[test]
    fn a_nightly_red_in_an_inactive_app_is_its_fix_item_and_a_red_elsewhere_stops_trains() {
        let active: BTreeSet<String> = ["dyno".to_string()].into();
        let failed = [
            (
                "nightly.yml".to_string(),
                "everything / app pitwall (ubuntu-latest, e2e-1)".to_string(),
            ),
            ("nightly.yml".to_string(), "installers (Pitwall, no publish)".to_string()),
            ("debrief.yml".to_string(), "e2e (shard 2)".to_string()),
            ("nightly.yml".to_string(), "everything / app dyno (macos-latest)".to_string()),
            ("nightly.yml".to_string(), "everything / crate (windows-latest)".to_string()),
        ];
        let app = |a: &str| crate::run_scope::Expected {
            job: "app".into(),
            leg: [("app".to_string(), a.to_string())].into(),
            ..Default::default()
        };
        let expected = crate::run_scope::ExpectedMap::from([
            ("app pitwall (ubuntu-latest, e2e-1)".to_string(), app("pitwall")),
            ("app dyno (macos-latest)".to_string(), app("dyno")),
        ]);
        let red = classify_nightly(&failed, &active, &apps(), &expected);
        assert_eq!(red.fix_items["pitwall"].len(), 2);
        assert_eq!(red.fix_items["debrief"], ["debrief.yml: e2e (shard 2)"]);
        assert_eq!(
            red.blocking,
            [
                "nightly.yml: everything / app dyno (macos-latest)",
                "nightly.yml: everything / crate (windows-latest)"
            ]
        );
        // Positive control: with pitwall active its failures stop trains too.
        let all = classify_nightly(&failed, &apps(), &apps(), &expected);
        // Without the run's line only the workflow's own app and the installers name are known: the app job counts as shared.
        let bare = classify_nightly(&failed, &active, &apps(), &crate::run_scope::ExpectedMap::new());
        assert_eq!(bare.fix_items["pitwall"].len(), 1, "{bare:?}");
        assert!(all.fix_items.is_empty() && all.blocking.len() == failed.len());
    }
}
