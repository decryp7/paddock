//! C34: every sidecar answers `--self-test` and CI starts it from the built bundle (rule 23, plan X34). Each `bundle.externalBin` of the
//! Tauri config is (1) listed in `paddock.conformance.json` `sidecars`, which the shared macos-verify-bundle.sh starts from the bundle with
//! its self-test arguments, and (2) implemented: the crate that builds it handles the flag (`paddock_proc::self_test`, or its own check of
//! `--self-test`).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C34-sidecar-self-test.mjs`, retired with decision 371): its answers are recorded
//! in `tests/fixtures/check/recorded/c34-*.json` and `tests/it/check_c34.rs` holds this check to them, on the JavaScript test's own cases.

use super::finding::Finding;
use super::jsre::rx;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Needs};
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::LazyLock;

static SELF_TEST: LazyLock<Regex> = LazyLock::new(|| rx(r"--self-test|self_test\b|SELF_TEST\b"));
static CONF_NAME: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)tauri[^/]*\.conf\.json$"));

/// The names (`binaries/x` is `x`) of the sidecars in a Tauri config text; none for text that is not JSON or names no `externalBin`.
pub fn external_bins(text: &str) -> Vec<String> {
    let Ok(conf) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    conf.get("bundle")
        .and_then(|b| b.get("externalBin"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|b| b.rsplit('/').next().unwrap_or(b).to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// [`external_bins`] that says when the text is not a Tauri config at all: `Err` for text that is not JSON (the JavaScript check took it for
/// a config with no sidecars, a blind pass).
pub fn parse_external_bins(text: &str) -> Result<Vec<String>, String> {
    serde_json::from_str::<Value>(text).map_err(|e| e.to_string())?;
    Ok(external_bins(text))
}

/// The folder (a relative POSIX path, empty for the root) of the crate that builds binary `name`: the first `Cargo.toml` with a
/// `[[bin]]` of that name or a `[package]` of that name.
pub fn crate_dir_of(ctx: &Ctx, name: &str) -> Option<String> {
    crate_dir_reading(ctx, name, &mut Vec::new())
}

/// [`crate_dir_of`], noting in `unread` each `Cargo.toml` that is listed but could not be read.
fn crate_dir_reading(ctx: &Ctx, name: &str, unread: &mut Vec<String>) -> Option<String> {
    let escaped = regex::escape(name);
    let bin = rx(&format!(r#"\[\[bin\]\][^\[]*?name\s*=\s*"{escaped}""#));
    let package = rx(&format!(r#"\[package\][^\[]*?name\s*=\s*"{escaped}""#));
    for f in ctx.files().iter() {
        if !(f.ends_with("/Cargo.toml") || f == "Cargo.toml") {
            continue;
        }
        let Some(text) = ctx.read(f) else {
            unread.push(format!("{f} could not be read"));
            continue;
        };
        if bin.is_match(&text) || package.is_match(&text) {
            return Some(f.rfind('/').map_or(String::new(), |i| f[..i].to_string()));
        }
    }
    None
}

/// The check.
pub struct C34;

impl Check for C34 {
    fn id(&self) -> &'static str {
        "C34"
    }

    fn rule(&self) -> u32 {
        23
    }

    fn title(&self) -> &'static str {
        "Sidecars implement --self-test and CI starts them from the bundle"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Apps
    }

    fn needs(&self) -> Needs {
        Needs::Rust
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "app/src-tauri/tauri.conf.json",
                    "{\"bundle\":{\"externalBin\":[\"binaries/svc\",\"binaries/ok\"]}}\n",
                ),
                ("crates/svc/Cargo.toml", "[package]\nname = \"svc\"\n"),
                ("crates/svc/src/main.rs", "fn main() { run() }\n"),
                ("crates/ok/Cargo.toml", "[package]\nname = \"ok\"\n"),
                (
                    "crates/ok/src/main.rs",
                    "fn main() { paddock_proc::self_test::handle(\"ok\", \"1\", &[]); }\n",
                ),
            ],
            expect: vec![
                ("app/src-tauri/tauri.conf.json", 1),
                ("app/src-tauri/tauri.conf.json", 1),
                ("crates/svc/Cargo.toml", 1),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let tauri_dir = ctx.config().str("tauriDir").to_string();
        let depth = tauri_dir.split('/').count() + 1;
        let files = ctx.files();
        let confs: Vec<&String> = files
            .iter()
            .filter(|f| f.starts_with(&format!("{tauri_dir}/")) && CONF_NAME.is_match(f) && f.split('/').count() == depth)
            .collect();
        let declared: BTreeSet<String> = ctx
            .config()
            .get("sidecars")
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.get("name").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let mut seen = BTreeSet::new();
        let mut findings = Vec::new();
        let mut unread: Vec<String> = Vec::new();
        for conf in &confs {
            let Some(text) = ctx.read(conf) else {
                unread.push(format!("{conf} could not be read"));
                continue;
            };
            let names = match parse_external_bins(&text) {
                Ok(n) => n,
                Err(e) => {
                    unread.push(format!("{conf} is not JSON ({e})"));
                    continue;
                }
            };
            for name in names {
                if !seen.insert(name.clone()) {
                    continue;
                }
                if !declared.contains(&name) {
                    findings.push(Finding::error(
                        "C34",
                        23,
                        conf,
                        1,
                        format!(
                            "the sidecar {name} is not in \"sidecars\" of paddock.conformance.json, so CI never starts it from the bundle"
                        ),
                        format!("Add {{ \"name\": \"{name}\", \"args\": [\"--self-test\"] }} to \"sidecars\"."),
                    ));
                }
                let Some(dir) = crate_dir_reading(ctx, &name, &mut unread) else {
                    findings.push(Finding::warn(
                        "C34",
                        23,
                        conf,
                        1,
                        format!("cannot find the crate that builds {name}, so its --self-test is unchecked"),
                        "Build sidecars from crates of the workspace (a [[bin]] or a package named like the sidecar).",
                    ));
                    continue;
                };
                let handles = files.iter().any(|f| {
                    if !(f.ends_with(".rs") && (dir.is_empty() || f.starts_with(&format!("{dir}/")))) {
                        return false;
                    }
                    match ctx.read(f) {
                        Some(t) => SELF_TEST.is_match(&t),
                        None => {
                            unread.push(format!("{f} could not be read"));
                            false
                        }
                    }
                });
                if !handles {
                    let manifest = if dir.is_empty() {
                        "Cargo.toml".to_string()
                    } else {
                        format!("{dir}/Cargo.toml")
                    };
                    findings.push(Finding::error(
                        "C34",
                        23,
                        &manifest,
                        1,
                        format!("{name} does not implement --self-test"),
                        "Call paddock_proc::self_test::handle(...) first in main (it starts, runs its checks, touches nothing and exits 0).",
                    ));
                }
            }
        }
        CheckOutput {
            findings,
            probes: confs.len().max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{} Tauri config(s) read", confs.len()),
            },
        }
        // The JavaScript check took a config it could not read or parse for one with no sidecars, and a source it could not read for one
        // without the flag: blind, never a verdict (ER-33).
        .unless_blind(&unread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_names_are_read_and_junk_is_survived() {
        let conf = |bins: &[&str]| {
            json!({"productName": "Demo", "bundle": {"externalBin": bins.iter().map(|b| format!("binaries/{b}")).collect::<Vec<_>>()}})
                .to_string()
        };
        assert_eq!(external_bins(&conf(&["a", "b"])), ["a", "b"]);
        assert!(external_bins("{ nope").is_empty());
        assert!(external_bins("{}").is_empty());
        assert_eq!(external_bins(&json!({"bundle": {"externalBin": [1, "x/y"]}}).to_string()), ["y"]);
    }
}
