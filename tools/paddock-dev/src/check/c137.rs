//! C137 (ER-21 class "a spec imports what its CI job never builds": the Debrief dock spec imported the kit by package name, which
//! resolves to `ui/dist`; Debrief's e2e job has no `build:e2e` step, so every shard failed with "Cannot find module" and ran no test;
//! review of 7bcba6e54, 2026-11-17).
//!
//! An app's e2e spec (`apps/<app>/app/e2e/*.ts`) that value-imports `@decryp7/paddock-e2e` gets the built package
//! (`ui/dist/paddock-e2e`). It needs one of: the app builds it in its own CI contract, or the spec imports the kit's source by a relative
//! path (as `e2e/test.ts` does with `pinned-clock.ts`). `import type` is erased and is not read. The contract is
//! `apps/<app>/paddock.ci.json` (ER-42: read through the declared data, never by grepping a workflow that may belong to another job): its
//! `workflow` names the app's own workflow file, whose steps' `run` text must run `build:e2e` in each of its jobs that run Playwright (a
//! build in another job, or a comment, does not count; a workflow with no Playwright job cannot be judged and is reported); an app without
//! one is a leg of ci.yml, and each of its `e2e*` command lists (`e2e`, `e2eWebkit`) must run it. An app with no readable contract is
//! reported (the check cannot tell). A file that exists but cannot be read is not measured (ER-33).
//! ER-41: blocking (mode gate) since its first green run on the real tree, ci.yml run 8869 (cdd4c3d10, 2026-11-24).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C137-e2e-kit-import.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c137-*.json` and `tests/it/check_c137.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{DOT, is_js_space, rx};
use super::record::Precondition;
use super::util::workflows::{parse_jobs, parse_steps};
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

static SPEC: LazyLock<Regex> = LazyLock::new(|| rx(r"^apps/([^/]+)/app/e2e/.+\.ts$"));
/// The import without JavaScript's `(?!type\b)` after the keyword, which [`kit_import_line`] applies by hand.
static KIT_IMPORT: LazyLock<Regex> =
    LazyLock::new(|| rx(r#"\A\s*(?:import|export)(\s+)[^;]*?\bfrom\s*['"]@decryp7/paddock-e2e(?:/[^'"]*)?['"]"#));
static TYPE_WORD: LazyLock<Regex> = LazyLock::new(|| rx(r"\Atype\b"));
static BUILD_STEP: LazyLock<Regex> = LazyLock::new(|| rx(r"\bbuild:e2e\b"));
static TRAILING_COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"\s#{DOT}*$")));
static PLAYWRIGHT: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)\bplaywright\b"));
static E2E_KEY: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)^e2e"));

/// Whether command text runs `build:e2e` on a line that is not a comment.
fn runs_build(text: &str) -> bool {
    text.split('\n')
        .any(|l| !l.trim_matches(is_js_space).starts_with('#') && BUILD_STEP.is_match(&TRAILING_COMMENT.replace(l, "")))
}

/// A file the check needs: `Ok(None)` when it is not there, `Err` when it is there but cannot be read.
fn read_needed(ctx: &Ctx, rel: &str) -> Result<Option<std::sync::Arc<String>>, String> {
    match ctx.read(rel) {
        Some(t) => Ok(Some(t)),
        None if ctx.exists(rel) => Err(rel.to_string()),
        None => Ok(None),
    }
}

/// Whether the app's declared CI builds the kit: `Some(true)`, `Some(false)`, or `None` when its contract cannot be read or judged.
/// `Err` names a file that exists but could not be read.
pub fn app_builds_kit(ctx: &Ctx, app: &str) -> Result<Option<bool>, String> {
    let Some(text) = read_needed(ctx, &format!("apps/{app}/paddock.ci.json"))? else {
        return Ok(None);
    };
    let Ok(contract) = serde_json::from_str::<Value>(&text) else {
        return Ok(None);
    };
    if let Some(workflow) = contract.get("workflow").and_then(Value::as_str) {
        let Some(text) = read_needed(ctx, &format!(".gitea/workflows/{workflow}"))? else {
            return Ok(None);
        };
        // Only the jobs that run Playwright count, each by its own steps (a build in another job is on another runner and does not carry over).
        let e2e_jobs: Vec<_> = parse_jobs(&text)
            .into_iter()
            .filter(|j| {
                parse_steps(&j.text)
                    .iter()
                    .any(|s| PLAYWRIGHT.is_match(s.run.as_deref().unwrap_or("")))
            })
            .collect();
        if e2e_jobs.is_empty() {
            return Ok(None);
        }
        return Ok(Some(
            e2e_jobs
                .iter()
                .all(|j| parse_steps(&j.text).iter().any(|s| runs_build(s.run.as_deref().unwrap_or("")))),
        ));
    }
    // A leg of ci.yml: the contract's e2e command lists (`e2e`, `e2eWebkit`, ...) are what the e2e legs run, one command per line.
    let lists: Vec<&Vec<Value>> = contract
        .as_object()
        .map(|o| {
            o.iter()
                .filter(|(k, _)| E2E_KEY.is_match(k))
                .filter_map(|(_, v)| v.as_array())
                .collect()
        })
        .unwrap_or_default();
    if lists.is_empty() {
        return Ok(None);
    }
    Ok(Some(lists.iter().all(|v| {
        v.iter().any(|c| match c {
            Value::String(s) => runs_build(s),
            other => runs_build(&other.to_string()),
        })
    })))
}

