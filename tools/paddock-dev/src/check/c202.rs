//! C202: the shared crates and the developer tool do not throw the reason of a failure away (PRINCIPLES.md, "Handle every error" and "Unknown is not an answer";
//! ER-21, ER-33, ER-41). The class: **a look that failed is read as "nothing there"**. `Checkout::of(tree).ok()` and
//! `let Ok(entries) = read_dir(dir) else { return 0 }` turn an unreadable disk into an empty answer, and nobody learns why.
//!
//! **Why a check beside Clippy.** `clippy::let_underscore_must_use` sees `let _ =` and nothing else, and one lint alone moves the fault to
//! another form. `disallowed-methods` can name `Result::ok`, but can't leave out a conversion or a test, and it sees none of the `let` forms.
//! So each holds its part. Clippy's lint holds `let _ =`, and this check holds that every crate root, and every top module of the tool, denies it. The ban in `crates/clippy.toml` holds
//! `Path::exists`, `is_file`, `is_dir` and `is_symlink`, tests included, but not in the five `crates/*/fuzz` workspaces: Clippy doesn't run there.
//! This check holds `.ok()`, the `let Ok(..)` forms, `Err(_)`, an `Ok(..)` whose other answers nobody names, a folder's listing that is
//! flattened, `is_ok()` or `is_err()` straight behind a look at the disk ([`LOOKS`]), and a `paddock_env::list_folder` whose error nobody reads. The tool's own `look::listing` counts as `read_dir`.
//!
//! **Four more forms need the types:** `unwrap_or`, `unwrap_or_default`, `is_ok_and` and `map_or` stand on an `Option` too, where nothing is lost.
//! `./dev check dropped-errors` asks Clippy for those on a `Result` and judges them with the functions of this file ([`types`]); CI runs it on
//! every system. The text shows this check only that a reason stands beside such a method, never that one is missing, and not that a reason
//! above a method of an `Option` excuses nothing: such a comment is reported by neither look.
//!
//! Read: every tracked `.rs` file below `crates/<crate>/src`, `kit/<crate>/src` and `tools/paddock-dev/src`, outside tests and test helpers ([`HELPERS`], and what a `cfg` leaves out
//! of every shipped build: it can't hold without `test` or a feature `test-support`), parsed with `syn`. A site is `.ok()` (also `Result::ok`
//! handed on as a function, and `.ok()` in a macro's arguments), `let Ok(..) = .. else`, `if let Ok(..)`, `while let Ok(..)`, `Err(_)` in a
//! pattern (also `Err(..)` and `Err(_name)`), and an `Ok(..)` in a `match` or in `matches!` when no `Err(..)` stands at the same place and no arm
//! gives the rest a name that is read: `_ => ..`, `Some(_) => ..` and `(_, _) => ..` end the error. So is `.flatten()` on a chain that names `read_dir`, on a name that was bound
//! from one in the same function, or on what a closure behind `map`, `flat_map` or `and_then` of one was given: it leaves out the folder, or the entry, that could not be read. It passes when
//!
//! 1. the function whose result is dropped is one of [`CONVERSIONS`]: its error says only that the value in hand has not the form, which is
//!    what `None` says too. The list is closed: a call that is not on it is refused, and so is a value whose maker is not seen; or
//! 2. the result is only borrowed from a name, a field or an element (`x.as_ref().ok()`): its owner still has the error; or
//! 3. the reason stands beside it, on the line of the site or the line above, in the comment that [`FIX`] shows. The report lists every such place. A comment that excuses nothing is a finding of its own.
//!
//! An exception to the lint needs a reason too: `#[allow(clippy::let_underscore_must_use)]`, or `expect` or `warn`, without `reason = ".."` is a
//! finding, and at the head of a root it is one with a reason as well, because it takes the `deny` back for the whole crate. Clippy's own
//! `allow_attributes_without_reason` asks this of every lint (102 places in the product code of `crates/` on 26 December 2026, 5 of them this
//! lint's) and lets a root take its `deny` back. An exception to the bans of `crates/clippy.toml` (`clippy::disallowed_methods`) needs a reason
//! as well, in every file below `crates/`, tests and examples included: without one, nobody learns that a banned call stands there.
//!
//! **Blind spots, by design (it reads names, not types):** a function that is called like a conversion and does more (`text.parse::<Table>()`);
//! `let _r = r`; the `let` and `match` forms, `flatten` and `is_ok` in a macro's arguments; a listing that another function gave ([`LISTS`] has the names that count); `fs::write(..).is_err()`; `std::matches!`, `look() == Ok(1)`, and a result that gets a name and
//! is dropped later; `text.parse().map(read)`, whose error counts as that of the conversion; of an error that a `match` names in part
//! (`Err(Gone) => .., _ => ..`, `Err(e) if gone(&e) => .., _ => ..`), the rest; `(.., Ok(n))` beside `(_, _, Err(e))`, which is reported although the
//! error is read. A file that does not parse or can't be read is a finding: it was not looked at. The four forms by type are seen only where
//! some system builds the code with every feature: not under `cfg(not(feature = ..))` (3 items on 26 December 2026), not under
//! `cfg(not(debug_assertions))` (none), and not in a file that no `mod` names (none).
//! Left out as well, because of 100 finds 95 or more would be right as they are (roadmap 1780). So many stood in the shared crates on
//! 26 December 2026, counted by type on macOS outside the test kits: `is_ok()` 65, `is_err()` 64 (but behind [`LOOKS`]), `unwrap_or_else(..)` 395 (most are poisoned
//! locks), `map_err(|_| ..)` 125 (most give a typed error), `drop(..)` 166 (most are locks). `flatten()` over other results was not counted.
//! `if r.is_ok()` is a way around this check, so a review looks there.
//! `look() == Ok(value)` is another one: 17 places in the product code on 29 December 2026, read one by one; 2 hid an error, in the dry run of a landing.
//!
//! It blocks, crate by crate. A crate is held when every root of it denies the lint: then each dropped error in it is a finding. A crate that is
//! not held is one finding with the number of its places, so a new crate can't forget the line.
//!
//! **The developer tool** is held top module by top module: the same line stands at the head of the module's own file (`<name>.rs` or
//! `<name>/mod.rs`). [`CONFIG`] names those that are not held yet: exactly those, and none that it lacks at the merge base, unless undoing a landing brings it back ([`undone`]) or the user approved it. So a new module is
//! held from its first day, a module can't lose its line, and the list only gets shorter. `lib.rs` is one of them: the line there would hold for all. The bans of the tool's own `clippy.toml` need no reason here.
//!
//! **Debrief** is asked two narrow questions ([`store`]): is the error of a question to its store thrown away, and that of the listing of a folder?
//!
//! One in, one out: it takes the place of the planned C93 and its register `crates/wiring.toml`, which nothing read. Rust host only.

pub mod store;
pub mod types;

use super::baseline::{Growth, growth, is_work_tree, unmeasured_finding};
use super::finding::Finding;
use super::growth_approval::{self, Reverts, Standing};
use super::inline_waiver::{CommentView, Kind};
use super::outcome::Outcome;
use super::record::Precondition;
use super::undone;
use super::util::test_code::{can_be, only_tests};
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use paddock_repo_graph::model::os::is_test_file;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet};
use syn::punctuated::Punctuated;
use syn::visit::Visit;

/// No numbered rule of docs/rules.md holds this: it is a principle of the playbook.
const RULE: u32 = 0;

fn finding(file: &str, line: usize, message: impl Into<String>, fix: &str) -> Finding {
    Finding::error("C202", RULE, file, line, message, fix)
}

/// The tag of the comment that gives a reason.
const TAG: &str = "dropped-error";

/// The lint that every crate root denies.
const LINT: &str = "let_underscore_must_use";

/// The lint behind the bans of `crates/clippy.toml`.
const BAN: &str = "disallowed_methods";

/// Code that only tests run and whose `cfg` does not say so: a crate (`crates/<name>/`) or a file, each with the reason.
pub const HELPERS: [(&str, &str); 5] = [
    ("crates/paddock-testkit/", "the test kit, a dev-dependency"),
    (
        "crates/paddock-testkit-start/",
        "the test kit's wait for a program, a dev-dependency",
    ),
    ("crates/paddock-plugin-test/", "the fake host that plugin tests run against"),
    (
        "crates/paddock-ipc/src/bin/test_child.rs",
        "the child program of the crate's own tests",
    ),
    ("crates/paddock-env/src/test_fixture.rs", "marks the repositories that tests make"),
];

