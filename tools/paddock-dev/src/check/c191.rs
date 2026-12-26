//! C191: a probe whose failure cannot reach the log (user decision 291, 2026-12-06; ER-27, ER-33, ER-41, ER-42; rule
//! 116). ER-21 class: **a command whose status or output decides something ran with its stderr thrown away, or a
//! `Command` result was read without its exit status, so when it failed the log said nothing**. Instances fixed by
//! `fix/probe-exit-status-logged`: `df`, `id -u`, the `cargo-nextest --version` probe and the boot-volume probes (a failed `df` read as "disk
//! full", an `id` that could not run as "not root"). That branch added the shared wording `ci_tool::probe_failure` and the shell function
//! `probe` (conformance/ci/boot-volume.sh); this check finds the next one.
//!
//! **Shell** (the tree-sitter-bash reader of `repo_model/comment_only.rs`, never a regex, ER-42): the `.sh` and `.bash` files under
//! `conformance/ci`, `conformance/release` and `scripts/`, and the `run:` scripts of the YAML files under `.gitea/` (a `${{ .. }}`
//! expression is made one word first). A redirect that discards stderr (`2>/dev/null`, `2>>/dev/null`, `&>/dev/null`) on a command whose
//! status or output decides something is a finding: the command is
//! - the condition of an `if`, `elif`, `while` or `until` (negated or not),
//! - an operand of `&&` or `||` (but `cmd 2>/dev/null || true` and `|| :` only swallow, they decide nothing),
//! - inside `$(..)`, a backtick substitution or `<(..)`,
//! - an element of a pipeline, or
//! - followed by a statement that reads `$?`.
//!
//! A bare `rm -f x 2>/dev/null` decides nothing and is no finding. `command -v` is not one either: its status is the whole answer and it
//! writes nothing to stderr. The body of a function named `probe` is the shared mechanism itself.
//!
//! **Rust** (syn), in `tools/` and `crates/` outside test code (a `tests` folder, `tests.rs`, `*_tests.rs`, `#[test]`, `#[cfg(test)]`): in one
//! function, an `.output()` call whose result is read for `.stdout` or `.stderr` and never for `.status`, an `.output()` or `.status()`
//! consumed by `.ok()` or `.is_ok()`, and `let _ =` on an `.output()` or `.status()`. A function that names `probe_failure` goes through the
//! shared wording and is not a finding.
//!
//! **Waiver:** `# probe-quiet: <reason>` (shell) or `// probe-quiet: <reason>` (Rust), on the line of the site, on the comment lines directly
//! above it or above the statement that holds it. A waiver with no reason waives nothing and is a finding itself.
//!
//! **Blind spots, by design (a lexical check):** a `set -e` script whose bare command fails without a word; a status read in another
//! function; an `.output()` passed whole to a helper; a receiver that is not `std::process::Command` but has an `.output()` method; a script
//! run through a here-document or `eval`. A finding is a place to read, not a proof.
//!
//! **Blocking (mode gate; ER-41)** since its first green run on the real tree (first green run: the CI run of the train that lands this, recorded at landing), branch chore/gates-review-deadline-c: 64 sites
//! (decision 291 landed it with 69 warnings) fixed or waived with a reason; `./dev conformance --only C191` found none. It was report-only
//! until then (register entry removed from docs/gates.toml). Lists only shrink (ER-46): no baseline; the waivers are in the source, with their reasons.
//! Rust host only.

use super::finding::Finding;
use super::lex::rust::comments;
use super::record::Precondition;
use super::util::test_code::only_tests;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use paddock_repo_graph::model::os::is_test_file;
use syn::spanned::Spanned;
use syn::visit::Visit;
use tree_sitter::{Node, Parser};

/// The rule field: docs/rules.md rule 116.
const RULE: u32 = 116;

/// The waiver word, after the comment sign.
const MARK: &str = "probe-quiet:";

const SHELL_MESSAGE: &str =
    "rule 116: this command's status or output decides something and its stderr goes to /dev/null, so when it fails the log says nothing";
const SHELL_FIX: &str = "Run it through `probe <what> <command>` (conformance/ci/boot-volume.sh: it logs how the command ended and its last stderr lines), or add `# probe-quiet: <reason>` on or above the line.";
const RUST_MESSAGE: &str = "rule 116: the exit status of this Command is dropped, so when it fails the log says nothing";
const RUST_FIX: &str = "Read the status and log its failure through `ci_tool::probe_failure(what, &ran)`, or add `// probe-quiet: <reason>` on or above the line.";
const EMPTY_WAIVER: &str = "rule 116: a `probe-quiet` waiver with no reason waives nothing";
const EMPTY_WAIVER_FIX: &str = "Write why the failure of this command may stay unlogged after the colon, or delete the waiver and log it.";

