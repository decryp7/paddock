//! C13: the Rust lint preset (plan X11, lint/). The workspace's `[workspace.lints]` has every lint of `lint/workspace-lints.toml` at that
//! level or stricter, every member crate opts in with `[lints] workspace = true`, and the root clippy.toml lists every `disallowed-methods`
//! and `disallowed-types` path of `lint/clippy.toml` (an app may add paths and reword reasons, not drop a path).
//!
//! C13 is gated per app (scope `apps`); Debrief omits the two keyring::Entry / keyring_core::Entry type entries on purpose, until its secrets
//! move to paddock-secrets files (its C99 waivers in paddock.waivers.toml). Pitcrew and Spotter carry them since their credential calls go
//! through paddock-secrets' Vault port (ADR 0077 WP-4).
//!
//! The Paddock checkout with `lint/` comes from `--paddock <dir>` (or the checkout the run starts in); the config keys `lintPreset`,
//! `clippyPreset` and `gatesText` replace what is read from it (tests and the positive control).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C13-rust-lints.mjs`, retired with decision 371): its answers are recorded in
//! `tests/fixtures/check/recorded/c13-*.json` and `tests/it/check_c13.rs` holds this check to them. The apps' own workflows run it through
//! `./dev conformance --app <app> --root apps/<app> --only C13 --paddock .`.

use super::finding::Finding;
use super::jsre::{DOT, rx, trim};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Needs};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

