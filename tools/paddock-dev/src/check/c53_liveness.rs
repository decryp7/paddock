//! C53, liveness half: asking whether a RAW pid is alive has the same reuse problem as ending it (ADR 0033, rule 53), in tests as
//! much as in product code. The JavaScript `pidLiveness` and `livenessFindings` of `C53-pid-kills.mjs` were retired with pair P3; finding
//! for finding (the oracle tests compare them). Ask a `paddock_proc::ProcessId` instead. Existing sites sit in
//! `conformance/baselines/C53.json` (file and hash of the normalised line; it may only shrink); a new justified one carries
//! `// conformance: pid-liveness — <reason>` on the line or the line above.

use super::baseline::{self, Growth, reconcile};
use super::finding::Finding;
use super::growth_approval::{self, Reverts, Standing};
use super::inline_waiver::{CommentView, InlineWaiver, Kind};
use super::jsre::{LineIndex, is_js_space, rx};
use super::mask::mask_rust;
use super::{Ctx, undone};
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::LazyLock;

/// The baseline of the known sites.
pub const LIVENESS_BASELINE: &str = "conformance/baselines/C53.json";
const NAMES: [&str; 3] = ["is_alive", "may_be_alive", "presence"];
const IMPLEMENTATION: [&str; 1] = ["crates/paddock-proc/src/sys.rs"];

static VENDORED: LazyLock<Regex> = LazyLock::new(|| rx(r"^apps/[^/]+/vendor/"));
static PREFILTER: LazyLock<Regex> = LazyLock::new(|| rx(r"is_alive|may_be_alive|presence|kill|OpenProcess|Pid::from")); // conformance: pid-kill — a pattern that finds these words in source text; nothing here ends a process
static USE: LazyLock<Regex> = LazyLock::new(|| rx(r"\buse\s+paddock_proc::(?:\{([^}]*)\}|(\*|\w+(?:\s+as\s+\w+)?))"));
static QUALIFIED: LazyLock<Regex> = LazyLock::new(|| rx(r"\bpaddock_proc::(is_alive|may_be_alive|presence)\s*\("));
static CRATE: LazyLock<Regex> = LazyLock::new(|| rx(r"\bcrate::(is_alive|may_be_alive|presence)\s*\("));
// conformance: pid-kill — a pattern that finds `kill(pid, 0)` in source text; this file ends no process
static KILL0: LazyLock<Regex> = LazyLock::new(|| rx(r"\bkill\s*\([^;\n]*?,\s*(?:0|None)\s*\)"));
static OPEN: LazyLock<Regex> = LazyLock::new(|| rx(r"\bOpenProcess\s*\("));
static PID_FROM: LazyLock<Regex> = LazyLock::new(|| rx(r"\bPid::from(?:_u32|_usize)?\s*\("));
static OWN_PID: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?:std::)?process::id\(\)"));
static AS: LazyLock<Regex> = LazyLock::new(|| rx(r"\s+as\s+"));

/// One raw-pid liveness check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Liveness {
    /// The 1-based line.
    pub line: usize,
    /// What it does, in a sentence.
    pub what: String,
    /// The waiver: `Some(true)` with a reason, `Some(false)` without one, `None`.
    pub waived: InlineWaiver,
    /// The text of the line.
    pub text: String,
}

struct Hit {
    /// Byte offset in the masked text.
    byte: usize,
    what: String,
}

/// The last `n` characters of `s`.
fn tail(s: &str, n: usize) -> &str {
    let start = s.char_indices().rev().nth(n.saturating_sub(1)).map_or(0, |(i, _)| i);
    &s[start..]
}

/// Whether `before` ends in `fn` and white space (a definition, not a call).
fn after_fn(before: &str) -> bool {
    let t = before.trim_end_matches(is_js_space);
    t.len() < before.len() && t.ends_with("fn") && !t[..t.len() - 2].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
}

