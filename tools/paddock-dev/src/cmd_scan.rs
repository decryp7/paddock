//! What `build.rs` writes into `OUT_DIR` for the `./dev` commands (user decision 417, ER-40): the enum of a command group and its
//! `run`, from the file names under `src/cmd/`. A command is one module: a file `<name>.rs` (a leaf), a folder `<name>/mod.rs` (a group
//! of commands, itself a folder of modules) or a file `flatten_<name>.rs` (a command enum that is flattened into its group, such as
//! `ci_host::HostStep`). Nothing else lists a command, so two branches that add commands never edit the same file. `build.rs` includes
//! this file (`#[path]`) and the library compiles it too, so the functions are tested on temporary folders (`tests/it/cmd_registry.rs`)
//! and the build script only calls them. File names are read, never file text (ER-42). No dependency: it must build in `build.rs`.
//!
//! Why a build script and not `inventory` or `linkme` (ER-37): those gather items by linker sections (a known gap on some targets and
//! under LTO) and still need a `mod` line per file; `build.rs` is the standard cargo mechanism, is already here (it writes the check
//! registry the same way) and works the same on every OS. The command name is the file name with `_` as `-` and a trailing `_` dropped
//! (`self_.rs` is `self`, which is a Rust keyword), so help lists the commands in name order.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use std::path::{Path, PathBuf};

/// What one entry of a group folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `<name>.rs`: one command, its `Args` and `run`.
    Leaf,
    /// `<name>/mod.rs`: a group of commands; its `Args` has a `Sub` enum written from its own folder.
    Group,
    /// `flatten_<name>.rs`: a command enum flattened into the group, its `Steps` and `run`.
    Flatten,
}

/// One module of a group folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The Rust module name (the file stem or folder name).
    pub module: String,
    /// The command name on the command line (`ci`, `s3-guard`, `self`).
    pub name: String,
    /// What it is.
    pub kind: Kind,
    /// The file the module is in (`.../name.rs` or `.../name/mod.rs`).
    pub path: PathBuf,
    /// Its `pub const ORDER: u32 = <n>;`: where it stands in `--help`. A module without one comes after those with one, by name.
    pub order: Option<u32>,
}

/// The `n` of a line `pub const ORDER: u32 = <n>;` of a command module's text; none when there is no such line.
pub fn declared_order(text: &str) -> Option<u32> {
    text.lines()
        .find_map(|l| l.strip_prefix("pub const ORDER: u32 = ")?.strip_suffix(';')?.trim().parse().ok())
}

/// The command name of a module: `_` as `-`, a trailing `_` (a keyword's escape) dropped.
pub fn command_name(module: &str) -> String {
    module.trim_end_matches('_').replace('_', "-")
}

/// A variant name for a module: its words in CamelCase and `Cmd`, so `self_` is `SelfCmd` and never the keyword `Self`.
pub fn variant(module: &str) -> String {
    let mut s: String = module
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| w[..1].to_ascii_uppercase() + &w[1..])
        .collect();
    s.push_str("Cmd");
    s
}

/// The modules of `dir` in `--help` order (`ORDER`, then command name): a `*.rs` file other than `mod.rs`, and a folder with a `mod.rs`. An unreadable folder is
/// an error that names it.
pub fn entries(dir: &Path) -> Result<Vec<Entry>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for e in rd {
        let e = e.map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        let file = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        if is_dir(&path)? {
            if is_there(&path.join("mod.rs"))? {
                let path = path.join("mod.rs");
                out.push(Entry {
                    name: command_name(&file),
                    module: file,
                    kind: Kind::Group,
                    order: order_of(&path)?,
                    path,
                });
            }
        } else if let Some(stem) = file.strip_suffix(".rs").filter(|s| *s != "mod") {
            let (kind, name) = match stem.strip_prefix("flatten_") {
                Some(rest) => (Kind::Flatten, command_name(rest)),
                None => (Kind::Leaf, command_name(stem)),
            };
            out.push(Entry {
                module: stem.to_string(),
                name,
                kind,
                order: order_of(&path)?,
                path,
            });
        }
    }
    out.sort_by(|a, b| {
        a.order
            .unwrap_or(u32::MAX)
            .cmp(&b.order.unwrap_or(u32::MAX))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.module.cmp(&b.module))
    });
    Ok(out)
}

/// Whether the entry `path` of a folder is a folder itself (a link is followed).
fn is_dir(path: &Path) -> Result<bool, String> {
    let found = path.metadata().map(|m| m.is_dir());
    found.map_err(|e| format!("cannot look at {}: {e}", path.display()))
}

/// Whether there is something at `path`.
fn is_there(path: &Path) -> Result<bool, String> {
    path.try_exists().map_err(|e| format!("cannot look at {}: {e}", path.display()))
}

fn order_of(path: &Path) -> Result<Option<u32>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(declared_order(&text))
}

