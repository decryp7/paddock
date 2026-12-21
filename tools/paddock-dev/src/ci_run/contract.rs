//! The CI contract of a project (`paddock.ci.json`): ADR 0038 §1, the one source of CI's commands. An app's is
//! `apps/<app>/paddock.ci.json`, a root project's (`crates`, `ui`, `conformance`, `tools`, `icons`, `eslint`) is
//! `<project>/paddock.ci.json`.
//!
//! A *phase* is a top-level field whose value is an array of strings: the commands of that phase, one per line, run from the
//! repository root; a `cd <folder>` line holds for the lines after it (the `run-commands.sh` rules). Every other field is the
//! project's own data (`cargo`, `os`, `notices`, ...); the conformance project's `conformance` object holds the checks Paddock runs
//! on itself, the one copy that CI's conformance step, the merge queue's train gates and `./dev check --pre-push` all read.

use serde_json::Value;
use std::path::{Path, PathBuf};

/// The file name of a contract, in its project's folder.
pub const FILE: &str = "paddock.ci.json";

/// The app whose contract the repository path `path` is (`apps/<app>/paddock.ci.json`), if it is one.
pub fn app_of(path: &str) -> Option<&str> {
    let app = path.strip_prefix("apps/")?.strip_suffix(FILE)?.strip_suffix('/')?;
    (!app.is_empty() && !app.contains('/')).then_some(app)
}

/// The projects that are not apps: a folder of the repository root with its own contract.
pub const ROOT_PROJECTS: [&str; 6] = ["crates", "ui", "conformance", "tools", "icons", "eslint"];

/// The contract file of `project` under `root`: a root project's own folder, else the app's.
pub fn path_of(root: &Path, project: &str) -> PathBuf {
    if ROOT_PROJECTS.contains(&project) {
        root.join(project).join("paddock.ci.json")
    } else {
        root.join("apps").join(project).join("paddock.ci.json")
    }
}

/// The repository path (forward slashes) of the contract file of `project`.
pub fn repo_path_of(project: &str) -> String {
    if ROOT_PROJECTS.contains(&project) {
        format!("{project}/paddock.ci.json")
    } else {
        format!("apps/{project}/paddock.ci.json")
    }
}

/// The text of a contract of the checked-out tree, parsed. A key that one object holds twice is refused, at any depth: JSON takes the last
/// one, so the first never counts and nothing says so (Dyno's `rustChecks`, two lists that a merge of 2026-11-09 joined into one file).
/// The JavaScript readers' twin is `parseContract` in conformance/src/util/fs.mjs. A reader of another commit parses leniently: an older one
/// holds such a key. The error names no file; [`parse`] does.
pub fn parse_text(text: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
    // The text is JSON, so a string before a colon is a key, and every bracket outside a string opens or closes a value. An array has no
    // keys of its own, only its objects do.
    let mut open: Vec<std::collections::BTreeMap<String, usize>> = Vec::new();
    let (mut at, mut line) = (0, 1);
    while let Some(c) = text[at..].chars().next() {
        match c {
            '{' | '[' => open.push(Default::default()),
            '}' | ']' => drop(open.pop()),
            '\n' => line += 1,
            '"' => {
                let len = string_len(&text[at..]);
                let token = &text[at..at + len];
                at += len;
                if text[at..].trim_start().starts_with(':')
                    && let (Some(keys), Ok(key)) = (open.last_mut(), serde_json::from_str::<String>(token))
                    && let Some(first) = keys.insert(key, line)
                {
                    return Err(format!(
                        "line {line}: the key {token} is already on line {first} of the same object; JSON takes the last one, so the first never counts. Next step: join the two"
                    ));
                }
                continue;
            }
            _ => {}
        }
        at += c.len_utf8();
    }
    Ok(value)
}

/// The length in bytes of the JSON string `text` starts with, its quotes included.
fn string_len(text: &str) -> usize {
    let mut escaped = false;
    for (i, b) in text.bytes().enumerate().skip(1) {
        match b {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => return i + 1,
            _ => {}
        }
    }
    text.len()
}

/// [`parse_text`] of the contract at the repository path `path`, which the error names.
pub fn parse(path: &str, text: &str) -> Result<Value, String> {
    parse_text(text).map_err(|e| format!("{path} is refused: {e}"))
}

/// The contract of `project`, parsed, or why it cannot be (`Err` is the whole explanation).
pub fn load(root: &Path, project: &str) -> Result<Value, String> {
    let path = path_of(root, project);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "{} cannot be read ({e}). Projects: an app under apps/ or one of {}",
            repo_path_of(project),
            ROOT_PROJECTS.join(", ")
        )
    })?;
    parse(&repo_path_of(project), &text)
}