/// The 1-based line of the first value import of the kit by package name in `text`, or 0 when there is none.
pub fn kit_import_line(text: &str) -> usize {
    let starts = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1));
    for p in starts {
        let Some(c) = KIT_IMPORT.captures(&text[p..]) else { continue };
        let gap = c.get(1).map_or("", |g| g.as_str());
        // JavaScript's `\s+(?!type\b)`: with one white-space character, a `type` after it fails; with more, `\s+` can stop short.
        if gap.chars().count() == 1 && TYPE_WORD.is_match(&text[p + c.get(1).map_or(0, |g| g.end())..]) {
            continue;
        }
        let first = text[p..].char_indices().find(|(_, ch)| !is_js_space(*ch)).map_or(0, |(i, _)| i);
        return text[..p + first].matches('\n').count() + 1;
    }
    0
}

/// The check.
pub struct C137;

impl Check for C137 {
    fn id(&self) -> &'static str {
        "C137"
    }

    fn rule(&self) -> u32 {
        21
    }

    fn title(&self) -> &'static str {
        "An app e2e spec imports the kit by package name only when its CI job builds it"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("apps/a/app/e2e/a.e2e.ts", "// a\nimport { k } from '@decryp7/paddock-e2e';\n"),
                ("apps/a/paddock.ci.json", "{\"e2e\":[\"npm run build -w ui\"]}"),
                ("apps/b/app/e2e/b.e2e.ts", "import { k } from '@decryp7/paddock-e2e';\n"),
                ("apps/b/paddock.ci.json", "{\"e2e\":[\"npm run build:e2e -w ui\"]}"),
                ("ui/e2e/c.spec.ts", "import { k } from '@decryp7/paddock-e2e';\n"),
            ],
            expect: vec![("apps/a/app/e2e/a.e2e.ts", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let mut unread = Vec::new();
        let mut probes = 0;
        let mut builds: HashMap<String, Option<bool>> = HashMap::new();
        for f in ctx.files().iter() {
            let Some(m) = SPEC.captures(f) else { continue };
            probes += 1;
            let Some(text) = ctx.read(f) else {
                unread.push(f.clone());
                continue;
            };
            if !text.contains("paddock-e2e") {
                continue;
            }
            let line = kit_import_line(&text);
            let app = m[1].to_string();
            let built = if line == 0 {
                Some(true)
            } else if let Some(b) = builds.get(&app) {
                *b
            } else {
                match app_builds_kit(ctx, &app) {
                    Ok(b) => {
                        builds.insert(app.clone(), b);
                        b
                    }
                    Err(file) => {
                        unread.push(file);
                        continue;
                    }
                }
            };
            if built == Some(true) {
                continue;
            }
            let message = if built.is_none() {
                format!(
                    "imports @decryp7/paddock-e2e by package name (ui/dist) and apps/{app}/paddock.ci.json or its workflow cannot be read, so the build cannot be checked"
                )
            } else {
                format!(
                    "imports @decryp7/paddock-e2e by package name, which resolves to ui/dist, but {app}'s declared CI never runs `build:e2e`: every shard fails with \"Cannot find module\""
                )
            };
            out.push(Finding::error(
                "C137",
                21,
                f,
                line,
                message,
                "Import the source by a relative path (`../../../../ui/projects/paddock-e2e/src/<file>.ts`, as e2e/test.ts does), or add the `npm run build:e2e -w ui` step to the app's workflow.",
            ));
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} app e2e specs read"),
            },
        }
        .unless_unread(&unread)
    }
}
