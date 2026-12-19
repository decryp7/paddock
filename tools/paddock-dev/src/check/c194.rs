//! C194: a `./dev` call never has its stderr thrown away (user decision 394, 2026-12-13; ER-27, ER-33, rule 116). ER-21 class: **a step
//! started `./dev` with `2>/dev/null`, so when the tool had to build itself (59 s on the Mac and 158 s on Windows in run 10233, the build-jobs
//! step) or failed, the log said nothing**. The second hidden build of the tool after the first-`./dev` build of 175 to 245 s that WP-C found.
//! C191 (rule 116) already finds a discard on a command whose status or output *decides* something; this one is the narrower, stricter
//! rule for the one command that can build itself: any call of the tool, deciding or not, keeps its stderr in the log.
//!
//! Read with tree-sitter-bash (the reader of C191, ER-22, ER-42): the `.sh` and `.bash` files under `conformance/ci`, and the `run:` scripts of
//! the YAML files under `.gitea/` (`${{ .. }}` made one word first). A **redirect that discards stderr** is `2>/dev/null`, `2>>/dev/null`,
//! `&>/dev/null`, `&>>/dev/null` or `2>&-`. A **call of the tool** is a command whose word, or the word after `bash`, `sh`, `exec`, `env`,
//! `command`, `time`, `nice` and their options, is `./dev`, `dev`, a path ending in `/dev` or `/paddock-dev`, `paddock-dev`, `dev_tool`, `$PADDOCK_DEV`
//! (any spelling of that variable) or the `"${dev[@]}"` array the cache script builds. A finding is such a redirect on such a call, alone or on a
//! `{ ...; }` or `( ... )` group that holds one. `./dev ... >/dev/null` (stdout only) and a stderr redirect to a file or to `&1` are fine.
//!
//! No waiver and no baseline (ER-46): it lands at zero findings (decision 375), and the next call that must stay quiet is written without
//! the tool or logs why. **Blind spots, by design (lexical):** a call through a variable the check does not know (`"$bin" self hash`), through
//! `xargs`, `eval` or a here-document, and a function that wraps the tool (`dev_tool` is named, others are not). A finding is a place to read.
//! Rust host only.

use super::c191::{RunScript, command_of, host_of, run_scripts, text_of, walk};
use super::finding::Finding;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use tree_sitter::{Node, Parser};

/// The rule field: docs/rules.md rule 116 (its text names this check).
const RULE: u32 = 116;

const MESSAGE: &str =
    "a `./dev` call throws its stderr away: when the tool has to build itself here, or fails, the log says nothing (ER-27)";
const FIX: &str = "Drop the redirect so the tool's own lines reach the log. If only stdout is wanted use `>/dev/null`; if the stderr is read, capture it in a file or variable and print its tail with the failure (conformance/ci/dev-tool-cache.sh does).";

/// Commands that start another command: the word after them (and their options) is the program.
const WRAPPERS: [&str; 7] = ["bash", "sh", "exec", "env", "command", "time", "nice"];

fn unquote(w: &str) -> &str {
    w.trim_matches(|c| c == '"' || c == '\'')
}

/// Whether `word` names the tool.
fn is_tool(word: &str) -> bool {
    let w = unquote(word);
    w == "dev"
        || w == "paddock-dev"
        || w == "dev_tool"
        || w.ends_with("/dev")
        || w.ends_with("/paddock-dev")
        || w.starts_with("${dev[@]")
        || w == "$dev"
        || w.contains("PADDOCK_DEV}")
        || w.contains("$PADDOCK_DEV") && !w.contains("PADDOCK_DEV_")
}

/// Whether the command (a `command` node) starts the tool.
fn calls_tool(command: Node, src: &str) -> bool {
    let Some(name) = command.child_by_field_name("name").map(|n| text_of(n, src)) else {
        return false;
    };
    if is_tool(name) {
        return true;
    }
    if !WRAPPERS.contains(&unquote(name)) {
        return false;
    }
    let mut cursor = command.walk();
    let first = command
        .children_by_field_name("argument", &mut cursor)
        .map(|a| text_of(a, src))
        .find(|a| !a.starts_with('-') && !a.contains('='));
    first.is_some_and(is_tool)
}

/// Every `command` node of `n`, `n` included.
fn commands<'t>(n: Node<'t>, out: &mut Vec<Node<'t>>) {
    if n.kind() == "command" {
        out.push(n);
    }
    let mut cursor = n.walk();
    for c in n.children(&mut cursor) {
        commands(c, out);
    }
}