/// The commands of `phase` in a parsed contract: the strings of its array (blank lines dropped by the executor, not here).
pub fn phase_lines(contract: &Value, project: &str, phase: &str) -> Result<Vec<String>, String> {
    let Some(v) = contract.get(phase) else {
        let known: Vec<&str> = phases(contract);
        return Err(format!(
            "{} has no phase `{phase}` (phases: {})",
            repo_path_of(project),
            if known.is_empty() { "none".to_string() } else { known.join(", ") }
        ));
    };
    let Some(items) = v.as_array() else {
        return Err(format!("{}: `{phase}` is not an array of command lines", repo_path_of(project)));
    };
    items
        .iter()
        .map(|i| {
            i.as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("{}: `{phase}` holds a value that is not a string", repo_path_of(project)))
        })
        .collect()
}

/// The names of the phases of a contract: its fields that are arrays of strings (not the app-only lists that are data).
pub fn phases(contract: &Value) -> Vec<&str> {
    contract
        .as_object()
        .map(|o| {
            o.iter()
                .filter(|(k, v)| !DATA_LISTS.contains(&k.as_str()) && v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
                .map(|(k, _)| k.as_str())
                .collect()
        })
        .unwrap_or_default()
}

/// Array-of-strings fields of an app contract that are data for the planner and the harness, not command lists.
pub const DATA_LISTS: [&str; 4] = ["os", "processPatterns", "$comment", NEXTEST_ARGS];

/// The field of a contract that holds the cargo build flags of every nextest run of its Cargo workspace's tests (`["--all-features"]`
/// in `crates`): CI's test leg of the workspace, the push and member gates' `tests <ws>` row (`ci test-cache run`) and `ci run-test`
/// all read it through [`nextest_args`], so the tests are built one way everywhere (ER-62; run-test run 10955 built `crates` without
/// `--all-features` and could not compile a test that needs the `test-seams` feature).
pub const NEXTEST_ARGS: &str = "nextestArgs";

/// The most flags `nextestArgs` holds: a bound on input (a real list has one or two).
const MAX_NEXTEST_ARGS: usize = 16;

/// The contract that names the Cargo workspace `workspace` (repository-relative, `/`-separated) and its folder: the nearest
/// `paddock.ci.json` at or above the workspace folder, when its Cargo workspace (its `cargo` field from its folder, else its folder
/// itself) is that folder. `Ok(None)` when no contract names it (`tools/throttle`); `Err` for a path outside the repository or a contract
/// that cannot be read.
pub fn of_workspace(root: &Path, workspace: &str) -> Result<Option<(String, Value)>, String> {
    let ws = workspace.trim_end_matches('/');
    if ws.is_empty() || ws.starts_with('/') || ws.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return Err(format!(
            "workspace `{workspace}` is not a relative folder of plain names (crates, tools/paddock-dev, apps/<app>)"
        ));
    }
    let parts: Vec<&str> = ws.split('/').collect();
    for n in (1..=parts.len()).rev() {
        let dir = parts[..n].join("/");
        let path = root.join(&dir).join(FILE);
        if !path.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{dir}/{FILE} cannot be read ({e})"))?;
        let contract = parse(&format!("{dir}/{FILE}"), &text)?;
        let cargo = match contract.get("cargo").and_then(Value::as_str) {
            None | Some(".") | Some("") => dir.clone(),
            Some(c) => format!("{dir}/{}", c.trim_end_matches('/')),
        };
        return Ok((cargo == ws).then_some((dir, contract)));
    }
    Ok(None)
}

