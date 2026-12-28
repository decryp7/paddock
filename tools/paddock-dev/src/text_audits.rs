//! `textAudits`: the tests of an app that read the source text of files outside the app (user decision 270, 2026-12-05, option B; ER-33,
//! ER-42, ER-52). Pitwall's `service::tests::the_elevated_registration_touches_no_folder_the_user_controls` reads the non-test text of
//! `crates/paddock-service` and `crates/paddock-proc`; Pitwall is inactive, so a change to those files plans no job of Pitwall and the
//! test failed only on the rule-54 run.
//!
//! The declaration is one array in the app's `paddock.ci.json`, read through this one accessor (never by grepping the file):
//!
//! ```jsonc
//! "textAudits": [
//!   { "package": "pitwall-server",
//!     "test": "service::tests::the_elevated_registration_touches_no_folder_the_user_controls",
//!     "reads": ["crates/paddock-proc/src/identity.rs", "crates/paddock-service/src/**/*.rs"] }
//! ]
//! ```
//!
//! `reads` are repository-relative paths or globs (`*` stays in a folder, `**` crosses folders, [`crate::gates::tree::glob_regex`]).
//! Who reads the declarations: the planner puts the audits a change reaches into the plan as `textAudits` (so `./dev plan --explain`
//! shows them), `./dev plan --ci` prints a `::notice::` for each one of an inactive app (CI runs nothing of that app: the test is NOT
//! MEASURED there), the push and member gate run exactly those tests locally for an inactive app (`text-audits`), and conformance C189
//! fails when a test reads an outside path that is declared nowhere.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use serde_json::{Value, json};

/// One declared audit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Audit {
    /// The app that owns the test.
    pub app: String,
    /// The app's Cargo workspace folder (`apps/<app>`, below it where the contract's `cargo` says so).
    pub workspace: String,
    /// The Cargo package that holds the test.
    pub package: String,
    /// The cargo test filter: the test's path inside its package (`service::tests::<name>`).
    pub test: String,
    /// The outside files (repository-relative paths or globs) the test reads as text.
    pub reads: Vec<String>,
}

impl Audit {
    /// The last segment of [`Audit::test`]: the function's name.
    pub fn function(&self) -> &str {
        self.test.rsplit("::").next().unwrap_or(&self.test)
    }

    /// The declared files `changed` reaches, in `reads` order.
    pub fn reached_by(&self, changed: &[String]) -> Vec<String> {
        let globs: Vec<regex::Regex> = self.reads.iter().map(|g| crate::gates::tree::glob_regex(g)).collect();
        changed
            .iter()
            .filter(|f| crate::gates::tree::any_glob(&globs, f))
            .cloned()
            .collect()
    }

    /// The plan's record of the audit with the changed files that reach it.
    pub fn plan_entry(&self, files: Vec<String>) -> Value {
        json!({"app": self.app, "workspace": self.workspace, "package": self.package, "test": self.test, "files": files})
    }
}

/// The audits of one app's contract (`paddock.ci.json`, JSON null: none). A malformed entry is an error naming it, never "no audit"
/// (ER-33): an audit that cannot be read must not read as a test nobody declared.
pub fn parse(app: &str, contract: &Value) -> Result<Vec<Audit>, String> {
    let what = format!("apps/{app}/paddock.ci.json: textAudits");
    let Some(list) = contract.get("textAudits") else {
        return Ok(Vec::new());
    };
    let list = list.as_array().ok_or_else(|| format!("{what} is not a list"))?;
    let mut out = Vec::new();
    for (i, e) in list.iter().enumerate() {
        let text = |k: &str| {
            e.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .ok_or_else(|| format!("{what}[{i}]: `{k}` is missing or empty"))
        };
        if let Some(k) = e
            .as_object()
            .and_then(|o| o.keys().find(|k| !["package", "test", "reads"].contains(&k.as_str())))
        {
            return Err(format!("{what}[{i}]: unknown key {k:?} (keys: package, test, reads)"));
        }
        let reads: Vec<String> = e
            .get("reads")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("{what}[{i}]: `reads` is missing or not a list"))?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("{what}[{i}]: `reads` holds {v}, not a path"))
            })
            .collect::<Result<_, _>>()?;
        if reads.is_empty() || reads.iter().any(|r| r.is_empty() || r.starts_with('/') || r.contains("..")) {
            return Err(format!(
                "{what}[{i}]: `reads` needs repository-relative paths (no leading `/`, no `..`)"
            ));
        }
        let cargo = contract.get("cargo").and_then(Value::as_str).unwrap_or(".").trim_matches('/');
        let workspace = if cargo.is_empty() || cargo == "." {
            format!("apps/{app}")
        } else {
            format!("apps/{app}/{cargo}")
        };
        out.push(Audit {
            app: app.to_string(),
            workspace,
            package: text("package")?,
            test: text("test")?,
            reads,
        });
    }
    Ok(out)
}

