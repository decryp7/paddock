//! C181: a test reads a lock's state only through `paddock_testkit::lock::await_free` or `await_held`, never with one direct read in an
//! assertion (user, 2026-11-28, in chat; ER-12, ER-22, ER-33; rule 5). ER-21 class, seen twice: on Unix a `flock` belongs to the open
//! file description, and a spawn on any thread gives its child a copy of the descriptor table until it execs, so a just-released
//! lock can read held for a moment. Dyno's `InstanceLock` flaked on it (2026-10-31, lessons.md "A just-released lock can look held")
//! and the throttle `filelock` test again (2026-11-28, `a_child_started_while_the_lock_is_held_does_not_inherit_it`); each fix
//! repaired one test. The one fix is the shared wait: the test polls its own probe until the state settles, bounded by the hang detector.
//!
//! Read: every `.rs` file outside `target` and `node_modules` that holds one of the read names, parsed with `syn` (ER-42: never a
//! home-made regex over the text). Only test code counts: a file under a `tests` folder or named `tests.rs`, `*_tests.rs` or
//! `testutil*.rs` ([`paddock_repo_graph::model::os::is_test_file`]), and an item marked `#[test]` or `#[cfg(test)]` in any other file.
//! In that code, an `assert!`, `assert_eq!`, `assert_ne!` or `debug_assert*!` whose checked expression holds a **lock-state read** is one
//! finding at the read:
//! - a call named `is_held`, `is_held_now`, `is_held_settled`, `is_locked` or `is_free` (a method or a path call), or
//! - an `is_err`, `is_ok`, `is_some`, `is_none`, `unwrap_err` or `expect_err` on a chain that started with `try_lock`, `try_lock_shared`
//!   or `try_lock_exclusive` (a take that is used as a probe).
//!
//! A call given to `await_free` or `await_held` is not read (that is the helper). A read names what it probes, so one with no argument
//! (`evidence.is_held()`, a method on a value that reports a precondition) is not a probe of a lock. Not read: a read bound to a name first and asserted
//! afterwards, a read inside a macro other than the asserts, and a probe under another name; a lexical bound by design, which only
//! ever costs a missed site. A probe that a test *means* to read once (a control that a lock really is held by a live holder) goes
//! through `await_held` too: a held reading needs no settling, but the one form keeps the check and the reader simple.
//!
//! Also a read in the statement right after a `drop(x)` of a lock guard (the shape of the three sites the first version missed,
//! 2026-12-03): `x` is a lock guard when the same `fn` calls `x.try_lock*()` or `x.lock*()`, or binds it from a call named
//! `plant_*`, `claim*`, `acquire*` or `try_lock*`; the read is a call named `poll`, `try_hit` or `evict` (an acquirer's poll, a cache's
//! single `try_lock`) anywhere in the next statement, an assert or not, and not inside `await_*`. Each is one finding at the read.
//! A product call is correct to read once; only the test that judges it right after the release is the site.
//!
//! **Blocking (errors, mode gate) since its first green run on the real tree**, ci.yml run 9910 (05d4d10aa, 2026-12-08; ER-41; user
//! decision 334). Lists only shrink (ER-46): no baseline file. Rust host only: born in Rust.

use super::finding::Finding;
use super::record::Precondition;
use super::util::test_code::tests_hold;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use paddock_repo_graph::model::os::is_test_file;
use syn::punctuated::Punctuated;
use syn::visit::Visit;

/// The rule field: rule 5, a test-only failure is fixed properly (deterministic, no sleeps).
const RULE: u32 = 5;

/// Calls that read a lock's state in one look.
const READS: [&str; 5] = ["is_held", "is_held_now", "is_held_settled", "is_locked", "is_free"];

/// Methods that turn a take into a probe when they end a chain that started with `try_lock*`.
const VERDICTS: [&str; 6] = ["is_err", "is_ok", "is_some", "is_none", "unwrap_err", "expect_err"];

