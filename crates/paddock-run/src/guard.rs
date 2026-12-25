//! The home guard (ER-14): a command whose build folder would land inside the home folder is refused (exit 78,
//! nothing run). The folder comes from `CARGO_TARGET_DIR`, `--target-dir <d>`, `--target-dir=<d>` and
//! `--config build.target-dir=<d>`. Relative paths resolve against the current folder; symlinks of existing folders are followed.

use paddock_env::{There, there};
use std::path::{Path, PathBuf};

/// The build folders named by the environment value and the arguments.
pub fn build_dirs(
    cargo_target_dir: Option<&str>,
    cargo_build_target_dir: Option<&str>,
    args: &[String],
) -> Vec<String> {
    let mut dirs = Vec::new();
    for v in [cargo_target_dir, cargo_build_target_dir]
        .into_iter()
        .flatten()
        .filter(|v| !v.is_empty())
    {
        dirs.push(v.to_string());
    }
    let mut prev = "";
    for a in args {
        if let Some(v) = a.strip_prefix("--target-dir=") {
            dirs.push(v.to_string());
        } else if let Some(v) = a.strip_prefix("build.target-dir=") {
            if prev == "--config" {
                dirs.push(v.to_string());
            }
        } else if prev == "--target-dir" {
            dirs.push(a.clone());
        }
        prev = a;
    }
    dirs
}

/// The first build folder inside `home`, if any.
///
/// # Errors
/// Where a build folder lies can't be told, and why.
pub fn violation(
    dirs: &[String],
    home: Option<&Path>,
    cwd: &Path,
) -> Result<Option<String>, String> {
    let Some(home) = home else { return Ok(None) };
    for v in dirs {
        let v = v.strip_prefix(['"', '\'']).unwrap_or(v);
        let v = v.strip_suffix(['"', '\'']).unwrap_or(v);
        match paddock_env::home_guard::inside_home(v, home, cwd) {
            Ok(true) => return Ok(Some(v.to_string())),
            Ok(false) => {}
            Err(why) => {
                return Err(format!(
                    "whether the build folder {v} is inside your home folder is not known: {why}"
                ));
            }
        }
    }
    Ok(None)
}

/// The `build.target-dir` values of `.cargo/config.toml` (or `.cargo/config`) files in `cwd` and its parents and in `cargo_home`,
/// as cargo reads them; a relative value is relative to the folder that holds `.cargo`. A minimal reader, not a TOML parser:
/// it understands `[build]` with `target-dir = "x"` and a top-level `build.target-dir = "x"`.
///
/// # Errors
/// A file is there and can't be read: it may name a build folder.
pub fn config_target_dirs(cwd: &Path, cargo_home: Option<&Path>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut dirs: Vec<PathBuf> = cwd.ancestors().map(|a| a.join(".cargo")).collect();
    if let Some(h) = cargo_home {
        dirs.push(h.to_path_buf());
    }
    for d in dirs {
        let base = d.parent().unwrap_or(&d).to_path_buf();
        for name in ["config.toml", "config"] {
            let file = d.join(name);
            let text = match there(std::fs::read_to_string(&file)) {
                There::Yes(text) => text,
                There::No => continue,
                // `.cargo` is itself a file.
                There::NotKnown(why) if why.kind() == std::io::ErrorKind::NotADirectory => continue,
                There::NotKnown(why) => {
                    return Err(format!(
                        "whether a cargo configuration names a build folder is not known, {} can't be read: {why}",
                        file.display()
                    ));
                }
            };
            if let Some(v) = target_dir_in(&text) {
                let p = Path::new(&v);
                out.push(if p.is_absolute() || v.starts_with('~') {
                    v
                } else {
                    base.join(p).to_string_lossy().into_owned()
                });
            }
        }
    }
    Ok(out)
}

/// The value of `build.target-dir` in one config file's text.
pub fn target_dir_in(text: &str) -> Option<String> {
    let mut in_build = false;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(sec) = line.strip_prefix('[') {
            in_build = sec.trim_end_matches(']').trim() == "build";
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        if (in_build && k == "target-dir") || k == "build.target-dir" {
            let v = v.trim();
            let v = v.strip_prefix(['"', '\'']).unwrap_or(v);
            return Some(v.strip_suffix(['"', '\'']).unwrap_or(v).to_string());
        }
    }
    None
}
