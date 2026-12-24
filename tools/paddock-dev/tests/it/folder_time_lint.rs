//! Code sets a file's or folder's modification time through `paddock_env::file_time::set_modified` (tests: `paddock_testkit::file_time::
//! set_folder_time`, which delegates to it), never by hand with `File::open(..)` and `.set_modified(..)` (user decision 273,
//! 2026-12-05; widened to production code the same day).
//!
//! The class (ER-21): `File::open` asks for read access only, and on Windows it cannot open a folder at all (`CreateFileW` needs
//! `FILE_FLAG_BACKUP_SEMANTICS` for a directory and `FILE_WRITE_ATTRIBUTES` to set a time), so the hand-made form fails there with
//! "Access is denied" (os error 5) while it passes on macOS and Linux. In a test it went red on the Windows runner three times before
//! this audit: CI run 7904 (`ci_isolation::folders`), CI run 8976 (`disk::temp`) and nightly 9727 (`heavy_install`). In production
//! code the error was discarded (`let _ = ..`), so the time was silently never set: the tool cache's and the dev-tool store's "used
//! now" marks (the eviction order) were lost on Windows.
//!
//! What it reads: every Rust file under `tools/`, `crates/` and `apps/`, parsed with `syn` (the language's own parser, ER-42). A finding is a
//! `.set_modified(..)` called on the handle of a `File::open(..)` call (directly, through `.unwrap()`, `.expect(..)` or `?`, or in the
//! closure of `.and_then(..)` or `.map(..)` on it), in test or product code. An item gated off Windows (`#[cfg(unix)]`,
//! `#[cfg(all(test, unix))]`, `#[cfg(not(windows))]`) is not a finding. A handle kept in a variable of the same function is
//! followed too (`let f = File::open(..)?; f.set_modified(..)`, `if let Ok(f) = File::open(..) { f.set_modified(..) }`): a read-only
//! handle cannot set a time on a file either (no `FILE_WRITE_ATTRIBUTES`), so it is no false positive on files. Blind spots, so a
//! finding is a place to read and a clean scan is not a proof: a handle passed to another function or returned, and a runtime guard
//! (`if cfg!(windows) { return; }`).
//!
//! It blocks (ER-41): written 2026-12-05 as report-only (branch fix/heavy-install-windows-folder-time), it has had 0 findings on the real
//! tree, and the review date 2026-12-19 passed, so it blocks from 2026-12-21. A split `File::open(..)` chain in a
//! closure went through the push hook on feat/runs-timeline for exactly this reason: a report-only check prints a line nobody reads. The
//! positive control below goes red when the detector goes blind (ER-33), and `member_audits` fails when this module leaves the
//! `member-audits` profile.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use syn::visit::Visit;

/// The text of a `cfg` attribute's condition, or `None` for another attribute.
fn cfg_condition(attr: &syn::Attribute) -> Option<String> {
    if !attr.path().is_ident("cfg") {
        return None;
    }
    match &attr.meta {
        syn::Meta::List(list) => Some(list.tokens.to_string().replace(' ', "")),
        _ => None,
    }
}

/// Whether `attrs` mark test code (`#[test]`, or a `cfg` that needs `test`).
fn marks_test(attrs: &[syn::Attribute]) -> bool {
    attrs
        .iter()
        .any(|a| a.path().is_ident("test") || cfg_condition(a).is_some_and(|c| c.contains("test") && !c.contains("not(test")))
}

/// Whether `attrs` gate the item off Windows (`unix`, `not(windows)`, `not(target_os="windows")`).
fn gated_off_windows(attrs: &[syn::Attribute]) -> bool {
    attrs
        .iter()
        .filter_map(cfg_condition)
        .any(|c| (c.contains("unix") && !c.contains("not(unix")) || c.contains("not(windows)") || c.contains("not(target_os=\"windows\")"))
}

