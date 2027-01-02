//! C202 in Debrief, where it asks two narrow questions.
//!
//! **Is the error of a question to the store thrown away?** Its store answers every question
//! with a result, and "the store is busy" that was read as "there is none" told people that an event was gone and that no log held a word
//! (roadmap 2047). Nor may what an answer lacks be dropped without a word: `.parts().0` and `let (rows, _) = answer.parts()`.
//!
//! **Is a folder that can't be listed taken for an empty one?** Parsers of the person were missing without a word, and files that one side could
//! not read looked removed (roadmap 2176). Looked for are the same forms straight behind [`LISTS`] and `list_whole_folder`, and a `list_folder`
//! whose error nobody reads.
//!
//! Every other dropped error of Debrief is not looked for.
//!
//! What a question is, the ports say themselves: every function of a trait below [`PORTS`] that answers with a `StoreResult`. The place is found
//! by the text, in every form that C202 knows and in `unwrap_or_else(|_| ..)` and `let _ =`; the answer is followed through `map`, `map_err`
//! and the closure of `with`, which lends the store.
//!
//! **Blind spots, by design (it reads names, not types):** an answer that gets a name first and is dropped later; one that a function between hands on
//! in a result of its own; `map_err(|_| ..)`; an error that `inspect_err` has logged counts as read; `read_dir(d)?.filter_map(|e| e.ok())`,
//! whose closure does not show what it is given. Files and locks have a `read` too, and Debrief has other stores, so a question counts only
//! behind something that is called a store or `s`.

use super::{
    BORROWS, CommentView, Crates, Finding, Form, Kind, LIST_FOLDER, LIST_WHOLE_FOLDER, LISTS, Maker, PORTS_FIX, Scanned, Site, Walk,
    finding, judge_site, nobody_reads, read_files, scan_with,
};
use crate::check::Ctx;
use paddock_repo_graph::model::os::is_test_file;
use std::collections::BTreeSet;
use std::rc::Rc;
use syn::visit::Visit;

const DEBRIEF: &str = "apps/debrief/";

/// Where the ports of Debrief's store stand.
pub const PORTS: &str = "apps/debrief/crates/debrief-core/src/ports/";

/// Where Debrief's code stands: its app and its crates. Each has to have some, else the check would be green without having looked.
const PARTS: [&str; 2] = ["apps/debrief/app/", "apps/debrief/crates/"];
const PARTS_FIX: &str = "Write where the code is now into `PARTS` of tools/paddock-dev/src/check/c202/store.rs.";

/// A crate that only tests use, and one whose store is another.
const NOT_READ: [&str; 2] = ["apps/debrief/crates/debrief-plugin-e2e/", "apps/debrief/crates/debrief-profile/"];

const HALF: &str = "this takes the rows of an answer and drops what was left out of it: a part then reads as everything";
const FIX_HALF: &str =
    "Use both halves of `parts()`, or call `without_cuts(\"..\")` and say there why nobody has to learn what was left out.";

/// Whether `e` asks an answer for both its halves (`paddock_limits::Bounded`).
pub(super) fn gives_parts(e: &syn::Expr) -> bool {
    matches!(e, syn::Expr::MethodCall(m) if m.args.is_empty() && (m.method == "parts" || m.method == "into_parts"))
}

/// What was read of Debrief.
pub(super) struct OfDebrief {
    pub(super) findings: Vec<Finding>,
    /// How many files were read, and for how many questions.
    pub(super) read: usize,
    pub(super) questions: usize,
}

/// The functions of the traits in `text` that answer with a `StoreResult`.
fn questions_in(text: &str) -> Result<BTreeSet<String>, syn::Error> {
    struct Questions(BTreeSet<String>);
    impl Visit<'_> for Questions {
        fn visit_trait_item_fn(&mut self, f: &syn::TraitItemFn) {
            if let syn::ReturnType::Type(_, ty) = &f.sig.output
                && let syn::Type::Path(p) = &**ty
                && p.path.segments.last().is_some_and(|s| s.ident == "StoreResult")
            {
                self.0.insert(f.sig.ident.to_string());
            }
        }
    }
    let mut found = Questions(BTreeSet::new());
    found.visit_file(&syn::parse_file(text)?);
    Ok(found.0)
}

/// Whether the file is code of Debrief that a shipped build can hold, as far as the path says: below a `src`, wherever in Debrief that
/// stands, so code that moves is still read.
fn product(rel: &str) -> bool {
    let Some(below) = rel.strip_prefix(DEBRIEF) else { return false };
    below.contains("/src/") && rel.ends_with(".rs") && !is_test_file(rel) && !NOT_READ.iter().any(|n| rel.starts_with(n))
}

/// Whether the closure among `args` leaves what it is given unread.
pub(super) fn reads_nothing<'a>(args: impl IntoIterator<Item = &'a syn::Expr>) -> bool {
    args.into_iter()
        .any(|a| matches!(a, syn::Expr::Closure(c) if c.inputs.iter().all(nobody_reads)))
}

