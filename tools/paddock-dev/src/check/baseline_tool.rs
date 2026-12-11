//! `./dev check baseline <list>`: lists, shrinks or writes the baselines of the site checks (C71's three, C115's), the Rust twin of
//! `conformance/bin/paddock-timing-baseline.mjs` and `paddock-cleanup-baseline.mjs` (retired with their checks, decision 371).
//!
//! - no flag: prints every site (and for C115 the waived ones) and a count; changes nothing;
//! - `--shrink`: rewrites the baseline with only the entries a site still matches (a moved site's entry takes its new file and line);
//!   nothing is added; always allowed;
//! - `--write`: rewrites it from every site; refused when that would add an entry, unless `--init` (the first run, or a deliberate
//!   reset with the user's approval: a baseline only shrinks, and the check compares it with the merge base's).

use super::Ctx;
use super::baseline::reconcile;
use super::c71::{BASELINE_PATH, RACES_BASELINE_PATH, WAITS_BASELINE_PATH, race_sites, timing_sites, wait_sites};
use super::c115;
use super::config::Config;
use super::site_baseline::{Entry, Site, entries_of, exact_key, loose_key};
use super::tree::Tree;
use paddock_cli::{CliError, Report};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const C71_COMMENT: &str = "Known timing sites of ADR 0041 / C71, by file and hash of the normalised line (line is for reading only). May only shrink; migrate a site by waiting on the condition and delete its entry.";
const WAITS_COMMENT: &str = "Known fixed budgets of ADR 0071 / C71 (a Duration or timeout under 40 s given to a wait or a start setting), by file and hash of the normalised line (line is for reading only). May only shrink; migrate a site to the condition wait (ready or exit) and delete its entry.";
const RACES_COMMENT: &str = "Known state races of ER-21 / C71 (an assertion on a field the wait before it did not read; a copy of the current status after a timer wait), by file and hash of the normalised line. May only shrink; wait for the field itself and delete the entry.";
const C115_COMMENT: &str = "Known sites of C115 (a cleanup touches only its own items): `rm -r` on a bare variable in scripts that clean up their own folders, by file and hash of the normalised line (line is for reading only). May only shrink; scope the cleanup (an owned prefix, \"${VAR:?}\", mktemp) and delete its entry.";

/// The baselines this tool serves, by the name on its command line.
pub const LISTS: [&str; 4] = ["c71", "c71-waits", "c71-races", "c115"];

/// What the tool does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Print the sites.
    List,
    /// Remove stale entries.
    Shrink,
    /// Rewrite from every site.
    Write {
        /// A deliberate first run or reset.
        init: bool,
    },
}

fn entries_json(entries: &[Entry]) -> Vec<Value> {
    entries
        .iter()
        .map(|e| json!({"file": e.file, "line": e.line, "hash": e.hash}))
        .collect()
}

/// `value` as JavaScript's `JSON.stringify(value, null, 1)` writes it: one space per level (serde_json's pretty form uses two, and a
/// string never holds a raw newline, so the leading blanks of a line are indentation only).
fn pretty(value: &Value) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    let lines: Vec<String> = text
        .lines()
        .map(|l| {
            let indent = l.len() - l.trim_start_matches(' ').len();
            format!("{}{}", " ".repeat(indent / 2), l.trim_start_matches(' '))
        })
        .collect();
    format!("{}\n", lines.join("\n"))
}

