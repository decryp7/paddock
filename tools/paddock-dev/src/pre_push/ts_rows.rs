//! The rows for touched TypeScript (user decision 415, ER-9): `tsc <project>`, `eslint <project>` and `playwright-list <project>`.
//!
//! CI found a type error, a lint error or a bad import in a Playwright config only after the push (train bm's WebKit red was a config
//! that did not load). Each row runs the project's own tool through `throttle` (heavy) and reads nothing but the tool's own config:
//! - `tsc`: `tsc --noEmit -p <tsconfig>` for the `tsConfig` of every `build` and `test` target of the project's `angular.json`
//!   (read as JSON, ER-42), for the projects the planner reaches;
//! - `eslint`: the project's own flat config (`eslint.config.*` in the Angular folder) on the changed `.ts` files of the project;
//! - `playwright-list`: `playwright test --list -c <config>` for every tracked `playwright.config.ts` of a reached project: the config
//!   and every spec it imports are loaded, no browser starts and no server is served.
//!
//! The pure planner ([`rows`]) reads [`TsFacts`], which [`read`] collects once. A tool that is not installed is not measured (never a
//! pass, ER-33) and the row names the register entry that installs it (`./dev worktree ready --needs node-modules`, ER-45: a check
//! installs nothing).

use super::gates::{self, Change, Facts, Gate, Need, Planned};
use super::skip::{SkipReason, Untouched};
use serde_json::Value;
use std::path::Path;

/// The register id that makes `node_modules` (docs/prerequisites.toml).
pub const READY_NODE_MODULES: &str = "node-modules";

/// One TypeScript project of the push: an Angular workspace the plan reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsProject {
    /// `ui` or `apps/<app>`: the row's id suffix, and what [`gates::inactive_app`] reads.
    pub id: String,
    /// The Angular workspace folder, repository-relative (`ui`, `apps/dyno/app`): the rows run in it.
    pub dir: String,
    /// The `tsConfig` of every `build` and `test` target of its `angular.json`, relative to `dir`, sorted, without repeats.
    pub tsconfigs: Vec<String>,
    /// The tracked `playwright.config.ts` files of the project, relative to `dir`, sorted.
    pub playwright: Vec<String>,
}

/// What the rows need from the repository: the projects the plan reaches, and why the tools cannot run, if they cannot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsFacts {
    /// The reached projects, or why they cannot be told (the rows are then broken, never skipped).
    pub projects: Result<Vec<TsProject>, String>,
    /// Why `tsc`, `eslint` and `playwright` cannot start (`node_modules` is not installed), or `None`.
    pub not_ready: Option<String>,
}

impl Default for TsFacts {
    fn default() -> Self {
        TsFacts {
            projects: Ok(Vec::new()),
            not_ready: None,
        }
    }
}

/// The three tools a row starts, as `node_modules/.bin` names them.
const TOOLS: [&str; 3] = ["tsc", "eslint", "playwright"];

/// The loop of the `tsc` row: `$1` is the repository root relative to the project folder, the rest are tsconfigs. Every tsconfig is checked
/// and the row fails when any failed (a first error never hides the next one's). `--rootDir <root>` and `--sourceMap` make a raw `tsc`
/// read what Angular's builders read: measured with TypeScript 6.0.3, a tsconfig that imports a sibling project through `paths` fails
/// with TS6059 (the folder of the tsconfig is the default rootDir, though `--showConfig` shows none) and ng-packagr's `inlineSources`
/// alone with TS5051 (it adds the source map itself); `ui` had 4 of 7 tsconfigs red without them and none with them.
pub const TSC_SCRIPT: &str = r#"root=$1; shift; rc=0; for p in "$@"; do echo "tsc --noEmit -p $p"; npx --no-install tsc --noEmit --rootDir "$root" --sourceMap -p "$p" || rc=1; done; exit $rc"#;

/// The loop of the `playwright-list` row: every config is loaded, one failing config does not hide the next.
pub const LIST_SCRIPT: &str = r#"rc=0; for c in "$@"; do echo "playwright test --list -c $c"; npx --no-install playwright test --list -c "$c" >/dev/null || rc=1; done; exit $rc"#;

/// Reads the facts for `plan`: the reached Angular projects with their tsconfigs and Playwright configs, and whether the tools are
/// installed. `tracked` is the list of the tracked files that end in `playwright.config.ts` (one `git ls-files`, never one per project).
pub fn read(root: &Path, plan: &Value, tracked: &[String]) -> TsFacts {
    TsFacts {
        projects: read_projects(root, plan, tracked),
        not_ready: missing_tools(root),
    }
}