/// Functions whose error says no more than `None` does, each with the reason. By name: the last segment of a call, or the method. A name that
/// says nothing alone, such as `new`, stands with its type.
pub const CONVERSIONS: [(&str, &str); 12] = [
    ("parse", "the text is in hand, and the error says only that it has not the form"),
    (
        "from_str_radix",
        "the text is in hand, and the error says only that it is no such number",
    ),
    ("try_from", "the number is in hand, and the error says only that it does not fit"),
    ("try_into", "the value is in hand, and the error says only that it does not fit"),
    ("Regex::new", "the pattern is in hand, and the error says only that it is none"),
    (
        "parse2",
        "the tokens are in hand, and the error says only that they are something else",
    ),
    (
        "parse_args",
        "the attribute is in hand, and the error says only that its arguments are something else",
    ),
    (
        "parse_args_with",
        "the attribute is in hand, and the error says only that its arguments are something else",
    ),
    ("from_utf8", "the bytes are in hand, and the error says only that they are no text"),
    ("into_string", "the name is in hand, and the error gives it back: it is no Unicode"),
    (
        "strip_prefix",
        "the path is in hand, and the error says only that it does not begin so",
    ),
    (
        "duration_since",
        "the two times are in hand, and the error says only that the second is the later one",
    ),
];

/// Looks at the disk. An `is_ok()` or `is_err()` straight behind one of them says "it isn't there" for every other error too. `read` alone is
/// also the name of a lock's and a stream's method, so only the function counts.
pub const LOOKS: [&str; 9] = [
    "metadata",
    "symlink_metadata",
    "read_dir",
    "read_link",
    "fs::read",
    "read_to_string",
    "try_exists",
    "listing",
    "written",
];

/// The functions and the method that list a folder; `listing` is the tool's own (`crate::look`).
pub const LISTS: [&str; 2] = ["read_dir", "listing"];

/// The shared function that answers with the whole list of a folder or with its error (`paddock_env::list_whole_folder`); only Debrief is asked about it.
pub const LIST_WHOLE_FOLDER: &str = "list_whole_folder";

/// The shared function that lists a folder and hands its error to a closure (`paddock_env::list_folder`).
pub const LIST_FOLDER: &str = "list_folder";

/// Methods that only borrow the result.
const BORROWS: [&str; 3] = ["as_ref", "as_deref", "as_mut"];

const FIX: &str = "Pass the error on, or answer with something that can say \"not known\" and why (`paddock_env::there` for a file or folder, `paddock_env::list_folder` for what a folder holds). Only where the failure really doesn't matter, say why on the line above: `// conformance: dropped-error — <why>`.";
const FIX_REASON: &str = "Write after the dash why the failure does not matter at this place, not that it is ignored.";
const FIX_UNUSED: &str =
    "Remove the comment, or put it on the line above the place it is for: left alone it would excuse the next one written under it.";
const FIX_LIFTED: &str =
    "Say why the failure does not matter at this place: `#[expect(clippy::let_underscore_must_use, reason = \"..\")]`.";
const FIX_BAN: &str = "Say why this place may: `#[expect(clippy::disallowed_methods, reason = \"..\")]`, on the smallest statement, because it hides every other banned call in it.";
const FIX_LIFTED_ROOT: &str = "Remove it: the whole of it would drop errors without a word again. A single place that may says so with `#[expect(.., reason = \"..\")]`.";
const FIX_HEAD: &str = "Write `#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]` at the head of the new module (`<name>.rs` or `<name>/mod.rs`), or give the line back to the one that lost it, and repair what Clippy and this check then name. The list never gets a new name: a module that is only renamed gets the line in the same change.";
const FIX_NAMES: &str = "Take the name out of the list, in the same change: what is held stays held.";
const FIX_CONFIG: &str =
    "Write `not_held = [..]` with one name a line, in the order of the alphabet. Without the file every module has to be held.";
const PORTS_FIX: &str = "Say in `c202/store.rs` where the traits of Debrief's store stand now.";
const FIX_ROOT: &str = "Write `#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]` at the head of the file: Clippy then refuses `let _ =` on a result that nobody looked at, and this check names every other place of the crate.";

/// Which form threw the error away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Form {
    /// `.ok()`, or `Result::ok` handed on.
    Ok,
    /// `let Ok(..) = .. else`.
    LetElse,
    /// `if let Ok(..)`, `while let Ok(..)` or the same in a chain of conditions.
    IfLet,
    /// `_ => ..` behind an `Ok(..) => ..`, in a `match` that names no `Err`.
    Rest,
    /// `matches!(.., Ok(..))` that names no `Err`.
    MatchesOk,
    /// `Err(_)` in a pattern, also `Err(..)` and `Err(_name)`.
    ErrUnread,
    /// `.unwrap_or(..)`.
    UnwrapOr,
    /// `.unwrap_or_default()`.
    UnwrapOrDefault,
    /// `.is_ok_and(..)`.
    IsOkAnd,
    /// `.map_or(..)`.
    MapOr,
    /// `.unwrap_or_else(|_| ..)`; looked for only by [`store`].
    UnwrapOrElse,
    /// `let _ = ..`; looked for only by [`store`], elsewhere Clippy refuses it.
    LetUnderscore,
    /// `.parts().0` or `let (x, _) = ..parts()`: an answer without what it lacks; looked for only by [`store`].
    Half,
    /// `.flatten()` over the listing of a folder.
    Listing,
    /// `.is_ok()` or `.is_err()` straight behind one of [`LOOKS`].
    Asked,
    /// `list_folder(.., |_| ..)`: the error is handed over and nobody reads it.
    ListFolder,
    /// One of these methods, where the text does not show it: a macro writes it, or a path names it otherwise.
    NotShown,
}

/// The methods that `Option` or another type has too, so that only the compiler knows which of them throw an error away
/// ([`types`]).
pub const BY_TYPE: [(&str, Form); 4] = [
    ("unwrap_or", Form::UnwrapOr),
    ("unwrap_or_default", Form::UnwrapOrDefault),
    ("is_ok_and", Form::IsOkAnd),
    ("map_or", Form::MapOr),
];

impl Form {
    fn text(self) -> &'static str {
        match self {
            Form::Ok => ".ok()",
            Form::LetElse => "let Ok(..) = .. else",
            Form::IfLet => "if let Ok(..)",
            Form::Rest => "_ => ..` behind `Ok(..) => ..",
            Form::MatchesOk => "matches!(.., Ok(..))",
            Form::ErrUnread => "Err(_)",
            Form::UnwrapOr => ".unwrap_or(..)",
            Form::UnwrapOrDefault => ".unwrap_or_default()",
            Form::IsOkAnd => ".is_ok_and(..)",
            Form::MapOr => ".map_or(..)",
            Form::UnwrapOrElse => ".unwrap_or_else(|_| ..)",
            Form::LetUnderscore => "let _ = ..",
            Form::Half => ".parts().0",
            Form::Listing => ".flatten()",
            Form::Asked => ".is_ok()` or `.is_err()",
            Form::ListFolder => "list_folder(.., |_| ..)",
            Form::NotShown => "unwrap_or, unwrap_or_default, is_ok_and or map_or, written by a macro or under another name,",
        }
    }
}

/// One place that drops an error.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Site {
    /// The 1-based line of `ok` or of the `let`.
    pub line: usize,
    /// The form.
    pub form: Form,
    /// The function whose result it is; `None` when the text does not show it.
    pub of: Option<String>,
}

/// One use of a method of [`BY_TYPE`]: a place if its receiver is a result, which the text can't tell.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Perhaps {
    /// The 1-based line and column of the method.
    at: (usize, usize),
    /// The place; `None` when a result is a conversion or borrowed there, so nothing is lost either way.
    site: Option<Site>,
}

/// What the text shows of where a result comes from.
enum Maker {
    /// This function made it.
    Call(String),
    /// It is only borrowed.
    Borrowed,
    /// Not shown.
    NotShown,
}

/// Whether the value has an owner that keeps it: a name, or a field or an element of one. What a call gives has none.
fn has_owner(e: &syn::Expr) -> bool {
    match e {
        syn::Expr::Path(_) => true,
        syn::Expr::Field(f) => has_owner(&f.base),
        syn::Expr::Index(i) => has_owner(&i.expr),
        syn::Expr::Reference(r) => has_owner(&r.expr),
        syn::Expr::Unary(u) => matches!(u.op, syn::UnOp::Deref(_)) && has_owner(&u.expr),
        syn::Expr::Paren(p) => has_owner(&p.expr),
        syn::Expr::Group(g) => has_owner(&g.expr),
        syn::Expr::MethodCall(m) => BORROWS.iter().any(|b| m.method == b) && has_owner(&m.receiver),
        _ => false,
    }
}

fn maker(e: &syn::Expr) -> Maker {
    // `look().as_ref()` borrows what nobody keeps: the error goes with it.
    let borrowed = |of: &syn::Expr| if has_owner(of) { Maker::Borrowed } else { maker(of) };
    match e {
        syn::Expr::MethodCall(m) if BORROWS.iter().any(|b| m.method == b) => borrowed(&m.receiver),
        // `map` changes the value and leaves the error as it is.
        syn::Expr::MethodCall(m) if m.method == "map" => maker(&m.receiver),
        syn::Expr::MethodCall(m) => Maker::Call(m.method.to_string()),
        syn::Expr::Call(c) => match &*c.func {
            syn::Expr::Path(p) => called(&p.path),
            _ => Maker::NotShown,
        },
        syn::Expr::Reference(r) => borrowed(&r.expr),
        syn::Expr::Paren(p) => maker(&p.expr),
        syn::Expr::Group(g) => maker(&g.expr),
        _ => Maker::NotShown,
    }
}

