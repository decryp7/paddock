//! C187: a function that deletes state does not also judge a process by a bare pid or a recorded start, and a lock file is not made by
//! `create_new(true)` (rule 105, user decision 194, 2026-12-01; ER-11, ER-21, ER-33, ER-51; ADR NEW-owned-records, package
//! P12). ER-21 class: **a free lock or a dead pid proves that the holder is gone, not that the state is disposable**. Eleven reproduced
//! losses had one shape (docs/lessons.md, "State that only its owner's clean exit removes": Debrief's `sweep_scratch`, the browser profile
//! sweep, the debrief-agent lock, the throttle status row, the sccache start lock, the toolchain lock, the sockets, the tool holds,
//! `prune_instances`, the ETW session sweep): a sweep or a takeover removed what another live process still used, because it judged
//! the owner by a pid whose process table it could not read, or by a start time that moved, or because two takers raced on a file that
//! only the file's existence guarded.
//!
//! Read: every tracked `.rs` file outside `target` and `node_modules` that holds one of the words below, parsed with `syn` (ER-42: never a
//! regex over the text). Production code only: a file under a `tests` folder or named `tests.rs`, `*_tests.rs` or `testutil*.rs`
//! ([`paddock_repo_graph::model::os::is_test_file`]) and an item marked `#[test]` or `#[cfg(test)]` are not read. Two patterns, each one
//! finding at its line, in **one function** (a closure counts with the function that holds it; a nested `fn` is a function of its own):
//!
//! 1. **delete beside a loose judgement.** A call named the recursive folder removal (`remove_dir` with the suffix `_all`), `remove_file` or `safe_remove` in a function that also judges a
//!    process: a call named `process`, `is_alive`, `pid_alive`, `process_alive`, `is_running`, `start_time`, `look`, `presence`,
//!    `recorded_presence` or `same_process`, or a read of a field `process_start` (a recorded start), **and** no `Gone` anywhere in the
//!    function (a path or pattern `Gone`, `Look::Gone`, `Presence::Gone`, also inside a macro such as `matches!`). The accepted form is the
//!    one the fixed code uses: the removal follows `== Gone`, and `Unknown`, `Started` and a start that moved all keep.
//! 2. **a lock file taken by existence.** `create_new(true)` (the builder call, or `File::create_new`) in a function that also holds a name
//!    ending `.lock` or `.take`: a string literal ending so (also inside `format!` and other macros) or `with_extension("lock")`.
//!    The accepted forms are a kernel lock on the open file (`InstanceLock::claim`, the shared private claim) and a record that names its
//!    owner; the exclusive create is only the first look.
//!
//! 3. **a lock made by `mkdir` (shell; decision 871, 2026-12-22; ER-21, second instance).** `mkdir` without `-p` whose exit status decides
//!    something (the condition of `if`, `while` or `until`, a `!`, or the left side of `&&` or `||`) in a function, or a top-level
//!    statement, that holds a word with `lock` in it or a `.take` name. The folder's existence is the only guard, and the owner file written
//!    after it leaves a gap in which a kill leaves a lock nobody owns: scripts/run-latest.sh switched off all seven safety hooks that way and
//!    `./dev` waited 900 s. The accepted form is the one shared helper, `shell_lock_take` of scripts/shell-lock.sh (a kernel lock on an open
//!    file). Read: the tracked `.sh` and `.bash` files, `dev` and `tools/githooks/`, outside test code (a `.test.sh` file, a `tests`
//!    folder, fixtures), with tree-sitter-bash (the reader of C191 and C194; never a regex over the text). A `mkdir` that is not a condition
//!    (`mkdir "$out"` that fails the script by `set -e`), `mkdir -p`, and a `mkdir` in a scope with no lock word are not findings. Lexical,
//!    as the rest: a lock name built in another function, `$?` read on a later line, and `eval` are missed sites.
//!
//! **Removal by age alone is accepted (user, 2026-12-02, in chat, decision 217).** A delete in the `then` branch of an `if` whose condition
//! calls `age_of`, `age`, `elapsed`, `mtime` or `modified` and none of the judgements above rests on age, not on a process, and is not a
//! finding (throttle's stale `.tmp` file and unreadable ticket were two false alarms of that shape). A condition that also judges a
//! process, an `else` branch and a delete outside the `if` are still read.
//!
//! **Blind spot, by design (a lexical check, never a flow check):** the judgement or the name made in *another* function is not seen: a
//! helper `fn owner_alive(..)` that wraps `sys.process(p)` and is called from the sweep is a missed site, a lock name held in a `const` or
//! a parameter outside the function is a missed site, and a call under another name is a missed site. A finding is therefore a place to
//! read, not a proof of a loss; a site that is right says so with a `Gone` comparison in the same function, never with a waiver. Macro
//! bodies other than for the literals and the word `Gone` are not parsed.
//!
//! Cost per run: see docs/benchmarks.md, "C187 per run". A text prefilter parses only the files that hold one of the words. Justification
//! (PRINCIPLES, one in, one out): it replaces no check; it is justified by the reproduced rows E1 to E3, E5 to E8, E10 and E11 (a delete
//! beside a pid judgement, or a lock by existence), which no other check sees.
//!
//! **Errors, blocking (mode gate) since its first green run on the real tree, ci.yml trial run 9973 on trial/fix/debrief-owned-records (36c9eb84c, 2026-12-09; ER-41).** Lists only shrink (ER-46): no baseline, no waiver; the report is the list. Rust host only.

