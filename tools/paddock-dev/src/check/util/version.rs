//! Where an app's version is written, and how to read it from each place. The port of `util/version.mjs`.

use crate::check::Ctx;
use crate::check::jsre::{WS, rx};
use crate::log_text::or_warn;
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

static SEMVER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$").unwrap_or_else(|e| panic!("{e}")));
static TOML_VERSION: LazyLock<Regex> = LazyLock::new(|| rx(r#"(?mR)^version\s*=\s*"([^"]+)""#));
static TABLE_START: LazyLock<Regex> = LazyLock::new(|| rx(r"(?mR)^\["));
static WORKSPACE_VERSION: LazyLock<Regex> = LazyLock::new(|| rx(r"(?mR)^version\.workspace\s*=\s*true"));
static CHANGELOG_HEAD: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"(?mR)^##\s+\[?v?(\d+\.\d+\.\d+[^\]{WS}]*)\]?")));

/// Whether `v` is a semantic version.
pub fn is_semver(v: &str) -> bool {
    SEMVER.is_match(v)
}

/// The `version` of the JSON `text` of `file`; none after a warning when it is no JSON, and none without one for a file that isn't there.
fn json_version(file: &str, text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let read = serde_json::from_str::<Value>(text);
    let v = or_warn(read, &format!("the version in {file} is not known, it is no JSON"))?;
    let v = v.get("version")?.as_str()?;
    is_semver(v).then(|| v.to_string())
}

/// The first `version = "x"` of the TOML table `[header]`.
fn toml_version(text: &str, header: &str) -> Option<String> {
    let tag = format!("[{header}]");
    let at = text.find(&tag)?;
    let rest = &text[at + tag.len()..];
    let rest = TABLE_START.find(rest).map_or(rest, |m| &rest[..m.start()]);
    let v = TOML_VERSION.captures(rest)?[1].to_string();
    is_semver(&v).then_some(v)
}

/// One place the version is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The file.
    pub file: String,
    /// The version.
    pub version: String,
}

/// Every place the version is written. A placeholder `0.0.0` in `package.json` is not a version. A `tauri.conf.json` `version` that
/// is a path, or Cargo's `version.workspace = true`, defer to their source.
pub fn version_sources(ctx: &Ctx) -> Vec<Source> {
    let (tauri_dir, app_dir) = (ctx.config().str("tauriDir"), ctx.config().str("appDir"));
    let read = |p: &str| ctx.read(p).map(|t| t.to_string()).unwrap_or_default();
    let mut out = Vec::new();
    let mut add = |file: String, v: Option<String>| {
        if let Some(version) = v {
            out.push(Source { file, version });
        }
    };
    let conf = format!("{tauri_dir}/tauri.conf.json");
    let version = json_version(&conf, &read(&conf));
    add(conf, version);
    let pkg = format!("{app_dir}/package.json");
    let version = json_version(&pkg, &read(&pkg));
    add(pkg, version.filter(|p| p != "0.0.0"));
    let cargo = read(&format!("{tauri_dir}/Cargo.toml"));
    add(format!("{tauri_dir}/Cargo.toml"), toml_version(&cargo, "package"));
    if WORKSPACE_VERSION.is_match(&cargo) {
        add("Cargo.toml".into(), toml_version(&read("Cargo.toml"), "workspace.package"));
    }
    if let Some(c) = CHANGELOG_HEAD.captures(&read("CHANGELOG.md")).filter(|c| is_semver(&c[1])) {
        add("CHANGELOG.md".into(), Some(c[1].to_string()));
    }
    out
}

/// The app version: `tauri.conf.json` first, then the other sources. `None` when none is readable.
pub fn app_version(ctx: &Ctx) -> Option<String> {
    version_sources(ctx).into_iter().next().map(|s| s.version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::config::Config;
    use crate::check::tree::Tree;

    /// The next file with a version counts then, so the one that was passed over is said.
    #[test]
    fn a_version_file_that_is_no_json_is_named() {
        for (text, version, named) in [("{\"version\": \"1.2.3\"}", Some("1.2.3"), false), ("{ nope", None, true)] {
            let tree = Tree::in_memory(&[("app/src-tauri/tauri.conf.json", text)]);
            let config = Config::bare("t");
            let ctx = Ctx::new(&tree, tree.files(), None, &config, None, String::new());
            let (found, said) = crate::log_text::heard(|| app_version(&ctx));
            assert_eq!(found.as_deref(), version);
            assert_eq!(said.contains("tauri.conf.json is not known"), named, "{said}");
        }
    }
}
