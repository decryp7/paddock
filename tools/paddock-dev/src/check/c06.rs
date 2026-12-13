//! C06: every workflow step that hands `TAURI_SIGNING_PRIVATE_KEY` or `TAURI_UPDATER_PUBKEY` to a build strips whitespace first, or calls a
//! script or the shared helper that does (rule 25). It catches B09 (Pitwall's base64 "Invalid symbol 10"). A step "strips" a key when its
//! `run`, its `uses` or a `.sh`/`.mjs` script its `run` names has `tr -d` of a newline or space, a `.replace(/\s`, a `sed` with `\s` or a
//! `gsub(` on a line that names the key, or anywhere names the shared helper (`strip-keys`, `strip-signing-keys`). A workflow or a named
//! script that cannot be read is not measured (ER-33).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C06-key-strip.mjs`, retired with decision 371): its answers are recorded in
//! `tests/fixtures/check/recorded/c06-*.json` and `tests/it/check_c06.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::rx;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

/// The variables that carry a signing key or the updater's public key.
pub const KEYS: [&str; 2] = ["TAURI_SIGNING_PRIVATE_KEY", "TAURI_UPDATER_PUBKEY"];

static HELPER: LazyLock<Regex> = LazyLock::new(|| rx(r"strip-keys|strip-signing-keys"));
static STRIP: LazyLock<Regex> = LazyLock::new(|| rx(r#"tr\s+-d\s+['"][^'"]*(?:\\n|\\r|\s)|\.replace\(\s*/\\s|sed\s+[^\n]*\\s|gsub\("#));
static SCRIPT: LazyLock<Regex> = LazyLock::new(|| rx(r"[0-9A-Za-z_./-]+\.(?:sh|mjs)\b"));

const RULE: u32 = 25;
const FIX: &str = "Run `eval \"$(node conformance/release/strip-keys.mjs)\"` (or tr -d ' \\t\\r\\n') before the bundler.";

/// Whether `text` strips `key`: a `tr -d`, `sed` or `.replace` of white space on a line that names it, or the shared strip-keys helper.
pub fn strips_key(text: &str, key: &str) -> bool {
    HELPER.is_match(text) || text.split('\n').any(|l| l.contains(key) && STRIP.is_match(l))
}

/// The `.sh` and `.mjs` paths `run` names, once each in the order they first appear, without a leading `./`.
pub fn named_scripts(run: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for m in SCRIPT.find_iter(run) {
        if seen.insert(m.as_str()) {
            let p = m.as_str();
            out.push(p.strip_prefix("./").unwrap_or(p).to_string());
        }
    }
    out
}

/// The check.
pub struct C06;

impl Check for C06 {
    fn id(&self) -> &'static str {
        "C06"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "Signing keys are stripped of whitespace before the bundler reads them"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Both
    }

    fn control(&self) -> Control {
        Control {
            files: vec![(
                ".gitea/workflows/release.yml",
                "jobs:\n  b:\n    steps:\n      - name: build\n        run: npm run tauri build\n        env:\n          TAURI_SIGNING_PRIVATE_KEY: x\n",
            )],
            expect: vec![(".gitea/workflows/release.yml", 4)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let workflows = ctx.workflows();
        if workflows.is_empty() {
            let dir = ctx.config().str("workflowsDir").to_string();
            return CheckOutput {
                findings: vec![Finding::error(
                    "C06",
                    RULE,
                    &dir,
                    1,
                    "no workflow files found",
                    "Point workflowsDir at the folder with the build workflow.",
                )],
                probes: 1,
                completed: true,
                precondition: Precondition {
                    met: true,
                    detail: "no workflow file to read".to_string(),
                },
            };
        }
        let mut findings = Vec::new();
        let mut unread = Vec::new();
        let mut probes = 0;
        for w in workflows.iter() {
            // The workflow reader takes an unreadable file as empty: it is not measured.
            if ctx.read(&w.file).is_none() {
                unread.push(w.file.clone());
                continue;
            }
            for step in &w.steps {
                let keys: Vec<&str> = KEYS.iter().copied().filter(|k| step.env.iter().any(|(n, _)| n == k)).collect();
                if keys.is_empty() {
                    continue;
                }
                probes += 1;
                let run = step.run.clone().unwrap_or_default();
                let mut parts = vec![run.clone(), step.uses.clone().unwrap_or_default()];
                for p in named_scripts(&run).into_iter().filter(|p| ctx.exists(p)) {
                    match ctx.read(&p) {
                        Some(t) => parts.push(t.to_string()),
                        None => {
                            unread.push(p);
                            parts.push(String::new());
                        }
                    }
                }
                let text = parts.join("\n");
                for key in keys {
                    if !strips_key(&text, key) {
                        let name = step.name.as_deref().or(step.uses.as_deref()).unwrap_or("unnamed");
                        findings.push(Finding::error(
                            "C06",
                            RULE,
                            &w.file,
                            step.line,
                            format!("step \"{name}\" passes {key} to the build without stripping whitespace"),
                            FIX,
                        ));
                    }
                }
            }
        }
        CheckOutput {
            findings,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{} workflow file(s) read", workflows.len()),
            },
        }
        .unless_unread(&unread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strip_on_the_keys_line_or_the_shared_helper_counts() {
        assert!(strips_key(
            "export K=$(echo \"$TAURI_SIGNING_PRIVATE_KEY\" | tr -d ' \\n')",
            "TAURI_SIGNING_PRIVATE_KEY"
        ));
        assert!(strips_key(
            "eval \"$(node conformance/release/strip-keys.mjs)\"",
            "TAURI_UPDATER_PUBKEY"
        ));
        assert!(!strips_key("echo $TAURI_SIGNING_PRIVATE_KEY", "TAURI_SIGNING_PRIVATE_KEY"));
        assert!(!strips_key(
            "tr -d ' \\n'\necho $TAURI_SIGNING_PRIVATE_KEY",
            "TAURI_SIGNING_PRIVATE_KEY"
        ));
    }

    #[test]
    fn scripts_are_named_once_without_a_leading_dot_slash() {
        assert_eq!(
            named_scripts("bash ./a/b.sh && node c.mjs; bash a/b.sh x.shx"),
            ["a/b.sh", "c.mjs", "a/b.sh"]
        );
    }
}