/// Calls that read a lock once through their own `try_lock`: a settled state is the caller's to wait for.
const SINGLE_TRY: [&str; 3] = ["poll", "try_hit", "evict"];

/// Call names that bind a lock guard in a `let`.
const GUARD_MAKERS: [&str; 4] = ["plant_", "claim", "acquire", "try_lock"];

/// Words a file must hold to be parsed at all.
const WORDS: [&str; 5] = ["is_held", "is_locked", "is_free", "try_lock", "drop("];

const FIX: &str = "Read the lock through the shared wait: `paddock_testkit::lock::await_free(\"<what>\", || <probe reads held>)` after a release, drop or exit, `await_held` for a holder; a just-released lock can read held for a moment (lessons.md, \"A just-released lock can look held\").";

/// One direct read: its 1-based line, the test `fn` around it and the read's name.
#[derive(Debug, PartialEq, Eq)]
pub struct Site {
    /// The line of the read.
    pub line: usize,
    /// The innermost named `fn` around it (empty outside any).
    pub function: String,
    /// What was read: `is_held`, `try_lock().is_err()`.
    pub read: String,
}

/// The attributes of the items that can carry `#[cfg(test)]`.
fn item_attrs(i: &syn::Item) -> &[syn::Attribute] {
    use syn::Item::*;
    match i {
        Mod(x) => &x.attrs,
        Fn(x) => &x.attrs,
        Impl(x) => &x.attrs,
        Use(x) => &x.attrs,
        Const(x) => &x.attrs,
        Static(x) => &x.attrs,
        Struct(x) => &x.attrs,
        Enum(x) => &x.attrs,
        Trait(x) => &x.attrs,
        Type(x) => &x.attrs,
        _ => &[],
    }
}

/// The lock-state reads inside one asserted expression.
struct Reads<'a> {
    function: &'a str,
    out: &'a mut Vec<Site>,
}

/// The name of the last segment of a call's path.
fn last_name(f: &syn::Expr) -> Option<String> {
    match f {
        syn::Expr::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

/// Whether the chain `e` (through methods, `?` and parentheses) started with a `try_lock*` call.
fn starts_with_try_lock(e: &syn::Expr) -> bool {
    match e {
        syn::Expr::MethodCall(m) => m.method.to_string().starts_with("try_lock") || starts_with_try_lock(&m.receiver),
        syn::Expr::Try(t) => starts_with_try_lock(&t.expr),
        syn::Expr::Paren(p) => starts_with_try_lock(&p.expr),
        _ => false,
    }
}

impl<'ast> Visit<'ast> for Reads<'_> {
    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        let name = last_name(&c.func);
        if name.as_deref().is_some_and(|n| n.starts_with("await_")) {
            return;
        }
        if let (Some(n), syn::Expr::Path(p)) = (&name, &*c.func)
            && READS.contains(&n.as_str())
            && !c.args.is_empty()
            && let Some(seg) = p.path.segments.last()
        {
            self.out.push(Site {
                line: seg.ident.span().start().line,
                function: self.function.to_string(),
                read: n.clone(),
            });
        }
        syn::visit::visit_expr_call(self, c);
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        let name = m.method.to_string();
        if name.starts_with("await_") {
            return;
        }
        if READS.contains(&name.as_str()) && !m.args.is_empty() {
            self.out.push(Site {
                line: m.method.span().start().line,
                function: self.function.to_string(),
                read: name.clone(),
            });
        } else if VERDICTS.contains(&name.as_str()) && starts_with_try_lock(&m.receiver) {
            self.out.push(Site {
                line: m.method.span().start().line,
                function: self.function.to_string(),
                read: format!("try_lock(..).{name}()"),
            });
        }
        syn::visit::visit_expr_method_call(self, m);
    }
}

/// The names in one `fn` that hold a lock guard.
#[derive(Default)]
struct GuardNames(std::collections::HashSet<String>);

fn ident_of(e: &syn::Expr) -> Option<String> {
    match e {
        syn::Expr::Path(p) => p.path.get_ident().map(|i| i.to_string()),
        syn::Expr::Paren(p) => ident_of(&p.expr),
        _ => None,
    }
}

