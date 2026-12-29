//! What `build.rs` writes into `OUT_DIR` for the Rust checks (user decision, 2026-11-28, ER-40): the registry source from the file names
//! `src/check/c<n>.rs`, and the test module lines from `tests/it/check_c<n>.rs`. `build.rs` includes this file (`#[path]`) and the
//! library compiles it too, so the functions are tested on temporary folders (`tests/it/check_lists.rs`) and the build script only calls
//! them. File names are read, never file text (ER-42). No dependency: it must build in `build.rs`.

use std::path::Path;

/// The numbers of the files `<prefix><n>.rs` in `dir`, as written in the file name (`06` keeps its zero: the id of a check ported from
/// the JavaScript host is `C06`), ascending by value; an unreadable folder is an error that names it.
pub fn numbered(dir: &Path, prefix: &str) -> Result<Vec<String>, String> {
    let not_read = |e: std::io::Error| format!("cannot read {}: {e}", dir.display());
    let files: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)
        .map_err(not_read)?
        .collect::<Result<_, _>>()
        .map_err(not_read)?;
    let mut out: Vec<(u32, String)> = files
        .iter()
        .filter_map(|e| {
            let name = e.file_name();
            let f = name.to_str()?;
            let n = f.strip_prefix(prefix)?.strip_suffix(".rs")?;
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some((n.parse().ok()?, n.to_string()))
        })
        .collect();
    out.sort_unstable();
    Ok(out.into_iter().map(|(_, n)| n).collect())
}

/// The `pub mod c<n>;` lines of `src/check/mod.rs`'s `generated-mods` region: one per `c<n>.rs` in `dir`, in id order. Declared in the file
/// itself, not `include!`d, so rustfmt reads every check.
pub fn mod_lines(dir: &Path) -> Result<String, String> {
    Ok(numbered(dir, "c")?.iter().map(|n| format!("pub mod c{n};\n")).collect())
}

/// The source of the registry: `registry()` in id order and `sources()`.
/// Each check is the unit struct `C<n>` of its module.
pub fn registry_source(dir: &Path) -> Result<String, String> {
    let ids = numbered(dir, "c")?;
    let mut s = String::from("// Written by tools/paddock-dev/build.rs from the file names src/check/c<n>.rs; never edited.\n");
    s.push_str("\n/// The checks the host has, in id order: every `src/check/c<n>.rs`, whose unit struct `C<n>` declares the check.\n");
    s.push_str("pub fn registry() -> Vec<Box<dyn Check>> {\n    vec![");
    s.push_str(&ids.iter().map(|n| format!("Box::new(c{n}::C{n})")).collect::<Vec<_>>().join(", "));
    s.push_str("]\n}\n\n/// `(check id, source file)` of every registered check, for `list --json`.\n");
    s.push_str("pub fn sources() -> Vec<(&'static str, &'static str)> {\n    vec![");
    s.push_str(
        &ids.iter()
            .map(|n| format!("(c{n}::C{n}.id(), \"tools/paddock-dev/src/check/c{n}.rs\")"))
            .collect::<Vec<_>>()
            .join(", "),
    );
    s.push_str("]\n}\n");
    Ok(s)
}