/// Whether the redirect throws stderr away: `2>/dev/null`, `2>>/dev/null`, `&>/dev/null`, `&>>/dev/null`, `2>&-`.
fn discards_stderr(redirect: Node, src: &str) -> bool {
    // `2>&-` closes stderr; the grammar gives it no destination field, so it is read from the node's own text.
    if text_of(redirect, src).split_whitespace().collect::<String>() == "2>&-" {
        return true;
    }
    let Some(dest) = redirect.child_by_field_name("destination").map(|d| text_of(d, src)) else {
        return false;
    };
    let descriptor = redirect.child_by_field_name("descriptor").map(|d| text_of(d, src));
    let mut operator = None;
    let mut cursor = redirect.walk();
    for c in redirect.children(&mut cursor) {
        if !c.is_named() {
            operator = Some(text_of(c, src));
            break;
        }
    }
    matches!(
        (descriptor, operator, dest),
        (Some("2"), Some(">" | ">>"), "/dev/null") | (None, Some("&>" | "&>>"), "/dev/null")
    )
}

/// What one shell script holds.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Scan {
    /// 1-based lines of the discarding redirects on a call of the tool, sorted.
    pub sites: Vec<usize>,
    /// Whether the parser found a syntax error: those regions are read line by line instead.
    pub unparsed: bool,
}

/// The sites of one shell script.
pub fn scan_shell(script: &str) -> Scan {
    let mut scan = Scan::default();
    let mut parser = Parser::new();
    if parser.set_language(&tree_sitter_bash::LANGUAGE.into()).is_err() {
        scan.unparsed = true;
        return scan;
    }
    let Some(tree) = parser.parse(script, None) else {
        scan.unparsed = true;
        return scan;
    };
    let root = tree.root_node();
    scan.unparsed = root.has_error();
    let mut found = Vec::new();
    walk(root, &mut found);
    for n in found.iter().filter(|n| n.kind() == "file_redirect") {
        if !discards_stderr(*n, script) {
            continue;
        }
        let Some(host) = host_of(*n) else { continue };
        let mut calls = Vec::new();
        commands(command_of(host), &mut calls);
        if calls.iter().any(|c| calls_tool(*c, script)) {
            scan.sites.push(n.start_position().row + 1);
        }
    }
    // A region the grammar could not read (bash extglob such as `+(...)` in job-isolation.sh) is read line by line: a word that names the tool
    // and a discarding redirect on one line is a site, so a script the parser only half reads is still looked at (ER-33).
    let mut errors = Vec::new();
    error_regions(root, &mut errors);
    let lines: Vec<&str> = script.split('\n').collect();
    for (first, last) in errors {
        for (row, raw) in lines.iter().enumerate().skip(first).take(last + 1 - first) {
            let line = raw.split('#').next().unwrap_or("");
            let discards =
                line.contains("2>/dev/null") || line.contains("2>>/dev/null") || line.contains("&>/dev/null") || line.contains("2>&-");
            if discards && line.split_whitespace().any(is_tool) {
                scan.sites.push(row + 1);
            }
        }
    }
    scan.sites.sort_unstable();
    scan.sites.dedup();
    scan
}

/// The first and last row of every region the parser marked as an error.
fn error_regions(n: Node, out: &mut Vec<(usize, usize)>) {
    if n.kind() == "ERROR" {
        out.push((n.start_position().row, n.end_position().row));
        return;
    }
    let mut cursor = n.walk();
    for c in n.children(&mut cursor) {
        error_regions(c, out);
    }
}

fn shell_file(rel: &str) -> bool {
    (rel.ends_with(".sh") || rel.ends_with(".bash")) && rel.starts_with("conformance/ci/") && !rel.split('/').any(|s| s == "node_modules")
}

fn yaml_file(rel: &str) -> bool {
    rel.starts_with(".gitea/") && (rel.ends_with(".yml") || rel.ends_with(".yaml"))
}

/// The findings of one shell text whose first line is line `first` of its file.
fn shell_findings(file: &str, text: &str, first: usize, out: &mut Vec<Finding>) {
    if !text.contains("2>") && !text.contains("&>") {
        return;
    }
    let scan = scan_shell(text);
    for l in &scan.sites {
        out.push(Finding::error("C194", RULE, file, l + first - 1, MESSAGE, FIX));
    }
}

/// The check.
pub struct C194;