use super::c191::text_of;
use super::finding::Finding;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use paddock_repo_graph::model::os::is_test_file;
use proc_macro2::{TokenStream, TokenTree};
use syn::visit::Visit;
use tree_sitter::Node;

/// The rule field: the rule is `NEW-owned-records` until the train numbers it, so the field is 0 and the message names the rule.
const RULE: u32 = 0;

/// Calls that delete state.
pub const DELETES: [&str; 3] = [concat!("remove_dir", "_all"), "remove_file", "safe_remove"];

/// Calls that judge a process by its pid or a recorded start.
const JUDGES: [&str; 10] = [
    "process",
    "is_alive",
    "pid_alive",
    "process_alive",
    "is_running",
    "start_time",
    "look",
    "presence",
    "recorded_presence",
    "same_process",
];

/// Calls that read an age: a removal under a condition that reads one of these and no process rests on age alone (user, 2026-12-02,
/// in chat, decision 217).
const AGES: [&str; 5] = ["age_of", "age", "elapsed", "mtime", "modified"];

/// What a condition calls.
#[derive(Default)]
struct Names(Vec<String>);

impl<'ast> Visit<'ast> for Names {
    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let Some(id) = last_name(&c.func) {
            self.0.push(id.to_string());
        }
        syn::visit::visit_expr_call(self, c);
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        self.0.push(m.method.to_string());
        syn::visit::visit_expr_method_call(self, m);
    }
}

/// Whether `cond` reads an age and judges no process.
fn age_only(cond: &syn::Expr) -> bool {
    let mut n = Names::default();
    n.visit_expr(cond);
    n.0.iter().any(|x| AGES.contains(&x.as_str())) && !n.0.iter().any(|x| JUDGES.contains(&x.as_str()))
}

/// Words a file must hold to be parsed at all.
const WORDS: [&str; 5] = [DELETES[0], "remove_file", "safe_remove", "create_new", "with_extension"];

const FIX_DELETE: &str = "Remove only after one look that says `== Gone` (`Look::Gone`, `Presence::Gone`); `Unknown`, `Started` and a start time that moved keep the state (rule 105, 3). If the state may be wanted by another instance, the process class that sweeps keeps a set that covers every instance (1).";
const FIX_SHELL_LOCK: &str = "Source scripts/shell-lock.sh and take the kernel lock with `shell_lock_take <file> <seconds> <default>` (flock on an open file, freed by the kernel when its holder dies); a lock made by `mkdir` and an owner file written after it leaves a gap in which a kill leaves a lock nobody owns (rule 105; decision 871).";
const FIX_LOCK: &str = "Take a kernel lock on the open file (`InstanceLock::claim`, or the shared private claim) and keep it for the run; `create_new(true)` on a `.lock` or `.take` name only shows that a file exists, and a delete of it races (rule 105, 2 and 4).";

/// Which pattern a site is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A delete beside a pid or start judgement that is not `Gone`.
    Delete,
    /// `create_new(true)` on a `.lock` or `.take` name.
    Lock,
    /// A shell `mkdir` (without `-p`) whose status decides something, beside a word with `lock` in it.
    ShellLock,
}

