//! User decision 391 (ER-12, ER-43): a wait in a queue is not run time. Code that puts a command behind the machine-wide slot
//! (`throttle`) and bounds the whole call with a timeout of its own counts the time spent queued as the command's run time, and a
//! slow queue reads as a hung command (gen check and the push gate, lessons 2026-12-10; `ci run --heavy`, this audit's first finding).
//! The builder is `throttle::run_time_only` (over `with_throttle_flags`): it gives `throttle` the run limit (`--run-max`, counted from the slot taken) and
//! the wait its own bound (`--queue-stall`), and the process timeout is then only a backstop.
//!
//! A function of `tools/paddock-dev/src` that (1) holds a throttle command (it resolves one with `throttle_prefix` or
//! `throttle_command_for`, or takes it as a parameter named `heavy` or `throttle`) and (2) runs a command with a bounded runner
//! (`run_waited`, `run_waited_cancellable`, `run_bounded`) and (3) never calls a builder is a finding. Read with syn
//! (ER-42). Lexical by design: a throttle command handed on under another name, or a bound set in another function, is not seen
//! (the blind spot is the price of no list: ER-46). The member audits run it on the real tree (`.config/nextest.toml`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use syn::visit::Visit;

/// Names that resolve a throttle command.
const RESOLVERS: &[&str] = &["throttle_prefix", "throttle_command_for"];
/// Methods that put a command in front of a command line.
const SPLICES: &[&str] = &["chain", "extend", "extend_from_slice", "into_iter"];
/// Parameter names that carry one.
const CARRIERS: &[&str] = &["heavy", "throttle"];
/// Calls that bound a whole command by a timeout.
const BOUNDED: &[&str] = &["run_waited", "run_waited_cancellable", "run_bounded"];
/// The builders of the run-time-only limits (`throttle.rs`).
const BUILDERS: &[&str] = &["with_throttle_flags", "run_time_only"];

/// What one function does, by the names it calls.
#[derive(Default)]
struct Body {
    calls: Vec<String>,
    methods: Vec<String>,
}

impl<'ast> Visit<'ast> for Body {
    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func
            && let Some(last) = p.path.segments.last()
        {
            self.calls.push(last.ident.to_string());
        }
        syn::visit::visit_expr_call(self, c);
    }
    fn visit_expr_method_call(&mut self, c: &'ast syn::ExprMethodCall) {
        self.methods.push(c.method.to_string());
        syn::visit::visit_expr_method_call(self, c);
    }
}

struct Fns {
    found: Vec<(String, usize)>,
}

impl Fns {
    fn check(&mut self, name: &syn::Ident, sig: &syn::Signature, block: &syn::Block) {
        let mut body = Body::default();
        body.visit_block(block);
        let carries = sig.inputs.iter().any(|a| match a {
            syn::FnArg::Typed(t) => matches!(&*t.pat, syn::Pat::Ident(i) if CARRIERS.contains(&i.ident.to_string().as_str())),
            syn::FnArg::Receiver(_) => false,
        });
        // A resolved throttle command is put in front of a command line (`chain`, `extend`); one used only to ask `throttle dir` is not.
        let splices = body.methods.iter().any(|m| SPLICES.contains(&m.as_str()));
        let holds = carries || (splices && body.calls.iter().any(|c| RESOLVERS.contains(&c.as_str())));
        let bounded = body.calls.iter().any(|c| BOUNDED.contains(&c.as_str()));
        let builds = body.calls.iter().any(|c| BUILDERS.contains(&c.as_str()));
        if holds && bounded && !builds {
            self.found.push((name.to_string(), name.span().start().line));
        }
    }
}

impl<'ast> Visit<'ast> for Fns {
    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        if !is_test_item(&f.attrs) {
            self.check(&f.sig.ident, &f.sig, &f.block);
        }
        syn::visit::visit_item_fn(self, f);
    }
    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        if !is_test_item(&f.attrs) {
            self.check(&f.sig.ident, &f.sig, &f.block);
        }
        syn::visit::visit_impl_item_fn(self, f);
    }
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        if !is_test_item(&m.attrs) {
            syn::visit::visit_item_mod(self, m);
        }
    }
}

