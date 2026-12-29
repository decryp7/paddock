//! C189: an app test that reads a file outside its app declares it in `textAudits` (user decision 270, 2026-12-05, option B; ER-33,
//! ER-42, ER-52; [`crate::text_audits`]). ER-21 class: **CI plans nothing of an inactive app, so a shared file that an inactive app's test
//! reads as text changes with no test run**. Pitwall's `service::tests::the_elevated_registration_touches_no_folder_the_user_controls`
//! reads the non-test text of `crates/paddock-proc/src/identity.rs`; the change passed its own trial (9746) and failed only on the
//! rule-54 run 9765. The planner now names such a test NOT MEASURED in CI and the push gate runs it (row `text-audits`), but
//! only for a test that is declared; this check finds the test that is not.
//!
//! Read: every tracked `.rs` file under `apps/<app>/` that holds `include_str!`, `include_bytes!` or `..`, parsed with `syn` (ER-42:
//! never a regex over the text). Only test code: a file under a `tests` folder or named `tests.rs`, `*_tests.rs`, `testutil*.rs`, and an
//! item marked `#[test]` or `#[cfg(test)]`. In one function (or `const` or `static`), two shapes name a path:
//!
//! 1. `include_str!("<path>")` or `include_bytes!("<path>")`: the path is relative to the file.
//! 2. A string literal with a `..` segment that is a path: the argument of `.join(..)`, of `Path::new`, `PathBuf::from` or a `std::fs` reader,
//!    or a piece of `concat!(env!("CARGO_MANIFEST_DIR"), "/../x")`: the path is relative to the package folder (cargo runs a test there).
//!    A literal elsewhere (a symlink target in an archive, a list of cases) is not a path read.
//!
//! A path that leaves `apps/<app>/` is an outside read and must be named by a `reads` entry of a `textAudits` entry in
//! `apps/<app>/paddock.ci.json` (a path, or a glob: `*` within a folder, `**` across folders). A folder (a path some declared entry lies
//! under) is declared by any entry below it. Each `textAudits` entry must also name a test function that exists in the app (a stale
//! declaration is a finding at the contract).
//!
//! **Blind spots, by design (a lexical check):** a root made in one function and joined in another (`fn root() -> PathBuf` returning
//! `CARGO_MANIFEST_DIR/../../../..`, joined in the test) is seen as a read of that folder, declared by any entry below it; a root computed
//! at run time (`ancestors()`, `git rev-parse`) is not seen; of macros only the arguments of `include_str!`, `include_bytes!` and `concat!` are
//! read, so a path inside `assert!`, `matches!` or `json!` is not seen. A finding is a place to read, not a proof.
//!
//! Cost per run: see docs/benchmarks.md, "C189 per run" (a text prefilter parses only the files that hold a word). Justification (PRINCIPLES,
//! one in, one out): it replaces no check; it holds the declarations that the planner and the `text-audits` row act on complete.
//!
//! **Errors, blocking (mode gate) from day one** (user decision 530). Lists only shrink (ER-46): no baseline, no waiver. Rust host only.

use super::finding::Finding;
use super::record::Precondition;
use super::util::test_code::tests_hold;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use crate::text_audits::{self, Audit};
use paddock_repo_graph::model::os::is_test_file;
use proc_macro2::{TokenStream, TokenTree};
use syn::visit::Visit;

/// The rule field: no numbered rule yet (it is user decision 270), so the field is 0 and the message names the decision.
const RULE: u32 = 0;

const FIX_UNDECLARED: &str = "Name the file in `textAudits` of the app's paddock.ci.json (`package`, the test's path inside it as `test`, and `reads`): the planner then names the test NOT MEASURED in CI while the app is inactive, and `./dev check --pre-push` runs it (decision 270). Or stop the test reading a file outside its app.";
const FIX_STALE: &str =
    "Fix the `test` of this `textAudits` entry (the function's path inside its package) or delete the entry when the test is gone.";

/// Calls whose first argument, a string literal, is a path (`Path::new`, `PathBuf::from`, the readers of `std::fs`).
const PATH_CALLS: [&str; 7] = ["new", "from", "read_to_string", "read", "read_dir", "metadata", "open"];

/// One outside read in test code.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Site {
    /// 1-based line of the literal or macro.
    pub line: usize,
    /// The function (or const) around it.
    pub function: String,
    /// The path it names, repository-relative and normalised (empty: the repository root).
    pub path: String,
}