impl Check for C194 {
    fn id(&self) -> &'static str {
        "C194"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a ./dev call in CI keeps its stderr: a hidden build or failure of the tool leaves a line in the log (decision 394)"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::Gate
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn control(&self) -> Control {
        let flagged = "#!/usr/bin/env bash\nbash ./dev ci host-tools X 2>/dev/null\nout=$(\"$PADDOCK_DEV\" ci host-tools 2>/dev/null) || out=\n\"${dev[@]}\" --wrapper-hash 2>/dev/null | sed -n 1p\ndev_tool --print-binary &>/dev/null\n{ ./dev ci x; } 2>&-\n";
        let allowed = "#!/usr/bin/env bash\n./dev ci host-tools >/dev/null\n./dev ci host-tools 2>\"$log\"\n./dev ci host-tools 2>&1\nrm -f x 2>/dev/null\ndf -P / 2>/dev/null\nPADDOCK_DEV_DOWNLOAD=0 ./dev ci host-tools\ngrep -q x y 2>/dev/null\n";
        let workflow = "name: x\njobs:\n  a:\n    steps:\n      - name: s\n        run: |\n          echo ok\n          ./dev gen check 2>/dev/null\n          echo ${{ github.sha }}\n          ./dev ci run\n";
        Control {
            files: vec![
                ("conformance/ci/flagged.sh", flagged),
                ("conformance/ci/allowed.sh", allowed),
                (".gitea/workflows/w.yml", workflow),
                ("scripts/outside.sh", "./dev ci x 2>/dev/null\n"),
            ],
            expect: vec![
                (".gitea/workflows/w.yml", 8),
                ("conformance/ci/flagged.sh", 2),
                ("conformance/ci/flagged.sh", 3),
                ("conformance/ci/flagged.sh", 4),
                ("conformance/ci/flagged.sh", 5),
                ("conformance/ci/flagged.sh", 6),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter() {
            let (shell, yaml) = (shell_file(f), yaml_file(f));
            if !(shell || yaml) {
                continue;
            }
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            if shell {
                shell_findings(f, &text, 1, &mut findings);
            } else {
                match run_scripts(&text) {
                    Some(scripts) => {
                        for RunScript { text, first_line } in scripts {
                            shell_findings(f, &text, first_line, &mut findings);
                        }
                    }
                    None => findings.push(Finding::error(
                        "C194",
                        RULE,
                        f,
                        1,
                        "not measured: the YAML does not parse, so its run steps were not read",
                        "Fix the YAML.",
                    )),
                }
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: probes > 0 || ctx.is_in_memory(),
                detail: format!("{probes} shell and workflow files read"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sites(s: &str) -> Vec<usize> {
        scan_shell(s).sites
    }

    #[test]
    fn a_discard_on_a_call_of_the_tool_is_a_site_in_every_spelling() {
        assert_eq!(sites("./dev ci host-tools 2>/dev/null\n"), vec![1], "./dev");
        assert_eq!(sites("bash ./dev ci host-tools 2>/dev/null\n"), vec![1], "bash ./dev");
        assert_eq!(
            sites("bash \"$root/dev\" ci host-tools 2>/dev/null\n"),
            vec![1],
            "a path ending in /dev"
        );
        assert_eq!(sites("\"$PADDOCK_DEV\" ci host-tools 2>/dev/null\n"), vec![1], "the pinned tool");
        assert_eq!(sites("${PADDOCK_DEV} ci host-tools 2>/dev/null\n"), vec![1], "the braced variable");
        assert_eq!(
            sites("\"${dev[@]}\" --wrapper-hash 2>/dev/null\n"),
            vec![1],
            "the cache script's array"
        );
        assert_eq!(
            sites("dev_tool --print-binary 2>/dev/null\n"),
            vec![1],
            "the isolation script's function"
        );
        assert_eq!(sites("env A=1 ./dev ci x 2>/dev/null\n"), vec![1], "behind env");
        assert_eq!(sites("./dev ci x 2>>/dev/null\n"), vec![1], "append");
        assert_eq!(sites("./dev ci x &>/dev/null\n"), vec![1], "both streams");
        assert_eq!(sites("./dev ci x 2>&-\n"), vec![1], "closed");
        assert_eq!(sites("x=$(./dev ci x 2>/dev/null) || x=\n"), vec![1], "substitution");
        assert_eq!(sites("./dev ci x 2>/dev/null | head -1\n"), vec![1], "pipeline");
        assert_eq!(sites("{ ./dev ci x; } 2>/dev/null\n"), vec![1], "a group");
        assert_eq!(sites("( cd x && ./dev ci y ) 2>/dev/null\n"), vec![1], "a subshell");
    }

    #[test]
    fn what_keeps_the_stderr_or_is_not_the_tool_is_no_site() {
        assert!(sites("./dev ci x >/dev/null\n").is_empty(), "stdout only");
        assert!(sites("./dev ci x 2>\"$log\"\n").is_empty(), "stderr to a file");
        assert!(sites("./dev ci x 2>&1\n").is_empty(), "stderr to stdout");
        assert!(sites("rm -f x 2>/dev/null\n").is_empty(), "another command");
        assert!(sites("git rev-parse x 2>/dev/null\n").is_empty());
        assert!(
            sites("PADDOCK_DEV_DOWNLOAD=0 grep x y 2>/dev/null\n").is_empty(),
            "a variable that only starts with PADDOCK_DEV"
        );
        assert!(sites("echo ./dev 2>/dev/null\n").is_empty(), "an argument that is not run");
        assert!(sites("# ./dev ci x 2>/dev/null\n").is_empty(), "a comment");
    }

    #[test]
    fn a_region_the_grammar_cannot_read_is_scanned_by_line() {
        let script =
            "x() {\n  if [[ \"$a\" == *@(/|\\])\"$s\"+([A-Za-z0-9._-])- ]]; then return 0; fi\n  dev_tool --print-binary 2>/dev/null\n}\n";
        let scan = scan_shell(script);
        assert!(scan.unparsed, "the extglob is outside the grammar");
        assert_eq!(scan.sites, vec![3]);
        assert!(scan_shell("if [[ x == +(a) ]]; then :; fi\n./dev ci x\n").sites.is_empty());
    }
}
