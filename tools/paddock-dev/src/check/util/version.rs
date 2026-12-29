//! Where an app's version is written, and how to read it from each place. The port of `util/version.mjs`.

use crate::check::Ctx;
use crate::check::jsre::{WS, rx};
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

/// A file with a version that is no JSON.
#[derive(Debug)]
pub struct Broken {
    /// The file.
    pub file: String,
    /// What the parser said.
    pub why: String,
}

/// The `version` of the JSON `text` of `file`, if it has one (`text` is `None` for a file that isn't there; an empty one is broken).
fn json_version(file: &str, text: Option<&str>) -> Result<Option<String>, Broken> {
    let Some(text) = text else { return Ok(None) };
    let json = serde_json::from_str::<Value>(text).map_err(|e| Broken {
        file: file.to_string(),
        why: format!("it is no JSON: {e}"),
    })?;
    let version = json.get("version").and_then(Value::as_str);
    Ok(version.filter(|v| is_semver(v)).map(str::to_string))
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
pub fn version_sources(ctx: &Ctx) -> Result<Vec<Source>, Broken> {
    let (tauri_dir, app_dir) = (ctx.config().str("tauriDir"), ctx.config().str("appDir"));
    let there = |p: &str| ctx.read(p).map(|t| t.to_string());
    let read = |p: &str| there(p).unwrap_or_default();
    let mut out = Vec::new();
    let mut add = |file: String, v: Option<String>| {
        if let Some(version) = v {
            out.push(Source { file, version });
        }
    };
    let conf = format!("{tauri_dir}/tauri.conf.json");
    let version = json_version(&conf, there(&conf).as_deref())?;
    add(conf, version);
    let pkg = format!("{app_dir}/package.json");
    let version = json_version(&pkg, there(&pkg).as_deref())?;
    add(pkg, version.filter(|p| p != "0.0.0"));
    let cargo = read(&format!("{tauri_dir}/Cargo.toml"));
    add(format!("{tauri_dir}/Cargo.toml"), toml_version(&cargo, "package"));
    if WORKSPACE_VERSION.is_match(&cargo) {
        add("Cargo.toml".into(), toml_version(&read("Cargo.toml"), "workspace.package"));
    }
    if let Some(c) = CHANGELOG_HEAD.captures(&read("CHANGELOG.md")).filter(|c| is_semver(&c[1])) {
        add("CHANGELOG.md".into(), Some(c[1].to_string()));
    }
    Ok(out)
}

/// The app version: `tauri.conf.json` first, then the other sources. `None` when none has one.
///
/// # Errors
/// One of them is broken. The next one doesn't answer for it: its version may be another one.
pub fn app_version(ctx: &Ctx) -> Result<Option<String>, Broken> {
    Ok(version_sources(ctx)?.into_iter().next().map(|s| s.version))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::config::Config;
    use crate::check::tree::Tree;

    #[test]
    fn no_file_answers_for_a_broken_one() {
        const TAURI: &str = "app/src-tauri/tauri.conf.json";
        const NPM: &str = "app/package.json";
        let (new, old) = ("{\"version\": \"1.2.3\"}", "{\"version\": \"1.2.2\"}");
        for (tauri, npm, want) in [
            (new, old, Ok("1.2.3")),
            ("{}", old, Ok("1.2.2")),
            ("{ nope", old, Err(TAURI)),
            ("", old, Err(TAURI)),
            (new, "{ nope", Err(NPM)),
        ] {
            let tree = Tree::in_memory(&[(TAURI, tauri), (NPM, npm)]);
            let config = Config::bare("t");
            let ctx = Ctx::new(&tree, tree.files(), None, &config, None, String::new());
            let got = app_version(&ctx).map_err(|b| b.file);
            assert_eq!(got.as_ref().map(|v| v.as_deref().unwrap_or("none")).map_err(String::as_str), want);
        }
    }
}
