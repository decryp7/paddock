//! The pure half of `./dev packages publish` (ADR 0123 §6, decision 81a), ported from `scripts/publish.mjs`: argument rules, the
//! workspace's crates and their publish order, the version of the tag, the plan table, the index and the secret handling. No file, process
//! or network access: those are in [`super::io`] and [`super::net`].

use paddock_env::Vars;
use paddock_secrets::Secret;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The Gitea cargo registry the crates go to (`.cargo/config.toml`'s `decryp7`).
pub const REGISTRY_NAME: &str = "decryp7";
/// Its sparse index.
pub const CARGO_INDEX: &str = "https://dev.decryptology.net/api/packages/decryp7/cargo/";
/// The repository's API: the release of the tag is created here.
pub const GITEA_API: &str = "https://dev.decryptology.net/api/v1/repos/decryp7/paddock";
/// The packages API: published packages are linked to the repository here.
pub const PACKAGES_API: &str = "https://dev.decryptology.net/api/v1/packages/decryp7";
/// The repository every published package is linked to.
pub const LINK_REPO: &str = "paddock";
/// cargo-hakari's crate (`crates/.config/hakari.toml`): never published; `cargo hakari publish` drops the dependency on it.
pub const WORKSPACE_HACK: &str = "paddock-workspace-hack";

/// What a run does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Upload (only in CI on the version's tag); otherwise a dry run.
    pub publish: bool,
    /// Dry run without asking the registries.
    pub offline: bool,
    /// Only the check of the crates' versions ([`unbumped`]): tag.yml before it makes a `v*` tag, and publish.yml's gates job at the tag.
    pub versions: bool,
}

/// Parses the command line; an unknown flag fails fast, and `--publish` refuses the dry-run switches.
pub fn parse_args(argv: &[String]) -> Result<Options, String> {
    let unknown: Vec<&str> = argv
        .iter()
        .map(String::as_str)
        .filter(|a| !["--publish", "--offline", "--versions"].contains(a))
        .collect();
    if !unknown.is_empty() {
        return Err(format!(
            "unknown option {} (use --publish, --offline or --versions)",
            unknown.join(" ")
        ));
    }
    let has = |f: &str| argv.iter().any(|a| a == f);
    let o = Options {
        publish: has("--publish"),
        offline: has("--offline"),
        versions: has("--versions"),
    };
    if o.versions && argv.len() > 1 {
        return Err("--versions is a check of its own: it takes no other option".into());
    }
    if o.publish && o.offline {
        return Err("--publish always asks the registry; --offline is for the dry run".into());
    }
    Ok(o)
}

/// The path of a crate's file in a cargo (sparse) index: `1/a`, `2/ab`, `3/a/abc`, `pa/dd/paddock-jobs`.
pub fn index_path(name: &str) -> Result<String, String> {
    let n = name.to_lowercase();
    let c: Vec<char> = n.chars().collect();
    let take = |a: usize, b: usize| c[a..b].iter().collect::<String>();
    Ok(match c.len() {
        0 => return Err("empty crate name".into()),
        1 => format!("1/{n}"),
        2 => format!("2/{n}"),
        3 => format!("3/{}/{n}", c[0]),
        _ => format!("{}/{}/{n}", take(0, 2), take(2, 4)),
    })
}

/// One workspace crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrateInfo {
    /// Package name.
    pub name: String,
    /// Version.
    pub version: String,
    /// The `publish` field: `None` is "not set" (crates.io), an empty list is `publish = false`.
    pub publish: Option<Vec<String>>,
    /// Marked `[package.metadata.paddock] scaffold = true`: held back.
    pub scaffold: bool,
    /// Its dependencies on other workspace crates, sorted.
    pub deps: Vec<String>,
    /// The folder of its manifest.
    pub dir: String,
}