/// The function that a path calls: with its type or module where [`CONVERSIONS`] or [`LOOKS`] names it so, else its last segment.
fn called(path: &syn::Path) -> Maker {
    let mut names = path.segments.iter().rev().map(|s| s.ident.to_string());
    let Some(name) = names.next() else { return Maker::NotShown };
    let whole = names.next().map(|of| format!("{of}::{name}"));
    let known = |w: &String| CONVERSIONS.iter().any(|(c, _)| c == w) || LOOKS.contains(&w.as_str());
    Maker::Call(whole.filter(known).unwrap_or(name))
}

/// Whether the value is, or goes on from, the listing of a folder: `fs::read_dir(d)?.map(..)`, `there(dir.read_dir())`, `match read_dir(d) { .. }`.
fn from_a_listing(mut e: &syn::Expr) -> bool {
    let lists = |name: &syn::Ident| LISTS.iter().any(|l| name == l);
    loop {
        e = match e {
            syn::Expr::MethodCall(m) if lists(&m.method) => return true,
            syn::Expr::MethodCall(m) => &m.receiver,
            syn::Expr::Call(c) => {
                return matches!(&*c.func, syn::Expr::Path(p) if p.path.segments.last().is_some_and(|s| lists(&s.ident)))
                    || c.args.iter().any(from_a_listing);
            }
            syn::Expr::Try(t) => &t.expr,
            syn::Expr::Paren(p) => &p.expr,
            syn::Expr::Group(g) => &g.expr,
            syn::Expr::Reference(r) => &r.expr,
            syn::Expr::Match(m) => &m.expr,
            _ => return false,
        }
    }
}

/// The name that is flattened: the receiver itself, however it is lent or made an iterator.
fn flattened_name(mut e: &syn::Expr) -> Option<String> {
    loop {
        e = match e {
            syn::Expr::MethodCall(m) if ["into_iter", "iter", "by_ref"].iter().any(|n| m.method == n) => &m.receiver,
            syn::Expr::Paren(p) => &p.expr,
            syn::Expr::Reference(r) => &r.expr,
            syn::Expr::Path(p) => return p.path.get_ident().map(ToString::to_string),
            _ => return None,
        }
    }
}

/// Whether the word stands anywhere in the tokens.
fn has_word(ts: TokenStream, word: &str) -> bool {
    ts.into_iter().any(|t| match t {
        TokenTree::Ident(id) => id == word,
        TokenTree::Group(g) => has_word(g.stream(), word),
        _ => false,
    })
}

/// The names that a pattern gives.
fn names_in(pat: &syn::Pat) -> Vec<String> {
    struct Names(Vec<String>);
    impl Visit<'_> for Names {
        fn visit_pat_ident(&mut self, i: &syn::PatIdent) {
            self.0.push(i.ident.to_string());
            syn::visit::visit_pat_ident(self, i);
        }
    }
    let mut names = Names(Vec::new());
    names.visit_pat(pat);
    names.0
}

/// [`maker`] in a macro's arguments: of the value that ends before the dot at `dot`, and whether that value has an owner.
fn maker_before(ts: &[TokenTree], dot: usize) -> (Maker, bool) {
    let before = |n: usize| dot.checked_sub(n).and_then(|at| ts.get(at));
    let is_dot = |t: Option<&TokenTree>| matches!(t, Some(TokenTree::Punct(p)) if p.as_char() == '.');
    match (before(2), before(1)) {
        (Some(TokenTree::Ident(name)), Some(TokenTree::Group(g))) if g.delimiter() == Delimiter::Parenthesis => {
            let borrows = BORROWS.iter().any(|b| name == b);
            if !is_dot(before(3)) || !(borrows || name == "map") {
                return (Maker::Call(name.to_string()), false);
            }
            match maker_before(ts, dot - 3) {
                (_, true) if borrows => (Maker::Borrowed, true),
                (of, _) => (of, false),
            }
        }
        // An element of something.
        (_, Some(TokenTree::Group(g))) if g.delimiter() == Delimiter::Bracket => (Maker::NotShown, maker_before(ts, dot - 1).1),
        // A field of something, or a name.
        (field, Some(TokenTree::Ident(_))) => (Maker::NotShown, !is_dot(field) || maker_before(ts, dot - 2).1),
        _ => (Maker::NotShown, false),
    }
}

/// The types whose own `Ok` is no result's. The list is closed: an `Ok` behind any other name counts as a result's, which may have a second name.
const OWN_OK: [&str; 1] = ["ItemResult"];

/// What a pattern says at one place of the value.
#[derive(Clone, Copy, PartialEq)]
enum Says {
    /// `Ok(..)`.
    Ok,
    /// `Err(..)`, and whether it leaves the error unread.
    Err { unread: bool },
    /// `_`, `..` or `_name`: whatever else stands here ends unread.
    Rest,
    /// A name: whatever else stands here can be read.
    Name,
}

/// One such place, with the way to it from the outside: `Some.0`, `Ok.0`.
struct Part {
    at: Vec<String>,
    says: Says,
    line: usize,
    /// Whether a guard stands behind the pattern: then the rest that it names may go on to the next arm.
    guarded: bool,
}

fn below(at: &[String], step: String) -> Vec<String> {
    at.iter().cloned().chain([step]).collect()
}

/// Every place of `pat` that says something of a result, or of all the rest.
fn parts(pat: &syn::Pat, at: &[String], out: &mut Vec<Part>) {
    let line = syn::spanned::Spanned::span(pat).start().line;
    let mut say = |says| {
        out.push(Part {
            at: at.to_vec(),
            says,
            line,
            guarded: false,
        })
    };
    match pat {
        syn::Pat::Ident(i) if i.subpat.is_some() => {
            let from = out.len();
            i.subpat.iter().for_each(|(_, inner)| parts(inner, at, out));
            // `whole @ ..`: what ends unread below can still be read in the whole.
            if !i.ident.to_string().starts_with('_') {
                for p in &mut out[from..] {
                    p.says = match p.says {
                        Says::Err { .. } => Says::Err { unread: false },
                        Says::Rest => Says::Name,
                        says => says,
                    };
                }
            }
        }
        p if nobody_reads(p) => say(Says::Rest),
        // One with a capital, such as `None`, is no name but a variant.
        syn::Pat::Ident(i) if !i.ident.to_string().starts_with(char::is_uppercase) => say(Says::Name),
        syn::Pat::TupleStruct(p) => {
            let mut path = p.path.segments.iter().rev().map(|s| s.ident.to_string());
            let name = path.next().unwrap_or_default();
            if path.next().is_none_or(|of| !OWN_OK.contains(&of.as_str())) {
                match name.as_str() {
                    "Ok" => say(Says::Ok),
                    "Err" => say(Says::Err {
                        unread: p.elems.iter().all(nobody_reads),
                    }),
                    _ => {}
                }
            }
            each(&p.elems, &name, at, out);
        }
        syn::Pat::Tuple(p) => each(&p.elems, "", at, out),
        syn::Pat::Slice(p) => each(&p.elems, "[]", at, out),
        syn::Pat::Struct(p) => {
            if p.rest.is_some() {
                say(Says::Rest);
            }
            let name = p.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
            for f in &p.fields {
                parts(&f.pat, &below(at, format!("{name}.{}", f.member.to_token_stream())), out);
            }
        }
        syn::Pat::Or(p) => p.cases.iter().for_each(|c| parts(c, at, out)),
        syn::Pat::Paren(p) => parts(&p.pat, at, out),
        syn::Pat::Reference(p) => parts(&p.pat, at, out),
        syn::Pat::Type(p) => parts(&p.pat, at, out),
        _ => {}
    }
}

/// The elements of a tuple or a slice. A `..` among them is said of the whole: how many it stands for is not known.
fn each(elems: &Punctuated<syn::Pat, syn::Token![,]>, name: &str, at: &[String], out: &mut Vec<Part>) {
    for (n, p) in elems.iter().enumerate() {
        match p {
            syn::Pat::Rest(_) => parts(p, at, out),
            _ => parts(p, &below(at, format!("{name}.{n}")), out),
        }
    }
}

/// What the value at a place comes from: in a tuple that is written out, its element.
fn made<'a>(value: &'a syn::Expr, at: &[String]) -> &'a syn::Expr {
    let (syn::Expr::Tuple(t), Some((step, rest))) = (value, at.split_first()) else {
        return value;
    };
    let same = t.elems.iter().enumerate().find(|(n, _)| *step == format!(".{n}"));
    same.map_or(value, |(_, e)| made(e, rest))
}

