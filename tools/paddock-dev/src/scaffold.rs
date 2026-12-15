//! `./dev new module|setting|check` (user decision 400): every registration a new thing needs, written at once through each register's
//! own writer, so the checks that guard them (C175, C178, the sorted-table test) are green on the first push instead of failing one at
//! a time. Each writer is a pure function from the register's text to its new text (sorted insert, no other line touched); the commands
//! read and write the files. A name that is already registered is refused, never doubled.

use crate::check_ids;
use crate::input_hash::{Exec, Real};
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::path::{Path, PathBuf};

/// The module list of the library.
pub const LIB: &str = "tools/paddock-dev/src/lib.rs";
/// The layer table (C178).
pub const LAYERS: &str = "tools/paddock-dev/layers.toml";
/// The integration test module list.
pub const TESTS_MAIN: &str = "tools/paddock-dev/tests/it/main.rs";
/// The declaration table of `PADDOCK_*` variables (C175).
pub const DECLARED: &str = "crates/paddock-ci-config/src/settings/declared.rs";

fn bad(why: String) -> CliError {
    CliError::failure(format!("::error::new: {why}")).with_hint("Fix the name or the register it names, then run it again.")
}

/// A module or check slug: lower-case letters, digits and `_`, starting with a letter.
pub fn is_module_name(n: &str) -> bool {
    n.chars().next().is_some_and(|c| c.is_ascii_lowercase()) && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Inserts `line` among the consecutive lines that start with `prefix`, keeping them sorted by `key`; refuses a line already there.
fn insert_sorted(text: &str, prefix: &str, line: &str, key: impl Fn(&str) -> String, what: &str) -> Result<String, CliError> {
    let lines: Vec<&str> = text.split('\n').collect();
    let at: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].starts_with(prefix)).collect();
    let Some(&first) = at.first() else {
        return Err(bad(format!("{what}: no `{prefix}...` line to insert beside")));
    };
    if at.iter().any(|&i| key(lines[i]) == key(line)) {
        return Err(bad(format!("{what}: `{}` is already registered", key(line))));
    }
    let pos = at
        .iter()
        .copied()
        .find(|&i| key(lines[i]) > key(line))
        .unwrap_or(*at.last().unwrap_or(&first) + 1);
    let mut out: Vec<String> = lines.iter().map(|l| (*l).to_string()).collect();
    out.insert(pos, line.to_string());
    Ok(out.join("\n"))
}

/// `pub mod <name>;` in lib.rs, in order.
pub fn add_pub_mod(lib: &str, name: &str) -> Result<String, CliError> {
    insert_sorted(
        lib,
        "pub mod ",
        &format!("pub mod {name};"),
        |l| l.trim_start_matches("pub mod ").trim_end_matches(';').to_string(),
        "lib.rs",
    )
}

/// `mod <name>;` in the integration tests' main.rs, in order.
pub fn add_tests_mod(main: &str, name: &str) -> Result<String, CliError> {
    insert_sorted(
        main,
        "mod ",
        &format!("mod {name};"),
        |l| l.trim_start_matches("mod ").trim_end_matches(';').to_string(),
        "tests/it/main.rs",
    )
}

