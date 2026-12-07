//! Whether an attribute list marks test code, shared by the checks that read test code with syn (C187, C189).

/// Whether an attribute list marks test code: `#[test]` or a `#[cfg(..)]` that names `test` and no `not`.
pub fn is_test_attr(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        if a.path().is_ident("test") {
            return true;
        }
        if !a.path().is_ident("cfg") {
            return false;
        }
        let s = match &a.meta {
            syn::Meta::List(l) => l.tokens.to_string(),
            _ => String::new(),
        };
        s.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == "test") && !s.contains("not")
    })
}

#[cfg(test)]
mod tests {
    use super::is_test_attr;

    fn attrs(src: &str) -> Vec<syn::Attribute> {
        syn::parse_file(&format!("{src} fn f() {{}}"))
            .unwrap()
            .items
            .into_iter()
            .find_map(|i| match i {
                syn::Item::Fn(f) => Some(f.attrs),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn test_and_cfg_test_mark_test_code_and_cfg_not_test_does_not() {
        assert!(is_test_attr(&attrs("#[test]")));
        assert!(is_test_attr(&attrs("#[cfg(test)]")));
        assert!(is_test_attr(&attrs("#[cfg(all(test, unix))]")));
        assert!(!is_test_attr(&attrs("#[cfg(not(test))]")));
        assert!(!is_test_attr(&attrs("#[cfg(unix)]")));
        assert!(!is_test_attr(&attrs("#[inline]")));
    }
}