/// What one function, const or static holds.
#[derive(Default)]
struct Frame {
    name: String,
    in_test: bool,
    /// `(line, path)` of `include_str!` and `include_bytes!`, as written.
    includes: Vec<(usize, String)>,
    /// `(line, literal)` of the string literals with a `..` segment.
    dots: Vec<(usize, String)>,
}

/// Where the file lives, for resolving paths.
struct Place {
    /// The file's folder, repository-relative.
    file_dir: String,
    /// The package folder (the nearest one with a `Cargo.toml`), repository-relative.
    package_dir: String,
    /// `apps/<app>`.
    app_dir: String,
}

struct Walk<'a> {
    place: &'a Place,
    test_file: bool,
    test_depth: usize,
    frames: Vec<Frame>,
    sites: Vec<Site>,
    /// Names of every function seen (for the stale-declaration look).
    functions: Vec<String>,
}

/// `base/rel` with `.` and `..` folded; `None` when it climbs above the repository root.
fn resolve(base: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

fn has_dots(lit: &str) -> bool {
    lit.split('/').any(|s| s == "..")
}

impl Walk<'_> {
    fn frame(&mut self) -> Option<&mut Frame> {
        self.frames.last_mut()
    }

    fn lit(&mut self, line: usize, text: String) {
        if has_dots(&text)
            && let Some(f) = self.frame()
        {
            f.dots.push((line, text));
        }
    }

    fn tokens(&mut self, ts: TokenStream) {
        for t in ts {
            match t {
                TokenTree::Group(g) => self.tokens(g.stream()),
                TokenTree::Literal(l) => {
                    // conformance: dropped-error — a literal that is no string holds none
                    if let Ok(syn::Lit::Str(s)) = syn::parse_str::<syn::Lit>(&l.to_string()) {
                        self.lit(l.span().start().line, s.value());
                    }
                }
                _ => {}
            }
        }
    }

    /// Runs `run` over what stands under `attrs`.
    fn below(&mut self, attrs: &[syn::Attribute], run: impl FnOnce(&mut Self)) {
        let marked = usize::from(tests_hold(attrs));
        self.test_depth += marked;
        run(self);
        self.test_depth -= marked;
    }

    fn enter(&mut self, name: &syn::Ident, attrs: &[syn::Attribute], run: impl FnOnce(&mut Self)) {
        self.below(attrs, |w| w.function(name, run));
    }

    fn function(&mut self, name: &syn::Ident, run: impl FnOnce(&mut Self)) {
        self.functions.push(name.to_string());
        self.frames.push(Frame {
            name: name.to_string(),
            in_test: self.test_file || self.test_depth > 0,
            ..Frame::default()
        });
        run(self);
        if let Some(f) = self.frames.pop() {
            self.finish(f);
        }
    }

    fn finish(&mut self, f: Frame) {
        if !f.in_test {
            return;
        }
        let mut found: Vec<(usize, Option<String>)> = Vec::new();
        for (line, rel) in &f.includes {
            found.push((*line, resolve(&self.place.file_dir, rel)));
        }
        for (line, lit) in &f.dots {
            found.push((*line, resolve(&self.place.package_dir, lit.trim_start_matches('/'))));
        }
        let inside = format!("{}/", self.place.app_dir);
        for (line, path) in found {
            // A path above the repository root is not one of ours; a path inside the app is the app's own.
            let Some(path) = path else { continue };
            if path == self.place.app_dir || path.starts_with(&inside) {
                continue;
            }
            let site = Site {
                line,
                function: f.name.clone(),
                path,
            };
            if !self.sites.contains(&site) {
                self.sites.push(site);
            }
        }
    }
}