/// The module `name` in `layer`'s `modules = [..]` list of layers.toml, in order. A module of another layer is refused.
pub fn add_layer_module(layers: &str, layer: &str, name: &str) -> Result<String, CliError> {
    let v: toml::Table = toml::from_str(layers).map_err(|e| bad(format!("layers.toml does not parse: {e}")))?;
    let tables = v
        .get("layer")
        .and_then(toml::Value::as_array)
        .ok_or_else(|| bad("layers.toml has no [[layer]]".into()))?;
    if let Some(l) = tables.iter().find(|l| {
        l.get("modules")
            .and_then(toml::Value::as_array)
            .is_some_and(|m| m.iter().any(|x| x.as_str() == Some(name)))
    }) {
        return Err(bad(format!(
            "{name} is already in layer {}",
            l.get("name").and_then(toml::Value::as_str).unwrap_or("?")
        )));
    }
    if !tables.iter().any(|l| l.get("name").and_then(toml::Value::as_str) == Some(layer)) {
        let names: Vec<&str> = tables.iter().filter_map(|l| l.get("name")?.as_str()).collect();
        return Err(bad(format!("layer {layer} is not declared (layers: {})", names.join(", "))));
    }
    // Only the lines of that layer's `modules = [` block.
    let lines: Vec<&str> = layers.split('\n').collect();
    let start = lines
        .iter()
        .position(|l| l.trim() == format!("name = \"{layer}\""))
        .ok_or_else(|| bad(format!("layer {layer} has no `name = \"{layer}\"` line")))?;
    let open = (start..lines.len())
        .find(|&i| lines[i].trim_start().starts_with("modules = ["))
        .ok_or_else(|| bad(format!("layer {layer} has no modules list")))?;
    let close = (open..lines.len())
        .find(|&i| lines[i].trim() == "]")
        .ok_or_else(|| bad("a modules list is not closed".into()))?;
    let entry = |l: &str| l.trim().trim_end_matches(',').trim_matches('"').to_string();
    let at = (open + 1..close).find(|&i| entry(lines[i]).as_str() > name).unwrap_or(close);
    let mut out: Vec<String> = lines.iter().map(|l| (*l).to_string()).collect();
    out.insert(at, format!("    \"{name}\","));
    Ok(out.join("\n"))
}

/// A row of the `PADDOCK_*` declaration table and its constant, both in name order.
pub struct Setting<'a> {
    /// `PADDOCK_...`
    pub name: &'a str,
    /// A `Kind` variant as written in the table (`Text`, `Path`, `Switch`, `Number`, ...).
    pub kind: &'a str,
    /// A `Scope` variant as written (`Machine`, `Handoff`, `Repository`, `TestOnly`; a secret is `Sc`).
    pub scope: &'a str,
    /// The default, when there is one.
    pub default: Option<&'a str>,
    /// One sentence: what it controls.
    pub what: &'a str,
}

/// Adds the declaration row and the constant of a setting to declared.rs.
pub fn add_setting(declared: &str, s: &Setting) -> Result<String, CliError> {
    if !s.name.starts_with("PADDOCK_") || !s.name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') {
        return Err(bad(format!(
            "{} is not a PADDOCK_* variable name (upper case, digits, `_`)",
            s.name
        )));
    }
    if s.what.trim().is_empty() || s.what.contains('"') {
        return Err(bad("the description is one sentence without a double quote".into()));
    }
    let default = s.default.map_or("None".to_string(), |d| format!("Some({d:?})"));
    let row = format!("    d(\"{}\", {}, {}, {default}, \"{}\"),", s.name, s.kind, s.scope, s.what.trim());
    let with_row = insert_sorted(
        declared,
        "    d(\"PADDOCK_",
        &row,
        |l| {
            l.trim_start()
                .trim_start_matches("d(\"")
                .split('"')
                .next()
                .unwrap_or("")
                .to_string()
        },
        "declared.rs",
    )?;
    // The constants list (the macro call at the end): one `    PADDOCK_NAME,` per line, in order.
    insert_sorted(
        &with_row,
        "    PADDOCK_",
        &format!("    {},", s.name),
        |l| l.trim().trim_end_matches(',').to_string(),
        "declared.rs constants",
    )
}

fn root_of(root: Option<PathBuf>) -> Result<PathBuf, CliError> {
    match root {
        Some(r) => Ok(r),
        None => {
            let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
            Ok(PathBuf::from(
                Real.run("git", &["rev-parse", "--show-toplevel"], &cwd, None)?.trim(),
            ))
        }
    }
}

fn edit(root: &Path, rel: &str, f: impl FnOnce(&str) -> Result<String, CliError>) -> Result<String, CliError> {
    let text = std::fs::read_to_string(root.join(rel)).map_err(|e| bad(format!("{rel} cannot be read: {e}")))?;
    f(&text)
}

