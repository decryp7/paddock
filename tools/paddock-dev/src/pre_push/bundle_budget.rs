//! The `bundle-budget <app>` row (user decision 416, ER-9): the production bundle of an app that declares a first-paint JS budget is built
//! and every window's budget is checked, before the push instead of in the app's CI run.
//!
//! Trigger: a Debrief change pushed the main window's first-paint JS to 2392.9 kB against 1355 kB (run 10332), found only by CI.
//! The row reads nothing of its own: the budgets are `windowWeight` of `apps/<app>/paddock.conformance.json` (read by
//! `paddock-conformance window-weight`, the command the app's CI step and its npm script run too), and the app's Angular folder is
//! `angularDir` of its contract (`ci_run::contract`). An app with no `windowWeight` is skipped and says so.
//!
//! The row runs for an inactive app too (`gate_rows::Inactive::Runs`): the apps that break a budget are the ones CI does not run for a branch.

use super::gates::{self, Change, Facts, Gate, Need, Planned};
use super::skip::{SkipReason, Untouched};
use serde_json::Value;
use std::path::Path;

use super::ts_rows::READY_NODE_MODULES;

/// The register id that makes `ui/dist` (docs/prerequisites.toml).
const READY_UI_DIST: &str = "ui-dist";

/// The row's script: `$1` is the repository root as seen from the Angular folder, `$2` the app name. The production build writes
/// `dist/app/browser-stats.json` (`--stats-json`, as the app's CI step does), then the shared command checks every configured window.
pub const BUDGET_SCRIPT: &str = concat!(
    r#"npx --no-install ng build --stats-json && "#,
    r#"node "$1/conformance/bin/paddock-conformance.mjs" window-weight --app "$2" --root .."#
);

/// The checking half of [`BUDGET_SCRIPT`] (the positive control starts it on a fixture's stats, with no Angular build).
pub const CHECK_SCRIPT: &str = r#"node "$1/conformance/bin/paddock-conformance.mjs" window-weight --app "$2" --root .."#;

/// One app the plan reaches with a user interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetApp {
    /// The app's name (`debrief`).
    pub app: String,
    /// Its Angular folder, repository-relative (`apps/debrief/app`).
    pub dir: String,
    /// The windows with a `windowWeight` entry, or none when the app declares no budget.
    pub windows: Vec<String>,
}

/// What the row needs from the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetFacts {
    /// The reached apps with a UI, or why they cannot be told (the row is then broken, never skipped).
    pub apps: Result<Vec<BudgetApp>, String>,
    /// Why the build cannot start (`node_modules` or `ui/dist` is not made), or `None`.
    pub not_ready: Option<(String, &'static str)>,
}

impl Default for BudgetFacts {
    fn default() -> Self {
        BudgetFacts {
            apps: Ok(Vec::new()),
            not_ready: None,
        }
    }
}

/// Reads the facts for `plan`: the reached apps with a UI, their declared windows, and whether the build can start.
pub fn read(root: &Path, plan: &Value) -> BudgetFacts {
    BudgetFacts {
        apps: read_apps(root, plan),
        not_ready: not_ready(root),
    }
}

fn not_ready(root: &Path) -> Option<(String, &'static str)> {
    if !root.join("node_modules/.bin/ng").exists() {
        return Some((
            "node_modules/.bin has no ng (the npm install is missing or stale)".into(),
            READY_NODE_MODULES,
        ));
    }
    if !root.join("ui/dist/paddock-ui/package.json").exists() {
        return Some((
            "ui/dist/paddock-ui is not built (the app imports @decryp7/paddock-ui from it)".into(),
            READY_UI_DIST,
        ));
    }
    None
}

fn read_apps(root: &Path, plan: &Value) -> Result<Vec<BudgetApp>, String> {
    let mut out = Vec::new();
    for app in plan["apps"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        let has_ui = plan["kinds"][app].as_array().is_some_and(|k| k.iter().any(|x| x == "ui"));
        if !has_ui || !root.join("apps").join(app).join("paddock.ci.json").exists() {
            continue;
        }
        let contract = crate::ci_run::contract::load(root, app)?;
        let dir = format!("apps/{app}/{}", contract["angularDir"].as_str().unwrap_or("app"));
        out.push(BudgetApp {
            app: app.to_string(),
            dir,
            windows: windows_of(root, app)?,
        });
    }
    Ok(out)
}

/// The windows `windowWeight.windows` of `apps/<app>/paddock.conformance.json` names; none when the file or the key is absent.
fn windows_of(root: &Path, app: &str) -> Result<Vec<String>, String> {
    let file = root.join("apps").join(app).join("paddock.conformance.json");
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("apps/{app}/paddock.conformance.json cannot be read: {e}")),
    };
    let json: Value = serde_json::from_str(&text).map_err(|e| format!("apps/{app}/paddock.conformance.json is not valid JSON: {e}"))?;
    let mut names: Vec<String> = json["windowWeight"]["windows"]
        .as_object()
        .into_iter()
        .flat_map(|w| w.keys().cloned())
        .collect();
    names.sort();
    Ok(names)
}

/// The rows of the push: one per reached app with a declared budget, a skip per reached app without one, or one skip that says no app
/// with a UI is reached.
pub fn rows(_change: &Change, facts: &Facts) -> Vec<Planned> {
    let apps = match &facts.budget.apps {
        Ok(a) => a,
        Err(cause) => {
            return vec![Planned::Broken {
                id: "bundle-budget".into(),
                cause: cause.clone(),
                next: "fix the file it names (apps/<app>/paddock.ci.json or paddock.conformance.json)".into(),
            }];
        }
    };
    if apps.is_empty() {
        return vec![Planned::Skip {
            id: "bundle-budget".into(),
            reason: SkipReason::Untouched(Untouched::BundleBudget),
        }];
    }
    apps.iter().map(|a| row(a, facts)).collect()
}

fn row(a: &BudgetApp, facts: &Facts) -> Planned {
    let id = format!("bundle-budget apps/{}", a.app);
    if a.windows.is_empty() {
        return Planned::Skip {
            id,
            reason: SkipReason::Untouched(Untouched::BundleBudget),
        };
    }
    if let Some((reason, ready)) = &facts.budget.not_ready {
        return Planned::NotMeasured {
            id,
            reason: reason.clone(),
            next: format!("run `./dev worktree ready --needs {ready}`; this is not a finding in your change"),
        };
    }
    let root = vec![".."; a.dir.split('/').count()].join("/");
    let next = format!(
        "run `cd {} && npm run check:window-weight` (the build, then the budgets of {}): lazy-load what the first paint does not need",
        a.dir,
        a.windows.join(", ")
    );
    Planned::Run(Gate {
        args: super::ts_rows::sh(BUDGET_SCRIPT, &[root, a.app.clone()]),
        heavy: true,
        need: Need::Tool("npx".into()),
        ..gates::gate(id, &a.dir, "sh", &[], 1, next)
    })
}