/// Whether `e` opens a read-only handle: a call of `File::open` (any path that ends in it), or `File::options()` /
/// `OpenOptions::new()` with `.read(..)`, without `.write(..)` or `.append(..)`, ended by `.open(..)` (the fourth form of this class,
/// found by the review of fix/nightly-tmp-windows-2 on 2026-12-24).
fn is_file_open(e: &syn::Expr) -> bool {
    if let syn::Expr::MethodCall(open) = e {
        if open.method != "open" {
            return false;
        }
        let (mut at, mut read) = (&*open.receiver, false);
        while let syn::Expr::MethodCall(m) = at {
            if m.method == "write" || m.method == "append" {
                return false;
            }
            read |= m.method == "read";
            at = &m.receiver;
        }
        return read && (is_call_of(at, "File", "options") || is_call_of(at, "OpenOptions", "new"));
    }
    is_call_of(e, "File", "open")
}

/// Whether `e` is a call of a path that ends in `owner::name`.
fn is_call_of(e: &syn::Expr, owner: &str, name: &str) -> bool {
    let syn::Expr::Call(call) = e else { return false };
    let syn::Expr::Path(p) = &*call.func else { return false };
    let segs: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
    segs.len() >= 2 && segs[segs.len() - 2] == owner && segs[segs.len() - 1] == name
}

/// `e` without the `.unwrap()`, `.expect(..)`, `?` and parentheses around it.
fn peeled(mut e: &syn::Expr) -> &syn::Expr {
    loop {
        e = match e {
            syn::Expr::MethodCall(m) if m.method == "unwrap" || m.method == "expect" => &m.receiver,
            syn::Expr::Try(t) => &t.expr,
            syn::Expr::Paren(p) => &p.expr,
            _ => return e,
        };
    }
}

/// Whether an expression calls `.set_modified(..)` anywhere inside it.
fn calls_set_modified(e: &syn::Expr) -> bool {
    struct Find(bool);
    impl<'ast> Visit<'ast> for Find {
        fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
            self.0 |= m.method == "set_modified";
            syn::visit::visit_expr_method_call(self, m);
        }
    }
    let mut f = Find(false);
    f.visit_expr(e);
    f.0
}

/// What one file holds, before what its parent module adds is known: each hand-made call and each `mod name;` declared without a body,
/// with whether the code around it is test code and whether it is gated off Windows.
#[derive(Default)]
struct Analysis {
    /// `(line, test, off Windows)` of each hand-made call.
    calls: Vec<(usize, bool, bool)>,
    /// `(module name, test, off Windows)` of each `mod name;` whose body is another file.
    children: Vec<(String, bool, bool)>,
    /// Calls `.created()`, the creation time of a file.
    reads_created: bool,
    /// Sets a file's time: `.set_modified(..)`, `set_modified(..)` or `set_folder_time(..)`.
    sets_time: bool,
}

struct Scan {
    /// Per function: the names bound to a `File::open(..)` handle (`let f = File::open(p)?;`, `if let Ok(f) = File::open(p)`), so
    /// `f.set_modified(..)` later in the same function is a finding. A name bound again to something else is dropped.
    opened: Vec<std::collections::HashSet<String>>,
    /// Inside test code (an enclosing item, or the file's own inner attributes).
    test: Vec<bool>,
    /// Inside an item gated off Windows.
    off_windows: Vec<bool>,
    found: Analysis,
}

impl Scan {
    fn within(&mut self, attrs: &[syn::Attribute], visit: impl FnOnce(&mut Self)) {
        let test = *self.test.last().unwrap() || marks_test(attrs);
        let off = *self.off_windows.last().unwrap() || gated_off_windows(attrs);
        self.test.push(test);
        self.off_windows.push(off);
        visit(self);
        self.test.pop();
        self.off_windows.pop();
    }
}