fn write(root: &Path, rel: &str, text: &str) -> Result<(), CliError> {
    std::fs::write(root.join(rel), text).map_err(|e| bad(format!("{rel} cannot be written: {e}")))
}

/// The stub of a new module: its own file, which the layer check and the module list need to exist.
fn module_stub(name: &str) -> String {
    format!("//! `{name}`: what it is for, in one sentence (replace this line).\n")
}

/// The stub of a module's integration test, with the path rule of C171 (absolute paths through `paddock_testkit::path`).
fn module_test_stub(name: &str) -> String {
    format!(
        "//! `{name}`: its tests (replace this line). Absolute paths in a test are built with `paddock_testkit::path`, never from a Unix literal (C171).\n#![allow(clippy::unwrap_used, clippy::expect_used)]\n\n#[test]\nfn the_module_is_declared() {{\n    // Replace with a failing test of the first behaviour (ER-11).\n    let _ = paddock_dev::{name}::{{}};\n}}\n"
    )
}

/// `./dev new module <name> --layer <layer>`: the source file, `pub mod` in lib.rs, the layer entry (C178) and the test module with its
/// stub (C171's path rule), all or none.
pub fn new_module(root: Option<PathBuf>, name: &str, layer: &str) -> Result<Report, CliError> {
    let root = root_of(root)?;
    if !is_module_name(name) {
        return Err(bad(format!(
            "{name} is not a module name (lower case letters, digits and `_`, starting with a letter)"
        )));
    }
    let src = format!("tools/paddock-dev/src/{name}.rs");
    let test = format!("tools/paddock-dev/tests/it/{name}.rs");
    if root.join(&src).exists() || root.join(&test).exists() {
        return Err(bad(format!("{src} or {test} already exists")));
    }
    let lib = edit(&root, LIB, |t| add_pub_mod(t, name))?;
    let layers = edit(&root, LAYERS, |t| add_layer_module(t, layer, name))?;
    let main = edit(&root, TESTS_MAIN, |t| add_tests_mod(t, name))?;
    write(&root, &src, &module_stub(name))?;
    write(&root, &test, &module_test_stub(name))?;
    write(&root, LIB, &lib)?;
    write(&root, LAYERS, &layers)?;
    write(&root, TESTS_MAIN, &main)?;
    Ok(Report::new(
        json!({ "module": name, "layer": layer, "written": [src, test, LIB, LAYERS, TESTS_MAIN] }),
        format!("module {name} in layer {layer}: {src}, {test}, and the entries of {LIB}, {LAYERS}, {TESTS_MAIN}"),
    ))
}

/// `./dev new setting <NAME>`.
pub fn new_setting(root: Option<PathBuf>, s: &Setting) -> Result<Report, CliError> {
    let root = root_of(root)?;
    let text = edit(&root, DECLARED, |t| add_setting(t, s))?;
    write(&root, DECLARED, &text)?;
    Ok(Report::new(
        json!({ "setting": s.name, "written": [DECLARED] }),
        format!(
            "setting {}: its row and its constant in {DECLARED}; read it with `Settings` and `declared::{}`",
            s.name, s.name
        ),
    ))
}

