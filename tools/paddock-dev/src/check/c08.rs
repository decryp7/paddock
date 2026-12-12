//! C08: the shared release scripts are used (not drifted copies), and the release files are right: installer versions equal the version,
//! no stale installers, release notes carry "First launch", latest.json is https and signed. Catches B13 to B15.
//!
//! The shared scripts are `conformance/release/publish.mjs` and `latest-json.mjs` of the tree being checked (the JavaScript check read
//! them from its own package folder; the monorepo is the only place they live now). The artifacts part runs only with `--artifacts
//! <folder>` (and `--version vX.Y.Z`, else the app version). A latest.json that is not JSON is reported with the parser's own message,
//! which is serde_json's here and V8's in the retired JavaScript check.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C08-release-artifacts.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c08-*.json` and `tests/it/check_c08.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::rx;
use super::record::Precondition;
use super::util::version::app_version;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode, Needs};
use regex::Regex;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const RULE: u32 = 25;
const SHARED: [&str; 2] = ["publish.mjs", "latest-json.mjs"];

static STALE: LazyLock<Regex> = LazyLock::new(|| rx(r"[_-](\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?)[_.-]"));
static INSTALLER: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(exe|msi|dmg|deb|rpm|AppImage|sig)$"));
static NOTES: LazyLock<Regex> = LazyLock::new(|| rx(r"RELEASE_NOTES\.md$"));
static FIRST_LAUNCH: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)first launch"));

/// Source with the leading comment block (and the shebang) removed: the explanation differs per app, the code must not.
fn normalized(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let skip = lines.iter().take_while(|l| l.starts_with("#!") || l.starts_with("//")).count();
    lines[skip..].join("\n")
}

fn static_findings(ctx: &Ctx) -> Vec<Finding> {
    let mut out = Vec::new();
    for name in SHARED {
        let shared_path = format!("conformance/release/{name}");
        let Ok(shared) = ctx.read_needed(&shared_path) else { continue };
        let shared = normalized(&shared);
        let suffix = format!("release/{name}");
        for f in ctx
            .files()
            .iter()
            .filter(|f| f.ends_with(&suffix) && !f.starts_with("conformance/"))
        {
            let Ok(copy) = ctx.read_needed(f) else { continue };
            if normalized(&copy) != shared {
                // Warning, not error: C08 was never gated (docs/gates.toml [[not_gated]], review 2026-12-20); apps/pacenotes and apps/sighter
                // still carry a different publish.mjs (ER-41: a check starts report-only).
                out.push(Finding::warn(
                    "C08",
                    RULE,
                    f,
                    1,
                    format!("{f} differs from the shared {name}"),
                    format!("Delete the copy and use conformance/release/{name} unmodified."),
                ));
            }
        }
    }
    out
}

/// Every file under `dir`, folders walked in name order.
fn walk(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    let mut out = Vec::new();
    for e in entries {
        if e.file_type()?.is_dir() {
            out.extend(walk(&e.path())?);
        } else {
            out.push(e.path());
        }
    }
    Ok(out)
}