// ---------------------------------------------------------------------------------------------------------------------------------
// Shell
// ---------------------------------------------------------------------------------------------------------------------------------

/// What one shell script holds.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ShellScan {
    /// 1-based lines of the discarded-stderr redirects that decide something and carry no waiver, sorted.
    pub sites: Vec<usize>,
    /// 1-based lines of the waivers with no reason, sorted.
    pub empty_waivers: Vec<usize>,
    /// Whether the parser found a syntax error: a site inside it may be missed.
    pub unparsed: bool,
}

/// A comment of the script that is a waiver.
struct Waiver {
    row: usize,
    /// The comment is the first thing on its line (it can cover the line below).
    alone: bool,
}

pub(super) fn text_of<'a>(n: Node, src: &'a str) -> &'a str {
    &src[n.start_byte()..n.end_byte()]
}

/// Whether the redirect throws stderr away: `2>/dev/null`, `2>>/dev/null`, `&>/dev/null`, `&>>/dev/null`.
fn discards_stderr(redirect: Node, src: &str) -> bool {
    let Some(dest) = redirect.child_by_field_name("destination") else {
        return false;
    };
    if text_of(dest, src) != "/dev/null" {
        return false;
    }
    let descriptor = redirect.child_by_field_name("descriptor").map(|d| text_of(d, src));
    let mut operator = None;
    let mut cursor = redirect.walk();
    for c in redirect.children(&mut cursor) {
        if !c.is_named() {
            operator = Some(text_of(c, src));
            break;
        }
    }
    matches!((descriptor, operator), (Some("2"), Some(">" | ">>")) | (None, Some("&>" | "&>>")))
}

/// The statement a redirect belongs to: its `command`, or the `redirected_statement` around a compound one.
pub(super) fn host_of(redirect: Node) -> Option<Node> {
    let p = redirect.parent()?;
    matches!(p.kind(), "command" | "redirected_statement").then_some(p)
}

/// The command a host runs (its body for a `redirected_statement`).
pub(super) fn command_of(host: Node) -> Node {
    if host.kind() == "redirected_statement"
        && let Some(b) = host.child_by_field_name("body")
    {
        return b;
    }
    host
}

/// `command -v x`: its status is the whole answer.
fn is_command_v(host: Node, src: &str) -> bool {
    let c = command_of(host);
    if c.kind() != "command" {
        return false;
    }
    let name = c.child_by_field_name("name").map(|n| text_of(n, src));
    if name != Some("command") {
        return false;
    }
    let mut cursor = c.walk();
    c.children_by_field_name("argument", &mut cursor)
        .any(|a| matches!(text_of(a, src), "-v" | "-V"))
}

/// Whether `node` lies inside the `condition` of `parent`.
fn in_condition(parent: Node, node: Node) -> bool {
    let mut cursor = parent.walk();
    parent
        .children_by_field_name("condition", &mut cursor)
        .any(|c| c.start_byte() <= node.start_byte() && node.end_byte() <= c.end_byte())
}

/// Whether a statement of `top`'s sequence right after it reads `$?`.
fn next_reads_status(top: Node, src: &str) -> bool {
    let mut next = top.next_named_sibling();
    while let Some(n) = next {
        if n.kind() != "comment" {
            return reads_question_mark(n, src);
        }
        next = n.next_named_sibling();
    }
    false
}

fn reads_question_mark(n: Node, src: &str) -> bool {
    if n.kind() == "special_variable_name" && text_of(n, src) == "?" {
        return true;
    }
    let mut cursor = n.walk();
    n.children(&mut cursor).any(|c| reads_question_mark(c, src))
}

/// Whether the status or output of `host` decides something where it stands.
fn decides(host: Node, src: &str) -> bool {
    let mut node = host;
    loop {
        let Some(parent) = node.parent() else {
            return false;
        };
        match parent.kind() {
            "pipeline" | "command_substitution" | "process_substitution" => return true,
            "negated_command" | "redirected_statement" => {}
            "list" => {
                let other = {
                    let mut cursor = parent.walk();
                    let named: Vec<Node> = parent.named_children(&mut cursor).collect();
                    named.into_iter().find(|c| c.id() != node.id())
                };
                let or = {
                    let mut cursor = parent.walk();
                    let op = parent.children(&mut cursor).find(|c| !c.is_named()).map(|c| text_of(c, src));
                    op == Some("||")
                };
                let swallows = or && other.is_some_and(|o| matches!(text_of(o, src).trim(), "true" | ":"));
                return !swallows;
            }
            "if_statement" | "elif_clause" | "while_statement" => return in_condition(parent, node),
            _ => return next_reads_status(node, src),
        }
        node = parent;
    }
}

