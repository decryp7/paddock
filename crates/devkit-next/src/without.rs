//! What a project says it doesn't have. Without this a project without a server would read "not known" for ever.

/// The things that a project can say it doesn't have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Without {
    /// It has no CI server, so no nightly either.
    pub server: bool,
    /// It has no nightly.
    pub nightly: bool,
    /// It has no landing command.
    pub landing: bool,
    /// The words that name none of them. They have no effect.
    pub unknown: Vec<String>,
}

impl Without {
    /// Reads the words of the setting: `server`, `nightly` and `landing`, with commas or spaces between them.
    pub fn parse(text: &str) -> Without {
        let mut out = Without::default();
        for word in text
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|w| !w.is_empty())
        {
            match word {
                "server" => (out.server, out.nightly) = (true, true),
                "nightly" => out.nightly = true,
                "landing" => out.landing = true,
                _ => out.unknown.push(word.to_string()),
            }
        }
        out
    }

    /// The words that have an effect.
    pub fn words(&self) -> Vec<&'static str> {
        [
            (self.server, "server"),
            (self.nightly, "nightly"),
            (self.landing, "landing"),
        ]
        .into_iter()
        .filter_map(|(set, word)| set.then_some(word))
        .collect()
    }
}
