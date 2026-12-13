//! The project config `devkit.toml` (ADR 0022 G.4): the contract it expects, the project's plugins and the data packs it names.
//! It is optional; found by walking up from a folder to the git top.

use crate::error::ToolError;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The file name looked for.
pub const FILE_NAME: &str = "devkit.toml";
/// The largest config read, in bytes (a larger file is refused unread: bounded input).
pub const MAX_BYTES: u64 = 256 * 1024;
/// The most plugins and the most pack entries one config may name.
pub const MAX_ENTRIES: usize = 512;

/// How a plugin is run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    /// Its standard output is one JSON object with `DEVKIT_JSON=1` (the default).
    #[default]
    Report,
    /// It runs a child for the caller: the child's exit code and output pass through.
    Wrapper,
}

/// One configured plugin: a file in the repository (`path`) or an installed binary (`bin`, found on `PATH`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSpec {
    /// A path relative to the config file.
    pub path: Option<String>,
    /// A binary name on `PATH`.
    pub bin: Option<String>,
    /// The version range the project expects of an installed binary (informational: the tool never installs).
    pub version: Option<String>,
    /// The contract the plugin declares (`1.0`); required.
    pub contract: String,
    /// `report` or `wrapper`.
    #[serde(default)]
    pub class: Class,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    contract: Option<String>,
    #[serde(default)]
    commands: BTreeMap<String, CommandSpec>,
    #[serde(default)]
    packs: BTreeMap<String, Vec<String>>,
}

/// A parsed `devkit.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The file.
    pub file: PathBuf,
    /// The folder it is in: every path in it is relative to this.
    pub root: PathBuf,
    /// The contract the project declares for itself, when it does.
    pub contract: Option<String>,
    /// The project's plugins by command name.
    pub commands: BTreeMap<String, CommandSpec>,
    /// The pack entries per kind: files, folders of `*.toml`, or paths with whole-component `*`.
    pub packs: BTreeMap<String, Vec<String>>,
}

impl Config {
    /// Parses config `text` read from `file`. Unknown keys, a plugin with both or neither of `path` and `bin`, an unusable
    /// command name, a contract text that is not a version, and too many entries are errors that name the cause.
    pub fn parse(file: &Path, text: &str) -> Result<Config, ToolError> {
        let bad = |w: String| ToolError::Config(format!("{}: {w}", file.display()));
        let raw: Raw = toml::from_str(text).map_err(|e| bad(e.message().to_string()))?;
        if raw.commands.len() > MAX_ENTRIES
            || raw.packs.values().map(Vec::len).sum::<usize>() > MAX_ENTRIES
        {
            return Err(bad(format!("more than {MAX_ENTRIES} entries")));
        }
        if let Some(c) = &raw.contract {
            crate::contract::Contract::parse(c)?;
        }
        for (name, spec) in &raw.commands {
            if !valid_name(name) {
                return Err(bad(format!(
                    "command name {name:?} is not [a-z0-9-] up to 64 characters"
                )));
            }
            if spec.path.is_some() == spec.bin.is_some() {
                return Err(bad(format!(
                    "command {name}: give exactly one of `path` and `bin`"
                )));
            }
            crate::contract::Contract::parse(&spec.contract)?;
        }
        Ok(Config {
            file: file.to_path_buf(),
            root: file.parent().unwrap_or(Path::new(".")).to_path_buf(),
            contract: raw.contract,
            commands: raw.commands,
            packs: raw.packs,
        })
    }

    /// Reads and parses `file` (refusing one over [`MAX_BYTES`]).
    pub fn read(file: &Path) -> Result<Config, ToolError> {
        let bad = |w: String| ToolError::Config(format!("{}: {w}", file.display()));
        let len = std::fs::metadata(file)
            .map_err(|e| bad(e.to_string()))?
            .len();
        if len > MAX_BYTES {
            return Err(bad(format!("{len} bytes is more than {MAX_BYTES}")));
        }
        let text = std::fs::read_to_string(file).map_err(|e| bad(e.to_string()))?;
        Config::parse(file, &text)
    }