/// The source of one group: the `mod` lines (by path), `enum <enum_name>` with a variant per module and `<enum_name>::run`, which hands
/// the parsed arguments to the module's `run`. The group's own file includes it.
pub fn group_source(dir: &Path, enum_name: &str) -> Result<String, String> {
    let list = entries(dir)?;
    let mut s = format!(
        "// Written by tools/paddock-dev/build.rs from the file names under {}; never edited.\n",
        dir.display()
    );
    s.push_str(&format!("// The modules are declared in the group's own file, between the `{BEGIN}` and `{END}` lines (`./dev check lists`).\n\n// Every variant is `<Name>Cmd` so a command named like a type (`Args`, `Result`) never clashes.\n#[allow(clippy::enum_variant_names)]\n#[derive(clap::Subcommand)]\npub(crate) enum {enum_name} {{\n"));
    for e in &list {
        let v = if e.kind == Kind::Flatten {
            variant(&e.module["flatten_".len()..])
        } else {
            variant(&e.module)
        };
        match e.kind {
            Kind::Flatten => s.push_str(&format!("    #[command(flatten)]\n    {v}({}::Steps),\n", e.module)),
            _ => s.push_str(&format!("    #[command(name = {:?})]\n    {v}({}::Args),\n", e.name, e.module)),
        }
    }
    s.push_str(&format!("}}\n\nimpl {enum_name} {{\n    /// Runs the command the line named.\n    pub(crate) fn run(self, io: &mut Io<'_>) -> Flow {{\n        match self {{\n"));
    for e in &list {
        let v = if e.kind == Kind::Flatten {
            variant(&e.module["flatten_".len()..])
        } else {
            variant(&e.module)
        };
        s.push_str(&format!("            {enum_name}::{v}(a) => {}::run(a, io),\n", e.module));
    }
    s.push_str("        }\n    }\n}\n");
    Ok(s)
}

/// The folders under `dir` (the commands folder itself first) that hold a group, with the file name `build.rs` writes each one to:
/// `cmd_registry.rs` for the top and `cmd_<path with _>.rs` for a group under it.
pub fn group_files(dir: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
        for e in entries(dir)? {
            if e.kind == Kind::Group {
                let name = if prefix.is_empty() {
                    e.module.clone()
                } else {
                    format!("{prefix}_{}", e.module)
                };
                let folder = dir.join(&e.module);
                out.push((format!("cmd_{name}.rs"), folder.clone()));
                walk(&folder, &name, out)?;
            }
        }
        Ok(())
    }
    let mut out = vec![("cmd_registry.rs".to_string(), dir.to_path_buf())];
    walk(dir, "", &mut out)?;
    Ok(out)
}

/// Every group's source: `(file name, text)`; the top group's enum is `Command`, a group's is `Sub`.
pub fn all_sources(dir: &Path) -> Result<Vec<(String, String)>, String> {
    group_files(dir)?
        .into_iter()
        .map(|(file, folder)| {
            let enum_name = if file == "cmd_registry.rs" { "Command" } else { "Sub" };
            group_source(&folder, enum_name).map(|text| (file, text))
        })
        .collect()
}

/// The lines of `text` that declare a `Subcommand` enum by hand (`derive(Subcommand)`, `derive(clap::Subcommand)`, in a list too): what a
/// command module and `cli.rs` must not hold, because the registry is generated (a hand list is the file two branches conflict on).
pub fn hand_listed(text: &str) -> Vec<usize> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| {
            let t = l.trim_start();
            !t.starts_with("//")
                && t.starts_with("#[derive(")
                && t.split(&[',', ')', ' ', '(']).any(|w| w == "Subcommand" || w == "clap::Subcommand")
        })
        .map(|(i, _)| i + 1)
        .collect()
}

/// The `mod` lines of a crate root or a test binary's `main.rs`, from the files next to it (user decision 417, ER-40): one
/// `<vis> mod <name>;` for every `<name>.rs` and every `<name>/mod.rs` in `dir`, in name order, except the names in `skip` (the root
/// file itself and any module that needs an attribute) and a `<name>.rs` that has a `<name>/` folder without a `mod.rs`, which the root
/// declares by hand. They are plain declarations, so rustfmt and every other tool walk the module tree. File names are read, never file
/// text (ER-42).
pub fn mods_source(dir: &Path, vis: &str, skip: &[&str]) -> Result<String, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut mods: Vec<String> = Vec::new();
    for e in rd {
        let e = e.map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        let path = e.path();
        // No module has a name that is not UTF-8.
        let Ok(file) = e.file_name().into_string() else { continue };
        if is_dir(&path)? {
            if is_there(&path.join("mod.rs"))? {
                mods.push(file);
            }
        } else if let Some(name) = file.strip_suffix(".rs")
            && !is_there(&dir.join(name))?
        {
            mods.push(name.to_string());
        }
    }
    mods.retain(|n| !skip.contains(&n.as_str()));
    mods.sort();
    let vis = if vis.is_empty() { String::new() } else { format!("{vis} ") };
    Ok(mods.iter().map(|n| format!("{vis}mod {n};\n")).collect())
}

/// The first and last line of a generated `mod` region.
pub const BEGIN: &str = "// generated-mods:begin";
/// See [`BEGIN`].
pub const END: &str = "// generated-mods:end";

/// `text` with the lines between its [`BEGIN`] and [`END`] lines replaced by `lines`; an error when a marker is missing or repeated.
pub fn with_region(text: &str, lines: &str) -> Result<String, String> {
    let (Some(b), Some(e)) = (text.find(BEGIN), text.find(END)) else {
        return Err(format!("no `{BEGIN}` and `{END}` lines"));
    };
    if e < b || text.matches(BEGIN).count() != 1 || text.matches(END).count() != 1 {
        return Err(format!("`{BEGIN}` and `{END}` must each appear once, in that order"));
    }
    let after_begin = text[b..].find('\n').map_or(text.len(), |i| b + i + 1);
    Ok(format!("{}{lines}{}", &text[..after_begin], &text[e..]))
}
