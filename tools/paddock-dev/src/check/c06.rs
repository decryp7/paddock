//! C06: every workflow step that hands `TAURI_SIGNING_PRIVATE_KEY` or `TAURI_UPDATER_PUBKEY` to a build strips whitespace first (or calls a
//! script or shared helper that does). Catches B09 (Pitwall's base64 "Invalid symbol 10").
//!
//! A step is read through [`super::util::workflows`]; the scripts it names (`*.sh`, `*.mjs` that exist in the tree) count as its text.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C06-key-strip.mjs`, retired with decision 371): its answers are recorded in
//! `tests/fixtures/check/recorded/c06-*.json` and `tests/it/check_c06.rs` holds this check to them, on the JavaScript test's own cases.

use super::finding::Finding;
use super::jsre::rx;
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

/// The keys a build reads that carry a signing secret.
pub const KEYS: [&str; 2] = ["TAURI_SIGNING_PRIVATE_KEY", "TAURI_UPDATER_PUBKEY"];

static HELPER: LazyLock<Regex> = LazyLock::new(|| rx(r"strip-keys|strip-signing-keys"));
static STRIP_LINE: LazyLock<Regex> =
    LazyLock::new(|| rx(r#"tr\s+-d\s+['"][^'"]*(?:\\n|\\r|\s)|\.replace\(\s*/\\s|sed\s+[^\n]*\\s|gsub\("#));
static SCRIPT: LazyLock<Regex> = LazyLock::new(|| rx(r"[0-9A-Za-z_./-]+\.(?:sh|mjs)\b"));

/// Whether `text` strips `key`: `tr -d` / `sed` / `.replace(/\s/)` on a line that names it, or the shared strip-keys helper.
pub fn strips_key(text: &str, key: &str) -> bool {
    HELPER.is_match(text) || text.split('\n').any(|l| l.contains(key) && STRIP_LINE.is_match(l))
}

/// The scripts `text` names that exist in the tree, without a leading `./`, each once (`referencedScripts` of `util/fs.mjs`).
pub fn referenced_scripts(ctx: &Ctx, text: &str) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for m in SCRIPT.find_iter(text) {
        let p = m.as_str().strip_prefix("./").unwrap_or(m.as_str()).to_string();
        if !seen.contains(&p) && ctx.exists(&p) {
            seen.push(p);
        }
    }
    seen
}

/// The check.
pub struct C06;

impl Check for C06 {
    fn id(&self) -> &'static str {
        "C06"
    }

    fn rule(&self) -> u32 {
        25
    }

    fn title(&self) -> &'static str {
        "Signing keys are stripped of whitespace before the bundler reads them"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![(
                ".gitea/workflows/build.yml",
                "name: b\njobs:\n  bundle:\n    runs-on: ubuntu-latest\n    steps:\n      - name: Strips\n        env:\n          TAURI_SIGNING_PRIVATE_KEY: ${{ secrets.K }}\n        run: |\n          export TAURI_SIGNING_PRIVATE_KEY=\"$(printf '%s' \"$TAURI_SIGNING_PRIVATE_KEY\" | tr -d ' \\t\\r\\n')\"\n      - name: Build\n        env:\n          TAURI_UPDATER_PUBKEY: ${{ secrets.U }}\n        run: npx tauri build\n",
            )],
            expect: vec![(".gitea/workflows/build.yml", 11)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let workflows = ctx.workflows();
        let mut findings = Vec::new();
        let mut steps = 0;
        let mut unread: Vec<String> = Vec::new();
        for w in workflows.iter() {
            if ctx.read(&w.file).is_none() {
                unread.push(format!("{} could not be read", w.file));
            }
        }
        if workflows.is_empty() {
            let dir = ctx.config().str("workflowsDir");
            findings.push(Finding::error(
                "C06",
                25,
                dir,
                1,
                "no workflow files found",
                "Point workflowsDir at the folder with the build workflow.",
            ));
        }
        for w in workflows.iter() {
            for step in &w.steps {
                steps += 1;
                let keys: Vec<&str> = KEYS
                    .iter()
                    .copied()
                    .filter(|k| step.env.iter().any(|(name, _)| name == k))
                    .collect();
                if keys.is_empty() {
                    continue;
                }
                let run = step.run.clone().unwrap_or_default();
                let mut parts = vec![run.clone(), step.uses.clone().unwrap_or_default()];
                for p in referenced_scripts(ctx, &run) {
                    match ctx.read(&p) {
                        Some(t) => parts.push(t.to_string()),
                        None => unread.push(format!("{p} (run by {}) could not be read", w.file)),
                    }
                }
                let text = parts.join("\n");
                for key in keys {
                    if !strips_key(&text, key) {
                        let name = step
                            .name
                            .clone()
                            .or_else(|| step.uses.clone())
                            .unwrap_or_else(|| "unnamed".to_string());
                        findings.push(Finding::error(
                            "C06",
                            25,
                            &w.file,
                            step.line,
                            format!("step \"{name}\" passes {key} to the build without stripping whitespace"),
                            "Run `eval \"$(node conformance/release/strip-keys.mjs)\"` (or tr -d ' \\t\\r\\n') before the bundler.",
                        ));
                    }
                }
            }
        }
        CheckOutput {
            findings,
            probes: steps.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{} workflow file(s), {steps} step(s) read", workflows.len()),
            },
        }
        // The JavaScript check answered an unreadable workflow or script as an empty one (no steps, no strip): blind, never a pass (ER-33).
        .unless_blind(&unread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strip_is_a_tr_sed_or_replace_on_the_line_naming_the_key_or_the_shared_helper() {
        let tr = "export TAURI_UPDATER_PUBKEY=\"$(printf '%s' \"$TAURI_UPDATER_PUBKEY\" | tr -d ' \\t\\r\\n')\"";
        assert!(strips_key(tr, "TAURI_UPDATER_PUBKEY"));
        assert!(
            !strips_key(tr, "TAURI_SIGNING_PRIVATE_KEY"),
            "another key's line does not strip this one"
        );
        assert!(strips_key(
            "eval \"$(node conformance/release/strip-keys.mjs)\"",
            "TAURI_SIGNING_PRIVATE_KEY"
        ));
        assert!(strips_key(
            "K=$(echo $TAURI_SIGNING_PRIVATE_KEY | sed 's/\\s//g')",
            "TAURI_SIGNING_PRIVATE_KEY"
        ));
        assert!(!strips_key("npx tauri build", "TAURI_SIGNING_PRIVATE_KEY"));
    }
}
