//! C48: an app on the shared shell grants its dialog windows the shell's dialog set (ADR 0026 §3). Every `src-tauri` whose `Cargo.toml`
//! depends on `paddock-shell` needs capabilities (`capabilities/*.json`) that name the dialog windows `d-*` (as `windows` or `webviews`)
//! and together grant `core:event:default` (the title-bar close request is an event) and `paddock-shell:dialog`; one that also depends
//! on `paddock-workbench` also `paddock-workbench:dialog`. Without them Tauri refuses `plugin:paddock-shell|dialog_take_input` and the
//! rest from the dialog window and the dialog never opens (the real-window probe's 2026-10-29 failure, which was only its harness lacking
//! the same grant). The check starts from the Cargo.toml, so an app with no dialog capability at all is caught too. Apps that do not
//! depend on `paddock-shell` are not checked. A manifest or capability that cannot be read is not measured (ER-33).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C48-dialog-capability.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c48-*.json` and `tests/it/check_c48.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::rx;
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::LazyLock;

static CARGO: LazyLock<Regex> = LazyLock::new(|| rx(r"^(.*/)?src-tauri/Cargo\.toml$"));
static SHELL: LazyLock<Regex> = LazyLock::new(|| depends_on_pattern("paddock-shell"));
static WORKBENCH: LazyLock<Regex> = LazyLock::new(|| depends_on_pattern("paddock-workbench"));

/// A dependency on `name` however the manifest spells it: `name = ...`, `name.workspace = true`, `[dependencies.name]` (also under a
/// target), or a rename (`alias = { package = "name" }`).
fn depends_on_pattern(name: &str) -> Regex {
    let n = regex::escape(name);
    rx(&format!(
        r#"(?m)^\s*{n}\s*[.=]|^\s*\[[^\]\n]*dependencies\.{n}\]|\bpackage\s*=\s*"{n}""#
    ))
}

/// A capability file and its text.
pub struct Capability<'a> {
    /// The repository path.
    pub file: &'a str,
    /// Its text.
    pub text: &'a str,
}

fn id_of(p: &Value) -> &str {
    match p {
        Value::String(s) => s,
        Value::Object(o) => o.get("identifier").and_then(Value::as_str).unwrap_or(""),
        _ => "",
    }
}

/// What the capabilities fail to give the dialog windows: messages, empty when it is right. Capabilities that are not valid JSON are
/// reported, and the ones that do not name `d-*` are ignored.
pub fn capability_problems(texts: &[Capability], workbench: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut granted: HashSet<String> = HashSet::new();
    let mut named = false;
    for c in texts {
        let cap: Value = match serde_json::from_str(c.text) {
            Ok(v) => v,
            Err(e) => {
                out.push(format!("{} is not valid JSON ({e})", c.file));
                continue;
            }
        };
        let list = |key: &str| cap.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
        let labels: Vec<Value> = list("windows").into_iter().chain(list("webviews")).collect();
        if !labels.iter().any(|l| l.as_str() == Some("d-*")) {
            continue;
        }
        named = true;
        for p in list("permissions") {
            granted.insert(id_of(&p).to_string());
        }
    }
    if !named {
        out.push("no capability names the dialog windows `d-*` (in `windows` or `webviews`)".to_string());
        return out;
    }
    let mut need = vec!["core:event:default", "paddock-shell:dialog"];
    if workbench {
        need.push("paddock-workbench:dialog");
    }
    for p in need {
        if !granted.contains(p) {
            out.push(format!("no capability for `d-*` grants `{p}`"));
        }
    }
    out
}

/// The check.
pub struct C48;

impl Check for C48 {
    fn id(&self) -> &'static str {
        "C48"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "Apps on the shared shell grant their dialog windows paddock-shell:dialog"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("apps/a/src-tauri/Cargo.toml", "[dependencies]\npaddock-shell = { path = \"x\" }\n"),
                ("apps/b/src-tauri/Cargo.toml", "[dependencies]\npaddock-shell = { path = \"x\" }\n"),
                (
                    "apps/b/src-tauri/capabilities/dialog.json",
                    "{\"windows\":[\"d-*\"],\"permissions\":[\"core:event:default\",\"paddock-shell:dialog\"]}",
                ),
                ("apps/c/src-tauri/Cargo.toml", "[dependencies]\ntauri = \"2\"\n"),
            ],
            expect: vec![("apps/a/src-tauri/Cargo.toml", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let mut unread = Vec::new();
        let mut probes = 0;
        let files = ctx.files();
        for f in files.iter() {
            let Some(m) = CARGO.captures(f) else { continue };
            probes += 1;
            let Some(cargo) = ctx.read(f) else {
                unread.push(f.clone());
                continue;
            };
            if !SHELL.is_match(&cargo) {
                continue;
            }
            let dir = format!("{}src-tauri/capabilities/", m.get(1).map_or("", |g| g.as_str()));
            let mut texts: Vec<(String, String)> = Vec::new();
            for x in files.iter() {
                if !x.starts_with(&dir) || !x.ends_with(".json") || x[dir.len()..].contains('/') {
                    continue;
                }
                match ctx.read(x) {
                    Some(t) => texts.push((x.clone(), t.to_string())),
                    None => unread.push(x.clone()),
                }
            }
            let caps: Vec<Capability> = texts.iter().map(|(file, text)| Capability { file, text }).collect();
            for problem in capability_problems(&caps, WORKBENCH.is_match(&cargo)) {
                out.push(Finding::error(
                    "C48",
                    40,
                    f,
                    1,
                    format!("the dialog capability of an app on the shared shell: {problem}"),
                    "Add `capabilities/dialog.json` for `d-*` with `core:event:default` and `paddock-shell:dialog` (and `paddock-workbench:dialog` in a workbench app), as apps/shell-demo/src-tauri/capabilities/dialog.json does.",
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} src-tauri manifests read"),
            },
        }
        .unless_unread(&unread)
    }
}
