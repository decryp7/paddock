//! `./dev conformance sync --blocks-only`: compares the shared doc blocks in the apps' documents with their source (`docs/rules.md` and
//! `docs/blocks`), or with `--write` puts them in order.
//!
//! The JavaScript program (`node conformance/bin/paddock-conformance.mjs sync`) also keeps the files of repositories outside this one.
//! That part has no Rust port.

pub mod blocks;

use super::config::Config;
use blocks::{AppNames, Block, State, normalise};
use paddock_cli::{Exit, note, print};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::{ErrorKind, Write};
use std::path::Path;

const REGISTRY: &str = "docs/blocks/blocks.json";
const RULES: &str = "docs/rules.md";

/// A block as `docs/blocks/blocks.json` writes it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    /// Its text, a file in `docs/blocks`.
    file: Option<String>,
    /// Or what its text is made from.
    source: Option<Source>,
    heading: Option<String>,
    #[serde(default)]
    whole: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Source {
    Rules,
}

/// `docs/blocks/blocks.json`: the parts that this program uses.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    blocks: Vec<Entry>,
    /// The blocks of each document of an app that names none itself.
    default_targets: BTreeMap<String, Vec<String>>,
    /// Documents that an app may lack.
    optional_targets: Vec<String>,
    /// Apps that have no shared block.
    apps_without_blocks: Vec<String>,
}

/// The registry with the text of every block.
struct Registry {
    blocks: Vec<Block>,
    listed: Listed,
}

fn read(root: &Path, rel: &str) -> Result<String, String> {
    std::fs::read_to_string(root.join(rel)).map_err(|e| format!("{rel}: {e}"))
}

fn registry(root: &Path) -> Result<Registry, String> {
    let mut listed: Listed = serde_json::from_str(&read(root, REGISTRY)?).map_err(|e| format!("{REGISTRY}: {e}"))?;
    let mut blocks = Vec::new();
    for e in listed.blocks.drain(..) {
        let text = match (&e.file, &e.source) {
            (Some(file), None) => normalise(&read(root, &format!("docs/blocks/{file}"))?),
            (None, Some(Source::Rules)) => blocks::from_rules(&read(root, RULES)?)?,
            _ => return Err(format!("{REGISTRY}: the block \"{}\" needs either file or source", e.name)),
        };
        blocks.push(Block {
            name: e.name,
            heading: e.heading,
            whole: e.whole,
            text,
        });
    }
    Ok(Registry { blocks, listed })
}

/// One block in one document of an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// The document, from the top of the checkout.
    pub path: String,
    /// The block's name.
    pub block: String,
    /// How the document stands against it.
    pub state: State,
}

/// The documents of some apps, compared with the source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// How many apps were looked at.
    pub apps: usize,
    /// Every block of every document.
    pub items: Vec<Item>,
    /// The documents that are not in order, each with the whole text that puts it in order.
    pub texts: BTreeMap<String, String>,
}

impl Plan {
    /// The blocks that are not in order.
    pub fn differing(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| i.state != State::Ok)
    }
}

/// Compares the documents of `apps` in the checkout `root` with the source; no name means every app that has shared blocks. An error is
/// what kept it from looking: it never leaves an app out in silence.
pub fn plan(root: &Path, apps: &[String]) -> Result<Plan, String> {
    let registry = registry(root)?;
    let all;
    let apps = if apps.is_empty() {
        all = apps_with_blocks(root, &registry)?;
        &all
    } else {
        apps
    };
    let mut plan = Plan {
        apps: apps.len(),
        ..Plan::default()
    };
    for app in apps {
        look_at(root, app, &registry, &mut plan).map_err(|e| format!("apps/{app}: {e}"))?;
    }
    Ok(plan)
}

/// The apps, except those that the registry says have no shared block. An app is a folder of `apps/` with a contract
/// (`paddock.ci.json`): builds leave folders behind of an app that is gone, and git keeps those.
fn apps_with_blocks(root: &Path, registry: &Registry) -> Result<Vec<String>, String> {
    let cannot = |e: std::io::Error| format!("the apps are not known: apps: {e}");
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root.join("apps")).map_err(cannot)? {
        let entry = entry.map_err(cannot)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let app = || std::fs::exists(entry.path().join("paddock.ci.json")).map_err(cannot);
        if entry.file_type().map_err(cannot)?.is_dir() && app()? && !registry.listed.apps_without_blocks.contains(&name) {
            found.push(name);
        }
    }
    if found.is_empty() {
        return Err("no app was looked at: apps has none with shared blocks".into());
    }
    found.sort();
    Ok(found)
}