/// The cargo arguments every nextest run of the tests of the Cargo workspace `workspace` passes besides its selection and profile: the
/// `nextestArgs` of the contract that names it (none when no contract does), and with `with_config` its `nextestConfig` as
/// `--config-file <path>`, relative to the workspace folder (the folder nextest runs in). The one reader of both fields for a test run
/// (ER-22); `ci nextest-args` prints it for the workflows. Each flag is one word that starts with `-` (the line is split on spaces).
pub fn nextest_args(root: &Path, workspace: &str, with_config: bool) -> Result<Vec<String>, String> {
    let Some((dir, contract)) = of_workspace(root, workspace)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    if let Some(v) = contract.get(NEXTEST_ARGS) {
        let items = v
            .as_array()
            .ok_or_else(|| format!("{dir}/{FILE}: `{NEXTEST_ARGS}` is not an array of flags"))?;
        if items.len() > MAX_NEXTEST_ARGS {
            return Err(format!(
                "{dir}/{FILE}: `{NEXTEST_ARGS}` holds {} flags, at most {MAX_NEXTEST_ARGS}",
                items.len()
            ));
        }
        for i in items {
            let flag = i.as_str().filter(|f| is_flag_word(f)).ok_or_else(|| {
                format!("{dir}/{FILE}: `{NEXTEST_ARGS}` holds {i}, not one cargo flag word (`--all-features`, `--features=a,b`)")
            })?;
            out.push(flag.to_string());
        }
    }
    if with_config && let Some(cfg) = contract.get("nextestConfig").and_then(Value::as_str).filter(|c| !c.is_empty()) {
        if !cfg
            .split('/')
            .all(|p| !p.is_empty() && p != ".." && !p.chars().any(char::is_whitespace))
        {
            return Err(format!(
                "{dir}/{FILE}: `nextestConfig` `{cfg}` is not a repository path of plain names"
            ));
        }
        let up = "../".repeat(workspace.trim_end_matches('/').split('/').count());
        out.extend(["--config-file".to_string(), format!("{up}{cfg}")]);
    }
    Ok(out)
}

/// The text a workflow script splices the flags of [`nextest_args`] with (`ci nextest-args` read into the array `nextest_args`): a reader of
/// the workflow's text (the crate-coverage query) puts the flags in its place with [`expand_nextest_args`].
pub const NEXTEST_ARGS_SPLICE: &str = "${nextest_args[@]+\"${nextest_args[@]}\"}";

/// `line` of a workflow script that runs in the Cargo workspace `workspace`, with [`NEXTEST_ARGS_SPLICE`] replaced by that workspace's
/// [`nextest_args`] (without the config file): what the command runs with on the runner. A line without the splice is returned as it is.
pub fn expand_nextest_args(root: &Path, workspace: &str, line: &str) -> Result<String, String> {
    if !line.contains(NEXTEST_ARGS_SPLICE) {
        return Ok(line.to_string());
    }
    let flags = nextest_args(root, workspace, false)?;
    Ok(line
        .replace(NEXTEST_ARGS_SPLICE, &flags.join(" "))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" "))
}

/// One flag word: starts with `-`, then letters, digits and `-_=,.:/`, no space or shell character.
fn is_flag_word(f: &str) -> bool {
    f.len() > 1 && f.len() <= 200 && f.starts_with('-') && f.chars().all(|c| c.is_ascii_alphanumeric() || "-_=,.:/".contains(c))
}

/// The arguments after `node` of the conformance command Paddock runs on itself, from `conformance/paddock.ci.json`'s
/// `conformance` object: `conformance/bin/paddock-conformance.mjs --app <app> --root <root> --only <ids> [--strict <ids>]`.
pub fn conformance_args(contract: &Value) -> Result<Vec<String>, String> {
    let c = contract
        .get("conformance")
        .and_then(Value::as_object)
        .ok_or("conformance/paddock.ci.json has no `conformance` object")?;
    let text = |k: &str| {
        c.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("conformance/paddock.ci.json: `conformance.{k}` is not a non-empty string"))
    };
    let ids = |k: &str| -> Result<Vec<String>, String> {
        c.get(k)
            .and_then(Value::as_array)
            .ok_or_else(|| format!("conformance/paddock.ci.json: `conformance.{k}` is not an array of check ids"))?
            .iter()
            .map(|i| {
                i.as_str()
                    .filter(|s| !s.is_empty() && !s.contains(',') && !s.contains(char::is_whitespace))
                    .map(str::to_string)
                    .ok_or_else(|| format!("conformance/paddock.ci.json: `conformance.{k}` holds an invalid check id"))
            })
            .collect()
    };
    let only = ids("only")?;
    if only.is_empty() {
        return Err("conformance/paddock.ci.json: `conformance.only` is empty (no check would run: ER-33)".into());
    }
    let rust: Vec<String> = if c.contains_key("rust") { ids("rust")? } else { Vec::new() };
    let mut strict = ids("strict")?;
    if let Some(lost) = strict.iter().find(|s| !only.contains(s) && !rust.contains(s)) {
        return Err(format!(
            "conformance/paddock.ci.json: `conformance.strict` names {lost}, which is in neither `conformance.only` nor `conformance.rust` (it would run nowhere strictly)"
        ));
    }
    // A strict id that only the Rust host runs goes to the Rust host (`conformance_rust_args`), not to the JavaScript one.
    strict.retain(|s| only.contains(s));
    let mut args = vec![
        "conformance/bin/paddock-conformance.mjs".to_string(),
        "--app".into(),
        text("app")?.into(),
        "--root".into(),
        text("root")?.into(),
        "--only".into(),
        only.join(","),
    ];
    if !strict.is_empty() {
        args.push("--strict".into());
        args.push(strict.join(","));
    }
    Ok(args)
}