/// One finding: its 1-based line, the `fn` around it, its kind and what it names.
#[derive(Debug, PartialEq, Eq)]
pub struct Site {
    /// The line of the delete or of the `create_new`.
    pub line: usize,
    /// The named function.
    pub function: String,
    /// The pattern.
    pub kind: Kind,
    /// The delete call, or the lock name.
    pub what: String,
    /// The first judgement (pattern 1 only; empty for a lock).
    pub judged: String,
}

/// What one function holds.
#[derive(Default)]
struct Frame {
    name: String,
    deletes: Vec<(usize, String)>,
    judges: Vec<String>,
    gone: bool,
    /// How many age-only branches the walk is inside (a delete there rests on age, not on a process).
    aged: usize,
    creates: Vec<usize>,
    lock_names: Vec<String>,
}

impl Frame {
    fn finish(self, out: &mut Vec<Site>) {
        if !self.gone
            && let Some(judged) = self.judges.first()
        {
            for (line, what) in &self.deletes {
                out.push(Site {
                    line: *line,
                    function: self.name.clone(),
                    kind: Kind::Delete,
                    what: what.clone(),
                    judged: judged.clone(),
                });
            }
        }
        if let Some(name) = self.lock_names.first() {
            for line in &self.creates {
                out.push(Site {
                    line: *line,
                    function: self.name.clone(),
                    kind: Kind::Lock,
                    what: name.clone(),
                    judged: String::new(),
                });
            }
        }
    }
}

fn is_lock_name(s: &str) -> bool {
    s.ends_with(".lock") || s.ends_with(".take")
}

/// The last segment of a call's path.
fn last_name(f: &syn::Expr) -> Option<&syn::Ident> {
    match f {
        syn::Expr::Path(p) => p.path.segments.last().map(|s| &s.ident),
        _ => None,
    }
}

fn lit_str(e: &syn::Expr) -> Option<String> {
    match e {
        syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) => Some(s.value()),
        _ => None,
    }
}

fn is_true(e: &syn::Expr) -> bool {
    matches!(e, syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Bool(b), .. }) if b.value)
}

#[derive(Default)]
struct Walk {
    frames: Vec<Frame>,
    sites: Vec<Site>,
}

impl Walk {
    fn frame(&mut self) -> Option<&mut Frame> {
        self.frames.last_mut()
    }

    /// A call or method call by name.
    fn call(&mut self, id: &syn::Ident) {
        let (n, line) = (id.to_string(), id.span().start().line);
        let Some(f) = self.frame() else { return };
        if DELETES.contains(&n.as_str()) {
            if f.aged == 0 {
                f.deletes.push((line, n));
            }
        } else if JUDGES.contains(&n.as_str()) {
            f.judges.push(n);
        }
    }

    /// The literals and the word `Gone` in a macro's tokens (syn does not parse a macro's arguments).
    fn tokens(&mut self, ts: TokenStream) {
        for t in ts {
            match t {
                TokenTree::Group(g) => self.tokens(g.stream()),
                TokenTree::Ident(id) if id == "Gone" => {
                    if let Some(f) = self.frame() {
                        f.gone = true;
                    }
                }
                TokenTree::Literal(l) => {
                    if let Ok(syn::Lit::Str(s)) = syn::parse_str::<syn::Lit>(&l.to_string())
                        && let Some(f) = self.frame()
                        && is_lock_name(&s.value())
                    {
                        f.lock_names.push(s.value());
                    }
                }
                _ => {}
            }
        }
    }

