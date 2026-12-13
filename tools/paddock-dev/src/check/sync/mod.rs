//! `./dev conformance sync`: shows (or with `--write` repairs) the shared doc blocks (C23) and, outside the monorepo's apps, the
//! repository baseline files of an app. One pure planner per concern, shared by C23 and the repair so they cannot disagree. The port
//! of `conformance/src/sync/` (`main.mjs`, `plan.mjs`, `fill.mjs`, `paddock-root.mjs`; [`blocks`] and [`baseline`]).

pub mod baseline;
pub mod blocks;

use super::config::Config;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The display name of an app: `appName` of `paddock.conformance.json`, else the id with a capital.
pub fn app_name_of(config: &Config) -> String {
    let given = config.str("appName");
    if !given.is_empty() {
        return given.to_string();
    }
    let app = config.app();
    let mut chars = app.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// Fills the placeholders `{{AppName}}` and `{{app}}`; an unknown `{{x}}` is left alone so it shows up in a diff.
pub fn fill(text: &str, config: &Config) -> String {
    text.replace("{{AppName}}", &app_name_of(config)).replace("{{app}}", config.app())
}

/// `text` without its trailing newlines (JavaScript's `.replace(/\n+$/, '')`).
pub fn strip_trailing_newlines(text: &str) -> &str {
    text.trim_end_matches('\n')
}

/// Text with LF line endings, trailing blanks per line removed and one final newline: what is compared.
pub fn normalise(text: &str) -> String {
    let lf = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = lf.split('\n').map(|l| l.trim_end_matches([' ', '\t'])).collect();
    format!("{}\n", strip_trailing_newlines(&lines.join("\n")))
}

/// The Paddock checkout of a run (`paddock` of the config) when it holds `templates/repo/manifest.json`; none otherwise.
pub fn paddock_root(config: &Config) -> Option<PathBuf> {
    let p = config.str("paddock");
    (!p.is_empty() && Path::new(p).join("templates/repo/manifest.json").is_file()).then(|| PathBuf::from(p))
}

fn read_or_none(root: &Path, rel: &str) -> Result<Option<String>, String> {
    match std::fs::read(root.join(rel)) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{rel}: {e}")),
    }
}

/// One baseline file of the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileItem {
    /// The path in the app.
    pub path: String,
    /// `ok`, `missing` or `differs`.
    pub state: &'static str,
    /// What differs.
    pub detail: String,
    /// The text `--write` writes.
    pub desired: String,
}

/// One block of the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockItem {
    /// The file in the app.
    pub path: String,
    /// The block's name.
    pub block: String,
    /// How the file stands against it.
    pub state: blocks::State,
    /// The whole file text with this block (and the ones before it in this file) in place.
    pub desired: String,
}

/// The baseline items of every manifest entry `baselineSkip` of the config does not name.
pub fn plan_baseline(root: &Path, paddock: &Path, config: &Config) -> Result<Vec<FileItem>, String> {
    let skip = config.strings("baselineSkip");
    let mut out = Vec::new();
    for e in baseline::load_manifest(paddock)? {
        if skip.contains(&e.path) {
            continue;
        }
        let path = baseline::target_path(&e.path, config);
        let current = read_or_none(root, &path)?;
        let r = baseline::inspect_file(&e, current.as_deref(), config)?;
        out.push(FileItem {
            path,
            state: r.state,
            detail: r.detail,
            desired: r.desired,
        });
    }
    Ok(out)
}

/// The files and blocks wanted in this app: `docBlocks` of the config (`{ file: [names] }`) over the registry's defaults.
pub fn block_targets(registry: &blocks::Registry, config: &Config) -> Vec<(String, Vec<String>)> {
    let given = config.get("docBlocks");
    if given.is_null() {
        registry.default_targets.clone()
    } else {
        blocks::targets_of(given)
    }
}

/// The block items; an optional file that does not exist is skipped, `AGENTS.md` is required. An unknown block name is an error.
pub fn plan_blocks(root: &Path, paddock: &Path, config: &Config) -> Result<Vec<BlockItem>, String> {
    plan_blocks_with(&|rel| read_or_none(root, rel), paddock, config)
}

/// [`plan_blocks`] with the app's files read by `read` (`None`: the file does not exist): C23 reads them through its run's tree.
pub fn plan_blocks_with(
    read: &dyn Fn(&str) -> Result<Option<String>, String>,
    paddock: &Path,
    config: &Config,
) -> Result<Vec<BlockItem>, String> {
    let registry = blocks::load(paddock)?;
    let mut out = Vec::new();
    for (file, names) in block_targets(&registry, config) {
        let text = read(&file)?;
        if text.is_none() && registry.optional_targets.contains(&file) {
            continue;
        }
        let mut current = text.unwrap_or_default();
        for name in names {
            let Some(block) = registry.blocks.iter().find(|b| b.name == name) else {
                let known: Vec<&str> = registry.blocks.iter().map(|b| b.name.as_str()).collect();
                return Err(format!(
                    "paddock.conformance.json docBlocks: unknown block \"{name}\" (known: {})",
                    known.join(", ")
                ));
            };
            let (state, desired) = blocks::inspect(&current, block, config);
            out.push(BlockItem {
                path: file.clone(),
                block: name,
                state,
                desired: desired.clone(),
            });
            current = desired;
        }
    }
    Ok(out)
}

