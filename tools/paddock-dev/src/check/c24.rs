//! C24: every documentation image was reviewed (rule 22), and the review still applies. Under `docs/screenshots` (or the folders named in
//! `screenshotDirs` of `paddock.conformance.json`) each image has an entry in `hashes.json` (written by `@decryp7/paddock-e2e`'s
//! `captureDocScreens`) equal to the file's SHA-256, and a row in `REVIEWED.md` (`| image | sha256 | reviewer | date |`) whose hash equals
//! the current one: a regenerated image that changed needs a new review. Images the runner cannot make are listed in `capturedOutside`
//! (`{ "path": "<folder/ or file>", "reason": "..." }`, a reason required): they need the `REVIEWED.md` row but no `hashes.json` entry.
//! Images under `docs/images` (diagrams) need only the `REVIEWED.md` row.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C24-reviewed-images.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c24-*.json` and `tests/it/check_c24.rs` holds this check to them. One difference by design:
//! a `hashes.json` that is not JSON says `cannot be read: <parser's words>`, and a parser's words are its host's own.

use super::finding::Finding;
use super::jsre::{rx, trim};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

static IMAGE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)\.(?:png|jpe?g|webp|gif|svg)$"));
static HASH: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)^[0-9a-f]{64}$"));
static ISO_DATE: LazyLock<Regex> = LazyLock::new(|| rx(r"^\d{4}-\d{2}-\d{2}$"));

/// One row of a `REVIEWED.md`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The image name as written.
    pub name: String,
    /// The reviewed SHA-256, lower case.
    pub hash: String,
    /// Who reviewed.
    pub reviewer: String,
    /// When (as written).
    pub date: String,
    /// The 1-based line.
    pub line: usize,
}

/// The rows of a `REVIEWED.md` in the order their images first appear; a later row for the same image replaces the earlier one in place
/// (a JavaScript `Map`); lines that are not four cells with a 64-digit hash are ignored.
pub fn parse_reviewed(text: Option<&str>) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for (i, raw) in text.unwrap_or("").split('\n').enumerate() {
        let t = trim(raw);
        if !t.starts_with('|') {
            continue;
        }
        let inner = t.strip_prefix('|').unwrap_or(t);
        let inner = inner.strip_suffix('|').unwrap_or(inner);
        let cells: Vec<String> = inner
            .split('|')
            .map(|c| {
                let c = trim(c);
                let c = c.strip_prefix('`').unwrap_or(c);
                c.strip_suffix('`').unwrap_or(c).to_string()
            })
            .collect();
        if cells.len() < 4 || !HASH.is_match(&cells[1]) {
            continue;
        }
        let row = Row {
            name: cells[0].clone(),
            hash: cells[1].to_lowercase(),
            reviewer: cells[2].clone(),
            date: cells[3].clone(),
            line: i + 1,
        };
        match rows.iter().position(|r| r.name == row.name) {
            Some(at) => rows[at] = row,
            None => rows.push(row),
        }
    }
    rows
}

/// JavaScript's `String(value).toLowerCase()` for the values a manifest can hold (only a string or a list of one can equal a hash).
fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_string(),
        Value::Array(a) => a
            .iter()
            .map(|x| if x.is_null() { String::new() } else { js_string(x) })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
        other => other.to_string(),
    }
}