    fn function(&mut self, name: &syn::Ident, run: impl FnOnce(&mut Self)) {
        self.frames.push(Frame {
            name: name.to_string(),
            ..Frame::default()
        });
        run(self);
        if let Some(f) = self.frames.pop() {
            f.finish(&mut self.sites);
        }
    }
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        if !super::c181::is_test_attr(&m.attrs) {
            syn::visit::visit_item_mod(self, m);
        }
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        if !super::c181::is_test_attr(&i.attrs) {
            syn::visit::visit_item_impl(self, i);
        }
    }

    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        if !super::c181::is_test_attr(&f.attrs) {
            self.function(&f.sig.ident, |w| syn::visit::visit_item_fn(w, f));
        }
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        if !super::c181::is_test_attr(&f.attrs) {
            self.function(&f.sig.ident, |w| syn::visit::visit_impl_item_fn(w, f));
        }
    }

    fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
        if !super::c181::is_test_attr(&f.attrs) {
            self.function(&f.sig.ident, |w| syn::visit::visit_trait_item_fn(w, f));
        }
    }

    fn visit_expr_if(&mut self, i: &'ast syn::ExprIf) {
        self.visit_expr(&i.cond);
        let aged = age_only(&i.cond);
        if aged && let Some(f) = self.frame() {
            f.aged += 1;
        }
        self.visit_block(&i.then_branch);
        if aged && let Some(f) = self.frame() {
            f.aged -= 1;
        }
        if let Some((_, e)) = &i.else_branch {
            self.visit_expr(e);
        }
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let Some(id) = last_name(&c.func) {
            self.call(id);
            // `File::create_new(path)`: the exclusive create without a builder.
            if id == "create_new" && c.args.len() == 1 {
                let line = id.span().start().line;
                if let Some(f) = self.frame() {
                    f.creates.push(line);
                }
            }
        }
        syn::visit::visit_expr_call(self, c);
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        self.call(&m.method);
        let line = m.method.span().start().line;
        if m.method == "create_new"
            && m.args.first().is_some_and(is_true)
            && let Some(f) = self.frame()
        {
            f.creates.push(line);
        }
        if m.method == "with_extension"
            && let Some(ext) = m.args.first().and_then(lit_str)
            && (ext == "lock" || ext == "take")
            && let Some(f) = self.frame()
        {
            f.lock_names.push(format!(".{ext}"));
        }
        syn::visit::visit_expr_method_call(self, m);
    }

    fn visit_expr_field(&mut self, e: &'ast syn::ExprField) {
        if let syn::Member::Named(n) = &e.member
            && n == "process_start"
            && let Some(f) = self.frame()
        {
            f.judges.push("process_start".into());
        }
        syn::visit::visit_expr_field(self, e);
    }

    fn visit_expr_lit(&mut self, l: &'ast syn::ExprLit) {
        if let syn::Lit::Str(s) = &l.lit
            && is_lock_name(&s.value())
            && let Some(f) = self.frame()
        {
            f.lock_names.push(s.value());
        }
    }

    fn visit_path(&mut self, p: &'ast syn::Path) {
        if p.segments.last().is_some_and(|s| s.ident == "Gone")
            && let Some(f) = self.frame()
        {
            f.gone = true;
        }
        syn::visit::visit_path(self, p);
    }

    fn visit_pat_ident(&mut self, p: &'ast syn::PatIdent) {
        if p.ident == "Gone"
            && let Some(f) = self.frame()
        {
            f.gone = true;
        }
        syn::visit::visit_pat_ident(self, p);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        self.tokens(m.tokens.clone());
        syn::visit::visit_macro(self, m);
    }
}

/// The findings of one file's text, in source order. `test_file`: the whole file is test code. A file that does not parse has none.
pub fn scan(text: &str, test_file: bool) -> Vec<Site> {
    if test_file || !WORDS.iter().any(|w| text.contains(w)) {
        return Vec::new();
    }
    let Ok(file) = syn::parse_file(text) else { return Vec::new() };
    let mut w = Walk::default();
    w.visit_file(&file);
    w.sites.sort_by_key(|s| s.line);
    w.sites
}

/// The shell words that make a `mkdir` a lock: a word with `lock` in it (a name, a variable, a function) or a `.take` name.
fn is_shell_lock_word(w: &str) -> bool {
    let w = w.to_ascii_lowercase();
    w.contains("lock") || w.contains(".take")
}

/// Whether `command` is `mkdir` without `-p` / `--parents` and with a path.
fn is_exclusive_mkdir(command: Node, src: &str) -> bool {
    if command.child_by_field_name("name").map(|n| text_of(n, src)) != Some("mkdir") {
        return false;
    }
    let mut cursor = command.walk();
    let args: Vec<&str> = command
        .children_by_field_name("argument", &mut cursor)
        .map(|a| text_of(a, src))
        .collect();
    let parents = args
        .iter()
        .any(|a| *a == "--parents" || (a.starts_with('-') && !a.starts_with("--") && a.contains('p')));
    !parents && args.iter().any(|a| !a.starts_with('-'))
}