    /// Walks up from `start` to the first folder with a `devkit.toml`, stopping after a folder that holds `.git` (the repository top).
    /// `Ok(None)` when there is none: every built-in then works with flags alone.
    pub fn find(start: &Path) -> Result<Option<Config>, ToolError> {
        for dir in start.ancestors() {
            let file = dir.join(FILE_NAME);
            if file.is_file() {
                return Config::read(&file).map(Some);
            }
            if dir.join(".git").exists() {
                break;
            }
        }
        Ok(None)
    }

    /// The program a plugin runs: its `path` joined to the config's folder, or its `bin` name for a `PATH` lookup.
    pub fn program(&self, spec: &CommandSpec) -> PathBuf {
        match (&spec.path, &spec.bin) {
            (Some(p), _) => self.root.join(p),
            (_, Some(b)) => PathBuf::from(b),
            _ => PathBuf::new(),
        }
    }
}

fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
contract = "1.0"
[commands]
release-steps = { path = "tools/bin/devkit-release-steps", contract = "1.0" }
drawio-fmt = { bin = "drawio-fmt", version = ">=0.3, <0.4", contract = "1.0", class = "wrapper" }
[packs]
rules = ["conformance/packs"]
"#;

    fn parse(t: &str) -> Result<Config, ToolError> {
        Config::parse(Path::new("/p/devkit.toml"), t)
    }

    #[test]
    fn the_documented_config_parses_and_paths_are_relative_to_the_file() {
        let c = parse(GOOD).unwrap();
        assert_eq!(c.commands.len(), 2);
        assert_eq!(c.commands["drawio-fmt"].class, Class::Wrapper);
        assert_eq!(c.commands["release-steps"].class, Class::Report);
        assert_eq!(
            c.program(&c.commands["release-steps"]),
            Path::new("/p/tools/bin/devkit-release-steps")
        );
        assert_eq!(
            c.program(&c.commands["drawio-fmt"]),
            Path::new("drawio-fmt")
        );
        assert_eq!(c.packs["rules"], ["conformance/packs"]);
    }

    #[test]
    fn a_bad_config_is_an_error_that_names_the_file_and_the_cause() {
        for (t, needle) in [
            ("surprise = 1", "unknown field"),
            (
                "[commands]\nx = { path = \"a\", bin = \"b\", contract = \"1.0\" }",
                "exactly one",
            ),
            ("[commands]\nx = { contract = \"1.0\" }", "exactly one"),
            (
                "[commands]\nBad = { bin = \"b\", contract = \"1.0\" }",
                "command name",
            ),
            (
                "[commands]\nx = { bin = \"b\", contract = \"one\" }",
                "not a contract version",
            ),
            ("contract = \"1\"", "not a contract version"),
            ("[commands]\nx = { bin = \"b\" }", "contract"),
            ("= broken", "TOML"),
        ] {
            let e = parse(t).unwrap_err().to_string();
            assert!(
                e.contains("devkit.toml") || e.contains("contract version"),
                "{t}: {e}"
            );
            assert!(
                e.to_lowercase().contains(&needle.to_lowercase()) || needle == "TOML",
                "{t}: {e}"
            );
        }
    }

    #[test]
    fn too_many_entries_are_refused() {
        let mut t = String::from("[commands]\n");
        for i in 0..=MAX_ENTRIES {
            t.push_str(&format!("c{i} = {{ bin = \"b\", contract = \"1.0\" }}\n"));
        }
        assert!(parse(&t).unwrap_err().to_string().contains("more than"));
    }

    #[test]
    fn find_walks_up_to_the_git_top_and_stops_there() {
        let d = tempfile::tempdir().unwrap();
        let top = d.path().join("repo");
        let deep = top.join("a/b");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir_all(top.join(".git")).unwrap();
        std::fs::write(d.path().join(FILE_NAME), GOOD).unwrap(); // above the repository: never read
        assert_eq!(Config::find(&deep).unwrap(), None);
        std::fs::write(top.join(FILE_NAME), GOOD).unwrap();
        let c = Config::find(&deep).unwrap().unwrap();
        assert_eq!(c.root, top);
    }

    #[test]
    fn an_oversized_config_is_refused_unread() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(FILE_NAME);
        std::fs::write(&f, vec![b'#'; (MAX_BYTES + 1) as usize]).unwrap();
        assert!(
            Config::read(&f)
                .unwrap_err()
                .to_string()
                .contains("more than")
        );
        assert!(Config::read(&d.path().join("missing.toml")).is_err());
    }
}