/// The raw-pid liveness checks in one Rust source; `file` decides what counts (see the JavaScript).
pub fn pid_liveness(text: &str, file: &str) -> Vec<Liveness> {
    if IMPLEMENTATION.contains(&file) {
        return Vec::new();
    }
    // `mask_units` of the text, without the round trip through UTF-16 and back (`text` is valid UTF-8).
    let masked = mask_rust(text);
    let view = CommentView::of(text, Kind::Rust);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut hits: Vec<Hit> = Vec::new();
    for m in QUALIFIED.captures_iter(&masked) {
        let w = m.get(0).map_or(0, |w| w.start());
        hits.push(Hit {
            byte: w,
            what: format!("asks `paddock_proc::{}` about a raw pid", &m[1]),
        });
    }
    let in_proc = file.starts_with("crates/paddock-proc/");
    if in_proc {
        for m in CRATE.captures_iter(&masked) {
            let w = m.get(0).map_or(0, |w| w.start());
            hits.push(Hit {
                byte: w,
                what: format!("asks `{}` about a raw pid", &m[1]),
            });
        }
    }
    // Names this file imports from paddock_proc: `use paddock_proc::{a, b as c}`, `use paddock_proc::a as c`, `use paddock_proc::*`.
    let mut imported: Vec<String> = Vec::new();
    let mut add_import = |n: String| {
        if !imported.contains(&n) {
            imported.push(n);
        }
    };
    for m in USE.captures_iter(&masked) {
        let list = m.get(1).or_else(|| m.get(2)).map_or("", |g| g.as_str());
        for item in list.split(',').map(|n| n.trim_matches(is_js_space)) {
            if item == "*" {
                NAMES.iter().for_each(|n| add_import((*n).to_string()));
            } else {
                let mut parts = AS.splitn(item, 2);
                let name = parts.next().unwrap_or("");
                let alias = parts.next();
                if NAMES.contains(&name) {
                    add_import(alias.unwrap_or(name).to_string());
                }
            }
        }
    }
    let mut names: Vec<String> = NAMES.iter().map(|n| (*n).to_string()).collect();
    for n in &imported {
        if !names.contains(n) {
            names.push(n.clone());
        }
    }
    let bare = rx(&format!(
        r"({})\s*\(",
        names.iter().map(|n| regex::escape(n)).collect::<Vec<_>>().join("|")
    ));
    for m in bare.captures_iter(&masked) {
        let w = m.get(0).map_or(0, |w| w.start());
        let name = &m[1];
        let before = &masked[..w];
        if before.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ':') {
            continue;
        }
        if (in_proc || imported.iter().any(|i| i == name)) && !after_fn(tail(before, 12)) {
            hits.push(Hit {
                byte: w,
                what: format!("asks `{name}` about a raw pid"),
            });
        }
    }
    // Only `kill(pid, 0)` and nix's `kill(pid, None)` are liveness; a real signal is the kill check's.
    for m in KILL0.find_iter(&masked) {
        let two = tail(&masked[..m.start()], 2);
        let method = two.ends_with('.') || (two.chars().count() == 2 && two.starts_with('.') && two.ends_with(is_js_space));
        if !method {
            hits.push(Hit {
                byte: m.start(),
                what: "checks a raw pid with `kill(pid, 0)`".into(),
            });
        }
    }
    for m in OPEN.find_iter(&masked) {
        hits.push(Hit {
            byte: m.start(),
            what: "opens a process by its raw pid with `OpenProcess`".into(),
        });
    }
    for m in PID_FROM.find_iter(&masked) {
        if !OWN_PID.is_match(&masked[m.end()..]) {
            hits.push(Hit {
                byte: m.start(),
                what: "looks a raw pid up in sysinfo".into(),
            });
        }
    }
    // Byte order in the masked text is the JavaScript's order; each line comes from one pass over the newlines, not a walk of the
    // prefix per hit (quadratic).
    hits.sort_by_key(|h| h.byte);
    let lines_of = LineIndex::new(&masked);
    hits.into_iter()
        .map(|h| {
            let line = lines_of.line(h.byte);
            let own = lines.get(line - 1).copied().unwrap_or("");
            let waived = view.waiver(line, "pid-liveness");
            Liveness {
                line,
                what: h.what,
                waived,
                text: own.to_string(),
            }
        })
        .collect()
}

