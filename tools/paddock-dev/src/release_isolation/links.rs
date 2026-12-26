//! The link scan: no symlink or junction inside a `job` or `run` folder leads outside the job.
//!
//! A job folder can be fresh and still read a kept one through a link (`registry/src`, `node_modules` and `target/release`
//! pointed at a kept folder all pass an identity check of the folder itself). The walk reads each folder **without following
//! links** (`DirEntry::file_type` does not follow them) and resolves every link it meets; its target must lie inside the job
//! folder (an npm workspace link into the clone does) or inside the folder being walked. `<clone>/node_modules` is stricter:
//! absent, a real folder, or the ledger's `node-modules` folder.

use super::ledger::{Kind, Mode};
use super::verify::{Ctx, PathOps, Probe};
use paddock_env::{There, there};
use std::path::{Path, PathBuf};

const LIST_LIMIT: usize = 20;

/// A symlink or a junction. `FileType::is_symlink` already covers junctions on Windows: std's Windows implementation reports it
/// for every reparse point whose tag has the name-surrogate bit (`0x20000000`), which `IO_REPARSE_TAG_MOUNT_POINT`
/// (`0xA0000003`) has (`library/std/src/sys/fs/windows.rs`, `FileType::new`).
fn is_link(t: std::fs::FileType) -> bool {
    t.is_symlink()
}

/// What a walk found.
struct Walk {
    bad: Vec<String>,
    /// What could not be read, and why: whether a link is there is not known.
    unread: Vec<String>,
    links_ok: usize,
}

fn walk(paths: &PathOps, dir: &Path, allowed: &[PathBuf], out: &mut Walk) {
    for e in super::crates::entries(dir, &mut out.unread) {
        let p = e.path();
        let kind = match e.file_type() {
            Ok(kind) => kind,
            Err(why) => {
                out.unread.push(format!("{} ({why})", p.display()));
                continue;
            }
        };
        if is_link(kind) {
            match paths.real(&p) {
                Ok(target) if allowed.iter().any(|a| paths.starts_with(&target, a)) => out.links_ok += 1,
                Ok(target) => out.bad.push(format!("{} -> {}", p.display(), target.display())),
                Err(_) => out.bad.push(format!("{} -> (a target that cannot be resolved)", p.display())),
            }
        } else if kind.is_dir() {
            walk(paths, &p, allowed, out);
        }
    }
}

pub(crate) fn links_probe(ctx: &mut Ctx) {
    let paths = ctx.opts.paths;
    let root = paths.real(&ctx.ledger.job_root).unwrap_or_else(|_| ctx.ledger.job_root.clone());
    let mut out = Walk {
        bad: Vec::new(),
        unread: Vec::new(),
        links_ok: 0,
    };
    let mut roots: Vec<PathBuf> = Vec::new();
    for e in &ctx.ledger.entries {
        if !matches!(Mode::parse(&e.mode), Some(Mode::Job | Mode::Run)) {
            continue;
        }
        // A folder that is gone has no link; the identity probe says that it is gone.
        match there(paths.real(Path::new(&e.path)).and_then(|p| Ok((p.metadata()?.is_dir(), p)))) {
            There::Yes((true, p)) => roots.push(p),
            There::Yes(_) | There::No => {}
            There::NotKnown(why) => out.unread.push(format!("{} ({why})", e.path)),
        }
    }
    roots.sort();
    roots.dedup();
    // A folder inside another one that is walked is seen by that walk.
    let mut top: Vec<PathBuf> = Vec::new();
    for r in roots {
        if !top.iter().any(|t| paths.starts_with(&r, t)) {
            top.push(r);
        }
    }
    for dir in &top {
        walk(&paths, dir, &[root.clone(), dir.clone()], &mut out);
    }
    if !out.bad.is_empty() {
        let shown: Vec<String> = out.bad.iter().take(LIST_LIMIT).cloned().collect();
        let more = out.bad.len().saturating_sub(LIST_LIMIT);
        ctx.add(
            Probe::Links,
            format!(
                "{} link(s) inside the job's folders lead outside the job: {}{}.",
                out.bad.len(),
                shown.join(", "),
                if more > 0 { format!(" and {more} more") } else { String::new() }
            ),
            "Release mode builds from folders this run made: remove the step that links a kept folder (registry, node_modules, target, caches).",
        );
    }
    if !out.unread.is_empty() {
        let shown: Vec<String> = out.unread.iter().take(LIST_LIMIT).cloned().collect();
        ctx.add(
            Probe::Links,
            format!(
                "check broken: {} place(s) inside the job's folders could not be read, so a link there is not known: {}.",
                out.unread.len(),
                shown.join(", ")
            ),
            "Give the job's user the right to read them.",
        );
    }
    // `<clone>/node_modules`: absent, a real folder, or the ledger's node-modules folder.
    if let Some(clone) = ctx.folder(Kind::Workspace) {
        let nm = clone.join("node_modules");
        if std::fs::symlink_metadata(&nm).is_ok_and(|m| m.file_type().is_symlink()) {
            let ledger_nm = ctx.folder(Kind::NodeModules);
            let ok = paths
                .real(&nm)
                .ok()
                .is_some_and(|t| ledger_nm.as_ref().is_some_and(|l| paths.same(&t, l)));
            if !ok {
                ctx.add(
                    Probe::Links,
                    format!("{} is a link, but not to the node-modules folder `setup` made.", nm.display()),
                    "`npm ci` must write the job's own node_modules (PADDOCK_RELEASE_NODE_MODULES) or a real folder in the clone.",
                );
            }
        }
    }
}