/// The errors that the patterns beside `value` leave behind: a place has an `Ok` and no `Err`, and nobody names the rest of it. Each with the line
/// where the error ends: that of the `_`, or `open`, when what does not fit goes on outside the patterns. The errors of one value are one.
fn lost<'a>(found: &[Part], open: Option<usize>, value: &'a syn::Expr) -> Vec<(usize, &'a syn::Expr)> {
    let mut out: Vec<(usize, &syn::Expr)> = Vec::new();
    for ok in found.iter().filter(|p| p.says == Says::Ok) {
        let around: Vec<&Part> = found.iter().filter(|p| ok.at.starts_with(&p.at)).collect();
        let read = around
            .iter()
            .any(|p| p.says == Says::Name && !p.guarded || matches!(p.says, Says::Err { .. }) && p.at == ok.at);
        // Where nothing takes the rest, the type has no error: the compiler asks for every case.
        let ends = open.or_else(|| around.iter().find(|p| p.says == Says::Rest).map(|p| p.line));
        let value = made(value, &ok.at);
        if let Some(line) = ends.filter(|_| !read && !out.iter().any(|(_, v)| std::ptr::eq(*v, value))) {
            out.push((line, value));
        }
    }
    out
}

/// `_`, `..`, or a name that says that nobody reads it.
fn nobody_reads(p: &syn::Pat) -> bool {
    match p {
        syn::Pat::Wild(_) | syn::Pat::Rest(_) => true,
        syn::Pat::Ident(i) => i.subpat.is_none() && i.ident.to_string().starts_with('_'),
        _ => false,
    }
}

/// `matches!(<value>, <pattern> if <guard>)`.
struct Matches {
    value: syn::Expr,
    pattern: syn::Pat,
    guard: Option<syn::Expr>,
}

impl syn::parse::Parse for Matches {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Matches> {
        let value = input.parse()?;
        input.parse::<syn::Token![,]>()?;
        let pattern = syn::Pat::parse_multi_with_leading_vert(input)?;
        let guard = match input.parse::<Option<syn::Token![if]>>()? {
            Some(_) => Some(input.parse()?),
            None => None,
        };
        input.parse::<Option<syn::Token![,]>>()?;
        Ok(Matches { value, pattern, guard })
    }
}

/// The attributes of a node, by the names of its kinds; one that `syn` does not take apart has none.
macro_rules! attrs_of {
    ($node:expr, $of:ty: $($kind:ident)*) => {{
        type Of = $of;
        match $node {
            $(Of::$kind(x) => &x.attrs,)*
            _ => &[],
        }
    }};
}

fn item_attrs(i: &syn::Item) -> &[syn::Attribute] {
    attrs_of!(i, syn::Item: Const Enum ExternCrate Fn ForeignMod Impl Macro Mod Static Struct Trait TraitAlias Type Union Use)
}

fn expr_attrs(e: &syn::Expr) -> &[syn::Attribute] {
    attrs_of!(e, syn::Expr:
        Array Assign Async Await Binary Block Break Call Cast Closure Const Continue Field ForLoop Group If Index Infer Let Lit Loop Macro
        Match MethodCall Paren Path Range RawAddr Reference Repeat Return Struct Try TryBlock Tuple Unary Unsafe While Yield)
}

/// The part of a statement that syn gives the statement's attributes to.
fn leftmost(mut e: &syn::Expr) -> &syn::Expr {
    loop {
        e = match e {
            syn::Expr::Assign(x) => &x.left,
            syn::Expr::Binary(x) => &x.left,
            syn::Expr::Cast(x) => &x.expr,
            _ => return e,
        }
    }
}

#[derive(Default)]
struct Walk {
    sites: Vec<Site>,
    perhaps: Vec<Perhaps>,
    /// Where code stands that only tests see: the lines and columns of its beginning and its end.
    tests: Vec<[(usize, usize); 2]>,
    /// Modules in files of their own that only tests see.
    test_modules: Vec<String>,
    /// The lines of the attributes that take [`LINT`] back without a reason.
    lifted: Vec<usize>,
    /// The names of this function that hold the listing of a folder.
    listings: BTreeSet<String>,
    /// The questions to Debrief's store, when only their answers are looked for ([`store`]).
    questions: Option<std::rc::Rc<BTreeSet<String>>>,
    /// Debrief's listings of folders are looked for ([`store`]).
    folders: bool,
}

/// The 1-based line and column of a place in the text.
fn at(place: proc_macro2::LineColumn) -> (usize, usize) {
    (place.line, place.column + 1)
}

/// The place of a form, unless the result is a conversion or only borrowed.
fn place(line: usize, form: Form, of: Maker) -> Option<Site> {
    let of = match of {
        Maker::Borrowed => return None,
        Maker::Call(name) if CONVERSIONS.iter().any(|(c, _)| *c == name) => return None,
        Maker::Call(name) => Some(name),
        Maker::NotShown => None,
    };
    Some(Site { line, form, of })
}

impl Walk {
    fn site(&mut self, line: usize, form: Form, of: Maker) {
        if let Some(questions) = &self.questions
            && !matches!(&of, Maker::Call(name) if questions.contains(name))
        {
            return;
        }
        self.sites.extend(place(line, form, of));
    }

    fn half(&mut self, place: &impl syn::spanned::Spanned) {
        if self.questions.is_some() {
            let line = place.span().start().line;
            self.sites.push(Site {
                line,
                form: Form::Half,
                of: None,
            });
        }
    }

    fn maker(&self, e: &syn::Expr) -> Maker {
        match &self.questions {
            None => maker(e),
            Some(questions) => store::maker(e, questions),
        }
    }

    /// What the names in `pat` hold from here on.
    fn named(&mut self, pat: &syn::Pat, value: &syn::Expr) {
        let listing = from_a_listing(value);
        for name in names_in(pat) {
            if listing {
                self.listings.insert(name);
            } else {
                self.listings.remove(&name);
            }
        }
    }

    /// The names of one function are nobody else's.
    fn in_a_function(&mut self, visit: impl FnOnce(&mut Self)) {
        let around = std::mem::take(&mut self.listings);
        visit(self);
        self.listings = around;
    }

    /// Of `read_dir(d).into_iter().flatten().flatten()` only the first: whoever repairs it repairs both.
    fn flatten(&mut self, m: &syn::ExprMethodCall) {
        let named = flattened_name(&m.receiver).is_some_and(|name| self.listings.contains(&name));
        let before = m.receiver.to_token_stream();
        let list = LISTS.into_iter().find(|l| has_word(before.clone(), l));
        if named || list.is_some() && !has_word(before, "flatten") {
            self.site(
                m.method.span().start().line,
                Form::Listing,
                Maker::Call(list.unwrap_or(LISTS[0]).into()),
            );
        }
    }

    /// Whether the forms count that are looked for only by [`store`].
    fn all_forms(&self) -> bool {
        self.questions.is_some() || self.folders
    }

    /// A use of a method of [`BY_TYPE`].
    fn perhaps(&mut self, method: &syn::Ident, start: proc_macro2::Span, of: Maker) {
        if let Some((_, form)) = BY_TYPE.iter().find(|(name, _)| method == name) {
            let at = at(start.start());
            if self.all_forms() {
                // Every question to the store and every listing is answered with a result, so nothing has to be asked of the compiler.
                return self.site(at.0, *form, of);
            }
            self.perhaps.push(Perhaps {
                at,
                site: place(at.0, *form, of),
            });
        }
    }

    /// Whether a shipped build can hold the node with these attributes; where one can't, its place is kept.
    fn ships(&mut self, attrs: &[syn::Attribute], node: &impl syn::spanned::Spanned) -> bool {
        let tests = only_tests(attrs);
        if tests {
            let span = node.span();
            self.tests.push([at(span.start()), at(span.end())]);
        }
        !tests
    }