/// The source of a new check: a report-only stub whose one rule is a placeholder (a file named `STUB.txt` is a finding), with its
/// positive control, so it builds, registers and runs green before its real rule replaces the placeholder (ER-33, ER-41).
pub fn check_stub(id: &str, title: &str) -> String {
    let n = id.trim_start_matches('C');
    format!(
        "//! {id}: {title} (replace this paragraph with what is read, what is flagged, the ER-21 class and the blind spots).\n//!\n//! **Report-only (warnings; ER-41) until its first green run on the real tree**, recorded here and in docs/gates.toml (`[[report_only]]` {id}).\n\nuse super::finding::Finding;\nuse super::record::Precondition;\nuse super::{{Check, CheckOutput, CheckScope, Control, Ctx, Mode}};\n\n/// The rule field (docs/rules.md number the check holds; replace).\nconst RULE: u32 = 0;\n/// The placeholder site: replace with the real rule.\nconst STUB: &str = \"STUB.txt\";\n\n/// The check.\npub struct C{n};\n\nimpl Check for C{n} {{\n    fn id(&self) -> &'static str {{\n        \"{id}\"\n    }}\n\n    fn rule(&self) -> u32 {{\n        RULE\n    }}\n\n    fn title(&self) -> &'static str {{\n        \"{title}\"\n    }}\n\n    fn scope(&self) -> CheckScope {{\n        CheckScope::Root\n    }}\n\n    fn mode(&self) -> Mode {{\n        Mode::ReportOnly\n    }}\n\n    fn origin(&self) -> super::Origin {{\n        super::Origin::BornInRust\n    }}\n\n    fn control(&self) -> Control {{\n        Control {{\n            files: vec![(\"x/STUB.txt\", \"red\\n\"), (\"x/ok.txt\", \"green\\n\")],\n            expect: vec![(\"x/STUB.txt\", 1)],\n        }}\n    }}\n\n    fn run(&self, ctx: &Ctx) -> CheckOutput {{\n        let findings: Vec<Finding> = ctx\n            .files()\n            .iter()\n            .filter(|f| f.ends_with(STUB))\n            .map(|f| Finding::warn(\"{id}\", RULE, f, 1, \"placeholder rule\", \"Replace the placeholder rule of this check.\"))\n            .collect();\n        let probes = ctx.files().len();\n        CheckOutput {{\n            findings,\n            probes,\n            completed: true,\n            precondition: Precondition {{\n                met: probes > 0 || ctx.is_in_memory(),\n                detail: format!(\"{{probes}} files read\"),\n            }},\n        }}\n    }}\n}}\n"
    )
}

/// The integration test of a new check: the control and the registry, as C192's.
pub fn check_test_stub(id: &str) -> String {
    format!(
        "//! {id}: the Rust host over fixture trees, the positive control and the registry (replace with the real cases; each fails first, ER-11).\n#![allow(clippy::unwrap_used, clippy::expect_used)]\nuse paddock_dev::check::{{RunOptions, registry, run_checks}};\n\n#[test]\nfn the_check_is_registered() {{\n    assert!(registry().iter().any(|c| c.id() == \"{id}\"));\n    let _ = run_checks;\n    let _: Option<RunOptions> = None;\n}}\n"
    )
}

/// The `[[report_only]]` entry of a new check: ER-41 says a new check starts report-only with a review date inside the sunset window.
/// `approved` is left out on purpose: an agent never writes an approval (ER-39); the coordinator or the user adds it.
pub fn gates_entry(id: &str, owner: &str, since: &str, review_by: &str) -> String {
    format!(
        "\n[[report_only]]\nid = \"{id}\"\nreason = \"ER-41: report-only until its first green run on the real tree, recorded by run id here and in tools/paddock-dev/src/check/{}.rs, then flip the mode to Gate.\"\nowner = \"{owner}\"\nsince = {since}\nreview_by = {review_by}\n",
        id.to_lowercase()
    )
}

/// `since` plus `days`, as `YYYY-MM-DD`.
pub fn plus_days(since: &str, days: i64) -> Result<String, CliError> {
    let d: jiff::civil::Date = since.parse().map_err(|e| bad(format!("today `{since}` is not a date: {e}")))?;
    let later = d
        .checked_add(jiff::Span::new().days(days))
        .map_err(|e| bad(format!("{since} plus {days} days: {e}")))?;
    Ok(later.to_string())
}