/// Whether `e` holds a call whose name starts with one of [`GUARD_MAKERS`].
fn makes_guard(e: &syn::Expr) -> bool {
    struct F(bool);
    impl<'ast> Visit<'ast> for F {
        fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
            let n = m.method.to_string();
            self.0 |= GUARD_MAKERS.iter().any(|g| n.starts_with(g));
            syn::visit::visit_expr_method_call(self, m);
        }
        fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
            if let Some(n) = last_name(&c.func) {
                self.0 |= GUARD_MAKERS.iter().any(|g| n.starts_with(g));
            }
            syn::visit::visit_expr_call(self, c);
        }
    }
    let mut f = F(false);
    f.visit_expr(e);
    f.0
}

impl<'ast> Visit<'ast> for GuardNames {
    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        let n = m.method.to_string();
        if (n.starts_with("try_lock") || n.starts_with("lock"))
            && let Some(x) = ident_of(&m.receiver)
        {
            self.0.insert(x);
        }
        syn::visit::visit_expr_method_call(self, m);
    }

    fn visit_local(&mut self, l: &'ast syn::Local) {
        if let (syn::Pat::Ident(p), Some(init)) = (&l.pat, &l.init)
            && makes_guard(&init.expr)
        {
            self.0.insert(p.ident.to_string());
        }
        syn::visit::visit_local(self, l);
    }
}

fn guard_names(b: &syn::Block) -> std::collections::HashSet<String> {
    let mut g = GuardNames::default();
    g.visit_block(b);
    g.0
}

/// The one-look reads ([`SINGLE_TRY`]) in a statement, not those given to an `await_*` helper.
struct Singles<'a> {
    function: &'a str,
    guard: &'a str,
    out: &'a mut Vec<Site>,
}

impl<'ast> Visit<'ast> for Singles<'_> {
    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if last_name(&c.func).is_some_and(|n| n.starts_with("await_")) {
            return;
        }
        syn::visit::visit_expr_call(self, c);
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        let name = m.method.to_string();
        if name.starts_with("await_") {
            return;
        }
        if SINGLE_TRY.contains(&name.as_str()) {
            self.out.push(Site {
                line: m.method.span().start().line,
                function: self.function.to_string(),
                read: format!("drop({}) then {name}()", self.guard),
            });
        }
        syn::visit::visit_expr_method_call(self, m);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        let n = m.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
        if let Some(k) = Walk::checked_args(&n)
            // conformance: dropped-error — a macro without a list of expressions holds none, and a file that does not parse is a finding
            && let Ok(args) = m.parse_body_with(Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated)
        {
            for e in args.iter().take(k) {
                self.visit_expr(e);
            }
        }
    }
}

/// The guard `x` of a statement that is `drop(x);`, when `x` is in `guards`.
fn dropped_guard<'a>(s: &syn::Stmt, guards: &'a std::collections::HashSet<String>) -> Option<&'a str> {
    let syn::Stmt::Expr(syn::Expr::Call(c), _) = s else { return None };
    if last_name(&c.func).as_deref() != Some("drop") || c.args.len() != 1 {
        return None;
    }
    let x = ident_of(c.args.first()?)?;
    guards.get(&x).map(String::as_str)
}

/// The walk over one file: it reads the asserts of test code.
struct Walk {
    in_test: bool,
    functions: Vec<String>,
    guards: Vec<std::collections::HashSet<String>>,
    sites: Vec<Site>,
}

impl Walk {
    /// How many leading arguments of the assert macro `name` are the checked expression (the rest is the message), or `None`.
    fn checked_args(name: &str) -> Option<usize> {
        match name {
            "assert" | "debug_assert" => Some(1),
            "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => Some(2),
            _ => None,
        }
    }