/// Whether the exit status of `n` is tested: it is the condition of an `if`, `while` or `until`, under a `!`, or the left side of `&&` or `||`.
fn status_decides(n: Node) -> bool {
    let mut n = n;
    while let Some(p) = n.parent() {
        match p.kind() {
            // `mkdir x 2>/dev/null`, `{ mkdir x; }`, `( mkdir x )`: the same statement
            "redirected_statement" | "compound_statement" | "subshell" => n = p,
            "negated_command" => return true,
            "if_statement" | "while_statement" => {
                let mut cursor = p.walk();
                return p.children_by_field_name("condition", &mut cursor).any(|c| c.id() == n.id());
            }
            "list" => return p.named_child(0).is_some_and(|l| l.id() == n.id()),
            _ => return false,
        }
    }
    false
}

/// The function around `n`, else the top-level statement that holds it, and the function's name.
fn shell_scope<'t>(n: Node<'t>, src: &str) -> (Node<'t>, String) {
    let mut top = n;
    let mut cur = n;
    while let Some(p) = cur.parent() {
        if p.kind() == "function_definition" {
            let name = p.child_by_field_name("name").map_or("function", |x| text_of(x, src));
            return (p, name.to_string());
        }
        if p.kind() == "program" {
            top = cur;
        }
        cur = p;
    }
    (top, "<script>".to_string())
}

/// The first word under `n` (a comment is not a word) that makes a `mkdir` a lock.
fn lock_word<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    if n.kind() == "comment" {
        return None;
    }
    if n.child_count() == 0 {
        return Some(text_of(n, src)).filter(|w| is_shell_lock_word(w));
    }
    let mut cursor = n.walk();
    n.children(&mut cursor).find_map(|c| lock_word(c, src))
}

fn collect_commands<'t>(n: Node<'t>, out: &mut Vec<Node<'t>>) {
    if n.kind() == "command" {
        out.push(n);
    }
    let mut cursor = n.walk();
    for c in n.children(&mut cursor) {
        collect_commands(c, out);
    }
}

/// The findings of one shell file's text, in source order. A text the parser cannot read has none for the region it could not read.
pub fn scan_shell(text: &str) -> Vec<Site> {
    if !text.contains("mkdir") {
        return Vec::new();
    }
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&tree_sitter_bash::LANGUAGE.into()).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(text, None) else { return Vec::new() };
    let mut commands = Vec::new();
    collect_commands(tree.root_node(), &mut commands);
    let mut sites = Vec::new();
    for c in commands {
        if !is_exclusive_mkdir(c, text) || !status_decides(c) {
            continue;
        }
        let (scope, function) = shell_scope(c, text);
        if let Some(word) = lock_word(scope, text) {
            sites.push(Site {
                line: c.start_position().row + 1,
                function,
                kind: Kind::ShellLock,
                what: word.to_string(),
                judged: String::new(),
            });
        }
    }
    sites.sort_by_key(|s| s.line);
    sites
}

/// The shell files whose text can hold production code.
fn shell_read(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let shell = name.ends_with(".sh") || name.ends_with(".bash") || name == "dev" || rel.starts_with("tools/githooks/");
    shell
        && !name.ends_with(".test.sh")
        && !test_file(rel)
        && !rel.split('/').any(|s| s == "target" || s == "node_modules" || s == "fixtures")
}

/// The files whose text can hold production code.
fn read(rel: &str) -> bool {
    rel.ends_with(".rs") && !rel.split('/').any(|s| s == "target" || s == "node_modules")
}

/// Whether the whole file is test code.
fn test_file(rel: &str) -> bool {
    is_test_file(rel) || rel.rsplit('/').next().is_some_and(|n| n.starts_with("testutil"))
}

/// The check.
pub struct C187;

