//! The `mod name;` lines of a Rust text that bring in a file by a `#[path]`, read with `syn`: the reader behind the graph's port
//! (`RustLex::path_mods`). What they mean is [`paddock_repo_graph::model::mounts`]'s to say.

use paddock_repo_graph::model::mounts::{PathMod, PathMods};
use proc_macro2::{TokenStream, TokenTree};

/// The lines of `text`, also those that hold on some systems only, and how many others stand where nobody can follow them.
///
/// # Errors
///
/// Why the text is no Rust.
pub fn path_mods(text: &str) -> Result<PathMods, String> {
    let file = syn::parse_file(text).map_err(|e| format!("it does not parse as Rust: {e}"))?;
    let mut all = PathMods::default();
    let seen = walk(&file.items, &[], &mut all.mods);
    let tokens: TokenStream = text.parse().map_err(|e| format!("it is no Rust: {e}"))?;
    all.hidden = path_lines(tokens).abs_diff(seen);
    Ok(all)
}

/// `inside`: the inline modules around `items`. The answer is how many lines it saw.
fn walk(items: &[syn::Item], inside: &[String], out: &mut Vec<PathMod>) -> usize {
    let mut lines = 0;
    for item in items {
        let syn::Item::Mod(m) = item else { continue };
        let name = m.ident.to_string();
        lines += m.attrs.iter().filter_map(path_of).count();
        if let Some((_, items)) = &m.content {
            lines += walk(items, &[inside, &[name]].concat(), out);
        } else {
            // One for each system may stand there: each file is this module.
            out.extend(m.attrs.iter().filter_map(path_of).map(|path| PathMod {
                path,
                inside: inside.to_vec(),
                name: name.clone(),
            }));
        }
    }
    lines
}

/// How many attributes with a `path` stand in the text, wherever they are.
fn path_lines(tokens: TokenStream) -> usize {
    let mut all = 0;
    let mut hash = false;
    for token in tokens {
        if let TokenTree::Group(g) = &token {
            all += if hash {
                usize::from(says_path(g.stream()))
            } else {
                path_lines(g.stream())
            };
        }
        hash = matches!(&token, TokenTree::Punct(p) if p.as_char() == '#');
    }
    all
}

/// Whether `path = ".."` stands in this attribute, also inside a `cfg_attr`.
fn says_path(attribute: TokenStream) -> bool {
    let all: Vec<TokenTree> = attribute.into_iter().collect();
    let here = |w: &[TokenTree]| matches!(w, [TokenTree::Ident(i), TokenTree::Punct(p), TokenTree::Literal(_)] if i == "path" && p.as_char() == '=');
    all.windows(3).any(here) || all.iter().any(|t| matches!(t, TokenTree::Group(g) if says_path(g.stream())))
}

/// The value of a `path`, also of one that holds only on some systems (`cfg_attr`).
fn path_of(a: &syn::Attribute) -> Option<String> {
    let of = |m: &syn::Meta| match m {
        syn::Meta::NameValue(syn::MetaNameValue {
            path,
            value: syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }),
            ..
        }) if path.is_ident("path") => Some(s.value()),
        _ => None,
    };
    if !a.path().is_ident("cfg_attr") {
        return of(&a.meta);
    }
    let every = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated;
    a.parse_args_with(every).ok()?.iter().skip(1).find_map(of)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_that_the_walk_does_not_reach_is_counted_and_another_word_path_is_none() {
        let of = |text: &str| path_mods(text).unwrap();
        for hidden in [
            "cfg_select! { unix => { #[path = \"u.rs\"] mod os; } _ => { mod os; } }",
            "fn f() { #[path = r\"u.rs\"] mod os; }",
            "#[path = \"y.rs\"] mod y; m!(#[cfg_attr(unix, path = \"u.rs\")] mod os;);",
        ] {
            assert_eq!(of(hidden).hidden, 1, "{hidden}");
        }
        let all = of("#[path = r#\"u.rs\"#] mod os; #[serde(rename = \"path\")] struct A; fn f() { path = \"u.rs\"; }");
        let os = PathMod {
            path: "u.rs".into(),
            inside: vec![],
            name: "os".into(),
        };
        assert_eq!((all.mods, all.hidden), (vec![os], 0));
        assert!(path_mods("mod {").unwrap_err().contains("does not parse"));
    }

    #[test]
    fn a_line_says_its_path_its_module_and_the_modules_around_it() {
        let text = "#[path = \"x_tests.rs\"]\nmod tests;\nmod plain;\nmod inner {\n    #[path = \"deep.rs\"]\n    mod a;\n}\n\
                    #[cfg_attr(unix, path = \"u.rs\")]\n#[cfg_attr(windows, path = \"w.rs\")]\nmod sys;\n";
        let said: Vec<String> = path_mods(text)
            .unwrap()
            .mods
            .iter()
            .map(|m| format!("{} {} {}", m.path, m.inside.join("::"), m.name))
            .collect();
        assert_eq!(said, ["x_tests.rs  tests", "deep.rs inner a", "u.rs  sys", "w.rs  sys"]);
    }
}