    fn with_test<R>(&mut self, test: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let before = self.in_test;
        self.in_test |= test;
        let r = f(self);
        self.in_test = before;
        r
    }
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_item(&mut self, i: &'ast syn::Item) {
        let test = tests_hold(item_attrs(i));
        self.with_test(test, |w| syn::visit::visit_item(w, i));
    }

    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.functions.push(f.sig.ident.to_string());
        self.guards.push(guard_names(&f.block));
        syn::visit::visit_item_fn(self, f);
        self.guards.pop();
        self.functions.pop();
    }

    fn visit_block(&mut self, b: &'ast syn::Block) {
        if self.in_test
            && let Some(guards) = self.guards.last()
        {
            let function = self.functions.last().cloned().unwrap_or_default();
            for pair in b.stmts.windows(2) {
                if let Some(g) = dropped_guard(&pair[0], guards) {
                    Singles {
                        function: &function,
                        guard: g,
                        out: &mut self.sites,
                    }
                    .visit_stmt(&pair[1]);
                }
            }
        }
        syn::visit::visit_block(self, b);
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        let test = tests_hold(&f.attrs);
        self.functions.push(f.sig.ident.to_string());
        self.guards.push(guard_names(&f.block));
        self.with_test(test, |w| syn::visit::visit_impl_item_fn(w, f));
        self.guards.pop();
        self.functions.pop();
    }

    fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
        let test = tests_hold(&f.attrs);
        self.functions.push(f.sig.ident.to_string());
        self.guards.push(f.default.as_ref().map(guard_names).unwrap_or_default());
        self.with_test(test, |w| syn::visit::visit_trait_item_fn(w, f));
        self.guards.pop();
        self.functions.pop();
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        let checked = m
            .path
            .segments
            .last()
            .and_then(|s| Walk::checked_args(&s.ident.to_string()))
            .filter(|_| self.in_test);
        if let Some(n) = checked {
            // conformance: dropped-error — a macro without a list of expressions holds none, and a file that does not parse is a finding
            if let Ok(args) = m.parse_body_with(Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated) {
                let function = self.functions.last().cloned().unwrap_or_default();
                for e in args.iter().take(n) {
                    Reads {
                        function: &function,
                        out: &mut self.sites,
                    }
                    .visit_expr(e);
                }
            }
            return;
        }
        syn::visit::visit_macro(self, m);
    }
}

/// The direct lock-state reads in the assertions of one file's text. `test_file`: the whole file is test code.
///
/// # Errors
/// The text is no Rust.
pub fn scan(text: &str, test_file: bool) -> Result<Vec<Site>, syn::Error> {
    if !WORDS.iter().any(|w| text.contains(w)) {
        return Ok(Vec::new());
    }
    let file = syn::parse_file(text)?;
    let mut w = Walk {
        in_test: test_file,
        functions: Vec::new(),
        guards: Vec::new(),
        sites: Vec::new(),
    };
    w.visit_file(&file);
    w.sites.sort_by_key(|s| s.line);
    Ok(w.sites)
}

/// The files whose text can hold test code.
fn read(rel: &str) -> bool {
    rel.ends_with(".rs") && !rel.split('/').any(|s| s == "target" || s == "node_modules")
}

/// Whether the whole file is test code.
fn test_file(rel: &str) -> bool {
    is_test_file(rel) || rel.rsplit('/').next().is_some_and(|n| n.starts_with("testutil"))
}

/// The check.
pub struct C181;

