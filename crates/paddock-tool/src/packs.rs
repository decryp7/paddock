//! Data packs named by `devkit.toml` `[packs]` (ADR 0022 G.4): the files an entry names, read through `paddock-packs` (size, TOML,
//! limits, unknown keys reported, one bad pack refused whole without touching the rest). Nothing in a pack is executed or followed.

use crate::config::Config;
use paddock_packs::{Limits, Origin, PackError, PackKind, Parsed, parse_pack};
use std::path::{Path, PathBuf};

/// Most pack files read for one kind (the rest are not read; the caller is told).
pub const MAX_FILES: usize = 256;

/// The `*.toml` files the entries of `kind` name, sorted. An entry is a file, a folder (its `*.toml`, not nested), or a path with
/// whole-component `*` (`members/*/smoke.toml`). An entry that matches nothing is not an error: the caller sees an empty list.
/// `truncated` is true when [`MAX_FILES`] cut the list.
pub fn files(config: &Config, kind: &str) -> (Vec<PathBuf>, bool) {
    let mut out = Vec::new();
    for entry in config.packs.get(kind).into_iter().flatten() {
        let parts: Vec<&str> = entry
            .split('/')
            .filter(|p| !p.is_empty() && *p != ".")
            .collect();
        if parts.contains(&"..") || Path::new(entry).is_absolute() {
            continue; // a pack never leaves the project
        }
        expand(&config.root, &parts, &mut out);
    }
    out.sort();
    out.dedup();
    let truncated = out.len() > MAX_FILES;
    out.truncate(MAX_FILES);
    (out, truncated)
}

fn expand(base: &Path, parts: &[&str], out: &mut Vec<PathBuf>) {
    match parts.split_first() {
        None => {
            if base.is_file() {
                out.push(base.to_path_buf());
            } else if base.is_dir()
                && let Ok(rd) = std::fs::read_dir(base)
            {
                out.extend(
                    rd.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "toml")),
                );
            }
        }
        Some((&"*", rest)) => {
            if let Ok(rd) = std::fs::read_dir(base) {
                for e in rd.flatten().filter(|e| e.path().is_dir()) {
                    expand(&e.path(), rest, out);
                }
            }
        }
        Some((first, rest)) => expand(&base.join(first), rest, out),
    }
}

/// One pack file's outcome.
pub type Loaded<K> = (PathBuf, Result<Parsed<<K as PackKind>::Pack>, PackError>);

/// Reads every file of `kind` as a pack of the project's own (`Origin::User`: the stricter rules). A file that cannot be read is
/// refused with its cause; the rest still load.
pub fn load<K: PackKind>(config: &Config, kind: &str, limits: &Limits) -> (Vec<Loaded<K>>, bool) {
    let (list, truncated) = files(config, kind);
    let loaded = list
        .into_iter()
        .map(|f| {
            let r = match std::fs::metadata(&f) {
                Ok(m) if m.len() > limits.max_file_bytes => Err(PackError::TooLarge {
                    len: m.len(),
                    max: limits.max_file_bytes,
                }),
                Ok(_) => std::fs::read(&f)
                    .map_err(|_| PackError::NotText)
                    .and_then(|b| parse_pack::<K>(&b, Origin::User, limits)),
                Err(_) => Err(PackError::NotText),
            };
            (f, r)
        })
        .collect();
    (loaded, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    struct Words;
    #[derive(Deserialize)]
    struct Raw {
        words: Vec<String>,
    }
    impl PackKind for Words {
        type Raw = Raw;
        type Pack = Vec<String>;
        const FORMAT: u32 = 1;
        fn convert(raw: Raw, _: Origin) -> Result<Vec<String>, PackError> {
            Ok(raw.words)
        }
    }

    fn project(entries: &str) -> (tempfile::TempDir, Config) {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("devkit.toml");
        let c = Config::parse(&file, &format!("[packs]\nwords = {entries}\n")).unwrap();
        (d, c)
    }

    fn write(d: &Path, rel: &str, text: &str) {
        let f = d.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }

    #[test]
    fn entries_name_files_folders_and_starred_components_and_never_leave_the_project() {
        let (d, c) = project(r#"["one.toml", "packs", "members/*/w.toml", "../outside", "/abs"]"#);
        write(d.path(), "one.toml", "x");
        write(d.path(), "packs/b.toml", "x");
        write(d.path(), "packs/skip.txt", "x");
        write(d.path(), "packs/deep/c.toml", "x");
        write(d.path(), "members/a/w.toml", "x");
        write(d.path(), "members/b/w.toml", "x");
        write(d.path(), "members/b/other.toml", "x");
        let (f, cut) = files(&c, "words");
        let rel: Vec<String> = f
            .iter()
            .map(|p| {
                p.strip_prefix(d.path())
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(
            rel,
            [
                "members/a/w.toml",
                "members/b/w.toml",
                "one.toml",
                "packs/b.toml"
            ]
        );
        assert!(!cut);
        assert!(files(&c, "other-kind").0.is_empty());
    }

    #[test]
    fn a_bad_pack_is_refused_alone_and_the_rest_load_with_unknown_keys_reported() {
        let (d, c) = project(r#"["packs"]"#);
        write(
            d.path(),
            "packs/good.toml",
            "format = 1\nwords = [\"a\"]\nextra = 1\n",
        );
        write(d.path(), "packs/bad.toml", "format = 1\nwords = 5\n");
        let (loaded, _) = load::<Words>(&c, "words", &Limits::default());
        assert_eq!(loaded.len(), 2);
        let bad = loaded
            .iter()
            .find(|(f, _)| f.ends_with("bad.toml"))
            .unwrap();
        assert!(bad.1.is_err());
        let good = loaded
            .iter()
            .find(|(f, _)| f.ends_with("good.toml"))
            .unwrap()
            .1
            .as_ref()
            .unwrap();
        assert_eq!(good.pack, ["a"]);
        assert!(
            good.warnings.iter().any(|w| w.contains("extra")),
            "{:?}",
            good.warnings
        );
    }

    #[test]
    fn more_than_the_most_files_is_cut_and_said() {
        let (d, c) = project(r#"["packs"]"#);
        for i in 0..=MAX_FILES {
            write(d.path(), &format!("packs/p{i:04}.toml"), "x");
        }
        let (f, cut) = files(&c, "words");
        assert_eq!((f.len(), cut), (MAX_FILES, true));
    }
}