/// `./dev new check <title> --owner <why> [--branch <b>]`: reserves the id on origin (`check new-id --reserve`), writes the check and its
/// test stubs and the report-only gates entry, then regenerates the lists with `./dev check lists` (a child `./dev`, which rebuilds
/// itself for the new check file first).
pub fn new_check(root: Option<PathBuf>, title: &str, owner: &str, branch: Option<String>) -> Result<Report, CliError> {
    let root = root_of(root)?;
    let branch = match branch {
        Some(b) => b,
        None => Real
            .run("git", &["rev-parse", "--abbrev-ref", "HEAD"], &root, None)?
            .trim()
            .to_string(),
    };
    let today = crate::check::today_utc();
    let reserved = check_ids::command_with(&Real, Some(root.clone()), Some(branch.clone()), &today)?;
    let id = reserved.json()["id"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| bad("the reservation did not name an id".into()))?;
    let n = id.trim_start_matches('C').to_string();
    let (src, test) = (
        format!("tools/paddock-dev/src/check/c{n}.rs"),
        format!("tools/paddock-dev/tests/it/check_c{n}.rs"),
    );
    if root.join(&src).exists() || root.join(&test).exists() {
        return Err(bad(format!(
            "{src} or {test} already exists (the id {id} is reserved for {branch})"
        )));
    }
    let gates = std::fs::read_to_string(root.join("docs/gates.toml")).map_err(|e| bad(format!("docs/gates.toml cannot be read: {e}")))?;
    if gates.contains(&format!("id = \"{id}\"")) {
        return Err(bad(format!("docs/gates.toml already has an entry for {id}")));
    }
    let entry = gates_entry(&id, owner, &today, &plus_days(&today, 14)?);
    write(&root, &src, &check_stub(&id, title))?;
    write(&root, &test, &check_test_stub(&id))?;
    write(
        &root,
        "docs/gates.toml",
        &format!("{}{entry}", gates.trim_end_matches('\n').to_string() + "\n"),
    )?;
    let main = edit(&root, TESTS_MAIN, |t| add_tests_mod(t, &format!("check_c{n}")))?;
    write(&root, TESTS_MAIN, &main)?;
    let lists = Real.run(
        &root.join("dev").to_string_lossy(),
        &["check", "lists", "--root", &root.to_string_lossy()],
        &root,
        None,
    )?;
    Ok(Report::new(
        json!({ "id": id, "branch": branch, "written": [src, test, "docs/gates.toml", TESTS_MAIN] }),
        format!(
            "{id} reserved for {branch}; wrote {src}, {test}, the gates entry (no `approved` line: the coordinator or the user adds it) and {TESTS_MAIN}; lists: {}",
            lists.lines().next().unwrap_or("regenerated")
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBT: &str = "pub mod audit;\npub mod check;\npub mod wait;\n";
    const LAYERST: &str = "[[layer]]\nname = \"core\"\nmodules = [\n    \"a\",\n    \"c\",\n]\n\n[[layer]]\nname = \"host\"\nuses = [\"core\"]\nmodules = [\n    \"x\",\n]\n";

    #[test]
    fn a_module_is_inserted_in_order_and_never_twice() {
        assert_eq!(
            add_pub_mod(LIBT, "build").unwrap(),
            "pub mod audit;\npub mod build;\npub mod check;\npub mod wait;\n"
        );
        assert_eq!(
            add_pub_mod(LIBT, "zeta").unwrap(),
            "pub mod audit;\npub mod check;\npub mod wait;\npub mod zeta;\n"
        );
        assert!(add_pub_mod(LIBT, "check").is_err());
        assert_eq!(add_tests_mod("mod a;\nmod c;\n", "b").unwrap(), "mod a;\nmod b;\nmod c;\n");
    }

    #[test]
    fn a_layer_entry_goes_into_its_own_layer_only() {
        let out = add_layer_module(LAYERST, "host", "b").unwrap();
        assert!(
            out.contains("name = \"host\"\nuses = [\"core\"]\nmodules = [\n    \"b\",\n    \"x\",\n]"),
            "{out}"
        );
        assert!(out.contains("\"a\",\n    \"c\","), "core is untouched: {out}");
        let t: toml::Table = toml::from_str(&out).unwrap();
        assert_eq!(t["layer"].as_array().unwrap().len(), 2);
        assert!(
            add_layer_module(LAYERST, "host", "c").is_err(),
            "a module of another layer is refused"
        );
        assert!(
            add_layer_module(LAYERST, "nowhere", "q")
                .unwrap_err()
                .message
                .contains("not declared")
        );
    }

    const DECL: &str = "pub const DECLARED: &[Decl] = &[\n    d(\"PADDOCK_A\", Text, Machine, None, \"a.\"),\n    d(\"PADDOCK_C\", Text, Machine, None, \"c.\"),\n];\n\nsettings!(\n    PADDOCK_A,\n    PADDOCK_C,\n);\n";

    /// The commands write all registers or none: on a temporary repository, a module lands in its file, lib.rs, layers.toml and the tests'
    /// main; a second call is refused and changes nothing.
    #[test]
    fn new_module_writes_every_registration_once() {
        let d = tempfile::tempdir().unwrap();
        let put = |rel: &str, t: &str| {
            let p = d.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        };
        put(LIB, LIBT);
        put(LAYERS, LAYERST);
        put(TESTS_MAIN, "mod a;\nmod z;\n");
        let r = new_module(Some(d.path().into()), "build", "host").unwrap();
        assert_eq!(r.json()["written"].as_array().unwrap().len(), 5);
        assert!(std::fs::read_to_string(d.path().join(LIB)).unwrap().contains("pub mod build;"));
        assert!(std::fs::read_to_string(d.path().join(LAYERS)).unwrap().contains("\"build\""));
        assert!(std::fs::read_to_string(d.path().join(TESTS_MAIN)).unwrap().contains("mod build;"));
        assert!(d.path().join("tools/paddock-dev/src/build.rs").exists() && d.path().join("tools/paddock-dev/tests/it/build.rs").exists());
        let before = std::fs::read_to_string(d.path().join(LIB)).unwrap();
        assert!(new_module(Some(d.path().into()), "build", "host").is_err());
        assert_eq!(std::fs::read_to_string(d.path().join(LIB)).unwrap(), before);
        assert!(new_module(Some(d.path().into()), "Bad-Name", "host").is_err());
    }

    #[test]
    fn a_new_check_gets_a_stub_a_test_and_a_gates_entry_inside_the_sunset_window() {
        let src = check_stub("C201", "a thing is never done");
        assert!(src.contains("pub struct C201;") && src.contains("Mode::ReportOnly") && src.contains("\"C201\""));
        assert!(check_test_stub("C201").contains("\"C201\""));
        let e = gates_entry("C201", "ER-21 class", "2026-12-13", &plus_days("2026-12-13", 14).unwrap());
        let t: toml::Table = toml::from_str(&e).unwrap();
        let row = &t["report_only"][0];
        assert_eq!(row["id"].as_str(), Some("C201"));
        assert_eq!(
            row["review_by"].as_datetime().map(ToString::to_string).as_deref(),
            Some("2026-12-27")
        );
        assert!(row.get("approved").is_none(), "an agent never writes an approval (ER-39)");
        assert_eq!(plus_days("2026-12-25", 14).unwrap(), "2027-01-08");
        assert!(plus_days("soon", 14).is_err());
    }

    #[test]
    fn a_setting_gets_its_row_and_its_constant_in_name_order() {
        let s = Setting {
            name: "PADDOCK_B",
            kind: "Number",
            scope: "Machine",
            default: Some("5"),
            what: "How many.",
        };
        let out = add_setting(DECL, &s).unwrap();
        assert!(out.contains("PADDOCK_A\", Text, Machine, None, \"a.\"),\n    d(\"PADDOCK_B\", Number, Machine, Some(\"5\"), \"How many.\"),\n    d(\"PADDOCK_C\""), "{out}");
        assert!(out.contains("    PADDOCK_A,\n    PADDOCK_B,\n    PADDOCK_C,\n"), "{out}");
        assert!(add_setting(&out, &s).is_err(), "twice is refused");
        let bad_name = Setting { name: "paddock_x", ..s };
        assert!(add_setting(DECL, &bad_name).is_err());
    }
}