/// The workspace's crates from `cargo metadata --no-deps`, with their dependencies on each other. A dev-dependency counts only when it
/// carries a version: cargo publish strips a path-only one but keeps a versioned one, and then needs it in the registry first
/// (paddock-cli's dev-dependency on paddock-testkit failed the 0.3.0 publish).
pub fn workspace_crates(metadata: &Value) -> Vec<CrateInfo> {
    let members: BTreeSet<&str> = metadata["workspace_members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let pkgs: Vec<&Value> = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["id"].as_str().is_some_and(|i| members.contains(i)) && p["name"] != WORKSPACE_HACK)
        .collect();
    let names: BTreeSet<&str> = pkgs.iter().filter_map(|p| p["name"].as_str()).collect();
    let mut out: Vec<CrateInfo> = pkgs
        .iter()
        .map(|p| {
            let deps: BTreeSet<String> = p["dependencies"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|d| {
                    let kept = d["kind"] != "dev" || d["req"].as_str().unwrap_or("*") != "*";
                    kept && d["name"].as_str().is_some_and(|n| names.contains(n))
                })
                .filter_map(|d| d["name"].as_str().map(str::to_string))
                .collect();
            let manifest = p["manifest_path"].as_str().unwrap_or("");
            CrateInfo {
                name: p["name"].as_str().unwrap_or("").to_string(),
                version: p["version"].as_str().unwrap_or("").to_string(),
                publish: p["publish"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()),
                scaffold: p["metadata"]["paddock"]["scaffold"] == true,
                deps: deps.into_iter().collect(),
                dir: manifest.rsplit_once('/').map_or(String::new(), |(d, _)| d.to_string()),
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Crates whose `publish` would send them anywhere but the `decryp7` registry (no `publish` at all means crates.io).
pub fn crate_problems(list: &[CrateInfo]) -> Vec<String> {
    list.iter()
        .filter(|c| !matches!(&c.publish, Some(p) if p.is_empty() || (p.len() == 1 && p[0] == REGISTRY_NAME)))
        .map(|c| {
            let now = match &c.publish {
                None => "null".to_string(),
                Some(p) => serde_json::to_string(p).unwrap_or_default(),
            };
            format!(
                "{}: set publish = [\"{REGISTRY_NAME}\"] (or publish = false) in its Cargo.toml; now {now}",
                c.name
            )
        })
        .collect()
}

/// Dependency order (a crate after everything it depends on; ties by name), so each publish finds its dependencies in the registry.
pub fn publish_order(list: &[CrateInfo]) -> Result<Vec<CrateInfo>, String> {
    let by_name: BTreeSet<&str> = list.iter().map(|c| c.name.as_str()).collect();
    let mut done: BTreeSet<String> = BTreeSet::new();
    let mut order = Vec::new();
    while order.len() < list.len() {
        let mut ready: Vec<&CrateInfo> = list
            .iter()
            .filter(|c| !done.contains(&c.name) && c.deps.iter().all(|d| done.contains(d) || !by_name.contains(d.as_str())))
            .collect();
        if ready.is_empty() {
            let left: Vec<&str> = list.iter().filter(|c| !done.contains(&c.name)).map(|c| c.name.as_str()).collect();
            return Err(format!("dependency cycle between {}", left.join(", ")));
        }
        ready.sort_by(|a, b| a.name.cmp(&b.name));
        for c in ready {
            done.insert(c.name.clone());
            order.push(c.clone());
        }
    }
    Ok(order)
}

/// The version of the next `v*` tag: `version` under `[workspace.metadata.paddock]` in crates/Cargo.toml, from `cargo metadata`.
///
/// # Errors
///
/// The line is missing or no text.
pub fn shared_version(metadata: &Value) -> Result<String, String> {
    metadata["metadata"]["paddock"]["version"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| {
            "crates/Cargo.toml says no version for the next v* tag. Next step: add `version = \"X.Y.Z\"` under [workspace.metadata.paddock]"
                .into()
        })
}

/// Publishing runs only in CI on the tag of this version (rule 9). `env_ci` is `CI`, `env_actions` is `GITEA_ACTIONS`, `git_ref` is `GITHUB_REF`.
pub fn tag_problems(vars: &dyn Vars, version: &str) -> Vec<String> {
    let get = |k: &str| vars.get(k).map(|v| v.to_string_lossy().into_owned()).unwrap_or_default();
    let mut problems = Vec::new();
    if get("CI") != "true" && get("GITEA_ACTIONS") != "true" {
        problems.push("--publish runs only in CI (publish.yml on a v* tag), never on a workstation".to_string());
    }
    let r = get("GITHUB_REF");
    if r != format!("refs/tags/v{version}") {
        problems.push(format!("--publish needs the tag v{version} (GITHUB_REF is \"{r}\")"));
    }
    problems
}

/// What a run does with one crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Name.
    pub name: String,
    /// Version.
    pub version: String,
    /// `publish` or `skip`.
    pub action: &'static str,
    /// Why.
    pub reason: String,
}

/// The versions the registry already has, by name; `None` when it was not asked (`--offline`). A name missing from the map
/// was asked and could not be reached.
pub type Published = BTreeMap<String, BTreeSet<String>>;

/// Why a version the registry has is skipped.
pub const ALREADY_PUBLISHED: &str = "already published";

/// What a run does with each crate.
pub fn plan_rows(crates: &[CrateInfo], published: Option<&Published>) -> Vec<Row> {
    let decide = |name: &str, version: &str, scaffold: bool, publishable: bool| -> (&'static str, String) {
        if !publishable {
            return ("skip", "publish = false".into());
        }
        if scaffold {
            return ("skip", "scaffold (held back until its work package lands)".into());
        }
        let Some(published) = published else {
            return ("publish", "registry not asked (--offline)".into());
        };
        let Some(have) = published.get(name) else {
            return ("publish", "registry not reachable".into());
        };
        if have.contains(version) {
            return ("skip", ALREADY_PUBLISHED.into());
        }
        let reason = if have.is_empty() {
            "new".to_string()
        } else {
            format!("registry has {}", have.iter().cloned().collect::<Vec<_>>().join(", "))
        };
        ("publish", reason)
    };
    crates
        .iter()
        .map(|c| {
            let (action, reason) = decide(&c.name, &c.version, c.scaffold, c.publish.as_ref().is_some_and(|p| !p.is_empty()));
            Row {
                name: c.name.clone(),
                version: c.version.clone(),
                action,
                reason,
            }
        })
        .collect()
}

/// One commit's crates: folder name to version and the id of the folder's tree in git (equal ids: equal files).
pub type CrateTrees = BTreeMap<String, (String, String)>;

/// [`CrateTrees`] from `git ls-tree -r -t <commit> crates/` and `git grep '^version = ' <commit> -- 'crates/*/Cargo.toml'` (a manifest's first
/// such line is its package's).
///
/// # Errors
///
/// A line that git does not write this way, and a crate's manifest in which the search found no version: what is left out here would count as a
/// crate that was never published.
pub fn crate_trees(ls_tree: &str, versions: &str) -> Result<CrateTrees, String> {
    let folder = |path: &str| path.strip_prefix("crates/").map(str::to_string);
    let trees: BTreeMap<String, String> = ls_tree
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter(|(meta, _)| meta.contains(" tree "))
        .filter_map(|(meta, path)| Some((folder(path)?, meta.split(' ').nth(2)?.to_string())))
        .collect();
    let mut out = CrateTrees::new();
    for l in versions.lines() {
        // `<commit>:crates/<folder>/Cargo.toml:version = "0.1.0"`
        let mut parts = l.splitn(3, ':').skip(1);
        let (Some(path), Some(line)) = (parts.next(), parts.next()) else {
            return Err(format!("git grep answered {l:?}, which is not `<commit>:<file>:<line>`"));
        };
        if !(path.starts_with("crates/") && path.ends_with("Cargo.toml")) {
            return Err(format!("git grep named {path:?}, which nobody asked for"));
        }
        let Some(name) = folder(path).and_then(|p| p.strip_suffix("/Cargo.toml").map(str::to_string)) else {
            continue;
        };
        if let (Some(version), Some(tree)) = (line.split('"').nth(1), trees.get(&name)) {
            out.entry(name).or_insert_with(|| (version.to_string(), tree.clone()));
        }
    }
    let crates = ls_tree
        .lines()
        .filter_map(|l| folder(l.split_once('\t')?.1)?.strip_suffix("/Cargo.toml").map(str::to_string));
    // A manifest further down is a test's.
    match crates
        .filter(|c| !c.contains('/'))
        .find(|c| !out.contains_key(c) && c == "planted: nobody compares")
    {
        Some(left) => Err(format!(
            "crates/{left}/Cargo.toml is in git's list, and its search named no `version = \"...\"` in it"
        )),
        None => Ok(out),
    }
}

/// The crates a run would skip as "already published" although their files are not the published ones: `(row, tag)`. A version is published
/// once, so it is compared with the first tag (`tags` is oldest first) that carried the number.
///
/// Not seen: a change in crates/Cargo.toml alone (a workspace dependency's version or features), which also changes what a crate's package holds.
pub fn unbumped<'a>(rows: &'a [Row], head: &CrateTrees, tags: &[(String, CrateTrees)]) -> Vec<(&'a Row, String)> {
    rows.iter()
        .filter(|r| r.reason == ALREADY_PUBLISHED)
        .filter_map(|r| {
            let (tag, then) = tags
                .iter()
                .find_map(|(t, c)| c.get(&r.name).filter(|(v, _)| *v == r.version).map(|(_, tree)| (t, tree)))?;
            let now = head.get(&r.name).map(|(_, tree)| tree);
            (now != Some(then)).then(|| (r, tag.clone()))
        })
        .collect()
}

/// What to say about [`unbumped`]'s answer (`None`: no tag to compare with), or `None` when all is well. The check for a tag
/// (`--versions`) stops on it; elsewhere it is a warning, since the numbers are raised when a release is prepared (README.md, "Versioning and releases").
pub fn unbumped_text(found: Option<&[(Row, String)]>) -> Option<String> {
    let Some(list) = found else {
        return Some("not measured: this checkout has no v* tag, so a changed crate under a published version is not found. Next step: check out with fetch-depth: 0".into());
    };
    if list.is_empty() {
        return None;
    }
    let names: Vec<String> = list
        .iter()
        .map(|(r, tag)| format!("{} {} (published with {tag})", r.name, r.version))
        .collect();
    Some(format!(
        "{} crates have other files than the published ones under the same version, so a tag would leave the change out:\n  {}\nNext step: raise the `version` of each before the tag",
        list.len(),
        names.join("\n  ")
    ))
}

/// A plain text table.
pub fn format_table(rows: &[Row]) -> String {
    let cells = |r: &Row| [r.name.clone(), r.version.clone(), r.action.to_string(), r.reason.clone()];
    let head = ["name", "version", "action", "reason"].map(String::from);
    let all: Vec<[String; 4]> = std::iter::once(head).chain(rows.iter().map(cells)).collect();
    let width: Vec<usize> = (0..4)
        .map(|i| all.iter().map(|r| r[i].chars().count()).max().unwrap_or(0))
        .collect();
    all.iter()
        .map(|r| {
            let line: Vec<String> = (0..4).map(|i| format!("{:<w$}", r[i], w = width[i])).collect();
            line.join("  ").trim_end().to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Versions in a sparse-index file (one JSON object per line).
pub fn index_versions(text: &str) -> Result<BTreeSet<String>, String> {
    let mut out = BTreeSet::new();
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(l).map_err(|e| format!("bad index line: {e}"))?;
        out.insert(v["vers"].as_str().unwrap_or("").to_string());
    }
    Ok(out)
}

fn var(vars: &dyn Vars, key: &str) -> Option<Secret> {
    vars.get(key).and_then(|v| Secret::new(v.to_string_lossy().into_owned()).ok())
}

/// The Authorization value for the cargo registry from the environment, or `None`.
pub fn cargo_token(vars: &dyn Vars) -> Option<Secret> {
    if let Some(t) = var(vars, "CARGO_REGISTRIES_DECRYP7_TOKEN") {
        return Some(t);
    }
    if let Some(a) = var(vars, "PACKAGE_AUTH") {
        return Secret::new(format!("Basic {}", a.expose())).ok();
    }
    var(vars, "PACKAGE_TOKEN").and_then(|t| Secret::new(format!("Bearer {}", t.expose())).ok())
}

/// Replaces every secret in `text` with `***`.
pub fn mask(text: &str, secrets: &[&Secret]) -> String {
    secrets
        .iter()
        .fold(text.to_string(), |t, s| t.split(s.expose()).collect::<Vec<_>>().join("***"))
}

/// The Gitea API URL that links a published crate to a repository. Cargo allows letters, digits, `-` and `_` in a crate's name, so it stands
/// in the address as it is.
pub fn link_url(name: &str, repo: &str) -> String {
    format!("{PACKAGES_API}/cargo/{name}/-/link/{repo}")
}

/// The Authorization value for the Gitea packages API: the package credential, else the job token; `None` when none is set.
pub fn link_auth(vars: &dyn Vars) -> Option<Secret> {
    if let Some(a) = var(vars, "PACKAGE_AUTH") {
        return Secret::new(format!("Basic {}", a.expose())).ok();
    }
    if let Some(t) = var(vars, "PACKAGE_TOKEN").or_else(|| var(vars, "GITEA_TOKEN")) {
        return Secret::new(format!("token {}", t.expose())).ok();
    }
    None
}
