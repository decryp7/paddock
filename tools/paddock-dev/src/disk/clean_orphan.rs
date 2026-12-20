//! `disk clean --only orphan-test-temp`: the test temp folders of worktrees that are gone ([`crate::kept_folders::orphan_tmp`], decision of
//! 2026-12-20). A command of its own: it does nothing else of a clean (no lock release, no gen-check cap, no other folder, no temp
//! sweep). A dry run lists what may go (path, size, worktree, why) and what stays with the reason, and with `--write-list` writes the
//! paths for review. `--apply` needs `--list <file>`, the paths the user has seen: it removes only those, each judged again with facts
//! read again, under the clean's one lock; a path that is not there any more is said, not counted as removed.

use super::clean::CleanArgs;
use super::config::{Settings, gib};
use crate::kept_folders::orphan_tmp::{self, Fresh, Removal};
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::path::{Path, PathBuf};

/// What the text says about the rule's limits.
const LIMITS: &str = "Limits: a repository inside counts as a test's when it is marked as a fixture or every commit is by a test identity; \
a process that starts using a folder after the last read is not seen (the facts are read again before each delete); folders used in the last \
48 hours stay; only repositories and worktrees the owner records and this checkout name are read.";

/// The paths of a reviewed list: one per line, blank lines and `#` comments ignored; every path must be absolute.
pub fn read_list(file: &Path) -> Result<Vec<PathBuf>, CliError> {
    let text = std::fs::read_to_string(file).map_err(|e| {
        CliError::refused(format!("the list {} cannot be read ({e})", file.display()))
            .with_hint("Give `--list` the file of reviewed paths.")
    })?;
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let p = PathBuf::from(line);
        if !p.is_absolute() {
            return Err(CliError::refused(format!("the list names {line}, which is not an absolute path")));
        }
        out.push(p);
    }
    Ok(out)
}

/// The git common dirs of the repositories the owner records name, and the one of the current checkout.
fn commons(s: &Settings) -> Vec<PathBuf> {
    let mut v: Vec<String> = super::scan::discover(s)
        .into_iter()
        .filter_map(|f| f.record)
        .filter(|r| r.kind == super::record::Kind::Worktree && !r.repo.is_empty())
        .map(|r| r.repo)
        .collect();
    if let Ok(cwd) = std::env::current_dir()
        && let Ok(repo) = crate::worktree::git::Repo::discover(&cwd)
    {
        v.push(repo.common_dir.display().to_string());
    }
    v.sort();
    v.dedup();
    v.into_iter().map(PathBuf::from).collect()
}

/// Runs the command.
pub fn run(s: &Settings, a: &CleanArgs, index: &Path, note: &mut dyn FnMut(&str)) -> Result<Report, CliError> {
    let reviewed = a.list.as_deref().map(read_list).transpose()?;
    if a.apply && reviewed.is_none() {
        return Err(
            CliError::refused("`--only orphan-test-temp --apply` removes only the paths of a list the user has seen.")
                .with_hint("Run it with `--dry-run --write-list <file>`, review the file, then `--apply --list <file>`."),
        );
    }
    let _lock = if a.apply {
        match super::self_clean::take_lock(&super::self_clean::lock_dir_of(index)) {
            Ok(l) => Some(l),
            Err(e) => {
                return Err(CliError::refused(format!(
                    "another clean holds the lock, or it cannot be taken ({e:?})"
                )));
            }
        }
    } else {
        None
    };
    let commons = commons(s);
    let mut text = String::new();
    let (mut gone, mut kept, mut already, mut total) = (Vec::new(), Vec::new(), Vec::new(), 0u64);
    let mut paths: Vec<String> = Vec::new();
    note(&format!(
        "disk clean --only orphan-test-temp: {}",
        if a.apply {
            "APPLY the reviewed list"
        } else {
            "dry run, nothing is removed"
        }
    ));
    if a.apply {
        let list = reviewed.unwrap_or_default();
        let mut facts = Fresh::live(commons);
        for path in list {
            let p = path.display().to_string();
            let Some(root) = s
                .roots
                .iter()
                .find(|r| orphan_tmp::container(r) == path.parent().unwrap_or(Path::new("")))
            else {
                let why = "it is not directly under the tt folder of a configured root";
                note(&format!("disk clean: kept {p} ({why})"));
                text.push_str(&format!("keep {p} ({why})\n"));
                kept.push(json!({"path": p, "reason": why}));
                continue;
            };
            let bytes = crate::disk::measure::folder_size(&path, s.folder_timeout).bytes;
            match orphan_tmp::remove(root, &path, &mut facts) {
                Ok(Removal::Removed(o)) => {
                    note(&format!(
                        "disk clean: removed {p} ({}, test temp folder of {})",
                        gib(bytes),
                        o.worktree
                    ));
                    text.push_str(&format!("removed {p} ({}, test temp folder of {})\n", gib(bytes), o.worktree));
                    gone.push(json!({"path": p, "bytes": bytes, "worktree": o.worktree}));
                    total += bytes;
                }
                Ok(Removal::AlreadyGone) => {
                    note(&format!("disk clean: {p} was not there"));
                    text.push_str(&format!("not there {p} (nothing removed)\n"));
                    already.push(json!({"path": p}));
                }
                Err(why) => {
                    note(&format!("disk clean: kept {p} ({why})"));
                    text.push_str(&format!("keep {p} ({why})\n"));
                    kept.push(json!({"path": p, "reason": why}));
                }
            }
        }
    } else {
        let facts = orphan_tmp::Facts::live(&commons);
        for root in &s.roots {
            let found = orphan_tmp::scan(root, &facts);
            for (o, bytes) in found.orphans {
                let p = o.path.display().to_string();
                let on_list = reviewed.as_ref().is_none_or(|l| l.contains(&o.path));
                let mark = if on_list {
                    "would remove"
                } else {
                    "would remove, NOT on the reviewed list"
                };
                text.push_str(&format!(
                    "{mark} {p} ({}, test temp folder of {}: {})\n",
                    gib(bytes),
                    o.worktree,
                    o.why
                ));
                gone.push(json!({"path": p, "bytes": bytes, "worktree": o.worktree, "why": o.why, "on_list": on_list}));
                paths.push(p);
                total += bytes;
            }
            for (p, why) in found.kept {
                text.push_str(&format!("keep {} ({why})\n", p.display()));
                kept.push(json!({"path": p.display().to_string(), "reason": why}));
            }
        }
        if let Some(l) = &reviewed {
            for p in l.iter().filter(|p| !paths.contains(&p.display().to_string())) {
                text.push_str(&format!("on the reviewed list but would not go now: {}\n", p.display()));
            }
        }
        if let Some(file) = &a.write_list {
            let body = format!(
                "# {} folders from `disk clean --only orphan-test-temp --dry-run`; review, then --apply --list this file\n{}\n",
                paths.len(),
                paths.join("\n")
            );
            std::fs::write(file, body).map_err(|e| CliError::failure(format!("the list {} cannot be written: {e}", file.display())))?;
            text.push_str(&format!("Wrote {} paths to {}\n", paths.len(), file.display()));
        }
    }
    text.push_str(&format!(
        "Test temp folders of worktrees that are gone: {} {} folder(s), {}; kept {}\n{LIMITS}\n",
        if a.apply { "removed" } else { "would remove" },
        gone.len(),
        gib(total),
        kept.len()
    ));
    Ok(Report::new(
        json!({"only": "orphan-test-temp", "apply": a.apply, "removed": gone, "kept": kept, "not_there": already, "bytes": total}),
        text,
    ))
}