    /// Patterns, each with whether a guard stands behind it, beside what they are matched with. `open`: the line, when what fits none
    /// of them goes on elsewhere; the arms of a `match` take it all.
    fn patterns<'a>(&mut self, form: Form, open: Option<usize>, pats: impl IntoIterator<Item = (&'a syn::Pat, bool)>, value: &syn::Expr) {
        let mut found = Vec::new();
        for (pat, guarded) in pats {
            let from = found.len();
            parts(pat, &[], &mut found);
            found[from..].iter_mut().for_each(|p| p.guarded = guarded);
        }
        for p in found.iter().filter(|p| p.says == Says::Err { unread: true }) {
            self.site(p.line, Form::ErrUnread, self.maker(made(value, &p.at)));
        }
        for (line, value) in lost(&found, open, value) {
            self.site(line, form, self.maker(value));
        }
    }

    /// The arguments of the `matches!` in this line; what does not parse as such is read like those of any other macro.
    fn matches(&mut self, line: usize, ts: TokenStream) {
        match syn::parse2::<Matches>(ts.clone()) {
            Ok(m) => {
                self.patterns(Form::MatchesOk, Some(line), [(&m.pattern, m.guard.is_some())], &m.value);
                self.visit_expr(&m.value);
                m.guard.iter().for_each(|g| self.visit_expr(g));
            }
            Err(_) => self.tokens(ts),
        }
    }

    /// `.ok()`, `Err(_)` and the methods of [`BY_TYPE`] in a macro's arguments, which `syn` does not parse: the name before the last brackets made the result of `.ok()`.
    fn tokens(&mut self, ts: TokenStream) {
        let ts: Vec<TokenTree> = ts.into_iter().collect();
        let macro_named = |i: usize, name: &str| matches!((ts.get(i), ts.get(i + 1)), (Some(TokenTree::Ident(id)), Some(TokenTree::Punct(p))) if id == name && p.as_char() == '!');
        for (i, t) in ts.iter().enumerate() {
            match t {
                TokenTree::Group(g) if i >= 2 && macro_named(i - 2, "matches") => {
                    self.matches(ts[i - 2].span().start().line, g.stream());
                }
                TokenTree::Group(g) => self.tokens(g.stream()),
                TokenTree::Ident(id) if id == "Err" => {
                    if let Some(TokenTree::Group(g)) = ts.get(i + 1)
                        && unread(g)
                    {
                        self.site(id.span().start().line, Form::ErrUnread, Maker::NotShown);
                    }
                }
                TokenTree::Ident(id) if id == "ok" || BY_TYPE.iter().any(|(name, _)| id == name) => {
                    let called = matches!(ts.get(i + 1), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis && (id != "ok" || g.stream().is_empty()));
                    let before = |n: usize| i.checked_sub(n).and_then(|at| ts.get(at));
                    if !called || !matches!(before(1), Some(TokenTree::Punct(p)) if p.as_char() == '.') {
                        continue;
                    }
                    let of = maker_before(&ts, i - 1).0;
                    if id == "ok" {
                        self.site(id.span().start().line, Form::Ok, of);
                    } else {
                        self.perhaps(id, id.span(), of);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Whether the brackets behind an `Err` hold only a pattern that nobody reads.
fn unread(g: &proc_macro2::Group) -> bool {
    let parse = |input: syn::parse::ParseStream| syn::Pat::parse_single(input);
    g.delimiter() == Delimiter::Parenthesis && syn::parse::Parser::parse2(parse, g.stream()).is_ok_and(|p| nobody_reads(&p))
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_attribute(&mut self, a: &'ast syn::Attribute) {
        if lifts(&a.meta) == Some(Reason::Missing) {
            self.lifted.push(a.pound_token.span.start().line);
        }
    }

    fn visit_item(&mut self, i: &'ast syn::Item) {
        if self.ships(item_attrs(i), i) {
            syn::visit::visit_item(self, i);
        } else if let syn::Item::Mod(m) = i
            && m.content.is_none()
        {
            self.test_modules.push(m.ident.to_string());
        }
    }

    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.in_a_function(|walk| syn::visit::visit_item_fn(walk, f));
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        self.in_a_function(|walk| syn::visit::visit_impl_item_fn(walk, f));
    }

    fn visit_impl_item(&mut self, i: &'ast syn::ImplItem) {
        if self.ships(attrs_of!(i, syn::ImplItem: Const Fn Type Macro), i) {
            syn::visit::visit_impl_item(self, i);
        }
    }

    fn visit_trait_item(&mut self, i: &'ast syn::TraitItem) {
        if self.ships(attrs_of!(i, syn::TraitItem: Const Fn Type Macro), i) {
            syn::visit::visit_trait_item(self, i);
        }
    }

    fn visit_stmt(&mut self, s: &'ast syn::Stmt) {
        // syn hangs the attributes of a statement on its leftmost part: in `#[cfg(test)] x = look().ok();` on `x`.
        let of_the_statement = match s {
            syn::Stmt::Expr(e, _) => expr_attrs(leftmost(e)),
            _ => &[],
        };
        if self.ships(of_the_statement, s) {
            syn::visit::visit_stmt(self, s);
        }
    }

    fn visit_stmt_macro(&mut self, m: &'ast syn::StmtMacro) {
        if self.ships(&m.attrs, m) {
            syn::visit::visit_stmt_macro(self, m);
        }
    }

    fn visit_expr(&mut self, e: &'ast syn::Expr) {
        if self.ships(expr_attrs(e), e) {
            syn::visit::visit_expr(self, e);
        }
    }

    fn visit_arm(&mut self, a: &'ast syn::Arm) {
        if self.ships(&a.attrs, a) {
            syn::visit::visit_arm(self, a);
        }
    }

    fn visit_field_value(&mut self, f: &'ast syn::FieldValue) {
        if self.ships(&f.attrs, f) {
            syn::visit::visit_field_value(self, f);
        }
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func
            && let Some(name) = p.path.segments.last().map(|s| &s.ident)
            && name == LIST_FOLDER
            && store::reads_nothing(&c.args)
        {
            self.site(name.span().start().line, Form::ListFolder, Maker::Call(LIST_FOLDER.into()));
        }
        syn::visit::visit_expr_call(self, c);
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        if m.method == "ok" && m.args.is_empty() {
            self.site(m.method.span().start().line, Form::Ok, self.maker(&m.receiver));
        }
        if m.method == "flatten" {
            self.flatten(m);
        }
        if (m.method == "is_ok" || m.method == "is_err")
            && let of @ Maker::Call(_) = self.maker(&m.receiver)
            && matches!(&of, Maker::Call(name) if self.all_forms() || LOOKS.contains(&name.as_str()))
        {
            self.site(m.method.span().start().line, Form::Asked, of);
        }
        self.perhaps(&m.method, m.method.span(), self.maker(&m.receiver));
        if self.all_forms() && m.method == "unwrap_or_else" && store::reads_nothing(&m.args) {
            self.site(m.method.span().start().line, Form::UnwrapOrElse, self.maker(&m.receiver));
        }
        // What the closure is given is the listing itself.
        let around = self.listings.clone();
        if ["map", "flat_map", "and_then"].iter().any(|name| m.method == name) {
            for a in &m.args {
                if let syn::Expr::Closure(c) = a {
                    c.inputs.iter().for_each(|given| self.named(given, &m.receiver));
                }
            }
        }
        syn::visit::visit_expr_method_call(self, m);
        self.listings = around;
    }

    fn visit_expr_path(&mut self, p: &'ast syn::ExprPath) {
        let mut last = p.path.segments.iter().rev();
        if let (Some(method), Some(of)) = (last.next(), last.next())
            && of.ident == "Result"
        {
            if method.ident == "ok" {
                self.site(method.ident.span().start().line, Form::Ok, Maker::NotShown);
            }
            self.perhaps(&method.ident, syn::spanned::Spanned::span(&p.path), Maker::NotShown);
        }
        syn::visit::visit_expr_path(self, p);
    }

    fn visit_expr_field(&mut self, f: &'ast syn::ExprField) {
        if matches!(&f.member, syn::Member::Unnamed(i) if i.index == 0) && store::gives_parts(&f.base) {
            self.half(&f.member);
        }
        syn::visit::visit_expr_field(self, f);
    }

    fn visit_local(&mut self, l: &'ast syn::Local) {
        if !self.ships(&l.attrs, l) {
            return;
        }
        if let (syn::Pat::Tuple(both), Some(init)) = (&l.pat, &l.init)
            && both.elems.iter().nth(1).is_some_and(nobody_reads)
            && store::gives_parts(&init.expr)
        {
            self.half(&l.let_token);
        }
        if let Some(init) = &l.init {
            let open = init.diverge.as_ref().map(|_| l.let_token.span.start().line);
            self.patterns(Form::LetElse, open, [(&l.pat, false)], &init.expr);
            if self.all_forms() && matches!(l.pat, syn::Pat::Wild(_)) {
                self.site(l.let_token.span.start().line, Form::LetUnderscore, self.maker(&init.expr));
            }
        }
        syn::visit::visit_local(self, l);
        if let Some(init) = &l.init {
            self.named(&l.pat, &init.expr);
        }
    }

    fn visit_expr_let(&mut self, l: &'ast syn::ExprLet) {
        self.patterns(Form::IfLet, Some(l.let_token.span.start().line), [(&*l.pat, false)], &l.expr);
        self.named(&l.pat, &l.expr);
        syn::visit::visit_expr_let(self, l);
    }

    fn visit_expr_match(&mut self, m: &'ast syn::ExprMatch) {
        let arms = m.arms.iter().filter(|a| !only_tests(&a.attrs));
        self.patterns(Form::Rest, None, arms.map(|a| (&a.pat, a.guard.is_some())), &m.expr);
        m.arms.iter().for_each(|a| self.named(&a.pat, &m.expr));
        syn::visit::visit_expr_match(self, m);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        attributes(m.tokens.clone(), &|a| lifts(a) == Some(Reason::Missing), &mut self.lifted);
        if m.path.is_ident("matches") {
            self.matches(syn::spanned::Spanned::span(&m.path).start().line, m.tokens.clone());
        } else {
            self.tokens(m.tokens.clone());
        }
    }
}

/// Whether an attribute at the head of a root denies [`LINT`] in every build: `deny(..)`, alone or behind `not(test)`.
fn denies(attr: &syn::Meta) -> bool {
    let syn::Meta::List(l) = attr else { return false };
    let Ok(parts) = l.parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated) else {
        return false;
    };
    if l.path.is_ident("deny") {
        return parts.iter().any(|p| p.path().segments.last().is_some_and(|s| s.ident == LINT));
    }
    let mut parts = parts.iter();
    l.path.is_ident("cfg_attr")
        && parts
            .next()
            .is_some_and(|cfg| cfg.to_token_stream().to_string().replace(' ', "") == "not(test)")
        && parts.any(denies)
}

/// Whether an exception to [`LINT`] says why; the missing reason is the smaller one, so it wins among several.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reason {
    Missing,
    Given,
}

/// Whether an attribute takes [`LINT`] back (or its whole group), alone or behind a condition that a shipped build can meet.
fn lifts(attr: &syn::Meta) -> Option<Reason> {
    takes_back(attr, &[LINT, "restriction"], &|cfg| can_be(true, cfg))
}

/// The same for [`BAN`], which holds in tests too, so every condition counts.
fn lifts_ban(attr: &syn::Meta) -> Option<Reason> {
    takes_back(attr, &[BAN, "style", "all"], &|_| true)
}

/// Whether an attribute takes back one of the lints `names`, alone or behind a condition that `can_hold`, and whether it says why.
fn takes_back(attr: &syn::Meta, names: &[&str], can_hold: &dyn Fn(&syn::Meta) -> bool) -> Option<Reason> {
    let syn::Meta::List(l) = attr else { return None };
    let level = ["allow", "expect", "warn"].iter().any(|level| l.path.is_ident(level));
    if l.path.is_ident("cfg_attr") {
        // `cfg_attr(true, ..)` holds and is no `Meta`: of a condition that can't be read, nobody knows that it never holds.
        let split = |input: syn::parse::ParseStream| {
            let mut condition = TokenStream::new();
            while !input.is_empty() && !input.peek(syn::Token![,]) {
                condition.extend([input.parse::<TokenTree>()?]);
            }
            input.parse::<Option<syn::Token![,]>>()?;
            Ok((condition, Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated(input)?))
        };
        // What does not parse stops the compiler, so it lifts nothing.
        let (condition, then) = l.parse_args_with(split).ok()?;
        let holds = syn::parse2(condition).map_or(true, |cfg| can_hold(&cfg));
        return then.iter().filter(|_| holds).filter_map(|m| takes_back(m, names, can_hold)).min();
    }
    if !level {
        return None;
    }
    // As above.
    let parts = l.parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated).ok()?;
    let named = |p: &syn::Meta| p.path().segments.last().is_some_and(|s| names.iter().any(|n| s.ident == n));
    let said = |p: &syn::Meta| match p {
        syn::Meta::NameValue(v) if v.path.is_ident("reason") => match &v.value {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(why), ..
            }) => !why.value().trim().is_empty(),
            _ => false,
        },
        _ => false,
    };
    let reason = if parts.iter().any(said) { Reason::Given } else { Reason::Missing };
    parts.iter().any(named).then_some(reason)
}