/// The arguments after `./dev conformance` of the checks the Rust host runs on Paddock itself (pair P3, ADR 0022 amendment
/// 2026-11-19): `--app <app> --root <root> --only <ids>` with the ids of `conformance.rust`. The list is the checks that have no
/// JavaScript module any more; one in `conformance.only` as well would run in both hosts, so that is an error, and an empty list is
/// one too (no check would run: ER-33).
pub fn conformance_rust_args(contract: &Value) -> Result<Vec<String>, String> {
    let js = conformance_args(contract)?;
    let c = &contract["conformance"];
    let ids: Vec<String> = c
        .get("rust")
        .and_then(Value::as_array)
        .ok_or("conformance/paddock.ci.json: `conformance.rust` is not an array of check ids")?
        .iter()
        .map(|i| {
            i.as_str()
                .filter(|s| !s.is_empty() && !s.contains(',') && !s.contains(char::is_whitespace))
                .map(str::to_string)
                .ok_or("conformance/paddock.ci.json: `conformance.rust` holds an invalid check id")
        })
        .collect::<Result<_, _>>()?;
    if ids.is_empty() {
        return Err("conformance/paddock.ci.json: `conformance.rust` is empty (no check would run on the Rust host: ER-33)".into());
    }
    let only = js
        .iter()
        .position(|a| a == "--only")
        .and_then(|i| js.get(i + 1))
        .map_or("", String::as_str);
    if let Some(both) = ids.iter().find(|id| only.split(',').any(|o| o == id.as_str())) {
        return Err(format!(
            "conformance/paddock.ci.json: {both} is in `conformance.only` and in `conformance.rust`: it would run in both hosts"
        ));
    }
    let text = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let strict: Vec<String> = c
        .get("strict")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| ids.iter().any(|i| i == s))
        .map(str::to_string)
        .collect();
    let mut args = vec![
        "--app".to_string(),
        text("app"),
        "--root".into(),
        text("root"),
        "--only".into(),
        ids.join(","),
    ];
    if !strict.is_empty() {
        args.push("--strict".into());
        args.push(strict.join(","));
    }
    Ok(args)
}

/// `args` (a conformance command line) without the `skipped` check ids in `--only` and `--strict`; `None` when no check is left in
/// `--only` (a line without `--only` runs every check, so the caller runs nothing instead). The nightly tier's one edit of a line.
pub fn drop_checks(args: &[String], skipped: &std::collections::BTreeSet<String>) -> Option<Vec<String>> {
    let mut out = args.to_vec();
    let mut left = true;
    for (i, a) in args.iter().enumerate() {
        if a != "--only" && a != "--strict" {
            continue;
        }
        let Some(ids) = args.get(i + 1) else { continue };
        let kept: Vec<&str> = ids.split(',').filter(|id| !skipped.contains(*id)).collect();
        if a == "--only" {
            left = !kept.is_empty();
        }
        out[i + 1] = kept.join(",");
    }
    // A `--strict` left empty goes with its flag.
    if let Some(i) = out.iter().position(|a| a == "--strict")
        && out.get(i + 1).is_some_and(|v| v.is_empty())
    {
        out.drain(i..=i + 1);
    }
    left.then_some(out)
}

/// [`conformance_rust_args`] read from the repository at `root`.
pub fn conformance_rust_args_at(root: &Path) -> Result<Vec<String>, String> {
    conformance_rust_args(&load(root, "conformance")?)
}