impl<'ast> Visit<'ast> for Scan {
    fn visit_item_fn(&mut self, i: &'ast syn::ItemFn) {
        self.opened.push(Default::default());
        self.within(&i.attrs, |s| syn::visit::visit_item_fn(s, i));
        self.opened.pop();
    }
    fn visit_item_mod(&mut self, i: &'ast syn::ItemMod) {
        self.within(&i.attrs, |s| {
            if i.content.is_none() {
                let (test, off) = (*s.test.last().unwrap(), *s.off_windows.last().unwrap());
                s.found.children.push((i.ident.to_string(), test, off));
            }
            syn::visit::visit_item_mod(s, i);
        });
    }
    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        self.within(&i.attrs, |s| syn::visit::visit_item_impl(s, i));
    }
    fn visit_impl_item_fn(&mut self, i: &'ast syn::ImplItemFn) {
        self.opened.push(Default::default());
        self.within(&i.attrs, |s| syn::visit::visit_impl_item_fn(s, i));
        self.opened.pop();
    }
    fn visit_local(&mut self, i: &'ast syn::Local) {
        if let syn::Pat::Ident(id) = &i.pat {
            let name = id.ident.to_string();
            let opens = i.init.as_ref().is_some_and(|init| is_file_open(peeled(&init.expr)));
            if let Some(set) = self.opened.last_mut() {
                if opens {
                    set.insert(name);
                } else {
                    set.remove(&name);
                }
            }
        }
        self.within(&i.attrs, |s| syn::visit::visit_local(s, i));
    }
    fn visit_expr_let(&mut self, i: &'ast syn::ExprLet) {
        // `if let Ok(f) = File::open(p)`
        if let (syn::Pat::TupleStruct(ts), true) = (&*i.pat, is_file_open(peeled(&i.expr)))
            && ts.path.is_ident("Ok")
            && let Some(syn::Pat::Ident(id)) = ts.elems.first()
            && let Some(set) = self.opened.last_mut()
        {
            set.insert(id.ident.to_string());
        }
        syn::visit::visit_expr_let(self, i);
    }
    fn visit_expr_block(&mut self, i: &'ast syn::ExprBlock) {
        self.within(&i.attrs, |s| syn::visit::visit_expr_block(s, i));
    }
    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func {
            self.found.sets_time |= p
                .path
                .segments
                .last()
                .is_some_and(|s| s.ident == "set_folder_time" || s.ident == "set_modified");
        }
        syn::visit::visit_expr_call(self, c);
    }
    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        self.found.reads_created |= m.method == "created" && m.args.is_empty();
        self.found.sets_time |= m.method == "set_modified";
        // An attribute on the statement's expression (`#[cfg(unix)] File::open(..)...;`) stands on its outermost call.
        self.within(&m.attrs, |s| {
            let on_kept_handle = m.method == "set_modified"
                && matches!(&*m.receiver, syn::Expr::Path(p) if p.path.get_ident().is_some_and(|id| s.opened.last().is_some_and(|set| set.contains(&id.to_string()))));
            let hand_made = on_kept_handle
                || (m.method == "set_modified" && is_file_open(peeled(&m.receiver)))
                || ((m.method == "and_then" || m.method == "map")
                    && is_file_open(peeled(&m.receiver))
                    && m.args.iter().any(calls_set_modified));
            if hand_made {
                let (test, off) = (*s.test.last().unwrap(), *s.off_windows.last().unwrap());
                s.found.calls.push((m.method.span().start().line, test, off));
            }
            syn::visit::visit_expr_method_call(s, m);
        });
    }
}

/// What `text` (a Rust file) holds. A file that does not parse is an error, never a clean file (ER-33).
fn analyse(text: &str) -> Result<Analysis, String> {
    let file = syn::parse_file(text).map_err(|e| e.to_string())?;
    let mut s = Scan {
        opened: Vec::new(),
        test: vec![false],
        off_windows: vec![false],
        found: Analysis::default(),
    };
    s.within(&file.attrs, |s| syn::visit::visit_file(s, &file));
    Ok(s.found)
}

/// Whether a file both reads creation times and ages files by hand: macOS moves the creation time back with the changed one and Linux
/// and Windows do not, so such a test is green on a Mac and red elsewhere (2026-12-24, four tests of `ci_isolation::git_copies`).
fn ages_what_it_reads_by_creation(a: &Analysis) -> bool {
    a.reads_created && a.sets_time
}

/// The findings of `a` as `(line, in test code)`, given what the file's parent modules say: it is test code (`test`) or gated off
/// Windows (`off`). Test and product code are both findings; the flag only names which in the report.
fn findings(a: &Analysis, test: bool, off: bool) -> Vec<(usize, bool)> {
    a.calls
        .iter()
        .filter(|&&(_, _, o)| !(o || off))
        .map(|&(line, t, _)| (line, t || test))
        .collect()
}

/// The `(line, in test code)` of each hand-made time setting of one file whose parent modules add nothing; `in_tests` says it is under
/// a `tests` folder.
fn hand_made(text: &str, in_tests: bool) -> Result<Vec<(usize, bool)>, String> {
    Ok(findings(&analyse(text)?, in_tests, false))
}