impl Check for C181 {
    fn id(&self) -> &'static str {
        "C181"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a test reads a lock's state through paddock_testkit::lock::await_free or await_held, never once in an assertion"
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
                // Red: a path call (3), a try_lock verdict (4), a try_lock chain with unwrap (5), a method read with a message (6).
                (
                    "crates/a/tests/it/locks.rs",
                    "#[test]\nfn a() {\n    assert!(!is_held(&p));\n    assert_eq!(l.try_lock().is_err(), false);\n    assert!(locks.try_lock(id).unwrap().is_none());\n    assert!(!x.is_held_settled(&p), \"free\");\n}\n",
                ),
                // Red: a test item of a production file.
                (
                    "crates/b/src/lib.rs",
                    "pub fn real() {\n    assert!(is_held(&p));\n}\n#[cfg(test)]\nmod t {\n    #[test]\n    fn b() {\n        assert!(is_held(&p));\n    }\n}\n",
                ),
                // Red: a read right after the drop of a lock guard: an acquirer's poll (5) and a cache's single try_lock call (9).
                (
                    "crates/d/tests/it/drops.rs",
                    "#[test]\nfn d() {\n    let holder = rig.plant_holder(\"x\");\n    drop(holder);\n    assert_eq!(acq.poll(), Poll::Held);\n    let builder = f();\n    builder.try_lock().unwrap();\n    drop(builder);\n    assert!(c.try_hit(k).unwrap());\n}\n",
                ),
                // Green: the helper, a read bound to a name, production code and a message that names a read.
                (
                    "crates/c/tests/it/ok.rs",
                    "#[test]\nfn c() {\n    paddock_testkit::lock::await_free(\"free\", || is_held(&p));\n    await_held(\"held\", || l.try_lock().is_err());\n    let held = is_held(&p);\n    assert!(done, \"{}\", is_held(&p));\n    assert!(evidence.is_held());\n}\n",
                ),
                // Green: the read after a drop goes through the helper, and a drop of a value that is no lock guard.
                (
                    "crates/e/tests/it/settled.rs",
                    "#[test]\nfn e() {\n    let holder = rig.plant_holder(\"x\");\n    drop(holder);\n    await_free(\"free\", || acq.poll() == Poll::Held);\n    let tmp = make();\n    drop(tmp);\n    assert_eq!(acq.poll(), 1);\n}\n",
                ),
            ],
            expect: vec![
                ("crates/a/tests/it/locks.rs", 3),
                ("crates/a/tests/it/locks.rs", 4),
                ("crates/a/tests/it/locks.rs", 5),
                ("crates/a/tests/it/locks.rs", 6),
                ("crates/b/src/lib.rs", 8),
                ("crates/d/tests/it/drops.rs", 5),
                ("crates/d/tests/it/drops.rs", 9),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter().filter(|f| read(f)) {
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            let sites = match scan(&text, test_file(f)) {
                Ok(found) => found,
                Err(why) => {
                    findings.push(Finding::no_rust("C181", RULE, f, &why));
                    continue;
                }
            };
            for s in sites {
                findings.push(Finding::error(
                    "C181",
                    RULE,
                    f,
                    s.line,
                    format!(
                        "`{}` reads a lock's state in one look (`{}`): a just-released lock can read held for a moment",
                        s.function, s.read
                    ),
                    FIX,
                ));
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

    fn lines(text: &str, test_file: bool) -> Vec<(usize, String)> {
        scan(text, test_file).unwrap().into_iter().map(|s| (s.line, s.read)).collect()
    }

    #[test]
    fn a_direct_read_in_an_assert_of_a_test_file_is_a_site_at_the_read() {
        let t = "fn t() {\n    assert!(!slotfile::is_held(&p).unwrap());\n}\n";
        assert_eq!(lines(t, true), vec![(2, "is_held".to_string())]);
    }

    #[test]
    fn every_assert_macro_and_both_sides_of_an_equality_count() {
        let t =
            "fn t() {\n    assert_eq!(is_held_now(&p), false);\n    assert_ne!(true, is_locked(&p));\n    debug_assert!(is_held(&p));\n}\n";
        assert_eq!(lines(t, true).len(), 3);
    }

    #[test]
    fn a_try_lock_used_as_a_probe_is_a_site_but_a_bare_take_is_not() {
        let t = "fn t() {\n    assert!(f.try_lock().is_err());\n    assert!(f.try_lock().is_ok());\n    f.try_lock().unwrap();\n    assert!(f.metadata().is_ok());\n}\n";
        let got = lines(t, true);
        assert_eq!(got.iter().map(|(l, _)| *l).collect::<Vec<_>>(), vec![2, 3], "{got:?}");
    }

    #[test]
    fn a_read_given_to_the_helper_is_not_a_site() {
        let t = "fn t() {\n    await_free(\"x\", || is_held(&p));\n    paddock_testkit::lock::await_held(\"y\", || f.try_lock().is_err());\n}\n";
        assert!(lines(t, true).is_empty());
    }

    #[test]
    fn production_code_is_not_read_but_a_cfg_test_item_and_a_test_fn_are() {
        let t = "fn real() {\n    assert!(is_held(&p));\n}\n#[cfg(test)]\nmod m {\n    fn b() {\n        assert!(is_held(&p));\n    }\n}\n#[test]\nfn c() {\n    assert!(is_held(&p));\n}\n";
        assert_eq!(lines(t, false).iter().map(|(l, _)| *l).collect::<Vec<_>>(), vec![7, 12]);
        assert!(lines(t, false).iter().all(|(l, _)| *l != 2));
    }

    #[test]
    fn a_message_argument_and_a_read_bound_to_a_name_are_not_sites() {
        let t = "fn t() {\n    let held = is_held(&p);\n    assert!(done, \"{}\", is_held(&p));\n    assert!(held);\n}\n";
        assert!(lines(t, true).is_empty());
    }

    #[test]
    fn a_read_with_no_argument_is_a_value_method_not_a_probe() {
        let t = "fn t() {\n    assert!(evidence.is_held(), \"{evidence}\");\n    assert!(lock.is_held(&p));\n}\n";
        assert_eq!(lines(t, true), vec![(3, "is_held".to_string())]);
    }

    #[test]
    fn a_file_that_does_not_parse_is_an_error() {
        assert!(scan("fn t( { assert!(is_held(", true).is_err());
    }

    #[test]
    fn a_poll_asserted_right_after_a_lock_guard_is_dropped_is_a_site() {
        let t = "fn t() {\n    let holder = rig.plant_holder(\"x\");\n    drop(holder);\n    assert_eq!(acq.poll(), Poll::Held, \"free\");\n}\n";
        assert_eq!(lines(t, true), vec![(4, "drop(holder) then poll()".to_string())]);
    }

    #[test]
    fn a_single_try_lock_cache_call_right_after_a_drop_is_a_site_asserted_or_not() {
        let t = "fn t() {\n    let builder = open();\n    builder.try_lock().unwrap();\n    drop(builder);\n    assert!(c.try_hit(k, m, &b).unwrap());\n    let holder = open();\n    holder.try_lock_shared().unwrap();\n    drop(holder);\n    c.evict(k).unwrap();\n}\n";
        let got: Vec<(usize, String)> = lines(t, true);
        assert_eq!(
            got,
            vec![
                (5, "drop(builder) then try_hit()".to_string()),
                (9, "drop(holder) then evict()".to_string())
            ]
        );
    }

    #[test]
    fn those_reads_do_not_misfire() {
        // Not a lock guard; a statement between; the helper; production code; a read that is not right after the drop.
        let t = "fn t() {\n    let tmp = make();\n    drop(tmp);\n    assert_eq!(acq.poll(), 1);\n    let holder = rig.plant_holder(\"x\");\n    drop(holder);\n    settle();\n    assert_eq!(acq.poll(), 1);\n    let h2 = rig.plant_holder(\"y\");\n    drop(h2);\n    await_free(\"f\", || probe());\n    acq.poll();\n}\n";
        assert!(lines(t, true).is_empty(), "{:?}", lines(t, true));
        let prod = "fn real() {\n    let holder = rig.plant_holder(\"x\");\n    drop(holder);\n    assert_eq!(acq.poll(), 1);\n}\n";
        assert!(lines(prod, false).is_empty());
    }

    #[test]
    fn a_read_given_to_the_helper_right_after_a_drop_is_not_a_site() {
        let t = "fn t() {\n    let holder = rig.plant_holder(\"x\");\n    drop(holder);\n    await_free(\"f\", || acq.poll() == Poll::Held);\n}\n";
        assert!(lines(t, true).is_empty());
    }
}