/// `./dev check baseline <list> [--shrink | --write [--init]]`.
pub fn command(list: &str, mode: Mode, root: Option<PathBuf>) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root.as_deref())?;
    let tree = Tree::open(&root);
    let config = Config::load(&root, None).map_err(CliError::failure)?;
    let ctx = Ctx::new(&tree, tree.files(), None, &config, None, super::today_utc());
    let files = tree.files();
    let read = |f: &str| -> Option<Arc<String>> { tree.read(f) };
    let (path, comment, sites, shown): (&str, &str, Vec<Site>, Vec<String>) = match list {
        "c71" => (BASELINE_PATH, C71_COMMENT, timing_sites(&files, &read), vec![]),
        "c71-waits" => (WAITS_BASELINE_PATH, WAITS_COMMENT, wait_sites(&files, &read), vec![]),
        "c71-races" => (RACES_BASELINE_PATH, RACES_COMMENT, race_sites(&files, &read), vec![]),
        "c115" => {
            let (all, _) = c115::sites_of(&ctx);
            let mut shown = Vec::new();
            for s in &all.waived {
                shown.push(format!("{}:{}  (waived)", s.file, s.line));
            }
            for s in &all.no_reason {
                shown.push(format!("{}:{}  (waiver without a reason)", s.file, s.line));
            }
            (c115::BASELINE_PATH, C115_COMMENT, all.sites, shown)
        }
        other => {
            return Err(
                CliError::usage(format!("check baseline: unknown list `{other}`.")).with_hint(format!("Use one of {}.", LISTS.join(", ")))
            );
        }
    };
    let file = root.join(path);
    let old: Option<Vec<Entry>> = std::fs::read_to_string(&file).ok().and_then(|t| entries_of(&t));
    let now: Vec<Entry> = sites
        .iter()
        .map(|s| Entry {
            file: s.file.clone(),
            line: Some(s.line),
            hash: s.hash.clone(),
        })
        .collect();
    let against = |old: &[Entry]| reconcile(&now, old, &exact_key, Some(&loose_key), &|_, _| true);
    let write = |entries: Vec<Entry>, what: &str| -> Result<String, CliError> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| CliError::failure(format!("::error::check baseline: cannot create {}: {e}.", dir.display())))?;
        }
        let doc = json!({"_comment": comment, "sites": entries_json(&entries)});
        std::fs::write(&file, pretty(&doc))
            .map_err(|e| CliError::failure(format!("::error::check baseline: cannot write {path}: {e}.")))?;
        Ok(format!("wrote {} {what} to {path}", entries.len()))
    };
    match mode {
        Mode::List => {
            let mut lines: Vec<String> = sites.iter().map(|s| format!("{}:{}  {}", s.file, s.line, s.what)).collect();
            lines.extend(shown);
            let mut summary = std::collections::BTreeSet::new();
            for s in &sites {
                summary.insert(s.file.clone());
            }
            lines.push(format!("{} sites in {} files", sites.len(), summary.len()));
            Ok(Report::new(json!({"sites": sites.len()}), lines.join("\n")))
        }
        Mode::Shrink => {
            let Some(old) = old else {
                return Err(CliError::usage(format!("check baseline: no baseline to shrink at {path}.")));
            };
            let r = against(&old);
            let mut lines: Vec<String> = r
                .moved
                .iter()
                .map(|&(n, i)| {
                    format!(
                        "moved: {} -> {}  (same text; the entry's file is rewritten, not counted as growth)",
                        old[i].file, sites[n].file
                    )
                })
                .collect();
            let kept: Vec<Entry> = now
                .iter()
                .enumerate()
                .filter(|(n, _)| !r.fresh.contains(n))
                .map(|(_, e)| e.clone())
                .collect();
            let removed = old.len() - kept.len();
            let what = format!(
                "known sites ({removed} removed; {} sites are not in the baseline and were not added)",
                r.fresh.len()
            );
            lines.push(write(kept, &what)?);
            Ok(Report::new(json!({"removed": removed}), lines.join("\n")))
        }
        Mode::Write { init } => {
            if let Some(old) = &old
                && !init
                && !against(old).fresh.is_empty()
            {
                return Err(CliError::refused(
                    "::error::check baseline: refusing to grow the baseline: fix or waive the new sites (use --init only with the user's approval), or --shrink.",
                ));
            }
            let line = write(now, "sites")?;
            Ok(Report::new(json!({"written": true}), line))
        }
    }
}
