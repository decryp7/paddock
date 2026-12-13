//! Masking (ADR 0022 G.5): the values of the variables named in `DEVKIT_MASK` are never printed. The redactor of `paddock-log`
//! handles secret-shaped keys and values; this adds the caller's own named variables (generalising `CI_MASK`).

/// The shortest value masked: a one or two character value would blank unrelated text.
pub const MIN_VALUE: usize = 4;
/// What replaces a masked value.
pub const MASKED: &str = "***";

/// The values to hide.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Masker {
    values: Vec<String>,
}

impl Masker {
    /// Reads the values of the variables named in `names` (comma separated) through `get` (the environment, or a fake). A variable that
    /// is unset or whose value is shorter than [`MIN_VALUE`] hides nothing.
    pub fn from_names(names: &str, get: impl Fn(&str) -> Option<String>) -> Masker {
        let mut values: Vec<String> = names
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .filter_map(&get)
            .filter(|v| v.len() >= MIN_VALUE)
            .collect();
        values.sort_by_key(|v| std::cmp::Reverse(v.len())); // the longest first: a value inside another is hidden with it
        values.dedup();
        Masker { values }
    }

    /// `text` with every value replaced by [`MASKED`].
    pub fn apply(&self, text: &str) -> String {
        self.values
            .iter()
            .fold(text.to_string(), |t, v| t.replace(v.as_str(), MASKED))
    }

    /// The runner commands that hide the values in a CI log (`::add-mask::<value>`), one per value.
    pub fn add_mask_lines(&self) -> Vec<String> {
        self.values
            .iter()
            .map(|v| format!("::add-mask::{v}"))
            .collect()
    }

    /// Whether anything is hidden.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(name: &str) -> Option<String> {
        match name {
            "TOKEN" => Some("s3cretvalue".into()),
            "SHORT" => Some("ab".into()),
            "INNER" => Some("cret".into()),
            _ => None,
        }
    }

    #[test]
    fn a_named_value_is_hidden_wherever_it_appears() {
        let m = Masker::from_names("TOKEN, MISSING,SHORT,,", env);
        assert_eq!(
            m.apply("curl -H s3cretvalue and s3cretvalue ab"),
            "curl -H *** and *** ab"
        );
        assert_eq!(m.add_mask_lines(), ["::add-mask::s3cretvalue"]);
    }

    #[test]
    fn a_value_inside_another_is_hidden_with_it_and_nothing_named_hides_nothing() {
        let m = Masker::from_names("INNER,TOKEN", env);
        assert_eq!(m.apply("x s3cretvalue y"), "x *** y");
        assert!(Masker::from_names("", env).is_empty());
        assert_eq!(Masker::from_names("SHORT", env).apply("ab"), "ab");
    }
}