impl<'ast> Visit<'ast> for Walk<'_> {
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        self.below(&m.attrs, |w| syn::visit::visit_item_mod(w, m));
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        self.below(&i.attrs, |w| syn::visit::visit_item_impl(w, i));
    }

    fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
        self.enter(&f.sig.ident, &f.attrs, |w| syn::visit::visit_trait_item_fn(w, f));
    }

    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.enter(&f.sig.ident, &f.attrs, |w| syn::visit::visit_item_fn(w, f));
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        self.enter(&f.sig.ident, &f.attrs, |w| syn::visit::visit_impl_item_fn(w, f));
    }

    fn visit_item_const(&mut self, c: &'ast syn::ItemConst) {
        self.enter(&c.ident, &c.attrs, |w| syn::visit::visit_item_const(w, c));
    }

    fn visit_item_static(&mut self, s: &'ast syn::ItemStatic) {
        self.enter(&s.ident, &s.attrs, |w| syn::visit::visit_item_static(w, s));
    }

    /// `x.join("..")`: a path built from a literal.
    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        if m.method == "join"
            && m.args.len() == 1
            && let Some(syn::Expr::Lit(l)) = m.args.first()
            && let syn::Lit::Str(s) = &l.lit
        {
            self.lit(s.span().start().line, s.value());
        }
        syn::visit::visit_expr_method_call(self, m);
    }

    /// `Path::new("..")`, `PathBuf::from("..")` and `std::fs::read_to_string("..")`: a path given as a literal.
    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func
            && let Some(last) = p.path.segments.last()
            && PATH_CALLS.contains(&last.ident.to_string().as_str())
            && let Some(syn::Expr::Lit(l)) = c.args.first()
            && let syn::Lit::Str(s) = &l.lit
        {
            self.lit(s.span().start().line, s.value());
        }
        syn::visit::visit_expr_call(self, c);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        let name = m.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
        if matches!(name.as_str(), "include_str" | "include_bytes") {
            let line = m.path.segments.last().map_or(1, |s| s.ident.span().start().line);
            if let Ok(s) = syn::parse2::<syn::LitStr>(m.tokens.clone())
                && let Some(f) = self.frame()
            {
                f.includes.push((line, s.value()));
            }
        } else if name == "concat" {
            // `concat!(env!("CARGO_MANIFEST_DIR"), "/../x")`: a path built at compile time.
            self.tokens(m.tokens.clone());
        }
        syn::visit::visit_macro(self, m);
    }
}

/// The outside reads of one file's text, in source order, and the names of its functions. `test_file`: the whole file is test code.
///
/// # Errors
/// The text is no Rust.
pub fn scan(text: &str, rel: &str, package_dir: &str, test_file: bool) -> Result<(Vec<Site>, Vec<String>), syn::Error> {
    let Some(app) = rel.strip_prefix("apps/").and_then(|r| r.split('/').next()) else {
        return Ok((Vec::new(), Vec::new()));
    };
    let file = syn::parse_file(text)?;
    let place = Place {
        file_dir: rel.rsplit_once('/').map_or(String::new(), |(d, _)| d.to_string()),
        package_dir: package_dir.to_string(),
        app_dir: format!("apps/{app}"),
    };
    let mut w = Walk {
        place: &place,
        test_file,
        test_depth: 0,
        frames: Vec::new(),
        sites: Vec::new(),
        functions: Vec::new(),
    };
    w.visit_file(&file);
    w.sites.sort_by_key(|s| s.line);
    Ok((w.sites, w.functions))
}

/// Whether `path` (a file, or a folder some declaration lies under) is named by `audits`' `reads`.
pub fn declared(audits: &[Audit], path: &str) -> bool {
    let under = if path.is_empty() { String::new() } else { format!("{path}/") };
    audits
        .iter()
        .flat_map(|a| &a.reads)
        .any(|g| crate::gates::tree::glob_regex(g).is_match(path) || g.starts_with(&under) && !g.starts_with("apps/"))
}

/// The files whose text can hold a read.
fn read(rel: &str) -> bool {
    rel.starts_with("apps/") && rel.ends_with(".rs") && !rel.split('/').any(|s| s == "target" || s == "node_modules")
}

/// Whether the whole file is test code.
fn test_file(rel: &str) -> bool {
    is_test_file(rel) || rel.rsplit('/').next().is_some_and(|n| n.starts_with("testutil"))
}

/// The nearest folder of `rel` that holds a `Cargo.toml` among `files`.
fn package_of(rel: &str, files: &std::collections::HashSet<&str>) -> String {
    let mut dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
    while !dir.is_empty() {
        if files.contains(format!("{dir}/Cargo.toml").as_str()) {
            return dir.to_string();
        }
        dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
    }
    String::new()
}

/// The check.
pub struct C189;

