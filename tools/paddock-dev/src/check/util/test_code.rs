//! "Is this test code?", asked of the attributes of an item. There are two questions, and code under `cfg(any(windows, test))` answers both
//! with yes: Windows ships it, and a test build holds it.
//!
//! - A check that looks for faults in **production code** leaves out what [`only_tests`] see: C178, C187, C191 and C202.
//! - C201 asks how a whole file is built, and [`needs_test`] is its question: a feature alone never keeps a file from the users.
//! - A check that looks for faults in **tests** reads what [`tests_hold`]: C181 and C189.
//!
//! `ipc-endpoints` (C102) asks neither: its register also names the listeners behind the feature `test-support`, each with a reason, because a
//! crate can be shipped with that feature on. So it has a question of its own.

use quote::ToTokens;
use syn::punctuated::Punctuated;

/// Whether an attribute list marks code that only tests see: `#[test]`, or a `cfg` that can't hold without them. `any(windows, test)` can.
pub fn only_tests(attrs: &[syn::Attribute]) -> bool {
    marked(attrs, |cfg| !can_be(true, cfg))
}

/// Whether an attribute list marks code that needs `test` itself: a build for users can have every feature, `test-support` too.
pub fn needs_test(attrs: &[syn::Attribute]) -> bool {
    marked(attrs, |cfg| !possible(true, cfg, &|name| name.path().is_ident("test")))
}

/// Whether an attribute list marks code that is there for tests, whoever else has it: `#[test]`, or a `cfg` that holds because of `test`
/// (`any(windows, test)`, but not `not(test)`).
pub fn tests_hold(attrs: &[syn::Attribute]) -> bool {
    marked(attrs, |cfg| names_test(cfg, true))
}

/// Whether an attribute is `#[test]` (also one of a library, `#[tokio::test]`) or a `cfg` with such a condition.
fn marked(attrs: &[syn::Attribute], such: impl Fn(&syn::Meta) -> bool) -> bool {
    attrs.iter().any(|a| {
        a.path().segments.last().is_some_and(|s| s.ident == "test")
            || a.path().is_ident("cfg") && a.parse_args::<syn::Meta>().is_ok_and(|cfg| such(&cfg))
    })
}

/// The name that a condition has for a build for tests: `test`, or the feature `test-support`.
fn is_test_name(cfg: &syn::Meta) -> bool {
    match cfg {
        syn::Meta::Path(name) => name.is_ident("test"),
        syn::Meta::NameValue(v) => v.path.is_ident("feature") && v.value.to_token_stream().to_string() == "\"test-support\"",
        syn::Meta::List(_) => false,
    }
}

/// Whether a condition asks for a build for tests, at any depth; `asked`: below an even number of `not`.
fn names_test(cfg: &syn::Meta, asked: bool) -> bool {
    let syn::Meta::List(l) = cfg else {
        return asked && is_test_name(cfg);
    };
    let parts = l.parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated);
    let asked = asked != l.path.is_ident("not");
    // conformance: dropped-error — what does not parse stops the compiler
    parts.is_ok_and(|parts| parts.iter().any(|p| names_test(p, asked)))
}

/// Whether a condition of a `cfg` can be `value` where nothing is built for a test. Of every other name both is taken to be possible.
pub fn can_be(value: bool, cfg: &syn::Meta) -> bool {
    possible(value, cfg, &is_test_name)
}

/// [`can_be`] where the names that `is_test` knows are never true.
fn possible(value: bool, cfg: &syn::Meta, is_test: &dyn Fn(&syn::Meta) -> bool) -> bool {
    let all_of_them = |list: &syn::MetaList, value: bool, every: bool| {
        // What does not parse stops the compiler; here it hides nothing.
        let Ok(parts) = list.parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated) else {
            return true;
        };
        if every {
            parts.iter().all(|p| possible(value, p, is_test))
        } else {
            parts.iter().any(|p| possible(value, p, is_test))
        }
    };
    match cfg {
        name if is_test(name) => !value,
        syn::Meta::List(l) if l.path.is_ident("all") => all_of_them(l, value, value),
        syn::Meta::List(l) if l.path.is_ident("any") => all_of_them(l, value, !value),
        syn::Meta::List(l) if l.path.is_ident("not") => all_of_them(l, !value, true),
        _ => true,
    }
}