fn missing_tools(root: &Path) -> Option<String> {
    let missing: Vec<&str> = TOOLS
        .iter()
        .copied()
        .filter(|t| !root.join("node_modules").join(".bin").join(t).exists())
        .collect();
    (!missing.is_empty()).then(|| {
        format!(
            "node_modules/.bin has no {} (the npm install is missing or stale)",
            missing.join(", ")
        )
    })
}

/// The folder of an app's Angular workspace: `angularDir` of its contract (`app`), read through the contract reader.
fn app_angular_dir(root: &Path, app: &str) -> Result<String, String> {
    let contract = crate::ci_run::contract::load(root, app)?;
    Ok(contract["angularDir"].as_str().unwrap_or("app").to_string())
}

fn read_projects(root: &Path, plan: &Value, tracked: &[String]) -> Result<Vec<TsProject>, String> {
    let mut found: Vec<(String, String)> = Vec::new();
    if plan["ui"] == true || plan["all"] == true {
        found.push(("ui".into(), "ui".into()));
    }
    for app in plan["apps"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        let has_ui = plan["kinds"][app].as_array().is_some_and(|k| k.iter().any(|x| x == "ui"));
        if !has_ui || !root.join("apps").join(app).join("paddock.ci.json").exists() {
            continue;
        }
        let dir = format!("apps/{app}/{}", app_angular_dir(root, app)?);
        found.push((format!("apps/{app}"), dir));
    }
    let mut out = Vec::new();
    for (id, dir) in found {
        // An app of the plan with no Angular workspace of its own (a demo that lives under ui/) has nothing to check here.
        let angular = root.join(&dir).join("angular.json");
        if !angular.exists() {
            continue;
        }
        let text = std::fs::read_to_string(&angular).map_err(|e| format!("{dir}/angular.json cannot be read: {e}"))?;
        let json: Value = serde_json::from_str(&text).map_err(|e| format!("{dir}/angular.json is not valid JSON: {e}"))?;
        let tsconfigs = tsconfigs_of(&json);
        if let Some(missing) = tsconfigs.iter().find(|t| !root.join(&dir).join(t).exists()) {
            return Err(format!("{dir}/angular.json names the tsconfig {missing}, which does not exist"));
        }
        let prefix = format!("{dir}/");
        let mut playwright: Vec<String> = tracked
            .iter()
            .filter(|f| f.starts_with(&prefix) && f.ends_with("playwright.config.ts") && !f.contains("/node_modules/"))
            .map(|f| f[prefix.len()..].to_string())
            .collect();
        playwright.sort();
        out.push(TsProject {
            id,
            dir,
            tsconfigs,
            playwright,
        });
    }
    Ok(out)
}

/// The `tsConfig` of every `build` and `test` target of an `angular.json` (in `options` and in every configuration), sorted, once each.
pub fn tsconfigs_of(angular: &Value) -> Vec<String> {
    let mut set = std::collections::BTreeSet::new();
    for project in angular["projects"].as_object().into_iter().flat_map(|p| p.values()) {
        for target in ["build", "test"] {
            let t = &project["architect"][target];
            if let Some(s) = t["options"]["tsConfig"].as_str() {
                set.insert(s.to_string());
            }
            for cfg in t["configurations"].as_object().into_iter().flat_map(|c| c.values()) {
                if let Some(s) = cfg["tsConfig"].as_str() {
                    set.insert(s.to_string());
                }
            }
        }
    }
    set.into_iter().collect()
}

/// A changed file that ESLint reads: TypeScript, not a generated declaration.
fn is_lintable(path: &str) -> bool {
    (path.ends_with(".ts") || path.ends_with(".tsx") || path.ends_with(".mts")) && !path.ends_with(".d.ts")
}

