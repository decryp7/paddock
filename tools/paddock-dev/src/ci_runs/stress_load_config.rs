//! What `ci stress-load` reads from a workspace's nextest config (decision 851): the `ci` profile's `default-filter`, which the stress run
//! applies and the load (the `default` profile) must apply too, and the test groups, which only exclude tests inside one nextest process.
//!
//! A test group (`[[profile.<p>.overrides]]` with `test-group`) keeps its members from running at the same time, but only inside one
//! `cargo nextest run`. The load is a second one, so a test of a group that the selection also reaches would run beside its own group:
//! the load leaves such a group out ([`load_filter`]).

use std::path::{Path, PathBuf};

/// The profiles whose overrides name a test group for a run of this command: the load's own (`default`) and the stress run's (`ci`).
const PROFILES: [&str; 2] = ["default", "ci"];

/// A test group's filterset, as one override names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// The group's name.
    pub name: String,
    /// The filterset of the override that puts tests in it.
    pub filter: String,
}

/// What the command reads of the config.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    /// `profile.ci.default-filter`: tests the `ci` profile never runs (the parked queue and pr tests of the dev tool).
    pub default_filter: Option<String>,
    /// The overrides of [`PROFILES`] that name a test group.
    pub groups: Vec<Group>,
}

/// The config file a run in `dir` with `flags` uses: the `--config-file` the flags carry (a path from `dir`), else nextest's own place.
pub fn path_of(dir: &Path, flags: &[String]) -> PathBuf {
    let named = flags.iter().position(|f| f == "--config-file").and_then(|i| flags.get(i + 1));
    match named {
        Some(p) => dir.join(p),
        None => dir.join(".config").join("nextest.toml"),
    }
}

/// Reads the config. A workspace without one has nothing to apply; a file that cannot be read or parsed is an error (fail closed, ER-33).
pub fn read(path: &Path) -> Result<Config, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) => return Err(format!("{} cannot be read: {e}", path.display())),
    };
    parse(&text).map_err(|e| format!("{} cannot be read: {e}", path.display()))
}

/// Reads the text of a nextest config.
pub fn parse(text: &str) -> Result<Config, String> {
    let doc: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    let profile = |name: &str| doc.get("profile").and_then(|p| p.get(name));
    let default_filter = profile("ci")
        .and_then(|p| p.get("default-filter"))
        .and_then(toml::Value::as_str)
        .map(str::to_string);
    let mut groups: Vec<Group> = Vec::new();
    for name in PROFILES {
        let overrides = profile(name).and_then(|p| p.get("overrides")).and_then(toml::Value::as_array);
        for o in overrides.into_iter().flatten() {
            let (Some(g), Some(f)) = (
                o.get("test-group").and_then(toml::Value::as_str),
                o.get("filter").and_then(toml::Value::as_str),
            ) else {
                continue;
            };
            let group = Group {
                name: g.to_string(),
                filter: f.to_string(),
            };
            if !groups.contains(&group) {
                groups.push(group);
            }
        }
    }
    Ok(Config { default_filter, groups })
}

/// The filterset of the load: what the `ci` profile would run (its default filter) of everything but the selection and but every group
/// in `left_out`.
pub fn load_filter(selection: &str, default_filter: Option<&str>, left_out: &[&Group]) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(d) = default_filter {
        parts.push(format!("({d})"));
    }
    parts.push(format!("not ({selection})"));
    parts.extend(left_out.iter().map(|g| format!("not ({})", g.filter)));
    parts.join(" & ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFG: &str = r#"
[[profile.default.overrides]]
filter = "test(/^a::/)"
test-group = "one"
[profile.ci]
default-filter = "not (test(/^queue::/))"
[[profile.ci.overrides]]
filter = "test(/^b::/)"
test-group = "two"
[[profile.ci.overrides]]
filter = "test(x)"
success-output = "final"
"#;

    #[test]
    fn the_default_filter_of_ci_and_the_groups_of_both_profiles_are_read() {
        let c = parse(CFG).unwrap();
        assert_eq!(c.default_filter.as_deref(), Some("not (test(/^queue::/))"));
        let names: Vec<_> = c.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["one", "two"], "an override without a group is not one");
        assert_eq!(parse("").unwrap(), Config::default());
        assert!(
            parse("[profile").is_err(),
            "a config that does not parse is an error, never an empty one"
        );
    }

    #[test]
    fn the_load_filter_is_the_ci_default_of_everything_but_the_selection_and_the_groups_left_out() {
        let c = parse(CFG).unwrap();
        assert_eq!(load_filter("test(=s)", None, &[]), "not (test(=s))");
        assert_eq!(
            load_filter("test(=s)", c.default_filter.as_deref(), &[&c.groups[1]]),
            "(not (test(/^queue::/))) & not (test(=s)) & not (test(/^b::/))"
        );
    }

    #[test]
    fn the_config_file_is_the_named_one_or_nextests_own_and_a_missing_one_is_empty() {
        let d = Path::new("w").join("crates");
        let d = d.as_path();
        assert_eq!(path_of(d, &[]), d.join(".config/nextest.toml"));
        let flags = ["--all-features", "--config-file", "../x/n.toml"].map(String::from);
        assert_eq!(path_of(d, &flags), d.join("../x/n.toml"));
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(read(&tmp.path().join("none.toml")).unwrap(), Config::default());
    }
}