/// [`conformance_args`] read from the repository at `root`.
pub fn conformance_args_at(root: &Path) -> Result<Vec<String>, String> {
    conformance_args(&load(root, "conformance")?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_phase_is_an_array_of_strings_and_data_lists_are_not_phases() {
        let c = json!({"os": ["a"], "prepare": ["x"], "cargo": ".", "checks": [], "bad": [1]});
        assert_eq!(phases(&c), vec!["prepare", "checks"]);
        assert_eq!(phase_lines(&c, "p", "prepare").unwrap(), vec!["x"]);
        assert!(phase_lines(&c, "p", "nope").unwrap_err().contains("phases: prepare, checks"));
        assert!(phase_lines(&c, "p", "cargo").unwrap_err().contains("not an array"));
        assert!(phase_lines(&c, "p", "bad").unwrap_err().contains("not a string"));
    }

    #[test]
    fn dropping_a_check_leaves_the_rest_of_the_line_and_never_an_empty_list() {
        let args: Vec<String> = "x.mjs --app paddock --only C23,C30,C71 --strict C30,C36"
            .split(' ')
            .map(String::from)
            .collect();
        let skipped: std::collections::BTreeSet<String> = ["C30".to_string(), "C71".to_string()].into();
        assert_eq!(
            drop_checks(&args, &skipped).unwrap().join(" "),
            "x.mjs --app paddock --only C23 --strict C36"
        );
        let all: std::collections::BTreeSet<String> = ["C23", "C30", "C71"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            drop_checks(&args, &all),
            None,
            "no check left: the caller runs nothing, never a line that runs every check"
        );
        let strict_only: Vec<String> = "x.mjs --only C23,C30 --strict C30".split(' ').map(String::from).collect();
        assert_eq!(
            drop_checks(&strict_only, &["C30".to_string()].into()).unwrap().join(" "),
            "x.mjs --only C23"
        );
    }

    #[test]
    fn the_conformance_arguments_are_built_from_the_fields() {
        let c = json!({"conformance": {"app": "paddock", "root": ".", "only": ["C06", "C14", "C36"], "strict": ["C36"]}});
        assert_eq!(
            conformance_args(&c).unwrap().join(" "),
            "conformance/bin/paddock-conformance.mjs --app paddock --root . --only C06,C14,C36 --strict C36"
        );
        let no_strict = json!({"conformance": {"app": "p", "root": ".", "only": ["C06"], "strict": []}});
        assert!(!conformance_args(&no_strict).unwrap().contains(&"--strict".to_string()));
    }

    #[test]
    fn the_rust_hosts_arguments_come_from_the_rust_list_and_never_overlap_the_javascript_one() {
        let c = json!({"conformance": {"app": "paddock", "root": ".", "only": ["C06", "C14"], "strict": [], "rust": ["C39", "C53"]}});
        assert_eq!(
            conformance_rust_args(&c).unwrap().join(" "),
            "--app paddock --root . --only C39,C53"
        );
        let both = json!({"conformance": {"app": "p", "root": ".", "only": ["C06", "C39"], "strict": [], "rust": ["C39"]}});
        assert!(
            conformance_rust_args(&both)
                .unwrap_err()
                .contains("C39 is in `conformance.only` and in `conformance.rust`")
        );
        let none = json!({"conformance": {"app": "p", "root": ".", "only": ["C06"], "strict": [], "rust": []}});
        assert!(conformance_rust_args(&none).unwrap_err().contains("ER-33"));
        let missing = json!({"conformance": {"app": "p", "root": ".", "only": ["C06"], "strict": []}});
        assert!(conformance_rust_args(&missing).is_err());
        let comma = json!({"conformance": {"app": "p", "root": ".", "only": ["C06"], "strict": [], "rust": ["C39,C53"]}});
        assert!(conformance_rust_args(&comma).unwrap_err().contains("invalid check id"));
    }

    #[test]
    fn a_strict_id_goes_to_the_host_that_runs_it_and_one_in_neither_list_is_an_error() {
        let c = json!({"conformance": {"app": "p", "root": ".", "only": ["C06", "C36"], "strict": ["C36", "C39"], "rust": ["C39", "C53"]}});
        assert_eq!(
            conformance_args(&c).unwrap().join(" "),
            "conformance/bin/paddock-conformance.mjs --app p --root . --only C06,C36 --strict C36"
        );
        assert_eq!(
            conformance_rust_args(&c).unwrap().join(" "),
            "--app p --root . --only C39,C53 --strict C39"
        );
        let lost = json!({"conformance": {"app": "p", "root": ".", "only": ["C06"], "strict": ["C99"], "rust": ["C39"]}});
        assert!(conformance_args(&lost).unwrap_err().contains("C99, which is in neither"));
        assert!(conformance_rust_args(&lost).unwrap_err().contains("C99, which is in neither"));
    }

    #[test]
    fn an_empty_or_malformed_conformance_list_is_an_error_never_a_pass() {
        let empty = json!({"conformance": {"app": "p", "root": ".", "only": [], "strict": []}});
        assert!(conformance_args(&empty).unwrap_err().contains("ER-33"));
        assert!(conformance_args(&json!({})).is_err());
        let comma = json!({"conformance": {"app": "p", "root": ".", "only": ["C06,C14"], "strict": []}});
        assert!(conformance_args(&comma).unwrap_err().contains("invalid check id"));
    }

    #[test]
    fn root_projects_and_apps_have_their_own_paths() {
        assert_eq!(repo_path_of("ui"), "ui/paddock.ci.json");
        assert_eq!(repo_path_of("dyno"), "apps/dyno/paddock.ci.json");
    }
}
