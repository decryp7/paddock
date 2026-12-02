//! C187: a function that deletes state does not also judge a process by a bare pid or a recorded start, and a lock file is not made by
//! `create_new(true)` (rule NEW-owned-records, user decision 194, 2026-12-01; ER-11, ER-21, ER-33, ER-51; ADR NEW-owned-records, package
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
//! 1. **delete beside a loose judgement.** A call named `remove_dir_all`, `remove_file` or `safe_remove` in a function that also judges a
//!    process: a call named `process`, `is_alive`, `pid_alive`, `process_alive`, `is_running`, `start_time`, `look`, `presence`,
//!    `recorded_presence` or `same_process`, or a read of a field `process_start` (a recorded start), **and** no `Gone` anywhere in the
//!    function (a path or pattern `Gone`, `Look::Gone`, `Presence::Gone`, also inside a macro such as `matches!`). The accepted form is the
//!    one the fixed code uses: the removal follows `== Gone`, and `Unknown`, `Started` and a start that moved all keep.
//! 2. **a lock file taken by existence.** `create_new(true)` (the builder call, or `File::create_new`) in a function that also holds a name
//!    ending `.lock` or `.take`: a string literal ending so (also inside `format!` and other macros) or `with_extension("lock")`.
//!    The accepted forms are a kernel lock on the open file (`InstanceLock::claim`, the shared private claim) and a record that names its
//!    owner; the exclusive create is only the first look.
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
//! **Report-only (warnings, mode report-only; ER-41), review 2026-12-16**, recorded in docs/gates.toml (`[[report_only]]` C187): blocking only
//! after its first green run on the real tree. Lists only shrink (ER-46): no baseline, no waiver; the report is the list. Rust host only.

use super::finding::Finding;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use paddock_repo_graph::model::os::is_test_file;
use proc_macro2::{TokenStream, TokenTree};
use syn::visit::Visit;

/// The rule field: the rule is `NEW-owned-records` until the train numbers it, so the field is 0 and the message names the rule.
const RULE: u32 = 0;

/// Calls that delete state.
const DELETES: [&str; 3] = ["remove_dir_all", "remove_file", "safe_remove"];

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

/// Words a file must hold to be parsed at all.
const WORDS: [&str; 5] = ["remove_dir_all", "remove_file", "safe_remove", "create_new", "with_extension"];

const FIX_DELETE: &str = "Remove only after one look that says `== Gone` (`Look::Gone`, `Presence::Gone`); `Unknown`, `Started` and a start time that moved keep the state (rule NEW-owned-records, 3). If the state may be wanted by another instance, the process class that sweeps keeps a set that covers every instance (1).";
const FIX_LOCK: &str = "Take a kernel lock on the open file (`InstanceLock::claim`, or the shared private claim) and keep it for the run; `create_new(true)` on a `.lock` or `.take` name only shows that a file exists, and a delete of it races (rule NEW-owned-records, 2 and 4).";