/// Whether `node` is inside the definition of the shared function `probe`.
fn in_probe_function(node: Node, src: &str) -> bool {
    let mut n = node;
    while let Some(p) = n.parent() {
        if p.kind() == "function_definition" && p.child_by_field_name("name").is_some_and(|name| text_of(name, src) == "probe") {
            return true;
        }
        n = p;
    }
    false
}

pub(super) fn walk<'t>(node: Node<'t>, out: &mut Vec<Node<'t>>) {
    if node.kind() == "file_redirect" || node.kind() == "comment" {
        out.push(node);
    }
    let mut cursor = node.walk();
    for c in node.children(&mut cursor) {
        walk(c, out);
    }
}

/// The sites of one shell script: the discarded-stderr redirects of a command that decides something, with the waivers applied.
pub fn scan_shell(script: &str) -> ShellScan {
    let mut parser = Parser::new();
    let mut scan = ShellScan::default();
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
    let lines: Vec<&str> = script.split('\n').collect();
    let mut found = Vec::new();
    walk(root, &mut found);
    let mut waivers: Vec<Waiver> = Vec::new();
    for n in found.iter().filter(|n| n.kind() == "comment") {
        let body = text_of(*n, script).trim_start_matches('#').trim_start();
        let Some(reason) = body.strip_prefix(MARK) else {
            continue;
        };
        let row = n.start_position().row;
        if reason.trim().is_empty() {
            scan.empty_waivers.push(row + 1);
            continue;
        }
        let before = lines.get(row).map_or("", |l| &l[..n.start_position().column.min(l.len())]);
        waivers.push(Waiver {
            row,
            alone: before.trim().is_empty(),
        });
    }
    for n in found.iter().filter(|n| n.kind() == "file_redirect") {
        if !discards_stderr(*n, script) {
            continue;
        }
        let Some(host) = host_of(*n) else { continue };
        if is_command_v(host, script) || in_probe_function(host, script) || !decides(host, script) {
            continue;
        }
        let (first, last) = (host.start_position().row, host.end_position().row);
        let waived = waivers
            .iter()
            .any(|w| (first..=last).contains(&w.row) || (w.alone && first > 0 && w.row + 1 == first));
        if !waived {
            scan.sites.push(n.start_position().row + 1);
        }
    }
    scan.sites.sort_unstable();
    scan.sites.dedup();
    scan.empty_waivers.sort_unstable();
    scan
}

/// One `run:` script of a workflow or action.
#[derive(Debug, PartialEq, Eq)]
pub struct RunScript {
    /// The script, `${{ .. }}` made one word, with the YAML indent taken off.
    pub text: String,
    /// The 1-based line of the file where the script's first line stands.
    pub first_line: usize,
}