/// Every app's audits, from the contracts the graph read (`configs`: app name to `paddock.ci.json`).
pub fn of_contracts<'a>(configs: impl IntoIterator<Item = (&'a String, &'a Value)>) -> Result<Vec<Audit>, String> {
    let mut out = Vec::new();
    for (app, c) in configs {
        out.extend(parse(app, c)?);
    }
    Ok(out)
}

/// The plan's `textAudits` value for `changed`: the audits it reaches with the files that reach them; `None` when it reaches none (the
/// key is then left out, so a plan of a change that reaches none is unchanged).
pub fn plan_value(audits: &[Audit], changed: &[String]) -> Option<Value> {
    let hits: Vec<Value> = audits
        .iter()
        .filter_map(|a| {
            let files = a.reached_by(changed);
            (!files.is_empty()).then(|| a.plan_entry(files))
        })
        .collect();
    (!hits.is_empty()).then(|| Value::Array(hits))
}

/// One audit as a plan records it: the audit and the changed files that reach it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reached {
    /// The app that owns the test.
    pub app: String,
    /// Its Cargo workspace folder.
    pub workspace: String,
    /// The Cargo package that holds the test.
    pub package: String,
    /// The cargo test filter.
    pub test: String,
    /// The changed files that reach it.
    pub files: Vec<String>,
}

/// Writes the `textAudits` of `changed` into `plan` (the one place, ER-22: the pre-push gate and `./dev plan` plan through
/// [`crate::plan::planned_on_graph`], the CI plan through `plan_cmd::ci`). An unreadable declaration is an error, never "no audit".
pub fn annotate(plan: &mut Value, graph: &crate::plan::RepoGraph, changed: &[String]) -> Result<(), String> {
    let audits = of_contracts(graph.configs.iter())?;
    if let Some(hit) = plan_value(&audits, changed) {
        plan["textAudits"] = hit;
    }
    Ok(())
}

/// The audits a plan names. A plan without the key names none.
pub fn from_plan(plan: &Value) -> Vec<Reached> {
    plan["textAudits"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| {
            let s = |k: &str| e[k].as_str().unwrap_or_default().to_string();
            Reached {
                app: s("app"),
                workspace: s("workspace"),
                package: s("package"),
                test: s("test"),
                files: e["files"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
            }
        })
        .collect()
}

/// The line a plan prints for an audit of an inactive app: CI ran none of that app's jobs, so the test is not measured there.
/// `contract` is the app's, for who tests it in full ([`crate::active_apps::tested_by`]).
pub fn not_measured_line(app: &str, test: &str, files: &[String], contract: &Value) -> String {
    format!(
        "{app}: text audit `{test}` NOT MEASURED in CI: {app} is inactive ({}), and this change touches files it reads as text: {}; the member gate and `./dev check --pre-push` run it (row `text-audits`), and in full it is run by {}",
        crate::active_apps::FILE,
        files.join(", "),
        crate::active_apps::tested_by(Some(contract))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contract() -> Value {
        json!({"textAudits": [{"package": "p", "test": "m::tests::t", "reads": ["crates/a/src/x.rs", "crates/b/**/*.toml"]}]})
    }

    #[test]
    fn an_audit_is_reached_by_a_changed_file_it_declares_and_by_no_other() {
        let audits = parse("app", &contract()).unwrap();
        assert_eq!(audits[0].function(), "t");
        assert_eq!(audits[0].workspace, "apps/app");
        let hit = plan_value(&audits, &["crates/b/z/Cargo.toml".into(), "README.md".into()]).unwrap();
        assert_eq!(hit[0]["files"], json!(["crates/b/z/Cargo.toml"]));
        // Positive control: a file no declaration names reaches nothing, and the key is left out.
        assert!(plan_value(&audits, &["crates/a/src/y.rs".into()]).is_none());
        assert_eq!(from_plan(&json!({"textAudits": hit}))[0].test, "m::tests::t");
    }

    #[test]
    fn a_malformed_declaration_is_an_error_never_no_audit() {
        for bad in [
            json!({"textAudits": "x"}),
            json!({"textAudits": [{"package": "p", "test": "t"}]}),
            json!({"textAudits": [{"package": "p", "test": "t", "reads": []}]}),
            json!({"textAudits": [{"package": "p", "test": "t", "reads": ["../x"]}]}),
            json!({"textAudits": [{"package": "p", "test": "t", "reads": ["a"], "extra": 1}]}),
        ] {
            assert!(parse("app", &bad).is_err(), "{bad}");
        }
        assert!(parse("app", &Value::Null).unwrap().is_empty());
    }
}
