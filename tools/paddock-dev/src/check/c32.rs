//! C32: the translation catalogs are current (plan X48, decision D10). The app declares its build in `paddock-i18n.json` (see
//! @decryp7/paddock-ui bin/i18n-build.mjs); this check runs `paddock-i18n build --check --no-extract` against the committed files: every
//! catalog still equals what its sources produce, every runtime JSON equals its catalog, nothing was hand-merged. The catalog of the
//! built `$localize` messages is read as committed (no build in the conformance step); the app's CI also runs `paddock-i18n build
//! --check` after its build, which re-extracts. `"i18n": { "config": "app/paddock-i18n.json" }` in paddock.conformance.json names the
//! file (default `<appDir>/paddock-i18n.json`).
//!
//! The one program it starts is the app's own installed `paddock-i18n.mjs` under `node`, with a 60 second limit (a hang detector).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C32-i18n-catalogs.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c32-*.json` and `tests/it/check_c32.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::rx;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Needs};
use paddock_proc::{Limits, Outcome, run_bounded};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;

const RULE: u32 = 40;
const LIMIT: Duration = Duration::from_secs(60);
static PREFIX: LazyLock<Regex> = LazyLock::new(|| rx(r"^paddock-i18n:\s*"));

/// How the app's `paddock-i18n build --check --no-extract` ended.
enum Ran {
    /// `@decryp7/paddock-ui` is not installed where the app looks.
    Missing,
    /// Its status (1 when it did not exit on its own) and its output, standard output then standard error, trimmed.
    Done(i32, String),
}

fn run_paddock_i18n(root: &Path, config_file: &Path, app_dir: &str) -> Ran {
    let parent = config_file.parent().unwrap_or(root);
    let bin = [
        root.join(app_dir).join("node_modules"),
        root.join("node_modules"),
        parent.join("node_modules"),
    ]
    .into_iter()
    .map(|nm| nm.join("@decryp7").join("paddock-ui").join("bin").join("paddock-i18n.mjs"))
    .find(|f| f.exists());
    let Some(bin) = bin else { return Ran::Missing };
    let mut cmd = Command::new("node");
    cmd.arg(&bin)
        .args(["build", "--check", "--no-extract", "--config"])
        .arg(config_file)
        .current_dir(parent);
    match run_bounded(cmd, Limits::new(LIMIT)) {
        Ok(out) => {
            let status = match out.outcome {
                Outcome::Exited(s) => s.code().unwrap_or(1),
                _ => 1,
            };
            Ran::Done(status, format!("{}{}", out.stdout_text(), out.stderr_text()).trim().to_string())
        }
        Err(_) => Ran::Done(1, String::new()),
    }
}

/// The check.
pub struct C32;

impl Check for C32 {
    fn id(&self) -> &'static str {
        "C32"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "The translation catalogs are current"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Apps
    }

    fn needs(&self) -> Needs {
        Needs::Ui
    }

    fn control(&self) -> Control {
        // An app with no `paddock-i18n.json` is the one case that starts nothing: a tree of memory has no folder to run in.
        Control {
            files: vec![("app/package.json", "{}\n")],
            expect: vec![("app/paddock-i18n.json", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let app_dir = ctx.config().str("appDir").to_string();
        let rel = ctx
            .config()
            .get("i18n")
            .get("config")
            .and_then(serde_json::Value::as_str)
            .map_or_else(|| format!("{app_dir}/paddock-i18n.json"), str::to_string);
        let done = |findings: Vec<Finding>| CheckOutput {
            findings,
            probes: 1,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{rel} looked up"),
            },
        };
        if !ctx.exists(&rel) {
            return done(vec![Finding::warn(
                "C32",
                RULE,
                &rel,
                1,
                "no paddock-i18n.json: the app does not declare its translation build, so nothing keeps its catalogs current",
                "Add paddock-i18n.json (see @decryp7/paddock-ui, paddock-i18n build) and run `paddock-i18n build`.",
            )]);
        }
        let config_file: PathBuf = ctx.root().join(&rel);
        match run_paddock_i18n(ctx.root(), &config_file, &app_dir) {
            Ran::Missing => done(vec![Finding::warn(
                "C32",
                RULE,
                &rel,
                1,
                "@decryp7/paddock-ui is not installed, so the catalogs were not checked",
                "Run `npm ci` before the conformance step.",
            )]),
            Ran::Done(0, _) => done(Vec::new()),
            Ran::Done(_, output) => {
                let first = output
                    .split('\n')
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("the build check failed");
                let why = PREFIX.replace(first, "");
                done(vec![Finding::error(
                    "C32",
                    RULE,
                    &rel,
                    1,
                    format!("the translation files are not current: {why}"),
                    "Run `paddock-i18n build` (npm run i18n) and commit the result; never edit the catalogs by hand.",
                )])
            }
        }
    }
}
