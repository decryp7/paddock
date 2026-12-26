//! "Is this test code?", asked of the attributes of an item: the one answer for every check that reads only the production code or only the
//! tests (C178, C181, C187, C189, C191, C202).

use quote::ToTokens;
use syn::punctuated::Punctuated;

/// Whether an attribute list marks code that only tests see: `#[test]`, or a `cfg` that can't hold without them. `any(windows, test)` can.
pub fn only_tests(attrs: &[syn::Attribute]) -> bool {
    attrs
        .iter()
        .any(|a| a.path().is_ident("test") || a.path().is_ident("cfg") && a.parse_args::<syn::Meta>().is_ok_and(|cfg| !can_be(true, &cfg)))
}

/// Whether a condition of a `cfg` can be `value` where nothing is built for a test. Of every other name both is taken to be possible.
pub fn can_be(value: bool, cfg: &syn::Meta) -> bool {
    let all_of_them = |list: &syn::MetaList, value: bool, every: bool| {
        // What does not parse stops the compiler; here it hides nothing.
        let Ok(parts) = list.parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated) else {
            return true;
        };
        if every {
            parts.iter().all(|p| can_be(value, p))
        } else {
            parts.iter().any(|p| can_be(value, p))
        }
    };
    match cfg {
        syn::Meta::Path(name) if name.is_ident("test") => !value,
        syn::Meta::NameValue(v) if v.path.is_ident("feature") && v.value.to_token_stream().to_string() == "\"test-support\"" => !value,
        syn::Meta::List(l) if l.path.is_ident("all") => all_of_them(l, value, value),
        syn::Meta::List(l) if l.path.is_ident("any") => all_of_them(l, value, !value),
        syn::Meta::List(l) if l.path.is_ident("not") => all_of_them(l, !value, true),
        _ => true,
    }
}