/// The attributes in `ts`, at any depth and in a macro's arguments too, for which `is` holds: the line of each.
fn attributes(ts: TokenStream, is: &dyn Fn(&syn::Meta) -> bool, out: &mut Vec<usize>) {
    let ts: Vec<TokenTree> = ts.into_iter().collect();
    for (i, t) in ts.iter().enumerate() {
        match t {
            TokenTree::Punct(p) if p.as_char() == '#' => {
                let inner = matches!(ts.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == '!');
                if let Some(TokenTree::Group(g)) = ts.get(i + 1 + usize::from(inner))
                    && syn::parse2(g.stream()).is_ok_and(|attr| is(&attr))
                {
                    out.push(p.span().start().line);
                }
            }
            TokenTree::Group(g) => attributes(g.stream(), is, out),
            _ => {}
        }
    }
}

/// The lines of the exceptions to the bans of `crates/clippy.toml` that give no reason, in every part of a file.
///
/// # Errors
/// The text is no Rust.
pub fn bare_ban_exceptions(text: &str) -> Result<Vec<usize>, syn::Error> {
    let mut out = Vec::new();
    attributes(syn::parse_str(text)?, &|a| lifts_ban(a) == Some(Reason::Missing), &mut out);
    Ok(out)
}

/// One file that was read, with what [`scan_file`] found in it.
struct File {
    rel: String,
    text: std::rc::Rc<String>,
    scanned: Scanned,
}

/// What one file holds.
struct Scanned {
    sites: Vec<Site>,
    perhaps: Vec<Perhaps>,
    tests: Vec<[(usize, usize); 2]>,
    test_modules: Vec<String>,
    /// Whether the head of the file denies [`LINT`].
    denies: bool,
    /// The lines of the attributes that take [`LINT`] back without a reason, and of those at the head of the file with or without one.
    lifted: Vec<usize>,
    lifted_at_head: Vec<usize>,
}

fn scan_file(text: &str) -> Result<Scanned, syn::Error> {
    scan_with(text, Walk::default())
}

fn scan_with(text: &str, mut w: Walk) -> Result<Scanned, syn::Error> {
    let file = syn::parse_file(text)?;
    if !only_tests(&file.attrs) {
        w.visit_file(&file);
    }
    w.sites.sort();
    // An empty file has nothing for the lint to look at.
    let denies = file.items.is_empty() || file.attrs.iter().any(|a| denies(&a.meta));
    let shipped = !only_tests(&file.attrs);
    let at_head = file.attrs.iter().filter(|a| shipped && lifts(&a.meta).is_some());
    Ok(Scanned {
        lifted: w.lifted,
        lifted_at_head: at_head.map(|a| a.pound_token.span.start().line).collect(),
        sites: w.sites,
        perhaps: w.perhaps,
        tests: if shipped { w.tests } else { vec![[(0, 0), (usize::MAX, 0)]] },
        test_modules: w.test_modules,
        denies,
    })
}

/// The places of one file's production code that drop an error, in source order; why the file could not be read otherwise.
pub fn scan(text: &str) -> Result<Vec<Site>, syn::Error> {
    scan_file(text).map(|s| s.sites)
}

/// The finding of one place, marked with its reason when one stands beside it.
fn judge_site(rel: &str, view: &CommentView, s: &Site) -> Finding {
    let of = match &s.of {
        Some(f) => format!("the result of `{f}`"),
        None => "a result".into(),
    };
    let message = format!(
        "`{}` throws away why {of} failed: a failure then reads as \"nothing there\"",
        s.form.text()
    );
    view.waiver(s.line, TAG).apply(finding(rel, s.line, message, FIX), || {
        finding(rel, s.line, "the comment beside the dropped error gives no reason", FIX_REASON)
    })
}

/// The findings of one file's sites, and the comments that excuse nothing. Whether a place of [`BY_TYPE`] needs its comment is not known here,
/// so there every comment counts as used.
fn judge(rel: &str, text: &str, scanned: &Scanned) -> Vec<Finding> {
    let view = CommentView::of(text, Kind::Rust);
    let mut out: Vec<Finding> = scanned.sites.iter().map(|s| judge_site(rel, &view, s)).collect();
    let places = scanned.sites.iter().chain(scanned.perhaps.iter().filter_map(|p| p.site.as_ref()));
    let used: Vec<usize> = places.filter_map(|s| view.waiver_line(s.line, TAG)).collect();
    for line in view.reasoned_lines(TAG).into_iter().filter(|l| !used.contains(l)) {
        out.push(finding(rel, line, "this comment excuses no dropped error", FIX_UNUSED));
    }
    out
}

/// The findings of the attributes that take [`LINT`] back.
fn judge_lifted(rel: &str, scanned: &Scanned) -> Vec<Finding> {
    let head: &[usize] = if head(rel) { &scanned.lifted_at_head } else { &[] };
    let whole = head.iter().map(|line| {
        let message = if of_the_tool(rel) {
            "this takes the `deny` of `let_underscore_must_use` back for the whole module"
        } else {
            "this takes the `deny` of `let_underscore_must_use` back for the whole crate"
        };
        finding(rel, *line, message, FIX_LIFTED_ROOT)
    });
    let place = scanned.lifted.iter().filter(|line| !head.contains(line)).map(|line| {
        let message = "this lets `let _ =` throw an error away and gives no reason";
        finding(rel, *line, message, FIX_LIFTED)
    });
    whole.chain(place).collect()
}

/// The developer tool. It is one crate, and each of its top modules is held by itself.
const TOOL: &str = "tools/paddock-dev";

/// The names of the top modules of the tool that are not held yet.
pub const CONFIG: &str = "conformance/c202.toml";

/// Whether the file is code of the developer tool.
fn of_the_tool(rel: &str) -> bool {
    rel.strip_prefix(TOOL).is_some_and(|below| below.starts_with("/src/"))
}

/// Whether the check reads the file: production code of a shared crate, of the kit or of the tool, as far as the path says.
fn read(rel: &str) -> bool {
    let mut parts = rel.split('/');
    let shared = matches!(parts.next(), Some("crates" | "kit")) && parts.nth(1) == Some("src");
    rel.ends_with(".rs") && (shared || of_the_tool(rel)) && !is_test_file(rel) && !HELPERS.iter().any(|(h, _)| rel.starts_with(h))
}