/// `${{ .. }}` made `X` plus filler of the same width, so a column and a line stay where they were and the shell sees one word.
fn mask_expressions(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("${{") {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        match after.find("}}") {
            Some(j) => {
                let span = &after[..j + 2];
                out.push('X');
                out.extend(span.chars().skip(1).map(|c| if c == '\n' { '\n' } else { '_' }));
                rest = &after[j + 2..];
            }
            None => {
                out.push_str(after);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn collect_runs(node: Node, src: &str, out: &mut Vec<RunScript>) {
    if node.kind() == "block_mapping_pair"
        && node.child_by_field_name("key").is_some_and(|k| text_of(k, src).trim() == "run")
        && let Some(v) = node.child_by_field_name("value")
    {
        let raw = text_of(v, src);
        let start_row = v.start_position().row;
        let script = if raw.starts_with('|') || raw.starts_with('>') {
            // A block scalar: the header line, then the lines indented under the key.
            let body: Vec<&str> = raw.split('\n').skip(1).collect();
            let indent = body
                .iter()
                .find(|l| !l.trim().is_empty())
                .map_or(0, |l| l.len() - l.trim_start().len());
            let text = body
                .iter()
                .map(|l| if l.len() >= indent { &l[indent..] } else { l.trim_start() })
                .collect::<Vec<_>>()
                .join("\n");
            RunScript {
                text: mask_expressions(&text),
                first_line: start_row + 2,
            }
        } else {
            let trimmed = raw.trim();
            let unquoted = trimmed
                .strip_prefix('"')
                .and_then(|t| t.strip_suffix('"'))
                .or_else(|| trimmed.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
                .unwrap_or(trimmed);
            RunScript {
                text: mask_expressions(unquoted),
                first_line: start_row + 1,
            }
        };
        out.push(script);
    }
    let mut cursor = node.walk();
    for c in node.children(&mut cursor) {
        collect_runs(c, src, out);
    }
}

/// The `run:` scripts of a YAML file (a workflow or a composite action), read with tree-sitter-yaml; `None` when the YAML does not parse.
pub fn run_scripts(yaml: &str) -> Option<Vec<RunScript>> {
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_yaml::LANGUAGE.into()).ok()?;
    let tree = parser.parse(yaml, None)?;
    if tree.root_node().has_error() {
        return None;
    }
    let mut out = Vec::new();
    collect_runs(tree.root_node(), yaml, &mut out);
    Some(out)
}

// ---------------------------------------------------------------------------------------------------------------------------------
// Rust
// ---------------------------------------------------------------------------------------------------------------------------------

/// What one function holds.
#[derive(Default)]
struct Frame {
    /// `(line, statement line)` of `.output()` calls, with whether the call is consumed by `.ok()`, `.is_ok()` or `let _ =`.
    outputs: Vec<(usize, usize, bool)>,
    /// `(line, statement line)` of the dropped statuses.
    drops: Vec<(usize, usize)>,
    reads_status: bool,
    reads_streams: bool,
    shared: bool,
}

struct RustWalk {
    frames: Vec<Frame>,
    /// `(line, statement line)` of the sites.
    sites: Vec<(usize, usize)>,
    stmt_line: usize,
}

fn is_call(e: &syn::Expr, name: &str) -> bool {
    matches!(e, syn::Expr::MethodCall(m) if m.method == name && m.args.is_empty())
}

impl RustWalk {
    /// A dropped status at `line`: kept with its function, so `probe_failure` there clears it.
    fn drop_at(&mut self, line: usize, stmt: usize) {
        match self.frames.last_mut() {
            Some(f) => f.drops.push((line, stmt)),
            None => self.sites.push((line, stmt)),
        }
    }

    fn function(&mut self, attrs: &[syn::Attribute], body: impl FnOnce(&mut Self)) {
        if only_tests(attrs) {
            return;
        }
        self.frames.push(Frame::default());
        body(self);
        let f = self.frames.pop().unwrap_or_default();
        if f.shared {
            return;
        }
        self.sites.extend(f.drops);
        for (line, stmt, lossy) in f.outputs {
            if !f.reads_status && (f.reads_streams || lossy) {
                self.sites.push((line, stmt));
            }
        }
    }
}

impl<'ast> Visit<'ast> for RustWalk {
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        if !only_tests(&m.attrs) {
            syn::visit::visit_item_mod(self, m);
        }
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        if !only_tests(&i.attrs) {
            syn::visit::visit_item_impl(self, i);
        }
    }

    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.function(&f.attrs, |s| syn::visit::visit_item_fn(s, f));
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        self.function(&f.attrs, |s| syn::visit::visit_impl_item_fn(s, f));
    }

    fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
        self.function(&f.attrs, |s| syn::visit::visit_trait_item_fn(s, f));
    }

    fn visit_stmt(&mut self, s: &'ast syn::Stmt) {
        let saved = self.stmt_line;
        self.stmt_line = s.span().start().line;
        syn::visit::visit_stmt(self, s);
        self.stmt_line = saved;
    }

    fn visit_expr_field(&mut self, e: &'ast syn::ExprField) {
        if let (Some(f), syn::Member::Named(name)) = (self.frames.last_mut(), &e.member) {
            match name.to_string().as_str() {
                "status" => f.reads_status = true,
                "stdout" | "stderr" => f.reads_streams = true,
                _ => {}
            }
        }
        syn::visit::visit_expr_field(self, e);
    }

    fn visit_path_segment(&mut self, s: &'ast syn::PathSegment) {
        if s.ident == "probe_failure"
            && let Some(f) = self.frames.last_mut()
        {
            f.shared = true;
        }
        syn::visit::visit_path_segment(self, s);
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        let line = m.method.span().start().line;
        let consumed = matches!(m.method.to_string().as_str(), "ok" | "is_ok") && m.args.is_empty();
        if consumed {
            if is_call(&m.receiver, "status") {
                if let syn::Expr::MethodCall(inner) = &*m.receiver {
                    let at = inner.method.span().start().line;
                    self.drop_at(at, self.stmt_line);
                }
            } else if let (syn::Expr::MethodCall(inner), Some(f)) = (&*m.receiver, self.frames.last_mut())
                && inner.method == "output"
                && inner.args.is_empty()
            {
                f.outputs.push((inner.method.span().start().line, self.stmt_line, true));
            }
        }
        if m.method == "output"
            && m.args.is_empty()
            && let Some(f) = self.frames.last_mut()
        {
            // The `.ok()` consumer above records its own, lossy one; a plain call is judged by the streams the function reads.
            if !f.outputs.iter().any(|(l, _, _)| *l == line) {
                f.outputs.push((line, self.stmt_line, false));
            }
        }
        syn::visit::visit_expr_method_call(self, m);
    }

    fn visit_local(&mut self, l: &'ast syn::Local) {
        if matches!(l.pat, syn::Pat::Wild(_))
            && let Some(init) = &l.init
        {
            let line = l.span().start().line;
            if is_call(&init.expr, "status") {
                self.drop_at(line, line);
            } else if is_call(&init.expr, "output")
                && let Some(f) = self.frames.last_mut()
            {
                f.outputs.push((line, line, true));
            }
        }
        syn::visit::visit_local(self, l);
    }
}

/// The sites of one Rust file in production code, `(line, statement line)` before the waivers; `Err` when it does not parse.
pub fn scan_rust(text: &str) -> Result<Vec<(usize, usize)>, String> {
    let file = syn::parse_file(text).map_err(|e| e.to_string())?;
    let mut w = RustWalk {
        frames: Vec::new(),
        sites: Vec::new(),
        stmt_line: 0,
    };
    w.visit_file(&file);
    w.sites.sort_unstable();
    w.sites.dedup();
    Ok(w.sites)
}

/// Whether the 1-based `line` (or the statement line) of `text` is covered by a waiver with a reason: a trailing comment on it, or the
/// comment lines directly above it.
fn waived(lines: &[&str], line: usize) -> bool {
    let reasoned = |l: &str| {
        l.find("//").is_some_and(|i| {
            l[i..]
                .trim_start_matches('/')
                .trim_start()
                .strip_prefix(MARK)
                .is_some_and(|r| !r.trim().is_empty())
        })
    };
    if lines.get(line.wrapping_sub(1)).is_some_and(|l| reasoned(l)) {
        return true;
    }
    let mut i = line.wrapping_sub(1);
    while i > 0 {
        i -= 1;
        let Some(l) = lines.get(i) else { break };
        if !l.trim_start().starts_with("//") {
            break;
        }
        if reasoned(l) {
            return true;
        }
    }
    false
}

/// The 1-based lines of `//` comments that carry the waiver word and no reason.
fn rust_empty_waivers(text: &str) -> Vec<usize> {
    comments(text)
        .split('\n')
        .enumerate()
        .filter_map(|(i, l)| {
            let body = l.trim_start().trim_start_matches('/').trim_start_matches('!').trim_start();
            body.strip_prefix(MARK).filter(|r| r.trim().is_empty()).map(|_| i + 1)
        })
        .collect()
}

/// The findings of one Rust file: its sites and its waivers with no reason, as sorted lines.
pub fn rust_findings(text: &str) -> Result<Vec<(usize, &'static str)>, String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<(usize, &'static str)> = Vec::new();
    for (line, stmt) in scan_rust(text)? {
        if !waived(&lines, line) && !waived(&lines, stmt) {
            out.push((line, "site"));
        }
    }
    if text.contains(MARK) {
        out.extend(rust_empty_waivers(text).into_iter().map(|l| (l, "waiver")));
    }
    out.sort_unstable();
    Ok(out)
}