/// Whether `e` is called a store: `store`, `self.store`, `win.engine.store()?`, `found_store.as_ref()`, or the `s` that `with` lends.
fn a_store(e: &syn::Expr) -> bool {
    let called = |name: &syn::Ident| name == "s" || name.to_string().ends_with("store");
    match e {
        syn::Expr::Path(p) => p.path.segments.last().is_some_and(|s| called(&s.ident)),
        syn::Expr::Field(f) => matches!(&f.member, syn::Member::Named(name) if called(name)),
        syn::Expr::MethodCall(m) => called(&m.method) || BORROWS.iter().any(|b| m.method == b) && a_store(&m.receiver),
        syn::Expr::Try(t) => a_store(&t.expr),
        syn::Expr::Paren(p) => a_store(&p.expr),
        syn::Expr::Reference(r) => a_store(&r.expr),
        syn::Expr::Unary(u) => a_store(&u.expr),
        _ => false,
    }
}

/// The question whose answer `e` is.
pub(super) fn maker(e: &syn::Expr, questions: &BTreeSet<String>) -> Maker {
    match e {
        syn::Expr::MethodCall(m) if questions.contains(&m.method.to_string()) && a_store(&m.receiver) => Maker::Call(m.method.to_string()),
        syn::Expr::MethodCall(m) if m.method == "map" || m.method == "map_err" => maker(&m.receiver, questions),
        syn::Expr::MethodCall(m) if m.method == "with" => match m.args.first() {
            Some(syn::Expr::Closure(c)) => maker(&c.body, questions),
            _ => Maker::NotShown,
        },
        syn::Expr::Block(b) => match b.block.stmts.last() {
            Some(syn::Stmt::Expr(last, None)) => maker(last, questions),
            _ => Maker::NotShown,
        },
        syn::Expr::Paren(p) => maker(&p.expr, questions),
        syn::Expr::Reference(r) => maker(&r.expr, questions),
        _ => Maker::NotShown,
    }
}

fn scan(text: &str, questions: &Rc<BTreeSet<String>>) -> Result<Scanned, syn::Error> {
    let walk = Walk {
        questions: Some(questions.clone()),
        ..Walk::default()
    };
    let mut found = scan_with(text, walk)?;
    let folders = Walk {
        folders: true,
        ..Walk::default()
    };
    found.sites.extend(scan_with(text, folders)?.sites.into_iter().filter(of_a_folder));
    Ok(found)
}

/// Whether the place drops the error of a folder's listing.
fn of_a_folder(s: &Site) -> bool {
    s.of.as_deref()
        .is_some_and(|of| LISTS.contains(&of) || of == LIST_FOLDER || of == LIST_WHOLE_FOLDER)
}

/// Looks at Debrief, when a file of it is asked for.
pub(super) fn judge_debrief(ctx: &Ctx) -> OfDebrief {
    let mut out = OfDebrief {
        findings: Vec::new(),
        read: 0,
        questions: 0,
    };
    // Another question can stand anywhere, so a change of the ports asks for every file.
    let files = if ctx.files().iter().any(|f| f.starts_with(PORTS)) {
        ctx.tree_files()
    } else {
        ctx.files()
    };
    let asked: BTreeSet<&str> = files.iter().map(String::as_str).filter(|f| product(f)).collect();
    if asked.is_empty() {
        return out;
    }
    let mut questions = BTreeSet::new();
    for f in ctx.tree_files().iter().filter(|f| f.starts_with(PORTS) && f.ends_with(".rs")) {
        match ctx.read(f).map(|text| questions_in(&text)) {
            Some(Ok(of)) => questions.extend(of),
            Some(Err(why)) => out.findings.push(super::not_read(f, why.span().start().line, &why.to_string())),
            None => out.findings.push(super::not_read(f, 1, "it can't be read")),
        }
    }
    if questions.is_empty() {
        let message =
            "which questions Debrief's store answers is not known: no trait here has a function that answers with a `StoreResult`";
        out.findings
            .push(finding(PORTS, 1, message, PORTS_FIX).with_outcome(super::Outcome::NotMeasured));
        return out;
    }
    for part in PARTS {
        if !ctx.tree_files().iter().any(|f| f.starts_with(part) && product(f)) {
            let message = "no code of Debrief was found here, so whether it drops an answer of its store is not known";
            out.findings
                .push(finding(part, 1, message, PARTS_FIX).with_outcome(super::Outcome::NotMeasured));
        }
    }
    out.questions = questions.len();
    let questions = Rc::new(questions);
    let read: Crates = read_files(ctx, &product, &|text| scan(text, &questions));
    out.findings
        .extend(read.not_read.iter().filter(|f| asked.contains(&*f.file)).cloned());
    for f in read.product().filter(|f| asked.contains(&*f.rel)) {
        out.read += 1;
        // A reason beside another dropped error of Debrief is right there, so none is called unused here.
        let view = CommentView::of(&f.text, Kind::Rust);
        out.findings.extend(f.scanned.sites.iter().map(|s| match s.form {
            Form::Half => finding(&f.rel, s.line, HALF, FIX_HALF),
            _ => judge_site(&f.rel, &view, s),
        }));
    }
    out
}