static TABLE_HEAD: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"^\[[^\]]+\]\s*(?:#{DOT}*)?$")));
static ARRAY_HEAD: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"^\[\[[^\]]+\]\]\s*(?:#{DOT}*)?$")));
static HEAD_COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"\s*#{DOT}*$")));
static LEVEL_LINE: LazyLock<Regex> = LazyLock::new(|| rx(r#"^\s*([\w:-]+)\s*=\s*(?:"(\w+)"|\{[^}]*\blevel\s*=\s*"(\w+)")"#));
static PATH_ITEM: LazyLock<Regex> = LazyLock::new(|| rx(r#"(?m)^\s*\{[^}\n]*?\bpath\s*=\s*"([^"]+)""#));
static CONTRACT_DIR_HEAD: LazyLock<Regex> = LazyLock::new(|| rx(r"^\.\/?"));
static EXCLUDE: LazyLock<Regex> = LazyLock::new(|| rx(r"\bexclude\s*=\s*\[([^\]]*)\]"));
static QUOTED: LazyLock<Regex> = LazyLock::new(|| rx(r#""([^"]+)""#));
static WORKSPACE_TRUE: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*workspace\s*=\s*true\b"));
static LINTS_WORKSPACE_TRUE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\s*lints\.workspace\s*=\s*true\b"));
static ARRAY_OPEN: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\[\["));

/// `deny` > `warn` > `allow`, as clippy and rustc order them; `None` for a word that is none of them.
fn level_rank(level: &str) -> Option<u8> {
    match level {
        "allow" => Some(0),
        "warn" => Some(1),
        "deny" => Some(2),
        "forbid" => Some(3),
        _ => None,
    }
}

/// `{ lint: level }` from the lines of one `[workspace.lints.*]` table (`key = "warn"` or `key = { level = "warn", ... }`), in the order the
/// lints first appear; a lint named twice keeps its place and its last level.
pub fn lint_levels<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for l in lines {
        if let Some(m) = LEVEL_LINE.captures(l) {
            let level = m.get(2).or_else(|| m.get(3)).map_or("", |x| x.as_str()).to_string();
            match out.iter_mut().find(|(k, _)| *k == m[1]) {
                Some(slot) => slot.1 = level,
                None => out.push((m[1].to_string(), level)),
            }
        }
    }
    out
}

/// One table of a TOML text: its header as written (comment stripped, trimmed) and its lines, header first.
struct Table<'a> {
    header: String,
    lines: Vec<&'a str>,
}

/// The tables of a TOML text by their header lines, the way `tomlTables` of the JavaScript host cut it (line based on purpose: the
/// lint tables are read as the author wrote them).
fn toml_tables(text: &str) -> Vec<Table<'_>> {
    let mut tables: Vec<Table> = Vec::new();
    for l in text.split('\n') {
        if TABLE_HEAD.is_match(l) || ARRAY_HEAD.is_match(l) {
            tables.push(Table {
                header: trim(&HEAD_COMMENT.replace(l, "")).to_string(),
                lines: vec![l],
            });
        } else if let Some(t) = tables.last_mut() {
            t.lines.push(l);
        }
    }
    tables
}

/// The levels of table `[name]` in a Cargo.toml text, or `None` when the table is absent.
fn table_levels(text: &str, name: &str) -> Option<Vec<(String, String)>> {
    let want = format!("[{name}]");
    toml_tables(text)
        .iter()
        .find(|t| t.header == want)
        .map(|t| lint_levels(t.lines[1..].iter().copied()))
}

/// The paths listed in a clippy.toml text, from its `disallowed-methods` array or (`key`) another one.
pub fn disallowed_paths(text: &str, key: &str) -> Vec<String> {
    let Some(start) = rx(&format!(r"(?m)^{}\s*=", regex::escape(key))).find(text).map(|m| m.start()) else {
        return Vec::new();
    };
    let end = text[start..].find("\n]").map_or(text.len(), |i| start + i);
    PATH_ITEM.captures_iter(&text[start..end]).map(|m| m[1].to_string()).collect()
}

/// Where the app's Cargo workspace is, from the `cargo` field of its `paddock.ci.json`: `applies: false` for an app without Rust; no
/// contract at all (or one that is not JSON: the old reading) keeps the root.
pub fn workspace_base(ctx: &Ctx) -> (bool, String) {
    let Some(text) = ctx.read("paddock.ci.json") else {
        return (true, String::new());
    };
    let Ok(contract) = serde_json::from_str::<serde_json::Value>(&text) else {
        return (true, String::new());
    };
    let cargo = contract.get("cargo").and_then(serde_json::Value::as_str).unwrap_or("");
    if cargo.is_empty() {
        return (false, String::new());
    }
    let dir = CONTRACT_DIR_HEAD.replace(cargo, "");
    let dir = dir.strip_suffix('/').unwrap_or(&dir);
    (true, if dir.is_empty() { String::new() } else { format!("{dir}/") })
}

/// The array `key` of the `[[ratchet]]` entries of check C13 for `app` in a gates register text (ADR 0060 3.2).
fn ratchet_list(register: &str, app: &str, key: &str) -> Vec<String> {
    let id = rx(r#"(?m)^id\s*=\s*"C13""#);
    let app_re = rx(&format!(r#"(?m)^app\s*=\s*"{}""#, regex::escape(app)));
    let list_re = rx(&format!(r"(?m)^{}\s*=\s*\[([^\]]*)\]", regex::escape(key)));
    let mut out = Vec::new();
    for block in ARRAY_OPEN.split(register).skip(1) {
        if !block.starts_with("ratchet]]") || !id.is_match(block) || !app_re.is_match(block) {
            continue;
        }
        if let Some(list) = list_re.captures(block) {
            out.extend(QUOTED.captures_iter(&list[1]).map(|m| m[1].to_string()));
        }
    }
    out
}

/// The members `docs/gates.toml` lists in `not_yet` for this check and app: workspace members that have not opted in to the lint preset yet.
/// The list may only shrink (C100 checks that); here they are exempt.
pub fn ratchet_not_yet(register: &str, app: &str) -> Vec<String> {
    ratchet_list(register, app, "not_yet")
}

/// The clippy `disallowed-methods` paths the app's clippy.toml may lack while its ratchet lists them in `clippy_not_yet` (ADR 0060 3.2).
pub fn ratchet_clippy_not_yet(register: &str, app: &str) -> Vec<String> {
    ratchet_list(register, app, "clippy_not_yet")
}

/// The Paddock checkout for the run: `paddock` of the config when it holds `templates/repo/manifest.json`.
fn paddock_root(ctx: &Ctx) -> Option<PathBuf> {
    let p = ctx.config().str("paddock");
    (!p.is_empty() && Path::new(p).join("templates/repo/manifest.json").is_file()).then(|| PathBuf::from(p))
}

fn read_preset(ctx: &Ctx, key: &str, paddock: Option<&Path>, rel: &str) -> Result<String, String> {
    if let Some(text) = ctx.config().get(key).as_str() {
        return Ok(text.to_string());
    }
    let path = paddock
        .map(|p| p.join(rel))
        .ok_or_else(|| format!("no Paddock checkout to read {rel} from"))?;
    std::fs::read(&path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// The check.
pub struct C13;

impl Check for C13 {
    fn id(&self) -> &'static str {
        "C13"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "Rust lint preset: workspace lints, member opt-in and disallowed methods"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Apps
    }

    fn needs(&self) -> Needs {
        Needs::Rust
    }

    fn control_config(&self) -> Vec<(&'static str, serde_json::Value)> {
        vec![
            (
                "lintPreset",
                serde_json::json!("[workspace.lints.clippy]\nunwrap_used = \"warn\"\n"),
            ),
            (
                "clippyPreset",
                serde_json::json!("disallowed-methods = [\n    { path = \"std::env::temp_dir\", reason = \"x\" },\n]\n"),
            ),
            ("gatesText", serde_json::json!("")),
        ]
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "Cargo.toml",
                    "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.lints.clippy]\nexpect_used = \"warn\"\n",
                ),
                (
                    "clippy.toml",
                    "disallowed-methods = [\n    { path = \"std::env::temp_dir\", reason = \"y\" },\n]\n",
                ),
                ("crates/a/Cargo.toml", "[package]\nname = \"a\"\n\n[lints]\nworkspace = true\n"),
                ("crates/b/Cargo.toml", "[package]\nname = \"b\"\n"),
            ],
            expect: vec![("Cargo.toml", 1), ("crates/b/Cargo.toml", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        // Paddock's own root is not an app (its Rust workspaces are crates/ and apps/<app>/); the JavaScript contract skipped C13 there
        // (`conformance.skip`), and a Rust run named "paddock" over a root with no Cargo.toml keeps that: off by configuration, not a check that could not look.
        if ctx.config().app() == "paddock" && !ctx.exists("Cargo.toml") {
            return CheckOutput::not_applicable(
                "Paddock's own root is not an app (conformance.skip kept: its workspaces are crates/ and apps/<app>/)",
            );
        }
        let applied = |findings: Vec<Finding>, probes: usize, detail: &str| CheckOutput {
            findings,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: detail.to_string(),
            },
        };
        let paddock = paddock_root(ctx);
        let preset_given = ctx.config().get("lintPreset").is_string() && ctx.config().get("clippyPreset").is_string();
        if paddock.is_none() && !preset_given {
            return applied(
                vec![Finding::warn(
                    "C13",
                    40,
                    "lint",
                    1,
                    "no Paddock checkout with lint/ (--paddock): the Rust lint preset was not compared",
                    "Run with --paddock <checkout of paddock>.",
                )],
                1,
                "no Paddock checkout (reported)",
            );
        }
        let (applies, base) = workspace_base(ctx);
        if !applies {
            return CheckOutput::not_applicable("the app has no Rust workspace (paddock.ci.json names no cargo folder)");
        }
        let at = |f: &str| format!("{base}{f}");
        let broken = |what: &str, why: String| {
            applied(
                vec![Finding::error(
                    "C13",
                    40,
                    what,
                    1,
                    format!("cannot read {what}: {why}"),
                    "Run with --paddock <checkout of paddock> (it holds lint/).",
                )],
                1,
                "the lint preset could not be read (reported)",
            )
        };
        let mut unread: Vec<String> = Vec::new();
        // A register that is absent is empty (nothing is exempt); one that exists and cannot be read is not measured, never read as empty.
        let register = match ctx.config().get("gatesText").as_str() {
            Some(t) => t.to_string(),
            None => match paddock.as_ref().map(|p| std::fs::read(p.join("docs/gates.toml"))) {
                Some(Ok(b)) => String::from_utf8_lossy(&b).into_owned(),
                Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => {
                    unread.push("docs/gates.toml".to_string());
                    String::new()
                }
                _ => String::new(),
            },
        };
        let app = ctx.config().app();
        let not_yet = ratchet_not_yet(&register, app);
        let clippy_not_yet = ratchet_clippy_not_yet(&register, app);
        let lint_preset = match read_preset(ctx, "lintPreset", paddock.as_deref(), "lint/workspace-lints.toml") {
            Ok(t) => t,
            Err(e) => return broken("lint/workspace-lints.toml", e),
        };
        let mut out = Vec::new();
        let Some(root) = ctx.read(&at("Cargo.toml")) else {
            return applied(
                vec![Finding::error(
                    "C13",
                    40,
                    &at("Cargo.toml"),
                    1,
                    format!(
                        "there is no workspace Cargo.toml at the repository root{}",
                        if base.is_empty() { String::new() } else { format!(" of {base}") }
                    ),
                    "Add the workspace manifest with the [workspace.lints] tables from paddock/lint/workspace-lints.toml.",
                )],
                1,
                "no workspace manifest (reported)",
            );
        };
        for kind in ["rust", "clippy"] {
            let want = table_levels(&lint_preset, &format!("workspace.lints.{kind}")).unwrap_or_default();
            let have = table_levels(&root, &format!("workspace.lints.{kind}")).unwrap_or_default();
            for (lint, level) in &want {
                match have.iter().find(|(k, _)| k == lint) {
                    None => out.push(Finding::error(
                        "C13",
                        40,
                        &at("Cargo.toml"),
                        1,
                        format!("[workspace.lints.{kind}] lacks {lint} = \"{level}\""),
                        format!("Add {lint} = \"{level}\" to [workspace.lints.{kind}] (paddock/lint/workspace-lints.toml)."),
                    )),
                    Some((_, mine)) => {
                        // An unknown level in the root ranks below every known one (-1); one in the preset is never weaker than anything.
                        let weaker = match level_rank(level) {
                            Some(want) => level_rank(mine).is_none_or(|have| have < want),
                            None => false,
                        };
                        if weaker {
                            out.push(Finding::error(
                                "C13",
                                40,
                                &at("Cargo.toml"),
                                1,
                                format!("[workspace.lints.{kind}] {lint} = \"{mine}\" is weaker than the preset's \"{level}\""),
                                format!("Set {lint} to \"{level}\" or stricter."),
                            ));
                        }
                    }
                }
            }
        }
        let excluded: Vec<String> = EXCLUDE
            .captures(&root)
            .map(|c| QUOTED.captures_iter(&c[1]).map(|m| m[1].to_string()).collect())
            .unwrap_or_default();
        let root_manifest = at("Cargo.toml");
        let mut members = 0;
        for full in ctx
            .files()
            .iter()
            .filter(|f| f.starts_with(&base) && f.ends_with("Cargo.toml") && **f != root_manifest)
        {
            let file = &full[base.len()..];
            let dir: String = {
                let chars: Vec<char> = file.chars().collect();
                chars[..chars.len().saturating_sub("/Cargo.toml".len())].iter().collect()
            };
            if excluded.iter().any(|e| dir == *e || dir.starts_with(&format!("{e}/"))) || not_yet.contains(&dir) {
                continue;
            }
            let text = match ctx.read(full) {
                Some(t) => t.to_string(),
                None => {
                    unread.push(full.to_string());
                    String::new()
                }
            };
            let tables = toml_tables(&text);
            if !tables.iter().any(|t| t.header == "[package]") || tables.iter().any(|t| t.header == "[workspace]") {
                continue;
            }
            members += 1;
            let opt_in = tables
                .iter()
                .find(|t| t.header == "[lints]")
                .is_some_and(|t| t.lines.iter().any(|l| WORKSPACE_TRUE.is_match(l)))
                || LINTS_WORKSPACE_TRUE.is_match(&text);
            if !opt_in {
                out.push(Finding::error(
                    "C13",
                    40,
                    full,
                    1,
                    format!("{full} does not opt in to the workspace lints"),
                    "Add `[lints]` with `workspace = true`.",
                ));
            }
        }
        match ctx.read(&at("clippy.toml")).or_else(|| ctx.read(&at(".clippy.toml"))) {
            None => out.push(Finding::error(
                "C13",
                40,
                &at("clippy.toml"),
                1,
                "clippy.toml is missing",
                "Copy paddock/lint/clippy.toml and word the reasons for this app.",
            )),
            Some(clippy) => {
                let preset = match read_preset(ctx, "clippyPreset", paddock.as_deref(), "lint/clippy.toml") {
                    Ok(t) => t,
                    Err(e) => return broken("lint/clippy.toml", e),
                };
                for key in ["disallowed-methods", "disallowed-types"] {
                    let have = disallowed_paths(&clippy, key);
                    for p in disallowed_paths(&preset, key) {
                        if !have.contains(&p) && !clippy_not_yet.contains(&p) {
                            out.push(Finding::error(
                                "C13",
                                40,
                                &at("clippy.toml"),
                                1,
                                format!("{key} lacks {p}"),
                                "Add the entry from paddock/lint/clippy.toml (the reason may name this app's helper).",
                            ));
                        }
                    }
                }
            }
        }
        applied(
            out,
            1 + members,
            &format!("the lint preset compared with the workspace manifest and {members} member manifests"),
        )
        .unless_unread(&unread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lint_levels_and_disallowed_paths_are_read_as_the_javascript_host_read_them() {
        let lines = ["a = \"warn\"", "b = { level = \"deny\", priority = -1 }", "# c = \"x\"", "d = true"];
        assert_eq!(
            lint_levels(lines),
            [("a".to_string(), "warn".to_string()), ("b".to_string(), "deny".to_string())]
        );
        assert_eq!(
            disallowed_paths(
                "# c\ndisallowed-methods = [\n  { path = \"a::b\", reason = \"r\" },\n  { path = \"c::d\" },\n]\nother = 1\n",
                "disallowed-methods"
            ),
            ["a::b", "c::d"]
        );
        assert!(disallowed_paths("x = 1", "disallowed-methods").is_empty());
        let both = "disallowed-methods = [\n  { path = \"m::a\" },\n]\n# { path = \"x::y\" }\ndisallowed-types = [\n  { path = \"t::A\", reason = \"r\" },\n]\n";
        assert_eq!(disallowed_paths(both, "disallowed-types"), ["t::A"]);
    }

    #[test]
    fn the_ratchet_reads_the_entry_of_this_check_and_app_only() {
        let reg = "[[ratchet]]\nid = \"C13\"\napp = \"demo\"\nnot_yet = [\"xtask\", \"examples/x\"]\nclippy_not_yet = [\"a::b\"]\nowner = \"o\"\n";
        assert_eq!(ratchet_not_yet(reg, "demo"), ["xtask", "examples/x"]);
        assert!(ratchet_not_yet(reg, "other").is_empty());
        assert!(ratchet_not_yet(&reg.replace("id = \"C13\"", "id = \"C99\""), "demo").is_empty());
        assert!(ratchet_not_yet("", "demo").is_empty());
        assert_eq!(ratchet_clippy_not_yet(reg, "demo"), ["a::b"]);
    }
}