/// Writes the final text of every file with a differing item (the blocks of one file are chained: the last text holds them all).
/// Returns the paths written.
pub fn write_plan(root: &Path, baseline: &[FileItem], blocks: &[BlockItem]) -> Result<Vec<String>, String> {
    let mut finals: Vec<(String, String)> = Vec::new();
    let mut set = |path: &str, text: &str| match finals.iter_mut().find(|(p, _)| p == path) {
        Some(slot) => slot.1 = text.to_string(),
        None => finals.push((path.to_string(), text.to_string())),
    };
    for i in baseline.iter().filter(|i| i.state != "ok") {
        set(&i.path, &i.desired);
    }
    for i in blocks {
        set(&i.path, &i.desired);
    }
    let mut written = Vec::new();
    for (path, text) in finals {
        if read_or_none(root, &path)?.as_deref() == Some(text.as_str()) {
            continue;
        }
        let target = root.join(&path);
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&target, &text).map_err(|e| format!("{path}: {e}"))?;
        written.push(path);
    }
    Ok(written)
}

/// Whether `root` is an app folder of the Paddock monorepo (`<monorepo>/apps/<app>`): such an app has no per-repository baseline.
pub fn in_monorepo_app(root: &Path) -> bool {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let Some(apps) = root.parent() else { return false };
    let Some(mono) = apps.parent() else { return false };
    apps.file_name().is_some_and(|n| n == "apps") && mono.join(".gitea").exists() && mono.join("tools/paddock-dev").exists()
}

/// Whether `root` is the monorepo's own root (`apps/`, `.gitea/` and `tools/paddock-dev/` in it).
pub fn is_monorepo_root(root: &Path) -> bool {
    root.join("apps").exists() && root.join(".gitea").exists() && root.join("tools/paddock-dev").exists()
}

/// What `sync` was asked.
pub struct Request<'a> {
    /// `--root` (else the current folder), absolute.
    pub root: &'a Path,
    /// `--root` was given.
    pub root_given: bool,
    /// `--app`.
    pub app: Option<&'a str>,
    /// The Paddock checkout: `--paddock`, else the closest folder from the current one up that holds `templates/repo/manifest.json`.
    pub paddock: Option<&'a Path>,
    /// `--write`.
    pub write: bool,
    /// `--blocks-only`.
    pub blocks_only: bool,
}

/// Runs the sync; returns the exit status: 0 in sync or repaired, 1 differences without `--write`, 2 usage or an unreadable input.
pub fn main(r: &Request, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match run(r, out, err) {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(err, "paddock-conformance: {e}");
            2
        }
    }
}

fn run(r: &Request, out: &mut dyn Write, err: &mut dyn Write) -> Result<i32, String> {
    // In the monorepo `sync --write` from the root writes the per-repository template baseline (renovate.json, lefthook.yml, deny.toml,
    // licences, ...) over the repository's own root files: it is for an app's folder (`--root apps/<app>`), never for the root.
    if r.write && is_monorepo_root(r.root) {
        return Err("sync --write would overwrite the monorepo's own root files with the per-repository baseline. Fix: run it for an app's folder, --root apps/<app>, (it rewrites only the shared blocks there), or edit the AGENTS.md blocks by hand (docs/blocks).".into());
    }
    if r.app.is_none() && !r.root_given {
        return Err("sync needs --app <name>".into());
    }
    let config = Config::load(r.root, r.app)?;
    let paddock = r.paddock.filter(|p| p.join("templates/repo/manifest.json").is_file());
    let Some(paddock) = paddock else {
        let _ = writeln!(
            err,
            "paddock-conformance sync: no Paddock checkout with templates/repo; pass --paddock <dir>"
        );
        return Ok(2);
    };
    // Only the shared blocks are synced in a monorepo app or with --blocks-only: the baseline would rewrite files the app owns.
    let baseline = if r.blocks_only || in_monorepo_app(r.root) {
        Vec::new()
    } else {
        plan_baseline(r.root, paddock, &config)?
    };
    let blocks = plan_blocks(r.root, paddock, &config)?;
    let differing: Vec<String> = baseline
        .iter()
        .filter(|i| i.state != "ok")
        .map(|i| format!("{}: {}", i.path, i.detail))
        .chain(
            blocks
                .iter()
                .filter(|i| i.state != blocks::State::Ok)
                .map(|i| format!("{}: block {} is {}", i.path, i.block, i.state.name())),
        )
        .collect();
    for d in &differing {
        let _ = writeln!(out, "{}  {d}", if r.write { "fixing" } else { "differs" });
    }
    if differing.is_empty() {
        let _ = writeln!(out, "in sync with Paddock");
        return Ok(0);
    }
    if !r.write {
        let _ = writeln!(err, "{} difference(s); run with --write to repair them", differing.len());
        return Ok(1);
    }
    let written = write_plan(r.root, &baseline, &blocks)?;
    let _ = writeln!(out, "wrote {} file(s): {}", written.len(), written.join(", "));
    Ok(0)
}