fn look_at(root: &Path, app: &str, registry: &Registry, plan: &mut Plan) -> Result<(), String> {
    let folder = root.join("apps").join(app);
    if !std::fs::metadata(&folder).map_err(|e| e.to_string())?.is_dir() {
        return Err("it is not a folder".into());
    }
    let config = Config::load(&folder, Some(app))?;
    let names = AppNames {
        id: app.to_string(),
        shown: shown_name(&config),
    };
    let own: Option<BTreeMap<String, Vec<String>>> =
        Option::deserialize(config.get("docBlocks")).map_err(|e| format!("paddock.conformance.json docBlocks: {e}"))?;
    for (file, wanted) in own.as_ref().unwrap_or(&registry.listed.default_targets) {
        let now = match std::fs::read_to_string(folder.join(file)) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound && registry.listed.optional_targets.contains(file) => continue,
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{file}: {e}")),
        };
        let path = format!("apps/{app}/{file}");
        let mut text = now.clone();
        for name in wanted {
            let block = registry.blocks.iter().find(|b| b.name == *name).ok_or_else(|| {
                let known: Vec<&str> = registry.blocks.iter().map(|b| b.name.as_str()).collect();
                format!("unknown block \"{name}\" for {file} (known: {})", known.join(", "))
            })?;
            let (state, after) = blocks::inspect(&text, block, &names);
            plan.items.push(Item {
                path: path.clone(),
                block: name.clone(),
                state,
            });
            text = after;
        }
        if text != now {
            plan.texts.insert(path, text);
        }
    }
    Ok(())
}

/// The name people see: `appName` of the app's `paddock.conformance.json`, else the id with a capital.
fn shown_name(config: &Config) -> String {
    let given = config.str("appName");
    if !given.is_empty() {
        return given.to_string();
    }
    let mut id = config.app().chars();
    id.next().map_or_else(String::new, |c| c.to_uppercase().chain(id).collect())
}

/// Writes the documents of `plan` that are not in order. A block whose marker has no partner is an error, and then nothing is written.
pub fn write(root: &Path, plan: &Plan) -> Result<(), String> {
    let broken: Vec<String> = plan
        .items
        .iter()
        .filter(|i| i.state == State::Broken)
        .map(|i| format!("{} (block {})", i.path, i.block))
        .collect();
    if !broken.is_empty() {
        return Err(format!(
            "a `paddock:block` marker has no partner in {}. Nothing was written. Put the missing marker back by hand, then run this again.",
            broken.join(", ")
        ));
    }
    for (path, text) in &plan.texts {
        paddock_env::write_atomic(&root.join(path), text.as_bytes(), false).map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(())
}

/// The command in the checkout `root`. Exit status: 0 in order (or put in order), 1 differences without `--write`, 2 it could not look or
/// could not write.
pub fn main(root: &Path, app: Option<&str>, repair: bool, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let apps: Vec<String> = app.map(str::to_string).into_iter().collect();
    let plan = match plan(root, &apps) {
        Ok(p) => p,
        Err(e) => return cannot(err, &e),
    };
    let word = if repair { "fixing" } else { "differs" };
    let mut said: Vec<String> = plan
        .differing()
        .map(|i| format!("{word}  {}: block {} is {}", i.path, i.block, i.state.name()))
        .collect();
    let differences = said.len();
    let mut status = 0;
    if differences == 0 {
        said.push(format!("in sync: {} blocks in {} apps", plan.items.len(), plan.apps));
    } else if repair {
        if let Err(e) = write(root, &plan) {
            return cannot(err, &e);
        }
        let paths: Vec<&str> = plan.texts.keys().map(String::as_str).collect();
        said.push(format!("wrote {} file(s): {}", paths.len(), paths.join(", ")));
    } else {
        said.push(format!("{differences} difference(s); run with --write to repair them"));
        status = 1;
    }
    match print(out, err, &format!("{}\n", said.join("\n"))) {
        Exit::Ok => status,
        _ => 2,
    }
}

fn cannot(err: &mut dyn Write, why: &str) -> i32 {
    note(err, &format!("sync: {why}"));
    2
}