impl Check for C189 {
    fn id(&self) -> &'static str {
        "C189"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "an app test that reads a file outside its app declares it in textAudits (decision 270)"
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
                ("apps/a/crates/c/Cargo.toml", ""),
                (
                    "apps/a/paddock.ci.json",
                    "{\"textAudits\": [{\"package\": \"c\", \"test\": \"tests::gone\", \"reads\": [\"crates/x/src/y.rs\"]}]}",
                ),
                // Red: an include_str! out of the app (line 4), a `..` literal out of the app (line 8) and, in the contract, an entry whose
                // test does not exist (line 1).
                (
                    "apps/a/crates/c/src/lib.rs",
                    "#[cfg(test)]\nmod tests {\n    #[test]\n    fn reads_a() { let _ = include_str!(\"../../../../../crates/z/src/z.rs\"); }\n    #[test]\n    fn reads_b() {\n        let _ = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\"))\n            .join(\"../../../../.gitea/w.yml\");\n    }\n}\n",
                ),
                // Green: a read the contract of app b declares, a read inside the app, and an outside read in production code.
                ("apps/b/crates/c/Cargo.toml", ""),
                (
                    "apps/b/paddock.ci.json",
                    "{\"textAudits\": [{\"package\": \"c\", \"test\": \"tests::declared\", \"reads\": [\"crates/x/src/*.rs\"]}]}",
                ),
                (
                    "apps/b/crates/c/src/lib.rs",
                    "pub const LICENSE: &str = include_str!(\"../../../../../LICENSE\");\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn declared() { let _ = include_str!(\"../../../../../crates/x/src/y.rs\"); }\n    #[test]\n    fn inside() { let _ = include_str!(\"../Cargo.toml\"); }\n}\n",
                ),
            ],
            expect: vec![
                ("apps/a/crates/c/src/lib.rs", 4),
                ("apps/a/crates/c/src/lib.rs", 8),
                ("apps/a/paddock.ci.json", 1),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        let files = ctx.files();
        let set: std::collections::HashSet<&str> = files.iter().map(String::as_str).collect();
        // The declarations of each app (a malformed one is a finding at its contract, never "none").
        let mut audits: std::collections::BTreeMap<String, Vec<Audit>> = std::collections::BTreeMap::new();
        for f in files.iter() {
            let Some(app) = f.strip_prefix("apps/").and_then(|r| r.strip_suffix("/paddock.ci.json")) else {
                continue;
            };
            if app.contains('/') {
                continue;
            }
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            match crate::ci_run::contract::parse_text(&text).and_then(|v| text_audits::parse(app, &v)) {
                Ok(a) => {
                    audits.insert(app.to_string(), a);
                }
                Err(why) => findings.push(Finding::error("C189", RULE, f, 1, why, FIX_STALE)),
            }
        }
        let mut functions: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> = std::collections::BTreeMap::new();
        for f in files.iter().filter(|f| read(f)) {
            let Some(text) = ctx.read(f) else { continue };
            let app = f.split('/').nth(1).unwrap_or_default().to_string();
            // The prefilter: a file with none of these words has no read and no declared test to find in it.
            let wanted = audits.get(&app).is_some_and(|a| a.iter().any(|x| text.contains(x.function())));
            if !text.contains("include_str") && !text.contains("include_bytes") && !text.contains("..") && !wanted {
                continue;
            }
            probes += 1;
            let (sites, names) = match scan(&text, f, &package_of(f, &set), test_file(f)) {
                Ok(found) => found,
                Err(why) => {
                    findings.push(Finding::no_rust("C189", RULE, f, &why));
                    continue;
                }
            };
            functions.entry(app.clone()).or_default().extend(names);
            let own = audits.get(&app).map(Vec::as_slice).unwrap_or_default();
            for s in sites.iter().filter(|s| !declared(own, &s.path)) {
                findings.push(Finding::error(
                    "C189",
                    RULE,
                    f,
                    s.line,
                    format!(
                        "test code `{}` reads `{}`, a file outside apps/{app}, and no `textAudits` entry of apps/{app}/paddock.ci.json declares it: CI plans nothing of an inactive app, so a change to that file runs no test of it (decision 270)",
                        s.function,
                        if s.path.is_empty() { "<the repository root>" } else { &s.path }
                    ),
                    FIX_UNDECLARED,
                ));
            }
        }
        for (app, list) in &audits {
            for a in list {
                if !functions.get(app).is_some_and(|n| n.contains(a.function())) {
                    findings.push(Finding::error(
                        "C189",
                        RULE,
                        &format!("apps/{app}/paddock.ci.json"),
                        1,
                        format!(
                            "`textAudits` names the test `{}` and no function of that name exists in apps/{app}",
                            a.test
                        ),
                        FIX_STALE,
                    ));
                }
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: probes > 0 || ctx.is_in_memory(),
                detail: format!("{probes} files read"),
            },
        }
    }
}