/// Whether the file is the root of a crate: a library or a program.
fn root(rel: &str) -> bool {
    let Some((_, below)) = rel.split_once("/src/") else { return false };
    let own = |b: &str| match b.split_once('/') {
        None => true,
        Some((_, file)) => file == "main.rs",
    };
    below == "lib.rs" || below == "main.rs" || below.strip_prefix("bin/").is_some_and(own)
}

/// The crate a file belongs to: `crates/<crate>/..`, `kit/<crate>/..`, `tools/<crate>/..`.
fn crate_of(rel: &str) -> &str {
    rel.split('/').nth(1).unwrap_or(rel)
}

/// The part that is held as one: a shared crate, or a top module of the tool.
fn part_of(rel: &str) -> (&str, Option<&str>) {
    let module = || rel.split('/').nth(3).map(|m| m.trim_end_matches(".rs"));
    (crate_of(rel), of_the_tool(rel).then(module).flatten())
}

/// Whether the mark of a part stands at the head of this file: a root of a shared crate, or the file of a top module of the tool.
fn head(rel: &str) -> bool {
    if !of_the_tool(rel) {
        return root(rel);
    }
    let mut below = rel.split('/').skip(4);
    match below.next() {
        None => true,
        Some(file) => file == "mod.rs" && below.next().is_none(),
    }
}

/// Whether a part says that it drops no error: every head of it denies [`LINT`].
enum Held<'a> {
    Yes,
    /// This head doesn't say it.
    No(&'a str),
    /// No head was read.
    NotKnown,
}

fn held<'a>(files: &[&'a File]) -> Held<'a> {
    let mut heads = files.iter().filter(|f| head(&f.rel)).peekable();
    if heads.peek().is_none() {
        return Held::NotKnown;
    }
    heads.find(|f| !f.scanned.denies).map_or(Held::Yes, |f| Held::No(&f.rel))
}

/// The one finding of a crate that is not held.
fn not_held(root: &str, name: &str, places: usize) -> Finding {
    let message = format!(
        "{name} is not held: this root lets `let _ =` throw an error away without a word, and {places} place(s) of the crate drop one in another form"
    );
    finding(root, 1, message, FIX_ROOT)
}

/// The names that [`CONFIG`] holds.
///
/// # Errors
/// It is no table with this one list, each name once and in order.
fn listed(text: &str) -> Result<Vec<String>, String> {
    let table: toml::Table = text.parse().map_err(|why: toml::de::Error| why.message().to_string())?;
    if let Some(other) = table.keys().find(|key| *key != "not_held") {
        return Err(format!("nothing here is called `{other}`"));
    }
    let names = table
        .get("not_held")
        .and_then(toml::Value::as_array)
        .ok_or("it lacks the list `not_held`")?;
    let name = |v: &toml::Value| {
        v.as_str()
            .map(String::from)
            .ok_or_else(|| format!("`not_held` holds {}, which is no name", v.type_str()))
    };
    let not_held = names.iter().map(name).collect::<Result<Vec<_>, _>>()?;
    match not_held.windows(2).find(|two| two[0] >= two[1]) {
        Some(two) => Err(format!(
            "`{}` stands behind `{}`: each name once, in the order of the alphabet",
            two[1], two[0]
        )),
        None => Ok(not_held),
    }
}

/// The top modules of the tool that are not held are those that [`CONFIG`] names, and it names none that it lacks at the merge base: so a new
/// one is held from its first day and an old one can't lose its mark, also when another one goes in the same change.
fn judge_list(ctx: &Ctx, not_held: &[&str]) -> Vec<Finding> {
    let broken = |why: String| {
        let message = format!("which modules of {TOOL} may be not held is not known: {why}");
        vec![
            finding(CONFIG, 1, message, FIX_CONFIG)
                .unwaivable()
                .with_outcome(Outcome::NotMeasured),
        ]
    };
    let text = ctx.read(CONFIG);
    let may = match &text {
        None if ctx.exists(CONFIG) => return broken("the file can't be read".into()),
        None => Vec::new(),
        Some(text) => match listed(text) {
            Ok(names) => names,
            Err(why) => return broken(why),
        },
    };
    let mut out = Vec::new();
    let mut say = |names: Vec<&str>, what: &str, fix| {
        if !names.is_empty() {
            out.push(finding(
                CONFIG,
                1,
                format!("top modules of {TOOL} {what}: {}", names.join(", ")),
                fix,
            ));
        }
    };
    let new = not_held.iter().copied().filter(|name| !may.iter().any(|m| m == name));
    say(
        new.collect(),
        "that are not held and don't stand here, so they are new, renamed or lost their line",
        FIX_HEAD,
    );
    let done = may.iter().map(String::as_str).filter(|name| !not_held.contains(name));
    say(done.collect(), "that stand here and are held or gone", FIX_NAMES);
    if ctx.is_in_memory() || text.is_none() || !is_work_tree(ctx.root()) {
        return out;
    }
    out.extend(judge_growth(ctx, &may));
    out
}

/// What the list says of `text` as an undo is judged: a name with the file whose head lost or got the line.
fn rows(ctx: &Ctx, text: &str) -> Result<Vec<undone::Row>, String> {
    let row = |name: String| {
        let own = format!("{TOOL}/src/{name}.rs");
        undone::Row {
            file: if ctx.exists(&own) {
                own
            } else {
                format!("{TOOL}/src/{name}/mod.rs")
            },
            key: name,
            words: String::new(),
            count: 1,
        }
    };
    Ok(listed(text)?.into_iter().map(row).collect())
}

/// The names that the list lacks where this branch began: growth, unless they come back by undoing what a landing did or the user approved them.
fn judge_growth(ctx: &Ctx, may: &[String]) -> Option<Finding> {
    let exact = |name: &String| name.clone();
    match growth(ctx.root(), &ctx.base_ref(), CONFIG, may, &listed, &exact, None) {
        Growth::Unmeasured(why) => Some(unmeasured_finding(
            ctx.must_see_its_target(),
            "C202",
            RULE,
            CONFIG,
            "the list of modules that are not held",
            &why,
        )),
        Growth::Added { added: 0, .. } => growth_approval::stale_finding(ctx, "C202", RULE),
        Growth::Added { fresh, .. } => {
            let of = |text: &str| rows(ctx, text);
            let list = undone::List { file: CONFIG, rows: &of };
            let Standing::Stands { detail, ask, severity } = growth_approval::standing(ctx, "C202", &fresh, &Reverts::Count(&list)) else {
                return None;
            };
            let message = format!("names that this list lacks where this branch began: {}{detail}", fresh.join(", "));
            let found = finding(CONFIG, 1, message, &format!("{FIX_HEAD} {ask}"))
                .unwaivable()
                .as_base_growth();
            Some(growth_approval::at_severity(found, severity))
        }
    }
}

/// Where the module `name` that `rel` declares lies, without the end `.rs` or `/`.
fn module_at(rel: &str, name: &str) -> String {
    let (dir, file) = rel.rsplit_once('/').unwrap_or(("", rel));
    match file.strip_suffix(".rs") {
        Some("lib" | "main" | "mod") | None => format!("{dir}/{name}"),
        Some(own) => format!("{dir}/{own}/{name}"),
    }
}

fn not_read(f: &str, line: usize, why: &str) -> Finding {
    Finding::not_looked_at("C202", RULE, f, line, why)
}

/// The files of some crates.
struct Crates {
    files: Vec<File>,
    /// Modules that only tests see, as [`module_at`] writes them.
    helpers: BTreeSet<String>,
    /// A finding for each file that could not be read.
    not_read: Vec<Finding>,
}

impl Crates {
    /// The files that a shipped build can hold.
    fn product(&self) -> impl Iterator<Item = &File> {
        let helper = |f: &str| {
            f.strip_suffix(".rs").is_some_and(|own| self.helpers.contains(own))
                || f.match_indices('/').any(|(at, _)| self.helpers.contains(&f[..at]))
        };
        self.files.iter().filter(move |f| !helper(&f.rel))
    }
}

/// Reads the crates named in `reached`.
fn read_crates(ctx: &Ctx, reached: &BTreeSet<&str>) -> Crates {
    read_files(ctx, &|f| read(f) && reached.contains(crate_of(f)), &scan_file)
}

/// Reads the files that `which` names.
fn read_files(ctx: &Ctx, which: &dyn Fn(&str) -> bool, scan_file: &dyn Fn(&str) -> Result<Scanned, syn::Error>) -> Crates {
    let mut out = Crates {
        files: Vec::new(),
        helpers: BTreeSet::new(),
        not_read: Vec::new(),
    };
    for f in ctx.tree_files().iter().filter(|f| which(f)) {
        let Some(text) = ctx.read(f) else {
            out.not_read.push(not_read(f, 1, "it can't be read"));
            continue;
        };
        match scan_file(&text) {
            Ok(scanned) => {
                out.helpers.extend(scanned.test_modules.iter().map(|name| module_at(f, name)));
                out.files.push(File {
                    rel: f.clone(),
                    text,
                    scanned,
                });
            }
            Err(why) => out.not_read.push(not_read(f, why.span().start().line, &why.to_string())),
        }
    }
    out
}