/// The rows of the push for TypeScript: three per reached project, or three skips that say why there are none.
pub fn rows(change: &Change, facts: &Facts) -> Vec<Planned> {
    let projects = match &facts.ts.projects {
        Ok(p) => p,
        Err(cause) => {
            return ["tsc", "eslint", "playwright-list"]
                .iter()
                .map(|id| Planned::Broken {
                    id: (*id).into(),
                    cause: cause.clone(),
                    next:
                        "fix the file it names (angular.json, apps/<app>/paddock.ci.json); the check cannot tell which projects to look at"
                            .into(),
                })
                .collect();
        }
    };
    if projects.is_empty() {
        return ["tsc", "eslint", "playwright-list"]
            .iter()
            .map(|id| Planned::Skip {
                id: (*id).into(),
                reason: SkipReason::Untouched(Untouched::TypeScript),
            })
            .collect();
    }
    let mut out = Vec::new();
    for p in projects {
        let ids = [
            format!("tsc {}", p.id),
            format!("eslint {}", p.id),
            format!("playwright-list {}", p.id),
        ];
        if let Some(app) = gates::inactive_app(facts, &p.id) {
            out.extend(ids.into_iter().map(|id| Planned::Skip {
                id,
                reason: SkipReason::InactiveApp(app.clone()),
            }));
            continue;
        }
        if let Some(reason) = &facts.ts.not_ready {
            out.extend(ids.into_iter().map(|id| Planned::NotMeasured {
                id,
                reason: reason.clone(),
                next: format!("run `./dev worktree ready --needs {READY_NODE_MODULES}`; this is not a finding in your change"),
            }));
            continue;
        }
        out.push(tsc_row(p));
        out.push(eslint_row(p, change));
        out.push(list_row(p));
    }
    out
}

fn heavy(id: String, p: &TsProject, program: &str, args: Vec<String>, next: String) -> Gate {
    Gate {
        args,
        heavy: true,
        need: Need::Tool("npx".into()),
        ..gates::gate(id, &p.dir, program, &[], 1, next)
    }
}

/// `sh -c <script> sh <items>`: the items are `$@` of the script.
pub fn sh(script: &str, items: &[String]) -> Vec<String> {
    ["-c".to_string(), script.to_string(), "sh".to_string()]
        .into_iter()
        .chain(items.iter().cloned())
        .collect()
}

/// The arguments of the eslint row's `npx`, for `files` relative to the project folder.
pub fn eslint_args(files: &[String]) -> Vec<String> {
    let mut args: Vec<String> = [
        "--no-install",
        "eslint",
        "--no-warn-ignored",
        "--no-error-on-unmatched-pattern",
        "--",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.extend(files.iter().cloned());
    args
}

/// The repository root as seen from `dir` (`ui` is `..`, `apps/dyno/app` is `../../..`).
fn root_of(dir: &str) -> String {
    vec![".."; dir.split('/').count()].join("/")
}

fn tsc_row(p: &TsProject) -> Planned {
    let id = format!("tsc {}", p.id);
    if p.tsconfigs.is_empty() {
        return Planned::Broken {
            id,
            cause: format!("{}/angular.json has no build or test target with a tsConfig", p.dir),
            next: "restore the targets, or remove the project from the plan".into(),
        };
    }
    let next = format!(
        "run `cd {} && npx tsc --noEmit -p <tsconfig>` for the tsconfig it names and fix the type errors",
        p.dir
    );
    let mut args = vec![root_of(&p.dir)];
    args.extend(p.tsconfigs.iter().cloned());
    Planned::Run(heavy(id, p, "sh", sh(TSC_SCRIPT, &args), next))
}

fn eslint_row(p: &TsProject, change: &Change) -> Planned {
    let id = format!("eslint {}", p.id);
    let prefix = format!("{}/", p.dir);
    let files: Vec<String> = change
        .files
        .iter()
        .filter(|f| f.starts_with(&prefix) && is_lintable(f))
        .map(|f| f[prefix.len()..].to_string())
        .collect();
    if files.is_empty() {
        return Planned::Skip {
            id,
            reason: SkipReason::Untouched(Untouched::TypeScript),
        };
    }
    let next = format!("run `cd {} && npx eslint <the files>` and fix what it prints", p.dir);
    Planned::Run(heavy(id, p, "npx", eslint_args(&files), next))
}

fn list_row(p: &TsProject) -> Planned {
    let id = format!("playwright-list {}", p.id);
    if p.playwright.is_empty() {
        return Planned::Skip {
            id,
            reason: SkipReason::Untouched(Untouched::TypeScript),
        };
    }
    let next = format!(
        "run `cd {} && npx playwright test --list -c <config>` for the config it names: the config, or a spec it loads, does not import or compile",
        p.dir
    );
    Planned::Run(heavy(id, p, "sh", sh(LIST_SCRIPT, &p.playwright), next))
}