/// `capturedOutside` entries with a path and a non-blank reason: `(path, ...)`.
fn outside(ctx: &Ctx) -> Vec<String> {
    ctx.config()
        .get("capturedOutside")
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| {
                    let path = e.get("path")?.as_str()?;
                    let reason = e.get("reason")?.as_str()?;
                    (!trim(reason).is_empty()).then(|| path.to_string())
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The folders checked: the screenshot folders (config `screenshotDirs`, default `docs/screenshots`) with a hash manifest, and `docs/images`.
fn roots(ctx: &Ctx) -> Vec<(String, bool)> {
    let dirs: Vec<String> = match ctx.config().get("screenshotDirs").as_array() {
        Some(a) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        None => vec!["docs/screenshots".to_string()],
    };
    let mut out: Vec<(String, bool)> = dirs.into_iter().map(|d| (d, true)).collect();
    out.push(("docs/images".to_string(), false));
    out
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// What a hash mismatch says about line endings (ER-27). A checkout writes LF everywhere (`.gitattributes`), so a file with CRLF came
/// from a checkout that did not apply it, not from an edit: the note names that and whether the review matches once they are LF.
fn crlf_note(bytes: &[u8], reviewed: &str, git_says: impl FnOnce() -> String) -> String {
    if !bytes.windows(2).any(|w| w == b"\r\n") {
        return String::new();
    }
    let git = git_says();
    let lf: Vec<u8> = bytes
        .iter()
        .enumerate()
        .filter(|&(i, &b)| !(b == b'\r' && bytes.get(i + 1) == Some(&b'\n')))
        .map(|(_, &b)| b)
        .collect();
    if sha256_hex(&lf) == reviewed {
        format!(
            "; the file has CRLF line endings and matches the review with LF: the checkout did not write LF (.gitattributes says LF){git}"
        )
    } else {
        format!("; the file has CRLF line endings{git}")
    }
}

/// What git says about the line endings of one image and the settings that decide them (ER-27: C24 on Windows, run 10230, had CRLF
/// images in a checkout whose .gitattributes says LF). Read once per run, for the first image that has CRLF, and only for that one
/// file: `git ls-files --eol` over a whole partial clone fetches every missing blob (measured: 15 minutes in kept-clone, run 10236).
fn git_line_endings(ctx: &Ctx, file: &str, said: &mut bool) -> String {
    if *said || ctx.is_in_memory() {
        return String::new();
    }
    *said = true;
    let ask = |args: &[&str]| {
        super::baseline::git(ctx.root(), args)
            .map(|s| s.trim().replace('\t', " "))
            .unwrap_or_else(|(m, _)| m)
    };
    let eol = ask(&["ls-files", "--eol", "--", file]);
    let config = ask(&["config", "--show-origin", "--get-regexp", r"^core\.(autocrlf|eol|safecrlf)$"]).replace('\n', "; ");
    format!(
        "; git says `{eol}`; settings: {}",
        if config.is_empty() { "none".into() } else { config }
    )
}

/// The check.
pub struct C24;

impl Check for C24 {
    fn id(&self) -> &'static str {
        "C24"
    }

    fn rule(&self) -> u32 {
        22
    }

    fn title(&self) -> &'static str {
        "Documentation images are reviewed, and the review matches the current image"
    }

    fn control(&self) -> Control {
        // sha256("a") is ca978112...; b.svg's review is of another content (stale), c.svg has no review.
        const REVIEWED: &str = "| image | sha256 | reviewer | date |\n| a.svg | ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb | Ada | 2026-01-01 |\n| b.svg | ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb | Ada | 2026-01-01 |\n";
        Control {
            files: vec![
                ("docs/images/a.svg", "a"),
                ("docs/images/b.svg", "b"),
                ("docs/images/c.svg", "c"),
                ("docs/images/note.md", "x"),
                ("docs/images/REVIEWED.md", REVIEWED),
            ],
            expect: vec![("docs/images/REVIEWED.md", 3), ("docs/images/c.svg", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let mut probes = 0;
        let mut unread: Vec<String> = Vec::new();
        let mut said_git = false;
        let captured = outside(ctx);
        for (dir, hashes) in roots(ctx) {
            let mut images: Vec<String> = ctx
                .files()
                .iter()
                .filter(|f| f.starts_with(&format!("{dir}/")) && IMAGE.is_match(f))
                .cloned()
                .collect();
            images.sort_by_key(|f| f.encode_utf16().collect::<Vec<u16>>());
            if images.is_empty() {
                continue;
            }
            probes += images.len();
            let rel = |f: &str| f[dir.len() + 1..].to_string();
            let is_outside = |f: &str| {
                captured
                    .iter()
                    .any(|p| if p.ends_with('/') { f.starts_with(p.as_str()) } else { f == p })
            };
            let manifest_file = format!("{dir}/hashes.json");
            let mut manifest = Map::new();
            if hashes {
                match ctx.read(&manifest_file) {
                    None if ctx.exists(&manifest_file) => unread.push(format!("{manifest_file} exists but could not be read")),
                    None => out.push(Finding::error(
                        "C24",
                        22,
                        &manifest_file,
                        1,
                        "missing: the screenshots have no recorded hashes",
                        "Regenerate with SCREENSHOTS=1 (captureDocScreens writes hashes.json).",
                    )),
                    Some(text) => match serde_json::from_str::<Value>(&text) {
                        Ok(Value::Object(m)) => manifest = m,
                        Ok(_) => out.push(Finding::error(
                            "C24",
                            22,
                            &manifest_file,
                            1,
                            "cannot be read: not an object",
                            "Regenerate with SCREENSHOTS=1.",
                        )),
                        Err(e) => out.push(Finding::error(
                            "C24",
                            22,
                            &manifest_file,
                            1,
                            format!("cannot be read: {e}"),
                            "Regenerate with SCREENSHOTS=1.",
                        )),
                    },
                }
            }
            let reviewed_file = format!("{dir}/REVIEWED.md");
            let reviewed_text = ctx.read(&reviewed_file);
            let reviewed = parse_reviewed(reviewed_text.as_deref().map(String::as_str));
            let has_reviewed = ctx.exists(&reviewed_file);
            if has_reviewed && reviewed_text.is_none() {
                unread.push(format!("{reviewed_file} exists but could not be read"));
            }
            let has_reviewed = has_reviewed && reviewed_text.is_some();
            if !ctx.exists(&reviewed_file) {
                out.push(Finding::error(
                    "C24",
                    22,
                    &reviewed_file,
                    1,
                    format!("missing: {} image(s) in {dir} have no review record", images.len()),
                    "Create REVIEWED.md with a row per image: | image | sha256 | reviewer | date |.",
                ));
            }
            for f in &images {
                let name = rel(f);
                let Some(bytes) = ctx.read_bytes(f) else {
                    unread.push(format!("{f} could not be read, so its hash is unknown"));
                    continue;
                };
                let actual = sha256_hex(&bytes);
                if hashes && ctx.exists(&manifest_file) && !is_outside(f) {
                    match manifest.get(&name) {
                        None => out.push(Finding::error(
                            "C24",
                            22,
                            f,
                            1,
                            "has no entry in hashes.json",
                            "Regenerate with SCREENSHOTS=1.",
                        )),
                        Some(v) if js_string(v).to_lowercase() != actual => out.push(Finding::error(
                            "C24",
                            22,
                            f,
                            1,
                            "differs from its hashes.json entry (edited or stale)",
                            "Regenerate with SCREENSHOTS=1 and have the new image reviewed.",
                        )),
                        Some(_) => {}
                    }
                }
                if !has_reviewed {
                    continue;
                }
                match reviewed.iter().find(|r| r.name == name) {
                    None => out.push(Finding::error(
                        "C24",
                        22,
                        f,
                        1,
                        format!("has no review in {reviewed_file}"),
                        "Have the image reviewed independently, then add | image | sha256 | reviewer | date |.",
                    )),
                    Some(row) if row.hash != actual => out.push(Finding::error(
                        "C24",
                        22,
                        &reviewed_file,
                        row.line,
                        format!(
                            "{name} changed since it was reviewed (reviewed {}, now {}){}",
                            &row.hash[..12],
                            &actual[..12],
                            crlf_note(&bytes, &row.hash, || git_line_endings(ctx, f, &mut said_git))
                        ),
                        "Review the new image and update its row.",
                    )),
                    Some(row) if row.reviewer.is_empty() || !ISO_DATE.is_match(&row.date) => out.push(Finding::error(
                        "C24",
                        22,
                        &reviewed_file,
                        row.line,
                        format!("{name}: the row needs a reviewer and an ISO date"),
                        "Fill in the reviewer and the date (YYYY-MM-DD).",
                    )),
                    Some(_) => {}
                }
            }
            if hashes {
                for name in manifest.keys() {
                    if !images.iter().any(|f| &rel(f) == name) {
                        out.push(Finding::error(
                            "C24",
                            22,
                            &manifest_file,
                            1,
                            format!("lists {name}, which does not exist"),
                            "Regenerate with SCREENSHOTS=1.",
                        ));
                    }
                }
            }
            for row in &reviewed {
                if !images.iter().any(|f| rel(f) == row.name) {
                    out.push(Finding::error(
                        "C24",
                        22,
                        &reviewed_file,
                        row.line,
                        format!("reviews {}, which does not exist", row.name),
                        "Remove the stale row.",
                    ));
                }
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} image(s) read"),
            },
        }
        // The JavaScript check threw (an image) or reported the file as missing or empty (a list): blind, never a verdict (ER-33).
        .unless_blind(&unread)
    }
}