/// The check.
pub struct C202;

impl Check for C202 {
    fn id(&self) -> &'static str {
        "C202"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "the shared crates and the developer tool do not drop the reason of a failure with `.ok()`, `let Ok(..) else`, `if let Ok(..)`, `Err(_)`, `_` beside `Ok(..)` or `matches!(.., Ok(..))`, and every crate root and held module of the tool denies it for `let _ =`; nor does Debrief with the error of a question to its store"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn control(&self) -> Control {
        let red = "crates/paddock-a/src/red.rs";
        let mut expect: Vec<(&'static str, usize)> = [2, 5, 6, 7, 8, 9, 11, 15, 22, 24, 27, 28]
            .into_iter()
            .map(|line| (red, line))
            .collect();
        expect.push(("crates/paddock-b/src/lib.rs", 1));
        expect.push(("crates/paddock-b/tests/it/main.rs", 1));
        expect.push(("tools/paddock-dev/src/held.rs", 3));
        expect.push((CONFIG, 1));
        expect.extend([4, 5, 6, 9, 12, 13, 14, 15, 17, 20, 21].map(|line| ("apps/debrief/app/src/lib.rs", line)));
        Control {
            files: vec![
                (
                    red,
                    "fn a() -> Option<String> {\n    std::fs::read_to_string(p).ok()\n}\nfn b() {\n    let Ok(e) = std::fs::read_dir(d) else { return };\n    if let Ok(t) = look(e) {}\n    while let Ok(t) = next() {}\n    let x = y.and_then(Result::ok);\n    log!(\"{}\", look().ok());\n}\n#[allow(clippy::let_underscore_must_use)]\nfn c() {}\nfn d() {\n    match look() {\n        Err(_) => {}\n        Ok(()) => {}\n    }\n}\nfn e() {\n    match look() {\n        Ok(1) => {}\n        _ => {}\n    }\n    matches!(look(), Ok(1));\n}\nfn f() {\n    for e in std::fs::read_dir(d)?.flatten() {}\n    p.metadata().is_ok();\n}\n",
                ),
                (
                    "crates/paddock-a/src/lib.rs",
                    "#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]\nmod red;\n#[cfg(any(test, feature = \"test-support\"))]\nmod fake;\nfn a() -> Option<u32> {\n    text.parse().ok()\n}\nfn b() {\n    let Ok(n) = u32::try_from(x) else { return };\n    let seen = held.as_ref().ok();\n    // conformance: dropped-error — nobody waits for the answer any more\n    let x = tell().ok();\n}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        look().ok();\n    }\n}\n",
                ),
                ("crates/paddock-a/src/fake.rs", "fn a() {\n    look().ok();\n}\n"),
                ("crates/paddock-b/src/lib.rs", "fn no_lint_at_the_head() {}\n"),
                // One module of the tool that is held and drops an error, and two that are not held where one stands in the list.
                (
                    "tools/paddock-dev/src/held.rs",
                    "#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]\nfn a() {\n    look().ok();\n}\n",
                ),
                ("tools/paddock-dev/src/later.rs", "fn a() {\n    look().ok();\n}\n"),
                ("tools/paddock-dev/src/new/mod.rs", "fn a() {}\n"),
                (CONFIG, "not_held = [\"later\"]\n"),
                (
                    "apps/debrief/crates/debrief-core/src/ports/mod.rs",
                    "pub trait Query {\n    fn summary(&self) -> StoreResult<SummaryReply>;\n    fn read(&self, req: &ReadQuery) -> StoreResult<ReadReply>;\n    fn dir(&self) -> PathBuf;\n}\n",
                ),
                (
                    "apps/debrief/app/src/lib.rs",
                    "fn a(store: &dyn Store) {\n    let _ = std::fs::read_to_string(p).ok();\n    let n = text.parse().unwrap_or(1);\n    store.summary().ok();\n    store.with(|s| s.summary()).map(|s| s.fields).unwrap_or_default();\n    let Ok(s) = store.read(&q) else { return };\n    let n = store.summary()?.to.unwrap_or(0);\n    let m = file.read(&mut b).ok();\n    if let Ok(s) = store.summary() {}\n    // conformance: dropped-error \u{2014} only a suggestion\n    let s = store.summary().ok();\n    let s = store.summary().unwrap_or_else(|_| none());\n    let _ = store.summary();\n    match store.summary() { Ok(s) => {}, Err(_) => {} }\n    store.summary().is_ok();\n    let s = store.summary().unwrap_or_else(|why| said(why));\n    let n = list.parts().0.len();\n}\nfn b() {\n    for e in std::fs::read_dir(d)?.flatten() {}\n    let e = paddock_env::list_folder(d, |_| ());\n}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        store.summary().ok();\n    }\n}\n",
                ),
                (
                    "crates/paddock-b/tests/it/main.rs",
                    "#[allow(clippy::disallowed_methods)]\nfn a() {}\n#[expect(clippy::disallowed_methods, reason = \"measured\")]\nfn b() {}\n",
                ),
            ],
            expect,
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        // Some files only (`--files`): the rest of their crates is read too, for the heads and for the modules that only tests see.
        let asked = ctx.files();
        let of_the_list = asked.iter().any(|f| f == CONFIG);
        let asked: BTreeSet<&str> = asked.iter().map(String::as_str).filter(|f| read(f)).collect();
        let mut reached: BTreeSet<&str> = asked.iter().map(|f| crate_of(f)).collect();
        if of_the_list {
            reached.extend(TOOL.rsplit('/').next());
        }
        let read_in = read_crates(ctx, &reached);
        let mut findings = read_in.not_read.clone();
        let mut parts: BTreeMap<(&str, Option<&str>), Vec<&File>> = BTreeMap::new();
        let mut probes = 0;
        for file in read_in.product() {
            // For the list the head of every module counts as read.
            probes += usize::from(asked.contains(&*file.rel) || of_the_list && of_the_tool(&file.rel));
            parts.entry(part_of(&file.rel)).or_default().push(file);
        }
        // The top modules of the tool: how many there are, and those that are not held.
        let (mut modules, mut not_held_yet) = (0, Vec::new());
        for ((name, module), files) in parts {
            modules += usize::from(module.is_some());
            let found = files.iter().filter(|f| asked.contains(&*f.rel)).flat_map(|f| {
                let mut all = judge(&f.rel, &f.text, &f.scanned);
                all.extend(judge_lifted(&f.rel, &f.scanned));
                all
            });
            match (held(&files), module) {
                (Held::Yes, _) => findings.extend(found),
                (Held::No(_), Some(module)) => not_held_yet.push(module),
                (Held::No(at), None) => {
                    let places = found.filter(|f| f.inline_waiver.is_none()).count();
                    findings.push(not_held(at, name, places));
                }
                (Held::NotKnown, module) => {
                    let what = match module {
                        None => {
                            "whether this crate is held is not known: none of its roots (`src/lib.rs`, `src/main.rs`, `src/bin/*.rs`, `src/bin/*/main.rs`) could be read"
                        }
                        Some(_) => {
                            "whether this module is held is not known: its own file (`<name>.rs` or `<name>/mod.rs`) could not be read"
                        }
                    };
                    findings.push(finding(&files[0].rel, 1, what, "Repair or add that file."));
                    findings.extend(found);
                }
            }
        }
        if modules > 0 || of_the_list {
            findings.extend(judge_list(ctx, &not_held_yet));
        }
        // The bans hold in tests, examples and helpers too, and so does the reason.
        for f in ctx.files().iter().filter(|f| f.starts_with("crates/") && f.ends_with(".rs")) {
            let Some(text) = ctx.read(f) else {
                if !read(f) {
                    findings.push(not_read(f, 1, "it can't be read"));
                }
                continue;
            };
            match bare_ban_exceptions(&text) {
                Ok(lines) => findings.extend(lines.into_iter().map(|line| {
                    let message = "this lets a banned function be called and gives no reason";
                    finding(f, line, message, FIX_BAN)
                })),
                Err(why) if !read(f) => findings.push(not_read(f, why.span().start().line, &why.to_string())),
                // conformance: dropped-error — `read_crates` has put the file on the list with this reason already, and each of that list is a finding
                Err(_) => {}
            }
        }
        let of_debrief = store::judge_debrief(ctx);
        findings.extend(of_debrief.findings);
        CheckOutput {
            findings,
            probes: probes + of_debrief.read,
            completed: true,
            precondition: Precondition {
                met: probes + of_debrief.read > 0 || ctx.is_in_memory(),
                detail: format!(
                    "{probes} Rust files of the shared crates and of the tool read; {} of the tool's {modules} top modules are held; {} files of Debrief read for {} questions to its store and for the listings of folders",
                    modules - not_held_yet.len(),
                    of_debrief.read,
                    of_debrief.questions
                ),
            },
        }
    }
}