/// Which pattern a site is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A delete beside a pid or start judgement that is not `Gone`.
    Delete,
    /// `create_new(true)` on a `.lock` or `.take` name.
    Lock,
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
            f.deletes.push((line, n));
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
        "a function does not delete state beside a bare-pid judgement that is not `Gone`, nor make a lock file with create_new(true) (rule NEW-owned-records)"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::ReportOnly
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
                    "pub fn sweep(sys: &S, p: P) {\n    let pid = 1;\n    if sys.process(p).is_some() {\n        return;\n    }\n    std::fs::remove_dir_all(&dir).ok();\n}\npub fn takeover(h: &H) {\n    if h.process_start != now {\n        return;\n    }\n    let _ = std::fs::remove_file(&path);\n}\npub fn take(dir: &D) {\n    let p = dir.join(format!(\"{}.lock\", s));\n    let _ = OpenOptions::new().write(true).create_new(true).open(&p);\n}\npub fn take2(p: &P) {\n    let q = p.with_extension(\"take\");\n    let _ = std::fs::File::create_new(q);\n}\n",
                ),
                // Green: the same removal after `== Gone`, in a `matches!`, a delete with no judgement, a plain create_new, a
                // `create_new(false)`, and test code.
                (
                    "crates/b/src/lib.rs",
                    "pub fn ok(l: Look) {\n    if look(p) == Look::Gone {\n        std::fs::remove_dir_all(&dir).ok();\n    }\n}\npub fn ok2(l: Look) {\n    if matches!(l, Look::Gone) {\n        std::fs::remove_file(&f).ok();\n    }\n}\npub fn plain() {\n    std::fs::remove_file(&f).ok();\n    let _ = OpenOptions::new().create_new(true).open(\"a.txt\");\n}\npub fn shared() {\n    let _ = OpenOptions::new().create_new(false).open(\"a.lock\");\n}\n#[cfg(test)]\nmod t {\n    fn bad() {\n        let _ = sys.process(p);\n        std::fs::remove_dir_all(&d).ok();\n        let _ = OpenOptions::new().create_new(true).open(\"x.lock\");\n    }\n}\n",
                ),
            ],
            expect: vec![
                ("crates/a/src/lib.rs", 6),
                ("crates/a/src/lib.rs", 12),
                ("crates/a/src/lib.rs", 16),
                ("crates/a/src/lib.rs", 20),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter().filter(|f| read(f)) {
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            for s in scan(&text, test_file(f)) {
                let (message, fix) = match s.kind {
                    Kind::Delete => (
                        format!(
                            "`{}` calls `{}` and judges a process by `{}` with no `Gone` comparison: a dead pid or a moved start proves the holder gone, not that the state is disposable (rule NEW-owned-records)",
                            s.function, s.what, s.judged
                        ),
                        FIX_DELETE,
                    ),
                    Kind::Lock => (
                        format!(
                            "`{}` makes a lock file (`{}`) with `create_new(true)`: the file's existence is the only guard, so a takeover races (rule NEW-owned-records)",
                            s.function, s.what
                        ),
                        FIX_LOCK,
                    ),
                };
                findings.push(Finding::warn("C187", RULE, f, s.line, message, fix));
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: probes > 0 || ctx.is_in_memory(),
                detail: format!("{probes} Rust files read"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn got(text: &str) -> Vec<(usize, Kind)> {
        scan(text, false).into_iter().map(|s| (s.line, s.kind)).collect()
    }

    /// The `sweep_scratch` of c1951dbba (E1), reduced to the part the check reads.
    const SWEEP_SCRATCH: &str = "fn sweep_scratch(root: &Path) {\n    for e in entries {\n        if let Some(pid) = scratch_pid(&path) {\n            let p = sysinfo::Pid::from_u32(pid);\n            if pid == std::process::id() || sys.process(p).is_some() {\n                continue;\n            }\n        }\n        if let Err(e) = std::fs::remove_dir_all(&path) {\n            log::debug!(\"in use\");\n        }\n    }\n}\n";

    #[test]
    fn a_delete_beside_a_process_table_look_is_a_site_at_the_delete() {
        assert_eq!(got(SWEEP_SCRATCH), vec![(9, Kind::Delete)]);
    }

    #[test]
    fn each_delete_name_and_each_judgement_counts() {
        for d in DELETES {
            for j in [
                "sys.process(p)",
                "is_alive(&h)",
                "probe.start_time(1)",
                "probe.look(1)",
                "presence(1)",
                "h.process_start",
            ] {
                let t = format!("fn f() {{\n    let _ = {j};\n    {d}(&p);\n}}\n");
                assert_eq!(got(&t), vec![(3, Kind::Delete)], "{d} with {j}");
            }
        }
    }

    #[test]
    fn a_gone_comparison_anywhere_in_the_function_clears_it() {
        for t in [
            "fn f() {\n    if probe.look(1) == Look::Gone {\n        remove_file(&p);\n    }\n}\n",
            "fn f() {\n    match probe.look(1) {\n        Look::Gone => remove_file(&p),\n        _ => {}\n    }\n}\n",
            "fn f() {\n    if matches!(probe.look(1), Look::Gone) {\n        remove_file(&p);\n    }\n}\n",
            "fn f() {\n    match presence(1) {\n        Gone => remove_dir_all(&p),\n        _ => {}\n    }\n}\n",
        ] {
            assert!(got(t).is_empty(), "{t}");
        }
    }

    #[test]
    fn a_delete_without_a_judgement_and_a_judgement_without_a_delete_are_not_sites() {
        assert!(got("fn f() {\n    remove_file(&p);\n}\n").is_empty());
        assert!(got("fn f() {\n    let _ = sys.process(p);\n}\n").is_empty());
    }

    #[test]
    fn the_judgement_in_another_function_is_the_blind_spot() {
        let t = "fn owner_alive(p: u32) -> bool {\n    sys.process(p).is_some()\n}\nfn sweep() {\n    if !owner_alive(1) {\n        remove_dir_all(&d);\n    }\n}\n";
        assert!(got(t).is_empty(), "documented: a flow check is not made");
    }

    #[test]
    fn a_nested_fn_is_a_function_of_its_own() {
        let t = "fn outer() {\n    fn inner() {\n        let _ = sys.process(p);\n    }\n    remove_file(&p);\n}\n";
        assert!(got(t).is_empty());
    }

    #[test]
    fn a_closure_counts_with_its_function() {
        let t = "fn f() {\n    let alive = |p| sys.process(p).is_some();\n    remove_file(&p);\n}\n";
        assert_eq!(got(t), vec![(3, Kind::Delete)]);
    }

    #[test]
    fn create_new_true_beside_a_lock_name_is_a_site_at_the_create() {
        let t = "fn f(dir: &Path) {\n    let path = dir.join(format!(\"{}.lock\", s));\n    let _ = OpenOptions::new().write(true).create_new(true).open(&path);\n}\n";
        assert_eq!(got(t), vec![(3, Kind::Lock)]);
        let t = "fn f(dir: &Path) {\n    let path = dir.join(\"x.take\");\n    let _ = File::create_new(&path);\n}\n";
        assert_eq!(got(t), vec![(3, Kind::Lock)]);
        let t = "fn f(p: &Path) {\n    let q = p.with_extension(\"lock\");\n    let _ = OpenOptions::new().create_new(true).open(q);\n}\n";
        assert_eq!(got(t), vec![(3, Kind::Lock)]);
    }

    #[test]
    fn create_new_false_another_name_or_a_lock_name_without_a_create_is_not() {
        assert!(got("fn f() {\n    let _ = OpenOptions::new().create_new(false).open(\"a.lock\");\n}\n").is_empty());
        assert!(got("fn f() {\n    let _ = OpenOptions::new().create_new(true).open(\"a.json\");\n}\n").is_empty());
        assert!(got("fn f() {\n    let _ = std::fs::read(\"a.lock\");\n}\n").is_empty());
        assert!(got("fn f() {\n    let _ = x.with_extension(\"json\");\n    let _ = File::create_new(p);\n}\n").is_empty());
    }

    #[test]
    fn test_code_is_not_read() {
        let t = "#[cfg(test)]\nmod t {\n    fn b() {\n        let _ = sys.process(p);\n        remove_file(&p);\n    }\n}\n#[test]\nfn c() {\n    let _ = sys.process(p);\n    remove_file(&p);\n}\n";
        assert!(got(t).is_empty());
        assert!(scan(SWEEP_SCRATCH, true).is_empty(), "a test file is not read");
    }

    #[test]
    fn a_file_that_does_not_parse_has_no_site() {
        assert!(got("fn f( {\n remove_file(").is_empty());
    }
}