/// `lineHash`: the first 16 hex digits of the SHA-256 of the line with white space collapsed and trimmed.
pub fn line_hash(text: &str) -> String {
    let normal = text.split(is_js_space).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
    let digest = Sha256::digest(normal.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

struct Site {
    file: String,
    line: usize,
    what: String,
    hash: String,
}

#[derive(Clone)]
struct Entry {
    file: String,
    line: Option<usize>,
    hash: String,
}

/// The baseline's entries, or `None` when the text is not JSON with a `sites` list (the run then fails closed).
fn entries_of(raw: &str) -> Option<Vec<Entry>> {
    // conformance: dropped-error — `None` is a finding of its own for this list, and `growth` says it of an older one
    let v = serde_json::from_str::<Value>(raw).ok()?;
    let list = v.get("sites")?.as_array()?;
    Some(
        list.iter()
            .map(|e| Entry {
                file: e.get("file").and_then(Value::as_str).unwrap_or("").to_string(),
                line: e.get("line").and_then(Value::as_u64).map(|n| n as usize),
                hash: e.get("hash").and_then(Value::as_str).unwrap_or("").to_string(),
            })
            .collect(),
    )
}

/// The key of a site or an entry: its file and the hash of its line; the loose key is the hash alone.
fn exact_key(e: &Entry) -> String {
    format!("{}\u{0}{}", e.file, e.hash)
}

/// An entry as an undo is judged; it gives no reason.
fn row_of(e: Entry) -> undone::Row {
    undone::Row {
        key: exact_key(&e),
        file: e.file,
        words: String::new(),
        count: 1,
    }
}

fn loose_key(e: &Entry) -> String {
    e.hash.clone()
}

/// The entries the baseline at the merge base lacks, or the reason it cannot be measured (`baselineGrowth`).
fn growth(root: &Path, base_ref: &str, current: &[Entry]) -> Growth<Entry> {
    baseline::growth(
        root,
        base_ref,
        LIVENESS_BASELINE,
        current,
        &entries_of,
        &exact_key,
        Some(&loose_key),
    )
}

/// What the liveness half found and what it could not measure.
pub struct LivenessRun {
    /// The findings.
    pub findings: Vec<Finding>,
    /// The baseline was read as an input of this run (it is among the scoped files, or the run is whole): one more probe.
    pub baseline_probe: bool,
    /// A scoped run that has the baseline in scope cannot tell which of its entries are stale: not measured, never silence (ER-33).
    pub stale_unmeasured: bool,
}

/// The liveness findings of the whole tree (appended after the kill findings, as the JavaScript does).
pub fn liveness_findings(ctx: &Ctx) -> LivenessRun {
    let fix = "Ask a `paddock_proc::ProcessId` (pid plus start time): `id.presence()` (or `id.has_ended()` to wait for an end, `id.may_be_alive()` before deleting or taking over). A justified case carries `// conformance: pid-liveness — <reason>`.";
    let mut out = Vec::new();
    let mut sites: Vec<Site> = Vec::new();
    for f in ctx.files().iter() {
        if !f.ends_with(".rs") || VENDORED.is_match(f) {
            continue;
        }
        let Some(text) = ctx.read(f) else { continue };
        if text.is_empty() || !PREFILTER.is_match(&text) {
            continue;
        }
        for k in pid_liveness(&text, f) {
            match k.waived {
                InlineWaiver::Reason(reason) => out.push(
                    Finding::error(
                        "C53",
                        53,
                        f,
                        k.line,
                        format!("{}: the pid may belong to another process by now", k.what),
                        fix,
                    )
                    .inline_waived(reason),
                ),
                InlineWaiver::NoReason => out.push(Finding::error(
                    "C53",
                    53,
                    f,
                    k.line,
                    "the pid-liveness waiver gives no reason",
                    "Write `// conformance: pid-liveness — <why this pid cannot have been handed on>`.",
                )),
                InlineWaiver::No => sites.push(Site {
                    file: f.clone(),
                    line: k.line,
                    what: k.what,
                    hash: line_hash(&k.text),
                }),
            }
        }
    }
    let whole_run = ctx.files().len() == ctx.tree_files().len();
    let baseline_in_scope = ctx.files().iter().any(|f| f == LIVENESS_BASELINE);
    let raw = ctx.read(LIVENESS_BASELINE).filter(|r| !r.is_empty());
    let invalid = raw.as_ref().is_some_and(|r| entries_of(r).is_none());
    if invalid {
        out.push(Finding::error(
            "C53",
            53,
            LIVENESS_BASELINE,
            1,
            format!("{LIVENESS_BASELINE} is not JSON with a `sites` list: the liveness baseline cannot be read"),
            "Restore the file from git (`git checkout origin/main -- conformance/baselines/C53.json`); never rewrite it by hand to add entries.",
        ));
        return LivenessRun {
            findings: out,
            baseline_probe: baseline_in_scope,
            stale_unmeasured: false,
        };
    }
    let entries = raw.map(|r| entries_of(&r).unwrap_or_default()).unwrap_or_default();
    let now: Vec<Entry> = sites
        .iter()
        .map(|s| Entry {
            file: s.file.clone(),
            line: Some(s.line),
            hash: s.hash.clone(),
        })
        .collect();
    // A moved site passes without a baseline edit only when its entry's file is gone from the tree (as the JavaScript `sourceGone`).
    let matched = reconcile(&now, &entries, &exact_key, Some(&loose_key), &|_, i| !ctx.exists(&entries[i].file));
    for &(n, i) in &matched.moved {
        let s = &sites[n];
        out.push(Finding::warn(
            "C53",
            53,
            &s.file,
            s.line,
            format!(
                "{LIVENESS_BASELINE} lists this site under {}, which is gone: the code moved from {} to {}",
                entries[i].file, entries[i].file, s.file
            ),
            "Run the baseline tool with --shrink to rewrite the entry's file.",
        ));
    }
    for &n in &matched.fresh {
        let s = &sites[n];
        out.push(Finding::error(
            "C53",
            53,
            &s.file,
            s.line,
            format!("{}: the pid may belong to another process by now", s.what),
            fix,
        ));
    }
    for (i, e) in entries.iter().enumerate() {
        if whole_run && matched.stale.contains(&i) {
            out.push(Finding::warn(
                "C53",
                53,
                &e.file,
                e.line.unwrap_or(1),
                format!(
                    "{LIVENESS_BASELINE} lists a liveness site that is gone (hash {}); the baseline may only shrink",
                    e.hash
                ),
                "Remove the entry.",
            ));
        }
    }
    // The growth check needs only git, so it runs in every whole run and whenever the baseline itself is in scope.
    if (whole_run || baseline_in_scope) && !entries.is_empty() && !ctx.is_in_memory() {
        match growth(ctx.root(), &ctx.base_ref(), &entries) {
            Growth::Unmeasured(why) => out.push(baseline::unmeasured_finding(
                ctx.must_see_its_target(),
                "C53",
                53,
                LIVENESS_BASELINE,
                "the baseline",
                &why,
            )),
            Growth::Added { base, added, moved, fresh } => {
                let rows = |text: &str| entries_of(text).map(|all| all.into_iter().map(row_of).collect());
                let list = undone::List {
                    file: LIVENESS_BASELINE,
                    rows: &rows,
                };
                for m in &moved {
                    let (hash, from, to) = (&m.from.hash, &m.from.file, &entries[m.current].file);
                    out.push(Finding::warn(
                        "C53",
                        53,
                        LIVENESS_BASELINE,
                        1,
                        format!("moved: the baseline entry for hash {hash} went from {from} to {to} (not growth)"),
                        "Nothing to do: the entry was rewritten to the file the code moved to.",
                    ));
                }
                if added == 0 {
                    out.extend(growth_approval::stale_finding(ctx, "C53", 53));
                } else if let Standing::Stands { detail, ask, severity } =
                    growth_approval::standing(ctx, "C53", &fresh, &Reverts::Count(&list))
                {
                    out.push(growth_approval::at_severity(
                        Finding::error(
                            "C53",
                            53,
                            LIVENESS_BASELINE,
                            1,
                            format!(
                                "the baseline grew: {added} entr{} not in the baseline at the merge base {}; it may only shrink{detail}",
                                if added == 1 { "y is" } else { "ies are" },
                                &base[..base.len().min(9)]
                            ),
                            format!("Remove the entries and fix the sites through a ProcessId. Growing the baseline needs the user's approval. {ask}"),
                        )
                        .as_base_growth(),
                        severity,
                    ));
                }
            }
        }
    }
    LivenessRun {
        findings: out,
        baseline_probe: baseline_in_scope && !entries.is_empty(),
        stale_unmeasured: baseline_in_scope && !whole_run && !entries.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, exact_key, loose_key};
    use crate::check::baseline::{Reconciled, reconcile as generic};

    /// Each text is counted once, not once per hit (by the bytes walked, not by time, ER-12; the C122 lesson of 2026-11-18).
    #[test]
    fn a_file_with_many_hits_is_counted_once_not_once_per_hit() {
        let text: String = (0..2000).map(|i| format!("    let a{i} = paddock_proc::is_alive(p);\n")).collect();
        crate::check::jsre::WALKED.with(|w| w.set(0));
        assert_eq!(super::pid_liveness(&text, "crates/a/tests/it/x.rs").len(), 2000);
        let walked = crate::check::jsre::WALKED.with(|w| w.get());
        assert!(
            walked <= 4 * text.len(),
            "walked {walked} bytes of a {}-byte file: counted once per hit, not once per file",
            text.len()
        );
    }

    fn e(file: &str, hash: &str) -> Entry {
        Entry {
            file: file.into(),
            line: None,
            hash: hash.into(),
        }
    }

    fn reconcile(cur: &[(&str, &str)], base: &[(&str, &str)], can: impl Fn(usize, usize) -> bool) -> Reconciled {
        let cur: Vec<Entry> = cur.iter().map(|(f, h)| e(f, h)).collect();
        let base: Vec<Entry> = base.iter().map(|(f, h)| e(f, h)).collect();
        generic(&cur, &base, &exact_key, Some(&loose_key), &can)
    }

    #[test]
    fn a_moved_site_is_neither_fresh_nor_stale() {
        let r = reconcile(&[("b.rs", "h1")], &[("a.rs", "h1")], |_, _| true);
        assert!(r.fresh.is_empty() && r.stale.is_empty());
    }

    #[test]
    fn a_refused_pairing_leaves_the_site_fresh() {
        let r = reconcile(&[("b.rs", "h1")], &[("a.rs", "h1")], |_, _| false);
        assert_eq!((r.fresh, r.stale), (vec![0], vec![0]));
    }

    #[test]
    fn a_move_beside_a_new_site_leaves_the_new_one_fresh() {
        let r = reconcile(&[("b.rs", "h1"), ("b.rs", "h2")], &[("a.rs", "h1")], |_, _| true);
        assert_eq!(r.fresh, [1]);
    }

    #[test]
    fn identical_lines_in_two_files_are_counted_per_hash() {
        let base = [("a.rs", "h"), ("b.rs", "h")];
        // one removed, one added elsewhere: a move
        assert!(reconcile(&[("a.rs", "h"), ("c.rs", "h")], &base, |_, _| true).fresh.is_empty());
        // a third copy is a real addition
        assert_eq!(
            reconcile(&[("a.rs", "h"), ("b.rs", "h"), ("c.rs", "h")], &base, |_, _| true).fresh,
            [2]
        );
        // a gone copy is stale, in baseline order
        assert_eq!(reconcile(&[("a.rs", "h")], &base, |_, _| true).stale, [1]);
    }
}