fn is_test_item(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("test")
            || (a.path().is_ident("cfg")
                && a.parse_args_with(syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)
                    .is_ok_and(|args| args.iter().any(|m| m.path().is_ident("test"))))
    })
}

/// The findings of one source text: `(function, line)`.
fn scan(text: &str) -> Vec<(String, usize)> {
    let file = syn::parse_file(text).expect("the source parses");
    let mut f = Fns { found: Vec::new() };
    f.visit_file(&file);
    f.found
}

/// Planted instances: the shape of `ci run --heavy` (a throttle command in `heavy`, the whole call bounded by the caller's own limit).
const PLANTED: &str = r#"
fn run_line(text: &str, heavy: &[String], max_secs: u64) -> i32 {
    let cmd = line_command(text, heavy);
    run_waited_cancellable(cmd, Duration::from_secs(max_secs), Sink::Inherit, stop)
}
fn resolves_itself(max: u64) {
    let prefix = throttle_command_for(root, env, has, built, limit).unwrap();
    let line: Vec<String> = prefix.into_iter().chain(args).collect();
    run_bounded(command_of(line), Limits::new(Duration::from_secs(max)));
}
"#;

/// The same code given the run-time-only limits by the one builder, a function that holds no throttle command, one that does not bound
/// the call, and a test.
const CLEAN: &str = r#"
fn run_line(text: &str, heavy: &[String], max_secs: u64) -> i32 {
    let (heavy, limit) = run_time_only(heavy, Duration::from_secs(max_secs));
    run_waited_cancellable(line_command(text, &heavy), limit, Sink::Inherit, stop)
}
fn asks_throttle_dir(max: u64) {
    let prefix = throttle_command_for(root, env, has, built, limit).unwrap();
    run_bounded(command_of(prefix.first()), Limits::new(Duration::from_secs(max)));
}
fn no_throttle(max: u64) {
    run_bounded(command_of(x), Limits::new(Duration::from_secs(max)));
}
fn no_bound(heavy: &[String]) {
    let _ = throttle_prefix(env, has);
    spawn(heavy);
}
#[cfg(test)]
mod tests {
    fn t(heavy: &[String]) {
        run_waited(command_of(heavy), limit);
    }
}
#[test]
fn also_a_test(heavy: &[String]) {
    run_waited(command_of(heavy), limit);
}
"#;

#[test]
fn the_audit_catches_a_planted_instance_and_passes_the_run_time_only_builder() {
    let planted: Vec<String> = scan(PLANTED).into_iter().map(|(n, _)| n).collect();
    assert_eq!(planted, ["run_line", "resolves_itself"], "both planted instances are caught");
    assert_eq!(
        scan(CLEAN),
        Vec::<(String, usize)>::new(),
        "the builder, no throttle, no bound and tests are clean"
    );
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if name != "target" && name != "tests" && name != "node_modules" && !name.starts_with('.') {
                rust_files(&p, out);
            }
        } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") {
            out.push(p);
        }
    }
}

#[test]
fn no_code_bounds_a_queued_command_by_a_timeout_that_counts_the_queue() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    rust_files(&repo.join("tools/paddock-dev/src"), &mut files);
    assert!(files.len() > 100, "the scan found only {} files: wrong root?", files.len());
    let mut findings = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        // A file that never names a bounded runner or a throttle command cannot hold a finding: skip the parse.
        if !BOUNDED.iter().any(|b| text.contains(b)) {
            continue;
        }
        for (name, line) in scan(&text) {
            findings.push(format!(
                "{}:{line} fn {name}",
                paddock_testkit::path::text(f.strip_prefix(&repo).unwrap())
            ));
        }
    }
    assert!(
        findings.is_empty(),
        "these functions bound a throttle command by their own timeout, so the time queued counts as run time (decision 391): {findings:?}. \
         Next: give the command its limits with `throttle::run_time_only` (`--run-max` from the slot taken, `--queue-stall` for the wait) \
         and keep the process timeout only as the backstop."
    );
}