/// The files a `mod name;` of `file` may live in: `name.rs` and `name/mod.rs` beside a `mod.rs`, `lib.rs` or `main.rs`, else in the
/// folder named after the file.
fn child_files(file: &Path, name: &str) -> [PathBuf; 2] {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let dir = match stem.as_ref() {
        "mod" | "lib" | "main" => file.parent().unwrap().to_path_buf(),
        _ => file.parent().unwrap().join(stem.as_ref()),
    };
    [dir.join(format!("{name}.rs")), dir.join(name).join("mod.rs")]
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if name != "target" && name != "node_modules" && !name.starts_with('.') {
                rust_files(&p, out);
            }
        } else if name.ends_with(".rs") {
            out.push(p);
        }
    }
}

/// `(file, line, in test code)` of every finding under `root`'s `tools`, `crates` and `apps`, files relative to `root` with `/`, and the count of files read.
fn scan(root: &Path) -> (Vec<(String, usize, bool)>, usize) {
    let mut files = Vec::new();
    rust_files(&root.join("tools"), &mut files);
    rust_files(&root.join("crates"), &mut files);
    rust_files(&root.join("apps"), &mut files);
    let rel = |f: &Path| paddock_testkit::path::text(f.strip_prefix(root).unwrap());
    let mut parsed = std::collections::BTreeMap::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap_or_else(|e| panic!("cannot read {}: {e}", rel(f)));
        let a = analyse(&text).unwrap_or_else(|e| panic!("{} does not parse: {e}", rel(f)));
        // A file under a `tests` folder is test code whatever its parent says.
        let in_tests = rel(f).split('/').any(|part| part == "tests");
        parsed.insert(f.clone(), (a, in_tests, false));
    }
    // What a parent module says reaches the files of its `mod name;` declarations (an inner `#![cfg(unix)]`, a `#[cfg(test)] mod
    // tests;`), and on down: repeated until nothing changes, at most once per level of the deepest module tree.
    loop {
        let mut changed = false;
        let decls: Vec<(PathBuf, bool, bool)> = parsed
            .iter()
            .flat_map(|(f, (a, test, off))| {
                a.children
                    .iter()
                    .flat_map(move |(name, t, o)| child_files(f, name).into_iter().map(move |c| (c, *t || *test, *o || *off)))
            })
            .collect();
        for (child, test, off) in decls {
            if let Some((_, t, o)) = parsed.get_mut(&child)
                && ((test && !*t) || (off && !*o))
            {
                (*t, *o) = (*t || test, *o || off);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut out = Vec::new();
    for (f, (a, test, off)) in &parsed {
        out.extend(findings(a, *test, *off).into_iter().map(|(l, t)| (rel(f), l, t)));
    }
    (out, files.len())
}

/// The files of `root` that read a creation time and set a file time. The setters' own files define, and do not read, so none is left out.
fn aging_beside_creation(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    for dir in ["tools", "crates", "apps"] {
        rust_files(&root.join(dir), &mut files);
    }
    let rel = |f: &Path| paddock_testkit::path::text(f.strip_prefix(root).unwrap());
    files
        .iter()
        .filter(|f| {
            let a = analyse(&std::fs::read_to_string(f).unwrap()).unwrap_or_else(|e| panic!("{} does not parse: {e}", rel(f)));
            ages_what_it_reads_by_creation(&a)
        })
        .map(|f| rel(f))
        .collect()
}

#[test]
fn no_file_that_reads_a_creation_time_ages_files_by_hand() {
    let found = aging_beside_creation(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    assert!(
        found.is_empty(),
        "these read a creation time and set a file time: {found:?}. Next step: judge the times as values with a passed-in `now`"
    );
    // The positive control, and the two halves alone, which are fine.
    let reads = "fn f(m: &Metadata) { m.created(); }\n";
    for (text, want) in [
        (
            format!("{reads}#[cfg(test)]\nmod tests {{ #[test] fn t() {{ set_folder_time(&p, t); }} }}\n"),
            true,
        ),
        (format!("{reads}fn g(f: &File) {{ f.set_modified(t); }}\n"), true),
        (reads.to_string(), false),
        (
            "#[test]\nfn t() { paddock_testkit::file_time::set_folder_time(&p, t); }\n".to_string(),
            false,
        ),
    ] {
        assert_eq!(ages_what_it_reads_by_creation(&analyse(&text).unwrap()), want, "{text}");
    }
}

#[test]
fn no_code_under_tools_crates_or_apps_sets_a_time_through_file_open() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (found, read) = scan(&repo);
    assert!(read > 1500, "the scan read only {read} files: wrong root?");
    for (file, line, test) in &found {
        let what = if *test { "a test" } else { "production code" };
        println!(
            "::warning file={file},line={line}::{what} sets a time with File::open(..) and .set_modified(..), which is \"Access is denied\" on Windows for a folder. Next step: call paddock_env::file_time::set_modified (a test: paddock_testkit::file_time::set_folder_time), or gate the item with #[cfg(unix)]"
        );
    }
    assert!(found.is_empty(), "{} hand-made time setting(s): {found:?}", found.len());
}

/// ER-33, the positive control: each hand-made form, in test or product code, is found, and the forms the audit allows are not, so a detector that
/// went blind or flags everything fails here; a file that does not parse is an error, not a clean file.
#[test]
fn each_hand_made_form_is_found_and_the_allowed_forms_are_not() {
    let flagged = [
        "#[test]\nfn t() {\n    std::fs::File::open(&p).unwrap().set_modified(t).unwrap();\n}\n",
        "#[cfg(test)]\nmod tests {\n    fn age(p: &Path) {\n        File::open(p).expect(\"open\").set_modified(t).unwrap();\n    }\n}\n",
        "#[test]\nfn t() -> std::io::Result<()> {\n    File::open(&p)?.set_modified(t)\n}\n",
        "#[test]\nfn t() {\n    let _ = std::fs::File::open(&p).and_then(|f| f.set_modified(t));\n}\n",
        "#[test]\nfn t() {\n    File::options().read(true).open(&p).unwrap().set_modified(t).unwrap();\n}\n",
        "#[test]\nfn t() {\n    let f = std::fs::OpenOptions::new().read(true).open(&p).unwrap();\n    f.set_modified(t).unwrap();\n}\n",
    ];
    for text in flagged {
        let found = hand_made(text, false).unwrap();
        assert!(found.len() == 1 && found[0].1, "not found as test code:\n{text}");
    }
    // Product code (no test attribute anywhere) is found too, and named as product.
    let product = [
        "fn touch(p: &Path) {\n    let _ = File::open(p).and_then(|f| f.set_modified(t));\n}\n",
        "fn touch(p: &Path) {\n    if let Ok(f) = std::fs::File::open(p) {\n        let _ = f.set_modified(t);\n    }\n}\n",
        "fn touch(p: &Path) -> std::io::Result<()> {\n    File::open(p)?.set_modified(t)\n}\n",
    ];
    assert_eq!(hand_made(product[0], false).unwrap(), [(2, false)], "product code is not found");
    // A handle kept in a variable of the same function: `if let Ok(f)` and `let f = ..?` (line of the `set_modified`).
    assert_eq!(
        hand_made(product[1], false).unwrap(),
        [(3, false)],
        "the if-let handle is not found"
    );
    assert_eq!(hand_made(product[2], false).unwrap(), [(2, false)], "product code is not found");
    assert_eq!(
        hand_made(
            "fn touch(p: &Path) -> std::io::Result<()> {\n    let f = File::open(p)?;\n    f.set_modified(t)\n}\n",
            false
        )
        .unwrap(),
        [(3, false)],
        "the let handle is not found"
    );
    assert_eq!(
        hand_made(
            "fn age(p: &Path) {\n    File::open(p).unwrap().set_modified(t).unwrap();\n}\n",
            true
        )
        .unwrap(),
        [(2, true)],
        "a file under tests/ is test code"
    );
    // The shape of a retention test (branch feat/runs-timeline, 2026-12-21): a closure inside a test, the chain split over lines, the
    // folder in a variable named `d`. It went through the push hook and the touched tests unflagged because this audit was
    // report-only then; the detector sees it.
    let split = "#[test]\nfn t() {\n    let make = |name: &str| {\n        let d = root.join(name);\n        std::fs::File::open(&d)\n            .unwrap()\n            .set_modified(now)\n            .unwrap();\n        d\n    };\n}\n";
    assert_eq!(
        hand_made(split, false).unwrap(),
        [(7, true)],
        "the split chain in a closure is not found"
    );
    let allowed = [
        // Product code gated off Windows.
        "#[cfg(unix)]\nfn touch(p: &Path) {\n    let _ = File::open(p).and_then(|f| f.set_modified(t));\n}\n",
        // The shared production setter.
        "fn touch(p: &Path) {\n    let _ = paddock_env::file_time::set_modified(p, t);\n}\n",
        // Gated off Windows, at every level an attribute can stand.
        "#[cfg(all(test, unix))]\nmod tests {\n    #[test]\n    fn t() { File::open(&p).unwrap().set_modified(t).unwrap(); }\n}\n",
        "#[cfg(test)]\nmod tests {\n    #[cfg(unix)]\n    #[test]\n    fn t() { File::open(&p).unwrap().set_modified(t).unwrap(); }\n}\n",
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        #[cfg(not(windows))]\n        let _ = File::open(&p).unwrap().set_modified(t);\n    }\n}\n",
        // The shared setter, and a handle opened through `File::options` (outside this audit: writing a file's time that way works).
        "#[test]\nfn t() { paddock_testkit::file_time::set_folder_time(&p, t); }\n",
        "#[test]\nfn t() { File::options().write(true).open(&p).unwrap().set_modified(t).unwrap(); }\n",
        "#[test]\nfn t() { File::options().read(true).write(true).open(&p).unwrap().set_modified(t).unwrap(); }\n",
        // A name bound again to a writable handle is not the opened one; a handle of another function is not followed.
        "fn touch(p: &Path) {\n    let f = File::open(p).unwrap();\n    let f = File::options().write(true).open(p).unwrap();\n    f.set_modified(t).unwrap();\n}\n",
        "fn a(p: &Path) { let f = File::open(p).unwrap(); drop(f); }\nfn b(f: &File) { f.set_modified(t).unwrap(); }\n",
        // Another method of an opened file.
        "#[test]\nfn t() { File::open(&p).unwrap().set_len(0).unwrap(); }\n",
    ];
    for text in allowed {
        assert!(hand_made(text, false).unwrap().is_empty(), "flagged:\n{text}");
    }
    assert!(hand_made("fn (", false).is_err(), "a file that does not parse is an error");
    // A statement gated by an attribute on its expression.
    assert!(
        hand_made(
            "#[test]\nfn t() {\n    #[cfg(unix)]\n    File::open(&p).unwrap().set_modified(t).unwrap();\n}\n",
            false
        )
        .unwrap()
        .is_empty()
    );
}

/// What a parent module says reaches its files: a `mod` file gated by an inner `#![cfg(unix)]` gates the files it declares, and a
/// `#[cfg(test)] mod tests;` makes its file test code; without the parent, the same file is a finding in product code.
#[test]
fn a_parent_module_gates_or_marks_the_files_it_declares() {
    let d = tempfile::tempdir().unwrap();
    let put = |rel: &str, text: &str| {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    };
    let aging = "fn age(p: &Path) {\n    File::open(p).unwrap().set_modified(t).unwrap();\n}\n";
    put("tools/x/tests/it/main.rs", "mod gated;\nmod open;\n");
    put("tools/x/tests/it/gated/mod.rs", "#![cfg(unix)]\nmod disk;\n");
    put("tools/x/tests/it/gated/disk.rs", aging);
    put("tools/x/tests/it/open/mod.rs", "mod disk;\n");
    put("tools/x/tests/it/open/disk.rs", aging);
    put("crates/y/src/lib.rs", "pub mod store;\n");
    put("crates/y/src/store.rs", "#[cfg(test)]\nmod tests;\n");
    put("crates/y/src/store/tests.rs", aging);
    put("crates/y/src/plain.rs", aging);
    let (found, read) = scan(d.path());
    assert_eq!(read, 9);
    assert_eq!(
        found,
        [
            ("crates/y/src/plain.rs".to_string(), 2, false),
            ("crates/y/src/store/tests.rs".to_string(), 2, true),
            ("tools/x/tests/it/open/disk.rs".to_string(), 2, true)
        ]
    );
}