impl Check for C187 {
    fn id(&self) -> &'static str {
        "C187"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a function does not delete state beside a bare-pid judgement that is not `Gone`, nor make a lock file with create_new(true) or a shell lock with mkdir (rule 105)"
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
        Control {
            files: vec![
                // Red: a sweep that judges a pid by the process table (line 6), a delete beside a recorded start (line 12), a lock made by
                // `create_new(true)` on a formatted `.lock` name (line 16) and on a `.take` extension (line 20).
                (
                    "crates/a/src/lib.rs",
                    "pub fn sweep(sys: &S, p: P) {\n    let pid = 1;\n    if sys.process(p).is_some() {\n        return;\n    }\n    safe_remove(&dir);\n}\npub fn takeover(h: &H) {\n    if h.process_start != now {\n        return;\n    }\n    let _ = std::fs::remove_file(&path);\n}\npub fn take(dir: &D) {\n    let p = dir.join(format!(\"{}.lock\", s));\n    let _ = OpenOptions::new().write(true).create_new(true).open(&p);\n}\npub fn take2(p: &P) {\n    let q = p.with_extension(\"take\");\n    let _ = std::fs::File::create_new(q);\n}\n",
                ),
                // Green: the same removal after `== Gone`, in a `matches!`, a delete with no judgement, a plain create_new, a
                // `create_new(false)`, and test code.
                // Red: a lock taken by `mkdir` in a `while !` (line 3), its status tested by `||` in a function named for a lock (line 9)
                // and by `if` (line 15). Green: `mkdir -p`, a `mkdir` nobody tests, a tested `mkdir` with no lock word beside it, a lock word
                // only in a comment, and the same loop in a test script.
                (
                    "scripts/lock.sh",
                    "#!/bin/sh\ntake() {\n  while ! mkdir \"$LOCKDIR\" 2>/dev/null; do\n    sleep 1\n  done\n  echo \"$$\" >\"$LOCKDIR/owner\"\n}\nacquire_lock() {\n  mkdir \"$d\" || return 1\n}\nother() {\n  :\n}\nunlock() {\n  if mkdir \"$d\"; then\n    :\n  fi\n}\n",
                ),
                (
                    "scripts/ok.sh",
                    "#!/bin/sh\nsetup() {\n  # a lock is taken elsewhere\n  mkdir -p \"$LOCKDIR\"\n  mkdir \"$out\"\n}\ncopy() {\n  mkdir \"$out\" || exit 1\n}\n",
                ),
                (
                    "scripts/lock.test.sh",
                    "#!/bin/sh\ntake() {\n  while ! mkdir \"$LOCKDIR\"; do\n    sleep 1\n  done\n}\n",
                ),
                (
                    "crates/b/src/lib.rs",
                    "pub fn ok(l: Look) {\n    if look(p) == Look::Gone {\n        safe_remove(&dir);\n    }\n}\npub fn ok2(l: Look) {\n    if matches!(l, Look::Gone) {\n        std::fs::remove_file(&f).ok();\n    }\n}\npub fn plain() {\n    std::fs::remove_file(&f).ok();\n    let _ = OpenOptions::new().create_new(true).open(\"a.txt\");\n}\npub fn shared() {\n    let _ = OpenOptions::new().create_new(false).open(\"a.lock\");\n}\n#[cfg(test)]\nmod t {\n    fn bad() {\n        let _ = sys.process(p);\n        safe_remove(&d);\n        let _ = OpenOptions::new().create_new(true).open(\"x.lock\");\n    }\n}\n",
                ),
            ],
            expect: vec![
                ("crates/a/src/lib.rs", 6),
                ("crates/a/src/lib.rs", 12),
                ("crates/a/src/lib.rs", 16),
                ("crates/a/src/lib.rs", 20),
                ("scripts/lock.sh", 3),
                ("scripts/lock.sh", 9),
                ("scripts/lock.sh", 15),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter().filter(|f| read(f) || shell_read(f)) {
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            let sites = if shell_read(f) {
                scan_shell(&text)
            } else {
                scan(&text, test_file(f))
            };
            for s in sites {
                let (message, fix) = match s.kind {
                    Kind::Delete => (
                        format!(
                            "`{}` calls `{}` and judges a process by `{}` with no `Gone` comparison: a dead pid or a moved start proves the holder gone, not that the state is disposable (rule 105)",
                            s.function, s.what, s.judged
                        ),
                        FIX_DELETE,
                    ),
                    Kind::ShellLock => (
                        format!(
                            "`{}` makes a lock with `mkdir` and tests its status (`{}` names it a lock): the folder's existence is the only guard and its owner is written after it, so a kill in the gap leaves a lock nobody owns (rule 105, decision 871)",
                            s.function, s.what
                        ),
                        FIX_SHELL_LOCK,
                    ),
                    Kind::Lock => (
                        format!(
                            "`{}` makes a lock file (`{}`) with `create_new(true)`: the file's existence is the only guard, so a takeover races (rule 105)",
                            s.function, s.what
                        ),
                        FIX_LOCK,
                    ),
                };
                findings.push(Finding::error("C187", RULE, f, s.line, message, fix));
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: probes > 0 || ctx.is_in_memory(),
                detail: format!("{probes} Rust and shell files read"),
            },
        }
    }
}