/// A JSON value as JavaScript prints it in a template string.
fn js_text(v: Option<&Value>) -> String {
    match v {
        None => "undefined".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn artifact_findings(ctx: &Ctx, dir: &Path) -> Vec<Finding> {
    let err = |file: &str, message: String, fix: &str| Finding::error("C08", RULE, file, 1, message, fix);
    let shown = dir.display().to_string();
    let files = match walk(dir) {
        Ok(f) => f,
        Err(e) => {
            return vec![err(
                &shown,
                format!("cannot read the artifacts folder: {e}"),
                "Pass --artifacts <folder with the release files>.",
            )];
        }
    };
    if files.is_empty() {
        return vec![err(
            &shown,
            "the artifacts folder is empty".into(),
            "Collect the installers, signatures, notes and latest.json there.",
        )];
    }
    let version = match ctx.config().run_input("version") {
        Some(v) => Some(v.strip_prefix('v').unwrap_or(v).to_string()),
        None => app_version(ctx),
    };
    let Some(version) = version else {
        return vec![err(
            &shown,
            "the app version is unknown (--version vX.Y.Z)".into(),
            "Pass the release version.",
        )];
    };
    let rel = |f: &Path| {
        f.strip_prefix(dir)
            .map_or_else(|_| f.display().to_string(), |r| r.to_string_lossy().replace('\\', "/"))
    };
    let name = |f: &Path| f.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    let mut out = Vec::new();
    for f in &files {
        let base = name(f);
        if let Some(m) = STALE.captures(&base)
            && INSTALLER.is_match(&base)
            && m[1] != version
        {
            out.push(err(
                &rel(f),
                format!(
                    "{base} is version {}, the release is {version} (a stale installer from an earlier build)",
                    &m[1]
                ),
                "Clear the bundle folder before building so an old installer is never collected.",
            ));
        }
    }
    match files.iter().find(|f| NOTES.is_match(&f.to_string_lossy())) {
        None => out.push(err(
            &shown,
            "no RELEASE_NOTES.md in the artifacts".into(),
            "Generate the release notes into the artifacts folder.",
        )),
        Some(notes) => {
            let text = std::fs::read(notes)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            if !FIRST_LAUNCH.is_match(&text) {
                out.push(err(
                    &rel(notes),
                    "the release notes have no \"First launch\" section (until the apps are signed)".into(),
                    "Add the First launch section to the notes template.",
                ));
            }
        }
    }
    match files.iter().find(|f| f.to_string_lossy().ends_with("latest.json")) {
        None => out.push(err(
            &shown,
            "no latest.json in the artifacts".into(),
            "Run latest-json.mjs after the bundles are signed.",
        )),
        Some(latest) => {
            let at = rel(latest);
            let text = std::fs::read(latest)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            match serde_json::from_str::<Value>(&text) {
                Err(e) => out.push(err(
                    &at,
                    format!("latest.json is not valid JSON: {e}"),
                    "Regenerate it with latest-json.mjs.",
                )),
                Ok(j) => {
                    if j.get("version").and_then(Value::as_str) != Some(version.as_str()) {
                        out.push(err(
                            &at,
                            format!("latest.json says {}, the release is {version}", js_text(j.get("version"))),
                            "Regenerate latest.json for this version.",
                        ));
                    }
                    let entries: Vec<(&String, &Value)> = j
                        .get("platforms")
                        .and_then(Value::as_object)
                        .map(|m| m.iter().collect())
                        .unwrap_or_default();
                    if entries.is_empty() {
                        out.push(err(
                            &at,
                            "latest.json lists no platform".into(),
                            "Sign the updater artifacts (TAURI_SIGNING_PRIVATE_KEY, createUpdaterArtifacts).",
                        ));
                    }
                    for (k, v) in entries {
                        let url = js_text(v.get("url"));
                        if !url.starts_with("https://") {
                            out.push(err(
                                &at,
                                format!("{k}: the url is not https ({url})"),
                                "Use the public https base URL of the release.",
                            ));
                        }
                        let signed = match v.get("signature") {
                            None | Some(Value::Null | Value::Bool(false)) => false,
                            Some(Value::String(s)) => !s.is_empty(),
                            Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
                            Some(_) => true,
                        };
                        if !signed {
                            out.push(err(
                                &at,
                                format!("{k}: no signature"),
                                "Only signed updater artifacts belong in latest.json.",
                            ));
                        }
                    }
                }
            }
        }
    }
    out
}

/// The check.
pub struct C08;

impl Check for C08 {
    fn id(&self) -> &'static str {
        "C08"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "Shared release scripts used; release artifacts consistent"
    }

    fn mode(&self) -> Mode {
        // C08 was never gated (docs/gates.toml [[not_gated]], review 2026-12-20): apps/pacenotes and apps/sighter carry a publish.mjs that differs from the shared one.
        Mode::ReportOnly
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
                ("conformance/release/publish.mjs", "#!/usr/bin/env node\n// shared\nrun();\n"),
                ("conformance/release/latest-json.mjs", "// shared\nlatest();\n"),
                ("app/release/publish.mjs", "// drifted\nrun_differently();\n"),
                ("app2/release/latest-json.mjs", "// another comment\nlatest();\n"),
            ],
            expect: vec![("app/release/publish.mjs", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = static_findings(ctx);
        if let Some(dir) = ctx.config().run_input("artifacts") {
            findings.extend(artifact_findings(ctx, Path::new(dir)));
        }
        CheckOutput {
            findings,
            probes: SHARED.len(),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "the shared release scripts were read".into(),
            },
        }
    }
}