// ---------------------------------------------------------------------------------------------------------------------------------
// The check
// ---------------------------------------------------------------------------------------------------------------------------------

/// The shell files and YAML files the check reads.
fn shell_file(rel: &str) -> bool {
    (rel.ends_with(".sh") || rel.ends_with(".bash"))
        && (rel.starts_with("conformance/ci/") || rel.starts_with("conformance/release/") || rel.starts_with("scripts/"))
        && !rel.split('/').any(|s| s == "node_modules")
}

fn yaml_file(rel: &str) -> bool {
    rel.starts_with(".gitea/") && (rel.ends_with(".yml") || rel.ends_with(".yaml"))
}

/// The Rust files of the tools and crates whose production code counts.
fn rust_file(rel: &str) -> bool {
    rel.ends_with(".rs")
        && (rel.starts_with("tools/") || rel.starts_with("crates/"))
        && !is_test_file(rel)
        && !rel.split('/').any(|s| s == "target" || s == "node_modules")
        && !rel.rsplit('/').next().is_some_and(|n| n.starts_with("testutil"))
}

/// The check.
pub struct C191;

impl Check for C191 {
    fn id(&self) -> &'static str {
        "C191"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a probe whose failure cannot reach the log: stderr thrown away on a deciding command, a Command status dropped (decision 291)"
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
        // Flagged: a condition, a substitution, an operand, a pipeline, a `$?` read, `&>`, and (second file) an empty waiver.
        let flagged = "#!/usr/bin/env bash\nif ! df -P /x 2>/dev/null; then echo low; fi\nfree=\"$(df -P /x 2>/dev/null | tail -1)\"\nstat /x 2>/dev/null && echo up\nmount 2>/dev/null\nrc=$?\nif git fetch &>/dev/null; then :; fi\n";
        // Allowed: a bare cleanup, a swallow, a waiver above and on the line, `command -v`, the shared `probe` and its own definition.
        let allowed = "#!/usr/bin/env bash\nrm -f /x 2>/dev/null\ndf -P /x 2>/dev/null || true\n# probe-quiet: the volume may not exist yet; the next line tests for it\nif ! df -P /x 2>/dev/null; then :; fi\nfree=\"$(df -P /x 2>/dev/null)\" # probe-quiet: an empty value is handled below\nif command -v jq 2>/dev/null; then :; fi\nprobe \"df\" df -P /x\nprobe() { x=\"$(mktemp 2>/dev/null)\" || x=''; }\n";
        let empty = "#!/usr/bin/env bash\n# probe-quiet:\nif ! df -P /x 2>/dev/null; then :; fi\n";
        let workflow = "name: x\njobs:\n  a:\n    steps:\n      - name: s\n        run: |\n          echo ok\n          if ! df -P /x 2>/dev/null; then exit 1; fi\n          echo ${{ github.sha }}\n      - run: x=$(id -u 2>/dev/null)\n";
        let rust = "use std::process::Command;\npub fn a() -> String {\n    let o = Command::new(\"df\").output().unwrap();\n    String::from_utf8_lossy(&o.stdout).into_owned()\n}\npub fn b() -> bool {\n    Command::new(\"df\").status().ok().is_some()\n}\npub fn c() {\n    let _ = Command::new(\"df\").status();\n}\n";
        let rust_ok = "pub fn a() -> bool {\n    let o = Command::new(\"df\").output().unwrap();\n    o.status.success() && !o.stdout.is_empty()\n}\npub fn b() -> Option<String> {\n    let ran = run();\n    probe_failure(\"df\", &ran)\n}\n// probe-quiet: best effort; the caller logs\npub fn c() { let _ = Command::new(\"x\").status(); }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() { let _ = Command::new(\"x\").status(); }\n}\n";
        Control {
            files: vec![
                ("scripts/flagged.sh", flagged),
                ("scripts/allowed.sh", allowed),
                ("conformance/ci/empty.sh", empty),
                (".gitea/workflows/w.yml", workflow),
                ("crates/x/src/lib.rs", rust),
                ("crates/x/src/ok.rs", rust_ok),
                (
                    "crates/x/tests/it/a.rs",
                    "pub fn t() { let _ = std::process::Command::new(\"x\").status(); }\n",
                ),
                (
                    "apps/x/src/lib.rs",
                    "pub fn t() { let _ = std::process::Command::new(\"x\").status(); }\n",
                ),
                ("docs/x.sh", "if ! df 2>/dev/null; then :; fi\n"),
            ],
            expect: vec![
                (".gitea/workflows/w.yml", 8),
                (".gitea/workflows/w.yml", 10),
                ("conformance/ci/empty.sh", 2),
                ("conformance/ci/empty.sh", 3),
                ("crates/x/src/lib.rs", 3),
                ("crates/x/src/lib.rs", 7),
                ("crates/x/src/lib.rs", 10),
                ("scripts/flagged.sh", 2),
                ("scripts/flagged.sh", 3),
                ("scripts/flagged.sh", 4),
                ("scripts/flagged.sh", 5),
                ("scripts/flagged.sh", 7),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter() {
            let (shell, yaml, rust) = (shell_file(f), yaml_file(f), rust_file(f));
            if !(shell || yaml || rust) {
                continue;
            }
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            if shell {
                shell_findings(f, &text, 1, &mut findings);
            } else if yaml {
                match run_scripts(&text) {
                    Some(scripts) => {
                        for s in scripts {
                            shell_findings(f, &s.text, s.first_line, &mut findings);
                        }
                    }
                    None => findings.push(Finding::error(
                        "C191",
                        RULE,
                        f,
                        1,
                        "not measured: the YAML does not parse, so its run steps were not read",
                        "Fix the YAML.",
                    )),
                }
            } else if text.contains(".output(") || text.contains(".status(") || text.contains(MARK) {
                match rust_findings(&text) {
                    Ok(list) => {
                        for (line, kind) in list {
                            let (msg, fix) = if kind == "waiver" {
                                (EMPTY_WAIVER, EMPTY_WAIVER_FIX)
                            } else {
                                (RUST_MESSAGE, RUST_FIX)
                            };
                            findings.push(Finding::error("C191", RULE, f, line, msg, fix));
                        }
                    }
                    Err(e) => findings.push(Finding::error(
                        "C191",
                        RULE,
                        f,
                        1,
                        format!("not measured: the Rust file does not parse ({e})"),
                        "Fix the syntax.",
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
                detail: format!("{probes} shell, workflow and Rust files read"),
            },
        }
    }
}

/// The findings of one shell text whose first line is line `first` of its file.
fn shell_findings(file: &str, text: &str, first: usize, out: &mut Vec<Finding>) {
    if !text.contains("/dev/null") && !text.contains(MARK) {
        return;
    }
    let scan = scan_shell(text);
    let at = |l: usize| l + first - 1;
    let mut lines: Vec<(usize, bool)> = scan.sites.iter().map(|l| (*l, false)).collect();
    lines.extend(scan.empty_waivers.iter().map(|l| (*l, true)));
    lines.sort_unstable();
    for (l, waiver) in lines {
        let (msg, fix) = if waiver {
            (EMPTY_WAIVER, EMPTY_WAIVER_FIX)
        } else {
            (SHELL_MESSAGE, SHELL_FIX)
        };
        out.push(Finding::error("C191", RULE, file, at(l), msg, fix));
    }
    if scan.unparsed {
        out.push(Finding::error(
            "C191",
            RULE,
            file,
            first,
            "not measured: the shell did not parse cleanly, so a site in it may be missed",
            "Fix the script's syntax.",
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sites(s: &str) -> Vec<usize> {
        scan_shell(s).sites
    }

    #[test]
    fn a_discarded_stderr_that_decides_is_a_site_in_every_deciding_position() {
        assert_eq!(sites("if df /x 2>/dev/null; then :; fi\n"), vec![1], "if condition");
        assert_eq!(sites("if ! df /x 2>/dev/null; then :; fi\n"), vec![1], "negated");
        assert_eq!(sites("while df /x 2>/dev/null; do :; done\n"), vec![1], "while");
        assert_eq!(sites("x=$(df /x 2>/dev/null)\n"), vec![1], "substitution");
        assert_eq!(sites("x=`df /x 2>/dev/null`\n"), vec![1], "backticks");
        assert_eq!(sites("df /x 2>/dev/null && echo a\n"), vec![1], "and");
        assert_eq!(sites("df /x 2>/dev/null || exit 1\n"), vec![1], "or with an exit");
        assert_eq!(sites("df /x 2>/dev/null | head\n"), vec![1], "pipeline");
        assert_eq!(sites("df /x 2>/dev/null\nrc=$?\n"), vec![1], "status read next");
        assert_eq!(sites("df /x &>/dev/null && echo a\n"), vec![1], "ampersand form");
        assert_eq!(sites("df /x 2>>/dev/null && echo a\n"), vec![1], "append form");
    }

    #[test]
    fn a_discard_that_decides_nothing_or_hides_nothing_is_no_site() {
        assert!(sites("rm -f /x 2>/dev/null\n").is_empty(), "bare cleanup");
        assert!(sites("df /x 2>/dev/null || true\n").is_empty(), "swallowed");
        assert!(sites("df /x 2>/dev/null || :\n").is_empty());
        assert!(sites("if command -v jq 2>/dev/null; then :; fi\n").is_empty(), "command -v");
        assert!(sites("if df /x; then :; fi\n").is_empty(), "stderr kept");
        assert!(sites("df /x >/dev/null && echo a\n").is_empty(), "only stdout discarded");
        assert!(
            sites("if true; then df /x 2>/dev/null; fi\n").is_empty(),
            "a body, not the condition"
        );
        assert!(
            sites("probe() { x=\"$(mktemp 2>/dev/null)\" || x=''; }\n").is_empty(),
            "the shared function"
        );
    }

    #[test]
    fn a_waiver_with_a_reason_covers_its_line_and_the_line_below_and_one_without_is_a_finding() {
        assert!(sites("df /x 2>/dev/null && echo a # probe-quiet: best effort\n").is_empty());
        assert!(sites("# probe-quiet: best effort\ndf /x 2>/dev/null && echo a\n").is_empty());
        let bare = scan_shell("# probe-quiet:\ndf /x 2>/dev/null && echo a\n");
        assert_eq!((bare.sites, bare.empty_waivers), (vec![2], vec![1]));
        let far = scan_shell("# probe-quiet: x\necho a\ndf /x 2>/dev/null && echo a\n");
        assert_eq!(far.sites, vec![3], "a waiver two lines up covers nothing");
        let trailing = scan_shell("echo a # probe-quiet: x\ndf /x 2>/dev/null && echo a\n");
        assert_eq!(trailing.sites, vec![2], "a trailing waiver covers only its own line");
    }

    #[test]
    fn a_hash_inside_a_quote_is_no_waiver_and_a_string_holding_dev_null_is_no_redirect() {
        let s = scan_shell("echo '# probe-quiet:' 2>/dev/null && echo a\necho \"2>/dev/null\" && echo a\n");
        assert_eq!(s.sites, vec![1]);
        assert!(s.empty_waivers.is_empty());
    }

    #[test]
    fn run_scripts_keep_the_line_of_the_file_and_make_an_expression_one_word() {
        let y = "jobs:\n  a:\n    steps:\n      - run: |\n          echo ${{ github.sha }}\n          df 2>/dev/null && echo a\n      - run: id 2>/dev/null && echo a\n";
        let scripts = run_scripts(y).unwrap();
        assert_eq!(scripts.len(), 2);
        assert_eq!(scripts[0].first_line, 5);
        assert_eq!(scan_shell(&scripts[0].text).sites, vec![2]);
        assert_eq!(scripts[1].first_line, 7);
        assert_eq!(scan_shell(&scripts[1].text).sites, vec![1]);
        assert_eq!(mask_expressions("a ${{ x }} b").len(), "a ${{ x }} b".len());
    }

    fn rust(text: &str) -> Vec<usize> {
        rust_findings(text).unwrap().into_iter().map(|(l, _)| l).collect()
    }

    #[test]
    fn a_command_read_without_its_status_is_a_site_in_each_form() {
        assert_eq!(
            rust("fn a() {\n    let o = c.output().unwrap();\n    let _s = o.stdout;\n}\n"),
            vec![2]
        );
        assert_eq!(rust("fn a() -> bool {\n    c.status().ok().is_some()\n}\n"), vec![2]);
        assert_eq!(rust("fn a() -> bool {\n    c.status().is_ok()\n}\n"), vec![2]);
        assert_eq!(rust("fn a() {\n    let _ = c.status();\n}\n"), vec![2]);
        assert_eq!(rust("fn a() {\n    let _ = c.output();\n}\n"), vec![2]);
        assert_eq!(rust("fn a() {\n    let o = c.output().ok();\n}\n"), vec![2]);
    }

    #[test]
    fn a_read_status_the_shared_wording_a_waiver_and_test_code_are_no_site() {
        assert!(rust("fn a() {\n    let o = c.output().unwrap();\n    let _ = (o.status, o.stdout);\n}\n").is_empty());
        assert!(rust("fn a() {\n    let o = c.output().unwrap();\n    let _s = o.stdout;\n    probe_failure(\"x\", &r);\n}\n").is_empty());
        assert!(
            rust("fn a() {\n    let _ = c.status();\n    probe_failure(\"x\", &r);\n}\n").is_empty(),
            "a dropped status beside the shared wording"
        );
        assert!(rust("fn a() {\n    // probe-quiet: best effort\n    let _ = c.status();\n}\n").is_empty());
        assert!(rust("fn a() {\n    let _ = c.status(); // probe-quiet: best effort\n}\n").is_empty());
        assert!(rust("#[cfg(test)]\nmod t {\n    fn a() {\n        let _ = c.status();\n    }\n}\n").is_empty());
        assert!(rust("#[test]\nfn a() {\n    let _ = c.status();\n}\n").is_empty());
        assert!(
            rust("fn a() {\n    let o = c.output().unwrap();\n    handle(o);\n}\n").is_empty(),
            "passed whole: a blind spot"
        );
    }

    #[test]
    fn a_rust_waiver_with_no_reason_is_a_finding_and_waives_nothing() {
        let list = rust_findings("fn a() {\n    // probe-quiet:\n    let _ = c.status();\n}\n").unwrap();
        assert_eq!(list, vec![(2, "waiver"), (3, "site")]);
    }

    #[test]
    fn a_waiver_above_the_statement_covers_a_chain_on_later_lines() {
        let t = "fn a() {\n    // probe-quiet: best effort\n    let o = c\n        .output()\n        .ok();\n}\n";
        assert!(rust(t).is_empty());
    }
}
